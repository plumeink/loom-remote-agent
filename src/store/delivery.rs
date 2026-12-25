use super::*;

pub(super) fn event_content(event: &Value) -> Value {
    for value in [
        &event["content"],
        &event["text"],
        &event["message"],
        &event["data"]["text"],
        &event["data"]["content"],
        &event["data"]["message"],
        &event["data"],
    ] {
        if !value.is_null() {
            return value.clone();
        }
    }
    Value::Null
}
pub(super) fn input_item(event: &Value, delivery: &str, run: Option<&str>) -> Value {
    if event["source"] == "loom" && event["type"] == "run.control" {
        return json!({"role":"control","action":event["action"],"reason":event["reason"],
            "event_id":event["id"],"event":event,"delivery_id":delivery,"run_id":run});
    }
    json!({"role":"user","content":event_content(event),"event_id":event["id"],"event":event,
        "delivery_id":delivery,"run_id":run})
}
pub(super) fn terminal(status: &Value) -> bool {
    matches!(status.as_str(), Some("completed" | "failed" | "cancelled"))
}
pub(super) fn clear_lease(c: &Connection, rid: &str, ready: bool) -> Result<()> {
    c.execute(
        "UPDATE workq SET ready=?,worker=NULL,token=NULL,expires=NULL WHERE run_id=?",
        params![ready, rid],
    )?;
    Ok(())
}

/// New directed conversations start with the Agent's normal resource selection.
pub(super) fn session_draft(
    catalog: Option<&crate::catalog::Catalog>,
    owner: &str,
    agent_id: &str,
) -> Result<Value> {
    let mut draft = json!({"agent_id":agent_id});
    if let Some(catalog) = catalog {
        let agent = catalog
            .get_agent(owner, false, agent_id)
            .map_err(StoreError::Invalid)?;
        let choices = catalog
            .prepare_selection(&agent, None, &draft)
            .map_err(StoreError::Invalid)?;
        draft["selection"] = choices["selection"].clone();
    }
    Ok(draft)
}

impl Store {
    // call_agent, send_message and host wakeups share the same admission transaction.
    pub(super) fn deliver_to_session(
        &self,
        c: &Connection,
        event: &Value,
        target: Value,
        key: &str,
        max_rounds: Option<u64>,
    ) -> Result<Value> {
        let owner = field(event, "owner")?;
        let mut request = json!({
            "action":"start_run", "target":target,
            "agent_snapshot":{"_max_rounds":max_rounds}
        });
        if let Some(sid) = target["session_id"].as_str() {
            let active = c.query_row(
                "SELECT id FROM objects WHERE kind='run' AND owner=? AND parent=?
                 AND json_extract(doc,'$.status') NOT IN ('completed','failed','cancelled','waiting_delivery')
                 ORDER BY seq DESC LIMIT 1",
                [owner,sid], |r| r.get::<_,String>(0),
            ).optional()?;
            if let Some(rid) = active {
                request["action"] = "add_input".into();
                request["run_id"] = rid.into();
            }
        }
        deliver_in(
            self.catalog.as_ref(),
            c,
            owner,
            field(event, "id")?,
            request,
            Some(key),
        )
    }

    pub fn event_by_id(&self, eid: &str) -> Result<Option<Value>> {
        self.read(|c| {
            let raw: Option<String> = c
                .query_row(
                    "SELECT doc FROM objects WHERE kind='event' AND id=?",
                    [eid],
                    |r| r.get(0),
                )
                .optional()?;
            raw.map(|s| serde_json::from_str(&s).map_err(StoreError::from))
                .transpose()
        })
    }
    /// HTTP must resolve and authorize the target agent and replace agent_snapshot with trusted data.
    pub fn deliver(
        &self,
        owner: &str,
        event_id: &str,
        body: Value,
        key: Option<&str>,
    ) -> Result<Value> {
        self.tx(|c| deliver_in(self.catalog.as_ref(), c, owner, event_id, body, key))
    }

    pub fn control_session(
        &self,
        owner: &str,
        sid: &str,
        request: &Value,
        key: &str,
        max_rounds: Option<u64>,
    ) -> Result<Value> {
        self.tx(|c| self.control_session_in(c, owner, sid, request, key, max_rounds))
    }

    pub(super) fn control_session_in(
        &self,
        c: &Connection,
        owner: &str,
        sid: &str,
        request: &Value,
        key: &str,
        max_rounds: Option<u64>,
    ) -> Result<Value> {
        let op = format!("session-control:{sid}");
        if let Some(response) = replay(c, owner, &op, Some(key), request)? {
            return Ok(serde_json::from_str(&response)?);
        }
        let session = load(c, owner, "session", sid)?;
        let action = field(request, "action")?;
        if action != "stop" {
            matter::forks::ensure_independent(c, owner, sid)?;
        }
        let mut delivery_body = json!({"target":{"session_id":sid}});
        let (rid, apply, delivery_action) = match action {
            "continue" => {
                // Project only the continuation contract. A long Run can have a large transcript.
                let previous = fetch_many(c,
                        "SELECT json_object('id',id,'status',doc->>'status','goal',doc->'goal',
                            'goal_completed',doc->'goal_completed','result_schema',doc->'result_schema')
                         FROM objects WHERE owner=?1 AND kind='run' AND parent=?2 ORDER BY seq DESC LIMIT 1",
                        params![owner,sid])?.pop();
                if let Some(expected) = request.get("expected_previous_run_id") {
                    if !expected.is_null() && !expected.is_string() {
                        return Err(StoreError::Invalid(
                            "expected_previous_run_id must be a Run ID or null".into(),
                        ));
                    }
                    if expected.as_str() != previous.as_ref().and_then(|v| v["id"].as_str()) {
                        return Err(StoreError::Conflict("the session has a newer Run".into()));
                    }
                }
                let active: Option<String> = c.query_row(
                        "SELECT id FROM objects WHERE owner=?1 AND kind='run' AND parent=?2
                         AND doc->>'status' NOT IN ('completed','failed','cancelled') ORDER BY seq DESC LIMIT 1",
                        params![owner, sid], |row| row.get(0)
                    ).optional()?;
                let apply = active.is_none();
                if let Some(previous) = previous
                    .filter(|v| matches!(v["status"].as_str(), Some("failed" | "cancelled")))
                {
                    if previous["goal_completed"] != true {
                        delivery_body["goal"] = previous["goal"].clone();
                    }
                    delivery_body["result_schema"] = previous["result_schema"].clone();
                }
                (active.unwrap_or_else(|| id("run")), apply, "start_run")
            }
            "stop" => {
                let rid = field(request, "run_id")?;
                let run = load(c, owner, "run", rid)?;
                if run["session_id"] != sid {
                    return Err(StoreError::NotFound);
                }
                (rid.to_owned(), !terminal(&run["status"]), "request_cancel")
            }
            _ => return Err(StoreError::Invalid("unknown session control action".into())),
        };
        if request
            .get("reason")
            .is_some_and(|v| !v.is_string() || action != "stop")
        {
            return Err(StoreError::Invalid(
                "reason must be text for a stop action".into(),
            ));
        }
        let mut response = json!({"run_id":rid,"event_id":null,"applied":apply});
        if apply {
            let event = emit(
                c,
                owner,
                "run.control",
                json!({
                    "action":action,"session_id":sid,"run_id":rid,"agent_id":session["agent_id"],
                    "reason":request.get("reason")
                }),
            )?;
            let eid = field(&event, "id")?;
            delivery_body["run_id"] = json!(rid);
            delivery_body["action"] = json!(delivery_action);
            delivery_body["agent_snapshot"] = json!({"_max_rounds":max_rounds});
            let delivery = apply_delivery(
                self.catalog.as_ref(),
                c,
                owner,
                eid,
                delivery_body,
                None,
                Admission::Control(&rid),
            )?;
            response["event_id"] = json!(eid);
            response["delivery_id"] = delivery["id"].clone();
        }
        // A retry of a no-op must remain a no-op even after the existing Run finishes.
        remember(c, owner, &op, Some(key), request, &response.to_string())?;
        Ok(response)
    }
}

pub(super) fn deliver_in(
    catalog: Option<&crate::catalog::Catalog>,
    c: &Connection,
    owner: &str,
    event_id: &str,
    body: Value,
    key: Option<&str>,
) -> Result<Value> {
    apply_delivery(catalog, c, owner, event_id, body, key, Admission::Ordinary)
}

pub(super) enum Admission<'a> {
    Ordinary,
    Context(&'a Value),
    Control(&'a str),
    // The queue has already persisted a directed Delivery. Only the recipient's
    // authorized view of the source Event may become an input.
    Inbox(&'a Value, &'a Value),
}

pub(super) fn apply_delivery(
    catalog: Option<&crate::catalog::Catalog>,
    c: &Connection,
    owner: &str,
    event_id: &str,
    body: Value,
    key: Option<&str>,
    admission: Admission<'_>,
) -> Result<Value> {
    expect_object(&body)?;
    let op = format!("delivery:{event_id}");
    // Configuration may have changed when a client retries the original request.
    let mut requested = body.clone();
    requested.as_object_mut().unwrap().remove("agent_snapshot");
    if let Some(k) = replay(c, owner, &op, key, &requested)? {
        return load(c, owner, "delivery", &k);
    }
    let trusted_context = matches!(admission, Admission::Context(_) | Admission::Inbox(..));
    let (control_run_id, queued, event) = match admission {
        Admission::Context(input) => (None, None, input.clone()),
        Admission::Inbox(entry, input) => (None, Some(entry), input.clone()),
        Admission::Control(rid) => (Some(rid), None, load(c, owner, "event", event_id)?),
        Admission::Ordinary => (None, None, load(c, owner, "event", event_id)?),
    };
    if !trusted_context
        && event["source"] == "loom"
        && matches!(
            event["type"].as_str(),
            Some("context.task" | "context.joined")
        )
    {
        return Err(StoreError::Conflict(
            "context event is already directed".into(),
        ));
    }
    // The timer transaction creates its directed Delivery before exposing the
    // event. Neither a subscriber nor a second HTTP request can replay it.
    if event["type"] == "wakeup.due"
        && c.query_row(
            "SELECT EXISTS(SELECT 1 FROM objects WHERE kind='delivery' AND owner=? AND parent=?)",
            [owner, event_id],
            |row| row.get::<_, bool>(0),
        )?
    {
        return Err(StoreError::Conflict("wakeup already delivered".into()));
    }
    if event["type"] == "run.control" && control_run_id.is_none() {
        return Err(StoreError::Invalid(
            "session control events already have a delivery".into(),
        ));
    }
    let target = &body["target"];
    let asked_session = target["session_id"].as_str();
    let asked_agent = target["agent_id"].as_str();
    if asked_session.is_none() && asked_agent.is_none() {
        return Err(StoreError::Invalid("missing delivery target".into()));
    }
    let action = body["action"].as_str().unwrap_or("attach");
    let did = queued
        .map(|d| field(d, "id").map(str::to_owned))
        .transpose()?
        .unwrap_or_else(|| id("del"));
    let mut delivery = queued.cloned().unwrap_or_else(||json!({"target":target,"event_id":event_id,"action":action,"status":"processed","received":true}));
    let session = match asked_session {
        Some(s) => Some(load(c, owner, "session", s)?),
        None if action == "start_run" => {
            let draft = session_draft(catalog, owner, field(target, "agent_id")?)?;
            Some(create_session_in(c, owner, draft)?)
        }
        None => None,
    };
    let sid = session.as_ref().and_then(|s| s["id"].as_str());
    let bound = session.as_ref().and_then(|s| s["agent_id"].as_str());
    if let (Some(a), Some(b)) = (bound, asked_agent)
        && a != b
    {
        return Err(StoreError::Invalid("agent does not match session".into()));
    }
    if let Some(s) = sid {
        if matches!(action, "attach" | "start_run" | "add_input") {
            super::matter::ensure_current(c, owner, s)?;
        }
        delivery["session_id"] = json!(s)
    }
    match action {
        "attach" => {
            if let Some(s) = sid {
                append_history(c, owner, s, &did, &input_item(&event, &did, None))?
            }
        }
        "start_run" => {
            crate::config::validate_max_rounds(&body["goal"]["max_rounds"])
                .map_err(|e| StoreError::Invalid(format!("goal.{e}")))?;
            let s = sid.ok_or_else(|| StoreError::Invalid("missing session".into()))?;
            let agent = bound
                .or(asked_agent)
                .or(body["agent_snapshot"]["id"].as_str())
                .ok_or_else(|| StoreError::Invalid("session has no assigned agent".into()))?;
            let (mut snapshot, prompt_event) = super::prompt::agent_for_run(
                c,
                owner,
                agent,
                body["agent_snapshot"]["_max_rounds"].as_u64(),
            )?;
            super::matter::select_model(catalog, c, owner, s, &mut snapshot)?;
            let rid = control_run_id
                .map(str::to_owned)
                .unwrap_or_else(|| id("run"));
            let checkpoint = if control_run_id.is_some() {
                super::continuation::checkpoint(c, owner, s)?
            } else {
                None
            };
            let session = session.as_ref().expect("session required for a Run");
            // This write transaction fences concurrent Agent and catalog changes.
            // Only the exposed identities and aliases are pinned, never credentials.
            let mut selection = match catalog {
                Some(catalog) => catalog
                    .freeze_selection(&snapshot, session)
                    .map_err(StoreError::Invalid)?,
                None => json!({"workspaces":crate::catalog::selectors(session)}),
            };
            let contract = &body["delivery_contract"];
            if !contract["target"].is_null() && !contract["target"].is_string() {
                catalog
                    .ok_or_else(|| StoreError::Invalid("OI delivery requires a catalog".into()))?
                    .reply_actions(&snapshot, &selection, contract)
                    .map_err(StoreError::Invalid)?;
            }
            // Keep the original settings version addressable for audit. The
            // execution fence in each pin only covers the transport binding.
            if let Some(projects) = selection["workspaces"].as_array_mut() {
                for project in projects.iter_mut() {
                    let revision: Option<String> = c
                        .query_row(
                            "SELECT rev FROM catalog_current WHERE kind='settings' AND id=?",
                            [field(project, "instance")?],
                            |row| row.get(0),
                        )
                        .optional()?;
                    project["settings_revision"] = json!(revision);
                }
                if projects.len() == 1 {
                    selection["workspace"] = projects[0].clone();
                }
            }
            let run = create(
                c,
                owner,
                "run",
                &rid,
                Some(s),
                json!({
                    "session_id":s,"agent_id":agent,"agent_snapshot":snapshot,"agent_revision":snapshot["revision"],"workspace":selection["workspace"],
                    "workspaces":selection["workspaces"],"selection":session["selection"],
                    "oi_bindings":selection["oi_bindings"],"workspace_diagnostic":selection["workspace_diagnostic"],
                    "system_prompt_event_id":prompt_event,
                    "delivery_id":did,"status":"queued","version":1,"step":0,"input":event,"inputs":[event],
                    "admitted_us":chrono::Utc::now().timestamp_micros(),
                    "goal":body["goal"],"delivery_contract":body["delivery_contract"],"result_schema":body["result_schema"],
                    "continuation_checkpoint":checkpoint
                }),
            )?;
            c.execute(
                "INSERT INTO workq(owner,run_id) VALUES(?,?)",
                params![owner, rid],
            )?;
            append_history(c, owner, s, &did, &input_item(&event, &did, Some(&rid)))?;
            emit(
                c,
                owner,
                "run.started",
                json!({"run_id":rid,"session_id":s,"delivery_id":did,"system_prompt_event_id":prompt_event}),
            )?;
            delivery["run_id"] = run["id"].clone();
        }
        "add_input" | "request_cancel" => {
            let s = asked_session
                .ok_or_else(|| StoreError::Invalid("control requires the owning session".into()))?;
            let rid = field(&body, "run_id")?;
            let mut run = load(c, owner, "run", rid)?;
            if run["session_id"] != s {
                return Err(StoreError::NotFound);
            }
            delivery["run_id"] = json!(rid);
            if terminal(&run["status"]) {
                delivery["run_status"] = run["status"].clone();
            } else if action == "add_input"
                && (run["context_wait"].is_object() || run["input"]["type"] == "context.joined")
            {
                return Err(StoreError::Conflict(
                    "a context return requires a dedicated Run".into(),
                ));
            } else if action == "add_input" && super::wakeup::single_input(&run) {
                return Err(StoreError::Conflict(
                    "this wakeup Run accepts only its own input".into(),
                ));
            } else if action == "add_input" && run["status"] == "waiting_delivery" {
                return Err(StoreError::Conflict(
                    "final answer is already committed for delivery".into(),
                ));
            } else {
                run["version"] = json!(run["version"].as_i64().unwrap_or(0) + 1);
                if action == "request_cancel" {
                    super::work::clear_progress_request(&mut run);
                    run["status"] = json!("cancelled");
                    run["finished_us"] = json!(chrono::Utc::now().timestamp_micros());
                    run["stop_reason"] = json!("cancelled by user");
                    // Advance control work in this transaction. The transport runs
                    // outside it, including if the cancelling replica exits.
                    c.execute(
                        "UPDATE oi_active SET cancellation=1,next_check=0 WHERE run_id=?",
                        [rid],
                    )?;
                    clear_lease(c, rid, false)?;
                    if let Some(reply_id) = run["reply_id"].as_str() {
                        c.execute("UPDATE replyq SET ready=0 WHERE reply_id=?", [reply_id])?;
                        let mut reply = load(c, owner, "reply", reply_id)?;
                        let status = if reply["attempt"].as_u64().unwrap_or(0) > 0 {
                            "unknown"
                        } else {
                            "cancelled"
                        };
                        reply["status"] = json!(status);
                        reply.as_object_mut().unwrap().remove("next_attempt_at");
                        save(c, "reply", &reply)?;
                        run["delivery_status"] = json!(status);
                    }
                } else {
                    let question = body
                        .get("question_id")
                        .or_else(|| event.get("question_id"))
                        .and_then(Value::as_str);
                    if let Some(qid) = question {
                        let mut question_call = load(c, owner, "tool_call", qid)?;
                        if question_call["run_id"] != rid {
                            return Err(StoreError::NotFound);
                        }
                        if question_call["tool_id"] != "ask_user"
                            || question_call["status"] != "awaiting_input"
                        {
                            return Err(StoreError::Conflict(
                                "question is no longer awaiting input".into(),
                            ));
                        }
                        question_call["status"] = json!("completed");
                        question_call["result"] = event_content(&event);
                        question_call["answer_event_id"] = json!(event_id);
                        save(c, "tool_call", &question_call)?;
                        super::work::tool_history(
                            c,
                            owner,
                            &run,
                            &question_call,
                            &question_call["result"],
                        )?;
                        if run["status"] == "waiting" && super::work::check_wait(c, &run)? {
                            super::work::queue_awakened(c, &mut run)?;
                        }
                    }
                    let position = run["transcript"].as_array().map_or(0, Vec::len)
                        + run["pending_batch"].as_array().map_or(0, Vec::len);
                    run["input_positions"][event_id] = json!(position);
                    run["inputs"]
                        .as_array_mut()
                        .ok_or_else(|| StoreError::Storage("invalid run inputs".into()))?
                        .push(event.clone());
                    let progress = question.is_none()
                        && body["respond_now"] == true
                        && run["status"] == "waiting"
                        && super::work::waiting_on_async_tool(c, &run)?;
                    if progress {
                        run["progress_requested"] = json!(true);
                        run["progress_request_id"] = json!(event_id);
                        run["wake_reason"] = json!("progress_request");
                    }
                    if question.is_none()
                        && (progress || run["status"] != "waiting" || run["waiting_input"] == true)
                    {
                        run["waiting_input"] = json!(false);
                        run["status"] = json!("queued");
                        clear_lease(c, rid, true)?;
                    }
                }
                // Legacy request_cancel deliveries also leave a host control marker, even
                // when the caller supplied a regular message event with the stop reason.
                let legacy_stop;
                let history_event = if action == "request_cancel" && control_run_id.is_none() {
                    legacy_stop = emit(
                        c,
                        owner,
                        "run.control",
                        json!({
                            "action":"stop","session_id":s,"run_id":rid,"agent_id":run["agent_id"],
                            "source_event_id":event_id,"reason":event_content(&event).as_str()
                        }),
                    )?;
                    delivery["control_event_id"] = legacy_stop["id"].clone();
                    &legacy_stop
                } else {
                    &event
                };
                append_history(
                    c,
                    owner,
                    s,
                    &did,
                    &input_item(history_event, &did, Some(rid)),
                )?;
                save(c, "run", &run)?;
                if action == "request_cancel"
                    && (run["context_branch"].is_object() || run["context_wait"].is_object())
                {
                    matter::forks::finished(c, &run)?;
                }
                emit(
                    c,
                    owner,
                    if action == "request_cancel" {
                        "run.cancelled"
                    } else {
                        "run.input_received"
                    },
                    json!({"run_id":rid,"session_id":s,"delivery_id":did}),
                )?;
            }
        }
        _ => return Err(StoreError::Invalid("unsupported delivery action".into())),
    }
    if queued.is_some() {
        delivery["status"] = json!("processed");
        save(c, "delivery", &delivery)?;
        return Ok(delivery);
    }
    let delivery = create(c, owner, "delivery", &did, Some(event_id), delivery)?;
    emit(
        c,
        owner,
        "delivery.received",
        json!({"delivery_id":did,"target":target,"source_event_id":event_id}),
    )?;
    remember(c, owner, &op, key, &requested, &did)?;
    Ok(delivery)
}

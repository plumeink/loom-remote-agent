use super::*;

// Match the executor's frozen offer, not the broader Run directory. A callback
// must never replay a destination already delegated to the OIS fast path.
fn callback_allowed(original: &Value, request: &Value) -> bool {
    let Some(name) = request["action"].as_str() else {
        return false;
    };
    let Some(desc) = original["tools"]
        .as_array()
        .and_then(|ts| ts.iter().find(|t| t["name"] == name))
    else {
        return false;
    };
    let selection = &request["arguments"]["target"];
    if let Some(binding) = original["local_bindings"].get(name) {
        return binding["forward"]
            .as_array()
            .is_some_and(|choices| choices.contains(selection));
    }
    if request["arguments"].get("target").is_some()
        && let Some(choices) = desc["input_schema"]["properties"]["target"]["enum"].as_array()
    {
        return choices.contains(selection);
    }
    true
}

impl Store {
    pub(crate) fn executor(&self, owner: &str, agent: &str) -> Result<Option<(String, Endpoint)>> {
        self.read(|c| Self::executor_in(c, owner, agent))
    }
    pub(super) fn executor_in(
        c: &Connection,
        owner: &str,
        agent: &str,
    ) -> Result<Option<(String, Endpoint)>> {
        let available = configs(c)?;
        let provisioned = configured().map_err(map_err)?;
        let mut allowed = std::collections::BTreeSet::new();
        // Discovery is local to the pairing. Even a valid OIS identity cannot
        // grant another owner's Agent access, or survive plugin/settings edits.
        let grants = c.prepare(
            "SELECT g.instance, pv.document, sv.document FROM oi_executor_grants g
             JOIN catalog_current p ON p.kind='plugin' AND p.id=g.plugin AND p.rev=g.plugin_rev
             JOIN catalog_versions pv ON pv.kind=p.kind AND pv.id=p.id AND pv.rev=p.rev
             JOIN catalog_current s ON s.kind='settings' AND s.id=g.plugin AND s.rev=g.settings_rev
             JOIN catalog_versions sv ON sv.kind=s.kind AND sv.id=s.id AND sv.rev=s.rev",
        )?;
        for item in grants.query_map([], |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, String>(2)?,
            ))
        })? {
            let (id, p, s) = item?;
            let plugin: Value = serde_json::from_str(&p)?;
            let settings: Value = serde_json::from_str(&s)?;
            let owners = plugin["allowed_owners"].as_array();
            let agents = plugin["allowed_agents"].as_array();
            if plugin["enabled"] == true
                && plugin["package"] == "internal-tools"
                && settings["transport"] == "oi-http"
                && settings["ois_instance_id"] == id
                && (settings["workspace_owner"] == owner
                    || (settings["workspace_owner"].is_null() && owners.is_some()))
                && owners.is_none_or(|items| items.iter().any(|v| v == owner))
                && agents.is_none_or(|items| items.iter().any(|v| v == agent))
            {
                allowed.insert(id);
            }
        }
        let mut found = available.iter().filter(|(id, ep)| {
            (provisioned.contains_key(*id) || allowed.contains(*id))
                && ep.executor.is_object()
                && ep.executor["agents"]
                    .as_array()
                    .is_none_or(|list| list.iter().any(|v| v == agent))
        });
        let Some((key, value)) = found.next() else {
            if available.is_empty() {
                return Ok(None);
            }
            return Err(StoreError::Invalid(
                "no authorized Code Mode executor".into(),
            ));
        };
        if found.next().is_some() {
            return Err(StoreError::Conflict("ambiguous Code Mode executor".into()));
        }
        Ok(Some((key.clone(), value.clone())))
    }
    pub(crate) fn start_program(
        &self,
        w: &Work,
        call: &Value,
        id: &str,
        ep: &Endpoint,
        tools: Vec<Value>,
        local: Value,
    ) -> Result<()> {
        let cid = field(call, "id")?;
        let code = field(&call["arguments"], "code")?;
        if code.len() > 65536 {
            return Err(StoreError::Invalid("program too large".into()));
        }
        let binding: Publication = serde_json::from_value(ep.executor.clone())?;
        let mut body=binding.invoke(json!({"code":code,"input":call["arguments"].get("input").cloned().unwrap_or(json!({}))})).map_err(map_err)?;
        if !tools.is_empty() {
            body["tools"] = tools.into()
        }
        if local.as_object().is_some_and(|v| !v.is_empty()) {
            body["local_bindings"] = local;
        }
        self.submit_native(w,cid,ep,json!({"executor":id,"binding":ep.executor,"dispatched_at_ms":chrono::Utc::now().timestamp_millis()}),body)
    }
    pub(super) fn admit_child(&self, c: &Connection, ep: &Endpoint, e: &Envelope) -> Result<()> {
        let j = &self.journal;
        let id = e.field("request_id");
        if !j.register(c, e, "delegate").map_err(map_err)? {
            if let Some((_, Some(r))) = j
                .lookup(c, &ep.realm, &ep.endpoint, &ep.peer, "delegate", id)
                .map_err(map_err)?
            {
                j.enqueue(c, &r).map_err(map_err)?;
            }
            return Ok(());
        }
        let p = &e["payload"];
        let parent = p["parent_request_id"].as_str().unwrap_or("");
        let child = p["child_id"].as_str().unwrap_or("");
        let valid = if let Some((original, reply)) = ep.existing(c, j, parent).map_err(map_err)? {
            !e.expired()&&!original.expired()&&e["schema_version"]==1&&e["routing_key"].is_null()
            && callback_allowed(&original["payload"], p)
            && !child.is_empty()&&p["action"].is_string()&&p["arguments"].is_object()
            && !reply.is_some_and(|r|r.final_status()) && serde_json::from_value::<Publication>(ep.executor.clone()).is_ok_and(|b|b.matches(&original["payload"]))
            && c.query_row("SELECT EXISTS(SELECT 1 FROM objects WHERE id=? AND kind='tool_call' AND json_extract(doc,'$.tool_id')='code_exec' AND json_extract(doc,'$.status') NOT IN ('completed','failed','cancelled'))",[parent],|r|r.get::<_,bool>(0))?
            && c.query_row("SELECT count(*) FROM oi_delegates WHERE parent_id=?",[parent],|r|r.get::<_,i64>(0))?<64
        } else {
            false
        };
        if !valid||c.execute("INSERT INTO oi_delegates(parent_id,child_id,body) VALUES(?,?,?) ON CONFLICT DO NOTHING",params![parent,child,e.to_string()])?==0{
            self.finish_child_in(c,e,Err("invalid or expired delegation".into()))?;
        }
        Ok(())
    }
    pub(crate) fn children_pending(&self, w: &Work, parent: &str) -> Result<Vec<Envelope>> {
        self.read(|c| {
            work::run_for_lease(c, w)?;
            c.prepare("SELECT body FROM oi_delegates WHERE parent_id=? AND done=0 ORDER BY seq")?
                .query_map([parent], |r| r.get::<_, String>(0))?
                .map(|v| Envelope::decode(v?.as_bytes()).map_err(map_err))
                .collect()
        })
    }
    fn finish_child_in(
        &self,
        c: &Connection,
        e: &Envelope,
        output: std::result::Result<Value, String>,
    ) -> Result<()> {
        let id = e.field("request_id");
        let (status, body) = match output {
            Ok(v) => ("succeeded", loom_oic_sdk::result(id, v)),
            Err(reason) => {
                let code = match reason.split_once(':').map(|(code, _)| code) {
                    Some("TARGET_REQUIRED") => "TARGET_REQUIRED",
                    Some("INVALID_TARGET") => "INVALID_TARGET",
                    _ => "DELEGATE_DENIED",
                };
                ("rejected", loom_oic_sdk::reject(id, code, &reason))
            }
        };
        let r = e.receipt(1, status, body).map_err(map_err)?;
        if self.journal.receipt(c, &r, "delegate").map_err(map_err)? == Progress::Updated {
            self.journal.enqueue(c, &r).map_err(map_err)?;
        }
        Ok(())
    }
    pub(crate) fn finish_child(
        &self,
        w: &Work,
        e: &Envelope,
        output: std::result::Result<Value, String>,
    ) -> Result<()> {
        self.tx(|c| {
            work::run_for_lease(c, w)?;
            if c.execute(
                "UPDATE oi_delegates SET done=1 WHERE body=? AND done=0",
                [e.to_string()],
            )? == 1
            {
                self.finish_child_in(c, e, output)?;
            }
            Ok(())
        })
    }
}
impl Endpoint {
    // The operator must explicitly delegate the policy decision to this OIS.
    // Managed projects, host control and approval remain bound to the Run.
    pub(crate) fn requires_approval(&self, t: &Value) -> bool {
        self.approval_instances
            .iter()
            .any(|id| t["binding"]["instance_ref"] == *id)
    }
    pub(crate) fn local_dispatch(&self, t: &Value) -> bool {
        let b = &t["binding"];
        !self.requires_approval(t)
            && self.executor["local_instances"]
                .as_array()
                .is_some_and(|ids| ids.contains(&b["instance_ref"]))
            && b["manager"] != true
            && b["host_manager"] != true
            && b["execution"].is_null()
            && b["managed"].is_null()
            && t["requires_approval"] != true
            && t["approval"] != "required"
            && !matches!(
                b["source"]["app"].as_str(),
                Some("oic" | "workspace" | "code-mode" | "ra-home" | "remote-agent")
            )
    }
    pub(crate) fn allows_result(&self, from: &str, other: &Endpoint) -> bool {
        (self.realm == other.realm && self.endpoint == other.endpoint && self.peer == other.peer)
            || self.share_with_executor.iter().any(|id| id == from)
    }
}

impl Store {
    /// Import only children explicitly delegated for local dispatch. This path
    /// records a receipt and cannot initiate another tool invocation.
    pub(super) fn record_local_children(
        &self,
        c: &Connection,
        owner: &str,
        parent: &Value,
        e: &Envelope,
    ) -> Result<()> {
        let pid = field(parent, "id")?;
        let rid = field(parent, "run_id")?;
        let (command, _) = self
            .journal
            .lookup(c, e.field("realm"), e.field("to"), e.field("from"), "", pid)
            .map_err(map_err)?
            .ok_or(StoreError::NotFound)?;
        let local = &command["payload"]["local_bindings"];
        let children = e["payload"]["local_calls"]
            .as_array()
            .filter(|s| s.len() <= 64)
            .ok_or_else(|| StoreError::Invalid("invalid delegation audit".into()))?;
        let directory = parent["directory"].as_array().ok_or(StoreError::NotFound)?;
        for child in children {
            let name = field(child, "action")?;
            let rule = &local[name];
            let mut arguments = child["arguments"].clone();
            let mut selected = None;
            let target = if rule["selector"] == "target" {
                let choices = rule["choices"].as_object().ok_or(StoreError::NotFound)?;
                let invalid = || StoreError::Invalid("invalid delegated target".into());
                let selector = match arguments
                    .as_object_mut()
                    .ok_or_else(invalid)?
                    .remove("target")
                {
                    Some(Value::String(key)) => key,
                    None if choices.len() == 1 && rule["required"] != true => {
                        choices.keys().next().unwrap().clone()
                    }
                    _ => return Err(invalid()),
                };
                let selected_rule = choices.get(&selector).ok_or_else(invalid)?;
                selected = Some(selector);
                if rule["wrapped"] == true {
                    if arguments.as_object().is_none_or(|v| v.len() != 1)
                        || !arguments["arguments"].is_object()
                    {
                        return Err(invalid());
                    }
                    arguments = arguments["arguments"].take();
                }
                selected_rule
            } else {
                rule
            };
            let tool = directory
                .iter()
                .find(|t| {
                    let b = &t["binding"];
                    t["source"] == "oi"
                        && t["model_name"] == name
                        && t["target"].as_str() == selected.as_deref()
                        && target.is_object()
                        && b["instance_ref"] == target["instance_ref"]
                        && b["member"] == target["action"]
                        && b["source"] == target["expected_source"]
                })
                .ok_or_else(|| StoreError::Invalid("unbound delegated child".into()))?;
            let key = json!([pid, field(child, "child_id")?]).to_string();
            let op = format!("local-delegation:{rid}");
            let input =
                json!({"action":name,"arguments":child["arguments"],"call_id":child["call_id"]});
            let status = match field(child, "status")? {
                "succeeded" => "completed",
                "cancelled" => "cancelled",
                "unknown" => "unknown",
                "rejected" | "failed" => "failed",
                _ => return Err(StoreError::Invalid("invalid child receipt".into())),
            };
            let receipt = json!({"run_id":rid,"session_id":parent["session_id"],"parent_id":pid,"call_key":key,
                "tool_id":tool["id"],"entry":"program","step":parent["step"],"status":status,"arguments":arguments,"target":selected,
                "oi_call_id":child["call_id"],"binding":tool["binding"],"binding_revision":tool["revision"],
                "external_dispatch":{"transport":"core","executor":parent["external_dispatch"]["executor"],"delegated":true},
                "result":child["result"],"error":child["error"]});
            if let Some(cid) = replay(c, owner, &op, Some(&key), &input)? {
                let mut previous = load(c, owner, "tool_call", &cid)?;
                if previous["status"] == "unknown" && status != "unknown" {
                    for k in ["status", "result", "error"] {
                        previous[k] = receipt[k].clone()
                    }
                    save(c, "tool_call", &previous)?;
                }
                continue;
            }
            let cid = id("tool_call");
            create(c, owner, "tool_call", &cid, Some(rid), receipt)?;
            remember(c, owner, &op, Some(&key), &input, &cid)?;
            emit(
                c,
                owner,
                "tool.delegated_result",
                json!({"run_id":rid,"session_id":parent["session_id"],"call_id":cid,"parent_id":pid,"status":status}),
            )?;
        }
        Ok(())
    }
}

#[cfg(test)]
#[test]
fn delegated_callback_respects_target_snapshot() {
    let mut offer = json!({"tools":[{"name":"read_file","input_schema":{"properties":{"target":{"enum":["a","b"]}}}}]});
    let call = |target: &str| json!({"action":"read_file","arguments":{"target":target}});
    assert!(!callback_allowed(&offer, &call("c")));
    assert!(callback_allowed(&offer, &call("a")));
    offer["local_bindings"] = json!({"read_file":{"choices":{"a":{}},"forward":["b"]}});
    assert!(!callback_allowed(&offer, &call("a")));
    assert!(callback_allowed(&offer, &call("b")));
    assert!(!callback_allowed(&offer, &call("c")));
}

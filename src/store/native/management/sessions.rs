//! Session, Run and Event access over OI. Never export private Run snapshots,
//! provider messages, ToolCall inputs, or raw Event bodies from a list query.
use super::*;

const SESSION_FIELDS: &[&str] = &[
    "id",
    "session_id",
    "agent_id",
    "title",
    "created_at",
    "workspaces",
    "services",
    "revision",
];
fn project(doc: &Value, fields: &[&str]) -> Value {
    let mut out = json!({});
    for key in fields {
        if let Some(v) = doc.get(*key) {
            out[*key] = v.clone();
        }
    }
    crate::catalog::redact(&mut out);
    out
}

pub(crate) fn session_doc(doc: &Value) -> Value {
    let mut result = doc.clone();
    let identity = json!([
        doc["id"],
        doc["agent_id"],
        doc["owner"],
        doc["created_at"],
        doc["title"],
        doc["workspace"],
        doc["workspaces"],
        doc["services"],
        doc["_selection_version"]
    ]);
    result["revision"] = format!("s-{:x}", Sha256::digest(identity.to_string())).into();
    if let Some(obj) = result.as_object_mut() {
        obj.remove("_selection_version");
    }
    result
}

fn check_target(entry: &Value, id: &str) -> Result<()> {
    if contains(entry, "agents", id) {
        Ok(())
    } else {
        Err(StoreError::NotFound)
    }
}
fn session_in(c: &Connection, entry: &Value, id: &str) -> Result<Value> {
    let doc = load(c, field(entry, "owner")?, "session", id)?;
    check_target(entry, field(&doc, "agent_id")?)?;
    Ok(doc)
}
fn run_in(c: &Connection, entry: &Value, id: &str) -> Result<Value> {
    let run = load(c, field(entry, "owner")?, "run", id)?;
    let session = session_in(c, entry, field(&run, "session_id")?)?;
    if session["agent_id"] != run["agent_id"] {
        return Err(StoreError::NotFound);
    }
    Ok(run)
}
impl Store {
    pub(crate) fn select_resources_in(
        c: &Connection,
        owner: &str,
        sid: &str,
        before: &Value,
        next: &Value,
    ) -> Result<Value> {
        crate::store::matter::forks::ensure_independent(c, owner, sid)?;
        let mut session = load(c, owner, "session", sid)?;
        let revision = session_doc(&session)["revision"].clone();
        if next
            .get("expected_revision")
            .is_some_and(|r| r != &revision)
            || before
                .get("revision")
                .is_some_and(|r| r.as_str().is_some_and(|s| s.starts_with("s-")) && r != &revision)
        {
            return Err(StoreError::Conflict(
                "Session revision changed; reload and retry".into(),
            ));
        }
        let mut changed = false;
        for key in ["workspaces", "workspace", "services", "title"] {
            if session[key] != before[key] {
                return Err(StoreError::Conflict(
                    "Session selection changed; reload and retry".into(),
                ));
            }
            if let Some(v) = next.get(key)
                && session.get(key) != Some(v)
            {
                if key == "title" && !v.is_string() {
                    return Err(invalid("expected title text"));
                }
                changed = true;
                session[key] = v.clone();
            }
        }
        if changed {
            session["_selection_version"] = id("selection").into();
            save(c, "session", &session)?;
        }
        Ok(session)
    }

    pub(super) fn manage_session(
        &self,
        c: &Connection,
        entry: &Value,
        action: &str,
        args: &Value,
        key: &str,
        max_rounds: Option<u64>,
    ) -> Result<Value> {
        let owner = field(entry, "owner")?;
        match action {
            "list_sessions" | "list_runs" | "list_events" => page(c, entry, action, args),
            "get_session" => Ok(project(
                &session_doc(&session_in(c, entry, field(args, "session_id")?)?),
                SESSION_FIELDS,
            )),
            "create_session" | "update_session" => {
                let (before, patch, agent) = if action == "create_session" {
                    check_target(entry, field(args, "agent_id")?)?;
                    (None, args, args["agent_id"].clone())
                } else {
                    let old = session_in(c, entry, field(args, "session_id")?)?;
                    let patch = &args["patch"];
                    if !patch.as_object().is_some_and(|map| {
                        !map.is_empty()
                            && map
                                .keys()
                                .all(|k| matches!(k.as_str(), "title" | "workspaces" | "services"))
                    }) {
                        return Err(invalid("unexpected session patch"));
                    }
                    let aid = old["agent_id"].clone();
                    (Some(old), patch, aid)
                };
                let catalog = self.catalog.as_ref().ok_or(StoreError::NotFound)?;
                let snapshot = catalog
                    .get_agent(owner, false, agent.as_str().ok_or(StoreError::NotFound)?)
                    .map_err(from_catalog)?;
                let mut next = catalog
                    .prepare_selection(&snapshot, before.as_ref(), patch)
                    .map_err(from_catalog)?;
                if let Some(title) = patch.get("title") {
                    if !title.is_string() {
                        return Err(invalid("expected title text"));
                    }
                    next["title"] = title.clone();
                }
                let session = if let Some(before) = before {
                    next["expected_revision"] = args["expected_revision"].clone();
                    Self::select_resources_in(c, owner, field(args, "session_id")?, &before, &next)?
                } else {
                    next["agent_id"] = agent;
                    create_session_in(c, owner, next)?
                };
                let view = project(&session_doc(&session), SESSION_FIELDS);
                emit(
                    c,
                    owner,
                    "session.configuration_updated",
                    json!({"session_id":view["id"],"agent_id":view["agent_id"],"revision":view["revision"],"previous_revision":args["expected_revision"],"principal":entry["principal"],"request":key}),
                )?;
                Ok(view)
            }
            "get_run" => {
                let run = run_in(c, entry, field(args, "run_id")?)?;
                Ok(project(
                    &run,
                    &[
                        "id",
                        "run_id",
                        "session_id",
                        "agent_id",
                        "status",
                        "created_at",
                        "finished_us",
                        "result",
                        "delivery_status",
                    ],
                ))
            }
            "control_run" => {
                let rid = field(args, "run_id")?;
                let run = run_in(c, entry, rid)?;
                let sid = field(&run, "session_id")?;
                let body = match field(args, "action")? {
                    "stop" => {
                        let mut v = json!({"action":"stop","run_id":rid});
                        if let Some(reason) = args.get("input") {
                            v["reason"] = reason.clone();
                        }
                        v
                    }
                    "continue" if args.get("input").is_none() => {
                        json!({"action":"continue","expected_previous_run_id":rid})
                    }
                    _ => return Err(invalid("unsupported control")),
                };
                self.control_session_in(c, owner, sid, &body, key, max_rounds)
            }
            "send_message" => {
                let sid = field(args, "session_id")?;
                let session = session_in(c, entry, sid)?;
                let event = emit(
                    c,
                    owner,
                    "oi.message",
                    json!({"session_id":sid,"agent_id":session["agent_id"],"content":args["content"],"principal":entry["principal"]}),
                )?;
                let delivery =
                    self.deliver_to_session(c, &event, json!({"session_id":sid}), key, max_rounds)?;
                Ok(project(
                    &delivery,
                    &[
                        "delivery_id",
                        "session_id",
                        "event_id",
                        "run_id",
                        "received",
                    ],
                ))
            }
            _ => Err(StoreError::NotFound),
        }
    }
}

// Project metadata before iterating. Agent IDs on public events are untrusted;
// events are selected only through their host-owned Run or Session relation.
fn page(c: &Connection, entry: &Value, action: &str, args: &Value) -> Result<Value> {
    let owner = field(entry, "owner")?;
    if let Some(aid) = args["agent_id"].as_str() {
        check_target(entry, aid)?;
    }
    if let Some(sid) = args["session_id"].as_str() {
        session_in(c, entry, sid)?;
    }
    if let Some(rid) = args["run_id"].as_str() {
        run_in(c, entry, rid)?;
    }
    let cursor = args["cursor"]
        .as_str()
        .unwrap_or("0")
        .parse::<i64>()
        .ok()
        .filter(|i| *i >= 0)
        .ok_or_else(|| invalid("invalid cursor"))?;
    let limit = args["limit"].as_u64().unwrap_or(50) as usize;
    let agents = match args.get("agent_id") {
        Some(aid) => json!([aid]),
        None => entry
            .get("agents")
            .filter(|ids| ids.is_array())
            .cloned()
            .unwrap_or(json!([])),
    };
    // Filter before the limit, so sparsely authorized readers neither walk
    // the owner's entire history in memory nor paginate inaccessible rows.
    let (kind, projection, agent, joins, filters) = match action {
        "list_sessions" => ("session", "o.doc", "o.doc->>'agent_id'", "", ""),
        "list_runs" => (
            "run",
            "json_object('id',o.id,'run_id',o.id,'session_id',o.parent,'agent_id',o.doc->>'agent_id','status',o.doc->>'status','created_at',o.doc->>'created_at')",
            "o.doc->>'agent_id'",
            "",
            "AND (f.sid IS NULL OR o.parent=f.sid) AND (f.state IS NULL OR o.doc->>'status'=f.state)",
        ),
        "list_events" => (
            "event",
            "json_object('id',o.id,'event_id',o.id,'type',o.doc->>'type','agent_id',coalesce(s.doc->>'agent_id',o.doc->>'agent_id'),'session_id',s.id,'run_id',r.id,'created_at',o.doc->>'created_at')",
            "coalesce(s.doc->>'agent_id',o.doc->>'agent_id')",
            "LEFT JOIN objects r ON r.kind='run' AND r.id=o.doc->>'run_id' AND r.owner=o.owner
             LEFT JOIN objects s ON s.kind='session' AND s.id=coalesce(r.parent,o.doc->>'session_id') AND s.owner=o.owner",
            "AND o.doc->>'source'='loom'
             AND (o.doc->>'run_id' IS NULL OR r.id IS NOT NULL)
             AND (o.doc->>'session_id' IS NULL OR s.id=o.doc->>'session_id')
             AND (f.sid IS NULL OR s.id=f.sid) AND (f.rid IS NULL OR r.id=f.rid)",
        ),
        _ => return Err(StoreError::NotFound),
    };
    let sql = format!(
        "WITH f AS (SELECT nullif(?,'') AS sid,nullif(?,'') AS rid,nullif(?,'') AS state)
         SELECT o.seq,{projection} FROM objects o {joins} CROSS JOIN f
         WHERE o.owner=? AND o.kind=? AND o.seq>? AND {agent} IN (SELECT value FROM json_each(?))
         {filters} ORDER BY o.seq LIMIT ?"
    );
    let filter = |key: &str| args[key].as_str().unwrap_or_default();
    let stmt = c.prepare(&sql)?;
    let mut items = Vec::new();
    let mut pos = cursor;
    let rows = stmt.query_map(
        params![
            filter("session_id"),
            filter("run_id"),
            filter("status"),
            owner,
            kind,
            cursor,
            agents.to_string(),
            (limit + 1) as i64
        ],
        |row| Ok((row.get::<_, i64>(0)?, row.get::<_, String>(1)?)),
    )?;
    for item in rows {
        let (seq, raw) = item?;
        if items.len() == limit {
            return Ok(json!({"items":items,"next_cursor":pos.to_string()}));
        }
        let doc: Value = serde_json::from_str(&raw)?;
        items.push(if kind == "session" {
            project(&session_doc(&doc), SESSION_FIELDS)
        } else {
            doc
        });
        pos = seq;
    }
    Ok(json!({"items":items,"next_cursor":null}))
}

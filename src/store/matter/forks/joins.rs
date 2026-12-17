//! The last of registration, completion or expiry creates one durable return.
//! The pump only moves that return. A hosted return requires explicit release.
use super::*;

fn get(c: &Connection, owner: &str, jid: &str) -> Result<Value> {
    let raw: String = c
        .query_row(
            "SELECT doc FROM context_waits WHERE owner=? AND join_id=?",
            [owner, jid],
            |r| r.get(0),
        )
        .optional()?
        .ok_or(StoreError::NotFound)?;
    Ok(serde_json::from_str(&raw)?)
}
fn store(c: &Connection, wait: &Value) -> Result<()> {
    c.execute(
        "UPDATE context_waits SET state=?,doc=? WHERE owner=? AND join_id=?",
        params![
            field(wait, "status")?,
            wait.to_string(),
            field(wait, "owner")?,
            field(wait, "join_id")?
        ],
    )?;
    Ok(())
}
fn stop(c: &Connection, run: &mut Value, reason: &str) -> Result<()> {
    if delivery::terminal(&run["status"]) {
        return Ok(());
    }
    if !run["context_branch"].is_object() {
        return Err(conflict("invalid branch"));
    }
    run["status"] = "cancelled".into();
    run["stop_reason"] = reason.into();
    run["finished_us"] = chrono::Utc::now().timestamp_micros().into();
    run["version"] = (run["version"].as_u64().unwrap_or_default() + 1).into();
    delivery::clear_lease(c, field(run, "id")?, false)?;
    save(c, "run", run)?;
    emit(
        c,
        field(run, "owner")?,
        "run.cancelled",
        json!({"run_id":run["id"],"session_id":run["session_id"]}),
    )?;
    Ok(())
}
fn cancel(c: &Connection, wait: &mut Value) -> Result<()> {
    if wait["status"] == "cancelled" {
        return Ok(());
    }
    if wait["status"] != "waiting" {
        return Err(conflict("result already prepared"));
    }
    let owner = field(wait, "owner")?;
    let jid = field(wait, "join_id")?;
    for mut r in members(c, owner, jid)? {
        stop(c, &mut r, "join cancelled")?;
    }
    c.execute(
        "UPDATE context_forks SET route='closed' WHERE owner=? AND join_id=?",
        [owner, jid],
    )?;
    wait["status"] = "cancelled".into();
    store(c, wait)
}
fn members(c: &Connection, owner: &str, jid: &str) -> Result<Vec<Value>> {
    fetch_many(
        c,
        "SELECT o.doc FROM context_forks f JOIN objects o ON o.kind='run' AND o.id=f.rid AND o.owner=f.owner WHERE f.owner=? AND f.join_id=? ORDER BY f.ordinal",
        [owner, jid],
    )
}

pub(super) fn register(c: &Connection, run: &mut Value, request: &Value) -> Result<Value> {
    let owner = field(run, "owner")?;
    let sid = field(run, "session_id")?;
    let rid = field(run, "id")?;
    let agent = field(run, "agent_id")?;
    let gid = field(request, "group")?;
    let mid = current(c, owner, sid)?.and_then(|m| m["matter_id"].as_str().map(str::to_owned));
    let stmt = c.prepare(
        "SELECT child_sid,mid,parent_sid,expires,join_id,parent_run
        FROM context_forks WHERE owner=? AND agent=? AND gid=? ORDER BY ordinal",
    )?;
    let rows = stmt.query_map([owner, agent, gid], |r| {
        Ok((
            r.get::<_, String>(0)?,
            r.get::<_, Option<String>>(1)?,
            r.get::<_, String>(2)?,
            r.get::<_, i64>(3)?,
            r.get::<_, Option<String>>(4)?,
            r.get::<_, String>(5)?,
        ))
    })?;
    let mut children = vec![];
    let mut existing = None;
    let mut deadline = now(c)? + LIFETIME;
    for row in rows {
        let (child, recipient, parent, expires, joined, origin) = row?;
        if recipient != mid || (mid.is_none() && parent != sid) {
            return Err(StoreError::NotFound);
        }
        // A later user message cannot silently take over the original
        // host's reply slot or remove the required authorization step.
        if origin != rid
            && request["action"] != "cancel"
            && load(c, owner, "run", &origin)?["inputs"]
                .as_array()
                .is_some_and(|inputs| inputs.iter().any(|v| v["context_join_gate"] == true))
        {
            return Err(conflict(
                "scope_denied: hosted return belongs to another input",
            ));
        }
        if request["child_session_ids"]
            .as_array()
            .is_some_and(|a| !a.iter().any(|v| v == &child))
        {
            continue;
        }
        if let Some(jid) = joined {
            if existing.as_ref().is_some_and(|old| old != &jid) {
                return Err(conflict("multiple joins selected"));
            }
            existing = Some(jid);
        }
        deadline = deadline.min(expires);
        children.push(child);
    }
    if children.is_empty()
        || request["child_session_ids"]
            .as_array()
            .is_some_and(|a| a.len() != children.len())
    {
        return Err(StoreError::NotFound);
    }
    if request["action"] == "cancel" {
        let mut wait = get(c, owner, &existing.ok_or(StoreError::NotFound)?)?;
        if wait["child_session_ids"] != json!(children) {
            return Err(conflict("cancel requires the full wait"));
        }
        cancel(c, &mut wait)?;
        return Ok(json!({"group":gid,"join_id":wait["join_id"],"status":"cancelled"}));
    }
    if existing.is_some() || run["context_wait"].is_object() {
        return Err(conflict("already waiting"));
    }
    if let Some(until) = request["until"].as_str() {
        deadline = deadline.min(
            chrono::DateTime::parse_from_rfc3339(until)
                .map_err(|_| invalid("invalid deadline"))?
                .timestamp(),
        );
    }
    if deadline <= now(c)? {
        return Err(conflict("budget_exhausted"));
    }
    let gated = run["inputs"]
        .as_array()
        .is_some_and(|a| a.iter().any(|e| e["context_join_gate"] == true));
    if gated && (mid.is_none() || run["inputs"].as_array().is_none_or(|a| a.len() != 1)) {
        return Err(conflict(
            "scope_denied: hosted joins require one Matter input",
        ));
    }
    let jid = id("join");
    for child in &children {
        if c.execute("UPDATE context_forks SET route='join',join_id=?,expires=? WHERE owner=? AND child_sid=? AND route='open'",
            params![jid,deadline,owner,child])?!=1 {return Err(conflict("branch already routed"))}
    }
    let wait = json!({"owner":owner,"agent_id":agent,"matter_id":mid,"parent_session_id":sid,"parent_run_id":rid,
        "parent_event_id":run["input"]["id"],"join_id":jid,"group":gid,"child_session_ids":children,
        "deadline":deadline,"status":"waiting","hosted":gated});
    c.execute("INSERT INTO context_waits(join_id,owner,agent,parent_run,deadline,state,doc) VALUES(?,?,?,?,?,'waiting',?)",
        params![jid,owner,agent,rid,deadline,wait.to_string()])?;
    let mut receipt = json!({"group":gid,"child_session_ids":children,"join_id":jid,"status":"waiting","deadline":deadline});
    for key in ["cut", "cut_seq", "prefix_hash"] {
        if let Some(v) = request.get(key) {
            receipt[key] = v.clone()
        }
    }
    run["context_wait"] = receipt.clone();
    prepare(c, wait)?;
    Ok(receipt)
}

fn prepare(c: &Connection, mut wait: Value) -> Result<()> {
    if wait["status"] != "waiting" {
        return Ok(());
    }
    let owner = field(&wait, "owner")?;
    let jid = field(&wait, "join_id")?;
    let deadline = wait["deadline"]
        .as_i64()
        .ok_or_else(|| invalid("missing deadline"))?;
    let due = now(c)? >= deadline;
    let mut references = vec![];
    for mut r in members(c, owner, jid)? {
        if !delivery::terminal(&r["status"]) {
            if !due {
                return Ok(());
            }
            stop(c, &mut r, "branch timeout")?;
        }
        let state = if r["finished_us"]
            .as_i64()
            .is_some_and(|n| n >= deadline * 1_000_000)
            || r["stop_reason"] == "branch timeout"
        {
            "timeout"
        } else if r["status"] == "completed" {
            "ready"
        } else {
            r["status"].as_str().unwrap_or("failed")
        };
        let eid = format!(
            "result-{:x}",
            Sha256::digest(
                json!([
                    owner,
                    wait["agent_id"],
                    wait["matter_id"],
                    wait["parent_session_id"],
                    jid,
                    r["session_id"]
                ])
                .to_string()
            )
        );
        references.push(json!({"session_id":r["session_id"],"mode":r["context_branch"]["mode"],"state":state,"result_ref":r["id"],"result_id":eid}));
    }
    if references.is_empty() {
        return Err(conflict("missing join members"));
    }
    let eid = format!(
        "join-{:x}",
        Sha256::digest(json!([owner, wait["group"], jid]).to_string())
    );
    create(
        c,
        owner,
        "event",
        &eid,
        None,
        json!({"type":"context.joined","source":"loom","join_id":jid,"group":wait["group"],
       "parent_event_id":wait["parent_event_id"],"parent_run_id":wait["parent_run_id"],"context_join_gate":wait["hosted"],
       "matter_id":wait["matter_id"],"agent_id":wait["agent_id"],"results":references}),
    )?;
    wait["event_id"] = json!(eid);
    wait["delivery_id"] = json!(id("del"));
    wait["status"] = "ready".into();
    store(c, &wait)
}

pub(in crate::store) fn finished(c: &Connection, run: &Value) -> Result<()> {
    let owner = field(run, "owner")?;
    if let Some(jid) = run["context_wait"]["join_id"].as_str() {
        let mut wait = get(c, owner, jid)?;
        if run["status"] == "completed" {
            prepare(c, wait)?
        } else if wait["status"] == "waiting" {
            cancel(c, &mut wait)?
        } else if wait["status"] == "ready" {
            wait["status"] = "unclaimed".into();
            store(c, &wait)?
        }
    }
    if run["context_branch"].is_object() {
        let (jid, promotion): (Option<String>, Option<String>) = c.query_row(
            "SELECT join_id,promotion FROM context_forks WHERE owner=? AND rid=?",
            [owner, field(run, "id")?],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )?;
        if let Some(jid) = jid {
            prepare(c, get(c, owner, &jid)?)?
        } else if let Some(raw) = promotion {
            promote(c, run, &serde_json::from_str(&raw)?)?;
        }
    }
    Ok(())
}

// Only the targeted Run gets a projection, never the event bus or Inbox.
// All fields are untrusted model suggestions. Effects are assigned by us.
pub(in crate::store::matter) fn result_input(
    c: &Connection,
    owner: &str,
    mut event: Value,
) -> Result<Value> {
    let mut results = event["results"]
        .as_array()
        .cloned()
        .ok_or_else(|| invalid("invalid join"))?;
    let current = prompt::agent_for_run(c, owner, field(&event, "agent_id")?, None)?.0;
    for result in &mut results {
        if result["state"] != "ready" {
            continue;
        }
        let r = load(c, owner, "run", field(result, "result_ref")?)?;
        if r["agent_id"] != event["agent_id"]
            || r["context_branch"]["group"] != event["group"]
            || r["session_id"] != result["session_id"]
            || r["status"] != "completed"
        {
            return Err(StoreError::NotFound);
        }
        if current["revision"] != r["agent_revision"] {
            result["state"] = "scope_denied".into();
            continue;
        }
        let raw = r["output"].as_str().unwrap_or("");
        let value = serde_json::from_str::<Value>(raw).unwrap_or_default();
        result["conclusion"] = json!(
            value["conclusion"]
                .as_str()
                .unwrap_or(raw)
                .chars()
                .take(2400)
                .collect::<String>()
        );
        for k in ["assumptions", "used", "pending"] {
            result[k] = value[k]
                .as_array()
                .filter(|v| v.len() <= 32 && value[k].to_string().len() <= 4096)
                .map_or(json!([]), |v| json!(v));
        }
        result["effects"] = json!([]);
    }
    event["content"] = json!(format!(
        "[Internal advisory results. No actions or permissions. Recheck current facts before acting.] {}",
        json!({"parent_event_id":event["parent_event_id"],"results":results})
    ));
    Ok(event)
}

impl Store {
    pub fn context_join(&self, owner: &str, jid: &str) -> Result<Value> {
        self.read(|c| {
            let mut wait = get(c, owner, jid)?;
            if let Some(mid) = wait["matter_id"].as_str() {
                let m = lookup(c, owner, field(&wait, "agent_id")?, mid)?;
                wait["session_id"] = m["session_id"].clone();
                wait["matter_revision"] = m["revision"].clone();
            } else {
                wait["session_id"] = wait["parent_session_id"].clone()
            }
            Ok(wait)
        })
    }
    pub fn release_join(
        &self,
        owner: &str,
        jid: &str,
        body: &Value,
        max_rounds: Option<u64>,
    ) -> Result<Value> {
        keys(
            body,
            &["host_context", "expected_revision", "expected_session_id"],
        )?;
        self.tx(|c| self.release_join_in(c, owner, jid, body, max_rounds))
    }

    fn release_join_in(
        &self,
        c: &Connection,
        owner: &str,
        jid: &str,
        body: &Value,
        max_rounds: Option<u64>,
    ) -> Result<Value> {
        let mut wait = get(c, owner, jid)?;
        if !matches!(wait["status"].as_str(), Some("ready" | "released")) {
            return Err(conflict("join is not ready"));
        }
        let request_hash = format!("{:x}", Sha256::digest(body.to_string()));
        let eid = field(&wait, "event_id")?;
        let agent = field(&wait, "agent_id")?;
        if wait["status"] == "released" {
            if wait["release_hash"] != request_hash {
                return Err(conflict("idempotency_conflict"));
            }
            return if let Some(mid) = wait["matter_id"].as_str() {
                inbox::receipt(c, owner, agent, mid, eid)
            } else {
                Ok(wait["receipt"].clone())
            };
        }
        let parent = load(c, owner, "run", field(&wait, "parent_run_id")?)?;
        if parent["status"] != "completed" || parent["context_wait"]["join_id"] != jid {
            return Err(conflict("parent has not yielded"));
        }
        let mut event = load(c, owner, "event", eid)?;
        if let Some(context) = body.get("host_context") {
            event["host_context"] = context.clone();
            save(c, "event", &event)?;
        }
        let receipt = if let Some(mid) = wait["matter_id"].as_str() {
            let m = lookup(c, owner, agent, mid)?;
            let mut req = body.clone();
            req.as_object_mut().unwrap().remove("host_context");
            req["event_id"] = json!(eid);
            inbox::enqueue_input(c, owner, &m, &req, Some(field(&wait, "delivery_id")?))?;
            self.admit_inbox(c, owner, &m, max_rounds)?;
            inbox::receipt(c, owner, agent, mid, eid)?
        } else {
            let sid = field(&wait, "parent_session_id")?;
            if active(c, owner, sid)? {
                return Err(conflict("parent Session busy"));
            }
            if ensure_current(c, owner, sid).is_err() || current(c, owner, sid)?.is_some() {
                wait["status"] = "unclaimed".into();
                store(c, &wait)?;
                return Ok(wait);
            }
            let input = result_input(c, owner, event)?;
            let r = delivery::apply_delivery(
                self.catalog.as_ref(),
                c,
                owner,
                eid,
                json!({"action":"start_run","target":{"agent_id":agent,"session_id":sid},
                    "goal":parent["goal"],"delivery_contract":parent["delivery_contract"],"result_schema":parent["result_schema"],
                    "agent_snapshot":{"_max_rounds":max_rounds}}),
                None,
                delivery::Admission::Context(&input),
            )?;
            json!({"agent_id":agent,"session_id":sid,"event_id":eid,"delivery_id":r["id"],"run_id":r["run_id"],"state":"accepted"})
        };
        wait["status"] = "released".into();
        wait["delivery_id"] = receipt["delivery_id"].clone();
        wait["release_hash"] = json!(request_hash);
        wait["receipt"] = receipt.clone();
        store(c, &wait)?;
        Ok(receipt)
    }

    pub fn pump_context(&self, max_rounds: Option<u64>) -> Result<usize> {
        let waits=self.read(|c|fetch_many(c,"SELECT j.doc FROM context_waits j WHERE (j.state='waiting' AND j.deadline<=unixepoch())
            OR (j.state='ready' AND CAST(j.doc->>'hosted' AS TEXT) IN ('false','0')
            AND EXISTS(SELECT 1 FROM objects p WHERE p.kind='run' AND p.id=j.parent_run AND p.doc->>'status'='completed')
            AND (j.doc->>'matter_id' IS NOT NULL OR NOT EXISTS(SELECT 1 FROM objects r WHERE r.kind='run'
                AND r.parent=j.doc->>'parent_session_id' AND r.doc->>'status' NOT IN ('completed','cancelled','failed'))))
            ORDER BY j.deadline LIMIT 64",[]))?;
        let mut count = 0;
        for wait in waits {
            let owner = field(&wait, "owner")?;
            let jid = field(&wait, "join_id")?;
            if wait["status"] == "waiting" {
                self.tx(|c| prepare(c, get(c, owner, jid)?))?;
            }
            if wait["hosted"] != true {
                match self.release_join(owner, jid, &json!({}), max_rounds) {
                    Ok(_) => count += 1,
                    Err(StoreError::Conflict(_)) => (),
                    Err(e) => return Err(e),
                }
            }
        }
        let expired=self.read(|c|fetch_many(c,"SELECT o.doc FROM context_forks f JOIN objects o ON o.kind='run' AND o.id=f.rid AND o.owner=f.owner WHERE f.route IN ('open','promote') AND f.expires<=unixepoch() LIMIT 64",[]))?;
        for r in expired {
            self.tx(|c|{
                let owner=field(&r,"owner")?;
                let rid=field(&r,"id")?;
                if c.execute("UPDATE context_forks SET route='closed' WHERE owner=? AND rid=? AND route IN ('open','promote') AND expires<=unixepoch()",[owner,rid])?==1{
                    let mut run=load(c,owner,"run",rid)?;
                    stop(c,&mut run,"branch timeout")?;
                }
                Ok(())
            })?;
        }
        Ok(count)
    }
}

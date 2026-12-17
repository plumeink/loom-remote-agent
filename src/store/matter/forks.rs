//! A fork owns an ordinary Session and Run. The extra rows only decide who
//! may use that Session and where to return its result. No inference here.
use super::*;
use sha2::{Digest, Sha256};
mod joins;
pub(in crate::store) use joins::finished;
pub(super) use joins::result_input;
#[cfg(test)]
mod tests;

const LIFETIME: i64 = 45;
const MAX_CHILDREN: usize = 2;

pub(super) fn descriptor(name: &str) -> Value {
    let string = json!({"type":"string","minLength":1,"maxLength":256});
    let (description, fields, required) = if name == "context.fork" {
        (
            "Explore up to two independent hypotheses from the last closed tool batch. Simulate cannot use tools. Inspect can only review authorized local history. No branch can act or reply. With wait_for_results=true this turn ends after the tool batch and resumes with one result event. Otherwise use context.join with the returned group.",
            json!({"branches":{"type":"array","minItems":1,"maxItems":MAX_CHILDREN,"items":{"type":"object",
         "properties":{"name":string,"task":{"type":"string","minLength":1,"maxLength":4096},"mode":{"type":"string","enum":["simulate","inspect"]}},
         "required":["name","task","mode"],"additionalProperties":false}},
         "refs":{"type":"array","maxItems":32,"items":string},"wait_for_results":{"type":"boolean"}}),
            json!(["branches"]),
        )
    } else {
        (
            "Wait for all or selected children of a group. Registration ends this turn after the current tool batch. Optional until is an RFC3339 deadline. Use action=cancel to cancel a pending wait.",
            json!({"group":string,"action":{"type":"string","enum":["wait","cancel"]},"until":string,
         "child_session_ids":{"type":"array","minItems":1,"maxItems":MAX_CHILDREN,"items":string,"uniqueItems":true}}),
            json!(["group"]),
        )
    };
    json!({"id":name,"source":"builtin","direct":true,"requires_approval":false,"revision":"1","description":description,
       "input_schema":{"type":"object","properties":fields,"required":required,"additionalProperties":false}})
}

pub(in crate::store) fn ensure_independent(c: &Connection, owner: &str, sid: &str) -> Result<()> {
    if c.query_row("SELECT EXISTS(SELECT 1 FROM context_forks WHERE owner=? AND child_sid=? AND route<>'promoted')",
      [owner,sid], |r| r.get::<_,bool>(0))? { return Err(conflict("scope_denied: temporary Session is read-only")) }
    Ok(())
}

pub(in crate::store) fn validate_attempt(
    c: &Connection,
    run: &Value,
    kind: &str,
    body: &Value,
) -> Result<()> {
    let branch = &run["context_branch"];
    if kind == "tool_call"
        && !(branch["mode"] == "inspect"
            && body["tool_id"] == "sessions.history"
            && body["entry"] == "direct")
    {
        return Err(invalid("scope_denied: branch cannot execute this tool"));
    }
    let rid = field(run, "id")?;
    if !c.query_row("SELECT EXISTS(SELECT 1 FROM context_forks WHERE owner=? AND agent=? AND child_sid=? AND rid=? AND route IN ('open','join','promote') AND expires>unixepoch())",
        params![field(run,"owner")?,field(run,"agent_id")?,field(run,"session_id")?,rid],|r|r.get::<_,bool>(0))? {
        return Err(conflict("scope_denied: branch expired or closed"))
    }
    let current =
        prompt::agent_for_run(c, field(run, "owner")?, field(run, "agent_id")?, Some(3))?.0;
    if current["revision"] != run["agent_revision"] {
        return Err(conflict("scope_denied: Agent revision changed"));
    }
    Ok(())
}

// Charge attempts, including retries and synchronous compaction, in the same
// transaction that authorizes sending. Recovery never resets the allowance.
pub(in crate::store) fn reserve_attempt(c: &Connection, run: &Value) -> Result<()> {
    if run["context_branch"].is_null() {
        return Ok(());
    }
    validate_attempt(c, run, "model_call", &Value::Null)?;
    let rid = field(run, "id")?;
    let attempts: i64 = c.query_row(
        "SELECT count(*) FROM run_stream WHERE run_id=? AND event='attempt_started'",
        [rid],
        |r| r.get(0),
    )?;
    let compacts = fetch_many(
        c,
        "SELECT doc FROM objects WHERE kind='compaction_call' AND parent=?",
        [rid],
    )?;
    let calls = compacts
        .iter()
        .map(|v| v["provider_attempts"].as_i64().unwrap_or(0))
        .sum::<i64>();
    if attempts + calls >= 3 {
        return Err(conflict("budget_exhausted"));
    }
    Ok(())
}

struct Prefix {
    cut: i64,
    hash: String,
    rows: Vec<(String, Value)>,
}

// Raw history contains committed user inputs, terminal assistant messages,
// and individual tool receipts. Native provider pairs live in Run.transcript.
// Never inherit the unclosed batch, even if a sibling has already returned.
fn prefix(
    c: &Connection,
    owner: &str,
    sid: &str,
    run: Option<&Value>,
    limit: Option<usize>,
) -> Result<Prefix> {
    let stmt =
        c.prepare("SELECT seq,origin,doc FROM history WHERE owner=? AND session=? ORDER BY seq")?;
    let rows = stmt.query_map([owner, sid], |row| {
        Ok((
            row.get::<_, i64>(0)?,
            row.get::<_, String>(1)?,
            row.get::<_, String>(2)?,
        ))
    })?;
    let mut cut = 0;
    let mut material = vec![];
    let mut digest = Sha256::new();
    let mut previous_batch = None;
    let mut closed = false;
    for row in rows {
        let (seq, origin, raw) = row?;
        let item: Value = serde_json::from_str(&raw)?;
        let batch = (item["role"] == "tool").then(|| json!([item["run_id"], item["step"]]));
        if limit == Some(material.len()) {
            if batch.is_some() && batch == previous_batch {
                return Err(invalid("cut bisects a tool batch"));
            }
            break;
        }
        let current = run.is_some_and(|r| item["run_id"] == r["id"] && item["step"] == r["step"]);
        if limit.is_some()
            && batch.is_some()
            && let Some(rid) = item["run_id"].as_str()
        {
            let origin_run = load(c, owner, "run", rid)?;
            if !delivery::terminal(&origin_run["status"]) && origin_run["step"] == item["step"] {
                return Err(invalid("cut includes a tool batch still in progress"));
            }
        }
        if current || (batch.is_some() && !delivery::terminal(&item["status"])) {
            if limit.is_some() {
                return Err(invalid("cut includes unfinished tool work"));
            }
            break;
        }
        previous_batch = batch;
        closed |= item["role"] == "assistant" || item["role"] == "tool";
        let mut safe = item;
        if run.is_some()
            && let Some(m) = safe.as_object_mut()
        {
            m.remove("event");
            m.remove("delivery_id");
            m.remove("reply_id");
            m.remove("reasoning_content");
        }
        digest.update(json!([seq, origin, safe]).to_string());
        material.push((origin, safe));
        cut = seq;
    }
    if run.is_some() && !closed {
        material.clear();
        cut = 0;
        digest = Sha256::new();
    }
    Ok(Prefix {
        cut,
        hash: format!("{:x}", digest.finalize()),
        rows: material,
    })
}
pub(in crate::store) fn manual_cut(
    c: &Connection,
    owner: &str,
    sid: &str,
    at: usize,
) -> Result<(i64, String)> {
    let p = prefix(c, owner, sid, None, Some(at))?;
    Ok((p.cut, p.hash))
}

impl Store {
    pub fn ensure_independent_session(&self, owner: &str, sid: &str) -> Result<()> {
        self.read(|c| ensure_independent(c, owner, sid))
    }
    pub(super) fn context_action(
        &self,
        c: &Connection,
        run: &mut Value,
        call: &Value,
    ) -> Result<Value> {
        let owner = field(run, "owner")?;
        let sid = field(run, "session_id")?;
        let agent = field(run, "agent_id")?;
        let rid = field(run, "id")?;
        ensure_current(c, owner, sid)?;
        if call["step"] != run["step"]
            || call["parent_id"].is_string()
            || run["context_branch"].is_object()
        {
            return Err(conflict(
                "scope_denied: only direct calls on the active parent are allowed",
            ));
        }
        let current = current(c, owner, sid)?;
        let mid = current
            .as_ref()
            .map(|m| field(m, "matter_id"))
            .transpose()?;
        if let Some(m) = current.as_ref() {
            if m["agent_id"] != agent
                || (run["matter_id"].is_string() && run["matter_id"] != m["matter_id"])
                || (run["matter_revision"].is_number() && run["matter_revision"] != m["revision"])
            {
                return Err(conflict("stale_head"));
            }
        } else if run["matter_id"].is_string() {
            return Err(conflict("stale_head"));
        }
        let args = &call["arguments"];
        let name = field(call, "tool_id")?;
        if !jsonschema::is_valid(&descriptor(name)["input_schema"], args) {
            return Err(invalid("invalid context request"));
        }
        let request = if name == "context.fork" {
            if run["agent_snapshot"]["context_plugin"].is_string() {
                return Err(conflict(
                    "scope_denied: custom context selection cannot be inherited",
                ));
            }
            let specs = args["branches"].as_array().unwrap();
            let prior: i64 = c.query_row(
                "SELECT count(*) FROM context_forks WHERE parent_run=?",
                [rid],
                |r| r.get(0),
            )?;
            if prior as usize + specs.len() > MAX_CHILDREN {
                return Err(conflict("budget_exhausted"));
            }
            let p = prefix(c, owner, sid, Some(run), None)?;
            let gid = id("group");
            let expires = now(c)? + LIFETIME;
            let mut children = Vec::new();
            for (ordinal, spec) in specs.iter().enumerate() {
                let mode = field(spec, "mode")?;
                let task = text(spec, "task", 4096)?;
                let title = text(spec, "name", 256)?;
                if mode == "inspect"
                    && !call["directory"].as_array().is_some_and(|d| {
                        d.iter()
                            .any(|t| t["source"] == "builtin" && t["id"] == "sessions.history")
                    })
                {
                    return Err(conflict(
                        "scope_denied: inspect requires authorized sessions.history",
                    ));
                }
                let scope = format!(
                    "{:x}",
                    Sha256::digest(
                        json!([
                            owner,
                            agent,
                            run["agent_revision"],
                            mode,
                            p.hash,
                            args["refs"]
                        ])
                        .to_string()
                    )
                );
                let child = create_session_in(
                    c,
                    owner,
                    json!({"agent_id":agent,"title":title,"parent_session_id":sid,
                    "cut_seq":p.cut,"prefix_hash":p.hash,"workspaces":[],"services":[]}),
                )?;
                let child_sid = field(&child, "id")?;
                for (origin, item) in &p.rows {
                    append_history(c, owner, child_sid, origin, item)?;
                }
                let background = if p.cut == 0 {
                    run["inputs"]
                        .as_array()
                        .into_iter()
                        .flatten()
                        .map(delivery::event_content)
                        .collect::<Vec<_>>()
                } else {
                    vec![]
                };
                let instruction = json!({"task":task,"mode":mode,"references":args["refs"],"background":background});
                let task_event = create(
                    c,
                    owner,
                    "event",
                    &id("evt"),
                    None,
                    json!({"type":"context.task","source":"loom",
                    "content":format!("[Private hypothetical investigation] {instruction}")}),
                )?;
                let cap = run["agent_snapshot"]["_max_rounds"]
                    .as_u64()
                    .unwrap_or(3)
                    .min(3);
                let d = delivery::apply_delivery(
                    self.catalog.as_ref(),
                    c,
                    owner,
                    field(&task_event, "id")?,
                    json!({"action":"start_run","target":{"agent_id":agent,"session_id":child_sid},"agent_snapshot":{"_max_rounds":cap}}),
                    None,
                    delivery::Admission::Context(&task_event),
                )?;
                let child_rid = field(&d, "run_id")?;
                let mut child_run = load(c, owner, "run", child_rid)?;
                if child_run["agent_revision"] != run["agent_revision"] {
                    return Err(conflict("scope_denied: Agent changed"));
                }
                child_run["agent_snapshot"]["model"] = run["agent_snapshot"]["model"].clone();
                child_run["agent_snapshot"]["_matter"] = run["agent_snapshot"]["_matter"].clone();
                child_run["context_branch"] = json!({"mode":mode,"group":gid,"scope_hash":scope,"expires":expires,"parent_run_id":rid});
                save(c, "run", &child_run)?;
                c.execute("INSERT INTO context_forks(child_sid,owner,agent,parent_sid,parent_run,mid,gid,op,ordinal,rid,expires,route) VALUES(?,?,?,?,?,?,?,?,?,?,?,'open')",
                    params![child_sid,owner,agent,sid,rid,mid,gid,field(call,"id")?,ordinal as i64,child_rid,expires])?;
                emit(
                    c,
                    owner,
                    "branch.created",
                    json!({"parent_session_id":sid,"session_id":child_sid,"cut_seq":p.cut,"group":gid}),
                )?;
                children.push(child_sid.to_owned());
            }
            let receipt = json!({"group":gid,"child_session_ids":children,"cut":format!("{sid}@{}",p.cut),"cut_seq":p.cut,
                  "prefix_hash":p.hash,"status":"accepted","expires":expires});
            if args["wait_for_results"] != true {
                return Ok(receipt);
            }
            receipt
        } else {
            args.clone()
        };
        joins::register(c, run, &request)
    }

    pub fn promote_context(&self, owner: &str, agent: &str, args: &Value) -> Result<Value> {
        keys(args, &["session_id", "matter_id", "title", "goal"])?;
        let sid = text(args, "session_id", 200)?;
        let mid = text(args, "matter_id", 160)?;
        text(args, "title", 256)?;
        text(args, "goal", 16384)?;
        if !mid
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'.' | b'-'))
            || matches!(mid, "." | "..")
        {
            return Err(invalid("invalid matter_id"));
        }
        self.tx(|c| reserve_promotion(c, owner, agent, sid, mid, args))
    }
}

fn reserve_promotion(
    c: &Connection,
    owner: &str,
    agent: &str,
    sid: &str,
    mid: &str,
    args: &Value,
) -> Result<Value> {
    let row=c.query_row("SELECT route,promotion,rid FROM context_forks WHERE child_sid=? AND owner=? AND agent=?",
              [sid,owner,agent],|r|Ok((r.get::<_,String>(0)?,r.get::<_,Option<String>>(1)?,r.get::<_,String>(2)?))).optional()?.ok_or(StoreError::NotFound)?;
    if let Some(prior) = row.1 {
        if serde_json::from_str::<Value>(&prior)? != *args {
            return Err(conflict("idempotency_conflict"));
        }
        if row.0 == "promoted" {
            return lookup(c, owner, agent, mid);
        }
        if row.0 != "promote" {
            return Err(conflict("promotion is no longer available"));
        }
    } else {
        if c.query_row("SELECT EXISTS(SELECT 1 FROM matters WHERE owner=? AND agent=? AND mid=?)
                  OR EXISTS(SELECT 1 FROM context_forks WHERE owner=? AND agent=? AND route='promote' AND json_extract(promotion,'$.matter_id')=?)",
                    [owner,agent,mid,owner,agent,mid],|r|r.get::<_,bool>(0))?{
                    return Err(conflict("Matter already exists"))
                }
        if c.execute("UPDATE context_forks SET route='promote',promotion=? WHERE owner=? AND agent=? AND child_sid=? AND route='open' AND expires>unixepoch()",
                    params![args.to_string(),owner,agent,sid])?!=1{return Err(conflict("branch already routed or expired"))}
    }
    let r = load(c, owner, "run", &row.2)?;
    if delivery::terminal(&r["status"]) {
        return promote(c, &r, args);
    }
    Ok(json!({"status":"pending","session_id":sid,"matter_id":mid,"agent_id":agent}))
}

fn promote(c: &Connection, run: &Value, request: &Value) -> Result<Value> {
    let owner = field(run, "owner")?;
    let agent = field(run, "agent_id")?;
    let sid = field(run, "session_id")?;
    if active(c, owner, sid)? {
        return Err(conflict("branch is still active"));
    }
    let current = prompt::agent_for_run(c, owner, agent, None)?.0;
    if current["revision"] != run["agent_revision"]
        || run["status"] != "completed"
        || run["finished_us"]
            .as_i64()
            .zip(run["context_branch"]["expires"].as_i64())
            .is_some_and(|(us, until)| us >= until * 1_000_000)
    {
        c.execute(
            "UPDATE context_forks SET route='closed' WHERE child_sid=? AND route='promote'",
            [sid],
        )?;
        return Ok(
            json!({"status":"conflict","reason":"scope_denied","session_id":sid,"matter_id":request["matter_id"]}),
        );
    }
    if c.execute("UPDATE context_forks SET route='promoted' WHERE owner=? AND agent=? AND child_sid=? AND route='promote'",
          [owner,agent,sid])?!=1{return Err(conflict("branch already routed"))}
    bind(c, owner, agent, request)
}

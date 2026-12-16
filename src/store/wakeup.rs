//! A wakeup is an Agent-scoped, revisioned timer. Only the host can deliver it.
use super::*;
use chrono::{DateTime, SecondsFormat, Utc};

const MAX_KEY: usize = 160;
const MAX_REASON: usize = 2048;

#[cfg(test)]
mod tests;

fn invalid(message: &str) -> StoreError {
    StoreError::Invalid(message.into())
}

pub(super) fn single_input(run: &Value) -> bool {
    let input = &run["input"];
    input["source"] == "loom" && input["type"] == "wakeup.due" && input["separate_run"] == true
}

fn find(c: &Connection, owner: &str, agent: &str, key: &str) -> Result<Option<Value>> {
    let doc: Option<String> = c
        .query_row(
            "SELECT doc FROM wakeups WHERE owner=? AND agent=? AND name=?",
            [owner, agent, key],
            |row| row.get(0),
        )
        .optional()?;
    Ok(doc.map(|s| serde_json::from_str(&s)).transpose()?)
}

fn schedule(c: &Connection, owner: &str, sid: &str, request: &Value) -> Result<Value> {
    super::matter::ensure_current(c, owner, sid)?;
    let session = load(c, owner, "session", sid)?;
    let agent = field(&session, "agent_id")?;
    let key = field(request, "key")?;
    if key.trim() != key || key.contains(char::is_control) || key.chars().count() > MAX_KEY {
        return Err(invalid("invalid wakeup key"));
    }
    if request
        .as_object()
        .ok_or_else(|| invalid("expected wakeup parameters"))?
        .keys()
        .any(|k| {
            !matches!(
                k.as_str(),
                "key" | "at" | "reason" | "expected_revision" | "separate_run"
            )
        })
    {
        return Err(invalid("unexpected wakeup field"));
    }
    let separate = match request.get("separate_run") {
        None => false,
        Some(Value::Bool(v)) => *v,
        _ => return Err(invalid("separate_run must be boolean")),
    };
    let expected = match request.get("expected_revision") {
        Some(v) => v
            .as_i64()
            .filter(|n| *n > 0)
            .ok_or_else(|| invalid("expected_revision must be a positive integer"))?,
        None => 0,
    };
    let at = match request.get("at") {
        Some(Value::Null) => None,
        Some(Value::String(t)) => Some(
            DateTime::parse_from_rfc3339(t)
                .map_err(|_| invalid("at must include an RFC 3339 time zone"))?
                .with_timezone(&Utc),
        ),
        _ => {
            return Err(invalid(
                "at must be an RFC 3339 timestamp or null to cancel",
            ));
        }
    };
    let reason = match request.get("reason") {
        Some(v) => v
            .as_str()
            .filter(|s| {
                !s.trim().is_empty() && !s.contains('\0') && s.chars().count() <= MAX_REASON
            })
            .ok_or_else(|| invalid("invalid wakeup reason"))?,
        None => "Recheck this reminder against the latest context.",
    };
    let due_at = at.map(|t| t.to_rfc3339_opts(SecondsFormat::AutoSi, true));
    let intent = json!({"session_id":sid, "at":due_at, "reason":reason,"separate_run":separate});
    let mut current = find(c, owner, agent, key)?.unwrap_or(Value::Null);
    if !current.is_null() && current["session_id"] != sid {
        return Err(StoreError::Conflict(
            "wakeup key belongs to another Session".into(),
        ));
    }

    // One transition can follow any given revision. Replay old requests even
    // after further edits or delivery, without rolling the current state back.
    let key_rev = json!([agent, key, expected]).to_string();
    let revision = current["revision"].as_i64().unwrap_or_default();
    if revision != expected {
        match replay(c, owner, "wakeup", Some(&key_rev), &intent) {
            Ok(Some(saved)) => {
                let original: Value = serde_json::from_str(&saved)?;
                if current != original {
                    current["original_receipt"] = original;
                }
                return Ok(current);
            }
            Ok(None) | Err(StoreError::Conflict(_)) => {
                return Err(StoreError::Conflict(format!(
                    "wakeup revision conflict: current revision={revision}, state={}, due_at={}",
                    current["state"], current["due_at"]
                )));
            }
            Err(e) => return Err(e),
        }
    }
    if at.is_none() && current["state"] != "scheduled" {
        return Err(StoreError::Conflict(
            "only a scheduled wakeup can be cancelled".into(),
        ));
    }
    // The DB clock is shared by all replicas and operates in whole seconds.
    // Round sub-second timestamps up so a reminder is never delivered early.
    let due = at.map(|t| t.timestamp() + i64::from(t.timestamp_subsec_nanos() > 0));
    if let Some(t) = due
        && t <= now(c)?
    {
        return Err(invalid("wakeup must be in the future"));
    }
    let wid = current["wakeup_id"]
        .as_str()
        .map(str::to_owned)
        .unwrap_or_else(|| id("wake"));
    let doc = json!({
        "wakeup_id":wid, "wakeup_key":key, "agent_id":agent, "session_id":sid,
        "revision":revision+1, "state":if at.is_some() {"scheduled"} else {"cancelled"},
        "due_at":due_at, "reason":reason, "separate_run":separate
    });
    c.execute(
        "INSERT INTO wakeups(owner,agent,name,id,revision,due,doc)
        VALUES(?,?,?,?,?,?,?) ON CONFLICT(owner,agent,name) DO UPDATE SET
        revision=excluded.revision,due=excluded.due,doc=excluded.doc",
        params![owner, agent, key, wid, revision + 1, due, doc.to_string()],
    )?;
    remember(
        c,
        owner,
        "wakeup",
        Some(&key_rev),
        &intent,
        &doc.to_string(),
    )?;
    Ok(doc)
}

impl Store {
    pub(crate) fn wakeup_schema() -> Value {
        json!({"type":"object","additionalProperties":false,"required":["key","at"],"properties":{
            "key":{"type":"string","minLength":1,"maxLength":MAX_KEY},
            "at":{"type":["string","null"],"format":"date-time"},
            "reason":{"type":"string","minLength":1,"maxLength":MAX_REASON},
            "expected_revision":{"type":"integer","minimum":1}
        }})
    }

    pub(crate) fn wakeup_http_schema() -> Value {
        let mut schema = Self::wakeup_schema();
        schema["properties"]["separate_run"] = json!({"type":"boolean","default":false,
            "description":"Wait for the Session to be idle, then start a Run with this reminder as its only input."});
        schema
    }

    pub fn wakeup(&self, owner: &str, sid: &str, key: &str) -> Result<Value> {
        self.read(|c| {
            let session = load(c, owner, "session", sid)?;
            find(c, owner, field(&session, "agent_id")?, key)?
                .filter(|v| v["session_id"] == sid)
                .ok_or(StoreError::NotFound)
        })
    }

    pub fn set_wakeup(&self, owner: &str, sid: &str, request: &Value) -> Result<Value> {
        self.tx(|c| schedule(c, owner, sid, request))
    }

    pub fn set_wakeup_tool(&self, w: &Work, cid: &str) -> Result<Value> {
        self.tx(|c| {
            let run = work::run_for_lease(c, w)?;
            let owner = field(&run, "owner")?;
            let mut call = load(c, owner, "tool_call", cid)?;
            if call["run_id"] != run["id"] || call["tool_id"] != "set_wakeup" {
                return Err(StoreError::NotFound);
            }
            if call["status"] == "completed" {
                return Ok(call["result"].clone());
            }
            if call["status"] != "pending" {
                return Err(StoreError::Conflict("wakeup call is not pending".into()));
            }
            if call["arguments"].get("separate_run").is_some() {
                return Err(invalid("separate_run is a host-only option"));
            }
            let receipt = schedule(c, owner, field(&run, "session_id")?, &call["arguments"])?;
            call["status"] = json!("completed");
            call["result"] = receipt.clone();
            save(c, "tool_call", &call)?;
            work::tool_history(c, owner, &run, &call, &receipt)?;
            Ok(receipt)
        })
    }

    pub fn deliver_due_wakeups(&self, max_rounds: Option<u64>) -> Result<usize> {
        let candidates = self.read(|c| {
            fetch_many(
                c,
                "SELECT doc FROM wakeups WHERE due<=unixepoch() ORDER BY due,id LIMIT 32",
                [],
            )
        })?;
        let mut delivered = 0;
        for candidate in candidates {
            let wid = field(&candidate, "wakeup_id")?;
            let rev = candidate["revision"]
                .as_i64()
                .ok_or_else(|| invalid("invalid wakeup revision"))?;
            match self.deliver_wakeup(wid, rev, max_rounds) {
                Ok(true) => delivered += 1,
                Ok(false) => {}
                Err(e) => {
                    // Preserve the original due_at, but defer this failed attempt
                    // so one unavailable target cannot block the next batch.
                    self.tx(|c| {
                        c.execute("UPDATE wakeups SET due=unixepoch()+10 WHERE id=? AND revision=? AND due<=unixepoch()",
                            params![wid,rev])?;
                        Ok(())
                    })?;
                    eprintln!("wakeup {wid} revision {rev} delivery deferred: {e}");
                }
            }
        }
        Ok(delivered)
    }

    fn deliver_wakeup(&self, wid: &str, rev: i64, max_rounds: Option<u64>) -> Result<bool> {
        self.tx(|c| {
            // The scan is only a hint. A concurrent edit, cancellation or
            // delivery wins if it committed before this admission transaction.
            let row: Option<(String, String)> = c
                .query_row(
                    "SELECT owner,doc FROM wakeups WHERE id=? AND revision=? AND due<=unixepoch()",
                    params![wid, rev],
                    |row| Ok((row.get(0)?, row.get(1)?)),
                )
                .optional()?;
            let Some((owner, raw)) = row else {
                return Ok(false);
            };
            let mut doc: Value = serde_json::from_str(&raw)?;
            let separate = doc["separate_run"] == true;
            let sid = field(&doc, "session_id")?;
            // Check and admit in the same transaction. The indexed retry
            // time can move without changing the promised time or revision.
            // A normal timer must also wait while a single-input Run is live.
            let blocked = c.query_row(
                "SELECT EXISTS(SELECT 1 FROM objects WHERE owner=? AND kind='run' AND parent=?
                 AND json_extract(doc,'$.status') NOT IN ('completed','failed','cancelled')
                 AND (?=1 OR (json_extract(doc,'$.input.type')='wakeup.due'
                    AND CAST(json_extract(doc,'$.input.separate_run') AS TEXT) IN ('1','true'))))",
                params![owner, sid, i64::from(separate)],
                |row| row.get::<_, bool>(0),
            )?;
            if blocked {
                c.execute(
                    "UPDATE wakeups SET due=unixepoch()+1 WHERE id=? AND revision=?",
                    params![wid, rev],
                )?;
                return Ok(false);
            }
            let body = json!({
                "wakeup_id":wid,"wakeup_key":doc["wakeup_key"],"revision":rev,
                "agent_id":doc["agent_id"],"session_id":doc["session_id"],
                "due_at":doc["due_at"],"content":doc["reason"],"separate_run":separate
            });
            let event = emit(c, &owner, "wakeup.due", body)?;
            let target = json!({"session_id":doc["session_id"],"agent_id":doc["agent_id"]});
            let delivery =
                self.deliver_to_session(c, &event, target, &format!("{wid}:{rev}"), max_rounds)?;
            doc["state"] = "delivered".into();
            doc["event_id"] = event["id"].clone();
            doc["delivery_id"] = delivery["id"].clone();
            doc["run_id"] = delivery["run_id"].clone();
            c.execute(
                "UPDATE wakeups SET doc=?,due=NULL WHERE id=? AND revision=?",
                params![doc.to_string(), wid, rev],
            )?;
            Ok(true)
        })
    }
}

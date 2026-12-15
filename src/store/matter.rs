//! Stable, owner- and Agent-scoped bindings. A Matter keeps its Inbox through a
//! Session change. No business semantics are inferred from a title or message.
use super::*;
mod inbox;
mod models;
#[cfg(test)]
mod tests;
mod tools;

pub(super) use models::select_model;
pub(crate) use tools::{NAMES, descriptor};

fn invalid(msg: &str) -> StoreError {
    StoreError::Invalid(msg.into())
}
fn conflict(msg: &str) -> StoreError {
    StoreError::Conflict(msg.into())
}
fn keys(body: &Value, allowed: &[&str]) -> Result<()> {
    if body
        .as_object()
        .is_none_or(|m| m.keys().any(|k| !allowed.contains(&k.as_str())))
    {
        return Err(invalid("unexpected field in Matter request"));
    }
    Ok(())
}
fn text<'a>(body: &'a Value, key: &str, max: usize) -> Result<&'a str> {
    let value = field(body, key)?;
    if value.trim().is_empty() || value.contains('\0') || value.chars().count() > max {
        return Err(invalid(&format!("invalid {key}")));
    }
    Ok(value)
}
fn lookup(c: &Connection, owner: &str, agent: &str, mid: &str) -> Result<Value> {
    let raw: String = c
        .query_row(
            "SELECT doc FROM matters WHERE owner=? AND agent=? AND mid=?",
            [owner, agent, mid],
            |r| r.get(0),
        )
        .optional()?
        .ok_or(StoreError::NotFound)?;
    Ok(serde_json::from_str(&raw)?)
}
fn current(c: &Connection, owner: &str, sid: &str) -> Result<Option<Value>> {
    let raw: Option<String> = c
        .query_row(
            "SELECT doc FROM matters WHERE owner=? AND sid=?",
            [owner, sid],
            |r| r.get(0),
        )
        .optional()?;
    Ok(raw.map(|s| serde_json::from_str(&s)).transpose()?)
}
fn active(c: &Connection, owner: &str, sid: &str) -> Result<bool> {
    Ok(c.query_row(
        "SELECT EXISTS(SELECT 1 FROM objects WHERE owner=? AND kind='run' AND parent=?
            AND json_extract(doc,'$.status') NOT IN ('completed','cancelled','failed'))",
        [owner, sid],
        |r| r.get(0),
    )?)
}
fn target(
    c: &Connection,
    owner: &str,
    agent: &str,
    request: &Value,
    title: &str,
) -> Result<String> {
    let sid = if request.get("session_id").is_some() {
        let sid = field(request, "session_id")?;
        let session = load(c, owner, "session", sid)?;
        if session["agent_id"] != agent {
            return Err(StoreError::NotFound);
        }
        sid.to_owned()
    } else {
        let session = create_session_in(c, owner, json!({"agent_id":agent,"title":title}))?;
        field(&session, "id")?.to_owned()
    };
    if current(c, owner, &sid)?.is_some() {
        return Err(conflict("Session already serves a Matter"));
    }
    // Claiming the reception Session releases its occasion for the next new subject.
    c.execute(
        "DELETE FROM oi_occasions WHERE owner=? AND sid=?",
        [owner, &sid],
    )?;
    Ok(sid)
}
fn bind(c: &Connection, owner: &str, agent: &str, request: &Value) -> Result<Value> {
    keys(request, &["matter_id", "session_id", "title", "goal"])?;
    let mid = text(request, "matter_id", 160)?;
    if !mid
        .bytes()
        .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'.' | b'-'))
        || matches!(mid, "." | "..")
    {
        return Err(invalid("invalid matter_id"));
    }
    let title = text(request, "title", 256)?;
    let goal = text(request, "goal", 16384)?;
    let op = format!("matter.bind:{agent}");
    if replay(c, owner, &op, Some(mid), request)?.is_some() {
        return lookup(c, owner, agent, mid);
    }
    let sid = target(c, owner, agent, request, title)?;
    let doc = json!({"agent_id":agent,"matter_id":mid,"title":title,"goal":goal,"session_id":sid,
        "revision":1,"created_at":now(c)?});
    c.execute(
        "INSERT INTO matters(owner,agent,mid,sid,doc) VALUES(?,?,?,?,?)",
        params![owner, agent, mid, sid, doc.to_string()],
    )?;
    remember(c, owner, &op, Some(mid), request, &sid)?;
    Ok(doc)
}
impl Store {
    pub fn bind_matter(&self, owner: &str, agent: &str, request: &Value) -> Result<Value> {
        self.tx(|c| bind(c, owner, agent, request))
    }
    pub fn matters(&self, owner: &str, agent: &str, mid: Option<&str>) -> Result<Value> {
        self.read(|c| {
            if let Some(mid) = mid {
                return lookup(c, owner, agent, mid);
            }
            Ok(Value::Array(fetch_many(
                c,
                "SELECT doc FROM matters WHERE owner=? AND agent=? ORDER BY mid",
                [owner, agent],
            )?))
        })
    }
    pub fn handoff_matter(
        &self,
        owner: &str,
        agent: &str,
        mid: &str,
        request: &Value,
    ) -> Result<Value> {
        keys(request, &["session_id", "expected_revision"])?;
        let rev = request["expected_revision"]
            .as_i64()
            .filter(|&n| n > 0)
            .ok_or_else(|| invalid("expected_revision must be positive"))?;
        self.tx(|c|{
            let mut matter=lookup(c,owner,agent,mid)?;
            let op=format!("matter.handoff:{agent}:{mid}");
            let key=rev.to_string();
            if replay(c,owner,&op,Some(&key),request)?.is_some(){return Ok(matter)}
            if matter["revision"]!=rev{return Err(conflict("Matter revision has changed"))}
            let old=field(&matter,"session_id")?;
            if active(c,owner,old)? {return Err(conflict("current Session has an unfinished Run"))}
            let sid=target(c,owner,agent,request,field(&matter,"title")?)?;
            if active(c,owner,&sid)?{return Err(conflict("next Session has an unfinished Run"))}
            matter["previous_session_id"]=json!(old);
            matter["session_id"]=json!(sid);
            matter["revision"]=json!(rev+1);
            c.execute("UPDATE matters SET sid=?,doc=? WHERE owner=? AND agent=? AND mid=?",params![sid,matter.to_string(),owner,agent,mid])?;
            // Accepted inputs remain in their original history. Only unread items move.
            let entries=fetch_many(c,"SELECT doc FROM matter_inbox WHERE owner=? AND agent=? AND mid=? AND consumed=0",[owner,agent,mid])?;
            for mut entry in entries {
                let mut receipt=load(c,owner,"delivery",field(&entry,"delivery_id")?)?;
                receipt["target"]["session_id"]=json!(sid);
                receipt["session_id"]=json!(sid);
                receipt["matter_revision"]=json!(rev+1);
                save(c,"delivery",&receipt)?;
                entry["session_id"]=json!(sid);
                entry["matter_revision"]=json!(rev+1);
                c.execute("UPDATE matter_inbox SET doc=?,shown=0,claim=NULL WHERE owner=? AND agent=? AND mid=? AND eid=?",params![entry.to_string(),owner,agent,mid,field(&entry,"event_id")?])?;
            }
            remember(c,owner,&op,Some(&key),request,&sid)?;
            Ok(matter)
        })
    }

    pub fn post_matter_input(
        &self,
        owner: &str,
        agent: &str,
        mid: &str,
        request: &Value,
        max_rounds: Option<u64>,
    ) -> Result<Value> {
        self.tx(|c| {
            let matter = lookup(c, owner, agent, mid)?;
            inbox::enqueue(c, owner, &matter, request)?;
            self.admit_inbox(c, owner, &matter, max_rounds)?;
            self.matter_receipt_in(c, owner, agent, mid, field(request, "event_id")?)
        })
    }
    pub fn matter_receipt(&self, owner: &str, agent: &str, mid: &str, eid: &str) -> Result<Value> {
        self.read(|c| self.matter_receipt_in(c, owner, agent, mid, eid))
    }
    fn matter_receipt_in(
        &self,
        c: &Connection,
        owner: &str,
        agent: &str,
        mid: &str,
        eid: &str,
    ) -> Result<Value> {
        let mut receipt = inbox::receipt(c, owner, agent, mid, eid)?;
        if receipt["state"] == "queued" {
            let m = lookup(c, owner, agent, mid)?;
            if !m["model_override"].is_null()
                && !models::available(
                    self.catalog.as_ref(),
                    &prompt::agent_for_run(c, owner, agent, None)?.0,
                    &m,
                )
            {
                receipt["reason"] = json!("model_unavailable");
            }
        }
        Ok(receipt)
    }
}

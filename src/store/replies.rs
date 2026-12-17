use super::delivery::{clear_lease, terminal};
use super::work::run_for_lease;
use super::*;

fn can_retry(reply: &Value) -> bool {
    matches!(
        reply["capability"].as_str(),
        Some("idempotent" | "query_by_key")
    )
}

impl Store {
    /// Persist the immutable answer and destination together before the first network attempt.
    pub fn prepare_reply(&self, work: &Work, mut body: Value) -> Result<Value> {
        expect_object(&body)?;
        if body["target"].is_null() || body.get("content").is_none() {
            return Err(StoreError::Invalid(
                "reply requires target and content".into(),
            ));
        }
        self.tx(|c| {
            let mut run = run_for_lease(c, work)?;
            matter::forks::ensure_independent(
                c,
                field(&run, "owner")?,
                field(&run, "session_id")?,
            )?;
            let rid = field(&run, "id")?.to_owned();
            let owner = field(&run, "owner")?.to_owned();
            super::work::commit_step(c, &run)?;
            let reply_id = id("reply");
            body["run_id"] = json!(rid);
            body["session_id"] = run["session_id"].clone();
            body["status"] = json!("ready");
            body["attempt"] = json!(0);
            let reply = create(c, &owner, "reply", &reply_id, Some(&rid), body)?;
            c.execute(
                "INSERT INTO replyq(reply_id,owner) VALUES(?,?)",
                params![reply_id, owner],
            )?;
            run["status"] = json!("waiting_delivery");
            run["delivery_status"] = json!("ready");
            run["reply_id"] = json!(reply_id);
            run["version"] = json!(run["version"].as_u64().unwrap_or(0) + 1);
            clear_lease(c, &rid, false)?;
            save(c, "run", &run)?;
            emit(
                c,
                &owner,
                "run.reply_ready",
                json!({"run_id":rid,"reply_id":reply_id,"session_id":run["session_id"]}),
            )?;
            Ok(reply)
        })
    }
    pub fn claim_reply(&self, worker: &str, lease_secs: i64) -> Result<Option<Work>> {
        if worker.is_empty() || lease_secs <= 0 {
            return Err(StoreError::Invalid("invalid reply lease".into()));
        }
        self.tx(|c| {
            // With a token, expires fences the sending lease. Without a token
            // it is the earliest retry time. Both use the shared database clock.
            let record: Option<(String, String)> = c
                .query_row(
                    "SELECT reply_id,owner FROM replyq WHERE ready=1
                AND (expires IS NULL OR expires<=unixepoch()) ORDER BY seq LIMIT 1",
                    [],
                    |r| Ok((r.get(0)?, r.get(1)?)),
                )
                .optional()?;
            let Some((reply_id, owner)) = record else {
                return Ok(None);
            };
            let mut reply = load(c, &owner, "reply", &reply_id)?;
            let token = id("lease");
            c.execute(
                "UPDATE replyq SET token=?,worker=?,expires=unixepoch()+? WHERE reply_id=?",
                params![token, worker, lease_secs, reply_id],
            )?;
            reply["attempt"] = json!(reply["attempt"].as_u64().unwrap_or(0) + 1);
            reply["status"] = json!("sending");
            reply.as_object_mut().unwrap().remove("next_attempt_at");
            save(c, "reply", &reply)?;
            Ok(Some(Work { run: reply, token }))
        })
    }
    /// Requeue only the original, still-pending delivery. Never reset attempt:
    /// query_by_key must check the recipient before any subsequent POST.
    pub fn retry_reply(&self, owner: &str, id: &str, key: Option<&str>) -> Result<Value> {
        self.tx(|c| {
            let mut reply = load(c, owner, "reply", id)?;
            let request = json!({"reply_id":id});
            if replay(c, owner, "retry_reply", key, &request)?.is_some() {
                return Ok(reply);
            }
            let mut run = load(c, owner, "run", field(&reply, "run_id")?)?;
            if reply["status"] != "unknown"
                || !can_retry(&reply)
                || run["status"] != "waiting_delivery"
                || run["reply_id"] != id
                || c.execute(
                    "UPDATE replyq SET ready=1,expires=NULL
                     WHERE owner=? AND reply_id=? AND ready=0 AND token IS NULL",
                    params![owner, id],
                )? != 1
            {
                return Err(StoreError::Conflict(
                    "reply cannot be safely retried".into(),
                ));
            }
            reply["status"] = json!("ready");
            run["delivery_status"] = json!("ready");
            run["version"] = json!(run["version"].as_u64().unwrap_or(0) + 1);
            save(c, "reply", &reply)?;
            save(c, "run", &run)?;
            remember(c, owner, "retry_reply", key, &request, id)?;
            Ok(reply)
        })
    }

    pub fn settle_reply(
        &self,
        work: &Work,
        status: &str,
        detail: Value,
        schedule: &[i64],
    ) -> Result<Value> {
        if !matches!(status, "confirmed" | "unknown" | "failed" | "retry") {
            return Err(StoreError::Invalid("invalid reply outcome".into()));
        }
        self.tx(|c|{
            let reply_id=field(&work.run,"id")?;
            let owner=field(&work.run,"owner")?;
            let rid=field(&work.run,"run_id")?;
            let mut run=load(c,owner,"run",rid)?;
            // A late acknowledgement can settle the original delivery, but a
            // stopped Run cannot authorize another outbound attempt.
            let mut reply=load(c,owner,"reply",reply_id)?;
            let delay = if status == "retry" && !terminal(&run["status"]) && can_retry(&reply) {
                let index = reply["attempt"].as_u64().unwrap_or(0).saturating_sub(1);
                schedule.get(index as usize)
            } else {
                None
            };
            // unixepoch() rounds down to whole seconds. Round up once to
            // guarantee at least the configured interval across replicas.
            let due = match delay {
                Some(seconds) => Some(now(c)? + seconds + 1),
                None => None,
            };
            let status=if status=="retry" && due.is_none() { "unknown" } else { status };
            let updated=c.execute("UPDATE replyq SET token=NULL,worker=NULL,expires=?,ready=?
               WHERE reply_id=? AND token=? AND expires>unixepoch()",params![due,due.is_some(),reply_id,work.token])?;
            if updated==0{return Err(StoreError::StaleLease)}
            if let Some(due) = due {
                reply["next_attempt_at"] = json!(due);
            }
            reply["status"]=json!(status);
            reply["outcome"]=detail;
            save(c,"reply",&reply)?;
            run["delivery_status"]=json!(status);
            run["version"]=json!(run["version"].as_u64().unwrap_or(0)+1);
            if !terminal(&run["status"]){
                match status{
                    "confirmed"=>{
                        run["status"]=json!("completed");run["result"]=reply["content"].clone();
                        append_history(c,owner,field(&run,"session_id")?,&format!("final:{rid}"),
                            &json!({"role":"assistant","content":reply["content"],"run_id":rid,"reply_id":reply_id}))?;
                        emit(c,owner,"run.completed",json!({"run_id":rid,"reply_id":reply_id}))?;
                    }
                    "failed"=>{
                        run["status"]=json!("failed");run["error"]=reply["outcome"].clone();
                        emit(c,owner,"run.failed",json!({"run_id":rid,"reply_id":reply_id}))?;
                    }
                    _=>{}
                }
                if terminal(&run["status"]) {
                    run["finished_us"]=json!(chrono::Utc::now().timestamp_micros());
                }
            }
            save(c,"run",&run)?;
            Ok(reply)
        })
    }

    pub fn renew_reply(&self, work: &Work, lease_secs: i64) -> Result<bool> {
        if lease_secs <= 0 {
            return Err(StoreError::Invalid("invalid reply lease".into()));
        }
        self.tx(|c| {
            Ok(c.execute(
                "UPDATE replyq SET expires=unixepoch()+?
                 WHERE reply_id=? AND token=? AND ready=1 AND expires>unixepoch()",
                params![lease_secs, field(&work.run, "id")?, work.token],
            )? == 1)
        })
    }

    pub fn reply_is_active(&self, work: &Work) -> Result<bool> {
        self.read(|c| reply_active_in(c, work))
    }
}

pub(super) fn reply_active_in(c: &Connection, work: &Work) -> Result<bool> {
    Ok(c.query_row(
            "SELECT EXISTS(SELECT 1 FROM replyq WHERE reply_id=?1 AND token=?2 AND ready=1 AND expires>unixepoch())",
            params![field(&work.run,"id")?,work.token], |row|row.get(0)
        )?)
}

use super::delivery::{clear_lease, terminal};
use super::work::{check_wait, queue_awakened, run_for_lease};

pub(super) fn resume_approved(c: &Connection, run: &mut Value) -> Result<bool> {
    let ids = match &run["waiting_for"] {
        Value::String(s) => vec![s.as_str()],
        Value::Array(a) => a.iter().filter_map(Value::as_str).collect(),
        _ => return Ok(false),
    };
    for cid in ids {
        let call = load(c, field(run, "owner")?, "tool_call", cid)?;
        if call["run_id"] == run["id"] && call["status"] == "approved" {
            run["approved_tool_call_id"] = call["id"].clone();
            run["wake_reason"] = json!("approval");
            run["status"] = json!("queued");
            run["version"] = json!(run["version"].as_u64().unwrap_or(0) + 1);
            clear_lease(c, field(run, "id")?, true)?;
            save(c, "run", run)?;
            return Ok(true);
        }
    }
    Ok(false)
}
use super::*;

impl Store {
    /// at is a one-based inclusive cursor in the stored session history.
    pub fn branch(&self, owner: &str, sid: &str, at: usize, body: Value) -> Result<Value> {
        expect_object(&body)?;
        self.tx(|c|{
            let source=load(c,owner,"session",sid)?;
            matter::forks::ensure_independent(c,owner,sid)?;
            if body.get("agent_id").is_some_and(|v|v!=&source["agent_id"]){
                return Err(StoreError::Invalid("cannot change the Agent of a history prefix".into()));
            }
            let op=format!("branch:{sid}");
            let req=json!({"at":at,"body":body});
            let key=body["idempotency_key"].as_str();
            if let Some(child)=replay(c,owner,&op,key,&req)?{return load(c,owner,"session",&child)}
            let count:i64=c.query_row("SELECT count(*) FROM history WHERE owner=? AND session=?",params![owner,sid],|r|r.get(0))?;
            if at==0 || at>count as usize{return Err(StoreError::Invalid("branch cursor outside session history".into()))}
            let child=body["id"].as_str().map(str::to_owned).unwrap_or_else(||id("ses"));
            let mut doc=body.clone();
            doc.as_object_mut().unwrap().remove("idempotency_key");
            if doc["agent_id"].is_null(){doc["agent_id"]=source["agent_id"].clone()}
            if doc["agent_id"]==source["agent_id"] {
                if doc.get("workspace").is_none() && doc.get("workspaces").is_none() {
                    doc["workspaces"]=json!(crate::catalog::selectors(&source));
                }
                if doc.get("services").is_none() && source["services"].is_array(){
                    doc["services"]=source["services"].clone();
                }
            }
            doc["parent_session_id"]=json!(sid);
            let (cut_seq,hash)=matter::forks::manual_cut(c,owner,sid,at)?;
            doc["cut_seq"]=json!(cut_seq);
            doc["prefix_hash"]=json!(hash);
            doc["branch_at"]=json!(at);
            doc["id"]=json!(child);
            let session=create_session_in(c,owner,doc)?;
            c.execute("INSERT INTO history(owner,session,origin,doc)
                SELECT owner,?,origin,doc FROM history WHERE owner=? AND session=? ORDER BY seq LIMIT ?",
                params![child,owner,sid,at as i64])?;
            emit(c,owner,"branch.created",json!({"parent_session_id":sid,"session_id":child,"at":at}))?;
            remember(c,owner,&op,key,&req,&child)?;
            Ok(session)
        })
    }
    /// Reserve a remote operation before performing any network I/O.
    pub fn begin_external(&self, work: &Work, cid: &str, recovery: Value) -> Result<Value> {
        expect_object(&recovery)?;
        self.tx(|c| Self::begin_external_in(c, work, cid, recovery))
    }
    pub(super) fn begin_external_in(
        c: &Connection,
        work: &Work,
        cid: &str,
        recovery: Value,
    ) -> Result<Value> {
        let run = run_for_lease(c, work)?;
        matter::forks::ensure_independent(c, field(&run, "owner")?, field(&run, "session_id")?)?;
        let owner = field(&run, "owner")?;
        let mut call = load(c, owner, "tool_call", cid)?;
        if call["run_id"] != run["id"] {
            return Err(StoreError::NotFound);
        }
        if let Some(original) = call.get("external_dispatch") {
            if original != &recovery {
                return Err(StoreError::Conflict(
                    "remote operation already reserved with different parameters".into(),
                ));
            }
            call["_first_dispatch"] = json!(false);
            return Ok(call);
        }
        if !matches!(
            call["status"].as_str(),
            Some("pending" | "approved" | "requested")
        ) {
            return Err(StoreError::Conflict(
                "call not eligible for dispatch".into(),
            ));
        }
        call["external_dispatch"] = recovery;
        call["status"] = json!("dispatched");
        save(c, "tool_call", &call)?;
        call["_first_dispatch"] = json!(true);
        Ok(call)
    }
    /// The HTTP adapter supplies the authenticated approver and checks its delegated scope.
    pub fn decide_approval(
        &self,
        owner: &str,
        cid: &str,
        approver: &str,
        allow: bool,
        expected_args: &Value,
        key: &str,
    ) -> Result<Value> {
        self.tx(|c| {
            let op = format!("approval:{cid}");
            let input = json!({"approver":approver,"allow":allow,"arguments":expected_args});
            let mut call = load(c, owner, "tool_call", cid)?;
            if replay(c, owner, &op, Some(key), &input)?.is_some() {
                return Ok(call);
            }
            let mut run = load(c, owner, "run", field(&call, "run_id")?)?;
            let expected = call
                .get("arguments")
                .or(call.get("args"))
                .unwrap_or(&Value::Null);
            if expected != expected_args || terminal(&run["status"]) {
                return Err(StoreError::Conflict("approval no longer valid".into()));
            }
            if call.get("approval_decision") == Some(&input) {
                return Ok(call);
            }
            if !matches!(
                call["status"].as_str(),
                Some("awaiting_approval" | "pending_approval")
            ) {
                return Err(StoreError::Conflict(
                    "tool call is not awaiting approval".into(),
                ));
            }
            call["approval_decision"] = input.clone();
            call["status"] = json!(if allow { "approved" } else { "failed" });
            if !allow {
                call["error"] = json!("approval denied")
            }
            save(c, "tool_call", &call)?;
            emit(
                c,
                owner,
                "tool.approval_decided",
                json!({"run_id":run["id"],"tool_call_id":cid,"approved":allow}),
            )?;
            if run["status"] == "waiting" {
                if allow {
                    resume_approved(c, &mut run)?;
                } else if check_wait(c, &run)? {
                    queue_awakened(c, &mut run)?;
                }
            }
            remember(c, owner, &op, Some(key), &input, cid)?;
            Ok(call)
        })
    }
}

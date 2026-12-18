use super::*;
use crate::catalog::host_tools::Outcome;

// A status projection is scoped to one input. Re-reading a Session or Inbox
// must not publish that projection again as permanent tool evidence. Remove
// only the reserved envelope on the copy, never fields in the user's content.
pub(super) fn strip_projection(event: &mut Value) {
    if super::super::is_host_input(event)
        && let Some(fields) = event.as_object_mut()
    {
        fields.remove("host_context");
    }
}

pub(super) fn history_for_tool(mut history: Value) -> Value {
    for item in history.as_array_mut().into_iter().flatten() {
        if let Some(event) = item.get_mut("event") {
            strip_projection(event);
        }
    }
    history
}

/// The trusted identity comes from the admitted Run and persisted ToolCall.
/// On process recovery the same request and idempotency key are reconstructed.
pub(super) async fn execute(app: &App, w: &Work, call: &Value) -> Result<Value> {
    let owner = s(&w.run, "owner")?;
    let agent = s(&w.run, "agent_id")?;
    let cid = s(call, "id")?;
    let name = s(call, "tool_id")?;
    let dir = &call["directory"];
    let tool = dir
        .as_array()
        .into_iter()
        .flatten()
        .find(|t| t["id"] == name && t["source"] == "host")
        .context("missing host tool descriptor")?;
    let schema = jsonschema::validator_for(&tool["input_schema"])
        .map_err(|_| anyhow!("invalid host tool schema"))?;
    if let Err(e) = schema.validate(&call["arguments"]) {
        return settle(app, w, call, Err(anyhow!(errors::argument_failure(&e))));
    }
    let request = json!({
        "owner":owner,"agent_id":agent,"session_id":s(&w.run,"session_id")?,
        "run_id":s(&w.run,"id")?,"tool_call_id":cid,"tool_id":name,"arguments":call["arguments"]
    });
    let mut attempts = call["host_attempts"].as_u64().unwrap_or(0);
    let tracking =
        json!({"transport":"host","idempotency_key":cid,"binding_revision":tool["revision"]});
    while attempts < 3 {
        if attempts > 0 {
            tokio::time::sleep(Duration::from_millis(200 * attempts)).await;
        }
        let current = match app.catalog.authorize(owner, false, agent, name, dir) {
            Ok(current) => current,
            Err(e) if attempts == 0 => return settle(app, w, call, Err(anyhow!(e))),
            Err(_) => break,
        };
        app.db.begin_external(w, cid, tracking.clone())?;
        attempts += 1;
        app.db
            .update_call(w, "tool_call", cid, json!({"host_attempts":attempts}))?;
        match app.catalog.invoke_host(&current, &request).await {
            Ok(Outcome::Returned { result, context }) => {
                let Some(event) = w.run["inputs"].as_array().and_then(|inputs| inputs.last())
                else {
                    return settle(app, w, call, Ok(result));
                };
                if let Some(mut status) = context
                    && call["entry"] == "direct"
                    && super::super::has_host_snapshot(event)
                {
                    status.as_object_mut().unwrap().remove("discovery_hint");
                    status["source_tool_call_id"] = json!(cid);
                    let update = json!({"event_id":event["id"],"tool_id":name,
                        "revision":tool["revision"],"context":status});
                    let receipt = store_parts(app, call, result)?;
                    let saved = app.db.commit_host_result(w, cid, receipt, update)?;
                    return Ok(result_of(&saved));
                }
                return settle(app, w, call, Ok(result));
            }
            Ok(Outcome::Rejected(status)) if attempts == 1 => {
                return settle(
                    app,
                    w,
                    call,
                    Err(anyhow!("host rejected request (HTTP {status})")),
                );
            }
            Ok(Outcome::Uncertain) => continue,
            _ => break,
        }
    }
    // A failed lookup does not prove the operation failed. Never dispatch it
    // with another ID to try to determine the outcome.
    let error = format!("HOST_RESULT_UNKNOWN: verify original operation {cid} before retrying");
    let saved = app.db.update_call(
        w,
        "tool_call",
        cid,
        json!({
            "status":"failed","recovery_status":"outcome_unknown","error":error
        }),
    )?;
    Ok(result_of(&saved))
}

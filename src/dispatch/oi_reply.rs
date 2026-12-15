//! Reply owns delivery state. Reuse the OI transport, directory and grants
//! without turning a completed answer into another model turn.
use super::*;
use crate::{catalog::Catalog, store::native::Endpoint};

type Outcome = (&'static str, Value);

enum Action<'a> {
    Query,
    Send(Option<&'a Endpoint>),
}

fn unavailable() -> Outcome {
    ("retry", json!("OI reply acknowledgement unavailable"))
}

// Only an authoritative terminal receipt allows another send attempt.
// If Core is still delivering the first command, even a negative recipient
// lookup cannot rule out a future side effect.
fn completed(app: &App, ep: &Endpoint, key: &str) -> std::result::Result<Option<Value>, Outcome> {
    let receipt = app
        .db
        .reply_oi_receipt(ep, key)
        .map_err(|_| unavailable())?;
    Ok(receipt.map(|r| {
        if r["status"] == "succeeded" {
            crate::catalog::oi_http::receipt(reqwest::StatusCode::OK, r["payload"].clone())
                .unwrap_or(Value::Null)
        } else {
            Value::Null
        }
    }))
}

pub(super) async fn deliver(app: &App, work: &Work) -> Result<Outcome> {
    let reply = &work.run;
    let owner = reply["owner"]
        .as_str()
        .ok_or_else(|| invalid("missing owner"))?;
    let id = reply["id"]
        .as_str()
        .ok_or_else(|| invalid("missing reply id"))?;
    let run = app.db.get(
        owner,
        "run",
        reply["run_id"]
            .as_str()
            .ok_or_else(|| invalid("missing run id"))?,
    )?;
    let agent = run["agent_id"]
        .as_str()
        .ok_or_else(|| invalid("missing agent"))?;
    let actions = app
        .catalog
        .get_agent(owner, false, agent)
        .and_then(|a| app.catalog.reply_actions(&a, &run, reply));
    let Ok((send, query)) = actions else {
        return Ok((
            "failed",
            json!("OI reply action is no longer authorized or its binding changed"),
        ));
    };
    let attempt = reply["attempt"].as_u64().unwrap_or(1);
    let Ok(native) = app.catalog.native_config(&send) else {
        return Ok(unavailable());
    };
    if let Some(key) = reply["oi_request_id"].as_str() {
        let Some(ep) = &native else {
            return Ok(("unknown", json!("original OI peer unavailable")));
        };
        match completed(app, ep, key) {
            Ok(Some(value)) if value["structuredContent"]["confirmed"] == true => {
                return Ok(("confirmed", json!({"verified":true})));
            }
            Ok(Some(_)) => {}
            _ => return Ok(unavailable()),
        }
    }
    if attempt > 1
        && let Some(check) = query
    {
        let args = json!({"delivery_id":id});
        let status = invoke(
            app,
            work,
            agent,
            &check,
            args,
            &format!("query:{id}:{attempt}"),
            Action::Query,
        )
        .await;
        match status {
            Ok(result) if result["confirmed"] == true => {
                return Ok(("confirmed", json!({"verified":true})));
            }
            Ok(result) if result["found"] == false => {}
            Ok(_) => return Ok(("unknown", json!("recipient could not confirm delivery"))),
            Err(outcome) => return Ok(outcome),
        }
    }
    let args = json!({"delivery_id":id,"content":reply["content"]});
    match invoke(
        app,
        work,
        agent,
        &send,
        args,
        id,
        Action::Send(native.as_ref()),
    )
    .await
    {
        Ok(result) if result["confirmed"] == true => Ok(("confirmed", json!({"confirmed":true}))),
        Ok(_) => Ok(("retry", json!("OI recipient did not confirm delivery"))),
        Err(outcome) => Ok(outcome),
    }
}

async fn invoke(
    app: &App,
    work: &Work,
    agent: &str,
    tool: &Value,
    args: Value,
    key: &str,
    action: Action<'_>,
) -> std::result::Result<Value, Outcome> {
    let reply = &work.run;
    if !jsonschema::is_valid(&tool["input_schema"], &args) {
        return Err((
            "failed",
            json!("OI reply arguments do not match the Action schema"),
        ));
    }
    let tracking = json!({"idempotency_key":key});
    let authorize = || -> std::result::Result<(), String> {
        app.catalog.authorize(
            reply["owner"].as_str().unwrap(),
            false,
            agent,
            tool["id"].as_str().unwrap(),
            tool,
        )?;
        if !app.db.reply_is_active(work).map_err(|e| e.to_string())? {
            return Err("reply is no longer active".into());
        }
        Ok(())
    };
    let call = async {
        if matches!(action, Action::Query) {
            return app
                .catalog
                .oi_http_call(tool, &args, &tracking, authorize)
                .await
                .map_err(|_| unavailable());
        }
        let mut body = Catalog::invocation(tool, &args, &tracking);
        body["idempotency_key"] = json!(key);
        if let Action::Send(Some(ep)) = action {
            authorize().map_err(|_| unavailable())?;
            let request = app
                .db
                .submit_reply_oi(work, ep, body, tool["binding"].get("routing_key"))
                .map_err(|_| unavailable())?;
            loop {
                if let Some(value) = completed(app, ep, &request)? {
                    return Ok(value);
                }
                tokio::time::sleep(Duration::from_millis(100)).await;
            }
        }
        app.catalog
            .http_exec(tool, &body, key, authorize)
            .await
            .map_err(|_| unavailable())
    };
    let result = tokio::time::timeout(Duration::from_secs(5), call)
        .await
        .map_err(|_| unavailable())??;
    if result["isError"] == true {
        return Err(unavailable());
    }
    Ok(result["structuredContent"].clone())
}

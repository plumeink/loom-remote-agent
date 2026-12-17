use crate::{
    App,
    context::{ModelError, ModelReply, ModelRoute, complete_streaming},
    store::{self, Work},
};
use serde_json::{Value, json};
use std::time::Duration;

const RETRY_DELAYS: [Duration; 2] = [Duration::from_millis(500), Duration::from_secs(1)];

pub(super) async fn complete(
    app: &App,
    work: &Work,
    call_id: &str,
    call: &Value,
    route: &ModelRoute,
) -> store::Result<Result<ModelReply, ModelError>> {
    let messages = call["messages"]
        .as_array()
        .map(Vec::as_slice)
        .unwrap_or_default();
    let tools = call["tools"]
        .as_array()
        .map(Vec::as_slice)
        .unwrap_or_default();
    let mut retries = call["retry_count"].as_u64().unwrap_or_default();
    let mut rejected = call["protocol_errors"]
        .as_array()
        .cloned()
        .unwrap_or_default();
    loop {
        // Opening each attempt checks the Run lease again after any backoff.
        let mut stream = app.db.start_text_stream(work, call_id)?;
        let mut stream_error = None;
        let response = complete_streaming(
            &app.http,
            route,
            messages,
            tools,
            None,
            crate::context::ModelAttempt {
                scope: crate::context::ModelAttempt::identity(&work.run, call_id, retries, "model"),
                inference: call.get("inference"),
            },
            |text| {
                if stream_error.is_none() {
                    stream_error = stream.push(text).err();
                }
            },
        )
        .await
        .and_then(|reply| {
            // A structurally valid call is still invalid on a text-only
            // closing turn. Discard its draft with the attempt, record
            // usage, and use the same bounded protocol-repair budget.
            if call["reason"] == "round_limit_summary" && !reply.tool_calls.is_empty() {
                return Err(ModelError {
                    message: "final round requires a text response with no tool calls".into(),
                    retryable: false,
                    rejected_response: Some(Box::new(json!({
                        "choices":[{"message":reply.message,"finish_reason":reply.finish_reason}],
                        "usage":reply.usage
                    }))),
                });
            }
            Ok(reply)
        });
        if stream_error.is_none()
            && let Ok(reply) = &response
            && matches!(reply.finish_reason.as_str(), "stop" | "tool_calls")
        {
            stream.commit(work, reply)?;
            return Ok(response);
        }
        if let Some(error) = stream_error {
            stream.discard()?;
            return Err(error);
        }
        let Err(error) = &response else {
            stream.discard()?;
            return Ok(response);
        };
        if let Some(raw) = &error.rejected_response {
            // Never replay malformed content to the provider. Persist the
            // evidence and retry budget together so recovery cannot loop.
            rejected.push(json!({"diagnostic":error.message,"response":raw}));
            let retry = rejected.len() == 1 && retries < RETRY_DELAYS.len() as u64;
            retries += u64::from(retry);
            let usage: Vec<_> = rejected.iter().map(|e| &e["response"]["usage"]).collect();
            let mut patch = json!({"protocol_errors":rejected, "rejected_usage":usage,
                "retry_count":retries, "last_retry_error":error.message});
            if !retry {
                patch["status"] = "failed".into();
                patch["error"] = json!(error.message);
                patch["retryable"] = false.into();
            }
            stream.discard_with(work, patch)?;
            if retry {
                tokio::time::sleep(RETRY_DELAYS[0]).await;
                continue;
            }
            return Ok(response);
        }
        let Some(delay) = RETRY_DELAYS
            .get(retries as usize)
            .filter(|_| error.retryable)
        else {
            stream.discard()?;
            return Ok(response);
        };
        retries += 1;
        stream.discard_with(
            work,
            json!({"retry_count":retries,"last_retry_error":error.message}),
        )?;
        tokio::time::sleep(*delay).await;
    }
}

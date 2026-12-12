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
            call.get("inference"),
            |text| {
                if stream_error.is_none() {
                    stream_error = stream.push(text).err();
                }
            },
        )
        .await;
        let accepted = stream_error.is_none()
            && response
                .as_ref()
                .is_ok_and(|reply| matches!(reply.finish_reason.as_str(), "stop" | "tool_calls"));
        stream.finish(accepted)?;
        if let Some(error) = stream_error {
            return Err(error);
        }
        let Err(error) = &response else {
            return Ok(response);
        };
        let Some(delay) = RETRY_DELAYS
            .get(retries as usize)
            .filter(|_| error.retryable)
        else {
            return Ok(response);
        };
        retries += 1;
        app.db.update_call(
            work,
            "model_call",
            call_id,
            json!({"retry_count":retries,"last_retry_error":error.message}),
        )?;
        tokio::time::sleep(*delay).await;
    }
}

//! One bounded model attempt for an owner-supplied JSON document. No Session,
//! message history, workspace, fallback provider, tool access or command parsing.
use super::*;
use serde::Deserialize;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Request {
    instruction: String,
    input: Value,
}

fn validate(who: &Identity, body: Value) -> Result<(String, String), ApiError> {
    if who.source {
        return Err(deny());
    }
    let request: Request =
        serde_json::from_value(body).map_err(|_| bad("expected instruction and input"))?;
    let input = request.input.to_string();
    if request.instruction.trim().is_empty()
        || request.instruction.len() > 8192
        || !request.input.is_object()
        || input.len() > 65536
    {
        return Err(bad("invalid interpretation input"));
    }
    Ok((request.instruction, input))
}

pub(super) async fn run(app: &App, who: &Identity, agent_id: &str, body: Value) -> ApiResult {
    let (instruction, input) = validate(who, body)?;
    let agent = app
        .catalog
        .get_agent(&who.owner, false, agent_id)
        .map_err(catalog_err)?;
    let name = agent["model"]["default"]
        .as_str()
        .or(agent["model"].as_str())
        .or(app.cfg.default_model.as_deref())
        .ok_or_else(|| bad("agent has no model"))?;
    let provider = app
        .cfg
        .models
        .get(name)
        .ok_or_else(|| bad("unavailable agent model"))?;
    let _permit = app.suggestion_slots.try_acquire().map_err(|_| {
        ApiError(
            StatusCode::TOO_MANY_REQUESTS,
            "background capacity exhausted".into(),
        )
    })?;
    let call = format!("interpret-{}", uuid::Uuid::new_v4().simple());
    let messages = [
        json!({"role":"system","content":instruction}),
        json!({"role":"user","content":input}),
    ];
    let cap = agent["inference"]["max_tokens"]
        .as_u64()
        .unwrap_or(4096)
        .min(4096);
    let reply = context::complete_streaming(
        &app.http,
        &provider.route(),
        &messages,
        &[],
        Some(&json!({"type":"json_object"})),
        context::ModelAttempt {
            scope: json!({"owner":who.owner,"agent":agent_id,"session":call,
                         "call":call,"number":0,"kind":"model"}),
            inference: Some(&json!({"temperature":0.1,"max_tokens":cap})),
        },
        |_| {},
    )
    .await
    .map_err(|_| ApiError(StatusCode::BAD_GATEWAY, "interpretation failed".into()))?;
    let output = checked_output(
        &reply.finish_reason,
        !reply.tool_calls.is_empty(),
        reply.content.as_deref(),
    )?;
    let current = app
        .catalog
        .get_agent(&who.owner, false, agent_id)
        .map_err(catalog_err)?;
    if agent["model"] != current["model"] {
        return Err(ApiError(StatusCode::CONFLICT, "agent model changed".into()));
    }
    Ok(json!({"attempt":call,"output":output,"usage":reply.usage,"model":name}))
}

// A caller can reduce the next batch without obtaining the rejected response
// or a provider diagnostic. Never parse a valid-looking prefix on length.
fn checked_output(reason: &str, tools: bool, content: Option<&str>) -> ApiResult {
    let invalid = |code: &str| ApiError(StatusCode::UNPROCESSABLE_ENTITY, code.into());
    if reason == "length" {
        return Err(invalid("interpret_truncated"));
    }
    let Some(text) = content.filter(|s| reason == "stop" && !tools && s.len() <= 65536) else {
        return Err(invalid("interpret_invalid_output"));
    };
    let output: Value = serde_json::from_str(text).map_err(|e| {
        invalid(if e.is_eof() && !text.trim().is_empty() {
            "interpret_incomplete_json"
        } else {
            "interpret_invalid_json"
        })
    })?;
    if !output.is_object() {
        return Err(invalid("interpret_invalid_output"));
    }
    Ok(output)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn rejected_answers_have_closed_diagnostics_and_no_partial_payload() {
        for (reason, tools, content, code) in [
            ("length", false, "{}", "interpret_truncated"),
            ("stop", false, "{\"private\":", "interpret_incomplete_json"),
            ("stop", false, "{private}", "interpret_invalid_json"),
            ("stop", false, "[]", "interpret_invalid_output"),
            ("tool_calls", true, "{}", "interpret_invalid_output"),
            ("stop", true, "{}", "interpret_invalid_output"),
            ("private", false, "{}", "interpret_invalid_output"),
        ] {
            let error = checked_output(reason, tools, Some(content)).unwrap_err();
            assert_eq!(error.0, StatusCode::UNPROCESSABLE_ENTITY);
            assert_eq!(error.1, code);
        }
        assert!(checked_output("stop", false, Some("{}")).is_ok());
    }
    #[test]
    fn interpretation_cannot_be_a_source_call_or_a_session_override() {
        let mut who: Identity = serde_json::from_value(json!({"owner":"test"})).unwrap();
        let body = json!({"instruction":"整理","input":{"notes":["record"]}});
        let path = "/api/agents/{id}/interpret";
        assert!(validate(&who, body.clone()).is_ok());
        assert!(openapi::document(json!({}), &who)["paths"][path].is_object());
        for key in [
            "provider",
            "tools",
            "messages",
            "session_id",
            "model",
            "agent_id",
        ] {
            let mut changed = body.clone();
            changed[key] = json!("override");
            assert!(validate(&who, changed).is_err());
        }
        for invalid in [
            json!({"input":[],"instruction":"test"}),
            json!({"input":{},"instruction":" "}),
            json!({"input":{"x":"a".repeat(65536)},"instruction":"test"}),
            json!({"input":{},"instruction":"长".repeat(2800)}),
        ] {
            assert!(validate(&who, invalid).is_err());
        }
        who.source = true;
        who.admin = true;
        assert_eq!(validate(&who, body).err().unwrap().0, StatusCode::FORBIDDEN);
        assert!(openapi::document(json!({}), &who)["paths"][path].is_null());
    }
}

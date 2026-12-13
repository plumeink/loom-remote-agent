use super::*;
use crate::config::Provider;
use sha2::{Digest, Sha256};

/// Each visible message retains its half-open range in the original request.
/// This lets a later checkpoint cover an earlier summary without losing provenance.
pub(super) struct Projection {
    pub messages: Vec<Value>,
    origins: Vec<(usize, usize, Option<String>)>,
    pub revision: Value,
}

impl Projection {
    fn replay(&mut self, call: &Value, prompt: &str) -> Result<bool> {
        if call["compaction_revision"] != self.revision {
            return Ok(false);
        }
        let Some([start, end]) = call["range"].as_array().map(Vec::as_slice) else {
            return Ok(false);
        };
        let (Some(start), Some(end)) = (start.as_u64(), end.as_u64()) else {
            return Ok(false);
        };
        let range = (usize::try_from(start)?, usize::try_from(end)?);
        if !context::can_replay_range(&self.messages, range) {
            return Ok(false);
        }
        let input = context::compaction_input(&self.messages[range.0..range.1], prompt);
        if call["input_hash"] != input_hash(&input)? {
            return Ok(false);
        }
        self.replace(range, s(call, "summary")?, s(call, "id")?);
        Ok(true)
    }

    fn replace(&mut self, (start, end): (usize, usize), summary: &str, id: &str) {
        let origin = (
            self.origins[start].0,
            self.origins[end - 1].1,
            Some(id.to_owned()),
        );
        self.origins.splice(start..end, [origin]);
        self.messages
            .splice(start..end, [context::summary_message(summary)]);
    }

    pub fn checkpoints(&self) -> impl Iterator<Item = (usize, usize, &str)> {
        self.origins
            .iter()
            .filter_map(|(start, end, id)| Some((*start, *end, id.as_deref()?)))
    }
}

fn input_hash(input: &[Value; 2]) -> Result<String> {
    Ok(format!("{:x}", Sha256::digest(serde_json::to_vec(input)?)))
}

pub(super) async fn prepare(
    app: &App,
    w: &Work,
    provider: &Provider,
    mut request: Value,
    messages: &[Value],
    before_bytes: usize,
    limit: usize,
) -> Result<Option<Projection>> {
    let history = app.db.session_compactions(
        s(&w.run, "owner")?,
        s(&w.run, "session_id")?,
        s(&request, "model")?,
        &provider.model,
        s(&w.run, "id")?,
        s(&request, "call_key")?,
    )?;
    if history.is_empty() && before_bytes <= limit {
        return Ok(None);
    }
    let current = history
        .iter()
        .find(|call| call["run_id"] == w.run["id"] && call["call_key"] == request["call_key"]);
    if let Some(call) = current.filter(|call| call["status"] == "failed") {
        bail!("{}", call["error"].as_str().unwrap_or("compaction failed"));
    }
    let strategy = app
        .catalog
        .compaction_prompt()
        .map_err(anyhow::Error::msg)?;
    if strategy.is_none() && before_bytes <= limit {
        return Ok(None);
    }
    let preflight = |error: anyhow::Error| -> anyhow::Error {
        let mut failed = request.clone();
        failed["status"] = json!("failed");
        failed["preflight_only"] = json!(true);
        failed["error"] = json!(error.to_string());
        match app.db.record_call(w, "compaction_call", failed) {
            Ok(_) => error,
            Err(e) => e.into(),
        }
    };
    let strategy = strategy
        .context("required input exceeds budget and compaction is disabled")
        .map_err(&preflight)?;
    let prompt = s(&strategy, "prompt")?;
    let mut view = Projection {
        messages: messages.to_vec(),
        origins: (0..messages.len()).map(|i| (i, i + 1, None)).collect(),
        revision: strategy["revision"].clone(),
    };
    // A reclaimed step must rebuild the input it registered, even if a sibling
    // Run committed another checkpoint while the worker was away. Legacy calls
    // were planned against raw history and have no checkpoint dependencies.
    let mut replayed = Vec::new();
    for call in &history {
        if let Some(prior) = current
            && !prior["base_checkpoint_ids"]
                .as_array()
                .is_some_and(|ids| ids.contains(&call["id"]))
        {
            continue;
        }
        if view.replay(call, prompt)? {
            replayed.push(call["id"].clone());
        }
    }
    let effective_bytes = if replayed.is_empty() {
        before_bytes
    } else {
        context::input_bytes(&view.messages)
    };
    if current.is_some() || effective_bytes > limit {
        let plan = context::plan_compaction(&view.messages, prompt, limit)
            .map_err(|e| preflight(e.into()))?;
        request["ctx_snapshot"]["effective_bytes"] = json!(effective_bytes);
        request["ctx_snapshot"]["summary_input_bytes"] = json!(context::input_bytes(&plan.input));
        request["compaction_revision"] = view.revision.clone();
        request["range"] = json!(plan.range);
        if !replayed.is_empty() {
            request["base_checkpoint_ids"] = json!(replayed);
        }
        let call = run(app, w, provider, request, &plan, &view.messages, limit).await?;
        view.replace(plan.range, s(&call, "summary")?, s(&call, "id")?);
    }
    let has_checkpoint = view.checkpoints().next().is_some();
    Ok(has_checkpoint.then_some(view))
}

/// Checkpoint the auxiliary provider request separately from the Run's business model calls.
/// A reclaimed worker can reapply a completed summary without charging for it again.
async fn run(
    app: &App,
    w: &Work,
    provider: &Provider,
    mut request: Value,
    plan: &context::CompactionPlan,
    messages: &[Value],
    limit: usize,
) -> Result<Value> {
    // Keep the short receipt and an identity of the exact source material. The duplicated
    // original history (which may include attachments) need not be copied into telemetry.
    request["input_hash"] = json!(input_hash(&plan.input)?);
    let call = app.db.record_call(w, "compaction_call", request)?;
    let cid = s(&call, "id")?;
    if call["status"] == "completed" {
        return Ok(call);
    }
    if call["status"] == "failed" {
        bail!("{}", call["error"].as_str().unwrap_or("compaction failed"));
    }
    // A worker can lose its lease after the provider accepted the request. Meter a
    // recovered attempt separately even if the first receipt never reached Loom.
    let attempts = call["provider_attempts"]
        .as_u64()
        .unwrap_or(0)
        .saturating_add(1);
    app.db.update_call(
        w,
        "compaction_call",
        cid,
        json!({"provider_attempts":attempts}),
    )?;
    let reply = match context::complete(&app.http, &provider.route(), &plan.input, &[], None).await
    {
        Ok(reply) => reply,
        Err(error) => {
            app.db.update_call(
                w,
                "compaction_call",
                cid,
                json!({"status":"failed","error":error.to_string()}),
            )?;
            return Err(error.into());
        }
    };
    let mut patch =
        json!({"usage":reply.usage,"timing":reply.timing,"finish_reason":reply.finish_reason});
    let shortened = if reply.finish_reason == "stop" && reply.tool_calls.is_empty() {
        context::apply_compaction(
            messages,
            plan.range,
            reply.content.as_deref().unwrap_or(""),
            limit,
        )
        .map_err(anyhow::Error::from)
    } else {
        Err(anyhow!("compaction did not produce a complete summary"))
    };
    match &shortened {
        Ok(output) => {
            patch["status"] = json!("completed");
            patch["summary"] = json!(reply.content.unwrap_or_default());
            patch["ctx_snapshot"] = call["ctx_snapshot"].clone();
            patch["ctx_snapshot"]["used_bytes"] = json!(context::input_bytes(output));
        }
        Err(e) => {
            patch["status"] = json!("failed");
            patch["error"] = json!(e.to_string());
        }
    }
    let saved = app.db.update_call(w, "compaction_call", cid, patch)?;
    shortened?;
    Ok(saved)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn checkpoint_follows_verified_history_and_current_protections() {
        let mut view = Projection {
            messages: ["first", "old", "latest"]
                .map(|s| json!({"role":"user","content":s}))
                .to_vec(),
            origins: (0..3).map(|i| (i, i + 1, None)).collect(),
            revision: json!("v1"),
        };
        let prompt = "summarize";
        let input = context::compaction_input(&view.messages[1..2], prompt);
        let call = json!({"id":"c1","compaction_revision":"v1","range":[1,2],
            "input_hash":input_hash(&input).unwrap(),"summary":"saved"});
        view.messages.swap(1, 2);
        assert!(!view.replay(&call, prompt).unwrap());
        view.messages.swap(1, 2);
        assert!(!view.replay(&call, "changed instruction").unwrap());
        let last = view.messages.pop().unwrap();
        assert!(!view.replay(&call, prompt).unwrap()); // former history is now the latest user input
        view.messages.push(last);
        assert!(view.replay(&call, prompt).unwrap());
        assert_eq!(view.messages[1], context::summary_message("saved"));
    }
}

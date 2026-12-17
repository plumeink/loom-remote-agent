use super::*;
use crate::config::Provider;
use sha2::{Digest, Sha256};
use tokio::sync::Semaphore;

// Do not queue optional model requests behind active work. There is also a
// cross-process single-flight check at the Session boundary.
static BACKGROUND_SLOTS: Semaphore = Semaphore::const_new(2);

pub(super) struct Background {
    request: Value,
    input: [Value; 2],
    replaced_bytes: usize,
}

/// Each visible message retains its half-open range in the original request.
/// This lets a later checkpoint cover an earlier summary without losing provenance.
pub(super) struct Projection {
    pub messages: Vec<Value>,
    origins: Vec<(usize, usize, Option<String>)>,
    pub revision: Value,
    pub background: Option<Background>,
    pub shortened_receipts: bool,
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
    offered: Option<&[Value]>,
) -> Result<Option<Projection>> {
    let snapshot = &request["ctx_snapshot"];
    let before_bytes = snapshot["before_bytes"]
        .as_u64()
        .context("missing input size")? as usize;
    let limit = snapshot["limit_bytes"]
        .as_u64()
        .context("missing context limit")? as usize;
    let soft_limit = limit.saturating_mul(7).div_ceil(10);
    let mut history = app.db.session_compactions(
        s(&w.run, "owner")?,
        s(&w.run, "session_id")?,
        s(&request, "model")?,
        &provider.model,
        s(&w.run, "id")?,
        s(&request, "call_key")?,
    )?;
    // A promoted Session keeps its identity and history. Its former read-only
    // projections must not be replayed in a different permission scope.
    let scope = &w.run["context_branch"]["scope_hash"];
    history.retain(|call| call["context_scope"] == *scope);
    if let Some(hash) = scope.as_str() {
        request["context_scope"] = json!(hash);
    }
    if history.is_empty() && before_bytes < soft_limit {
        return Ok(None);
    }
    let current = history
        .iter()
        .find(|call| call["run_id"] == w.run["id"] && call["call_key"] == request["call_key"]);
    if let Some(call) = current.filter(|call| call["status"] == "failed") {
        bail!("{}", call["error"].as_str().unwrap_or("compaction failed"));
    }
    let strategy = match app.catalog.compaction_prompt() {
        Ok(v) => v,
        Err(_) if before_bytes <= limit && current.is_none() => return Ok(None),
        Err(e) => bail!("{e}"),
    };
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
        background: None,
        shortened_receipts: false,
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
    let mandatory = current.is_some() || effective_bytes > limit;
    let plan = if mandatory {
        Some(
            context::plan_compaction(&view.messages, prompt, limit)
                .map_err(|e| preflight(e.into()))?,
        )
    } else if effective_bytes >= soft_limit && offered.is_some() {
        context::plan_background(&view.messages, prompt, limit)
    } else {
        None
    };
    if let Some(plan) = plan {
        request["ctx_snapshot"]["effective_bytes"] = json!(effective_bytes);
        request["ctx_snapshot"]["summary_input_bytes"] = json!(context::input_bytes(&plan.input));
        request["compaction_revision"] = view.revision.clone();
        request["range"] = json!(plan.range);
        if !replayed.is_empty() {
            request["base_checkpoint_ids"] = json!(replayed);
        }
        // If the window filled while a summary was in flight, a shorter
        // preview with a readable original can bridge the gap. Never change
        // the material of an already registered mandatory call.
        let (start, end) = plan.range;
        let replaced_bytes = context::input_bytes(&view.messages[start..end]);
        request["input_hash"] = json!(input_hash(&plan.input)?);
        if mandatory
            && current.is_none()
            && let Some(note) = offered
                .unwrap_or_default()
                .iter()
                .find(|t| t["id"] == "read_note" && t["source"] == "builtin")
            && app
                .catalog
                .authorize(
                    s(&w.run, "owner")?,
                    false,
                    s(&w.run, "agent_id")?,
                    "read_note",
                    note,
                )
                .is_ok()
            && let Ok(Some(fitted)) = context::fit_receipts(
                &view.messages,
                plan.range,
                limit,
                &app.notes,
                s(&w.run, "session_id")?,
            )
        {
            view.messages = fitted;
            view.shortened_receipts = true;
        }
        if mandatory && !view.shortened_receipts {
            let call = run(
                app,
                w,
                provider,
                request,
                &plan.input,
                replaced_bytes,
                limit,
            )
            .await?;
            view.replace(plan.range, s(&call, "summary")?, s(&call, "id")?);
        } else {
            view.background = Some(Background {
                request,
                input: plan.input,
                replaced_bytes,
            });
        }
    }
    let has_checkpoint = view.checkpoints().next().is_some();
    Ok((has_checkpoint || view.background.is_some()).then_some(view))
}

/// Checkpoint the auxiliary provider request separately from the Run's business model calls.
/// A reclaimed worker can reapply a completed summary without charging for it again.
async fn run(
    app: &App,
    w: &Work,
    provider: &Provider,
    request: Value,
    input: &[Value; 2],
    replaced: usize,
    limit: usize,
) -> Result<Value> {
    // Keep the short receipt and an identity of the exact source material. The duplicated
    // original history (which may include attachments) need not be copied into telemetry.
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
    let scope = context::ModelAttempt::identity(&w.run, cid, 0, "compaction");
    let patch = summarize(app, &provider.route(), &call, input, replaced, limit, scope).await;
    let saved = app.db.update_call(w, "compaction_call", cid, patch)?;
    if saved["status"] != "completed" {
        bail!("{}", saved["error"].as_str().unwrap_or("compaction failed"));
    }
    Ok(saved)
}

async fn summarize(
    app: &App,
    route: &context::ModelRoute,
    call: &Value,
    input: &[Value; 2],
    replaced: usize,
    limit: usize,
    scope: Value,
) -> Value {
    let reply = match context::complete(&app.http, route, input, &[], scope).await {
        Ok(reply) => reply,
        Err(error) => return json!({"status":"failed","error":error.to_string()}),
    };
    let mut patch = json!({"usage":reply.usage,"timing":reply.timing,
        "finish_reason":reply.finish_reason,"status":"failed"});
    let summary = reply.content.unwrap_or_default();
    if reply.finish_reason != "stop" || !reply.tool_calls.is_empty() || summary.trim().is_empty() {
        patch["error"] = json!("compaction did not produce a complete summary");
        return patch;
    }
    // The byte contribution of the enclosing array cancels out. No need to
    // pin all messages, images or tool payloads for the duration of the call.
    let effective = call["ctx_snapshot"]["effective_bytes"]
        .as_u64()
        .unwrap_or_default() as usize;
    let used = effective.saturating_sub(replaced)
        + context::input_bytes(&[context::summary_message(&summary)]);
    if used > limit || used >= effective {
        patch["error"] = json!("compacted model input still exceeds its budget");
        return patch;
    }
    patch["status"] = json!("completed");
    patch["summary"] = json!(summary);
    patch["ctx_snapshot"] = call["ctx_snapshot"].clone();
    patch["ctx_snapshot"]["used_bytes"] = json!(used);
    patch
}

impl Background {
    pub(super) fn start(self, app: &App, work: &Work, provider: &Provider, source: &str) {
        let Ok(permit) = BACKGROUND_SLOTS.try_acquire() else {
            return;
        };
        let claim = match app
            .db
            .begin_background_compaction(work, source, self.request)
        {
            Ok(Some(call)) => call,
            Ok(None) => return,
            Err(e) => {
                eprintln!("background compaction admission: {e}");
                return;
            }
        };
        let app = app.clone();
        let route = provider.route();
        let scope = context::ModelAttempt::identity(
            &work.run,
            claim["id"].as_str().unwrap_or_default(),
            0,
            "compaction",
        );
        tokio::spawn(async move {
            let _permit = permit;
            let limit = claim["ctx_snapshot"]["limit_bytes"]
                .as_u64()
                .unwrap_or_default() as usize;
            let mut patch = summarize(
                &app,
                &route,
                &claim,
                &self.input,
                self.replaced_bytes,
                limit,
                scope,
            )
            .await;
            if patch["status"] == "completed"
                && !matches!(app.catalog.compaction_prompt(),
                Ok(Some(strategy)) if strategy["revision"]==claim["compaction_revision"])
            {
                patch["status"] = json!("cancelled");
                patch.as_object_mut().unwrap().remove("summary");
            }
            if let Err(e) = app.db.settle_background_compaction(&claim, patch) {
                eprintln!("background compaction receipt: {e}");
            }
        });
    }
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
            background: None,
            shortened_receipts: false,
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

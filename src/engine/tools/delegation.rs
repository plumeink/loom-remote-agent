use super::*;
use loom_core::wire::Envelope;

async fn child(app: &App, w: &Work, call: &Value, e: &Envelope) -> Result<Value> {
    let owner = s(&w.run, "owner")?;
    let agent = s(&w.run, "agent_id")?;
    let payload = &e["payload"];
    let name = s(payload, "action")?;
    let directory = objects(&call["directory"]);
    let id = program_tool_id(&directory, name).context("tool not in delegated directory")?;
    let check = || -> Result<()> {
        if e.expired() {
            bail!("expired delegation")
        }
        let (exec_id, executor) = app.db.executor(owner, agent)?.context("executor revoked")?;
        if call["external_dispatch"]["executor"] != exec_id {
            bail!("executor changed")
        }
        let tool = app
            .catalog
            .authorize(owner, false, agent, id, &call["directory"])
            .map_err(anyhow::Error::msg)?;
        if tool["source"] == "oi" {
            if tool["binding"]["source"]["app"] == "code-mode"
                && tool["binding"]["source"]["action"] == "execute"
            {
                bail!("recursive executor")
            }
            let (from, endpoint) = app
                .catalog
                .native_target(&tool)
                .map_err(anyhow::Error::msg)?
                .context("untrusted result route")?;
            if !executor.allows_result(&from, &endpoint) {
                bail!("result sharing not granted")
            }
        }
        Ok(())
    };
    check()?;
    let parent = s(call, "id")?;
    let key = format!("{parent}:delegate:{}", s(payload, "child_id")?);
    let entry=app.db.record_call(w,"tool_call",json!({"call_key":key,"parent_id":parent,"tool_id":id,"arguments":payload["arguments"],"entry":"program","directory":directory}))?;
    let mut result = if done(&entry) {
        result_of(&entry)
    } else if entry["_created"] == true {
        invoke(app, w, &directory, &entry).await?
    } else {
        recover_member(app, w, &entry).await?
    };
    if result.get("waiting_for").is_some() {
        let updated = app.db.get(owner, "tool_call", s(&entry, "id")?)?;
        if done(&updated) {
            result = result_of(&updated)
        } else {
            return Ok(result);
        }
    }
    check()?;
    Ok(result)
}

pub(super) async fn execute(app: &App, w: &Work, call: &Value) -> Result<Value> {
    let owner = s(&w.run, "owner")?;
    let cid = s(call, "id")?;
    if call["external_dispatch"]["transport"] != "core" {
        let executor = app.db.executor(owner, s(&w.run, "agent_id")?);
        match executor {
            #[cfg(all(debug_assertions, feature = "legacy-fixtures"))]
            Ok(None) => {
                let dir = objects(&call["directory"]);
                let result = match call["arguments"]["code"].as_str() {
                    Some(code) => old_executor::code_exec(app, w, &dir, cid, code).await,
                    None => Err(anyhow!("code_exec requires Lua code")),
                };
                return settle(app, w, call, result);
            }
            #[cfg(not(all(debug_assertions, feature = "legacy-fixtures")))]
            Ok(None) => {
                return settle(
                    app,
                    w,
                    call,
                    Err(anyhow!(
                        "No authorized OI Code Mode executor. Install or authorize code-mode.execute on a connected host."
                    )),
                );
            }
            Ok(Some((instance, config))) => {
                // Only the public metadata of members authorized for this executor
                // leaves RA. Never pass the Run directory or execution bindings.
                let agent = s(&w.run, "agent_id")?;
                let mut local = json!({});
                let live = app
                    .catalog
                    .delegation_directory(owner, agent, &call["directory"])
                    .map_err(anyhow::Error::msg)?;
                let mut routes = std::collections::BTreeMap::new();
                let mut tools = Vec::new();
                for t in &live {
                    let id = s(t, "id")?;
                    let name = if t["source"] == "oi" {
                        let binding = &t["binding"];
                        if binding["source"]["app"] == "code-mode"
                            && binding["source"]["action"] == "execute"
                        {
                            continue;
                        }
                        let scope = (
                            s(t, "instance")?,
                            s(t, "settings_revision")?,
                            binding["transport"].as_str(),
                            binding["service_peer"].as_str(),
                            binding["service"].as_str(),
                        );
                        let Some((from, dest)) = routes
                            .entry(scope)
                            .or_insert_with(|| app.catalog.native_target(t).ok().flatten())
                        else {
                            continue;
                        };
                        if !config.allows_result(from, dest) {
                            continue;
                        }
                        let name = model_name(t, id);
                        if *from == instance && config.local_dispatch(t) {
                            let mut target = json!({
                                "service":binding["service"], "action":binding["member"],
                                "expected_source":binding["source"]
                            });
                            if let Some(rev) =
                                binding.get("expected_revision").filter(|v| v.is_string())
                            {
                                target["expected_revision"] = rev.clone();
                            }
                            local[&name] = target;
                        }
                        name
                    } else {
                        id.to_string()
                    };
                    tools.push(json!({
                        "name":name,"description":t["description"],"input_schema":t["input_schema"]
                    }));
                }
                if let Err(err) = app
                    .db
                    .start_program(w, call, &instance, &config, tools, local)
                {
                    return settle(app, w, call, Err(err.into()));
                }
            }
            Err(e) => return settle(app, w, call, Err(e.into())),
        }
    }
    let until = std::time::Instant::now() + std::time::Duration::from_secs(100);
    while std::time::Instant::now() < until {
        let parent = app.db.get(owner, "tool_call", cid)?;
        if done(&parent) {
            return Ok(result_of(&parent));
        }
        if parent["status"] == "unknown" {
            return Ok(pending(cid));
        }
        let pending_children = app.db.children_pending(w, cid)?;
        let results = futures_util::future::join_all(
            pending_children.iter().map(|e| child(app, w, &parent, e)),
        )
        .await;
        for (e, out) in pending_children.iter().zip(results) {
            if let Ok(v) = &out
                && let Some(waiting) = v["waiting_for"].as_array()
            {
                for key in waiting.iter().filter_map(Value::as_str) {
                    let c = app.db.get(owner, "tool_call", key)?;
                    if matches!(
                        c["status"].as_str(),
                        Some("awaiting_approval" | "awaiting_input")
                    ) {
                        return Ok(v.clone());
                    }
                }
                continue;
            }
            app.db.finish_child(w, e, out.map_err(|e| e.to_string()))?;
        }
        tokio::time::sleep(std::time::Duration::from_millis(75)).await;
    }
    app.db.update_call(
        w,
        "tool_call",
        cid,
        json!({"status":"unknown","recovery_status":"awaiting_verification"}),
    )?;
    Ok(pending(cid))
}

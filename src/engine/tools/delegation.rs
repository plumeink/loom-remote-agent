use super::*;
use loom_core::wire::Envelope;

// Publish one descriptor, but authorize each destination independently.
// Only explicitly nominated routes can bypass the RA callback.
fn publish(
    available: &[Value],
    local_by_id: &std::collections::BTreeMap<String, Value>,
) -> (Vec<Value>, Value) {
    let mut tools = vec![];
    let mut local = json!({});
    for group in routing::groups(
        available
            .iter()
            .filter(|t| !crate::catalog::Catalog::direct_only(t)),
    ) {
        let name = &group.name;
        let t = group.first();
        tools.push(
            json!({"name":name,"description":t["description"],"input_schema":group.parameters()}),
        );
        let mut choices = json!({});
        let mut forward = vec![];
        for member in &group.members {
            let binding = member["id"].as_str().and_then(|id| local_by_id.get(id));
            match (member["target"].as_str(), binding) {
                (Some(target), Some(b)) => choices[target] = b.clone(),
                (Some(target), None) => forward.push(target),
                (None, Some(b)) => local[name] = b.clone(),
                (None, None) => {}
            }
        }
        if choices.as_object().is_some_and(|m| !m.is_empty()) {
            local[name] = json!({"selector":"target","choices":choices,"required":group.required(),"wrapped":group.wrapped()});
            if !forward.is_empty() {
                local[name]["forward"] = json!(forward);
            }
        }
    }
    (tools, local)
}

async fn child(app: &App, w: &Work, call: &Value, e: &Envelope) -> Result<Value> {
    let owner = s(&w.run, "owner")?;
    let agent = s(&w.run, "agent_id")?;
    let payload = &e["payload"];
    let name = s(payload, "action")?;
    let directory = objects(&call["directory"]);
    let mut args = payload["arguments"].clone();
    let id = routing::resolve(&directory, name, &mut args, |t| {
        !crate::catalog::Catalog::direct_only(t)
    })?;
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
            let current = app.db.get(owner, "session", s(&w.run, "session_id")?)?;
            if !super::selected_in_session(&tool, &current) {
                bail!("forbidden: capability no longer selected in this session")
            }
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
    let entry=app.db.record_call(w,"tool_call",json!({"call_key":key,"parent_id":parent,"tool_id":id,"arguments":args,"entry":"program","target":directory.iter().find(|t|t["id"]==id).map(|t|&t["target"]),"directory":directory}))?;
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
    if result["has_structured_content"] == true
        && directory
            .iter()
            .any(|t| t["id"] == id && t["source"] == "oi")
        && app
            .catalog
            .authorize(owner, false, agent, "read_note", &call["directory"])
            .is_ok()
    {
        // Keep the persisted child small. Only the authorized program gets
        // this extra projection; its return still goes through store_parts.
        project_structured(app.notes.clone(), &entry, &mut result, app.cfg.note_budget).await;
    }
    check()?;
    Ok(result)
}

// A delegated operation may need to filter a result too large for a model
// message. Never follow arbitrary Note references from apps or other calls.
async fn project_structured(
    notes: std::sync::Arc<context::NoteStore>,
    entry: &Value,
    result: &mut Value,
    max_bytes: usize,
) {
    let max_bytes = max_bytes.min(64 * 1024);
    let (Some(session), Some(id), Some(size)) = (
        entry["session_id"].as_str(),
        entry["id"].as_str(),
        result["size_bytes"].as_u64(),
    ) else {
        return;
    };
    if size > max_bytes as u64 || result.get("structuredContent").is_some() {
        return;
    }
    let reference = format!("note:{session}:{}", context::tool_note_id(id, 0));
    if result["note_ref"] != reference {
        return;
    }
    let session = session.to_owned();
    // A failed optional projection must not re-run the original operation.
    let read = tokio::task::spawn_blocking(move || {
        let text = notes
            .read(&session, &reference, None, None, max_bytes)
            .ok()?
            .body?;
        let mut value = serde_json::from_str::<Value>(&text).ok()?;
        value
            .get_mut("structuredContent")
            .filter(|v| v.is_object())
            .map(Value::take)
    })
    .await;
    if let Ok(Some(data)) = read {
        result["structuredContent"] = data;
    }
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
                let mut local_by_id = std::collections::BTreeMap::new();
                let mut live = app
                    .catalog
                    .delegation_directory(owner, agent, &call["directory"])
                    .map_err(anyhow::Error::msg)?;
                let current = app.db.get(owner, "session", s(&w.run, "session_id")?)?;
                super::retain_session_choices(&mut live, &current);
                let mut routes = std::collections::BTreeMap::new();
                let mut available = Vec::new();
                for t in &live {
                    if t["source"] == "oi" {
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
                            binding["instance_peer"].as_str(),
                            binding["instance_ref"].as_str(),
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
                        if *from == instance && config.local_dispatch(t) {
                            let mut local_action = json!({
                                "instance_ref":binding["instance_ref"], "action":binding["member"],
                                "expected_source":binding["source"]
                            });
                            if let Some(rev) =
                                binding.get("expected_revision").filter(|v| v.is_string())
                            {
                                local_action["expected_revision"] = rev.clone();
                            }
                            local_by_id.insert(s(t, "id")?.to_owned(), local_action);
                        }
                    }
                    // delegation_directory preserves the full Run's target_required flag
                    // even when this executor may see just one destination.
                    available.push(t.clone());
                }
                let (tools, local) = publish(&available, &local_by_id);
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

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn delegated_program_can_filter_its_own_large_structured_receipt_only() {
        let temp = tempfile::tempdir().unwrap();
        let app = crate::engine::recovery_tests::open_app(temp.path(), "http://localhost");
        let call =
            json!({"session_id":"s","id":"child","tool_id":"catalog.list","entry":"program"});
        let data = json!({"rows":[{"name":"example","value":"abc".repeat(4200)}]});
        let raw =
            json!({"content":[{"type":"text","text":data.to_string()}],"structuredContent":data});
        let saved = store_parts(&app, &call, raw.clone()).unwrap();
        assert!(saved["note_ref"].is_string());
        assert_eq!(saved["has_structured_content"], true);
        assert_eq!(saved["size_bytes"], raw.to_string().len());
        let mut projected = saved.clone();
        for (entry, cap) in [
            (json!({"session_id":"s","id":"other"}), 65536),
            (json!({"session_id":"other","id":"child"}), 65536),
            (call.clone(), 1024),
        ] {
            project_structured(app.notes.clone(), &entry, &mut projected, cap).await;
            assert_eq!(projected, saved);
        }
        project_structured(app.notes.clone(), &call, &mut projected, 65536).await;
        assert_eq!(projected["structuredContent"], data);
        assert_eq!(projected["note_ref"], saved["note_ref"]);
        assert!(projected.get("content").is_none());
        assert_eq!(store_parts(&app, &call, raw).unwrap(), saved);
        let bad = format!("{}a", saved["note_ref"].as_str().unwrap());
        let err = referenced_note(&app, "owner", "s", &bad, Default::default(), 8192)
            .await
            .unwrap_err();
        assert!(err.to_string().contains("exact note_ref"));
        assert!(!err.to_string().contains(&bad));
    }

    #[test]
    fn only_public_operations_and_explicit_local_destinations_are_delegated() {
        let mut local_by_id = std::collections::BTreeMap::new();
        let mut available = vec![json!({"id":"device_apps","source":"builtin","direct":true})];
        for host in ["pc", "lab"] {
            let id = format!("office.{host}.goto");
            available.push(
                json!({"id":id,"source":"oi","model_name":"browser_navigate",
                "target":format!("{host}/browser"),"binding":{"secret":"private"},
                "input_schema":{"type":"object","properties":{}}}),
            );
            local_by_id.insert(id, json!({"instance_ref":host}));
            let (descriptors, local) = publish(&available, &local_by_id);
            assert_eq!(descriptors.len(), 1);
            assert_eq!(descriptors[0]["name"], "browser_navigate");
            assert!(!json!(descriptors).to_string().contains("private"));
            assert_eq!(local["browser_navigate"]["required"], host == "lab");
            assert_eq!(
                local["browser_navigate"]["choices"][format!("{host}/browser")]["instance_ref"],
                host
            );
        }
        local_by_id.remove("office.pc.goto");
        let (_, local) = publish(&available, &local_by_id);
        assert_eq!(local["browser_navigate"]["forward"], json!(["pc/browser"]));
        assert_eq!(
            local["browser_navigate"]["choices"],
            json!({"lab/browser":{"instance_ref":"lab"}})
        );
        local_by_id.clear();
        assert_eq!(publish(&available, &local_by_id).1, json!({}));
    }
}

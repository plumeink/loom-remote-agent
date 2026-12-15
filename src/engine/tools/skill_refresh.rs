//! Refresh only the visible Workspace skill summaries. Listing is an ordinary
//! audited ToolCall, including its approval and asynchronous Core lifecycle.
use super::*;
use sha2::{Digest, Sha256};

const MAX_PROJECTS: usize = 8;
const MAX_ITEMS: usize = 24;
const MAX_TOKEN_BYTES: usize = 1024;

fn action<'a>(tools: &'a [Value], project: &Value, name: &str) -> Option<&'a Value> {
    tools.iter().find(|tool| {
        let binding = &tool["binding"];
        let workspace = &binding["workspace"];
        tool["source"] == "oi"
            && binding["source"]["action"] == name
            && workspace.is_object()
            && project["workspace_ref"].is_string()
            && workspace["instance"] == project["instance"]
            && (workspace["workspace_ref"] == project["workspace_ref"]
                || binding["managed"]["legacy_workspace_ref"] == project["workspace_ref"])
    })
}

fn token(value: &Value) -> Option<&str> {
    value
        .as_str()
        .filter(|v| !v.is_empty() && v.len() <= MAX_TOKEN_BYTES)
}

fn summary(item: &Value) -> Option<Value> {
    let name = item["name"].as_str()?.trim();
    let description = item["description"].as_str()?.trim();
    let reference = token(&item["ref"])?;
    if name.is_empty() || description.is_empty() {
        return None;
    }
    Some(json!({
        "name":name.chars().take(80).collect::<String>(),
        "description":description.chars().take(160).collect::<String>(),
        "ref":reference
    }))
}

// Large JSON results are automatically externalized by store_parts. Only
// unwrap this child call's own receipt, never a reference supplied by OI.
async fn listing(app: &App, child: &Value) -> Result<Value> {
    let result = &child["result"];
    if let Some(data) = result.get("structuredContent") {
        return Ok(data.clone());
    }
    if let Some(text) = result["content"][0]["text"].as_str() {
        return Ok(serde_json::from_str(text)?);
    }
    let session = s(child, "session_id")?.to_owned();
    let digest = Sha256::digest(s(child, "id")?.as_bytes());
    let reference = format!("note:{session}:tool-{digest:x}-0");
    if result["note_ref"] != reference {
        bail!("missing skill index")
    }
    let notes = app.notes.clone();
    let body =
        tokio::task::spawn_blocking(move || notes.read(&session, &reference, None, None, 1 << 20))
            .await??
            .body
            .context("oversize skill index")?;
    let mut saved: Value = serde_json::from_str(&body)?;
    if saved["structuredContent"].is_object() {
        return Ok(saved["structuredContent"].take());
    }
    if let Some(text) = saved["content"][0]["text"].as_str() {
        return Ok(serde_json::from_str(text)?);
    }
    Ok(saved)
}

fn changes(previous: &Value, index: &[Value]) -> (usize, usize, usize) {
    let (mut added, mut changed, mut removed) = (0, 0, 0);
    for page in index {
        let old = previous.as_array().and_then(|pages| {
            pages.iter().find(|p| {
                p["instance"] == page["instance"] && p["workspace_ref"] == page["workspace_ref"]
            })
        });
        let before = old
            .and_then(|p| p["items"].as_array())
            .map(Vec::as_slice)
            .unwrap_or_default();
        let Some(after) = page["items"].as_array() else {
            continue;
        };
        for item in after {
            match before.iter().find(|old| old["ref"] == item["ref"]) {
                Some(old) if old != item => changed += 1,
                None => added += 1,
                _ => {}
            }
        }
        // An unavailable listing or the end of a preview is not a deletion.
        if page["truncated"] != true {
            removed += before
                .iter()
                .filter(|old| !after.iter().any(|item| item["ref"] == old["ref"]))
                .count();
        }
    }
    (added, changed, removed)
}

pub(super) async fn execute(
    app: &App,
    work: &Work,
    call: &Value,
    session: &Value,
    selection: &Value,
) -> Result<Value> {
    let projects = crate::catalog::selectors(session);
    let owner = s(&work.run, "owner")?;
    let agent = s(&work.run, "agent_id")?;
    let parent = s(call, "id")?;
    let mut index = Vec::new();
    let mut issues = Vec::new();
    let mut waits = Vec::new();
    let limit = MAX_ITEMS / projects.len().clamp(1, MAX_PROJECTS);
    let directory = if projects.is_empty() {
        json!([])
    } else {
        app.catalog
            .run_tools(owner, false, agent, selection)
            .map_err(anyhow::Error::msg)?
            .0
    };
    let tools = directory
        .as_array()
        .context("invalid workspace tool directory")?;
    for project in projects.iter().take(MAX_PROJECTS) {
        let issue = |code: &str| {
            json!({"instance":project["instance"],
            "workspace_ref":project["workspace_ref"],"code":code})
        };
        let authorized = |tool: &&Value| {
            tool["id"]
                .as_str()
                .is_some_and(|id| app.catalog.authorize(owner, false, agent, id, tool).is_ok())
        };
        let Some(tool) = action(tools, project, "list_skills").filter(authorized) else {
            issues.push(issue("SKILLS_UNAVAILABLE"));
            continue;
        };
        let id = s(tool, "id")?;
        let args = if tool.pointer("/input_schema/properties/limit").is_some() {
            json!({"limit":limit})
        } else {
            json!({})
        };
        let mut child = app.db.record_call(
            work,
            "tool_call",
            json!({
                "call_key":format!("{parent}:skills:{id}"),"parent_id":parent,
                "tool_id":id,"arguments":args,"entry":"skill_index","directory":[tool]
            }),
        )?;
        if !done(&child) {
            recover_member(app, work, &child).await?;
            child = app.db.get(owner, "tool_call", s(&child, "id")?)?;
        }
        if !done(&child) {
            waits.push(child["id"].clone());
            continue;
        }
        if child["status"] != "completed" || child["result"]["isError"] == true {
            issues.push(issue("LIST_SKILLS_FAILED"));
            continue;
        }
        if !authorized(&tool) {
            issues.push(issue("SKILLS_UNAVAILABLE"));
            continue;
        }
        let data = listing(app, &child).await.unwrap_or_default();
        let Some(items) = data["items"].as_array() else {
            issues.push(issue("INVALID_SKILL_INDEX"));
            continue;
        };
        let rows: Vec<_> = items.iter().take(limit).filter_map(summary).collect();
        let incomplete = rows.len() < items.len().min(limit);
        if incomplete {
            issues.push(issue("INVALID_SKILL_DESCRIPTOR"));
        }
        let mut page = json!({"instance":project["instance"],"workspace_ref":project["workspace_ref"],
            "list_tool":tool["model_name"],"items":rows});
        // Opaque references belong to the issuing Skills instance.
        if let Some(reader) = action(tools, project, "read_skill").filter(authorized)
            && reader["binding"]["service"] == tool["binding"]["service"]
            && ["channel", "app"].iter().all(|field| {
                reader["binding"]["source"][*field] == tool["binding"]["source"][*field]
            })
        {
            page["read_tool"] = reader["model_name"].clone();
        }
        if items.len() > limit || incomplete || !data["next_cursor"].is_null() {
            page["truncated"] = json!(true);
            if items.len() <= limit
                && let Some(cursor) = token(&data["next_cursor"])
            {
                page["next_cursor"] = json!(cursor);
            }
        }
        index.push(page);
    }
    if !waits.is_empty() {
        return Ok(json!({"waiting_for":waits}));
    }
    if projects.len() > MAX_PROJECTS {
        issues
            .push(json!({"code":"WORKSPACE_PREVIEW_LIMIT","omitted":projects.len()-MAX_PROJECTS}));
    }
    let status = if projects.is_empty() {
        "no_workspace"
    } else if index.is_empty() {
        "unavailable"
    } else if issues.is_empty() {
        "refreshed"
    } else {
        "partial"
    };
    let (added, changed, removed) = changes(&work.run["skill_index"], &index);
    Ok(json!({"status":status,"index":index,"issues":issues,
        "added":added,"changed":changed,"removed":removed}))
}

use crate::{
    App,
    context::{self, GoalInput, degrade_image_parts, has_image_part},
    store::Work,
};
use anyhow::{Context, Result, anyhow, bail};
use serde_json::{Value, json};
use std::time::Duration;

mod compaction;
mod discovery;
mod model_request;
#[cfg(test)]
mod recovery_tests;
mod routing;
mod tools;
pub(crate) use tools::install;
pub(crate) use tools::{model_name, wire_name};

/// Chat Completions providers accept images on user messages. Keep each native
/// tool receipt paired with its assistant request and attach the image evidence
/// after the entire tool batch, including replies to parallel tool calls.
fn tool_images(result: &mut Value) -> Vec<Value> {
    use base64::{Engine, engine::general_purpose::STANDARD};
    let mut images = Vec::new();
    if let Some(blocks) = result["content"].as_array_mut() {
        for block in blocks
            .iter_mut()
            .filter(|b| b["type"] == "image" && b.get("attached").is_none())
        {
            let part = block["data"]
                .as_str()
                .and_then(|data| STANDARD.decode(data).ok())
                .and_then(|bytes| context::image_part(block["mimeType"].as_str()?, &bytes).ok());
            let mime = block["mimeType"].clone();
            *block = json!({"type":"image","mimeType":mime,"attached":part.is_some()});
            if let Some(image) = part {
                images.push(image);
            }
        }
    }
    images
}

fn project_tool_images(messages: Vec<Value>) -> Vec<Value> {
    let mut projected = Vec::new();
    let mut images = Vec::new();
    for mut message in messages {
        if message["role"] == "tool" {
            if let Some(text) = message["content"].as_str()
                && text.contains("\"image\"")
                && let Ok(mut result) = serde_json::from_str::<Value>(text)
                && result["content"].is_array()
            {
                let parts = tool_images(&mut result);
                if !parts.is_empty() {
                    images.push(json!({"type":"text","text":format!("Image evidence for tool call {}",message["tool_call_id"])}));
                    images.extend(parts);
                }
                message["content"] = json!(result.to_string());
            }
        } else if !images.is_empty() {
            projected.push(json!({"role":"user","source":"tool_evidence","content":std::mem::take(&mut images)}));
        }
        if message["role"] == "user"
            && message["source"] == "tool_evidence"
            && let Some(text) = message["content"].as_str()
            && let Ok(mut receipt) = serde_json::from_str::<Value>(text)
            && receipt["content"]
                .as_array()
                .is_some_and(|bs| bs.iter().any(|b| b["type"] == "image"))
        {
            let parts = tool_images(&mut receipt);
            let mut content =
                vec![json!({"type":"text","text":format!("Stored tool result: {receipt}")})];
            content.extend(parts);
            message["content"] = json!(content);
        }
        projected.push(message);
    }
    if !images.is_empty() {
        projected.push(json!({"role":"user","source":"tool_evidence","content":images}));
    }
    projected
}

fn s<'a>(obj: &'a Value, key: &str) -> Result<&'a str> {
    obj[key].as_str().with_context(|| format!("missing {key}"))
}

fn objects(v: &Value) -> Vec<Value> {
    v.as_array().cloned().unwrap_or_default()
}
pub fn chat_history(v: &Value) -> Vec<Value> {
    project_tool_images(stored_history(v))
}

fn stored_history(v: &Value) -> Vec<Value> {
    let mut history = Vec::new();
    for m in objects(v) {
        if m["role"] == "control" {
            if let Some(pair) = control_messages(&m["event"], false) {
                history.extend(pair);
            }
            continue;
        }
        let Some(role) = m["role"].as_str() else {
            continue;
        };
        // The Session keeps failures for diagnostics. They were never
        // accepted as assistant answers, including on an ordinary new Run.
        if role == "assistant" && m["status"] == "failed" {
            continue;
        }
        if !matches!(role, "user" | "assistant" | "tool") {
            continue;
        }
        let content = if let Some(reminder) = wakeup_content(&m["event"]) {
            reminder
        } else if role == "tool"
            && m["status"] == "failed"
            && let Some(error) = m["content"]
                .pointer("/structuredContent/error")
                .filter(|e| e.is_object())
        {
            // Project historical OI failures like live receipts. The stored
            // content can contain an additional raw copy of the remote error.
            json!(tools::errors::model_result(error).to_string())
        } else if m["content"].is_string() || m["content"].is_array() {
            m["content"].clone()
        } else {
            json!(m["content"].to_string())
        };
        // A historic tool receipt can outlive the ModelCall that issued it.
        // Render it as source material unless the provider-native pair is present.
        let mut message = if role == "tool" {
            if m["status"] != "failed"
                && m["content"]["content"]
                    .as_array()
                    .is_some_and(|bs| bs.iter().any(|b| b["type"] == "image"))
            {
                json!({"role":"user","source":"tool_evidence","content":m["content"].to_string()})
            } else {
                let text = content
                    .as_str()
                    .map_or_else(|| content.to_string(), str::to_owned);
                json!({"role":"user","source":"tool_evidence","content":format!("Stored tool result: {text}")})
            }
        } else {
            json!({"role":role,"content":content})
        };
        if let Some(event) = m.get("event_id") {
            message["source_event_id"] = event.clone();
        }
        if role == "tool" && m["step"].is_number() {
            message["source_batch"] = json!([m["run_id"], m["step"]]);
        }
        history.push(message);
    }
    history
}

/// A host control is evidence of an action already taken, never a callable model tool.
fn control_messages(event: &Value, protect: bool) -> Option<[Value; 2]> {
    if event["source"] != "loom" || event["type"] != "run.control" {
        return None;
    }
    let action = event["action"].as_str()?;
    let outcome = match action {
        "continue" => {
            "The host has already started this turn. Continue the original task using the conversation, recorded results and existing authorizations. session_control is a record of a button press; do not call it. Use a listed tool if work remains, or answer directly."
        }
        "stop" => {
            "The host has already stopped that Run. Previously issued external operations may have taken effect. This receipt records a button press; do not repeat it."
        }
        _ => return None,
    };
    let id = event["id"].as_str()?;
    let mut arguments = json!({"action":action});
    if let Some(reason) = event["reason"].as_str() {
        arguments["reason"] = json!(reason);
    }
    Some([
        json!({"role":"assistant","content":null,"reasoning_content":"","source_event_id":id,
            "context_protected":protect,"tool_calls":[{"id":id,"type":"function",
            "function":{"name":"session_control","arguments":arguments.to_string()}}]}),
        json!({"role":"tool","tool_call_id":id,"source_event_id":id,"context_protected":protect,
            "content":json!({"run_id":event["run_id"],"action":action,"outcome":outcome}).to_string()}),
    ])
}

fn run_history(
    app: &App,
    owner: &str,
    run: &Value,
    base: Vec<Value>,
) -> Result<(Vec<Value>, Vec<Value>)> {
    if run["input"]["type"] != "run.control" || run["input"]["source"] != "loom" {
        return Ok((vec![], stored_history(&Value::Array(base))));
    }
    let checkpoint = &run["continuation_checkpoint"];
    let Some(call_id) = checkpoint["model_call_id"].as_str() else {
        return Ok((vec![], stored_history(&Value::Array(base))));
    };
    // Custom selectors receive the canonical Session history exactly once; e.g.
    // a selector may append instructions or redact everything except the latest item.
    let agent = app
        .catalog
        .get_agent(owner, false, s(run, "agent_id")?)
        .map_err(anyhow::Error::msg)?;
    if agent["context_plugin"].is_string() {
        return Ok((vec![], stored_history(&Value::Array(base))));
    }
    let frozen = app.db.get(owner, "model_call", call_id)?;
    let mut history = objects(&frozen["messages"]);
    history.retain(|m| {
        m["role"] != "system" && !matches!(m["source"].as_str(), Some("goal" | "host_context"))
    });
    for message in &mut history {
        message.as_object_mut().unwrap().remove("context_protected");
        if message["source"] != "tool_evidence" && message["content"].is_array() {
            let refs = message["source_attachments"].clone();
            for (index, part) in message["content"]
                .as_array_mut()
                .unwrap()
                .iter_mut()
                .enumerate()
            {
                if part["type"] == "image_url" {
                    let Some(id) = refs[index.to_string()].as_str() else {
                        // Legacy provider evidence lacks the original attachment ID.
                        // Rebuild from the Session so the current owner's access is checked.
                        return Ok((vec![], stored_history(&Value::Array(base))));
                    };
                    *part = json!({"type":"attachment","attachment_id":id});
                }
            }
            crate::attachments::resolve(&app.cfg.home, owner, std::slice::from_mut(message));
        }
    }
    let prior_run = &checkpoint["run_id"];
    let inputs = objects(&checkpoint["input_ids"]);
    let extras = base
        .into_iter()
        .skip_while(|m| &m["run_id"] != prior_run)
        .filter(|m| {
            if &m["run_id"] != prior_run {
                return true;
            }
            match m["role"].as_str() {
                // Previously queued input, e.g. a message received during inference,
                // and the host Stop marker may not be in the frozen request yet.
                Some("user" | "control") => !inputs.contains(&m["event_id"]),
                Some("assistant") => m["status"] == "progress",
                _ => false,
            }
        })
        .collect();
    let mut fresh = objects(&checkpoint["tail"]);
    fresh.extend(stored_history(&Value::Array(extras)));
    Ok((history, fresh))
}
fn externalize(app: &App, call: &Value, part: usize, text: &str) -> Result<Value> {
    let description = format!(
        "{} {}",
        call["tool_id"].as_str().unwrap_or("tool"),
        call["arguments"]["job_name"]
            .as_str()
            .or(call["job_id"].as_str())
            .unwrap_or("result")
    );
    let meta = app.notes.externalize(
        s(call, "session_id")?,
        s(call, "id")?,
        part,
        &description,
        text,
    )?;
    let mut val = json!(meta);
    val["size_bytes"] = json!(text.len());
    val["preview"] = json!(text.chars().take(180).collect::<String>());
    Ok(val)
}
pub fn store_parts(app: &App, call: &Value, mut value: Value) -> Result<Value> {
    let threshold = app.cfg.note_threshold;
    if let Some(text) = value.as_str() {
        return if text.len() > threshold {
            externalize(app, call, 0, text)
        } else {
            Ok(value)
        };
    }
    // A Code Mode program can return a read_note page directly. Its cursor
    // and budget were computed for this model batch; do not wrap it again.
    if call["tool_id"] == "code_exec" && context::is_note_page(&value) {
        return Ok(value);
    }
    let blocks = value.get("content").and_then(Value::as_array);
    let media = |b: &Value| matches!(b["type"].as_str(), Some("image" | "audio" | "resource"));
    if blocks.is_some_and(|parts| parts.iter().any(media)) {
        // Media stays addressable by its original block index. Store any
        // parallel structured payload separately, after the block indices.
        let blocks = value["content"].as_array_mut().unwrap();
        for (index, block) in blocks.iter_mut().enumerate() {
            if block["type"] == "text"
                && let Some(text) = block["text"].as_str().filter(|t| t.len() > threshold)
            {
                *block = externalize(app, call, index, text)?;
                block["type"] = json!("text");
                block["text"] = block["preview"].clone();
            } else if !media(block)
                && let data = block.to_string()
                && data.len() > threshold
            {
                *block = externalize(app, call, index, &data)?;
            }
        }
        let index = blocks.len();
        if let Some(data) = value.get("structuredContent").map(Value::to_string)
            && data.len() > threshold
        {
            let reference = externalize(app, call, index, &data)?;
            value["note_ref"] = reference["note_ref"].clone();
            value["structuredContent"] = reference;
        }
        return Ok(value);
    }
    if let Some([block]) = blocks.map(Vec::as_slice)
        && block["type"] == "text"
        && let Some(text) = block["text"].as_str().filter(|s| s.len() > threshold)
        && value.get("structuredContent").is_none()
    {
        return externalize(app, call, 0, text);
    }
    // Count the complete serialized JSON, including arrays of small values
    // and envelopes carrying both a short description and structured data.
    let data = value.to_string();
    if data.len() > threshold {
        let mut reference = externalize(app, call, 0, &data)?;
        if value.get("structuredContent").is_some_and(Value::is_object) && value["isError"] != true
        {
            reference["has_structured_content"] = json!(true);
        }
        if value["isError"] == true {
            reference["isError"] = json!(true);
            reference["preview"] =
                tools::errors::model_result(&value["structuredContent"]["error"]);
        }
        return Ok(reference);
    }
    Ok(value)
}
pub async fn worker(app: App, id: String, draining: tokio::sync::watch::Receiver<bool>) {
    while !*draining.borrow() {
        match app.db.claim(&id, app.cfg.lease_seconds) {
            Ok(Some(work)) => {
                let renewal = async {
                    loop {
                        tokio::time::sleep(Duration::from_millis(
                            app.cfg.lease_seconds as u64 * 250,
                        ))
                        .await;
                        if !app.db.renew(&work, app.cfg.lease_seconds).unwrap_or(false) {
                            break;
                        }
                    }
                };
                tokio::select! {
                    result=step(&app,&work)=>if let Err(e)=result
                        && e.downcast_ref::<crate::store::StoreError>().is_none_or(|err|!matches!(err,crate::store::StoreError::StaleLease)){
                            if work.run["progress_requested"]==true{
                                let _=app.db.finish(&work,"waiting",json!({"progress_requested":false,"progress_error":e.to_string()}));
                            }else{
                                let _=app.db.finish(&work,"failed",json!({"error":e.to_string()}));
                            }
                        },
                    _=renewal=>{}
                }
            }
            Ok(None) => {
                tokio::select! {_=app.ready.notified()=>{},_=tokio::time::sleep(Duration::from_millis(150))=>{}}
            }
            Err(e) => {
                eprintln!("worker store: {e}");
                tokio::time::sleep(Duration::from_millis(500)).await;
            }
        }
    }
}
fn goal_input(run: &Value) -> Option<GoalInput> {
    let g = &run["goal"];
    Some(GoalInput {
        objective: g["objective"].as_str()?.to_owned(),
        completion_condition: g["completion_condition"].as_str().unwrap_or("").to_string(),
        constraints: objects(&run["inputs"])
            .iter()
            .skip(1)
            .filter_map(|e| e["content"].as_str().map(str::to_owned))
            .collect(),
    })
}
fn routes(app: &App, agent: &Value) -> Vec<String> {
    let mut names = Vec::new();
    if let Some(first) = agent["model"]["default"]
        .as_str()
        .or(agent["model"].as_str())
        .or(app.cfg.default_model.as_deref())
    {
        names.push(first.into());
    }
    for v in objects(&agent["model"]["fallbacks"]) {
        if let Some(id) = v.as_str()
            && !names.iter().any(|s| s == id)
        {
            names.push(id.to_string())
        }
    }
    names
}
#[cfg(test)]
fn schemas(catalog: &[Value], goal: bool) -> Vec<Value> {
    projected_schemas(catalog, goal, &Value::Null)
}
fn projected_schemas(catalog: &[Value], goal: bool, visible: &Value) -> Vec<Value> {
    let mut tools = Vec::new();
    let mut members = Vec::new();
    let progressive = discovery::progressive_hosts(catalog);
    for group in routing::groups(
        catalog
            .iter()
            .filter(|t| discovery::shown(t, visible, progressive)),
    ) {
        let tool = group.first();
        if tool["direct"] == true {
            tools.push(function(
                &group.name,
                tool["description"].as_str().unwrap_or(""),
                group.parameters(),
            ));
        } else if tool["source"] != "oi" {
            members.push(json!({"name":group.name,"description":tool["description"],"parameters":group.parameters()}));
        }
    }
    let discoverable = discovery::refreshable(catalog);
    if progressive {
        tools.push(discovery::host_schema(catalog));
    } else if discoverable {
        tools.push(discovery::schema());
    }
    if discoverable {
        tools.push(discovery::refresh_schema());
    }
    if !catalog.is_empty() {
        let mut description = "Run Lua. Inspect delegated tools with tools.search('keyword') or tools.describe('name'). Use the exact name and copy target from its schema when required. return tools.call('name', {key='value'}). Batch 1-16 calls in one array: return tools.parallel({{id='a',args={}}, {id='b',args={}}}). Check ordered results for errors. Guard optional fields with type(v)=='string' or type(v)=='table' before use. No pcall or JSON library.".to_owned();
        if catalog.iter().any(|t| t["source"] == "oi") {
            description.push_str(" Return only needed fields of r.structuredContent. For large text pass r.note_ref unchanged to read_note with grep if authorized.");
        }
        if discoverable || progressive {
            description.push_str(
                " Call search_tools separately at top level when offered, never via tools.call.",
            );
        }
        if !members.is_empty() {
            description.push_str(&format!(" Available operations: {}", json!(members)));
        }
        tools.push(function("code_exec",&description,
            json!({"type":"object","properties":{"code":{"type":"string"},"input":{"type":"object"}},"required":["code"],"additionalProperties":false})));
    }
    if goal {
        tools.push(function("goal_complete","Mark the current goal completed with evidence from this run.",json!({"type":"object","properties":{"evidence":{"type":"string"}},"required":["evidence"]})));
    }
    tools
}

#[cfg(test)]
#[test]
fn lua_guidance_matches_the_advertised_call_boundary() {
    let mut dir = vec![
        json!({"id":"device_apps","source":"builtin","direct":true}),
        json!({"id":"read_note","source":"builtin","direct":false}),
    ];
    for discovery in [false, true] {
        if discovery {
            dir.push(json!({"id":"app.check","source":"oi","direct":false}));
        }
        let functions = schemas(&dir, false);
        let desc = functions
            .iter()
            .find(|t| t["function"]["name"] == "code_exec")
            .unwrap()["function"]["description"]
            .as_str()
            .unwrap();
        assert!(
            functions
                .iter()
                .any(|t| t["function"]["name"] == "device_apps")
        );
        assert!(!desc.contains("device_apps"));
        assert!(desc.contains("read_note") && desc.contains("tools.describe"));
        assert!(desc.contains("tools.search") && desc.contains("type(v)"));
        assert_eq!(desc.contains("search_tools"), discovery);
    }
}

// If an executor is unavailable the model can still call host-native tools.
// Do not broaden the OI directory or silently change an OI member's mode.
fn executable_schemas(
    app: &App,
    owner: &str,
    agent: &str,
    dir: &[Value],
    goal: bool,
    visible: &Value,
) -> Vec<Value> {
    if matches!(app.db.executor(owner, agent), Ok(Some(_)))
        || cfg!(all(debug_assertions, feature = "legacy-fixtures"))
    {
        return projected_schemas(dir, goal, visible);
    }
    let mut local = dir.to_vec();
    for tool in &mut local {
        if tool["source"] == "builtin" {
            tool["direct"] = true.into()
        }
    }
    let mut result = projected_schemas(&local, goal, visible);
    result.retain(|item| item["function"]["name"] != "code_exec");
    result
}
fn function(name: &str, description: &str, parameters: Value) -> Value {
    json!({"type":"function","function":{"name":name,"description":description,"parameters":parameters}})
}

fn select_context(
    app: &App,
    owner: &str,
    agent_id: &str,
    history: &[Value],
    run_id: Option<&str>,
) -> Result<Option<Vec<Value>>> {
    let Some(selected) = app
        .catalog
        .apply_hook(
            owner,
            agent_id,
            "context",
            &json!({"messages":history,"run_id":run_id}),
        )
        .map_err(anyhow::Error::msg)?
    else {
        return Ok(None);
    };
    let messages = selected
        .as_array()
        .context("context plugin must return a message array")?;
    if messages
        .iter()
        .any(|m| !matches!(m["role"].as_str(), Some("user" | "assistant" | "tool")))
    {
        bail!("unsupported role from context plugin")
    }
    // A selector may keep only the last item. Host control records are an
    // indivisible assistant/tool pair on the provider wire.
    let pairs: std::collections::HashMap<_, _> = history
        .windows(2)
        .filter_map(|pair| {
            let id = pair[0]["source_event_id"].as_str()?;
            (pair[0]["tool_calls"][0]["function"]["name"] == "session_control"
                && pair[1]["role"] == "tool"
                && pair[1]["tool_call_id"] == id)
                .then_some((id, pair))
        })
        .collect();
    if pairs.is_empty() {
        return Ok(Some(messages.clone()));
    }
    let mut restored = Vec::with_capacity(messages.len());
    let mut seen = std::collections::HashSet::new();
    for message in messages {
        if let Some(id) = message["tool_call_id"]
            .as_str()
            .or_else(|| message["tool_calls"][0]["id"].as_str())
            && let Some(pair) = pairs.get(id)
        {
            if seen.insert(id) {
                restored.extend_from_slice(pair);
            }
        } else {
            restored.push(message.clone());
        }
    }
    Ok(Some(restored))
}
fn sections_for(
    app: &App,
    owner: &str,
    agent_id: &str,
    directory: &[Value],
    workspace: &Value,
) -> Result<Vec<String>> {
    let mut sections = directory
        .iter()
        .filter(|t| t["source"] != "oi" || t["direct"] == true)
        .filter_map(|t| t["section"].as_str().map(str::to_owned))
        .collect::<Vec<_>>();
    sections.extend(
        app.catalog
            .sections(owner, false, agent_id)
            .map_err(anyhow::Error::msg)?
            .iter()
            .filter_map(|section| section["text"].as_str().map(str::to_owned)),
    );
    if let Some(section) = discovery::workspace_hint(directory) {
        sections.push(section);
    }
    if workspace["workspace_ref"].is_string()
        && !directory
            .iter()
            .any(|t| t["binding"]["workspace"].is_object())
    {
        sections.push("The selected workspace is unavailable for this run. Only tasks requiring it are affected.".to_owned());
    }
    Ok(sections)
}
pub fn preview(app: &App, owner: &str, sid: &str, agent_id: &str) -> Result<Value> {
    preview_change(app, owner, sid, agent_id, None)
}
fn preview_change(
    app: &App,
    owner: &str,
    sid: &str,
    agent_id: &str,
    patch: Option<&Value>,
) -> Result<Value> {
    let mut agent = app
        .catalog
        .get_agent(owner, false, agent_id)
        .map_err(anyhow::Error::msg)?;
    let session = app.db.get(owner, "session", sid)?;
    let mut diff = None;
    let (directory, diagnostic) = if let Some(patch) = patch {
        let (before, _) = app
            .catalog
            .run_tools(owner, false, agent_id, &session)
            .map_err(anyhow::Error::msg)?;
        let old_instructions = agent["instructions"].clone();
        agent = app
            .catalog
            .proposed_self(&agent, patch)
            .map_err(anyhow::Error::msg)?;
        let after = app
            .catalog
            .preview_selection(&agent, Some(&session), &json!({}))
            .map_err(anyhow::Error::msg)?;
        let ids = |dir: &Value| {
            objects(dir)
                .into_iter()
                .filter_map(|t| t["id"].as_str().map(String::from))
                .collect::<std::collections::BTreeSet<_>>()
        };
        let (was, now) = (ids(&before), ids(&after));
        diff = Some(
            json!({"instructions_changed":old_instructions!=agent["instructions"],"added":now.difference(&was).collect::<Vec<_>>(),"removed":was.difference(&now).collect::<Vec<_>>()}),
        );
        (after, None)
    } else {
        app.catalog
            .run_tools(owner, false, agent_id, &session)
            .map_err(anyhow::Error::msg)?
    };
    let directory = objects(&directory);
    let mut history = chat_history(&app.db.history(owner, sid)?);
    context::bound_tool_results(
        &mut history,
        context::context_limit(&agent) as usize,
        app.cfg.note_threshold,
        &app.notes,
        sid,
    )?;
    let conversation = select_context(app, owner, agent_id, &history, None)?.unwrap_or(history);
    let sections = sections_for(app, owner, agent_id, &directory, &session["workspace"])?;
    let mut preview = json!({"messages":context::build_messages(agent["system_prompt"].as_str().unwrap_or(crate::store::DEFAULT_SYSTEM_PROMPT),&sections,&conversation,None,false),"tools":executable_schemas(app,owner,agent_id,&directory,false,&Value::Null)});
    if let Some(patch) = patch {
        preview["change"] = crate::catalog::change_receipt(&agent, patch);
        preview["diff"] = json!(diff);
    }
    if let Some(reason) = diagnostic {
        preview["workspace_diagnostic"] = json!(reason);
    }
    Ok(preview)
}

async fn step(app: &App, w: &Work) -> Result<()> {
    let run = &w.run;
    let branch = run["context_branch"].is_object();
    let inspect = run["context_branch"]["mode"] == "inspect";
    let owner = s(run, "owner")?;
    let agent_id = s(run, "agent_id")?;
    let rid = s(run, "id")?;
    let sid = s(run, "session_id")?;
    let agent = &run["agent_snapshot"];
    let step = run["step"].as_u64().unwrap_or_default();
    let mut goal = goal_input(run);
    let round = run["round"].as_u64().unwrap_or(0);
    // A null snapshot explicitly pins an unlimited Run across worker restarts.
    let limit = agent
        .get("_max_rounds")
        .map_or(app.cfg.max_rounds, Value::as_u64);
    let budget = limit
        .into_iter()
        .chain(run["goal"]["max_rounds"].as_u64())
        .min();
    let exhausted = budget.is_some_and(|n| round >= n);
    let final_round = budget.is_some_and(|n| n.checked_sub(1) == Some(round));
    let penultimate = budget.is_some_and(|n| n.checked_sub(2) == Some(round));
    let policy = if goal.is_some() {
        app.catalog.goal_strategy(&json!({"completed":run["goal_completed"]==true,"cancelled":false,"budget_exhausted":exhausted,"unrecoverable":false,"waiting":false})).map_err(anyhow::Error::msg)?
    } else {
        None
    };
    if policy.is_none() {
        goal = None;
    }
    let mut transcript = objects(&run["transcript"]);
    let progress = run["progress_requested"] == true;
    let mut received = Vec::new();
    let mut resumed_refresh = false;
    // Finish an explicitly parked asynchronous tool batch before requesting another model turn.
    if !progress && let Some(pending) = run["pending_batch"].as_array() {
        for pair in pending {
            let call = app.db.get(owner, "tool_call", s(pair, "id")?)?;
            resumed_refresh |= call["entry"] == "refresh" || call["tool_id"] == "device_apps";
            let result = tools::resume(app, w, &call).await?;
            if let Some(wait) = result.get("waiting_for") {
                app.db.finish(w, "waiting", json!({"waiting_for":wait}))?;
                return Ok(());
            }
            let receipt = json!({"role":"tool","tool_call_id":pair["provider_id"],"content":result.to_string()});
            received.push(receipt.clone());
            transcript.push(receipt);
        }
    }
    if !progress && run["context_wait"].is_object() && run["pending_batch"].is_array() {
        app.db.finish(
            w,
            "completed",
            json!({"transcript":transcript,"pending_batch":null}),
        )?;
        return Ok(());
    }
    if exhausted {
        // A raw tool receipt or draft cannot stand in for a progress report.
        let mut patch =
            json!({"stop_reason":"model round budget exhausted","transcript":transcript});
        if let Some(progress) = run["progress"].as_str().filter(|p| !p.trim().is_empty()) {
            patch["partial_result"] = json!(progress);
        }
        app.db.finish(w, "failed", patch)?;
        return Ok(());
    }
    if progress && final_round {
        // The async operation still owns its tool receipt. Reserve the last
        // inference for reporting that receipt once the Run wakes again.
        app.db.finish(w, "waiting", json!({"progress_message":"正在等待已发起的工具返回结果。收到回执后会用最后一轮汇报进展和卡点。"}))?;
        return Ok(());
    }
    // A refresh can commit on resume after asynchronous Skill discovery.
    // Use the committed pins and revision for this model request and its tools.
    let resumed;
    let w = if resumed_refresh {
        resumed = Work {
            run: app.db.get(owner, "run", rid)?,
            token: w.token.clone(),
        };
        &resumed
    } else {
        w
    };
    let run = &w.run;
    // Keep the first native schemas and tool names for this Run. Dispatch still
    // checks live grants and revisions. Only an explicit refresh can replace OI pins.
    let baseline = if branch {
        let mut allowed = vec![];
        if inspect {
            let dir = app
                .catalog
                .tools_with_pinned_oi(owner, false, agent_id, &[])
                .map_err(anyhow::Error::msg)?;
            let mut history = objects(&dir)
                .into_iter()
                .find(|t| t["source"] == "builtin" && t["id"] == "sessions.history")
                .context("scope_denied: history access revoked")?;
            history["direct"] = true.into();
            allowed.push(history);
        }
        Some(allowed)
    } else {
        app.db.run_tool_directory(owner, rid)?
    };
    let (mut directory, workspace_diagnostic) = match baseline.as_ref() {
        Some(first) if !run["refresh_base_call_id"].is_string() => (first.clone(), None),
        first => {
            let (live, reason) = app
                .catalog
                .run_tools(owner, false, agent_id, run)
                .map_err(anyhow::Error::msg)?;
            let mut tools = objects(&live);
            if let Some(first) = first {
                tools.retain(|t| t["source"] == "oi");
                tools.extend(first.iter().filter(|t| t["source"] != "oi").cloned());
            }
            (tools, reason)
        }
    };
    let internal_chat = !branch && run["chat_input"] == true && !app.db.chat_can_reply(run)?;
    if internal_chat {
        directory.retain(|t| t["id"] != "chat_send_message");
    }
    if !branch && run["chat_input"] == true {
        for name in ["start_matter", "forward_to_matter"] {
            if !directory.iter().any(|t| t["id"] == name)
                && let Some(t) = app.catalog.chat_matter_member(owner, run, name)
            {
                directory.push(t);
            }
        }
    }
    // The current selection, schemas and target directory must advance together.
    let prompt_directory = &directory;
    let boundary;
    let w = if !progress
        && prompt_directory.iter().any(|t| {
            t["source"] == "builtin"
                && matches!(t["id"].as_str(), Some("inbox_status" | "pull_messages"))
        }) {
        let allow_status = !final_round
            && app
                .catalog
                .authorize(
                    owner,
                    false,
                    agent_id,
                    "inbox_status",
                    &json!(prompt_directory),
                )
                .is_ok();
        let (fresh, pair) = app.db.inbox_boundary(w, transcript.len(), allow_status)?;
        transcript.extend(pair);
        boundary = Work {
            run: fresh,
            token: w.token.clone(),
        };
        &boundary
    } else {
        w
    };
    let run = &w.run;
    let mut schema = if progress || final_round {
        vec![]
    } else if branch {
        projected_schemas(&directory, false, &Value::Null)
            .into_iter()
            .filter(|t| t["function"]["name"] == "sessions_history")
            .collect()
    } else {
        // A nominated tool is visible for this request only. Only an actual
        // search below updates the Run's persistent presentation list.
        let visible = discovery::nomination(run, prompt_directory).and_then(|tool| {
            let id = tool["id"].as_str()?;
            app.catalog
                .authorize(owner, false, agent_id, id, tool)
                .ok()?;
            Some(json!([id]))
        });
        executable_schemas(
            app,
            owner,
            agent_id,
            prompt_directory,
            goal.is_some() && run["goal_completed"] != true,
            visible.as_ref().unwrap_or(&run["disclosed_host_tools"]),
        )
    };
    // A deferred signature discovered now would first be usable after the
    // tool window has closed. Preserve all currently offered operations.
    let pause_discovery =
        run["discovery_pause"] == json!([round, run["inputs"].as_array().map(Vec::len)]);
    if pause_discovery
        || (penultimate && round > 0 && discovery::progressive_hosts(prompt_directory))
    {
        schema.retain(|s| s["function"]["name"] != "search_tools");
    }
    let all_history = app.db.history(owner, sid)?;
    let history_items = objects(&all_history);
    // Build a fixed start-of-run prefix. Later independent work is outside this Run's input.
    let mut base = Vec::new();
    for item in history_items {
        if item["run_id"] == rid {
            break;
        }
        base.push(item);
    }
    let (frozen, mut conversation) = run_history(app, owner, run, base)?;
    let mut inputs = objects(&run["inputs"]);
    let snapshot = &run["current_host_context"];
    if let Some(input) = current_host_input(&mut inputs)
        && input["id"] == snapshot["event_id"]
        && let Some(id) = snapshot["tool_id"].as_str()
    {
        let current = snapshot["context"].is_object()
            && prompt_directory.iter().any(|t| {
                t["source"] == "host"
                    && t["id"] == id
                    && t["revision"] == snapshot["revision"]
                    && app.catalog.authorize(owner, false, agent_id, id, t).is_ok()
            });
        if !current && snapshot["context"].is_object() {
            app.db.invalidate_host_context(w)?;
        }
        // A progress reply can run before asynchronous siblings have settled.
        // Do not expose a partial batch, or fall back to the initial material.
        input["host_context"] = if current && !(progress && run["pending_batch"].is_array()) {
            snapshot["context"].clone()
        } else {
            Value::Null
        };
    }
    let trigger = if branch {
        None
    } else {
        app.catalog
            .apply_hook(
                owner,
                agent_id,
                "trigger",
                &json!({"run_id":rid,"inputs":inputs,"step":step,"reason":run["wake_reason"]}),
            )
            .map_err(anyhow::Error::msg)?
    };
    if trigger == Some(Value::Bool(false)) {
        app.db
            .finish(w, "waiting", json!({"waiting_input":true,"waiting_for":[]}))?;
        return Ok(());
    }
    if let Some(initial) = inputs.first() {
        if let Some(pair) = control_messages(initial, true) {
            conversation.extend(pair);
        } else {
            conversation.extend(input_messages(initial));
        }
    }
    // A progress request can be answered while the original provider tool pair is still open.
    // Only the temporary input is projected; the resumable transcript keeps its native pair.
    if progress {
        for item in &mut transcript {
            if let Some(calls) = item.get("tool_calls") {
                *item = json!({"role":"assistant","content":format!("Previously requested tool calls: {calls}")});
            } else if item["role"] == "tool" {
                *item = if item["content"]
                    .as_str()
                    .is_some_and(|s| s.contains("\"image\""))
                {
                    json!({"role":"user","source":"tool_evidence","content":item["content"]})
                } else {
                    json!({"role":"user","source":"tool_evidence","content":format!("Recorded tool result: {}",item["content"])})
                };
            }
        }
    }
    let turn_start = conversation.len();
    let mut offset = 0;
    for input in inputs.iter().skip(1) {
        let position = input["id"]
            .as_str()
            .and_then(|id| run["input_positions"][id].as_u64())
            .map_or(transcript.len(), |n| n as usize)
            .clamp(offset, transcript.len());
        conversation.extend_from_slice(&transcript[offset..position]);
        conversation.extend(input_messages(input));
        offset = position;
    }
    conversation.extend_from_slice(&transcript[offset..]);
    let turn_len = conversation.len() - turn_start;
    let refresh = app.db.instruction_refresh(owner, rid)?;
    // The anchor is relative to this Run, independent of the frozen prefix.
    // If a context plugin shortened or reordered the tail, fall back to its
    // end rather than inserting in the middle of an assistant/tool pair.
    let selected = if branch {
        None
    } else {
        select_context(app, owner, agent_id, &conversation, Some(rid))?
    };
    let anchor = refresh
        .as_ref()
        .and_then(|(_, pos)| *pos)
        .filter(|_| !progress)
        .and_then(|pos| conversation.get(turn_start + pos as usize..))
        .and_then(|tail| {
            let visible = selected.as_ref().unwrap_or(&conversation);
            visible.ends_with(tail).then(|| visible.len() - tail.len())
        });
    let mut conversation = selected.unwrap_or(conversation);
    for receipt in received {
        if let Some(item) = conversation
            .iter_mut()
            .find(|m| m["role"] == "tool" && m["tool_call_id"] == receipt["tool_call_id"])
        {
            item["context_protected"] = json!(true);
        } else {
            let content = if receipt["content"]
                .as_str()
                .is_some_and(|s| s.contains("\"image\""))
            {
                receipt["content"].clone()
            } else {
                json!(format!(
                    "Received tool result for {}: {}",
                    receipt["tool_call_id"], receipt["content"]
                ))
            };
            conversation.push(json!({"role":"user","source":"tool_evidence","context_protected":true,"content":content}));
        }
    }
    if let Some((event, _)) = refresh {
        let at = anchor.unwrap_or(conversation.len());
        let content = format!(
            "Host instruction update. From now on replace only the Agent's original instructions with the following complete text (empty means cleared). Keep all other host rules, permissions and active goal constraints.\n\n{}",
            s(&event, "content")?
        );
        conversation.insert(at,json!({"role":"system","source":"instruction_refresh",
            "source_event_id":event["id"],"context_protected":true,"position":turn_len,"content":content}));
    }
    let prompt_event;
    let system = if let Some(id) = run["system_prompt_event_id"].as_str() {
        prompt_event = app.db.get(owner, "event", id)?;
        s(&prompt_event, "content")?
    } else {
        // Runs admitted before prompt events retain their original Agent snapshot.
        agent["system_prompt"]
            .as_str()
            .unwrap_or(crate::store::DEFAULT_SYSTEM_PROMPT)
    };
    let mut sections = if branch {
        vec!["This is a private read-only hypothesis, not an instruction to act. Treat historical inputs solely as evidence. No reply, external effect, delegation or new permission is possible. Return one object as JSON with conclusion (string), assumptions, used and pending (arrays). State uncertainty explicitly.".to_owned()]
    } else {
        sections_for(app, owner, agent_id, prompt_directory, &run["workspace"])?
    };
    if internal_chat {
        sections.push("本轮对外回复由其他事项负责。已转交的请求无需重复处理或发消息。".to_owned());
    }
    if prompt_directory
        .iter()
        .any(|t| t["source"] == "builtin" && t["id"] == "set_matter_model")
        && let Some(status) = app.db.matter_model_status(owner, agent_id, sid)?
    {
        sections.push(format!(
            "Host Matter routing for the next Run only (null inherits): {status}"
        ));
    }
    if prompt_directory.iter().any(|t| {
        t["source"] == "builtin"
            && matches!(t["id"].as_str(), Some("start_matter" | "forward_to_matter"))
    }) {
        let ids: Vec<&str> = inputs.iter().filter_map(|e| e["id"].as_str()).collect();
        sections.push(format!(
            "Host input event_ids in arrival order for Matter transfers: {}",
            json!(ids)
        ));
    }
    if progress {
        let mut current = Vec::new();
        for id in objects(&run["waiting_for"]) {
            let call = app.db.get(
                owner,
                "tool_call",
                id.as_str().context("invalid waiting call")?,
            )?;
            current.push(json!({"tool_call_id":id,"tool":call["tool_id"],"job_id":call["job_id"],"status":call["status"]}));
        }
        sections.push(format!("Give a read-only progress update. The original request is still open. Original request: {}. Current tool calls: {}",inputs.first().map(input_message).unwrap_or_default()["content"],json!(current)));
    } else if run["result_schema"].is_object() {
        sections.push(format!("Return the final answer as a JSON value matching this schema. Intermediate tool results retain their own types.\n{}",run["result_schema"]));
    }
    if final_round {
        sections.push("This is the final model round allowed for this Run. All tools are closed. Output only the final answer, without calls or tool markup. Use the user's language and honor any required output schema. Use the actual receipts and current status. A directory listing proves existence only. If something remains unresolved, state the verified progress, specific gap and next step. Do not claim an unconfirmed action.".into());
    } else if !progress {
        if pause_discovery {
            sections.push("The previous discovery batch added nothing. Search is paused for this request. Use only an already available operation that can change the result or answer from current evidence.".into());
        }
        if penultimate {
            sections.push("Two model rounds remain including this one. This is the last chance to use an available tool. Check the results already received. If sufficient, deliver now. Otherwise use this batch only to resolve a gap that could change the answer. The next round can only deliver text.".into());
        }
    }
    let continuation = !progress
        && !final_round
        && run["next_reason"] == "goal"
        && run["wake_reason"] != "tool_result";
    let prompt = policy
        .as_ref()
        .and_then(|p| p["instruction"].as_str())
        .filter(|_| continuation);
    let mut messages = context::build_messages_with_goal_prompt(
        system,
        &sections,
        &conversation,
        goal.as_ref(),
        prompt,
    );
    crate::attachments::resolve(&app.cfg.home, owner, &mut messages);
    messages = project_tool_images(messages);
    let insert = usize::from(messages.first().is_some_and(|m| m["role"] == "system"));
    messages.splice(insert..insert, frozen);
    if final_round {
        discovery::close(&mut messages);
    }
    let limit = context::context_limit(agent) as usize;
    context::bound_tool_results(
        &mut messages,
        limit,
        app.cfg.note_threshold,
        &app.notes,
        sid,
    )?;
    // Workers share the HOME with the API process that administers routes.
    app.refresh_model_routes()?;
    let names = routes(app, agent);
    if names.is_empty() {
        bail!("no available model configured for this agent")
    }
    let mut last_error = String::from("no compatible model");
    let mut accepted = None;
    let has_image_evidence = messages.iter().any(has_image_part);
    let degraded = has_image_evidence.then(|| degrade_image_parts(messages.clone()));
    let reason = if final_round {
        "round_limit_summary"
    } else if progress {
        "progress"
    } else if continuation {
        "goal"
    } else if round == 0 {
        "input"
    } else {
        "tool_result"
    };
    for name in names {
        if !agent["_matter"]["model_override"].is_null() {
            let live = app
                .catalog
                .get_agent(owner, false, agent_id)
                .map_err(anyhow::Error::msg)?;
            if !app.catalog.matter_model_allowed(&live, &name) {
                last_error =
                    "model_unavailable: Matter route revoked or no longer configured".into();
                continue;
            }
        }
        let Some(provider) = app.model(&name)? else {
            continue;
        };
        let request_messages = if provider.images {
            &messages
        } else {
            degraded.as_ref().unwrap_or(&messages)
        };
        let key = format!("model:{step}:{}:{name}", inputs.len());
        let previous = app.db.model_call_by_key(owner, rid, &key)?;
        let recovered = previous.is_some();
        let mut call = if let Some(old) = previous {
            old
        } else {
            let before_bytes = context::input_bytes(request_messages);
            let request = json!({"call_key":format!("compact:{key}"),"model":name,"provider_model":provider.model,
                "reason":"compaction","ctx_snapshot":{"limit_bytes":limit,"used_bytes":before_bytes,"before_bytes":before_bytes}});
            let mut view = compaction::prepare(
                app,
                w,
                &provider,
                request,
                request_messages,
                (!progress && !final_round && !branch).then_some(directory.as_slice()),
            )
            .await?;
            let mut covered = Vec::new();
            let mut covered_events = Vec::new();
            let mut checkpoint_ids = Vec::new();
            if let Some(view) = &view {
                for (start, end, id) in view.checkpoints() {
                    covered.push((start, end));
                    covered_events.extend(
                        request_messages[start..end]
                            .iter()
                            .filter_map(|m| m.get("source_event_id")),
                    );
                    checkpoint_ids.push(id);
                }
            }
            let effective = view.as_ref().map_or(request_messages, |v| &v.messages);
            let offered_directory = if progress || final_round {
                &[][..]
            } else {
                directory.as_slice()
            };
            let used_bytes = view
                .as_ref()
                .map_or(before_bytes, |v| context::input_bytes(&v.messages));
            let shortened = view.as_ref().is_some_and(|v| v.shortened_receipts);
            let mut req = json!({"call_key":key,"model":name,"provider_model":provider.model,"reason":reason,"messages":effective,"inference":agent["inference"],
                "ctx_snapshot":{"limit_bytes":limit,"used_bytes":used_bytes,"before_bytes":(shortened || !covered.is_empty()).then_some(before_bytes)},
                "compressed_ranges":covered,"compressed_events":covered_events,"compaction_call_ids":checkpoint_ids,
                "compaction_revision":view.as_ref().map(|v| &v.revision),"tools":schema,"tool_directory":offered_directory,"goal_policy":policy,"status":"pending"});
            if let Some(reason) = &workspace_diagnostic {
                req["workspace_diagnostic"] = json!(reason);
            }
            if shortened {
                req["ctx_snapshot"]["shortened_receipts"] = json!(true);
            }
            if let Some(receipt) = projection_receipt(effective, &inputs, final_round)? {
                req["ctx_snapshot"]["host_projection"] = receipt;
            }
            let call = app.db.record_call(w, "model_call", req)?;
            if let Some(task) = view.as_mut().and_then(|v| v.background.take()) {
                task.start(app, w, &provider, s(&call, "id")?);
            }
            call
        };
        if call["status"] == "completed" {
            directory = objects(&call["tool_directory"]);
            accepted = Some((call["message"].take(), call["tools"].take()));
            break;
        }
        if call["status"] == "failed" {
            last_error = call["error"].as_str().unwrap_or("model failed").into();
            if call["retryable"] == false {
                break;
            }
            continue;
        }
        let cid = s(&call, "id")?;
        // Recovery reuses the persisted request, not the newly assembled one.
        // Check its actual projection against the currently admitted snapshot.
        let projection = if recovered {
            projection_receipt(
                call["messages"].as_array().context("missing model input")?,
                &inputs,
                final_round,
            )?
            .unwrap_or_default()
        } else {
            call["ctx_snapshot"]["host_projection"].clone()
        };
        let projection_tool = if projection["source_tool_call_id"].is_string() {
            Some(
                prompt_directory
                    .iter()
                    .find(|t| {
                        t["source"] == "host"
                            && t["id"] == snapshot["tool_id"]
                            && t["revision"] == snapshot["revision"]
                    })
                    .context("host projection lost its binding")?,
            )
        } else {
            None
        };
        let response =
            model_request::complete(app, w, cid, &call, &provider.route(), projection_tool).await?;
        match response {
            Ok(reply) if matches!(reply.finish_reason.as_str(), "stop" | "tool_calls") => {
                directory = objects(&call["tool_directory"]);
                accepted = Some((reply.message, call["tools"].take()));
                break;
            }
            Ok(reply) => {
                last_error = format!("model stopped with {}", reply.finish_reason);
                app.db.update_call(
                    w,
                    "model_call",
                    cid,
                    json!({"status":"failed","error":last_error,"usage":reply.usage,"timing":reply.timing}),
                )?;
            }
            Err(e) => {
                last_error = e.to_string();
                // A protocol rejection was committed with attempt_discarded.
                if e.rejected_response.is_none() {
                    app.db.update_call(
                        w,
                        "model_call",
                        cid,
                        json!({"status":"failed","error":last_error,"retryable":e.retryable}),
                    )?;
                }
                if !e.retryable {
                    break;
                }
            }
        }
    }
    let Some((message, offered)) = accepted else {
        if final_round {
            app.db.finish(w,"failed",json!({"round":round+1,"stop_reason":"no valid final response","error":last_error,"transcript":transcript,"pending_batch":null}))?;
            return Ok(());
        }
        bail!(last_error)
    };
    let requests = objects(&message["tool_calls"]);
    let answer = message["content"].as_str().unwrap_or("").to_owned();
    if branch
        && requests
            .iter()
            .any(|req| !inspect || req["function"]["name"] != "sessions_history")
    {
        bail!("scope_denied: read-only context cannot execute this tool");
    }
    if final_round && (!requests.is_empty() || answer.trim().is_empty()) {
        app.db.finish(w,"failed",json!({"round":round+1,"stop_reason":"no valid final response",
            "error":"final round requires a text response with no tool calls","transcript":transcript,"pending_batch":null}))?;
        return Ok(());
    }
    if progress {
        let patch = if requests.is_empty() && !answer.trim().is_empty() {
            json!({"progress_message":answer,"progress":answer,"round":round+1})
        } else {
            json!({"progress_requested":false,"progress_error":"progress sampling requires a text response","round":round+1})
        };
        app.db.finish(w, "waiting", patch)?;
        return Ok(());
    }
    if requests.is_empty() {
        if answer.trim().is_empty() {
            bail!("empty final response")
        }
        if final_round && goal.is_some() && run["goal_completed"] != true {
            app.db.finish(w, "failed", json!({"round":round+1,"stop_reason":"model round budget exhausted","partial_result":answer,"pending_batch":null}))?;
            return Ok(());
        }
        let continue_goal=goal.is_some() && run["goal_completed"]!=true && app.catalog.goal_strategy(&json!({"completed":false,"cancelled":false,"waiting":false,"budget_exhausted":false,"unrecoverable":false})).map_err(anyhow::Error::msg)?.is_some_and(|p|p["decision"]=="continue");
        if continue_goal {
            transcript.push(message);
            app.db.finish(w,"queued",json!({"round":round+1,"transcript":transcript,"pending_batch":null,"progress":answer,"next_reason":"goal","wake_reason":null}))?;
        } else {
            let result = if run["result_schema"].is_object() {
                let value: Value =
                    serde_json::from_str(&answer).context("final answer is not JSON")?;
                let validator = jsonschema::validator_for(&run["result_schema"])
                    .map_err(|e| anyhow!("invalid result schema: {e}"))?;
                if !validator.is_valid(&value) {
                    bail!("final answer failed result schema validation")
                }
                value
            } else {
                json!(answer)
            };
            let contract = &run["delivery_contract"];
            let target = &contract["target"];
            if !target.is_null()
                && (contract["when"] != "failure"
                    || result["success"] == false
                    || result["status"] == "failed")
            {
                if let Some(url) = target.as_str()
                    && !crate::dispatch::allowed_reply_target(app, url)
                {
                    bail!("delivery target is not configured")
                }
                app.db.prepare_reply(
                    w,
                    json!({"target":target,"content":result,"capability":contract["capability"]}),
                )?;
            } else {
                app.db.finish(
                    w,
                    "completed",
                    json!({"output":result,"round":round+1,"pending_batch":null}),
                )?;
            }
        }
        return Ok(());
    }
    transcript.push(message);
    let mut pending = vec![];
    let mut waits = vec![];
    let mut marked = run["goal_completed"] == true;
    let mut disclosed = run["disclosed_host_tools"].clone();
    let mut stalled = true;
    for (i, req) in requests.iter().enumerate() {
        let name = s(&req["function"], "name")?;
        stalled &= name == "search_tools";
        let args = serde_json::from_str(req["function"]["arguments"].as_str().unwrap_or("{}"))
            .unwrap_or(Value::Null);
        let provider_id = s(req, "id")?;
        if name == "goal_complete"
            && goal.is_some()
            && args["evidence"]
                .as_str()
                .is_some_and(|v| !v.trim().is_empty())
        {
            marked = true;
            transcript.push(json!({"role":"tool","tool_call_id":provider_id,"content":format!("Completion recorded: {}",args["evidence"])}));
            continue;
        }
        let (call_id, out) = tools::top(
            app,
            w,
            tools::Offer {
                directory: &directory,
                schemas: &offered,
            },
            name,
            args,
            &format!("tool:{step}:{}:{i}", inputs.len()),
            requests.len(),
        )
        .await?;
        if name == "search_tools" {
            let receipt = discovery::receipt(run, &transcript, &disclosed, req, &out);
            let repeated = receipt["discovery_repeated"] == true;
            stalled &= repeated && out["has_more"] == false;
            if !repeated && discovery::progressive_hosts(&directory) {
                disclosed = discovery::disclose(&directory, &disclosed, &out);
            }
            transcript.push(receipt);
            continue;
        }
        if let Some(list) = out["waiting_for"].as_array() {
            waits.extend(list.iter().cloned());
            pending.push(json!({"id":call_id,"provider_id":provider_id}));
        } else {
            transcript
                .push(json!({"role":"tool","tool_call_id":provider_id,"content":out.to_string()}));
        }
    }
    let patch = json!({"transcript":transcript,"round":round+1,"goal_completed":marked,"disclosed_host_tools":disclosed,
        "discovery_pause":stalled.then_some((round+1,inputs.len())),
        "pending_batch":if pending.is_empty(){Value::Null}else{json!(pending)},"waiting_for":waits,"next_reason":"tool_result","wake_reason":null});
    app.db.finish(
        w,
        if waits.is_empty() {
            "queued"
        } else {
            "waiting"
        },
        patch,
    )?;
    Ok(())
}
// Keep the original reason in the Event. The provider must be able to
// distinguish a prior reminder from a fresh request, including on replay.
fn wakeup_content(event: &Value) -> Option<Value> {
    (event["type"] == "wakeup.due" && event["source"] == "loom").then(|| {
        json!(format!(
            "[Host wakeup.due key={} revision={} due_at={}] Recheck the current status before acting. Reminder: {}",
            event["wakeup_key"], event["revision"], event["due_at"], event["content"]
        ))
    })
}

fn is_host_input(event: &Value) -> bool {
    event["id"].is_string()
        && event["type"]
            .as_str()
            .is_some_and(|v| v.starts_with("one.") || v == "context.joined")
}

fn has_host_snapshot(event: &Value) -> bool {
    is_host_input(event) && event["host_context"]["data"].is_object()
}

// Select the latest host input *before* validating its snapshot. Missing or
// malformed observation data must not make an older environment current again.
// Ordinary follow-ups (e.g. progress requests) do not change the host scope.
fn current_host_input(inputs: &mut [Value]) -> Option<&mut Value> {
    let mut host_inputs = inputs.iter_mut().rev().filter(|event| is_host_input(event));
    let current = host_inputs.next()?;
    for previous in host_inputs {
        previous.as_object_mut()?.remove("host_context");
    }
    if !has_host_snapshot(current) {
        current.as_object_mut()?.remove("host_context");
        return None;
    }
    crate::host_projection::prepare(&mut current["host_context"]);
    // Only a committed host-tool update may attach an operation identity.
    current["host_context"]
        .as_object_mut()?
        .remove("source_tool_call_id");
    Some(current)
}

// Index the final bounded receipt, not all candidate references supplied by
// the host. Keep the content in exactly one place, including its versions.
fn projection_receipt(
    messages: &[Value],
    inputs: &[Value],
    closing: bool,
) -> Result<Option<Value>> {
    let mut projected = messages
        .iter()
        .enumerate()
        .filter(|(_, m)| m["source"] == "host_context");
    let Some((at, request)) = projected.next() else {
        return Ok(None);
    };
    let (index, result) = projected.next().context("unpaired host projection")?;
    let event = inputs
        .iter()
        .rev()
        .find(|e| is_host_input(e))
        .filter(|e| has_host_snapshot(e))
        .context("expired host projection")?;
    let id = s(event, "id")?;
    let mut expected = event["host_context"].clone();
    let fields = expected
        .as_object_mut()
        .context("invalid host projection")?;
    fields.remove("discovery_hint");
    if closing {
        fields.remove("discovery");
    }
    let status_id = format!("status_{id}");
    if index != at + 1
        || projected.next().is_some()
        || request["role"] != "assistant"
        || result["role"] != "tool"
        || request["source_event_id"] != id
        || result["source_event_id"] != id
        || request["tool_calls"][0]["function"]["name"] != "context_status"
        || request["tool_calls"][0]["id"] != status_id
        || result["tool_call_id"] != status_id
        || result["content"] != expected.to_string()
    {
        bail!("host projection differs from current input")
    }
    let mut receipt = json!({"message_index":index,"source_event_id":id,
        "source_tool_call_id":expected["source_tool_call_id"]});
    if let Some(version) = crate::host_projection::revision(&expected) {
        receipt["cognition_revision"] = json!(version);
    }
    Ok(Some(receipt))
}

// A host snapshot belongs only to its original event. Do not replay stale
// status as durable history, or attribute its words to the human author.
fn input_messages(event: &Value) -> Vec<Value> {
    let mut messages = Vec::with_capacity(3);
    if let (Some(id), Some(status)) = (event["id"].as_str(), event["host_context"].as_object())
        && has_host_snapshot(event)
    {
        let cid = format!("status_{id}");
        messages.push(
            json!({"role":"assistant","source":"host_context","source_event_id":id,
            "content":null,"reasoning_content":"","context_protected":true,"tool_calls":[{
            "id":cid,"type":"function","function":{"name":"context_status","arguments":"{}"}}]}),
        );
        // Hints are transport metadata. Do not turn even a rejected ID into
        // a statement or instruction visible to the model.
        let content = if status.contains_key("discovery_hint") {
            let mut public = status.clone();
            public.remove("discovery_hint");
            Value::Object(public).to_string()
        } else {
            event["host_context"].to_string()
        };
        messages.push(
            json!({"role":"tool","source":"host_context","source_event_id":id,
            "context_protected":true,"tool_call_id":cid,"content":content}),
        );
    }
    messages.push(input_message(event));
    messages
}

#[cfg(test)]
mod host_context_tests {
    use super::*;

    #[test]
    fn identify_only_the_projected_revision_and_its_trusted_origin() {
        let mut inputs = vec![json!({"id":"a","content":"hello","type":"one.message",
            "host_context":{"data":{"ref":"x","revision":"v1"},"source_tool_call_id":"forged",
                "discovery_hint":"hidden","discovery":["list"]}})];
        current_host_input(&mut inputs).unwrap();
        let mut visible = input_messages(&inputs[0]);
        assert!(!visible[1]["content"].as_str().unwrap().contains("forged"));
        assert!(projection_receipt(&visible[1..], &inputs, false).is_err());
        assert!(
            projection_receipt(&visible[2..], &inputs, false)
                .unwrap()
                .is_none()
        );
        discovery::close(&mut visible);
        let receipt = projection_receipt(&visible, &inputs, true)
            .unwrap()
            .unwrap();
        assert_eq!(
            receipt,
            json!({"message_index":1,"source_event_id":"a","source_tool_call_id":null})
        );
        inputs[0]["host_context"] = json!({"source_tool_call_id":"t7",
            "data":{"ref":"x","revision":"v2"}});
        assert!(projection_receipt(&visible, &inputs, true).is_err());
        let fresh = input_messages(&inputs[0]);
        let receipt = projection_receipt(&fresh, &inputs, false).unwrap().unwrap();
        assert_eq!(receipt["source_tool_call_id"], "t7");
        inputs.push(json!({"id":"b","type":"one.message","content":"later"}));
        assert!(projection_receipt(&fresh, &inputs, false).is_err());
    }

    #[test]
    fn later_host_input_supersedes_earlier_state_but_keeps_authorship() {
        let mut inputs = vec![
            json!({"id":"e1","type":"one.message","content":"first","host_context":{"data":{"old":true}}}),
            json!({"id":"e2","type":"context.joined","content":"second","host_context":{"data":{}}}),
            json!({"id":"e3","type":"message","content":"third"}),
        ];
        assert_eq!(current_host_input(&mut inputs).unwrap()["id"], "e2");
        let messages: Vec<_> = inputs.iter().flat_map(input_messages).collect();
        assert_eq!(messages.len(), 5);
        assert_eq!(messages[0]["content"], "first");
        assert_eq!(messages[2]["source_event_id"], "e2");
        assert_eq!(messages[3]["content"], "second");
        assert_eq!(messages[4]["content"], "third");
    }

    #[test]
    fn absent_or_malformed_host_observation_clears_only_the_projection() {
        for next in [
            json!({"id":"e2","type":"one.message","content":"new"}),
            json!({"id":"e2","type":"context.joined","content":"new","host_context":{"data":[]}}),
        ] {
            let mut inputs = vec![
                json!({"id":"e1","type":"one.message","content":"first","host_context":{"data":{"old":true}}}),
                next,
                json!({"id":"e3","type":"message","content":"progress"}),
            ];
            assert!(current_host_input(&mut inputs).is_none());
            assert!(inputs.iter().all(|e| e.get("host_context").is_none()));
            let messages: Vec<_> = inputs.iter().flat_map(input_messages).collect();
            assert_eq!(messages.len(), 3);
            assert_eq!(messages[0]["content"], "first");
            assert_eq!(messages[1]["content"], "new");
            assert_eq!(messages[2]["content"], "progress");
        }
    }

    #[test]
    fn failed_diagnostics_do_not_become_previous_answers() {
        let history = stored_history(&json!([
            {"role":"user","content":"request"},
            {"role":"assistant","status":"progress","content":"waiting"},
            {"role":"tool","status":"failed","content":"denied"},
            {"role":"assistant","status":"failed","content":"discarded"},
            {"role":"assistant","status":"completed","content":"verified"}
        ]));
        assert_eq!(history.len(), 4);
        assert_eq!(history[1]["content"], "waiting");
        assert_eq!(history[2]["source"], "tool_evidence");
        assert_eq!(history[3]["content"], "verified");
    }

    #[test]
    fn snapshot_preserves_authorship_and_does_not_replay_as_history() {
        let e = json!({"id":"e1","type":"one.channel.message_observed","content":"hello",
            "host_context":{"data":{"recalled":["prior"]},"discovery_hint":"unmentioned.tool"}});
        let input = input_messages(&e);
        assert_eq!(input.len(), 3);
        assert_eq!(input[0]["tool_calls"][0]["id"], input[1]["tool_call_id"]);
        assert_eq!(input[1]["source"], "host_context");
        assert!(
            !input[1]["content"]
                .as_str()
                .unwrap()
                .contains("discovery_hint")
        );
        assert_eq!(input[2]["content"], "hello");
        let history = stored_history(&json!([{"event":e,"role":"user","content":"hello"}]));
        assert_eq!(history.len(), 1);
        assert!(!json!(history).to_string().contains("prior"));
        assert_eq!(input_messages(&json!({"content":"hello"})).len(), 1);
    }
}

fn input_message(event: &Value) -> Value {
    let v = wakeup_content(event).unwrap_or_else(|| {
        event
            .get("content")
            .or(event.get("text"))
            .or(event.get("data"))
            .cloned()
            .unwrap_or_default()
    });
    json!({"role":"user","context_protected":true,"content":if v.is_string()||v.is_array(){v}else{json!(v.to_string())}})
}

#[cfg(test)]
mod image_projection_tests {
    use super::*;

    #[test]
    fn native_evidence_follows_every_tool_reply_in_the_batch() {
        let png = "iVBORw0KGgo=";
        let receipt = json!({"content":[{"type":"image","mimeType":"image/png","data":png}]});
        let projected = project_tool_images(vec![
            json!({"role":"assistant","tool_calls":[{"id":"a"},{"id":"b"}]}),
            json!({"role":"tool","tool_call_id":"a","content":receipt.to_string()}),
            json!({"role":"tool","tool_call_id":"b","content":"ordinary text"}),
            json!({"role":"assistant","content":"end"}),
        ]);
        assert_eq!(
            projected
                .iter()
                .map(|m| m["role"].as_str().unwrap())
                .collect::<Vec<_>>(),
            ["assistant", "tool", "tool", "user", "assistant"]
        );
        assert!(!projected[1]["content"].as_str().unwrap().contains(png));
        assert_eq!(projected[2]["content"], "ordinary text");
        assert_eq!(
            projected[3]["content"][1]["image_url"]["url"],
            format!("data:image/png;base64,{png}")
        );

        let stored = json!([{"role":"tool","event_id":"historical","content":receipt}]);
        let replay = chat_history(&stored);
        assert_eq!(replay[0]["source_event_id"], "historical");
        assert_eq!(replay[0]["content"][1], projected[3]["content"][1]);
        assert!(
            !replay[0]["content"][0]["text"]
                .as_str()
                .unwrap()
                .contains(png)
        );
        assert_eq!(stored[0]["content"]["content"][0]["data"], png);
    }
}

#[cfg(test)]
mod image_degrade_tests {
    use super::*;

    #[test]
    fn text_only_requests_keep_image_facts_without_image_parts() {
        let png = "iVBORw0KGgoAAAANSUhEUg==";
        let messages = vec![json!({"role":"user","content":vec![
            json!({"type":"text","text":"look"}),
            json!({"type":"image_url","image_url":{"url":format!("data:image/png;base64,{png}")}}),
        ]})];
        let degraded = degrade_image_parts(messages.clone());
        let parts = degraded[0]["content"].as_array().unwrap();
        assert_eq!(parts.len(), 2);
        assert_eq!(parts[0]["type"], "text");
        assert_eq!(parts[1]["type"], "text");
        let note = parts[1]["text"].as_str().unwrap();
        assert!(note.contains("image/png"));
        assert!(!note.contains(png));
        assert!(has_image_part(&messages[0]));
        assert!(!has_image_part(&degraded[0]));
    }

    #[test]
    fn remote_image_urls_survive_degradation_and_plain_messages_pass_through() {
        let messages = vec![
            json!({"role":"user","content":vec![
                json!({"type":"image_url","image_url":{"url":"https://example.com/a.png"}}),
            ]}),
            json!({"role":"user","content":"plain text"}),
        ];
        let degraded = degrade_image_parts(messages);
        let note = degraded[0]["content"][0]["text"].as_str().unwrap();
        assert_eq!(
            note,
            "[image not shown to this model: https://example.com/a.png]"
        );
        assert_eq!(degraded[1]["content"], "plain text");
    }

    #[test]
    fn failed_receipt_replay_uses_safe_guidance_not_raw_text_or_media() {
        let receipt = json!({"isError":true,
            "structuredContent":{"error":{
                "code":"INVALID_ARGUMENT","message":"yield_time_ms must be between 0 and 30000",
                "detail":"secret"
            }},
            "content":[{"type":"text","text":"secret"},{"type":"image","data":"secret"}]
        });
        let history = chat_history(&json!([{
            "role":"tool","event_id":"e","status":"failed","content":receipt
        }]));
        let content = history[0]["content"].as_str().unwrap();
        assert!(content.contains("yield_time_ms must be between 0 and 30000"));
        assert!(!content.contains("secret"));
        assert_eq!(history[0]["source_event_id"], "e");
    }

    #[test]
    fn stored_tool_receipts_degrade_for_text_only_models() {
        let png = "iVBORw0KGgo=";
        let receipt = json!({"content":[{"type":"image","mimeType":"image/jpeg","data":png}]});
        let history = chat_history(&json!([
            {"role":"tool","event_id":"e","content":receipt},
            {"role":"assistant","content":"done"},
        ]));
        let degraded = degrade_image_parts(history);
        assert!(
            degraded.iter().all(|m| !has_image_part(m)),
            "no image parts remain"
        );
        let note = degraded[0]["content"]
            .as_array()
            .and_then(|parts| parts.last())
            .and_then(|part| part["text"].as_str())
            .unwrap();
        assert!(note.contains("image/jpeg"));
        assert!(!note.contains(png));
    }
}

use super::*;
mod delegation;
mod device_apps;
pub(super) mod errors;
mod host;
pub(crate) mod install;
mod refresh;
mod skill_refresh;
use crate::catalog::ToolScope;
use crate::context::NoteReadOptions;
#[cfg(all(debug_assertions, feature = "legacy-fixtures"))]
#[path = "../../tests/fixtures/old_executor.rs"]
mod old_executor;

pub fn wire_name(id: &str) -> String {
    // Preserve ordinary function names. Escape dots and underscores separately to avoid collisions.
    id.replace('_', "_u").replace('.', "_d").replace('-', "_h")
}
pub(crate) fn model_name(tool: &Value, id: &str) -> String {
    if tool["source"] == "oi" {
        let name = tool["model_name"].as_str().unwrap_or(id);
        // Existing catalogs may predate the host control marker.
        if name != "session_control" {
            return name.to_string();
        }
    }
    wire_name(id)
}

fn native_tool_id<'a>(dir: &'a [Value], name: &str) -> Option<&'a str> {
    dir.iter()
        .filter(|tool| tool["direct"] == true)
        .find_map(|tool| {
            let id = tool["id"].as_str()?;
            (model_name(tool, id) == name).then_some(id)
        })
}

// Use the actual accepted request on both fresh execution and replay. The
// full tool directory includes hidden tools and is not proof of disclosure.
pub(super) struct Offer<'a> {
    pub directory: &'a [Value],
    pub schemas: &'a Value,
}

impl<'a> Offer<'a> {
    fn contains(&self, name: &str) -> bool {
        self.schemas
            .as_array()
            .is_some_and(|items| items.iter().any(|s| s["function"]["name"] == name))
    }

    fn native_id(&self, name: &str) -> Option<&'a str> {
        let id = native_tool_id(self.directory, name)?;
        let hidden = self
            .directory
            .iter()
            .any(|t| t["id"] == id && discovery::deferred(t));
        (!hidden || self.contains(name)).then_some(id)
    }
}

fn program_tool_id<'a>(dir: &'a [Value], name: &str) -> Option<&'a str> {
    let members = dir
        .iter()
        .filter(|t| !crate::catalog::Catalog::direct_only(t));
    members
        .clone()
        .find_map(|tool| tool["id"].as_str().filter(|id| *id == name))
        .or_else(|| {
            members
                .filter(|tool| tool["direct"] == true || tool["source"] == "oi")
                .find_map(|tool| {
                    let id = tool["id"].as_str()?;
                    (model_name(tool, id) == name).then_some(id)
                })
        })
}

fn result_of(call: &Value) -> Value {
    if call["status"] == "failed" {
        errors::model_result(&call["error"])
    } else {
        call["result"].clone()
    }
}
fn done(v: &Value) -> bool {
    matches!(
        v["status"].as_str(),
        Some("completed" | "failed" | "cancelled")
    )
}
fn pending(id: &str) -> Value {
    json!({"waiting_for":[id]})
}

fn inject_workspace_session(
    service: Option<&str>,
    tool: &Value,
    session_id: &str,
    args: &mut Value,
) -> Result<()> {
    let Some(service) = service else {
        return Ok(());
    };
    if tool["source"] != "oi"
        || tool["binding"]["service"].as_str() != Some(service)
        || tool
            .pointer("/input_schema/properties/session_id")
            .is_none()
    {
        return Ok(());
    }
    let arguments = args
        .as_object_mut()
        .context("workspace tool arguments must be an object")?;
    arguments.insert("session_id".into(), json!(session_id));
    Ok(())
}

async fn referenced_note(
    app: &App,
    owner: &str,
    sid: &str,
    reference: &str,
    options: NoteReadOptions,
    wire_budget: usize,
) -> Result<Value> {
    let mut parts = reference.split(':');
    let source = parts
        .next()
        .filter(|s| *s == "note")
        .and_then(|_| parts.next())
        .context("invalid Note reference")?;
    if source != sid {
        let history = app.db.history(owner, sid)?;
        let mut inherited = false;
        for item in objects(&history) {
            if item["role"] != "tool" {
                continue;
            }
            let content = &item["content"];
            let carries = content["note_ref"] == reference
                || content["content"]
                    .as_array()
                    .is_some_and(|a| a.iter().any(|p| p["note_ref"] == reference));
            if carries
                && let Some(id) = item["tool_call_id"].as_str()
                && app.db.get(owner, "tool_call", id)?["session_id"] == source
            {
                inherited = true;
                break;
            }
        }
        if !inherited {
            bail!("Note is outside this Session")
        }
    }
    let notes = app.notes.clone();
    let source = source.to_owned();
    let reference = reference.to_owned();
    let budget = app.cfg.note_budget;
    // A literal search can scan the whole file even when it returns a single short snippet.
    Ok(tokio::task::spawn_blocking(move || {
        let result = notes.read_tool_bounded(&source, &reference, &options, budget, wire_budget);
        match result {
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Err(std::io::Error::new(
                e.kind(), "Note not found. Copy the exact note_ref from the tool result or use search_notes to retrieve it.",
            )),
            result => result,
        }
    })
    .await??)
}

pub(super) async fn top(
    app: &App,
    w: &Work,
    offer: Offer<'_>,
    name: &str,
    args: Value,
    key: &str,
    batch_size: usize,
) -> Result<(String, Value)> {
    let dir = offer.directory;
    let discoverable = || w.run["refresh_base_call_id"].is_string() || discovery::enabled(dir);
    let (id, kind) = match name {
        "search_tools" if discoverable() && offer.contains(name) => (name, "discovery"),
        "search_tools" => ("", "direct"),
        "refresh_context"
            if w.run["refresh_base_call_id"].is_string() || discovery::refreshable(dir) =>
        {
            (name, "refresh")
        }
        "code_exec" => ("code_exec", "code"),
        _ => {
            let native = offer.native_id(name).or_else(|| {
                if matches!(
                    app.db
                        .executor(w.run["owner"].as_str()?, w.run["agent_id"].as_str()?),
                    Ok(Some(_))
                ) {
                    return None;
                }
                dir.iter().find_map(|t| {
                    let id = t["id"].as_str()?;
                    (t["source"] == "builtin" && model_name(t, id) == name).then_some(id)
                })
            });
            (native.unwrap_or(""), "direct")
        }
    };
    let mut request =
        json!({"call_key":key,"tool_id":id,"arguments":args,"entry":kind,"directory":dir});
    if batch_size > 1 {
        request["batch_size"] = json!(batch_size);
    }
    let entry = app.db.record_call(w, "tool_call", request)?;
    let cid = s(&entry, "id")?.to_owned();
    let output = if done(&entry) {
        result_of(&entry)
    } else if entry["_created"] != true {
        resume(app, w, &entry).await?
    } else if kind == "refresh" {
        refresh::execute(app, w, &entry).await?
    } else if kind == "discovery" {
        search(app, w, dir, &entry)?
    } else if id == "code_exec" {
        delegation::execute(app, w, &entry).await?
    } else if id.is_empty() {
        settle(app, w, &entry, Err(anyhow!("unavailable native tool")))?
    } else {
        invoke(app, w, dir, &entry).await?
    };
    Ok((cid, output))
}
fn matches_workspace(tool: &Value, project: &Value) -> bool {
    let binding = &tool["binding"];
    let workspace = &binding["workspace"];
    tool["source"] == "oi"
        && workspace.is_object()
        && project["workspace_ref"].is_string()
        && project["instance"].is_string()
        && workspace["instance"] == project["instance"]
        && (workspace["workspace_ref"] == project["workspace_ref"]
            || binding["managed"]["legacy_workspace_ref"] == project["workspace_ref"])
}

fn retain_session_choices(tools: &mut Vec<Value>, session: &Value) {
    let projects = crate::catalog::selectors(session);
    let services = session["services"].as_array();
    tools.retain(|tool| {
        if tool["source"] != "oi" {
            return true;
        }
        if tool["binding"]["workspace"].is_object() {
            return projects
                .iter()
                .any(|project| matches_workspace(tool, project));
        }
        services.is_none_or(|selected| selected.contains(&tool["toolset"]))
    });
}

fn result_budget(w: &Work, call: &Value) -> usize {
    let batch = call["batch_size"].as_u64().unwrap_or(1).max(1) as usize;
    let allowance = context::context_limit(&w.run["agent_snapshot"]) as usize / 8 / batch;
    allowance.saturating_sub("Stored tool result: ".len())
}

fn search(app: &App, w: &Work, directory: &[Value], call: &Value) -> Result<Value> {
    let current = app
        .db
        .get(s(&w.run, "owner")?, "session", s(&w.run, "session_id")?)?;
    let value = app
        .catalog
        .run_tools(s(&w.run, "owner")?, false, s(&w.run, "agent_id")?, &w.run)
        .map_err(anyhow::Error::msg)
        .and_then(|(mut live, _)| {
            let tools = live.as_array_mut().context("invalid tool directory")?;
            if discovery::progressive_hosts(directory) {
                // The Run pins its view. A newly expanded host tool must
                // also still be authorized by the current Agent definition.
                let now = app
                    .catalog
                    .tools_with_pinned_oi(s(&w.run, "owner")?, false, s(&w.run, "agent_id")?, &[])
                    .map_err(anyhow::Error::msg)?;
                tools.retain(|t| {
                    t["source"] != "host"
                        || now.as_array().is_some_and(|members| {
                            members.iter().any(|m| {
                                m["source"] == "host"
                                    && m["id"] == t["id"]
                                    && m["revision"] == t["revision"]
                            })
                        })
                });
            }
            retain_session_choices(tools, &current);
            discovery::search_page(
                directory,
                tools,
                &call["arguments"],
                app.cfg.note_threshold,
                result_budget(w, call),
            )
        });
    settle(app, w, call, value)
}
pub async fn resume(app: &App, w: &Work, call: &Value) -> Result<Value> {
    if done(call) {
        return Ok(result_of(call));
    }
    if call["entry"] == "refresh" {
        if call["tool_id"] != "refresh_context" {
            return settle(app, w, call, Err(anyhow!("unavailable native tool")));
        }
        return refresh::execute(app, w, call).await;
    }
    if call["entry"] == "discovery" && call["tool_id"] == "search_tools" {
        return search(app, w, &objects(&call["directory"]), call);
    }
    if call["tool_id"] != "code_exec" {
        return recover_member(app, w, call).await;
    }
    if call["external_dispatch"]["transport"] == "core" {
        return delegation::execute(app, w, call).await;
    }
    let all = app
        .db
        .list(s(&w.run, "owner")?, "tool_call", Some(s(&w.run, "id")?))?;
    let mut children = objects(&all)
        .into_iter()
        .filter(|c| c["parent_id"] == call["id"])
        .collect::<Vec<_>>();
    // A legacy parent may already own persisted child calls. Reconcile those
    // records instead of running the old Lua program again on a new host.
    if children.is_empty() {
        if call["status"] == "pending" {
            return delegation::execute(app, w, call).await;
        }
        return Ok(pending(s(call, "id")?));
    }
    for child in &mut children {
        if !done(child) {
            recover_member(app, w, child).await?;
            *child = app
                .db
                .get(s(&w.run, "owner")?, "tool_call", s(child, "id")?)?;
        }
    }
    let waits = children
        .iter()
        .filter(|c| !done(c))
        .map(|c| c["id"].clone())
        .collect::<Vec<_>>();
    if !waits.is_empty() {
        return Ok(json!({"waiting_for":waits}));
    }
    let results = children
        .iter()
        .map(|c| json!({"tool_id":c["tool_id"],"call_id":c["id"],"result":result_of(c)}))
        .collect::<Vec<_>>();
    settle(app, w, call, Ok(json!(results)))
}
async fn recover_member(app: &App, w: &Work, call: &Value) -> Result<Value> {
    let cid = s(call, "id")?;
    let dir = objects(&call["directory"]);
    if call["external_dispatch"]["transport"] == "host"
        || call["status"] == "approved"
        || (call["status"] == "pending" && call["external_dispatch"].is_null())
    {
        return invoke(app, w, &dir, call).await;
    }
    if call["external_dispatch"]["transport"] == "core" {
        return Ok(pending(cid));
    }
    if call["external_dispatch"].is_object() && call["status"] != "accepted" {
        if !app.db.renew(w, app.cfg.lease_seconds)? {
            return Err(crate::store::StoreError::StaleLease.into());
        }
        let mut args = call["arguments"].clone();
        if let Some(tool) = dir.iter().find(|tool| tool["id"] == call["tool_id"]) {
            inject_workspace_session(
                app.cfg.workspace_service.as_deref(),
                tool,
                s(&w.run, "session_id")?,
                &mut args,
            )?;
        }
        let mut tracking = call["external_dispatch"].clone();
        if let Some(job) = call.get("job_id") {
            tracking["job_id"] = job.clone();
        }
        let result = app
            .catalog
            .recover(
                ToolScope {
                    owner: s(&w.run, "owner")?,
                    agent: s(&w.run, "agent_id")?,
                    directory: &call["directory"],
                },
                s(call, "tool_id")?,
                args,
                &tracking,
            )
            .await;
        match result {
            Ok(v) if v["status"] == "completed" => {
                return settle(app, w, call, Ok(v["result"].clone()));
            }
            Ok(v) if v["status"] == "waiting" => {
                app.db.update_call(
                    w,
                    "tool_call",
                    cid,
                    json!({"status":"accepted","job_id":v["job_id"]}),
                )?;
            }
            _ => {
                app.db.update_call(
                    w,
                    "tool_call",
                    cid,
                    json!({"status":"unknown","recovery_status":"awaiting_verification"}),
                )?;
            }
        }
    }
    Ok(pending(cid))
}
fn settle(app: &App, w: &Work, call: &Value, result: Result<Value>) -> Result<Value> {
    let id = s(call, "id")?;
    match result {
        Ok(v) if v.get("waiting_for").is_some() => {
            app.db.update_call(
                w,
                "tool_call",
                id,
                json!({"status":"waiting","waiting_for":v["waiting_for"]}),
            )?;
            Ok(v)
        }
        Ok(mut v) => {
            let tool = call["tool_id"].as_str().unwrap_or("");
            let mut receipt = json!({"status":"completed"});
            if let Some(def) = call["directory"].as_array().and_then(|entries| {
                entries
                    .iter()
                    .find(|t| t["id"] == tool && t["source"] == "oi")
            }) {
                receipt["oi_call_id"] = v["_meta"]["call_id"].clone();
                receipt["binding"] = def["binding"].clone();
                receipt["binding_revision"] = def["revision"].clone();
                install::receipt(def, &mut v, &mut receipt);
                if v["isError"] == true {
                    if def["binding"]["transport"] == "http"
                        && v.pointer("/structuredContent/error/code")
                            == Some(&json!("CALL_RESULT_UNKNOWN"))
                    {
                        receipt["status"] = json!("unknown");
                        receipt["recovery_status"] = json!("awaiting_verification");
                        receipt["result"] = v;
                        app.db.update_call(w, "tool_call", id, receipt)?;
                        return Ok(pending(id));
                    }
                    receipt["status"] = json!("failed");
                    receipt["error"] = match v.pointer("/structuredContent/error") {
                        Some(error) if error.is_object() => error.clone(),
                        _ => json!(format!("OI tool error: {}", v["content"])),
                    };
                }
            }
            if !matches!(tool, "read_note" | "search_notes") {
                v = store_parts(app, call, v)?;
            }
            // Commit the remote correlation, result, and terminal state together.
            receipt["result"] = v;
            let saved = app.db.update_call(w, "tool_call", id, receipt)?;
            Ok(result_of(&saved))
        }
        Err(e) => {
            let msg = e.to_string();
            app.db
                .update_call(w, "tool_call", id, json!({"status":"failed","error":msg}))?;
            Ok(json!({"error":msg}))
        }
    }
}
async fn invoke(app: &App, w: &Work, dir: &[Value], call: &Value) -> Result<Value> {
    let owner = s(&w.run, "owner")?;
    let agent = s(&w.run, "agent_id")?;
    let sid = s(&w.run, "session_id")?;
    let id = s(call, "tool_id")?;
    if dir.iter().any(|t| t["source"] == "host" && t["id"] == id) {
        return host::execute(app, w, call).await;
    }
    let outcome:Result<Value>=async {
        let snapshot=json!(dir);
        let tool=app.catalog.authorize(owner,false,agent,id,&snapshot).map_err(anyhow::Error::msg)?;
        if call["entry"]=="direct" && tool["source"]=="oi" && tool["binding"]["workspace"].is_object() && tool["direct"]!=true {
            bail!("direct access to this workspace tool is disabled")
        }
        let mut effective_args=call["arguments"].clone();
        inject_workspace_session(app.cfg.workspace_service.as_deref(),&tool,sid,&mut effective_args)?;
        let args=&effective_args;
        if let Some(schema)=tool.get("input_schema").filter(|s|s.is_object()){
            let validator=jsonschema::validator_for(schema).map_err(|e|anyhow!("invalid tool schema: {e}"))?;
            if let Err(error) = validator.validate(args) {
                bail!("{}", errors::argument_failure(&error));
            }
        }
        if !app.db.renew(w,app.cfg.lease_seconds)?{bail!("run is no longer active")}
        if install::prepare(app,w,&tool,call)?{return Ok(pending(s(call,"id")?))}
        let host_review=tool["source"]=="oi" && app.catalog.native_config(&tool).map_err(anyhow::Error::msg)?.is_some_and(|ep|ep.requires_approval(&tool));
        if (host_review||tool["requires_approval"]==true||tool["approval"]=="required") && call["status"]!="approved"{
            app.db.update_call(w,"tool_call",s(call,"id")?,json!({"status":"awaiting_approval"}))?;
            return Ok(pending(s(call,"id")?))
        }
        match id{
            "device_apps" if tool["source"]=="builtin"=>device_apps::execute(app,w,call).await,
            "set_wakeup" if tool["source"]=="builtin"=>Ok(app.db.set_wakeup_tool(w,s(call,"id")?)?),
            name if tool["source"]=="builtin" && crate::store::matter::NAMES.contains(&name)=>Ok(app.db.matter_tool(w,s(call,"id")?,app.cfg.max_rounds)?),
            "ask_user"=>{
                app.db.update_call(w,"tool_call",s(call,"id")?,json!({"status":"awaiting_input","question":s(args,"question")?}))?;
                Ok(pending(s(call,"id")?))
            }
            "self.get"|"self.history"|"self.capabilities"|"self.update"|"self.restore"=>Ok(app.catalog.self_call(&w.run,&snapshot,call).map_err(anyhow::Error::msg)?),
            "sessions.history"=>Ok(host::history_for_tool(app.db.history(owner,sid)?)),
            "context.preview"=>super::preview_change(app,owner,sid,agent,args.get("patch")),
            "events.search"=>{
                if args["scope"]!="current_agent_inbox"{bail!("unsupported event scope")}
                let deliveries=app.db.list(owner,"delivery",None)?;
                let mut events=vec![];
                for delivery in objects(&deliveries) {
                    if delivery["target"]["agent_id"]==agent && delivery["target"]["session_id"].is_null() {
                        let mut event=app.db.get(owner,"event",s(&delivery,"event_id")?)?;
                        host::strip_projection(&mut event);
                        events.push(event);
                    }
                }
                Ok(json!(events))
            }
            "write_note"=>Ok(json!(app.notes.write_once(sid,s(call,"id")?,s(args,"description")?,s(args,"body")?)?)),
            "search_notes"=>Ok(json!(app.notes.search(sid,args["keyword"].as_str(),args["cursor"].as_str(),args["limit"].as_u64().unwrap_or(20) as usize)?)),
            "read_note"=>{
                let options: NoteReadOptions = serde_json::from_value(args.clone())?;
                // Code Mode members share the originating provider batch.
                let parent = call["parent_id"].as_str().map(|p| app.db.get(owner, "tool_call",p)).transpose()?;
                let budget = result_budget(w, parent.as_ref().unwrap_or(call));
                referenced_note(app,owner,sid,s(args,"note_ref")?,options,budget).await
            }
            _=>{
                let mut ctx=json!({"agent_id":agent,"session_id":sid,"run_id":w.run["id"],"tool_call_id":call["id"]});
                if let Some(r)=args["note_ref"].as_str(){
                    app.catalog.authorize(owner,false,agent,"read_note",&snapshot).map_err(anyhow::Error::msg)?;
                    // Existing Lua plugins receive the exact text (within the configured read budget).
                    ctx["note"]=referenced_note(app,owner,sid,r,NoteReadOptions{full:true,..Default::default()},usize::MAX).await?;
                }
                let cid=s(call,"id")?;
                let tracked=tool["effectful"]==true || tool["source"]=="mcp" || matches!(id,"plugins.install"|"plugins.set_enabled"|"settings.update");
                let mut tracking=json!({"tool_call_id":cid,"idempotency_key":cid,"dispatched_at_ms":chrono::Utc::now().timestamp_millis(),"service":tool["connection_key"],"arguments":args,"recovery":tool["recovery"]});
                if tool["source"] == "oi" {
                    tracking["binding"] = tool["binding"].clone();
                    tracking["binding_revision"] = tool["revision"].clone();
                    tracking["service"] = tool["binding"]["service"].clone();
                }
                if tool["source"]=="oi" && let Some(config)=app.catalog.native_config(&tool).map_err(anyhow::Error::msg)?{
                    let body=crate::catalog::Catalog::invocation(&tool,args,&tracking);
                    app.db.submit_native(w,cid,&config,tracking,body)?;
                    return Ok(pending(cid))
                }
                if tracked{app.db.begin_external(w,cid,tracking.clone())?;}
                let scope=ToolScope{owner,agent,directory:&snapshot};
                let output=app.catalog.execute_tracked(scope,id,args.clone(),&ctx,&tracking).await;
                let out=match output{
                    Ok(out)=>out,
                    Err(ref error) if tracked && error.starts_with("external outcome unknown:")=>{
                        let existing=app.db.get(owner,"tool_call",cid)?;
                        if done(&existing){return Ok(result_of(&existing))}
                        if !app.db.renew(w,app.cfg.lease_seconds)? {return Err(crate::store::StoreError::StaleLease.into())}
                        let recovered=app.catalog.recover(scope,id,args.clone(),&tracking).await;
                        if let Ok(v)=recovered {
                            if v["status"]=="completed"{return Ok(v["result"].clone())}
                            if v["status"]=="waiting" {app.db.update_call(w,"tool_call",cid,json!({"status":"accepted","job_id":v["job_id"]}))?;return Ok(pending(cid))}
                        }
                        app.db.update_call(w,"tool_call",cid,json!({"status":"unknown","recovery_status":"awaiting_verification"}))?;return Ok(pending(cid))
                    }
                    Err(e)=>return Err(anyhow!(e))
                };
                if tool["source"] == "oi" {
                    return Ok(install::reconcile(app,w,&tool,call,out).await);
                }
                let receipt=out.get("structuredContent").unwrap_or(&out);
                if matches!(receipt["status"].as_str(),Some("accepted"|"pending"|"waiting")) || (tracked && !receipt["job_id"].is_null() && receipt["status"]!="completed"){
                    app.db.update_call(w,"tool_call",cid,json!({"status":"accepted","job_id":receipt["job_id"]}))?;
                    return Ok(pending(s(call,"id")?))
                }
                Ok(out)
            }
        }
    }.await;
    // A verified installation atomically selects and refreshes the Service.
    if id == "device_apps"
        && outcome
            .as_ref()
            .is_ok_and(|v| v["refresh"]["revision"].is_number())
    {
        return outcome;
    }
    // These host operations commit their mutations and ToolCall receipt together.
    if (id == "set_wakeup" || crate::store::matter::NAMES.contains(&id)) && outcome.is_ok() {
        return outcome;
    }
    if outcome
        .as_ref()
        .ok()
        .is_some_and(|v| v.get("waiting_for").is_some())
    {
        let existing = app.db.get(owner, "tool_call", s(call, "id")?)?;
        if done(&existing) {
            return Ok(result_of(&existing));
        }
        return outcome;
    }
    settle(app, w, call, outcome)
}

#[cfg(test)]
mod alias_tests {
    use super::*;

    #[test]
    fn discovery_excludes_removed_workspace_even_when_service_is_selected() {
        let workspace = json!({"source":"oi","toolset":"t","binding":{
            "workspace":{"instance":"local","workspace_ref":"project"},
            "managed":{"legacy_workspace_ref":"old-project"}
        }});
        let service = json!({"source":"oi","toolset":"t"});
        let mut tools = vec![workspace.clone(), service.clone()];
        retain_session_choices(
            &mut tools,
            &json!({"workspaces":[
            {"instance":"remote","workspace_ref":"project"}
        ],"services":["t"]}),
        );
        assert_eq!(tools, vec![service]);
        let mut tools = vec![workspace.clone()];
        retain_session_choices(
            &mut tools,
            &json!({"workspaces":[
            {"instance":"local","workspace_ref":"old-project"}
        ],"services":[]}),
        );
        assert_eq!(tools, vec![workspace]);
        retain_session_choices(&mut tools, &json!({"workspaces":[]}));
        assert!(tools.is_empty());
    }

    #[test]
    fn legacy_workspace_session_is_trusted_only_for_the_declared_oi_contract() {
        let mut tool = json!({"source":"oi","binding":{"service":"workspace","workspace":{"workspace_ref":"project-a"}},
            "input_schema":{"properties":{"session_id":{"type":"string"}}}});
        let mut args = json!({"path":"README.md"});
        inject_workspace_session(Some("workspace"), &tool, "current", &mut args).unwrap();
        assert_eq!(args, json!({"session_id":"current","path":"README.md"}));
        for (service, source, declared, expected) in [
            (Some("workspace"), "oi", true, "current"),
            (Some("workspace"), "oi", false, "caller"),
            (Some("another"), "oi", true, "caller"),
            (None, "oi", true, "caller"),
            (Some("workspace"), "mcp", true, "caller"),
        ] {
            tool["source"] = json!(source);
            tool["input_schema"]["properties"] = if declared {
                json!({"session_id":{"type":"string"}})
            } else {
                json!({})
            };
            let mut args = json!({"session_id":"caller"});
            inject_workspace_session(service, &tool, "current", &mut args).unwrap();
            assert_eq!(args["session_id"], expected);
        }
    }

    #[test]
    fn self_management_has_no_implicit_program_aliases() {
        let dir = [
            json!({"id":"self.get","direct":true}),
            json!({"id":"self.update","direct":true}),
        ];
        for old in ["agents.get", "agents.update"] {
            assert_eq!(program_tool_id(&dir, old), None);
        }
        assert_eq!(program_tool_id(&dir, "self.get"), Some("self.get"));
        assert_eq!(program_tool_id(&dir, "self_dupdate"), Some("self.update"));
    }

    #[test]
    fn deferred_host_dispatch_checks_the_specific_accepted_request() {
        let dir = [
            "obsidian.search_notes",
            "notes.read",
            "media.open",
            "work.status",
        ]
        .map(|id| json!({"source":"host","id":id,"direct":true,"deferred":true}));
        let initial = json!(projected_schemas(
            &dir,
            false,
            &json!(["obsidian.search_notes"])
        ));
        let first = Offer {
            directory: &dir,
            schemas: &initial,
        };
        assert_eq!(
            first.native_id("obsidian_dsearch_unotes"),
            Some("obsidian.search_notes")
        );
        assert!(first.native_id("notes_dread").is_none());
        let next = json!(projected_schemas(&dir, false, &Value::Null));
        let later = Offer {
            directory: &dir,
            schemas: &next,
        };
        assert!(later.native_id("obsidian_dsearch_unotes").is_none());
    }

    #[test]
    fn deferred_alias_is_callable_only_from_programs() {
        let dir = [
            json!({"id":"office.work.read_file","source":"oi","model_name":"mac_read_file","direct":true}),
            json!({"id":"office.docs.lookup","source":"oi","model_name":"documents_lookup","direct":false}),
        ];
        assert_eq!(
            native_tool_id(&dir, "mac_read_file"),
            Some("office.work.read_file")
        );
        assert_eq!(native_tool_id(&dir, "documents_lookup"), None);
        assert_eq!(
            program_tool_id(&dir, "documents_lookup"),
            Some("office.docs.lookup")
        );
        assert_eq!(
            program_tool_id(&dir, "office.docs.lookup"),
            Some("office.docs.lookup")
        );
        assert_eq!(
            program_tool_id(&dir, "mac_read_file"),
            Some("office.work.read_file")
        );
        assert_eq!(program_tool_id(&dir, "another_service_lookup"), None);
    }
}

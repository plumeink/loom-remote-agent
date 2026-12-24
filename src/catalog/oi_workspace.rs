use super::*;

const ACTIONS: [&str; 11] = [
    "list_directory",
    "find_files",
    "search_content",
    "read_file",
    "write_file",
    "edit_file",
    "view_image",
    "exec_command",
    "write_stdin",
    "list_skills",
    "read_skill",
];
const RESERVED: [&str; 5] = [
    "code_exec",
    "search_tools",
    "refresh_context",
    "goal_complete",
    "session_control",
];

pub(super) enum OiScope {
    Exclude,
    AllowedInstances,
    AllInstances,
}

// Connection polling and admission choices are not transport credentials.
// They are evaluated live, without invalidating an unrelated pinned call.
pub(super) fn binding_revision(settings: &Value) -> Value {
    if settings["transport"] != "oi-http" || !settings["base_url"].is_string() {
        return settings["revision"].clone();
    }
    let mut stable = settings.clone();
    if let Some(obj) = stable.as_object_mut() {
        for key in [
            "revision",
            "refresh_interval_secs",
            "auto_workspaces",
            "auto_sync_instances",
            "workspace_management",
            "admitted_workspaces",
            "workspace_aliases",
            "instance_aliases",
        ] {
            obj.remove(key);
        }
    }
    json!(sha(&stable))
}

pub(super) fn instance_kind(entry: &Value) -> &'static str {
    let mut purpose = None;
    if let Some(caps) = entry["metadata"].get("capabilities") {
        let Some(caps) = caps.as_array() else {
            return "invalid";
        };
        for cap in caps {
            let kind = match cap.as_str() {
                Some("loom.workspace.manager.v1") => "manager",
                Some("loom.oic.v1") => "host-manager",
                Some("loom.workspace.v1") => "workspace",
                Some(other) if !other.starts_with("loom.workspace.") => continue,
                _ => return "invalid",
            };
            if purpose.replace(kind).is_some() {
                return "invalid";
            }
        }
    }
    let meta = &entry["metadata"];
    if meta.get("device_app").is_some() {
        return if meta["device_app"] == true
            && purpose.is_none()
            && entry.get("workspaces").is_none()
            && meta["enrollment_subject"].is_string()
        {
            "device-app"
        } else {
            "invalid"
        };
    }
    if meta.get("enrollment_subject").is_some() && purpose != Some("workspace") {
        return "invalid";
    }
    if entry.get("workspaces").is_some() {
        return "invalid";
    }
    purpose.unwrap_or("ordinary")
}

pub(super) fn bind_source(
    binding: &mut Value,
    settings: &Value,
    entry: &Value,
    action: &Value,
) -> R<()> {
    let kind = instance_kind(entry);
    if kind == "invalid" {
        return Err("invalid: conflicting or unsupported workspace purpose".into());
    }
    if let Some(revision) = entry["revision"].as_str().filter(|r| !r.is_empty()) {
        binding["expected_revision"] = json!(revision);
    }
    // A paired SDK host may accept a command without an exclusive resource.
    // Preserve the catalog's null route instead of guessing from its channel.
    binding["routing_key"] = action["routing_key"].clone();
    if action["action_revision"].is_string() {
        binding["action_revision"] = action["action_revision"].clone();
    }
    if let (Some(on_action), Some(on_instance)) =
        (action["host"].as_str(), entry["host_id"].as_str())
        && on_action != on_instance
    {
        return Err("invalid: inconsistent publication Host".into());
    }
    if let Some(package) = action["package"].as_str().filter(|p| !p.is_empty()) {
        binding["package"] = json!(id(package)?);
    }
    if kind == "ordinary" {
        let source = &binding["source"];
        if source["channel"] != entry["channel"]
            || source["app"] != entry["app"]
            || source["action"] != binding["member"]
        {
            return Err("invalid: instance member source mismatch".into());
        }
        binding["app_instance"] = json!(id(string(entry, "app")?)?);
    }
    if kind == "device-app" {
        let m = &entry["metadata"];
        let host = id(string(entry, "host_id")?)?;
        let instance = id(string(m, "instance")?)?;
        let subject = string(m, "enrollment_subject")?;
        if subject.len() != 64
            || !subject.bytes().all(|c| c.is_ascii_hexdigit())
            || entry["channel"] != host
            || binding["source"]["channel"] != host
            || binding["source"]["app"] != instance
            || (binding["package"].is_string() && binding["package"] != m["package"])
            || instance == "oic"
            || binding["source"]["action"] != binding["member"]
            || !binding["expected_revision"].is_string()
            || action.get("workspace_id").is_some_and(|w| !w.is_null())
        {
            return Err("invalid: inconsistent enrolled device publication".into());
        }
        binding["device_app"] = json!({"subject":subject,"instance":instance,
            "package":id(string(m,"package")?)?, "publisher":id(string(m,"publisher")?)?});
    }
    if kind == "host-manager" {
        let source = &binding["source"];
        let host = entry["host_id"]
            .as_str()
            .or(entry["host"].as_str())
            .filter(|h| !h.is_empty())
            .ok_or("invalid: missing management Host")?;
        if source["app"] != "oic"
            || source["action"] != binding["member"]
            || source["channel"].as_str().is_none_or(str::is_empty)
            || entry["channel"]
                .as_str()
                .is_some_and(|c| source["channel"] != c)
            || action["host"].as_str().is_some_and(|h| h != host)
        {
            return Err("invalid: inconsistent built-in OIC source".into());
        }
        binding["host_manager"] = json!(true);
        binding["host"] = json!(host);
    }
    if kind == "manager" {
        let host = entry["host_id"].as_str().or(entry["host"].as_str());
        if host.is_none_or(str::is_empty) || binding["source"]["channel"] != entry["channel"] {
            return Err("invalid: workspace manager source".into());
        }
        binding["manager"] = json!(true);
    }
    if kind == "ordinary" && action["workspace_id"].is_string() {
        return Err("invalid: workspace action lacks a workspace publication".into());
    }
    if let Some(host) = action["host"]
        .as_str()
        .or(entry["host_id"].as_str())
        .or(entry["host"].as_str())
        .filter(|h| !h.is_empty())
    {
        binding["host"] = json!(host);
    }
    // These opaque scope IDs are assertions made by the authenticated producer.
    // A matching action name or even a matching package cannot substitute for them.
    if let (Some(host), Some(execution), Some(access)) = (
        action["host"].as_str(),
        action["execution_scope"].as_str(),
        action["access_scope"].as_str(),
    ) && ![host, execution, access].iter().any(|x| x.is_empty())
    {
        binding["equivalence"] = json!([
            string(settings, "ois_instance_id")?,
            host,
            binding["source"]["app"],
            binding["source"]["action"],
            execution,
            access
        ]);
    }
    Ok(())
}

pub(super) fn matches_ref(profile: &Value, reference: &Value) -> bool {
    reference.is_string() && profile["workspace_ref"] == *reference
}

// OI's generic direct-caller convention; the RA-specific mapping stays here.
pub(crate) fn workspace_subject(owner: &str, actor: &str) -> String {
    use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
    format!(
        "actor1.{}.{}",
        URL_SAFE_NO_PAD.encode(owner),
        URL_SAFE_NO_PAD.encode(actor)
    )
}

// Only the trusted OIS enrollment path can attach this recipient to an
// aggregate. Compare here, before listing, selecting or re-authorizing tools.
pub(super) fn enrollment_subject(agent: &Value) -> String {
    sha(&json!([
        "workspace-device-v1",
        workspace_subject(
            agent["owner"].as_str().unwrap_or_default(),
            agent["id"].as_str().unwrap_or_default()
        )
    ]))
}

pub(super) fn policy_allows(agent: &Value, tool: &Value) -> bool {
    let managed = &tool["binding"]["managed"];
    if let Some(subject) = managed.get("enrollment_subject")
        && subject != &enrollment_subject(agent)
    {
        return false;
    }
    true
}

pub(super) enum ManagedAccess {
    Denied,
    Explicit,
    Admitted(Value),
    Automatic,
}

pub(super) fn admitted(refs: &Value, profile: &Value) -> bool {
    array(refs).any(|v| matches_ref(profile, v))
}

// Presentation only. Never use a display name, OS, or short Host label to
// reconstruct an OI binding. Selection and authorization retain the full IDs.
pub(super) fn attach_host_display(set: &Value, tools: &mut ToolDefinitions) {
    let Some(display) = set["host_display"].as_object() else {
        return;
    };
    for member in array(&set["members"]).filter_map(Value::as_str) {
        let Some(t) = tools.get_mut(member) else {
            continue;
        };
        if t["source"] != "oi" || t["toolset"] != set["id"] {
            continue;
        }
        let Some(info) = t["binding"]["host"].as_str().and_then(|h| display.get(h)) else {
            continue;
        };
        for key in ["host_name", "host_os"] {
            if let Some(value) = info[key].as_str() {
                t[key] = json!(value);
            }
        }
    }
}

fn host_label(host: &str) -> String {
    if let Some(hex) = host.strip_prefix("host-")
        && hex.len() == 32
        && hex.bytes().all(|b| b.is_ascii_hexdigit())
    {
        return format!("device-{}", &hex[24..]);
    }
    host.to_owned()
}

pub(super) fn target_label(host: Option<&str>, alias: &str) -> R<String> {
    let alias = id(alias)?;
    Ok(match host {
        Some(host) => format!("{}/{alias}", host_label(id(host)?)),
        None => alias.to_owned(),
    })
}

fn app_code(binding: &Value) -> R<&str> {
    binding["package"]
        .as_str()
        .or_else(|| binding["device_app"]["package"].as_str())
        .or_else(|| binding["source"]["app"].as_str())
        .filter(|s| !s.is_empty())
        .ok_or_else(|| "invalid: OI application identity".into())
}

pub(super) fn app_action_name(app: &str, member: &str) -> R<String> {
    let prefix = crate::engine::wire_name(app);
    let member = crate::engine::wire_name(member);
    if prefix.is_empty() || member.is_empty() {
        return Err("invalid: empty OI application or member name".into());
    }
    Ok(format!("{prefix}_{member}"))
}

// The public name describes a capability. Its target is a parameter supplied
// by RA and is never passed to the application's own input validator.
pub(super) fn project_tool(t: &mut Value, settings: &Value) -> R<()> {
    let b = &t["binding"];
    let workspace = b.get("workspace").or_else(|| b.get("managed"));
    let target = if let Some(w) = workspace {
        target_label(Some(string(w, "host")?), project_alias(settings, w)?)?
    } else {
        let sid = string(b, "instance_ref")?;
        let alias = settings["instance_aliases"]
            .get(sid)
            .and_then(Value::as_str)
            .or_else(|| b["device_app"]["instance"].as_str())
            .or_else(|| b["app_instance"].as_str())
            .unwrap_or(if b["host_manager"] == true {
                "oic"
            } else if b["manager"] == true {
                "workspace-manager"
            } else {
                sid
            });
        target_label(b["host"].as_str(), alias)?
    };
    let action = string(&b["source"], "action")?;
    let name = if workspace.is_some() && ACTIONS.contains(&action) {
        action.to_owned()
    } else {
        app_action_name(app_code(b)?, string(b, "member")?)?
    };
    t["model_name"] = json!(name);
    t["target"] = json!(target);
    Ok(())
}

pub(super) fn check_names(tools: &[Value]) -> R<()> {
    let mut names = BTreeMap::<String, &Value>::new();
    let mut destinations = BTreeMap::new();
    let mut routes = BTreeMap::new();
    for tool in tools {
        let id = string(tool, "id")?;
        let oi = tool["source"] == "oi";
        let name = crate::engine::model_name(tool, id);
        let limit = if tool["direct"] == true { 64 } else { 256 };
        if name.is_empty() || name.len() > limit {
            return Err(format!(
                "invalid: public tool name for {id} must be 1 to {limit} characters"
            ));
        }
        if RESERVED.contains(&name.as_str()) {
            return Err(format!(
                "conflict: model tool {name} is reserved by the host"
            ));
        }
        if let Some(previous) = names.insert(name.clone(), tool) {
            let prev_id = string(previous, "id")?;
            if !oi
                || previous["source"] != "oi"
                || previous["input_schema"] != tool["input_schema"]
                || previous["direct"] != tool["direct"]
                || previous["binding"]["source"]["action"] != tool["binding"]["source"]["action"]
                || (!ACTIONS.contains(&name.as_str())
                    && app_code(&previous["binding"]).ok() != app_code(&tool["binding"]).ok())
            {
                return Err(format!(
                    "conflict: model tool {name} has incompatible contracts in {prev_id} and {id}; select one source or publish distinct actions"
                ));
            }
        }
        if !oi {
            continue;
        }
        let b = &tool["binding"];
        let target = string(tool, "target")?;
        let destination = (
            &tool["instance"],
            &b["host"],
            &b["instance_ref"],
            &b["workspace"]["workspace_ref"],
        );
        if let Some(previous) = destinations.insert(target, destination)
            && previous != destination
        {
            return Err(format!(
                "conflict: model tool {name} has ambiguous target {target} at {id}; choose distinct workspace_aliases or instance_aliases"
            ));
        }
        if let Some(previous) = routes.insert((name.clone(), target), id) {
            return Err(format!(
                "conflict: model tool {name} on {target} is published by {previous} and {id}"
            ));
        }
    }
    Ok(())
}

// A partial selection (e.g. an offline Host) must not turn an ambiguous
// operation into an implicitly permitted default on the remaining Host.
pub(super) fn require_targets(tools: &mut [Value], partial: bool) {
    let mut seen = BTreeSet::new();
    let mut multiple = BTreeSet::new();
    for t in tools.iter().filter(|t| t["source"] == "oi") {
        if let Some(name) = t["model_name"].as_str()
            && !seen.insert(name)
        {
            multiple.insert(name.to_owned());
        }
    }
    for t in tools.iter_mut().filter(|t| t["source"] == "oi") {
        if partial
            || t["model_name"]
                .as_str()
                .is_some_and(|n| multiple.contains(n))
        {
            t["target_required"] = json!(true);
        }
    }
}

// The transport package is immutable on existing HOME installations. These
// host-owned selection settings extend its schema without replacing its source.
pub(super) fn settings_schema(package: &Value) -> Option<Value> {
    let mut def = package["manifest"].get("settings_schema")?.clone();
    if package["id"] == "internal-tools" && bundled::is_official(package) {
        let name =
            json!({"type":"string","minLength":1,"maxLength":64,"pattern":"^[a-zA-Z0-9_-]+$"});
        let identifier = json!({"type":"string","minLength":1,"maxLength":128});
        def["properties"]["transport"] = json!({"const":"oi-http"});
        def["properties"]["ois_instance_id"] = identifier.clone();
        for key in [
            "auto_workspaces",
            "auto_sync_instances",
            "workspace_management",
        ] {
            def["properties"][key] = json!({"type":"boolean"});
        }
        def["properties"]["admitted_workspaces"] =
            json!({"type":"array","items":identifier,"uniqueItems":true});
        def["properties"]["workspace_aliases"] =
            json!({"type":"object","additionalProperties":name});
        def["properties"]["workspace_owner"] = json!({"type":"string","minLength":1});
        def["required"] = json!(["base_url", "transport", "ois_instance_id"]);
        def["properties"]["instance_aliases"] =
            json!({"type":"object","additionalProperties":name});
    }
    Some(def)
}

pub(super) fn validate_settings(package: &Value, settings: &Value) -> R<()> {
    if let Some(def) = settings_schema(package) {
        schema(&def, settings)?;
    }
    if package["id"] != "internal-tools" || !bundled::is_official(package) {
        return Ok(());
    }
    if settings["transport"] == "oi-http" {
        crate::api::oi_connect::origin(string(settings, "base_url")?).map_err(err)?;
        id(string(settings, "ois_instance_id")?)?;
    }
    Ok(())
}

// Only the authenticated workspace publication can group private member
// instances. Refuse the whole publication if any member has another source.
pub(super) fn bind_managed(entry: &Value, tools: &mut [Value]) -> R<()> {
    if instance_kind(entry) == "invalid" {
        return Err("invalid: unsupported or conflicting workspace purpose".into());
    }
    if instance_kind(entry) == "workspace" {
        let info = &entry["metadata"];
        let reference = id(string(info, "workspace_id")?)?;
        let host = entry["host_id"]
            .as_str()
            .or(entry["host"].as_str())
            .ok_or("invalid: missing workspace Host")?;
        let channel = id(string(entry, "channel")?)?;
        let revision = string(entry, "revision")?;
        if tools.is_empty() || revision.is_empty() || host.is_empty() {
            return Err("invalid: empty workspace binding".into());
        }
        id(string(info, "manager_ref")?)?;
        for tool in tools {
            let b = &mut tool["binding"];
            let name = string(b, "member")?.to_owned();
            if b["source"]["channel"] != channel
                || b["transport"] != "http"
                || string(&b["source"], "app")?.is_empty()
            {
                return Err("conflict: workspace member has a different source".into());
            }
            b["managed"] = json!({"workspace_ref":reference,"host":host,"channel":channel,"revision":revision,
                "name":info["name"],"alias":info["alias"],"manager_ref":info["manager_ref"],"action":name});
            if let Some(subject) = entry["metadata"].get("enrollment_subject") {
                b["managed"]["enrollment_subject"] = subject.clone();
            }
            if let Some(policy) = info.get("directory_policy") {
                if policy["mode"] == "per_subject"
                    && (!matches!(
                        policy["subject_kind"].as_str(),
                        Some("session" | "agent" | "user")
                    ) || entry["subject_source"] != "core")
                {
                    return Err(
                        "forbidden: this workspace requires an approved Core subject issuer".into(),
                    );
                }
                b["managed"]["directory_policy"] = policy.clone();
            }
        }
    }
    Ok(())
}

pub(super) fn project_alias<'a>(settings: &'a Value, p: &'a Value) -> R<&'a str> {
    let reference = string(p, "workspace_ref")?;
    let alias = settings["workspace_aliases"]
        .get(reference)
        .and_then(Value::as_str)
        .or_else(|| p["alias"].as_str().filter(|v| !v.is_empty()))
        .unwrap_or(reference);
    if alias.is_empty() || id(alias).is_err() {
        return Err(format!(
            "invalid: choose an ASCII workspace_alias for {reference}"
        ));
    }
    Ok(alias)
}

fn tag_project(t: &mut Value, settings: &Value, p: &Value, instance: &str) -> R<()> {
    let mut w = json!({"capability_ref":t["capability_ref"],"instance":instance,"workspace_ref":p["workspace_ref"],"host":p["host"],
        "alias":project_alias(settings,p)?,"settings_revision":binding_revision(settings)});
    if let Some(label) = p["name"].as_str() {
        w["name"] = json!(label);
    }
    if !p["managed_revision"].is_null() {
        w["managed_revision"] = p["managed_revision"].clone();
    }
    w["manager_ref"] = p["manager_ref"].clone();
    t["binding"]["workspace"] = w;
    Ok(())
}

// References contain the connection and optional project for discovery and
// a digest of the immutable routing identity. Aliases, display names, live
// process IDs, transport credentials and revisions are deliberately excluded.
pub(super) fn capability_ref(tool: &Value, settings: &Value) -> R<String> {
    let b = &tool["binding"];
    let instance = string(tool, "instance")?;
    let w = &b["managed"];
    let source = &b["source"];
    let base = settings
        .get("ois_instance_id")
        .unwrap_or(&settings["base_url"]);
    let host = w.get("host").unwrap_or(&b["host"]);
    let channel = string(source, "channel")?;
    let key = if w.is_object() {
        json!([
            base,
            host,
            channel,
            b["instance_ref"],
            w["manager_ref"],
            w["workspace_ref"]
        ])
    } else {
        json!([
            base,
            host,
            channel,
            string(b, "instance_ref")?,
            string(source, "app")?
        ])
    };
    let mut reference = format!("{instance}:{}", sha(&key));
    if let Some(project) = w["workspace_ref"].as_str() {
        reference.push(':');
        reference.push_str(project);
    }
    Ok(reference)
}

fn action_ref(tool: &Value) -> R<&str> {
    string(&tool["binding"], "member")
}

pub(super) fn contains_member(choices: &Value, tool: &Value, settings: &Value) -> R<bool> {
    let key = capability_ref(tool, settings)?;
    let action = action_ref(tool)?;
    Ok(array(choices).any(|item| {
        item["ref"] == key
            && item
                .get("actions")
                .is_none_or(|actions| includes(actions, action))
    }))
}

fn validate_choices(choices: &Value) -> R<()> {
    let mut refs = BTreeSet::new();
    for item in choices
        .as_array()
        .ok_or("invalid: selection must be an array")?
    {
        let key = string(item, "ref")?;
        if key.is_empty()
            || !refs.insert(key)
            || item
                .as_object()
                .is_none_or(|o| o.keys().any(|k| k != "ref" && k != "actions"))
        {
            return Err("invalid: unexpected field, empty or duplicate selection ref".into());
        }
        if let Some(members) = item.get("actions") {
            let mut seen = BTreeSet::new();
            for action in members.as_array().filter(|v| !v.is_empty()).ok_or(
                "invalid: omit actions to select the entire instance or specify a non-empty list",
            )? {
                if action
                    .as_str()
                    .is_none_or(|id| id.is_empty() || !seen.insert(id))
                {
                    return Err("invalid: empty or duplicate action ref".into());
                }
            }
        }
    }
    Ok(())
}

fn covers(entry: &Value, item: &Value) -> bool {
    item["ref"] == entry["ref"]
        && entry.get("actions").is_none_or(|limit| {
            item["actions"]
                .as_array()
                .is_some_and(|ops| ops.iter().all(|op| array(limit).any(|member| member == op)))
        })
}

pub(crate) fn selectors(record: &Value) -> Vec<Value> {
    if record.get("oi_bindings").is_some() {
        return array(&record["workspaces"]).cloned().collect();
    }
    array(&record["selection"]).filter_map(|item| {
        let mut parts = item["ref"].as_str()?.splitn(3, ':');
        let instance = parts.next()?;
        parts.next()?;
        Some(json!({"capability_ref":item["ref"],"instance":instance,"workspace_ref":parts.next()?}))
    }).collect()
}

fn deduplicate(mut tools: Vec<Value>) -> R<Vec<Value>> {
    // Keep the workspace entry even when its ordinary alias sorts first.
    let mut keys = BTreeMap::new();
    for t in &tools {
        if let Some(key) = t["binding"].get("equivalence") {
            let preferred = (
                t["binding"]["workspace"].is_null(),
                string(t, "id")?.to_owned(),
            );
            let entry = keys
                .entry(key.to_string())
                .or_insert_with(|| preferred.clone());
            if preferred < *entry {
                *entry = preferred;
            }
        }
    }
    let mut alternatives: BTreeMap<String, Vec<Value>> = BTreeMap::new();
    tools.retain(|t| {
        let Some(key) = t["binding"].get("equivalence") else {
            return true;
        };
        let winner = &keys[&key.to_string()].1;
        if t["id"] == *winner {
            return true;
        }
        alternatives.entry(winner.clone()).or_default().push(json!({
            "id":t["id"],"instance_ref":t["binding"]["instance_ref"],"member":t["binding"]["member"]
        }));
        false
    });
    // Metadata for diagnostics only. Authorization always uses the winning
    // binding and never walks these candidates when a call fails.
    for tool in &mut tools {
        if let Some(origins) = alternatives.remove(string(tool, "id")?) {
            tool["also_available_via"] = json!(origins);
        }
    }
    check_names(&tools)?;
    Ok(tools)
}

impl Catalog {
    pub(super) fn managed_access(&self, agent: &Value, instance: &str) -> R<ManagedAccess> {
        let plugin = self.get("plugin", instance)?;
        let settings = self.get("settings", instance)?;
        let owner = string(agent, "owner")?;
        if plugin["package"] != "internal-tools"
            || settings["transport"] != "oi-http"
            || (plugin["allowed_owners"].is_array() && !includes(&plugin["allowed_owners"], owner))
            || (plugin["allowed_agents"].is_array()
                && !includes(&plugin["allowed_agents"], string(agent, "id")?))
        {
            return Ok(ManagedAccess::Denied);
        }
        if settings["auto_workspaces"] == true && settings["workspace_owner"] == owner {
            Ok(ManagedAccess::Automatic)
        } else if settings["workspace_owner"] == owner && settings["admitted_workspaces"].is_array()
        {
            Ok(ManagedAccess::Admitted(
                settings["admitted_workspaces"].clone(),
            ))
        } else {
            Ok(ManagedAccess::Explicit)
        }
    }

    pub(super) fn merge_pinned_oi(&self, agent: &Value, pinned: &[Value]) -> R<Value> {
        let mut tools = self.selected_members(agent, OiScope::Exclude)?;
        tools.extend(pinned.iter().filter(|t| t["source"] == "oi").cloned());
        tools.sort_by(|a, b| a["id"].as_str().cmp(&b["id"].as_str()));
        check_names(&tools)?;
        Ok(json!(tools))
    }

    pub fn tools_with_pinned_oi(
        &self,
        owner: &str,
        admin: bool,
        agent_id: &str,
        pinned: &[Value],
    ) -> R<Value> {
        self.merge_pinned_oi(&self.get_agent(owner, admin, agent_id)?, pinned)
    }

    /// A persisted Session remains conversational if its OI selection is lost.
    /// Selecting a new Workspace or authorizing a call always uses the strict path.
    pub fn run_tools(
        &self,
        owner: &str,
        admin: bool,
        agent_id: &str,
        record: &Value,
    ) -> R<(Value, Option<String>)> {
        let mut agent = self.get_agent(owner, admin, agent_id)?;
        // Pin non-OI bindings at Run admission. Authorization is rechecked on dispatch.
        if record["agent_snapshot"]["id"] == agent_id && !record["refresh_base_call_id"].is_string()
        {
            let snapshot = super::management::normalized(record["agent_snapshot"].clone())?;
            for k in ["tools", "extensions", "self_management"] {
                agent[k] = snapshot[k].clone();
            }
        }
        if let Some(pins) = record["oi_bindings"].as_array() {
            self.restore_selection(&agent, pins, record["workspace_diagnostic"].as_str())
        } else {
            self.project_selection(&agent, record, false)
        }
    }

    // One projection feeds both views and live authorization. Never group by a
    // presentation label or use the first match for an ambiguous destination.
    fn capability_members(&self, agent: &Value, scope: OiScope) -> R<Vec<Value>> {
        let mut members = self.selected_members(agent, scope)?;
        let mut connections = BTreeMap::new();
        for t in members.iter_mut().filter(|t| t["source"] == "oi") {
            let instance = string(t, "instance")?.to_owned();
            if !connections.contains_key(&instance) {
                connections.insert(instance.clone(), self.get("settings", &instance)?);
            }
            let settings = &connections[&instance];
            if binding_revision(settings) != t["settings_revision"] {
                return Err("conflict: OIS connection changed during selection".into());
            }
            t["capability_ref"] = json!(capability_ref(t, settings)?);
            t["direct"] = json!(false);
            if let Some(mut w) = t["binding"].get("managed").cloned() {
                w["managed_revision"] = w["revision"].clone();
                let action = string(&t["binding"]["source"], "action")?;
                t["direct"] =
                    json!(ACTIONS.contains(&action) && agent["workspace_code_mode_only"] != true);
                tag_project(t, settings, &w, &instance)?;
            }
            project_tool(t, settings)?;
        }
        Ok(members)
    }

    fn capability_rows(&self, agent: &Value, all: bool) -> R<Value> {
        let scope = if all {
            OiScope::AllInstances
        } else {
            OiScope::AllowedInstances
        };
        Self::rows_from_members(agent, all, &self.capability_members(agent, scope)?)
    }

    fn rows_from_members(agent: &Value, all: bool, members: &[Value]) -> R<Value> {
        let mut rows = BTreeMap::new();
        for t in members.iter().filter(|t| t["source"] == "oi") {
            let key = string(t, "capability_ref")?;
            let b = &t["binding"];
            let w = &b["workspace"];
            let app = if w.is_object() {
                "workspace"
            } else {
                app_code(b)?
            };
            let whole = all
                || !array(&agent["allowed_selection"])
                    .any(|choice| choice["ref"] == key && choice["actions"].is_array());
            let host = w.get("host").unwrap_or(&b["host"]);
            let name = w["name"]
                .as_str()
                .or(w["alias"].as_str())
                .or(b["source"]["app"].as_str())
                .unwrap_or(app);
            let row = rows.entry(key.to_string()).or_insert_with(|| json!({
                "ref":key, "kind":if w.is_object() {"workspace"} else {"app"},
                "app":app, "name":name, "instance":t["instance"], "instance_ref":b["instance_ref"],
                "channel":b["source"]["channel"], "host":host, "host_name":t["host_name"], "host_os":t["host_os"],
                "workspace_ref":w["workspace_ref"], "alias":w["alias"], "target":t["target"],
                "directory_policy":b["managed"]["directory_policy"], "ready":true, "whole":whole,
                "management":b["manager"] == true || b["host_manager"] == true, "actions":[]
            }));
            let id = action_ref(t)?;
            if array(&row["actions"]).any(|op| op["id"] == id) {
                return Err(format!("conflict: ambiguous action {key}/{id}"));
            }
            row["actions"].as_array_mut().unwrap().push(json!({"id":id,
                "name":b["source"]["action"], "model_name":t["model_name"]}));
        }
        Ok(Value::Array(rows.into_values().collect()))
    }

    pub fn capabilities_for(
        &self,
        owner: &str,
        admin: bool,
        agent_id: &str,
        all: bool,
    ) -> R<Value> {
        if all && !admin {
            return Err("forbidden: listing all instances requires admin".into());
        }
        self.capability_rows(&self.get_agent(owner, admin, agent_id)?, all)
    }

    pub fn workspaces_for(&self, owner: &str, admin: bool, agent_id: &str, all: bool) -> R<Value> {
        let rows = self.capabilities_for(owner, admin, agent_id, all)?;
        Ok(Value::Array(
            array(&rows)
                .filter(|r| r["kind"] == "workspace")
                .cloned()
                .map(Self::workspace_view)
                .collect(),
        ))
    }

    fn workspace_view(mut row: Value) -> Value {
        row["actions"] = Value::Array(
            array(&row["actions"])
                .map(|op| op["name"].clone())
                .collect(),
        );
        row
    }

    // Check enrollment and assemble the Workspace from the same authorized
    // snapshot. A second Host can advertise the same project name or local ID.
    pub(crate) fn joined_workspace(
        &self,
        owner: &str,
        agent_id: &str,
        connection: &str,
        host: &str,
        subject: &str,
    ) -> R<Option<Value>> {
        let agent = self.get_agent(owner, false, agent_id)?;
        let mut members = self.capability_members(&agent, OiScope::AllowedInstances)?;
        members.retain(|tool| {
            let managed = &tool["binding"]["managed"];
            tool["source"] == "oi"
                && tool["instance"] == connection
                && managed["host"] == host
                && managed["enrollment_subject"] == subject
        });
        let rows = Self::rows_from_members(&agent, false, &members)?;
        Ok(array(&rows)
            .find(|row| row["kind"] == "workspace")
            .cloned()
            .map(Self::workspace_view))
    }

    fn validate_additions(&self, a: &Value, choices: &Value, previous: &Value, all: bool) -> R<()> {
        // Preserve an unavailable choice for diagnostics. A transition from
        // "whole" to named actions must validate the names against the live
        // directory: even an allowed instance may not export those actions.
        let mut added = array(choices)
            .filter(|item| {
                !array(previous)
                    .any(|old| old == *item || old["actions"].is_array() && covers(old, item))
            })
            .peekable();
        if added.peek().is_none() {
            return Ok(());
        }
        let rows = self.capability_rows(a, all)?;
        for item in added {
            let key = string(item, "ref")?;
            let row = array(&rows)
                .find(|row| row["ref"] == key)
                .ok_or_else(|| format!("forbidden: unavailable instance or project {key}"))?;
            if item.get("actions").is_none() {
                if row["whole"] != true {
                    return Err(format!("forbidden: select individual actions for {key}"));
                }
            } else if array(&item["actions"])
                .any(|op| !array(&row["actions"]).any(|act| act["id"] == *op))
            {
                return Err(format!(
                    "forbidden: action outside the available scope for {key}"
                ));
            }
        }
        Ok(())
    }

    pub(super) fn validate_agent_selection(&self, a: &Value, previous: Option<&Value>) -> R<()> {
        if [
            "workspace_policy",
            "allowed_workspaces",
            "default_workspace",
            "default_workspaces",
            "default_services",
            "services",
            "workspaces",
            "workspace",
            "selection",
        ]
        .iter()
        .any(|k| a.get(*k).is_some())
            || a["grants"].get("service_hosts").is_some()
            || a["grants"].get("installed_sources").is_some()
            || a.get("workspace_code_mode_only")
                .is_some_and(|v| !v.is_boolean())
        {
            return Err(
                "invalid: use allowed_selection and default_selection for OI capabilities".into(),
            );
        }
        // Native and plug-in tools still use bindings. OI is selected once,
        // by stable ref, and cannot also be selected by implementation ID.
        for (kind, key) in [("tool", "tools"), ("toolset", "toolsets")] {
            let bindings = array(&a["tools"]).filter_map(|binding| {
                binding[kind]
                    .as_str()
                    .or_else(|| (kind == "tool").then(|| binding.as_str()).flatten())
            });
            let grants = array(&a["grants"][key]).filter_map(Value::as_str);
            for id in bindings.chain(grants).filter(|id| id.contains('.')) {
                if self.get(kind, id).is_ok_and(|v| v["source"] == "oi") {
                    return Err(format!(
                        "invalid: select OI instance {id} via allowed_selection and default_selection"
                    ));
                }
            }
        }
        let old = previous.unwrap_or(&Value::Null);
        if let Some(allowed) = a.get("allowed_selection") {
            validate_choices(allowed)?;
            self.validate_additions(a, allowed, &old["allowed_selection"], true)?;
        }
        if let Some(defaults) = a.get("default_selection") {
            validate_choices(defaults)?;
            if let Some(allowed) = a.get("allowed_selection")
                && array(defaults).any(|item| !array(allowed).any(|entry| covers(entry, item)))
            {
                return Err("forbidden: default_selection exceeds allowed_selection".into());
            }
            self.validate_additions(a, defaults, &old["default_selection"], false)?;
            if array(defaults).next().is_some() && old["default_selection"] != *defaults {
                let (tools, _) =
                    self.project_selection(a, &json!({"selection":defaults}), false)?;
                if array(&tools).any(|t| {
                    t["binding"]["manager"] == true || t["binding"]["host_manager"] == true
                }) {
                    return Err("forbidden: management requires explicit Session opt-in".into());
                }
            }
        }
        Ok(())
    }

    pub fn prepare_selection(
        &self,
        agent: &Value,
        previous: Option<&Value>,
        input: &Value,
    ) -> R<Value> {
        if [
            "workspaces",
            "workspace",
            "services",
            "allowed_selection",
            "default_selection",
        ]
        .iter()
        .any(|k| input.get(*k).is_some())
        {
            return Err("invalid: use selection for Session capabilities".into());
        }
        let selection = input
            .get("selection")
            .or_else(|| previous.and_then(|p| p.get("selection")))
            .or_else(|| agent.get("default_selection"))
            .cloned()
            .unwrap_or_else(|| json!([]));
        validate_choices(&selection)?;
        let old = previous.unwrap_or(&Value::Null);
        self.validate_additions(agent, &selection, &old["selection"], false)?;
        let result = json!({"selection":selection});
        if selection.as_array().is_some_and(|v| !v.is_empty()) {
            self.project_selection(agent, &result, previous.is_none())?;
        }
        Ok(result)
    }

    pub fn preview_selection(
        &self,
        agent: &Value,
        previous: Option<&Value>,
        body: &Value,
    ) -> R<Value> {
        let selected = self.prepare_selection(agent, previous, body)?;
        Ok(self
            .project_selection(agent, &selected, previous.is_none())?
            .0)
    }

    pub(super) fn recheck_oi(&self, agent: &Value, old: &Value) -> R<Value> {
        let tools = self.capability_members(agent, OiScope::AllowedInstances)?;
        Ok(Value::Array(
            tools
                .into_iter()
                .filter(|t| {
                    t["source"] == "oi"
                        && t["instance"] == old["instance"]
                        && t["binding"]["instance_ref"] == old["binding"]["instance_ref"]
                        && t["binding"]["managed"]["workspace_ref"]
                            == old["binding"]["managed"]["workspace_ref"]
                })
                .collect(),
        ))
    }

    pub(super) fn project_selection(
        &self,
        agent: &Value,
        record: &Value,
        strict: bool,
    ) -> R<(Value, Option<String>)> {
        let mut missing = BTreeMap::new();
        let mut errors = Vec::new();
        for item in array(&record["selection"]) {
            let key = string(item, "ref")?;
            let actions: BTreeSet<_> = array(&item["actions"]).filter_map(Value::as_str).collect();
            if item.get("actions").is_none()
                && array(&agent["allowed_selection"])
                    .any(|cap| cap["ref"] == key && cap["actions"].is_array())
            {
                errors.push(format!(
                    "forbidden: {key} now permits individual actions only"
                ));
            }
            missing.insert(key, (item.get("actions").is_none(), actions, false));
        }
        let mut result = Vec::new();
        let scope = if missing.is_empty() {
            OiScope::Exclude
        } else {
            OiScope::AllowedInstances
        };
        for t in self.capability_members(agent, scope)? {
            if t["source"] == "oi" {
                let Some((whole, actions, matched)) =
                    missing.get_mut(string(&t, "capability_ref")?)
                else {
                    continue;
                };
                let found = actions.remove(action_ref(&t)?);
                if !*whole && !found {
                    continue;
                }
                *matched = true;
            }
            result.push(t);
        }
        for (key, (_, actions, matched)) in missing {
            if !matched || !actions.is_empty() {
                errors.push(format!(
                    "forbidden: unavailable instance, project or action in {key}"
                ));
            }
        }
        if strict && !errors.is_empty() {
            return Err(errors.join("; "));
        }
        let mut result = deduplicate(result)?;
        require_targets(&mut result, !errors.is_empty());
        Ok((
            Value::Array(result),
            (!errors.is_empty()).then(|| errors.join("; ")),
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn managed_example() -> (Value, Vec<Value>) {
        let tools = ACTIONS
            .iter()
            .map(|action| {
                json!({"source":"oi","instance":"office","binding":{
                    "instance_ref":"managed","transport":"http","member":action,
                    "source":{"channel":"mac","app":"project-files","action":action}
                }})
            })
            .collect();
        (
            json!({"id":"managed","revision":"v1","host":"mac","channel":"mac","metadata":{
            "workspace_id":"one","manager_ref":"manager","name":"Project","alias":"project",
            "capabilities":["loom.workspace.v1"]}}),
            tools,
        )
    }

    #[test]
    fn device_app_contract_is_bound_to_one_host_and_cannot_claim_management() {
        let mut service = json!({"channel":"pc","host_id":"pc","revision":"r","metadata":{
            "device_app":true,"enrollment_subject":enrollment_subject(&json!({"id":"a","owner":"u"})),
            "package":"editor","instance":"docs","publisher":"lab"}});
        let mut b = json!({"member":"open","source":{"channel":"pc","app":"docs","action":"open"}});
        assert_eq!(instance_kind(&service), "device-app");
        bind_source(&mut b, &json!({}), &service, &json!({})).unwrap();
        assert_eq!(
            b["device_app"]["subject"],
            service["metadata"]["enrollment_subject"]
        );
        assert!(b.get("managed").is_none());
        b["source"]["app"] = json!("another");
        assert!(bind_source(&mut b, &json!({}), &service, &json!({})).is_err());
        service["metadata"]["capabilities"] = json!(["loom.oic.v1"]);
        assert_eq!(instance_kind(&service), "invalid");
        service["metadata"]["capabilities"] = json!([]);
        service["metadata"]["enrollment_subject"] = Value::Null;
        assert_eq!(instance_kind(&service), "invalid");
    }

    #[test]
    fn invitation_scope_survives_explicit_grants() {
        let a = json!({"owner":"user","id":"a"});
        let t = json!({"instance":"demo","binding":{"managed":{"workspace_ref":"w",
            "enrollment_subject":enrollment_subject(&a)}}});
        assert!(policy_allows(&a, &t));
        assert!(!policy_allows(&json!({"owner":"another","id":"a"}), &t));
        assert!(!policy_allows(
            &json!({"owner":"user","id":"b","allowed_selection":[{"ref":"demo"}]}),
            &t
        ));
    }

    #[test]
    fn managed_catalog_rejects_missing_manager_or_wrong_channel() {
        let (mut entry, mut tools) = managed_example();
        bind_managed(&entry, &mut tools).unwrap();
        assert_eq!(tools[0]["binding"]["managed"]["revision"], "v1");
        let mut altered = tools.clone();
        altered[0]["binding"]["source"]["channel"] = json!("elsewhere");
        assert!(bind_managed(&entry, &mut altered).is_err());
        entry["metadata"]["manager_ref"] = Value::Null;
        assert!(bind_managed(&entry, &mut tools).is_err());
    }

    #[test]
    fn managed_authorization_honors_instance_scope_and_run_revision() {
        let home = tempfile::tempdir().unwrap();
        let catalog = Catalog::open(home.path()).unwrap();
        let inst = catalog
            .save(
                "plugin",
                "office",
                json!({"id":"office","enabled":true,
            "package":"internal-tools","version":crate::catalog::OI_VERSION,"allowed_owners":["user","qa"],
            "allowed_agents":["auto","explicit","outsider"]}),
                None,
                None,
            )
            .unwrap();
        let settings = catalog
            .save(
                "settings",
                "office",
                json!({"transport":"oi-http",
            "workspace_owner":"qa","auto_workspaces":true}),
                None,
                None,
            )
            .unwrap();
        let (service, mut tools) = managed_example();
        bind_managed(&service, &mut tools).unwrap();
        let set = "office.managed";
        let mut members = vec![];
        for tool in &mut tools {
            let key = format!("{set}.{}", string(&tool["binding"], "member").unwrap());
            tool["id"] = json!(key);
            tool["toolset"] = json!(set);
            tool["settings_revision"] = settings["revision"].clone();
            tool["instance_revision"] = inst["revision"].clone();
            catalog
                .save("tool", &key, tool.clone(), None, None)
                .unwrap();
            members.push(key);
        }
        catalog
            .save(
                "toolset",
                set,
                json!({"id":set,"source":"oi","instance":"office",
            "instance_revision":inst["revision"],"settings_revision":settings["revision"],
            "members":members,"ready":true}),
                None,
                None,
            )
            .unwrap();
        let auto = json!({"id":"auto","owner":"qa"});
        let selection =
            json!({"selection":[{"ref":catalog.capability_rows(&auto, false).unwrap()[0]["ref"]}]});
        let directory = |a: &Value, selected: &Value| {
            catalog.preview_selection(a, None, selected).map(|tools| {
                json!(
                    array(&tools)
                        .filter(|t| t["source"] == "oi")
                        .collect::<Vec<_>>()
                )
            })
        };
        assert_eq!(array(&directory(&auto, &selection).unwrap()).count(), 11);
        let mut explicit = json!({"id":"explicit","owner":"user"});
        assert!(directory(&explicit, &selection).is_err());
        let reference = catalog.capability_rows(&explicit, true).unwrap()[0]["ref"].clone();
        explicit["allowed_selection"] = json!([{"ref":reference}]);
        assert!(
            directory(&explicit, &json!({}))
                .unwrap()
                .as_array()
                .unwrap()
                .is_empty()
        );
        assert_eq!(
            array(&directory(&explicit, &selection).unwrap()).count(),
            11
        );
        explicit["id"] = json!("outsider");
        explicit["owner"] = json!("other");
        assert!(directory(&explicit, &selection).is_err());
        explicit["id"] = json!("blocked");
        explicit["owner"] = json!("qa");
        assert!(directory(&explicit, &selection).is_err());
    }

    #[test]
    fn existing_session_can_chat_after_workspace_is_unavailable() {
        let home = tempfile::tempdir().unwrap();
        let catalog = Catalog::open(home.path()).unwrap();
        catalog
            .create_agent("owner", false, json!({"id":"assistant"}))
            .unwrap();
        let selected = json!({"selection":[{"ref":"office:digest:one"}]});
        let agent = catalog.get_agent("owner", false, "assistant").unwrap();
        assert!(catalog.preview_selection(&agent, None, &selected).is_err());
        let (tools, reason) = catalog
            .run_tools("owner", false, "assistant", &selected)
            .unwrap();
        assert!(reason.is_some());
        assert!(array(&tools).all(|t| t["source"] != "oi"));
        assert!(array(&tools).any(|t| t["id"] == "read_note"));
        let pinned = json!({"id":"office.a.read","model_name":"read_file","target":"mac/one","direct":true,"source":"oi"});
        let refreshed = catalog
            .tools_with_pinned_oi("owner", false, "assistant", &[pinned])
            .unwrap();
        assert!(
            array(&refreshed).any(|t| t["model_name"] == "read_file" && t["target"] == "mac/one")
        );
        assert!(array(&refreshed).any(|t| t["id"] == "read_note"));
    }

    #[test]
    fn refs_differ_by_origin_and_project_but_ignore_alias_and_revision() {
        let (entry, mut tools) = managed_example();
        bind_managed(&entry, &mut tools).unwrap();
        let settings = json!({"ois_instance_id":"office-1"});
        let key = capability_ref(&tools[0], &settings).unwrap();
        for t in &tools {
            assert_eq!(capability_ref(t, &settings).unwrap(), key);
        }
        for field in ["host", "manager_ref", "workspace_ref"] {
            let mut changed = tools[0].clone();
            changed["binding"]["managed"][field] = json!("different");
            assert_ne!(capability_ref(&changed, &settings).unwrap(), key);
        }
        assert_ne!(
            capability_ref(&tools[0], &json!({"ois_instance_id":"other"})).unwrap(),
            key
        );
        let mut changed = tools[0].clone();
        changed["binding"]["managed"]["revision"] = json!("v2");
        changed["binding"]["managed"]["alias"] = json!("new-name");
        assert_eq!(capability_ref(&changed, &settings).unwrap(), key);
    }

    #[test]
    fn device_target_is_stable_and_independent_of_the_alias_and_display_name() {
        let mut browser = json!({"id":"office.opaque.navigate","source":"oi","binding":{
            "instance_ref":"device-browser-2398e","host":"host-0123456789abcdef0123456789abcdef",
            "member":"navigate","source":{"action":"navigate","app":"personal"},
            "device_app":{"package":"browser","instance":"personal"}
        }});
        project_tool(&mut browser, &Value::Null).unwrap();
        assert_eq!(browser["model_name"], "browser_navigate");
        assert_eq!(browser["target"], "device-89abcdef/personal");
        let mut tools = BTreeMap::from([("office.opaque.navigate".to_owned(), browser.clone())]);
        let set = json!({"members":["office.opaque.navigate"],
            "host_display":{"host-0123456789abcdef0123456789abcdef":{"host_name":"桌面","host_os":"windows"}}});
        attach_host_display(&set, &mut tools);
        assert_eq!(tools["office.opaque.navigate"]["host_name"], "桌面");
        assert_eq!(tools["office.opaque.navigate"]["target"], browser["target"]);
        project_tool(
            &mut browser,
            &json!({"instance_aliases":{"device-browser-2398e":"work"}}),
        )
        .unwrap();
        assert_eq!(browser["target"], "device-89abcdef/work");
        assert_eq!(browser["model_name"], "browser_navigate");
        assert_eq!(
            app_action_name("My-App", "read-item").unwrap(),
            "my_app_read_item"
        );
    }

    #[test]
    fn browser_instances_on_one_host_share_a_name_but_never_a_destination() {
        let mut tools = vec![];
        for instance in ["personal", "work"] {
            let mut t = json!({"id":format!("office.{instance}.navigate"),"source":"oi",
            "input_schema":{"type":"object"},"binding":{
                "instance_ref":instance,"host":"desk","member":"navigate",
                "source":{"app":instance,"action":"navigate"},
                "device_app":{"package":"browser","instance":instance}
            }});
            project_tool(&mut t, &Value::Null).unwrap();
            assert_eq!(t["model_name"], "browser_navigate");
            assert_eq!(t["target"], format!("desk/{instance}"));
            tools.push(t);
        }
        check_names(&tools).unwrap();
        require_targets(&mut tools, false);
        assert!(tools.iter().all(|t| t["target_required"] == true));
        project_tool(
            &mut tools[1],
            &json!({"instance_aliases":{"work":"personal"}}),
        )
        .unwrap();
        assert!(
            check_names(&tools)
                .unwrap_err()
                .contains("ambiguous target")
        );
    }

    #[test]
    fn a_repeated_name_requires_distinct_routes_and_the_same_contract() {
        let mut first = json!({"id":"office.a.read","source":"oi","model_name":"read_file",
           "target":"desk/code","binding":{"instance_ref":"one","source":{"action":"read_file"}},
           "direct":true,"input_schema":{"type":"object"}});
        let mut second = first.clone();
        second["id"] = json!("office.b.read");
        second["binding"]["instance_ref"] = json!("two");
        assert!(
            check_names(&[first.clone(), second.clone()])
                .unwrap_err()
                .contains("ambiguous target")
        );
        second["target"] = json!("lab/code");
        check_names(&[first.clone(), second.clone()]).unwrap();
        second["input_schema"]["required"] = json!(["a"]);
        assert!(
            check_names(&[first.clone(), second])
                .unwrap_err()
                .contains("incompatible")
        );
        assert!(check_names(&[first.clone(), json!({"id":"read.file","direct":false})]).is_err());
        first["model_name"] = json!("refresh_context");
        assert!(check_names(&[first]).unwrap_err().contains("reserved"));
    }

    #[test]
    fn instance_catalog_rejects_service_settings_and_manual_bindings() {
        let home = tempfile::tempdir().unwrap();
        let catalog = Catalog::open(home.path()).unwrap();
        let pkg = catalog.get("package", "internal-tools/2.0.0").unwrap();
        let settings = json!({"base_url":"http://localhost:9876","transport":"oi-http",
                              "ois_instance_id":"office","instance_aliases":{"ref-1":"desk"}});
        validate_settings(&pkg, &settings).unwrap();
        for key in ["workspaces", "service_aliases", "catalog_service"] {
            let mut old = settings.clone();
            old[key] = json!([]);
            assert!(validate_settings(&pkg, &old).is_err());
        }
    }

    #[test]
    fn any_binding_revision_change_requires_a_new_snapshot() {
        let home = tempfile::tempdir().unwrap();
        let catalog = Catalog::open(home.path()).unwrap();
        let old = json!({"id":"office.bench.read","source":"oi","revision":"r1"});
        let replacement = json!({"id":"office.bench.read","source":"oi","revision":"r2"});
        assert!(catalog.checked_member(&old, &json!([replacement])).is_err());
    }
}

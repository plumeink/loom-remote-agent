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
    ListWorkspaces,
}

// Connection polling and admission choices are not transport credentials.
// They are evaluated live, without invalidating an unrelated pinned call.
pub(super) fn binding_revision(settings: &Value) -> Value {
    if settings["transport"] != "oi-http" || !settings["base_url"].is_string() {
        return settings["revision"].clone();
    }
    let mut stable = settings.clone();
    if let Some(obj) = stable.as_object_mut() {
        if obj
            .get("workspaces")
            .and_then(Value::as_array)
            .is_some_and(Vec::is_empty)
        {
            obj.remove("workspaces");
        }
        for key in [
            "revision",
            "refresh_interval_secs",
            "auto_workspaces",
            "auto_sync_services",
            "workspace_management",
            "admitted_workspaces",
            "workspace_aliases",
            "service_aliases",
        ] {
            obj.remove(key);
        }
    }
    json!(sha(&stable))
}

pub(super) fn service_kind(service: &Value) -> &'static str {
    let mut purpose = None;
    if let Some(caps) = service["metadata"].get("capabilities") {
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
    let meta = &service["metadata"];
    if meta.get("device_app").is_some() {
        return if meta["device_app"] == true
            && purpose.is_none()
            && service.get("workspaces").is_none()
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
    match (purpose, service.get("workspaces").is_some()) {
        (Some("manager" | "host-manager"), true) => "invalid",
        (Some(kind), _) => kind,
        (None, true) => "workspace", // compatibility with the fixed-role catalog
        _ => "ordinary",
    }
}

pub(super) fn bind_source(
    binding: &mut Value,
    settings: &Value,
    service: &Value,
    action: &Value,
) -> R<()> {
    let kind = service_kind(service);
    if kind == "invalid" {
        return Err("invalid: conflicting or unsupported workspace purpose".into());
    }
    // Modern OIS publications expose opaque contract metadata and a
    // publication revision. Other clients can treat them as ordinary Services.
    if let Some(revision) = service["revision"].as_str().filter(|r| !r.is_empty())
        && (kind == "ordinary"
            || kind == "device-app"
            || kind == "host-manager"
            || service["metadata"]["workspace_id"].is_string()
            || (kind == "manager" && service["host_id"].is_string()))
    {
        binding["expected_revision"] = json!(revision);
    }
    // A paired SDK host may accept a command without an exclusive resource.
    // Preserve the catalog's null route instead of guessing from its channel.
    binding["routing_key"] = action["routing_key"].clone();
    if action["action_revision"].is_string() {
        binding["action_revision"] = action["action_revision"].clone();
    }
    if let (Some(on_action), Some(on_service)) =
        (action["host"].as_str(), service["host_id"].as_str())
        && on_action != on_service
    {
        return Err("invalid: inconsistent publication Host".into());
    }
    if let Some(package) = action["package"].as_str().filter(|p| !p.is_empty()) {
        binding["package"] = json!(id(package)?);
    }
    if kind == "device-app" {
        let m = &service["metadata"];
        let host = id(string(service, "host_id")?)?;
        let instance = id(string(m, "instance")?)?;
        let subject = string(m, "enrollment_subject")?;
        if subject.len() != 64
            || !subject.bytes().all(|c| c.is_ascii_hexdigit())
            || service["channel"] != host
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
        let host = service["host_id"]
            .as_str()
            .or(service["host"].as_str())
            .filter(|h| !h.is_empty())
            .ok_or("invalid: missing management Host")?;
        if source["app"] != "oic"
            || source["action"] != binding["member"]
            || source["channel"].as_str().is_none_or(str::is_empty)
            || service["channel"]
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
        let host = service["host_id"].as_str().or(service["host"].as_str());
        if host.is_none_or(str::is_empty) || binding["source"]["channel"] != service["channel"] {
            return Err("invalid: workspace manager source".into());
        }
        binding["manager"] = json!(true);
    }
    if kind == "ordinary" && action["workspace_id"].is_string() {
        binding["execution"] = json!({"workspace_ref":string(action,"workspace_id")?,"revision":string(action,"revision")?});
    }
    if let Some(host) = action["host"]
        .as_str()
        .or(service["host_id"].as_str())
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

fn same_project(a: &Value, b: &Value) -> bool {
    a["instance"] == b["instance"] && a["workspace_ref"] == b["workspace_ref"]
}

pub(super) fn matches_ref(profile: &Value, reference: &Value) -> bool {
    reference.is_string()
        && (profile["workspace_ref"] == *reference || profile["legacy_workspace_ref"] == *reference)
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
    allowed(agent, &tool["instance"], managed)
}

fn allowed(agent: &Value, instance: &Value, profile: &Value) -> bool {
    match agent["workspace_policy"].as_str() {
        Some("none") => false,
        Some("selected") => array(&agent["allowed_workspaces"])
            .any(|w| w["instance"] == *instance && matches_ref(profile, &w["workspace_ref"])),
        None | Some("all") => true,
        _ => false,
    }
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

pub(super) fn service_name(app: &str, member: &str) -> R<String> {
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
        let sid = string(b, "service")?;
        let alias = settings["service_aliases"]
            .get(sid)
            .and_then(Value::as_str)
            .or_else(|| b["device_app"]["instance"].as_str())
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
        service_name(app_code(b)?, string(b, "member")?)?
    };
    t["model_name"] = json!(name);
    t["target"] = json!(target);
    Ok(())
}

pub fn validate_workspace_selector(workspace: &Value) -> R<()> {
    if workspace.is_null() {
        return Ok(());
    }
    if workspace.as_object().is_none_or(|v| v.len() != 2) {
        return Err("invalid: workspace requires only instance and workspace_ref".into());
    }
    id(string(workspace, "instance")?)?;
    id(string(workspace, "workspace_ref")?)?;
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
            &b["service"],
            &b["workspace"]["workspace_ref"],
        );
        if let Some(previous) = destinations.insert(target, destination)
            && previous != destination
        {
            return Err(format!(
                "conflict: model tool {name} has ambiguous target {target} at {id}; choose distinct workspace_aliases or service_aliases"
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
        def["properties"]["transport"] = json!({"enum":["mcp","oi-http"]});
        def["properties"]["ois_instance_id"] = identifier.clone();
        for key in [
            "auto_workspaces",
            "auto_sync_services",
            "workspace_management",
        ] {
            def["properties"][key] = json!({"type":"boolean"});
        }
        def["properties"]["admitted_workspaces"] =
            json!({"type":"array","items":identifier,"uniqueItems":true});
        def["properties"]["workspace_aliases"] =
            json!({"type":"object","additionalProperties":name});
        def["properties"]["workspace_owner"] = json!({"type":"string","minLength":1});
        def["required"] = json!(["base_url"]);
        def["if"] =
            json!({"required":["transport"],"properties":{"transport":{"const":"oi-http"}}});
        def["then"] = json!({"required":["ois_instance_id"]});
        def["else"] = json!({"required":["catalog_service","catalog_credential_ref"]});
        def["properties"]["service_aliases"] = json!({"type":"object","additionalProperties":name});
        def["properties"]["workspaces"] = json!({
            "type":"array","items":{"type":"object","additionalProperties":false,
                "required":["workspace_ref","service","host","channel"],
                "properties":{"workspace_ref":identifier,"host":name,"service":identifier,"channel":identifier,
                    "members":{"type":"object","minProperties":1,"propertyNames":{"enum":ACTIONS},
                        "additionalProperties":name}}}
        });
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
    let mut refs = BTreeSet::new();
    for profile in array(&settings["workspaces"]) {
        let reference = id(string(profile, "workspace_ref")?)?;
        id(string(profile, "service")?)?;
        id(string(profile, "channel")?)?;
        if !refs.insert(reference) {
            return Err(format!("invalid: duplicate OI workspace_ref {reference}"));
        }
        let mut published = BTreeSet::new();
        for (_, member) in members(profile) {
            if !published.insert(member) {
                return Err(format!("invalid: duplicate Workspace member {member}"));
            }
            id(member)?;
        }
    }
    Ok(())
}

fn members(profile: &Value) -> impl Iterator<Item = (&str, &str)> {
    ACTIONS.into_iter().filter_map(|action| {
        if profile["members"].is_null() {
            Some((action, action))
        } else {
            profile["members"]
                .get(action)?
                .as_str()
                .map(|name| (action, name))
        }
    })
}

// Only OIS can declare a managed Service. Validate the complete declaration
// before publishing any member; leftover tools must not become ordinary tools.
pub(super) fn bind_managed(service: &Value, tools: &mut [Value]) -> R<()> {
    if service_kind(service) == "invalid" {
        return Err("invalid: unsupported or conflicting workspace purpose".into());
    }
    if service_kind(service) == "workspace"
        && service
            .get("metadata")
            .is_some_and(|m| array(&m["capabilities"]).any(|s| s == "loom.workspace.v1"))
    {
        let info = if service["metadata"]["workspace_id"].is_string() {
            &service["metadata"]
        } else {
            service
        };
        let reference = id(string(info, "workspace_id")?)?;
        let host = service["host_id"]
            .as_str()
            .or(service["host"].as_str())
            .ok_or("invalid: missing workspace Host")?;
        let channel = id(string(service, "channel")?)?;
        let revision = string(service, "revision")?;
        if tools.is_empty() || revision.is_empty() || host.is_empty() {
            return Err("invalid: empty workspace binding".into());
        }
        // Only a dedicated, authenticated OIS publication may assert the
        // previous binding. Do not infer a migration from a name or path.
        if service.get("legacy_workspace_ref").is_some() || service.get("legacy_service").is_some()
        {
            id(string(service, "legacy_service")?)?;
            let old = id(string(service, "legacy_workspace_ref")?)?;
            if old == reference {
                return Err("conflict: workspace cannot migrate from itself".into());
            }
        }
        if let Some(legacy) = service.get("workspaces") {
            let profiles = legacy
                .as_array()
                .filter(|a| a.len() == 1)
                .ok_or("invalid: expected one project per workspace Service")?;
            if profiles[0]["workspace_ref"] != reference
                || profiles[0]["revision"] != revision
                || profiles[0]["channel"] != channel
                || profiles[0]["host"] != host
            {
                return Err("conflict: inconsistent workspace identity".into());
            }
        }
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
                "name":info["name"],"alias":info["alias"],"manager_service":info["manager_service"],"dedicated":true,"action":name});
            if let Some(subject) = service["metadata"].get("enrollment_subject") {
                b["managed"]["enrollment_subject"] = subject.clone();
            }
            if let Some(policy) = info.get("directory_policy") {
                if policy["mode"] == "per_subject"
                    && (!matches!(
                        policy["subject_kind"].as_str(),
                        Some("session" | "agent" | "user")
                    ) || service["subject_source"] != "core")
                {
                    return Err(
                        "forbidden: this workspace requires an approved Core subject issuer".into(),
                    );
                }
                b["managed"]["directory_policy"] = policy.clone();
            }
            if let Some(old) = service.get("legacy_workspace_ref") {
                b["managed"]["legacy_workspace_ref"] = old.clone();
                b["managed"]["legacy_service"] = service["legacy_service"].clone();
            }
        }
        return Ok(());
    }
    let Some(workspaces) = service.get("workspaces") else {
        return Ok(());
    };
    let profiles = workspaces
        .as_array()
        .filter(|p| !p.is_empty())
        .ok_or("invalid: empty or malformed managed Workspace list")?;
    let mut refs = BTreeSet::new();
    let mut sources = BTreeSet::new();
    let mut remaining = BTreeMap::new();
    for tool in tools {
        let name = string(&tool["binding"], "member")?.to_owned();
        if remaining.insert(name, tool).is_some() {
            return Err("invalid: duplicate managed Workspace member".into());
        }
    }
    for profile in profiles {
        let reference = id(string(profile, "workspace_ref")?)?;
        let host = string(profile, "host")?;
        let channel = id(string(profile, "channel")?)?;
        let revision = string(profile, "revision")?;
        if !refs.insert(reference) || revision.trim().is_empty() {
            return Err("invalid: duplicate managed Workspace or missing revision".into());
        }
        let mapping = profile["members"]
            .as_object()
            .ok_or("invalid: managed Workspace requires a member mapping")?;
        // Seven file actions, two terminal actions and an optional Skills pair.
        if !matches!(mapping.len(), 9 | 11) {
            return Err("invalid: incomplete managed Workspace roles".into());
        }
        let mut apps = BTreeMap::new();
        for &action in &ACTIONS[..mapping.len()] {
            let published = string(&profile["members"], action)?;
            let tool = remaining
                .remove(published)
                .ok_or("invalid: missing or reused managed Workspace member")?;
            let binding = &mut tool["binding"];
            let source = &binding["source"];
            let app = string(source, "app")?.to_owned();
            let group = match action {
                "exec_command" | "write_stdin" => "terminal",
                "list_skills" | "read_skill" => "skills",
                _ => "files",
            };
            if binding["transport"] != "http"
                || binding["service"] != service["id"]
                || source["channel"] != channel
                || source["action"] != action
                || app.is_empty()
                || apps
                    .insert(group, app.clone())
                    .is_some_and(|other| other != app)
                || !sources.insert((channel, app, action))
            {
                return Err(format!(
                    "conflict: invalid managed Workspace source for {reference}.{action}"
                ));
            }
            binding["managed"] = json!({"workspace_ref":reference,"host":host,
                "channel":channel,"revision":revision,"action":action});
        }
    }
    if !remaining.is_empty() {
        return Err("invalid: unclaimed managed Workspace member".into());
    }
    Ok(())
}

// Reconstruct the effective profiles from authorized catalog members. No
// discovery refresh writes the operator's settings or an Agent's permissions.
fn profiles(settings: &Value, instance: &str, tools: &[Value]) -> R<Vec<Value>> {
    let mut profiles: Vec<_> = array(&settings["workspaces"]).cloned().collect();
    let mut managed = BTreeMap::new();
    for tool in tools
        .iter()
        .filter(|t| t["instance"] == instance && t["source"] == "oi")
    {
        let binding = &tool["binding"];
        let Some(m) = binding.get("managed") else {
            continue;
        };
        let reference = string(m, "workspace_ref")?;
        let p = managed.entry(reference).or_insert_with(|| {
            json!({
                "workspace_ref":reference, "host":m["host"], "channel":m["channel"],
                "service":binding["service"], "managed_revision":m["revision"], "members":{},
                "dedicated":m["dedicated"],"name":m["name"],"alias":m["alias"],
                "legacy_workspace_ref":m["legacy_workspace_ref"],"directory_policy":m["directory_policy"]
            })
        });
        let action = string(m, "action")?;
        if p["service"] != binding["service"]
            || p["managed_revision"] != m["revision"]
            || p["host"] != m["host"]
            || p["channel"] != m["channel"]
            || p["members"].get(action).is_some()
            || profiles
                .iter()
                .any(|manual| manual["workspace_ref"] == reference)
        {
            return Err(format!(
                "conflict: ambiguous Workspace {instance}/{reference}"
            ));
        }
        p["members"][action] = binding["member"].clone();
    }
    profiles.extend(managed.into_values());
    let mut seen = BTreeSet::new();
    for profile in &profiles {
        for key in ["workspace_ref", "legacy_workspace_ref"] {
            if let Some(reference) = profile[key].as_str()
                && !seen.insert(reference)
            {
                return Err(format!(
                    "conflict: ambiguous Workspace {instance}/{reference}"
                ));
            }
        }
    }
    Ok(profiles)
}

fn role<'a>(profile: &'a Value, tool: &Value) -> Option<&'a str> {
    let binding = &tool["binding"];
    if binding["service"] != profile["service"]
        || (binding["host"].is_string() && binding["host"] != profile["host"])
        || binding["source"]["channel"] != profile["channel"]
        || binding["managed"]["revision"] != profile["managed_revision"]
    {
        return None;
    }
    if profile["dedicated"] == true {
        let (name, _) = profile["members"]
            .as_object()?
            .get_key_value(binding["member"].as_str()?)?;
        return Some(name);
    }
    members(profile).find_map(|(action, member)| {
        (binding["member"] == member && binding["source"]["action"] == action).then_some(action)
    })
}

fn ordinary_workspace_member(settings: &Value, profile: &Value, tool: &Value) -> bool {
    let binding = &tool["binding"];
    let source = &binding["source"];
    if (binding["host"].is_string() && binding["host"] != profile["host"])
        || source["channel"] != profile["channel"]
        || source["action"]
            .as_str()
            .is_none_or(|name| ACTIONS.contains(&name))
    {
        return false;
    }
    // A formerly reserved published name stays hidden if its Action changes
    // type. It must never fall through and become an ordinary deferred tool.
    !array(&settings["workspaces"])
        .filter(|p| p["service"] == profile["service"])
        .any(|p| members(p).any(|(_, name)| binding["member"] == name))
}

pub(super) fn project_alias<'a>(settings: &'a Value, p: &'a Value) -> R<&'a str> {
    let reference = string(p, "workspace_ref")?;
    let alias = settings["workspace_aliases"]
        .get(reference)
        .or_else(|| {
            p["legacy_workspace_ref"]
                .as_str()
                .and_then(|old| settings["workspace_aliases"].get(old))
        })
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
    let mut w = json!({"instance":instance,"workspace_ref":p["workspace_ref"],"host":p["host"],
        "alias":project_alias(settings,p)?,"settings_revision":binding_revision(settings)});
    if let Some(label) = p["name"].as_str() {
        w["name"] = json!(label);
    }
    if !p["managed_revision"].is_null() {
        w["managed_revision"] = p["managed_revision"].clone();
    }
    t["binding"]["workspace"] = w;
    Ok(())
}

fn validate_projects(v: &Value) -> R<()> {
    let all = v.as_array().ok_or("invalid: expected a workspace array")?;
    for (i, w) in all.iter().enumerate() {
        validate_workspace_selector(w)?;
        if w.is_null() || all[..i].iter().any(|other| same_project(other, w)) {
            return Err("invalid: null or duplicate workspace".into());
        }
    }
    Ok(())
}

fn validate_options(body: &Value) -> R<()> {
    if let Some(many) = body.get("workspaces") {
        if body.get("workspace").is_some() {
            return Err("invalid: supply either workspace or workspaces".into());
        }
        validate_projects(many)?;
    } else {
        validate_workspace_selector(&body["workspace"])?;
    }
    if let Some(services) = body.get("services") {
        let mut seen = BTreeSet::new();
        for item in services
            .as_array()
            .ok_or("invalid: expected a Service array")?
        {
            let k = item
                .as_str()
                .filter(|s| !s.is_empty())
                .ok_or("invalid: use full OI Toolset IDs")?;
            if !seen.insert(k) {
                return Err("invalid: duplicate Service".into());
            }
        }
    }
    Ok(())
}

pub(crate) fn selectors(record: &Value) -> Vec<Value> {
    record["workspaces"].as_array().cloned().unwrap_or_else(|| {
        record
            .get("workspace")
            .filter(|w| w.is_object())
            .cloned()
            .into_iter()
            .collect()
    })
}

fn default_selection(agent: &Value) -> Value {
    let mut out = json!({});
    if agent["default_workspaces"].is_null() {
        out["workspace"] = agent["default_workspace"].clone();
    } else {
        out["workspaces"] = agent["default_workspaces"].clone();
    }
    if !agent["default_services"].is_null() {
        out["services"] = agent["default_services"].clone();
    }
    out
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
            "id":t["id"],"service":t["binding"]["service"],"member":t["binding"]["member"]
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
        } else if record.get("workspace_ref").is_some() {
            self.project_selection(&agent, &json!({"workspace":record}), false)
        } else {
            self.project_selection(&agent, record, false)
        }
    }

    pub fn tools_for_workspace(
        &self,
        owner: &str,
        admin: bool,
        agent_id: &str,
        workspace: &Value,
    ) -> R<Value> {
        self.workspace_directory(&self.get_agent(owner, admin, agent_id)?, workspace)
    }

    pub fn workspaces_for(&self, owner: &str, admin: bool, agent_id: &str, all: bool) -> R<Value> {
        let mut agent = self.get_agent(owner, admin, agent_id)?;
        if all && admin {
            agent["workspace_policy"] = json!("all")
        }
        let selected = self.selected_members(&agent, OiScope::ListWorkspaces)?;
        let instances: BTreeSet<_> = selected
            .iter()
            .filter(|t| t["source"] == "oi")
            .filter_map(|t| t["instance"].as_str())
            .collect();
        let mut options = Vec::new();
        for instance in instances {
            let settings = self.get("settings", instance)?;
            for p in profiles(&settings, instance, &selected)? {
                if !allowed(&agent, &json!(instance), &p) {
                    continue;
                }
                let mut option = json!({"instance":instance,"workspace_ref":p["workspace_ref"],
                    "service":p["service"],"host":p["host"],"legacy_workspace_ref":p["legacy_workspace_ref"],
                    "name":p["name"],"directory_policy":p["directory_policy"]});
                let mut roles = Vec::new();
                for t in selected
                    .iter()
                    .filter(|t| t["source"] == "oi" && t["instance"] == instance)
                {
                    if let Some(role) = role(&p, t) {
                        roles.push(role);
                        for key in ["host_name", "host_os"] {
                            if t[key].is_string() {
                                option[key] = t[key].clone();
                            }
                        }
                    }
                }
                if !roles.is_empty() {
                    let alias = project_alias(&settings, &p)?;
                    option["alias"] = json!(alias);
                    option["target"] = json!(target_label(Some(string(&p, "host")?), alias)?);
                    option["actions"] = json!(roles);
                    options.push(option);
                }
            }
        }
        Ok(json!(options))
    }

    pub fn services_for(&self, owner: &str, admin: bool, agent_id: &str) -> R<Value> {
        let agent = self.get_agent(owner, admin, agent_id)?;
        let mut rows: BTreeMap<String, Value> = BTreeMap::new();
        for t in self.selected_members(&agent, OiScope::ListWorkspaces)? {
            if t["source"] != "oi" || t["binding"]["managed"].is_object() {
                continue;
            }
            let key = string(&t, "toolset")?.to_string();
            if let Some(row) = rows.get_mut(&key) {
                row["members"].as_array_mut().unwrap().push(t["id"].clone());
                continue;
            }
            let set = self.get("toolset", &key)?;
            let service = &t["binding"]["service"];
            let kind = if t["binding"]["device_app"].is_object() {
                "device-app"
            } else if t["binding"]["host_manager"] == true {
                "host-manager"
            } else if t["binding"]["manager"] == true {
                "manager"
            } else {
                "ordinary"
            };
            let mut row = json!({"id":key,"instance":t["instance"],"service":service,"kind":kind,"name":service,"host":set["host"],"hosts":set["hosts"],"members":[t["id"]]});
            if kind == "device-app" {
                row["device_instance"] = t["binding"]["device_app"]["instance"].clone();
                row["name"] = row["device_instance"].clone();
            }
            rows.insert(key.clone(), row);
        }
        Ok(json!(rows.into_values().collect::<Vec<_>>()))
    }

    fn validate_oi_toolset_grants(&self, a: &Value) -> R<()> {
        let selected: BTreeSet<_> = array(&a["tools"])
            .filter_map(|item| item["toolset"].as_str())
            .filter(|id| !includes(&a["grants"]["toolsets"], id))
            .collect();
        if selected.is_empty() {
            return Ok(());
        }
        let mut missing = BTreeSet::new();
        for set in self.all("toolset")? {
            if set["source"] == "oi" && selected.contains(string(&set, "id")?) {
                missing.insert(string(&set, "id")?.to_owned());
            }
        }
        if missing.is_empty() {
            return Ok(());
        }
        // A narrower grant on an individual member is also intentional. Never
        // promote it to the full Service, or require grants for non-OI sets.
        for t in self.selected_members(a, OiScope::ListWorkspaces)? {
            if t["source"] == "oi" {
                missing.remove(string(&t, "toolset")?);
            }
        }
        if !missing.is_empty() {
            return Err(format!(
                "invalid: OI Toolsets missing grants.toolsets or member access: {}",
                missing.into_iter().collect::<Vec<_>>().join(", ")
            ));
        }
        Ok(())
    }

    pub(super) fn validate_agent_selection(&self, a: &Value, previous: Option<&Value>) -> R<()> {
        if a.get("workspace_policy")
            .is_some_and(|v| !matches!(v.as_str(), Some("all" | "none" | "selected")))
            || a.get("workspace_code_mode_only")
                .is_some_and(|v| !v.is_boolean())
        {
            return Err("invalid: workspace policy or invocation mode".into());
        }
        if let Some(allow) = a.get("allowed_workspaces") {
            validate_projects(allow)?;
        }
        let defaults = default_selection(a);
        validate_options(&defaults)?;
        // Reloading an unchanged Agent or editing its description must work
        // while a Host is offline. New Sessions still resolve defaults live.
        if previous.is_some_and(|old| {
            default_selection(old) == defaults
                && [
                    "owner",
                    "grants",
                    "tools",
                    "workspace_policy",
                    "allowed_workspaces",
                    "workspace_code_mode_only",
                ]
                .iter()
                .all(|k| old[*k] == a[*k])
        }) {
            return Ok(());
        }
        self.validate_oi_toolset_grants(a)?;
        if !defaults["services"].is_null() {
            for service in array(&defaults["services"]) {
                if matches!(
                    self.get("toolset", service.as_str().unwrap())?["kind"].as_str(),
                    Some("manager" | "host-manager")
                ) {
                    return Err("forbidden: management requires explicit Session opt-in".into());
                }
            }
        }
        self.project_selection(a, &defaults, true)?;
        Ok(())
    }

    fn ordinary_services(&self, agent: &Value) -> R<BTreeSet<String>> {
        let mut sets = BTreeSet::new();
        for t in self.selected_members(agent, OiScope::ListWorkspaces)? {
            if t["source"] == "oi"
                && t["binding"]["managed"].is_null()
                && t["binding"]["manager"] != true
                && t["binding"]["host_manager"] != true
            {
                sets.insert(string(&t, "toolset")?.to_owned());
            }
        }
        Ok(sets)
    }

    // A diagnostic only. Never widen a pinned Session or include this live
    // projection in its revision, Run snapshot or persisted Service list.
    pub fn unselected_toolsets(&self, owner: &str, session: &Value) -> R<Value> {
        if !session["services"].is_array() {
            return Ok(json!([]));
        }
        let agent = self.get_agent(owner, false, string(session, "agent_id")?)?;
        let mut available = self.ordinary_services(&agent)?;
        available.retain(|id| !includes(&session["services"], id));
        Ok(json!(available))
    }

    // Resolve omissions only on creation. A PATCH always starts from the stored
    // sets, so clearing either set cannot accidentally re-enable Agent defaults.
    pub fn prepare_selection(
        &self,
        agent: &Value,
        previous: Option<&Value>,
        input: &Value,
    ) -> R<Value> {
        validate_options(input)?;
        let mut merged = previous
            .map(|p| json!({"workspaces":selectors(p),"services":p["services"]}))
            .unwrap_or_else(|| default_selection(agent));
        if input.get("workspaces").is_some() || input.get("workspace").is_some() {
            merged["workspaces"] = json!(selectors(input));
        }
        if let Some(services) = input.get("services") {
            merged["services"] = services.clone();
        }
        if merged["services"].is_null() {
            merged["services"] = json!(self.ordinary_services(agent)?);
        }
        // Old offline choices remain visible. Fresh choices must resolve and any
        // collision is rejected before the session is changed.
        if let Some(old) = previous {
            let new_ws = selectors(&merged);
            let before = selectors(old);
            let added: Vec<_> = new_ws.iter().filter(|w| !before.contains(w)).collect();
            let extra: Vec<_> = array(&merged["services"])
                .filter(|s| !array(&old["services"]).any(|v| v == *s))
                .collect();
            if !added.is_empty() || !extra.is_empty() {
                self.project_selection(agent, &json!({"workspaces":added,"services":extra}), true)?;
            }
            self.project_selection(agent, &merged, false)?;
        } else {
            self.project_selection(agent, &merged, true)?;
        }
        let choices = selectors(&merged);
        merged["workspace"] = if choices.len() == 1 {
            choices[0].clone()
        } else {
            Value::Null
        };
        merged["workspaces"] = json!(choices);
        Ok(merged)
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

    pub(super) fn workspace_directory(&self, agent: &Value, workspace: &Value) -> R<Value> {
        Ok(self
            .project_selection(agent, &json!({"workspace":workspace}), true)?
            .0)
    }

    // Authorization is re-evaluated against the specific origin seen by the
    // model. Never promote the Agent's other grants into the pinned selection.
    pub(super) fn recheck_oi(&self, agent: &Value, old: &Value) -> R<Value> {
        let w = &old["binding"]["workspace"];
        let sets = if old["binding"]["managed"].is_null() {
            json!([old["toolset"]])
        } else {
            json!([])
        };
        Ok(self
            .project_selection(agent, &json!({"workspace":w,"services":sets}), true)?
            .0)
    }

    pub(super) fn project_selection(
        &self,
        agent: &Value,
        record: &Value,
        strict: bool,
    ) -> R<(Value, Option<String>)> {
        let selected = self.selected_members(agent, OiScope::ListWorkspaces)?;
        let mut errors = vec![];
        let mut connections = BTreeMap::new();
        for t in selected.iter().filter(|t| t["source"] == "oi") {
            let instance = string(t, "instance")?;
            if !connections.contains_key(instance) {
                connections.insert(instance.to_string(), self.get("settings", instance)?);
            }
            if binding_revision(&connections[instance]) != t["settings_revision"] {
                return Err("conflict: OIS connection changed during tool selection".into());
            }
        }
        let mut active = Vec::new();
        for w in selectors(record) {
            let instance = string(&w, "instance")?;
            let reference = string(&w, "workspace_ref")?;
            let choice = (|| -> R<Value> {
                if !self.workspace_enabled() {
                    return Err("forbidden: disabled or outside the Agent workspace policy".into());
                }
                let settings = connections
                    .get(instance)
                    .ok_or("forbidden: Workspace unavailable to this Agent")?;
                let p = profiles(settings, instance, &selected)?
                    .into_iter()
                    .find(|p| {
                        matches_ref(p, &w["workspace_ref"]) && allowed(agent, &w["instance"], p)
                    })
                    .ok_or("forbidden: unknown Workspace for this connection")?;
                if w.get("settings_revision")
                    .is_some_and(|v| *v != binding_revision(settings))
                    || w.get("managed_revision")
                        .is_some_and(|r| *r != p["managed_revision"])
                {
                    return Err("conflict: Workspace binding changed since this Run started".into());
                }
                let matches: Vec<_> = selected
                    .iter()
                    .filter(|t| {
                        t["source"] == "oi" && t["instance"] == instance && role(&p, t).is_some()
                    })
                    .collect();
                if matches.is_empty() {
                    return Err(
                        "forbidden: Workspace has no selected and granted members on its channel"
                            .into(),
                    );
                }
                if array(&settings["workspaces"]).count() > 1 {
                    let registered = self.all("tool")?;
                    for other in
                        array(&settings["workspaces"]).filter(|v| v["workspace_ref"] != reference)
                    {
                        if registered.iter().any(|t| {
                            t["source"] == "oi"
                                && t["instance"] == instance
                                && role(other, t).is_some()
                                && matches
                                    .iter()
                                    .any(|m| m["binding"]["source"] == t["binding"]["source"])
                        }) {
                            return Err(format!(
                                "conflict: Workspaces {reference} and {} share a fixed OI source; bind distinct project instances",
                                string(other, "workspace_ref")?
                            ));
                        }
                    }
                }
                Ok(p)
            })();
            match choice {
                Ok(p) => active.push((instance.to_string(), p)),
                Err(e) if strict => return Err(format!("{e} ({instance}/{reference})")),
                Err(e) => errors.push(format!("{instance}/{reference}: {e}")),
            }
        }

        let services = &record["services"];
        let mut found_sets = BTreeSet::new();
        let mut result = Vec::new();
        for mut t in selected {
            if t["source"] != "oi" {
                result.push(t);
                continue;
            }
            let instance = string(&t, "instance")?.to_owned();
            let settings = &connections[&instance];
            let key = string(&t, "toolset")?.to_owned();
            let managed = t["binding"]["managed"].is_object();
            let manager = t["binding"]["manager"] == true;
            let ordinary_enabled = if services.is_null() {
                !manager && t["binding"]["host_manager"] != true
            } else {
                includes(services, &key)
            };
            if !managed && ordinary_enabled {
                found_sets.insert(key);
            }
            let associated: Vec<_> = active
                .iter()
                .filter(|(i, p)| i == &instance && p["service"] == t["binding"]["service"])
                .map(|(_, p)| p)
                .collect();
            let target = associated
                .iter()
                .find_map(|p| role(p, &t).map(|action| (*p, action)));
            t["direct"] = json!(false);
            if let Some((p, _)) = target {
                let standard = ACTIONS.contains(
                    &t["binding"]["source"]["action"]
                        .as_str()
                        .unwrap_or_default(),
                );
                t["direct"] = json!(standard && agent["workspace_code_mode_only"] != true);
                tag_project(&mut t, settings, p, &instance)?;
            } else if managed || !ordinary_enabled {
                continue;
            } else if !associated.is_empty() {
                // Legacy hand-configured services can contain several projects
                // plus ordinary members. Never leak a sibling project's actions.
                let Some(p) = associated
                    .into_iter()
                    .find(|p| ordinary_workspace_member(settings, p, &t))
                else {
                    continue;
                };
                tag_project(&mut t, settings, p, &instance)?;
            }
            project_tool(&mut t, settings)?;
            result.push(t);
        }
        for key in array(services).filter_map(Value::as_str) {
            if !found_sets.contains(key) {
                let reason = format!("forbidden: Service {key} is unavailable to this Agent");
                if strict {
                    return Err(reason);
                }
                errors.push(reason);
            }
        }
        let mut result = deduplicate(result)?;
        require_targets(&mut result, !errors.is_empty());
        Ok((
            json!(result),
            (!errors.is_empty()).then(|| errors.join("; ")),
        ))
    }

    pub(super) fn oi_presentation_upgrade(&self, old: &Value, curr: &Value) -> R<bool> {
        if old["source"] != "oi" || curr["source"] != "oi" {
            return Ok(false);
        }
        let id = string(old, "id")?;
        let mut previous = self.version("tool", id, string(old, "revision")?)?;
        let mut current = self.version("tool", id, string(curr, "revision")?)?;
        if previous["direct"] != true
            || current["direct"] != false
            || previous["model_name"] != previous["local_id"]
        {
            return Ok(false);
        }
        for def in [&mut previous, &mut current] {
            let data = def.as_object_mut().ok_or("invalid: stored tool revision")?;
            for key in ["direct", "model_name", "revision"] {
                data.remove(key);
            }
        }
        Ok(previous == current)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn managed_example() -> (Value, Vec<Value>) {
        let mut members = json!({});
        let mut tools = Vec::new();
        for action in ACTIONS {
            let name = format!("{action}_one");
            let app = match action {
                "exec_command" | "write_stdin" => "shell",
                "list_skills" | "read_skill" => "skills",
                _ => "filesystem",
            };
            members[action] = json!(name);
            tools.push(json!({"source":"oi", "instance":"office", "binding":{
                "service":"managed", "transport":"http", "member":name,
                "source":{"channel":"mac", "app":app, "action":action}
            }}));
        }
        let service = json!({"id":"managed", "workspaces":[{
            "workspace_ref":"one", "host":"mac", "channel":"mac",
            "revision":"v1", "members":members
        }]});
        (service, tools)
    }

    #[test]
    fn device_app_contract_is_bound_to_one_host_and_cannot_claim_management() {
        let mut service = json!({"channel":"pc","host_id":"pc","revision":"r","metadata":{
            "device_app":true,"enrollment_subject":enrollment_subject(&json!({"id":"a","owner":"u"})),
            "package":"editor","instance":"docs","publisher":"lab"}});
        let mut b = json!({"member":"open","source":{"channel":"pc","app":"docs","action":"open"}});
        assert_eq!(service_kind(&service), "device-app");
        bind_source(&mut b, &json!({}), &service, &json!({})).unwrap();
        assert_eq!(
            b["device_app"]["subject"],
            service["metadata"]["enrollment_subject"]
        );
        assert!(b.get("managed").is_none());
        b["source"]["app"] = json!("another");
        assert!(bind_source(&mut b, &json!({}), &service, &json!({})).is_err());
        service["metadata"]["capabilities"] = json!(["loom.oic.v1"]);
        assert_eq!(service_kind(&service), "invalid");
        service["metadata"]["capabilities"] = json!([]);
        service["metadata"]["enrollment_subject"] = Value::Null;
        assert_eq!(service_kind(&service), "invalid");
    }

    #[test]
    fn invitation_scope_survives_broad_agent_policy_and_explicit_grants() {
        let a = json!({"owner":"user","id":"a","workspace_policy":"all"});
        let t = json!({"instance":"demo","binding":{"managed":{"workspace_ref":"w",
            "enrollment_subject":enrollment_subject(&a)}}});
        assert!(policy_allows(&a, &t));
        assert!(!policy_allows(&json!({"owner":"another","id":"a"}), &t));
        assert!(!policy_allows(
            &json!({"owner":"user","id":"b","workspace_policy":"selected",
            "allowed_workspaces":[{"instance":"demo","workspace_ref":"w"}]}),
            &t
        ));
        assert!(!policy_allows(
            &json!({"owner":"user","id":"a","workspace_policy":"none"}),
            &t
        ));
    }

    #[test]
    fn managed_catalog_rejects_ambiguous_or_partially_bound_roles() {
        let (service, plain) = managed_example();
        let mut tools = plain.clone();
        bind_managed(&service, &mut tools).unwrap();
        let profiles_for = |settings: &Value| profiles(settings, "office", &tools);
        let unique = profiles_for(&json!({})).unwrap();
        assert_eq!(unique.len(), 1);
        assert_eq!(unique[0]["managed_revision"], "v1");
        assert_eq!(unique[0]["members"]["read_file"], "read_file_one");
        assert!(profiles_for(&json!({"workspaces":[{"workspace_ref":"one"}]})).is_err());

        for (field, value) in [
            ("channel", "other"),
            ("app", "another"),
            ("action", "exec_command"),
        ] {
            let mut changed = plain.clone();
            changed[0]["binding"]["source"][field] = json!(value);
            assert!(bind_managed(&service, &mut changed).is_err());
        }
        let mut half = service.clone();
        half["workspaces"][0]["members"]
            .as_object_mut()
            .unwrap()
            .remove("read_skill");
        assert!(bind_managed(&half, &mut plain.clone()).is_err());
        let mut extra = plain.clone();
        let mut unclaimed = plain[0].clone();
        unclaimed["binding"]["member"] = json!("other_action");
        extra.push(unclaimed);
        assert!(bind_managed(&service, &mut extra).is_err());
        let mut reused = service.clone();
        let mut other = service["workspaces"][0].clone();
        other["workspace_ref"] = json!("two");
        reused["workspaces"].as_array_mut().unwrap().push(other);
        assert!(bind_managed(&reused, &mut plain.clone()).is_err());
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
            "package":"internal-tools","version":"1.0.0","allowed_owners":["user","qa"],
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
        let selection = json!({"instance":"office","workspace_ref":"one"});
        let directory = |a: &Value, selected: &Value| {
            catalog.workspace_directory(a, selected).map(|tools| {
                json!(
                    array(&tools)
                        .filter(|t| t["source"] == "oi")
                        .collect::<Vec<_>>()
                )
            })
        };
        assert_eq!(array(&directory(&auto, &selection).unwrap()).count(), 11);
        for stale in [Value::Null, json!("old")] {
            let mut pinned = selection.clone();
            pinned["managed_revision"] = stale;
            assert!(directory(&auto, &pinned).is_err());
        }
        let mut explicit = json!({"id":"explicit","owner":"user","tools":[{"toolset":set}]});
        assert!(directory(&explicit, &selection).is_err());
        explicit["grants"] = json!({"toolsets":[set]});
        assert!(
            directory(&explicit, &Value::Null)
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
        let selected = json!({"instance":"office","workspace_ref":"one","settings_revision":"old"});
        assert!(
            catalog
                .tools_for_workspace("owner", false, "assistant", &selected)
                .is_err()
        );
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
    fn only_the_selected_project_is_addressable_within_a_shared_service() {
        let home = tempfile::tempdir().unwrap();
        let catalog = Catalog::open(home.path()).unwrap();
        let inst = catalog
            .save(
                "plugin",
                "office",
                json!({"id":"office","enabled":true}),
                None,
                None,
            )
            .unwrap();
        let settings = catalog.save("settings","office",json!({"workspaces":[
            {"workspace_ref":"one","service":"bench","channel":"ch","host":"mac","members":{"read_file":"one_read"}},
            {"workspace_ref":"two","service":"bench","channel":"ch","host":"mac","members":{"read_file":"two_read"}}
        ]}),None,None).unwrap();
        let set = "office.bench";
        let tools = [
            "one_read",
            "two_read",
            "start_build",
            "windows_build",
            "unassigned_read",
        ]
        .map(|name| format!("{set}.{name}"));
        catalog.save("toolset",set,json!({"id":set,"source":"oi","instance":"office","service":"bench",
            "instance_revision":inst["revision"],"settings_revision":settings["revision"],"members":tools,"ready":true}),None,None).unwrap();
        for (name, app, channel, action, id) in [
            ("one_read", "fs-one", "ch", "read_file", &tools[0]),
            ("two_read", "fs-two", "ch", "read_file", &tools[1]),
            ("start_build", "ci", "ch", "start", &tools[2]),
            ("windows_build", "ci", "elsewhere", "start", &tools[3]),
            ("unassigned_read", "fs-other", "ch", "read_file", &tools[4]),
        ] {
            catalog.save("tool",id,json!({"id":id,"source":"oi","instance":"office","toolset":set,
                "binding":{"service":"bench","member":name,"source":{"channel":channel,"action":action,"app":app}},
                "local_id":name,"model_name":name,"direct":true,"settings_revision":settings["revision"],"instance_revision":inst["revision"]}),
                None,None).unwrap();
        }
        let agent = json!({"id":"agent","tools":[{"toolset":set}],"grants":{"toolsets":[set]}});
        let mut selected = json!({"instance":"office","workspace_ref":"one","settings_revision":settings["revision"]});
        let oi_tools = |project: &Value| {
            catalog.workspace_directory(&agent, project).map(|tools| {
                json!(
                    array(&tools)
                        .filter(|t| t["source"] == "oi")
                        .collect::<Vec<_>>()
                )
            })
        };
        let projected = oi_tools(&selected).unwrap();
        assert_eq!(projected.as_array().unwrap().len(), 2);
        assert_eq!(projected[0]["model_name"], "read_file");
        assert_eq!(projected[0]["target"], "mac/one");
        assert_eq!(projected[0]["binding"]["source"]["app"], "fs-one");
        assert_eq!(projected[0]["direct"], true);
        assert_eq!(projected[1]["model_name"], "ci_start_build");
        assert_eq!(projected[1]["target"], "mac/one");
        assert_eq!(projected[1]["direct"], false);
        assert_eq!(projected[1]["binding"]["workspace"]["workspace_ref"], "one");
        let plain = oi_tools(&Value::Null).unwrap();
        assert_eq!(plain[0]["model_name"], "fs_one_one_read");
        assert_eq!(plain[0]["target"], "bench");
        assert_eq!(plain[0]["direct"], false);
        selected["settings_revision"] = json!("changed");
        assert!(catalog.workspace_directory(&agent, &selected).is_err());
        selected["settings_revision"] = settings["revision"].clone();
        let mut other = catalog.get("tool", &tools[1]).unwrap();
        other["binding"]["source"]["app"] = json!("fs-one");
        catalog.save("tool", &tools[1], other, None, None).unwrap();
        assert!(
            catalog
                .workspace_directory(&agent, &selected)
                .unwrap_err()
                .contains("share a fixed OI source")
        );
    }

    #[test]
    fn device_target_is_stable_and_independent_of_the_alias_and_display_name() {
        let mut browser = json!({"id":"office.opaque.navigate","source":"oi","binding":{
            "service":"device-browser-2398e","host":"host-0123456789abcdef0123456789abcdef",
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
            &json!({"service_aliases":{"device-browser-2398e":"work"}}),
        )
        .unwrap();
        assert_eq!(browser["target"], "device-89abcdef/work");
        assert_eq!(browser["model_name"], "browser_navigate");
        assert_eq!(
            service_name("My-App", "read-item").unwrap(),
            "my_app_read_item"
        );
    }

    #[test]
    fn browser_instances_on_one_host_share_a_name_but_never_a_destination() {
        let mut tools = vec![];
        for instance in ["personal", "work"] {
            let mut t = json!({"id":format!("office.{instance}.navigate"),"source":"oi",
            "input_schema":{"type":"object"},"binding":{
                "service":instance,"host":"desk","member":"navigate",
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
            &json!({"service_aliases":{"work":"personal"}}),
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
           "target":"desk/code","binding":{"service":"one","source":{"action":"read_file"}},
           "direct":true,"input_schema":{"type":"object"}});
        let mut second = first.clone();
        second["id"] = json!("office.b.read");
        second["binding"]["service"] = json!("two");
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
    fn immutable_transport_package_accepts_workspace_settings_without_a_home_upgrade() {
        let home = tempfile::tempdir().unwrap();
        let catalog = Catalog::open(home.path()).unwrap();
        let pkg = catalog.get("package", "internal-tools/1.0.0").unwrap();
        let p = json!({"workspace_ref":"one","service":"bench","host":"mac","channel":"mac-1","members":{"view_image":"preview"}});
        let mut settings = json!({"base_url":"http://localhost:9876","catalog_service":"catalog",
            "catalog_credential_ref":"directory","workspaces":[p]});
        validate_settings(&pkg, &settings).unwrap();
        settings["workspaces"].as_array_mut().unwrap().push(p);
        assert!(
            validate_settings(&pkg, &settings)
                .unwrap_err()
                .contains("duplicate OI workspace_ref")
        );
    }

    #[test]
    fn old_tool_snapshot_survives_presentation_change_but_never_a_rebound_source() {
        let home = tempfile::tempdir().unwrap();
        let catalog = Catalog::open(home.path()).unwrap();
        let id = "office.bench.read";
        let mut raw = json!({"id":id,"source":"oi","local_id":"read","model_name":"read","direct":true,
            "binding":{"service":"bench","member":"read","source":{"channel":"a","app":"fs","action":"read_file"}}});
        let old = catalog.save("tool", id, raw.clone(), None, None).unwrap();
        raw["direct"] = json!(false);
        raw["model_name"] = json!("bench_read");
        let new = catalog.save("tool", id, raw.clone(), None, None).unwrap();
        assert!(catalog.oi_presentation_upgrade(&old, &new).unwrap());
        raw["binding"]["source"]["app"] = json!("another_fs");
        let rebound = catalog.save("tool", id, raw, None, None).unwrap();
        assert!(!catalog.oi_presentation_upgrade(&old, &rebound).unwrap());
    }
}

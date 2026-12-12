//! Standard OIC actions. The native adapter authenticates the sender and
//! runs these handlers inside the receipt's transaction. Never accept identity
//! or grants from the action body.
use super::management::{self, history, page, project, receipt};
use super::*;
use loom_core::db::{Connection, params};

// Settings can also be changed by the operator without changing the instance YAML.
fn plugin_view(p: &Value, settings: &Value) -> Value {
    let revision = if settings["revision"].is_string() {
        json!(sha(&json!([p["revision"], settings["revision"]])))
    } else {
        p["revision"].clone()
    };
    json!({"id":p["id"],"package":p["package"],"version":p["version"],"enabled":p["enabled"],"revision":revision})
}
fn check_scope(entry: &Value, scope: &str, key: &str) -> R<()> {
    if !includes(&entry[scope], id(key)?) {
        return Err("forbidden: outside published scope".into());
    }
    Ok(())
}

impl Catalog {
    pub(crate) fn remote_action(
        &self,
        c: &Connection,
        entry: &Value,
        action: &str,
        args: &Value,
        actor: Option<&str>,
        request_id: &str,
    ) -> R<Value> {
        let owner = string(entry, "owner")?;
        let fields: Vec<_> = array(&entry["fields"]).filter_map(Value::as_str).collect();
        let apply = |agent: &Value, patch: &Value, restoring: bool| {
            // Setting a model through a Service requires both the target's
            // current allowance and the publisher's explicit delegation.
            if let Some(model) = patch.get("model").filter(|m| !m.is_null()) {
                let ids = model
                    .as_str()
                    .or(model["default"].as_str())
                    .into_iter()
                    .chain(array(&model["fallbacks"]).filter_map(Value::as_str));
                if ids.into_iter().any(|m| !includes(&entry["models"], m)) {
                    return Err("forbidden: model outside published scope".to_owned());
                }
            }
            self.limited_patch(agent, patch, &fields, restoring)
        };
        let audit = json!({"source":action,"request_id":request_id,"actor":actor,"principal":entry["principal"],"service":entry["service"]});
        let allowed = |a: &Value| {
            a["owner"] == owner
                && a["id"]
                    .as_str()
                    .is_some_and(|key| includes(&entry["agents"], key))
        };
        match action {
            "list_agents" => {
                let visible = ["name", "description"]
                    .into_iter()
                    .filter(|k| entry.get("read_fields").is_none_or(|f| includes(f, k)))
                    .collect::<Vec<_>>();
                let names = self
                    .all("agent")?
                    .into_iter()
                    .filter(allowed)
                    .map(|a| project(a, &json!(visible)))
                    .collect();
                page(names, args)
            }
            "create_agent" => {
                let name = string(args, "name")?;
                if name.trim().is_empty() {
                    return Err("invalid: empty name".into());
                }
                let spec = &args["spec"];
                let key = format!("agent-{}", uuid::Uuid::new_v4().simple());
                // An unscoped new instance has no inherited host or service access.
                let mut a = management::normalized(
                    json!({"kind":"Agent","id":key,"owner":owner,"name":name,
                    "tools":[{"toolset":"loom.daily"},{"toolset":"loom.self"}],"workspace_policy":"none",
                    "default_workspaces":[],"default_services":[],"grants":{},"template":{"id":"standard","source":"loom","version":"1"}}),
                )?;
                // Delegation is fixed by the publisher, never supplied in the Action body.
                if let Some(policy) = entry.get("delegate") {
                    for field in [
                        "grants",
                        "allowed_workspaces",
                        "workspace_policy",
                        "self_management",
                    ] {
                        if let Some(value) = policy.get(field) {
                            a[field] = value.clone();
                        }
                    }
                }
                let mut spec = spec.clone();
                if let Some(ins) = spec.get_mut("instructions") {
                    if let Some(base) = ins.as_object_mut().and_then(|m| m.remove("owner")) {
                        if !fields.contains(&"instructions.owner") || !base.is_string() {
                            return Err("forbidden: initial instructions".into());
                        }
                        a["instructions"]["owner"] = base;
                    }
                    if ins == &json!({}) {
                        spec.as_object_mut().unwrap().remove("instructions");
                    }
                }
                a = management::normalized(a)?;
                if spec != json!({}) {
                    a = apply(&a, &spec, false)?;
                }
                self.validate_agent(&a, None)?;
                let saved =
                    Self::save_agent_locked(c, &key, Some(""), &self.agent_path(&key)?, a, audit)?;
                Ok(project(saved, &json!(["name"])))
            }
            "get_agent"
            | "update_agent"
            | "delete_agent"
            | "list_agent_revisions"
            | "restore_agent"
            | "preview_agent" => {
                let key = string(args, "agent_id")?;
                check_scope(entry, "agents", key)?;
                let a = self.get_agent(owner, false, key)?;
                let view = |a: Value| {
                    let mut result = project(a, &args["fields"]);
                    if let Some(read) = entry.get("read_fields") {
                        result.as_object_mut().unwrap().retain(|k, _| {
                            matches!(k.as_str(), "id" | "revision") || includes(read, k)
                        });
                    }
                    result
                };
                if action == "get_agent" {
                    return Ok(view(a));
                }
                if action == "list_agent_revisions" {
                    let mut log = history(c, key, args)?;
                    for item in log["items"].as_array_mut().unwrap() {
                        item.as_object_mut().unwrap().retain(|k, _| {
                            matches!(
                                k.as_str(),
                                "revision"
                                    | "previous_revision"
                                    | "at"
                                    | "source"
                                    | "restored_from"
                            )
                        });
                    }
                    return Ok(log);
                }
                if actor == Some(key) && action != "preview_agent" {
                    return Err("forbidden: use self management".into());
                }
                if action == "preview_agent" {
                    let next = if let Some(patch) = args.get("patch") {
                        apply(&a, patch, false)?
                    } else {
                        a
                    };
                    let mut result = view(next.clone());
                    if entry
                        .get("read_fields")
                        .is_none_or(|r| includes(r, "tools"))
                    {
                        let tools = self.preview_selection(&next, None, &json!({}))?;
                        result["effective_tools"] =
                            json!(array(&tools).map(|t| &t["id"]).collect::<Vec<_>>());
                    }
                    return Ok(result);
                }
                let expected = string(args, "expected_revision")?;
                if a["revision"] != expected {
                    return Err("conflict: stale Agent revision".into());
                }
                if action == "delete_agent" {
                    let busy:bool=c.query_row("SELECT EXISTS(SELECT 1 FROM objects WHERE kind='run' AND owner=? AND json_extract(doc,'$.agent_id')=? AND json_extract(doc,'$.status') NOT IN ('completed','failed','cancelled'))",params![owner,key],|r|r.get(0)).map_err(err)?;
                    if busy {
                        return Err("conflict: Agent has active runs".into());
                    }
                    if c.execute(
                        "DELETE FROM catalog_current WHERE kind='agent' AND id=? AND rev=?",
                        params![key, expected],
                    )
                    .map_err(err)?
                        != 1
                    {
                        return Err("conflict: stale revision".into());
                    }
                    c.execute(
                        "INSERT INTO agent_retired(agent,details) VALUES(?,?)",
                        params![key, audit.to_string()],
                    )
                    .map_err(err)?;
                    return Ok(json!({"id":key,"deleted":true}));
                }
                let restore = action == "restore_agent";
                let patch = if restore {
                    self.restore_patch(&a, &fields, string(args, "revision")?)?
                } else {
                    args["patch"].clone()
                };
                let next = apply(&a, &patch, restore)?;
                let saved = Self::save_agent_locked(
                    c,
                    key,
                    Some(expected),
                    &self.agent_path(key)?,
                    next,
                    audit,
                )?;
                Ok(receipt(&saved, &patch))
            }
            "list_plugins" | "get_plugin" => {
                if action == "get_plugin" {
                    let key = string(args, "instance_id")?;
                    check_scope(entry, "plugins", key)?;
                    return Ok(plugin_view(
                        &self.get("plugin", key)?,
                        &self.get("settings", key).unwrap_or(Value::Null),
                    ));
                }
                page(
                    self.all("plugin")?
                        .iter()
                        .filter(|i| array(&entry["plugins"]).any(|key| *key == i["id"]))
                        .map(|p| {
                            plugin_view(
                                p,
                                &self
                                    .get("settings", p["id"].as_str().unwrap_or(""))
                                    .unwrap_or(Value::Null),
                            )
                        })
                        .collect(),
                    args,
                )
            }
            "install_plugin" => self.remote_install(c, entry, args),
            "update_plugin" => self.remote_plugin(c, entry, args),
            "list_models" => page(
                self.models
                    .iter()
                    .filter(|m| includes(&entry["models"], m))
                    .map(|m| json!({"id":m}))
                    .collect(),
                args,
            ),
            "list_tools" | "list_toolsets" | "list_workspaces" | "list_services" => {
                if let Some(key) = args["agent_id"].as_str() {
                    check_scope(entry, "agents", key)?;
                }
                let mut rows = BTreeMap::new();
                for a in self
                    .all("agent")?
                    .iter()
                    .filter(|a| allowed(a) && args.get("agent_id").is_none_or(|id| *id == a["id"]))
                {
                    let key = string(a, "id")?;
                    let data = match action {
                        "list_workspaces" => self.workspaces_for(owner, false, key, false)?,
                        "list_services" => self.services_for(owner, false, key)?,
                        _ => {
                            let mut options = self.tool_options(owner, false, key)?;
                            if action == "list_tools" {
                                let mut tools = options["tools"].take();
                                if let Some(set) = args["toolset"].as_str() {
                                    let members =
                                        array(&options["toolsets"]).find(|g| g["id"] == set);
                                    tools.as_array_mut().unwrap().retain(|tool| {
                                        members.is_some_and(|s| {
                                            array(&s["members"]).any(|v| v == &tool["id"])
                                        })
                                    });
                                }
                                tools
                            } else {
                                options["toolsets"].take()
                            }
                        }
                    };
                    for row in array(&data) {
                        rows.insert(row.to_string(), row.clone());
                    }
                }
                page(rows.into_values().collect(), args)
            }
            _ => Err("invalid: unsupported catalog operation".into()),
        }
    }

    // Sources are pre-approved packages or explicitly pinned inline releases.
    // This endpoint never fetches a model-supplied URL or executes shell code.
    fn remote_install(&self, c: &Connection, entry: &Value, args: &Value) -> R<Value> {
        let key = id(string(args, "package")?)?;
        let ver = id(string(args, "version")?)?;
        check_scope(entry, "packages", key)?;
        if matches!(key, "webui" | "internal-tools") {
            return Err("forbidden: host-owned package".into());
        }
        let src = &args["source"];
        let source = if let Some(name) = src.as_str() {
            entry["sources"]
                .get(name)
                .ok_or("forbidden: untrusted source")?
        } else {
            if entry["source_digests"][key][ver] != sha(src) {
                return Err("forbidden: untrusted package digest".into());
            }
            src
        };
        if source["package"] != key || source["version"] != ver {
            return Err("invalid: package source mismatch".into());
        }
        let mut manifest = source.get("manifest").cloned().unwrap_or(json!({}));
        if !manifest.is_object() {
            return Err("invalid: package manifest".into());
        }
        manifest["id"] = json!(key);
        manifest["version"] = json!(ver);
        manifest["entrypoint"] = json!("plugin.lua");
        let d =
            Self::package_definition(key, ver, manifest, string(source, "code")?.into(), vec![])?;
        let name = format!("{key}/{ver}");
        let p = if let Ok(old) = self.get("package", &name) {
            if old["revision"] != sha(&d) {
                return Err("conflict: immutable package".into());
            }
            old
        } else {
            Self::save_locked(c, "package", &name, Some(""), None, || Ok(d))?
        };
        let mut receipt = json!({"package":key,"version":ver,"revision":p["revision"]});
        // Separate permission for the instance. Installing a release alone can
        // neither activate code nor grant the caller access to any of its tools.
        if includes(&entry["plugins"], key) && self.get("plugin", key).is_err() {
            let instance = json!({"id":key,"package":key,"version":ver,"enabled":false,"owner":entry["owner"],"allowed_owners":[entry["owner"]]});
            let path =
                self.declaration_path(PathBuf::from("plugins").join(key).join("instance.yaml"))?;
            let saved = Self::save_locked(c, "plugin", key, Some(""), Some((&path, None)), || {
                Ok(instance)
            })?;
            receipt["instance"] = plugin_view(&saved, &Value::Null);
        }
        Ok(receipt)
    }

    fn remote_plugin(&self, c: &Connection, entry: &Value, args: &Value) -> R<Value> {
        let key = id(string(args, "instance_id")?)?;
        check_scope(entry, "plugins", key)?;
        let patch = &args["patch"];
        let rev = string(args, "expected_revision")?;
        let old = self.get("plugin", key)?;
        let mut settings = self.get("settings", key).unwrap_or(json!({}));
        if plugin_view(&old, &settings)["revision"] != rev {
            return Err("conflict: stale instance".into());
        }
        let package = string(&old, "package")?;
        if package == "internal-tools" || package == "webui" {
            return Err("forbidden: host-owned plugin".into());
        }
        let mut next = old.clone();
        for (field, v) in patch
            .as_object()
            .filter(|m| !m.is_empty())
            .ok_or("invalid: plugin patch")?
        {
            check_scope(entry, "fields", field)?;
            match field.as_str() {
                "enabled" if v.is_boolean() => next["enabled"] = v.clone(),
                "version" => {
                    check_scope(entry, "packages", package)?;
                    id(v.as_str().ok_or("invalid: version")?)?;
                    next["version"] = v.clone();
                }
                "settings" if v.is_object() => {}
                _ => return Err("invalid: plugin change".into()),
            }
        }
        let pkg = self.package_for(&next)?;
        let dir = PathBuf::from("plugins").join(key);
        if let Some(changes) = patch.get("settings") {
            let expected = settings["revision"].as_str().unwrap_or("").to_owned();
            if changes.get("revision").is_some() || changes.get("expected_revision").is_some() {
                return Err("invalid: reserved field".into());
            }
            settings.as_object_mut().unwrap().remove("revision");
            merge(&mut settings, changes);
            oi_workspace::validate_settings(&pkg, &settings)?;
            let p = self.declaration_path(dir.join("settings.yaml"))?;
            settings = Self::save_locked(
                c,
                "settings",
                key,
                Some(&expected),
                Some((&p, None)),
                || Ok(settings),
            )?;
            next["settings_revision"] = settings["revision"].clone();
        } else if next["enabled"] == true || patch.get("version").is_some() {
            let mut data = settings.clone();
            data.as_object_mut()
                .ok_or("invalid: settings")?
                .remove("revision");
            oi_workspace::validate_settings(&pkg, &data)?;
        }
        let p = self.declaration_path(dir.join("instance.yaml"))?;
        let saved = Self::save_locked(
            c,
            "plugin",
            key,
            Some(string(&old, "revision")?),
            Some((&p, None)),
            || Ok(next),
        )?;
        if saved["enabled"] == true {
            self.register_instance_tools(&saved, &pkg, &settings, Some(c))?;
        }
        Ok(plugin_view(&saved, &settings))
    }
}

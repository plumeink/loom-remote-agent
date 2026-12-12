//! Pin each OI selection. Only an explicit refresh may advance the active view.
//! Running calls and earlier model turns always keep their original bindings.
use super::*;

impl Catalog {
    pub fn legacy_services(&self, owner: &str, agent_id: &str) -> R<Value> {
        let agent = match self.get_agent(owner, false, agent_id) {
            Ok(a) => a,
            Err(e) if e.starts_with("not found:") => return Ok(json!([])),
            Err(e) => return Err(e),
        };
        let mut sets = BTreeSet::new();
        // Keep explicitly configured bindings even when their Host is offline.
        // All calls will still be checked against the current Agent and OIS.
        for t in self.all("tool")? {
            if t["source"] != "oi"
                || t["binding"]["managed"].is_object()
                || t["binding"]["manager"] == true
                || t["binding"]["host_manager"] == true
            {
                continue;
            }
            let key = string(&t, "toolset")?;
            let name = string(&t, "id")?;
            let selected = array(&agent["tools"])
                .any(|b| b["toolset"] == key || b["tool"] == name || *b == name);
            let grants = &agent["grants"];
            if selected
                && (includes(&grants["toolsets"], key)
                    || includes(&grants["tools"], name)
                    || includes(&t["allowed_agents"], agent_id))
            {
                sets.insert(key.to_owned());
            }
        }
        Ok(json!(sets))
    }

    pub fn freeze_selection(&self, agent: &Value, session: &Value) -> R<Value> {
        let mut projects = selectors(session);
        let mut pins = Vec::new();
        let mut diagnostic = None;
        if !projects.is_empty() || session["services"].as_array().is_none_or(|s| !s.is_empty()) {
            let (tools, reason) = self.project_selection(agent, session, false)?;
            diagnostic = reason;
            for tool in array(&tools).filter(|t| t["source"] == "oi") {
                let workspace = &tool["binding"]["workspace"];
                if workspace.is_object() {
                    for project in &mut projects {
                        if project["instance"] == workspace["instance"]
                            && (project["workspace_ref"] == workspace["workspace_ref"]
                                || oi_workspace::matches_ref(
                                    &tool["binding"]["managed"],
                                    &project["workspace_ref"],
                                ))
                        {
                            *project = workspace.clone();
                        }
                    }
                }
                let mut pin = json!({"id":tool["id"], "revision":tool["revision"],
                    "model_name":tool["model_name"],"direct":tool["direct"],
                    "agent_config_revision":tool["agent_config_revision"]});
                if workspace.is_object() {
                    pin["workspace"] = workspace.clone();
                }
                if let Some(others) = tool.get("also_available_via") {
                    pin["also_available_via"] = others.clone();
                }
                pins.push(pin);
            }
        }
        let single = if projects.len() == 1 {
            projects[0].clone()
        } else {
            Value::Null
        };
        Ok(
            json!({"workspace":single,"workspaces":projects,"oi_bindings":pins,"workspace_diagnostic":diagnostic}),
        )
    }

    /// Only contact OIS connections used by the selected Session. A failed
    /// catalog read must not be mistaken for a successful empty publication.
    pub async fn sync_selected_oi(&self, session: &Value) -> R<()> {
        let projects = selectors(session);
        let mut instances: BTreeSet<String> = projects
            .iter()
            .filter_map(|w| w["instance"].as_str().map(str::to_owned))
            .collect();
        for plugin in self.all("plugin")? {
            if plugin["package"] != "internal-tools" || plugin["enabled"] != true {
                continue;
            }
            let name = string(&plugin, "id")?;
            let prefix = resources::scoped(name, "");
            if array(&session["services"])
                .filter_map(Value::as_str)
                .any(|service| service.starts_with(&prefix))
            {
                instances.insert(name.to_owned());
            }
        }
        for instance in instances {
            let state = self.refresh_oi(&instance).await?;
            if state["stale"] == true || state["error"].is_string() {
                return Err(format!("OI catalog refresh failed for {instance}"));
            }
        }
        Ok(())
    }

    /// Preserve the original wire names, including retired names. A new
    /// binding must never take the place of another one in this Run.
    pub fn reselect_oi(
        &self,
        run: &Value,
        session: &Value,
        previous: &[Value],
    ) -> R<(Value, Value)> {
        let agent = self.get_agent(string(run, "owner")?, false, string(run, "agent_id")?)?;
        let mut updated = self.freeze_selection(&agent, session)?;
        let mut reserved = run["reserved_oi_names"]
            .as_object()
            .cloned()
            .unwrap_or_default();
        for pin in array(&run["oi_bindings"]).chain(previous.iter().filter(|t| t["source"] == "oi"))
        {
            if let Some(name) = pin["model_name"].as_str() {
                reserved.entry(name).or_insert_with(
                    || json!({"id":pin["id"],"revision":pin["revision"],"direct":pin["direct"]}),
                );
            }
        }
        let mut before: BTreeSet<_> = previous
            .iter()
            .filter(|t| t["source"] == "oi")
            .filter_map(|t| t["model_name"].as_str())
            .collect();
        let mut added = vec![];
        let mut retained = vec![];
        let mut blocked = vec![];
        if let Some(reason) = updated["workspace_diagnostic"].as_str() {
            blocked.push(reason.to_owned());
        }
        for mut pin in updated["oi_bindings"]
            .take()
            .as_array()
            .cloned()
            .unwrap_or_default()
        {
            let name = string(&pin, "model_name")?.to_owned();
            let original = reserved.get(&name);
            if let Some(old) = original
                && (old["id"] != pin["id"] || old["revision"] != pin["revision"])
            {
                blocked.push(format!(
                    "{name}: binding changed; start a new Run to use it"
                ));
                continue;
            }
            let prior = previous
                .iter()
                .find(|t| t["source"] == "oi" && t["id"] == pin["id"]);
            // The original native schema survives deselection. Reuse it only
            // for the same binding and only while direct use remains allowed.
            let was_direct = original
                .and_then(|p| p["direct"].as_bool())
                .unwrap_or_else(|| prior.is_some_and(|p| p["direct"] == true));
            pin["direct"] = json!(was_direct && pin["direct"] == true);
            if let Some(old) = prior {
                if old["model_name"] != name || old["revision"] != pin["revision"] {
                    blocked.push(format!("{name}: changed source or alias"));
                    continue;
                }
                before.remove(name.as_str());
            } else {
                added.push(name);
            }
            retained.push(pin);
        }
        updated["oi_bindings"] = json!(retained);
        updated["reserved_oi_names"] = json!(reserved);
        updated["agent_revision"] = agent["revision"].clone();
        Ok((
            updated,
            json!({"added":added,"removed":before,"blocked":blocked}),
        ))
    }

    pub(super) fn restore_selection(
        &self,
        agent: &Value,
        pins: &[Value],
        diagnostic: Option<&str>,
    ) -> R<(Value, Option<String>)> {
        let scope = if pins.is_empty() {
            OiScope::Exclude
        } else {
            OiScope::ListWorkspaces
        };
        let mut tools = vec![];
        let mut pinned: BTreeMap<_, _> = pins
            .iter()
            .map(|pin| Ok((string(pin, "id")?, pin)))
            .collect::<R<_>>()?;
        for mut tool in self.selected_members(agent, scope)? {
            if tool["source"] == "oi" {
                let name = string(&tool, "id")?;
                let Some(pin) = pinned.get(name).copied() else {
                    continue;
                };
                if pin["revision"] != tool["revision"]
                    || pin["agent_config_revision"] != tool["agent_config_revision"]
                {
                    continue;
                }
                pinned.remove(name);
                tool["direct"] = pin["direct"].clone();
                tool["model_name"] = pin["model_name"].clone();
                if let Some(workspace) = pin.get("workspace") {
                    tool["binding"]["workspace"] = workspace.clone();
                }
                if let Some(others) = pin.get("also_available_via") {
                    tool["also_available_via"] = others.clone();
                }
            }
            tools.push(tool);
        }
        oi_workspace::check_names(&tools)?;
        let mut reasons: Vec<_> = diagnostic.map(str::to_owned).into_iter().collect();
        if !pinned.is_empty() {
            reasons.push(format!(
                "OI bindings changed or unavailable: {}",
                pinned.keys().copied().collect::<Vec<_>>().join(", ")
            ));
        }
        Ok((
            json!(tools),
            (!reasons.is_empty()).then(|| reasons.join("; ")),
        ))
    }
}

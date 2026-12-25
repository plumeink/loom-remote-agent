//! Pin each OI selection. Only an explicit refresh may advance the active view.
//! Running calls and earlier model turns always keep their original bindings.
use super::*;

// Neither a canonical tool name nor a target contains '@'. Keep history by
// route, so one target cannot shadow another when the directory is refreshed.
fn route_key(tool: &Value) -> R<String> {
    Ok(format!(
        "{}@{}",
        string(tool, "model_name")?,
        string(tool, "target")?
    ))
}

fn route_detail(t: &Value) -> Value {
    json!({"name":t["model_name"],"target":t["target"]})
}

impl Catalog {
    pub fn freeze_selection(&self, agent: &Value, session: &Value) -> R<Value> {
        let mut projects = selectors(session);
        let mut pins = Vec::new();
        let mut diagnostic = None;
        if session["selection"]
            .as_array()
            .is_some_and(|s| !s.is_empty())
        {
            let (tools, reason) = self.project_selection(agent, session, false)?;
            diagnostic = reason;
            for tool in array(&tools).filter(|t| t["source"] == "oi") {
                let workspace = &tool["binding"]["workspace"];
                if workspace.is_object() {
                    for project in &mut projects {
                        if project["capability_ref"] == tool["capability_ref"] {
                            *project = workspace.clone();
                        }
                    }
                }
                let mut pin = json!({"id":tool["id"], "revision":tool["revision"],
                    "capability_ref":tool["capability_ref"],"model_name":tool["model_name"],"target":tool["target"],"direct":tool["direct"],
                    "agent_config_revision":tool["agent_config_revision"]});
                if tool["target_required"] == true {
                    pin["target_required"] = json!(true);
                }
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
            json!({"selection":session["selection"],"workspace":single,"workspaces":projects,"oi_bindings":pins,"workspace_diagnostic":diagnostic}),
        )
    }

    /// Only contact OIS connections used by the selected Session. A failed
    /// catalog read must not be mistaken for a successful empty publication.
    pub async fn sync_selected_oi(&self, session: &Value) -> R<()> {
        let instances: BTreeSet<_> = array(&session["selection"])
            .filter_map(|item| {
                item["ref"]
                    .as_str()?
                    .split_once(':')
                    .map(|(plugin, _)| plugin.to_owned())
            })
            .collect();
        for instance in instances {
            let state = self.refresh_run_oi(&instance).await?;
            if state["stale"] == true || state["error"].is_string() {
                return Err(format!("OI catalog refresh failed for {instance}"));
            }
        }
        Ok(())
    }

    /// A refresh may add a target, including for an existing direct tool.
    /// Retire removed routes for this Run and never silently change a default.
    pub fn reselect_oi(
        &self,
        run: &Value,
        session: &Value,
        previous: &[Value],
    ) -> R<(Value, Value)> {
        let agent = self.get_agent(string(run, "owner")?, false, string(run, "agent_id")?)?;
        self.reselect_for_agent(&agent, run, session, previous)
    }

    pub(super) fn reselect_for_agent(
        &self,
        agent: &Value,
        run: &Value,
        session: &Value,
        previous: &[Value],
    ) -> R<(Value, Value)> {
        let mut updated = self.freeze_selection(agent, session)?;
        let mut reserved = run["reserved_oi_names"]
            .as_object()
            .cloned()
            .unwrap_or_default();
        let before: BTreeMap<_, _> = previous
            .iter()
            .filter(|t| t["source"] == "oi")
            .map(|t| Ok((string(t, "id")?, t)))
            .collect::<R<_>>()?;
        for pin in array(&run["oi_bindings"]).chain(before.values().copied()) {
            reserved.entry(route_key(pin)?).or_insert_with(||
                json!({"id":pin["id"],"revision":pin["revision"],"name":pin["model_name"],"target":pin["target"]}));
        }
        let prior_targets = reserved.values().try_fold(
            BTreeMap::<_, BTreeSet<_>>::new(),
            |mut all, old| -> R<_> {
                all.entry(string(old, "name")?)
                    .or_default()
                    .insert(string(old, "target")?);
                Ok(all)
            },
        )?;
        let mut removed = before.clone();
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
            let name = string(&pin, "model_name")?;
            let target = string(&pin, "target")?;
            let key = route_key(&pin)?;
            if let Some(old) = reserved.get(&key)
                && (old["id"] != pin["id"] || old["revision"] != pin["revision"])
            {
                blocked.push(format!(
                    "{name} ({target}): binding changed; start a new Run to use it"
                ));
                continue;
            }
            let id = string(&pin, "id")?;
            if let Some(old) = before.get(id) {
                if route_key(old)? != key || old["revision"] != pin["revision"] {
                    blocked.push(format!("{name} ({target}): changed source or alias"));
                    continue;
                }
                removed.remove(id);
            } else {
                added.push(route_detail(&pin));
            }
            if prior_targets
                .get(name)
                .is_some_and(|targets| targets.iter().any(|old| *old != target))
            {
                pin["target_required"] = json!(true);
            }
            retained.push(pin);
        }
        let removed: Vec<_> = removed.into_values().map(route_detail).collect();
        let names = |routes: &[Value]| {
            routes
                .iter()
                .filter_map(|t| t["name"].as_str().map(str::to_owned))
                .collect::<BTreeSet<_>>()
        };
        updated["oi_bindings"] = json!(retained);
        updated["reserved_oi_names"] = json!(reserved);
        updated["agent_revision"] = agent["revision"].clone();
        Ok((
            updated,
            json!({"added":names(&added),"removed":names(&removed),"blocked":blocked,
                "added_routes":added,"removed_routes":removed}),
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
            OiScope::AllowedInstances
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
                tool["capability_ref"] = pin["capability_ref"].clone();
                tool["direct"] = pin["direct"].clone();
                tool["model_name"] = pin["model_name"].clone();
                tool["target"] = pin["target"].clone();
                if pin["target_required"] == true {
                    tool["target_required"] = json!(true);
                }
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
        oi_workspace::require_targets(&mut tools, !pinned.is_empty() || diagnostic.is_some());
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

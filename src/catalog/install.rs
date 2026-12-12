//! The Host proposes a publication. Approval is scoped to the exact actions
//! and host, never to a future version of the entire Service.
use super::*;
use loom_core::db::Connection;

fn members(plan: &Value) -> R<Vec<(String, String, String)>> {
    let instance = string(plan, "instance")?;
    let mut members = vec![];
    let mut seen = BTreeSet::new();
    for app in array(&plan["instances"]) {
        if app["service"].is_null() {
            continue;
        }
        let name = id(string(app, "name")?)?;
        let service = id(string(&app["service"], "name")?)?;
        let actions = app["service"]["actions"]
            .as_array()
            .filter(|a| !a.is_empty())
            .ok_or("invalid: missing publication members")?;
        for action in actions {
            let action = id(action
                .as_str()
                .ok_or("invalid: invalid publication member")?)?;
            let set = resources::scoped(instance, service);
            let key = format!("{set}.{action}");
            if !seen.insert(key.clone()) {
                return Err("conflict: duplicate publication member".into());
            }
            members.push((set, key, name.to_owned()));
        }
    }
    Ok(members)
}

fn allowed(a: &Value, set: &str, key: &str) -> bool {
    includes(&a["grants"]["tools"], key) || includes(&a["grants"]["toolsets"], set)
}

impl Catalog {
    pub(crate) fn install_review(&self, run: &Value, plan: &Value) -> R<Value> {
        let a = self.get_agent(string(run, "owner")?, false, string(run, "agent_id")?)?;
        let grants = members(plan)?;
        let mut review = plan.clone();
        let settings = self.get("settings", string(plan, "instance")?)?;
        let mut names = Vec::new();
        for app in array(&plan["instances"]) {
            if app["service"].is_null() {
                continue;
            }
            for action in array(&app["service"]["actions"]) {
                names.push(oi_workspace::service_name(
                    &settings,
                    string(&app["service"], "name")?,
                    action.as_str().ok_or("invalid action")?,
                )?);
            }
        }
        review["tool_names"] = json!(names);
        review["agent_id"] = a["id"].clone();
        review["agent_revision"] = a["revision"].clone();
        review["session_id"] = run["session_id"].clone();
        review["needs_admin"] = json!(grants.iter().any(|(set, key, _)| !allowed(&a, set, key)));
        Ok(review)
    }

    /// Caller holds the same write transaction used for Session selection and
    /// the install receipt. Read only committed catalog members, never use a
    /// model-supplied alias or a manifest as proof that the action is ready.
    pub(crate) fn admit_install(
        &self,
        db: &Connection,
        owner: &str,
        session: &mut Value,
        review: &Value,
    ) -> R<Value> {
        let agent_id = string(review, "agent_id")?;
        let mut a = self.get_agent(owner, false, agent_id)?;
        if session["id"] != review["session_id"]
            || session["agent_id"] != agent_id
            || a["revision"] != review["agent_revision"]
        {
            return Err("conflict: Agent scope changed; confirm the plan again".into());
        }
        let instance = string(review, "instance")?;
        if !includes(&session["services"], string(review, "toolset")?) {
            return Err("forbidden: device management no longer selected".into());
        }
        if self.install_review(
            &json!({"owner":owner,"agent_id":agent_id,"session_id":session["id"]}),
            review,
        )? != *review
        {
            return Err("conflict: effective publication scope changed".into());
        }
        if oi_workspace::binding_revision(&self.get("settings", instance)?)
            != review["settings_revision"]
        {
            return Err("conflict: OIS connection changed".into());
        }
        let requested = members(review)?;
        let old = a.clone();
        let mut services: BTreeSet<_> = array(&session["services"])
            .filter_map(Value::as_str)
            .map(str::to_owned)
            .collect();
        let mut added = vec![];
        for (set, key, app) in requested {
            let tool = self.get("tool", &key)?;
            let b = &tool["binding"];
            if tool["source"] != "oi"
                || tool["instance"] != instance
                || tool["toolset"] != set
                || b["managed"].is_object()
                || b["manager"] == true
                || b["host_manager"] == true
                || b["source"]["channel"] != review["channel"]
                || b["source"]["app"] != app
                || b["source"]["action"] != b["member"]
                || b["host"] != review["host"]
                || !self.source_enabled(&tool)?
            {
                return Err(format!(
                    "conflict: {key} is not bound to the approved instance"
                ));
            }
            if let Some(hosts) = a["grants"]["service_hosts"].get(&set)
                && !includes(hosts, string(review, "host")?)
            {
                return Err("forbidden: Agent host restriction".into());
            }
            if !allowed(&a, &set, &key) {
                if review["needs_admin"] != true {
                    return Err("forbidden: installation approval no longer applies".into());
                }
                if a["grants"]["tools"].is_null() {
                    a["grants"]["tools"] = json!([])
                }
                a["grants"]["tools"]
                    .as_array_mut()
                    .ok_or("invalid tool grants")?
                    .push(json!(key));
                if a["grants"]["installed_sources"].is_null() {
                    a["grants"]["installed_sources"] = json!({})
                }
                a["grants"]["installed_sources"].as_object_mut().ok_or("invalid installed sources")?.insert(key.clone(),json!({
                    "source":b["source"],"host":review["host"],"settings_revision":review["settings_revision"]
                }));
            }
            if !array(&a["tools"])
                .any(|item| item["toolset"] == set || item["tool"] == key || item == key.as_str())
            {
                if a["tools"].is_null() {
                    a["tools"] = json!([])
                }
                a["tools"]
                    .as_array_mut()
                    .ok_or("invalid tools")?
                    .push(json!({"tool":key}));
            }
            services.insert(set);
            added.push(key);
        }
        if added.is_empty() {
            return Ok(json!([]));
        }
        if old["default_services"].is_null() {
            // Legacy Agent defaults used to be derived from all granted
            // services. Freeze that prior set before adding a session-only one.
            a["default_services"] = self.legacy_services(owner, agent_id)?;
        }
        let selected = json!({"services":services});
        let resolved = self.prepare_selection(&a, Some(session), &selected)?;
        let visible = self.project_selection(&a, &resolved, false)?.0;
        if added
            .iter()
            .any(|key| !array(&visible).any(|t| t["id"] == *key))
        {
            return Err("forbidden: publication outside the current effective scope".into());
        }
        if old != a {
            self.validate_agent(&a, Some(&old))?;
            let p = self.agent_path(agent_id)?;
            Self::save_locked(
                db,
                "agent",
                agent_id,
                Some(string(&old, "revision")?),
                Some((&p, None)),
                || Ok(a),
            )?;
        }
        session["services"] = resolved["services"].clone();
        Ok(json!(added))
    }
}

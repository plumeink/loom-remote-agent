//! Approve exact instance members from verified OIC proposals. Both the
//! built-in device tool and the ordinary OIC flow use the same selection.
use super::*;
use loom_core::db::Connection;

fn extend(choices: &mut Value, key: &str, action: &str) -> R<()> {
    let rows = choices.as_array_mut().ok_or("invalid selection")?;
    if let Some(row) = rows.iter_mut().find(|v| v["ref"] == key) {
        if let Some(list) = row.get_mut("actions") {
            let members = list.as_array_mut().ok_or("invalid actions")?;
            if !members.iter().any(|v| v == action) {
                members.push(json!(action));
            }
        }
    } else {
        rows.push(json!({"ref":key,"actions":[action]}));
    }
    Ok(())
}

impl Catalog {
    pub(crate) fn install_review(&self, run: &Value, plan: &Value) -> R<Value> {
        let agent = self.get_agent(string(run, "owner")?, false, string(run, "agent_id")?)?;
        let instance = string(plan, "instance")?;
        let settings = self.get("settings", instance)?;
        let mut review = plan.clone();
        let mut names = Vec::new();
        let mut needs_admin = false;
        for app in array(&plan["instances"]).filter(|app| app["exports"].is_object()) {
            let name = id(string(app, "name")?)?;
            let exports = &app["exports"];
            let key = id(string(exports, "instance_ref")?)?;
            for member in array(&exports["actions"]) {
                let op = id(member.as_str().ok_or("invalid action")?)?;
                names.push(oi_workspace::app_action_name(
                    app["package"].as_str().unwrap_or(name),
                    op,
                )?);
                let candidate = json!({"instance":instance,"binding":{"host":plan["host"],
                    "instance_ref":key,"member":op,"source":{"app":name,"channel":plan["channel"]}}});
                needs_admin |= !oi_workspace::contains_member(
                    &agent["allowed_selection"],
                    &candidate,
                    &settings,
                )?;
            }
        }
        review["tool_names"] = json!(names);
        review["agent_id"] = agent["id"].clone();
        review["agent_revision"] = agent["revision"].clone();
        review["session_id"] = run["session_id"].clone();
        review["needs_admin"] = json!(needs_admin);
        Ok(review)
    }

    fn admitted_install(
        &self,
        owner: &str,
        session: &Value,
        review: &Value,
        device: bool,
    ) -> R<(Value, Value, Vec<String>)> {
        let agent_id = string(review, "agent_id")?;
        let mut a = self.get_agent(owner, false, agent_id)?;
        if session["id"] != review["session_id"]
            || session["agent_id"] != agent_id
            || a["revision"] != review["agent_revision"]
        {
            return Err("conflict: Agent scope changed; confirm the plan again".into());
        }
        let instance = string(review, "instance")?;
        let settings = self.get("settings", instance)?;
        if !device {
            if !array(&session["selection"]).any(|i| {
                i["ref"].is_string()
                    && i["ref"] == review["management_ref"]
                    && i.get("actions")
                        .is_none_or(|ops| includes(ops, "install_app"))
            }) {
                return Err("forbidden: device management no longer selected".into());
            }
            if self.install_review(
                &json!({"owner":owner,"agent_id":agent_id,"session_id":session["id"]}),
                review,
            )? != *review
                || oi_workspace::binding_revision(&settings) != review["settings_revision"]
            {
                return Err("conflict: installation scope changed".into());
            }
        }
        let old = a.clone();
        let mut selected = session["selection"].clone();
        let mut added = BTreeSet::new();
        if a.get("allowed_selection").is_none() && !device {
            a["allowed_selection"] = Value::Array(
                array(&self.capabilities_for(owner, false, agent_id, false)?)
                    .map(|v| json!({"ref":v["ref"]}))
                    .collect(),
            );
        }
        for app in array(&review["instances"]).filter(|app| app["exports"].is_object()) {
            let app_name = string(app, "name")?;
            let exports = &app["exports"];
            let reference = id(string(exports, "instance_ref")?)?;
            let set = resources::scoped(instance, reference);
            let members = exports["actions"]
                .as_array()
                .filter(|v| !v.is_empty())
                .ok_or("invalid: missing instance members")?;
            for member in members {
                let action = id(member.as_str().ok_or("invalid action")?)?;
                let key = format!("{set}.{action}");
                let t = self.get("tool", &key)?;
                let b = &t["binding"];
                if t["source"] != "oi"
                    || t["instance"] != instance
                    || t["toolset"] != set
                    || b["instance_ref"] != reference
                    || b["managed"].is_object()
                    || b["manager"] == true
                    || b["host_manager"] == true
                    || b["source"]["channel"] != review["channel"]
                    || b["source"]["app"] != app_name
                    || b["source"]["action"] != action
                    || b["member"] != action
                    || b["host"] != review["host"]
                    || !self.source_enabled(&t)?
                    || !added.insert(key.clone())
                {
                    return Err(format!(
                        "conflict: {key} is not bound to the approved instance"
                    ));
                }
                if device
                    && (reference != review["instance_ref"]
                        || b["device_app"]["package"] != app["package"]
                        || b["device_app"]["publisher"] != review["packages"][0]["publisher"])
                {
                    return Err("forbidden: device scope changed".into());
                }
                let cap = oi_workspace::capability_ref(&t, &settings)?;
                if a["allowed_selection"].is_array() {
                    extend(&mut a["allowed_selection"], &cap, action)?;
                }
                extend(&mut selected, &cap, action)?;
            }
        }
        if added.is_empty() {
            return Err("invalid: empty install selection".into());
        }
        self.validate_agent(&a, Some(&old))?;
        let resolved = self.prepare_selection(&a, Some(session), &json!({"selection":selected}))?;
        let visible = self.project_selection(&a, &resolved, false)?.0;
        if added
            .iter()
            .any(|key| !array(&visible).any(|t| t["id"] == *key))
        {
            return Err("forbidden: publication outside the current effective scope".into());
        }
        let mut next = session.clone();
        next["selection"] = resolved["selection"].clone();
        Ok((a, next, added.into_iter().collect()))
    }

    pub(crate) fn save_install_agent(&self, db: &Connection, a: &Value, review: &Value) -> R<()> {
        let agent_id = string(a, "id")?;
        if self.get_agent(string(a, "owner")?, false, agent_id)? != *a {
            Self::save_agent_locked(
                db,
                agent_id,
                Some(string(review, "agent_revision")?),
                &self.agent_path(agent_id)?,
                a.clone(),
                json!({"source":"install","session_id":review["session_id"]}),
            )?;
        }
        Ok(())
    }

    pub(crate) fn admit_install(
        &self,
        db: &Connection,
        owner: &str,
        session: &mut Value,
        review: &Value,
    ) -> R<Value> {
        let (agent, next, added) = self.admitted_install(owner, session, review, false)?;
        self.save_install_agent(db, &agent, review)?;
        *session = next;
        Ok(json!(added))
    }

    pub(crate) fn preview_device_install(
        &self,
        run: &Value,
        session: &Value,
        review: &Value,
        directory: &[Value],
    ) -> R<(Value, Value, Value, Value)> {
        let (agent, next, _) =
            self.admitted_install(string(run, "owner")?, session, review, true)?;
        let (selection, refresh) = self.reselect_for_agent(&agent, run, &next, directory)?;
        let selected = self
            .restore_selection(
                &agent,
                selection["oi_bindings"].as_array().ok_or("missing pins")?,
                None,
            )?
            .0;
        Ok((agent, selection, refresh, selected))
    }
}

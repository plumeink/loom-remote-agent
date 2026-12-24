//! A device install is already committed externally. This transaction only
//! selects its verified Service, advances the current Run and records one result.
use super::*;

#[cfg(test)]
mod tests;

fn check_review(call: &Value, run: &Value, selection: &Value, receipt: &Value) -> Result<()> {
    let review = &call["install_review"];
    let decision = &call["approval_decision"];
    // The approval adapter checks that the approver is an administrator. A
    // stored approval cannot authorize a changed invocation on resumption.
    let approved = call["status"] == "approved"
        && decision["allow"] == true
        && decision["arguments"] == call["arguments"];
    let delegated =
        review["needs_admin"] == false && call["status"] == "pending" && decision.is_null();
    if !review["needs_admin"].is_boolean() || !(approved || delegated) {
        return Err(StoreError::Conflict(
            "device install approval is missing or invalid".into(),
        ));
    }
    if review["agent_id"] != run["agent_id"]
        || review["session_id"] != run["session_id"]
        || field(review, "service_id")? != field(receipt, "service_id")?
        || field(review, "agent_revision")? != field(selection, "agent_revision")?
        || call["tool_directory_revision"]
            != json!(run["tool_directory_revision"].as_u64().unwrap_or(0))
    {
        return Err(StoreError::Conflict("device install scope changed".into()));
    }
    expect_object(&receipt["refresh"])
}

// Reject withdrawn publications, non-device Services and name collisions that
// would leave the Run without any callable member of the reviewed Service.
fn check_publication(c: &Connection, service: &str, selection: &Value) -> Result<()> {
    let document: Option<String> = c
        .query_row(
            "SELECT document FROM catalog_current JOIN catalog_versions USING(kind,id,rev)
         WHERE kind='toolset' AND id=?",
            [service],
            |row| row.get(0),
        )
        .optional()?;
    let set: Value = serde_json::from_str(document.as_deref().unwrap_or("null"))?;
    if set["source"] != "oi"
        || set["kind"] != "device-app"
        || set["ready"] != true
        || !set["members"].as_array().is_some_and(|members| {
            selection["oi_bindings"]
                .as_array()
                .is_some_and(|pins| pins.iter().any(|pin| members.contains(&pin["id"])))
        })
    {
        return Err(StoreError::Conflict(
            "installed Service is not available in this Run".into(),
        ));
    }
    Ok(())
}

impl Store {
    pub fn commit_device_install(
        &self,
        work: &Work,
        cid: &str,
        session: &Value,
        selection: &Value,
        mut receipt: Value,
    ) -> Result<Value> {
        self.tx(|c| {
            let mut run = run_for_lease(c, work)?;
            let owner = field(&work.run, "owner")?;
            let sid = field(&run, "session_id")?;
            let agent = field(&run, "agent_id")?;
            let call = load(c, owner, "tool_call", cid)?;
            if call["run_id"] != run["id"]
                || call["session_id"] != sid
                || call["entry"] != "direct"
                || !call["parent_id"].is_null()
                || call["batch_size"].as_u64().unwrap_or(1) != 1
                || call["tool_id"] != "device_apps"
                || call["arguments"]["action"] != "install"
                || run["context_branch"].is_object()
            {
                return Err(StoreError::NotFound);
            }
            if terminal(&call["status"]) {
                return Ok(call);
            }
            check_review(&call, &run, selection, &receipt)?;
            let current = load(c, owner, "session", sid)?;
            if current["agent_id"] != agent
                || [
                    "id",
                    "agent_id",
                    "workspace",
                    "workspaces",
                    "services",
                    "_selection_version",
                ]
                .iter()
                .any(|k| current[*k] != session[*k])
            {
                return Err(StoreError::Conflict(
                    "Session changed during device install".into(),
                ));
            }
            let catalog = self.catalog.as_ref().ok_or(StoreError::NotFound)?;
            let directory = call["directory"].as_array().ok_or(StoreError::NotFound)?;
            let tool = catalog
                .authorize(owner, false, agent, "device_apps", &call["directory"])
                .map_err(StoreError::Conflict)?;
            if tool["source"] != "builtin" {
                return Err(StoreError::NotFound);
            }
            let service = field(&receipt, "service_id")?;
            let mut proposed = current.clone();
            if proposed["services"].is_null() {
                proposed["services"] = catalog
                    .legacy_services(owner, agent)
                    .map_err(StoreError::Conflict)?;
            }
            let services = proposed["services"]
                .as_array_mut()
                .ok_or_else(|| StoreError::Invalid("invalid Session services".into()))?;
            if !services.contains(&receipt["service_id"]) {
                services.push(json!(service));
            }
            // Recheck against the committed local catalog only. Never contact
            // the device, rerun the installer or trust a supplied tool list.
            let (live, _) = catalog
                .reselect_oi(&run, &proposed, directory)
                .map_err(StoreError::Conflict)?;
            if &live != selection {
                return Err(StoreError::Conflict(
                    "device install bindings changed".into(),
                ));
            }
            check_publication(c, service, selection)?;
            let patch = json!({"services":proposed["services"]});
            Self::select_resources_in(c, owner, sid, &current, &patch)?;
            run["services"] = proposed["services"].take();
            refresh_tools(c, &mut run, cid, selection, &mut receipt["refresh"])?;
            save(c, "run", &run)?;
            complete_refresh(c, &run, call, receipt)
        })
    }
}

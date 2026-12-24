//! Workspace is a view over the official OI discovery cache. The manager never
//! opens a project directory or starts a worker in the RA process.
use super::*;

const MUTATIONS: &[&str] = &[
    "create_workspace",
    "update_workspace",
    "start_workspace",
    "stop_workspace",
    "delete_workspace",
];
const READS: &[&str] = &["list_workspaces", "list_available_apps", "get_workspace"];

impl Catalog {
    pub fn link_sessions(instance: &str, result: &mut Value, sessions: &Value) {
        if let Some(rows) = result.get_mut("workspaces").and_then(Value::as_array_mut) {
            let mut by_ref: BTreeMap<String, Vec<Value>> = BTreeMap::new();
            for session in array(sessions) {
                for w in oi_workspace::selectors(session) {
                    if w["instance"] == instance
                        && let Some(key) = w["workspace_ref"].as_str()
                    {
                        by_ref.entry(key.into()).or_default().push(json!({
                            "id":session["id"], "title":session["title"], "agent_id":session["agent_id"]
                        }));
                    }
                }
            }
            for row in rows {
                if let Some(key) = row["workspace_id"].as_str() {
                    row["sessions"] = json!(by_ref.remove(key).unwrap_or_default());
                }
            }
        }
    }

    pub(super) fn workspace_enabled(&self) -> bool {
        self.get("plugin", "workspace").is_ok_and(|p| {
            p["enabled"] == true
                && p["package"] == "workspace"
                && self
                    .package_for(&p)
                    .is_ok_and(|pkg| bundled::is_official(&pkg))
        })
    }

    pub(super) fn management_allowed(&self, instance: &str, agent: &Value) -> R<bool> {
        Ok(
            !matches!(self.managed_access(agent, instance)?, ManagedAccess::Denied)
                && self.get("settings", instance)?["workspace_management"] != false,
        )
    }

    fn manager_available(&self, owner: &str, instance: &str) -> R<bool> {
        let settings = self.get("settings", instance)?;
        let inst = self.get("plugin", instance)?;
        Ok(self.workspace_enabled()
            && settings["workspace_management"] != false
            && settings["transport"] == "oi-http"
            && inst["enabled"] == true
            && (!inst["allowed_owners"].is_array() || includes(&inst["allowed_owners"], owner))
            && (settings["workspace_owner"].is_null() || settings["workspace_owner"] == owner))
    }

    pub fn workspace_managers(&self, owner: &str, sessions: &Value) -> R<Value> {
        if !self.workspace_enabled() {
            return Ok(json!([]));
        }
        let mut hosts = BTreeMap::new();
        let tools = self.all("tool")?;
        for set in self.all("toolset")? {
            if set["source"] != "oi" || !(set["kind"] == "manager" || set["workspaces"].is_array())
            {
                continue;
            }
            let instance = string(&set, "instance")?;
            let settings = self.get("settings", instance)?;
            if settings["workspace_owner"].is_string() && settings["workspace_owner"] != owner {
                continue;
            }
            let plugin = self.get("plugin", instance)?;
            if plugin["allowed_owners"].is_array() && !includes(&plugin["allowed_owners"], owner) {
                continue;
            }
            let ready = self.source_enabled(&set)?;
            let entry = |host: &str| {
                json!({"instance":instance,"host":host,"instance_ref":null,"ready":false,
                "actions":[],"projects":[]})
            };
            if set["kind"] == "manager" {
                if !self.manager_available(owner, instance)? {
                    continue;
                }
                let Some(host) = set["host"].as_str() else {
                    continue;
                };
                let item = hosts
                    .entry((instance.to_owned(), host.to_owned()))
                    .or_insert_with(|| entry(host));
                if !item["instance_ref"].is_null() {
                    return Err("conflict: multiple managers claim the same host".into());
                }
                item["instance_ref"] = set["instance_ref"].clone();
                item["ready"] = json!(ready);
                item["error"] = set["error"].clone();
                item["actions"] = json!(
                    tools
                        .iter()
                        .filter(|t| t["toolset"] == set["id"] && t["binding"]["manager"] == true)
                        .map(|t| &t["binding"]["member"])
                        .collect::<Vec<_>>()
                );
            }
            for p in array(&set["workspaces"]) {
                let Some(host) = p["host"].as_str() else {
                    continue;
                };
                let reference = string(p, "workspace_ref")?;
                let item = hosts
                    .entry((instance.to_owned(), host.to_owned()))
                    .or_insert_with(|| entry(host));
                let used: Vec<_> = array(sessions)
                    .filter(|s| {
                        oi_workspace::selectors(s).iter().any(|w| {
                            w["instance"] == instance
                                && oi_workspace::matches_ref(p, &w["workspace_ref"])
                        })
                    })
                    .map(|s| json!({"id":s["id"],"title":s["title"],"agent_id":s["agent_id"]}))
                    .collect();
                let actions: Vec<_> = tools
                    .iter()
                    .filter(|t| {
                        t["toolset"] == set["id"]
                            && t["binding"]["managed"]["workspace_ref"] == reference
                    })
                    .map(|t| &t["binding"]["managed"]["action"])
                    .collect();
                let alias = oi_workspace::project_alias(&settings, p)?;
                let target = oi_workspace::target_label(Some(host), alias)?;
                item["projects"].as_array_mut().unwrap().push(json!({"workspace_ref":reference,"workspace_id":reference,
                    "manager_ref":p["manager_ref"],
                    "admitted":settings["auto_workspaces"] == true || oi_workspace::admitted(&settings["admitted_workspaces"],p),
                    "alias":alias,"target":target,"name":p["name"],"host":host,"instance_ref":set["instance_ref"],"ready":ready,"error":set["error"],"actions":actions,"sessions":used}));
            }
        }
        Ok(json!(hosts.into_values().collect::<Vec<_>>()))
    }

    pub async fn manager_action(
        &self,
        owner: &str,
        instance: &str,
        instance_ref: &str,
        action: &str,
        mut args: Value,
        key: Option<&str>,
    ) -> R<Value> {
        if !READS.contains(&action) && !MUTATIONS.contains(&action) {
            return Err("invalid: unknown workspace manager operation".into());
        }
        let set_id = resources::scoped(id(instance)?, id(instance_ref)?);
        let lookup = || -> R<Value> {
            if !self.manager_available(owner, instance)? {
                return Err("forbidden: workspace management disabled".into());
            }
            let set = self.get("toolset", &set_id)?;
            let tool = self.get("tool", &format!("{set_id}.{action}"))?;
            if set["kind"] != "manager"
                || tool["binding"]["manager"] != true
                || tool["instance"] != instance
                || tool["binding"]["instance_ref"] != instance_ref
                || tool["binding"]["member"] != action
                || !self.source_enabled(&tool)?
            {
                return Err("forbidden: not an authorized workspace manager".into());
            }
            Ok(tool)
        };
        let tool = lookup()?;
        let request = args
            .as_object_mut()
            .ok_or("invalid: expected manager arguments")?
            .remove("_request_id");
        let token = key
            .map(String::from)
            .or_else(|| request.and_then(|k| k.as_str().map(String::from)))
            .unwrap_or_else(|| uuid::Uuid::new_v4().to_string());
        if token.is_empty() || token.len() > 200 {
            return Err("invalid: invalid workspace request id".into());
        }
        schema(&tool["input_schema"], &args)?;
        let out = self
            .oi_http_call(&tool, &args, &json!({"idempotency_key":token}), || {
                if lookup()?["revision"] != tool["revision"] {
                    return Err("conflict: management binding changed".into());
                }
                Ok(())
            })
            .await?;
        if out["isError"] == true {
            let error = &out["structuredContent"]["error"];
            return Err(format!(
                "{}: {}",
                error["code"].as_str().unwrap_or("invalid"),
                error["message"]
                    .as_str()
                    .unwrap_or("workspace operation failed")
            ));
        }
        if MUTATIONS.contains(&action) {
            // The mutation may already be committed, even if the refresh fails.
            // Never replay it merely because the consumer catalog was unavailable.
            let _ = self.refresh_oi(instance).await;
        }
        Ok(out["structuredContent"].clone())
    }
}

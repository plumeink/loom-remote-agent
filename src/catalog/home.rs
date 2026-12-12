//! Logical HOME, resolved entirely through the revisioned catalog.
//! Never resolve an untrusted path on a pod's filesystem.
use super::*;
use loom_core::db::Connection;

impl Catalog {
    pub(crate) fn home_action(&self, c: &Connection, entry: &Value, args: &Value) -> R<Value> {
        let owner = string(entry, "owner")?;
        let action = string(&entry["expected_source"], "action")?;
        let path = string(args, "path")?;
        let ids = entry["agents"].as_array().ok_or("missing resource scope")?;
        if action == "list_directory" && matches!(path, "." | "agents") {
            let mut names = vec![];
            for agent in ids {
                let key = id(agent.as_str().ok_or("invalid scope")?)?;
                if self.get_agent(owner, false, key).is_ok() {
                    names.push(format!("agents/{key}/agent.yaml"))
                }
            }
            return Ok(json!({"items":names}));
        }
        let parts = path.split('/').collect::<Vec<_>>();
        let ["agents", key, "agent.yaml"] = parts.as_slice() else {
            return Err("forbidden: not an agent resource".into());
        };
        let key = id(key)?;
        if !ids.iter().any(|v| v == key) {
            return Err("forbidden: outside resource scope".into());
        }
        let old = self.get_agent(owner, false, key)?;
        if action == "read_file" {
            return Ok(
                json!({"content":serde_yaml::to_string(&old).map_err(err)?,"revision":old["revision"],"path":path}),
            );
        }
        if action != "write_file" {
            return Err("unsupported HOME action".into());
        }
        let expected = string(args, "expected_revision")?;
        if old["revision"] != expected {
            return Err("conflict: stale revision".into());
        }
        let mut doc: Value = serde_yaml::from_str(string(args, "content")?).map_err(err)?;
        for field in [
            "id",
            "kind",
            "template",
            "owner",
            "grants",
            "allowed_workspaces",
            "workspace_policy",
        ] {
            if doc[field] != old[field] {
                return Err(format!("forbidden: protected {field}"));
            }
        }
        if !doc.is_object() {
            return Err("invalid: expected agent definition".into());
        }
        self.validate_agent(&doc, Some(&old))?;
        doc.as_object_mut().unwrap().remove("revision");
        let p = self.agent_path(key)?;
        let result = Self::save_locked(c, "agent", key, Some(expected), Some((&p, None)), || {
            Ok(doc)
        })?;
        Ok(json!({"path":path,"revision":result["revision"]}))
    }
}

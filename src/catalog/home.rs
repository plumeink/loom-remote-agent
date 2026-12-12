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
        let mut visible = old.clone();
        management::redact(&mut visible);
        if action == "read_file" {
            return Ok(
                json!({"content":serde_yaml::to_string(&visible).map_err(err)?,"revision":old["revision"],"path":path}),
            );
        }
        if action != "write_file" {
            return Err("unsupported HOME action".into());
        }
        let expected = string(args, "expected_revision")?;
        if old["revision"] != expected {
            return Err("conflict: stale revision".into());
        }
        let doc: Value = serde_yaml::from_str(string(args, "content")?).map_err(err)?;
        let object = doc
            .as_object()
            .ok_or("invalid: expected agent definition")?;
        let mut patch = json!({});
        // A full-file submission must preserve every protected or redacted field.
        for field in visible
            .as_object()
            .unwrap()
            .keys()
            .chain(object.keys())
            .collect::<BTreeSet<_>>()
        {
            if doc.get(field) == visible.get(field) {
                continue;
            }
            if !object.contains_key(field) || old.get(field) != visible.get(field) {
                return Err(format!("forbidden: cannot remove or replace {field}"));
            }
            if field == "instructions" {
                let mut check = old["instructions"].clone();
                check["self"] = doc["instructions"]["self"].clone();
                if doc["instructions"] != check {
                    return Err("forbidden: protected owner instructions".into());
                }
                patch["instructions"] = json!({"self":check["self"]});
            } else {
                patch[field] = doc[field].clone();
            }
        }
        if patch == json!({}) {
            return Ok(json!({"path":path,"revision":expected}));
        }
        let fields: Vec<_> = entry
            .get("fields")
            .map(|v| array(v).filter_map(Value::as_str).collect())
            .unwrap_or_else(|| {
                vec![
                    "name",
                    "description",
                    "instructions.self",
                    "tools",
                    "default_workspaces",
                    "default_services",
                    "extensions",
                ]
            });
        let next = self.limited_patch(&old, &patch, &fields, false)?;
        let result = Self::save_agent_locked(
            c,
            key,
            Some(expected),
            &self.agent_path(key)?,
            next,
            json!({"source":"ra-home","principal":entry["principal"],"fields":management::receipt(&old,&patch)["effective"]}),
        )?;
        Ok(json!({"path":path,"revision":result["revision"]}))
    }
}

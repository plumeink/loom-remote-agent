//! HTTP owner and delegated management share one retirement transaction.
use super::*;
use loom_core::db::{Connection, OptionalExtension, TransactionBehavior, params};

impl Catalog {
    pub fn delete_agent(&self, actor: &str, admin: bool, key: &str, body: &Value) -> R<Value> {
        let agent = self.get_agent(actor, admin, key)?;
        if !body
            .as_object()
            .is_some_and(|m| m.keys().all(|k| k == "expected_revision"))
        {
            return Err("invalid: Agent DELETE accepts only expected_revision".into());
        }
        if let Some(expected) = body.get("expected_revision") {
            if !expected.is_string() {
                return Err("invalid: expected_revision must be a string".into());
            }
            if *expected != agent["revision"] {
                return Err("conflict: stale Agent revision".into());
            }
        }
        let mut db = self.db()?;
        let tx = db
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(err)?;
        let mut result = Self::retire_agent_locked(
            &tx,
            &agent,
            json!({"source":"http.delete_agent","actor":actor}),
        )?;
        tx.commit().map_err(err)?;
        // The tombstone fences reloads even if the process stops after commit.
        if !crate::database::shared() && self.cleanup_retired_agent(key).is_err() {
            result["declaration_retained"] = json!(true);
        }
        Ok(result)
    }

    pub(super) fn retire_agent_locked(c: &Connection, a: &Value, mut audit: Value) -> R<Value> {
        let key = string(a, "id")?;
        let owner = string(a, "owner")?;
        let expected = string(a, "revision")?;
        let referenced = c
            .query_row(
                "SELECT EXISTS(SELECT 1 FROM objects WHERE owner=? AND kind IN ('session','run')
              AND json_extract(doc,'$.agent_id')=?)",
                params![owner, key],
                |r| r.get::<_, bool>(0),
            )
            .map_err(err)?;
        if referenced {
            return Err("conflict: Agent is referenced by a Session or Run".into());
        }
        if c.execute(
            "DELETE FROM catalog_current WHERE kind='agent' AND id=? AND rev=?",
            params![key, expected],
        )
        .map_err(err)?
            != 1
        {
            return Err("conflict: stale Agent revision".into());
        }
        // Agent IDs are never re-issued. Old grants, caller references and
        // immutable audit events must never apply to a different identity.
        audit["owner"] = owner.into();
        audit["revision"] = expected.into();
        audit["document_hash"] = sha(a).into();
        c.execute(
            "INSERT INTO agent_retired(agent,details) VALUES(?,?)",
            params![key, audit.to_string()],
        )
        .map_err(err)?;
        for sql in [
            "DELETE FROM catalog_versions WHERE kind='agent' AND id=?",
            "DELETE FROM catalog_diagnostics WHERE kind='agent' AND id=?",
            "DELETE FROM agent_edits WHERE agent=?",
            "DELETE FROM self_receipts WHERE agent=?",
            "DELETE FROM oi_management_grants WHERE agent=?",
            "DELETE FROM agent_prompt_heads WHERE agent_id=?",
        ] {
            c.execute(sql, [key]).map_err(err)?;
        }
        Ok(json!({"id":key,"deleted":true}))
    }

    /// Check the committed tombstone before touching a local declaration.
    /// Never remove an operator's pending changes, a symlink or sibling files.
    pub(crate) fn cleanup_retired_agent(&self, key: &str) -> R<bool> {
        let retired: Option<String> = self
            .db()?
            .query_row(
                "SELECT details FROM agent_retired WHERE agent=?",
                [key],
                |r| r.get(0),
            )
            .optional()
            .map_err(err)?;
        let Some(details) = retired else {
            return Ok(false);
        };
        if !crate::database::shared() {
            let file = self.agent_path(key)?;
            if file.try_exists().map_err(err)? {
                let audit: Value = serde_json::from_str(&details).map_err(err)?;
                // A declaration loaded from HOME may omit the API-generated
                // revision and defaults. Compare the same effective document.
                let mut doc: Value = serde_yaml::from_str(&self.file(&file)?).map_err(err)?;
                if !doc.is_object() {
                    return Err("invalid: expected Agent".into());
                }
                if doc.get("owner").is_none() {
                    doc["owner"] = json!("admin");
                }
                if doc.get("revision").is_none() {
                    doc["revision"] = audit["revision"].clone();
                }
                let doc = management::normalized(doc)?;
                if audit["document_hash"] != sha(&doc) {
                    return Err("conflict: retired Agent declaration changed locally".into());
                }
                fs::remove_file(file).map_err(err)?;
            }
        }
        Ok(true)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cleanup_distinguishes_loaded_declarations_from_pending_local_edits() {
        let home = tempfile::tempdir().unwrap();
        let c = Catalog::open(home.path()).unwrap();
        let path = c.agent_path("local").unwrap();
        let other = c.agent_path("edited").unwrap();
        store::write(&path, b"id: local\nowner: qa\n").unwrap();
        store::write(&other, b"id: edited\nowner: qa\n").unwrap();
        c.reload().unwrap();
        let edit = b"id: edited\nowner: qa\ndescription: draft\n";
        fs::write(&other, edit).unwrap();
        c.delete_agent("qa", false, "local", &json!({})).unwrap();
        let result = c.delete_agent("qa", false, "edited", &json!({})).unwrap();
        assert_eq!(result["declaration_retained"], true);
        c.reload().unwrap();
        assert!(!path.exists());
        assert_eq!(fs::read(other).unwrap(), edit);
        assert!(c.get_agent("qa", false, "edited").is_err());
    }

    #[test]
    fn retirement_is_revision_checked_and_does_not_resurrect_on_reload() {
        let home = tempfile::tempdir().unwrap();
        let c = Catalog::open(home.path()).unwrap();
        let store = crate::store::Store::open(home.path().join("state/loom.db")).unwrap();
        let first = c
            .create_agent("qa", false, json!({"id":"discard"}))
            .unwrap();
        let a = c
            .patch_agent("qa", false, "discard", json!({"name":"unused"}))
            .unwrap();
        let file = c.agent_path("discard").unwrap();
        let old = fs::read(&file).unwrap();
        assert!(
            c.delete_agent("other", false, "discard", &json!({}))
                .unwrap_err()
                .starts_with("not found:")
        );
        assert!(
            c.delete_agent(
                "qa",
                false,
                "discard",
                &json!({"expected_revision":first["revision"]})
            )
            .unwrap_err()
            .starts_with("conflict:")
        );
        let db = c.db().unwrap();
        db.execute(
            "INSERT INTO oi_management_grants VALUES('qa','sample','discard')",
            [],
        )
        .unwrap();
        assert_eq!(
            c.delete_agent(
                "qa",
                false,
                "discard",
                &json!({"expected_revision":a["revision"]})
            )
            .unwrap(),
            json!({"id":"discard","deleted":true})
        );
        assert!(!file.exists());
        assert!(
            !db.query_row(
                "SELECT EXISTS(SELECT 1 FROM oi_management_grants WHERE agent='discard')",
                [],
                |r| r.get::<_, bool>(0)
            )
            .unwrap()
        );
        for revision in [&first["revision"], &a["revision"]] {
            assert!(
                c.version("agent", "discard", revision.as_str().unwrap())
                    .is_err()
            );
        }
        assert!(
            store
                .create_session(
                    "qa",
                    json!({"agent_id":"discard","workspaces":[],"services":[]})
                )
                .is_err()
        );
        fs::write(&file, old).unwrap();
        c.reload().unwrap();
        assert!(!file.exists());
        assert!(c.get_agent("qa", false, "discard").is_err());
        assert!(
            c.create_agent("qa", false, json!({"id":"discard"}))
                .is_err()
        );
    }

    #[test]
    fn referenced_agents_are_protected_even_without_active_runs() {
        let home = tempfile::tempdir().unwrap();
        let c = Catalog::open(home.path()).unwrap();
        let store = crate::store::Store::open(home.path().join("state/loom.db")).unwrap();
        c.create_agent("qa", false, json!({"id":"in-use"})).unwrap();
        store
            .create_session("qa", json!({"agent_id":"in-use"}))
            .unwrap();
        c.create_agent("qa", false, json!({"id":"historical"}))
            .unwrap();
        c.db()
            .unwrap()
            .execute(
                "INSERT INTO objects(kind,id,owner,doc) VALUES('run','old','qa',?)",
                [json!({"agent_id":"historical","status":"completed"}).to_string()],
            )
            .unwrap();
        for id in ["in-use", "historical"] {
            assert!(
                c.delete_agent("admin", true, id, &json!({}))
                    .unwrap_err()
                    .starts_with("conflict:")
            );
            assert!(c.get_agent("qa", false, id).is_ok());
            assert!(c.agent_path(id).unwrap().exists());
        }
    }
}

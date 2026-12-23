use super::{Catalog, R};
use loom_core::db::{Connection, OptionalExtension, TransactionBehavior, params};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
    fs,
    path::{Component, Path, PathBuf},
    time::Duration,
};

pub(super) fn id(s: &str) -> R<&str> {
    let first = s.split('.').next().unwrap_or("").to_ascii_uppercase();
    let device = matches!(first.as_str(), "CON" | "PRN" | "AUX" | "NUL")
        || ["COM", "LPT"].iter().any(|p| {
            first
                .strip_prefix(p)
                .is_some_and(|n| n.len() == 1 && n.as_bytes()[0].is_ascii_digit())
        });
    if s.is_empty()
        || device
        || s.len() > 128
        || s == "."
        || s == ".."
        || s.starts_with('.')
        || s.ends_with('.')
        || !s
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || b"-_.".contains(&c))
    {
        return Err("invalid: resource identifier".into());
    }
    Ok(s)
}
pub(super) fn safe(root: &Path, relative: &Path) -> R<PathBuf> {
    let mut p = root.to_path_buf();
    for c in relative.components() {
        let Component::Normal(n) = c else {
            return Err("invalid: resource path".into());
        };
        p.push(n);
        if let Ok(m) = fs::symlink_metadata(&p)
            && linked(&m)
        {
            return Err("invalid: symlink in resource path".into());
        }
    }
    if p.exists() && !p.canonicalize().map_err(err)?.starts_with(root) {
        return Err("invalid: outside HOME".into());
    }
    Ok(p)
}
pub(super) fn err(e: impl std::fmt::Display) -> String {
    e.to_string()
}
pub(super) fn sha(v: &Value) -> String {
    format!("{:x}", Sha256::digest(v.to_string().as_bytes()))
}
fn linked(m: &fs::Metadata) -> bool {
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        if m.file_attributes() & 0x400 != 0 {
            return true;
        }
    }
    m.file_type().is_symlink()
}
pub(super) fn dirs(p: &Path) -> R<Vec<PathBuf>> {
    if !p.exists() {
        return Ok(vec![]);
    }
    let mut out = vec![];
    for entry in fs::read_dir(p).map_err(err)? {
        let entry = entry.map_err(err)?;
        if !linked(&fs::symlink_metadata(entry.path()).map_err(err)?) {
            out.push(entry.path())
        }
    }
    out.sort();
    Ok(out)
}
pub(super) fn write(p: &Path, data: &[u8]) -> R<()> {
    fs::create_dir_all(p.parent().ok_or("invalid path")?).map_err(err)?;
    let temp = p.with_extension(format!("loom-tmp-{}", uuid::Uuid::new_v4().simple()));
    fs::write(&temp, data).map_err(err)?;
    fs::rename(&temp, p).map_err(err)
}
impl Catalog {
    pub(super) fn db(&self) -> R<Connection> {
        let db = crate::database::open(self.home.join("state/loom.db")).map_err(err)?;
        db.busy_timeout(Duration::from_secs(15)).map_err(err)?;
        Ok(db)
    }
    pub(super) fn initialize(&self) -> R<()> {
        let mut db = self.db()?;
        let tx = db
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(err)?;
        crate::store::initialize_shared_schema(&tx).map_err(err)?;
        tx.execute_batch("CREATE TABLE IF NOT EXISTS catalog_diagnostics(kind TEXT,id TEXT,details TEXT,PRIMARY KEY(kind,id));
        CREATE TABLE IF NOT EXISTS agent_edits(seq INTEGER PRIMARY KEY,agent TEXT NOT NULL,rev TEXT NOT NULL,details TEXT NOT NULL, UNIQUE(agent,rev));
        CREATE TABLE IF NOT EXISTS self_receipts(agent TEXT NOT NULL,request_id TEXT NOT NULL,digest TEXT NOT NULL,result TEXT NOT NULL,PRIMARY KEY(agent,request_id));
        CREATE TABLE IF NOT EXISTS oi_last_sync(instance TEXT PRIMARY KEY, succeeded_at TEXT NOT NULL);
        CREATE TABLE IF NOT EXISTS catalog_refresh(id TEXT PRIMARY KEY,generation INTEGER NOT NULL);").map_err(err)?;
        // Existing HOME installations already have a current revision, but no edit log.
        let rows=tx.prepare("SELECT id,rev FROM catalog_current a WHERE kind='agent' AND NOT EXISTS(SELECT 1 FROM agent_edits e WHERE e.agent=a.id AND e.rev=a.rev)").map_err(err)?
            .query_map([],|r|Ok((r.get::<_,String>(0)?,r.get::<_,String>(1)?))).map_err(err)?;
        for row in rows {
            let (key, rev) = row.map_err(err)?;
            tx.execute(
                "INSERT INTO agent_edits(agent,rev,details) VALUES(?,?,?) ON CONFLICT DO NOTHING",
                params![
                    key,
                    rev,
                    json!({"revision":rev,"source":"prior"}).to_string()
                ],
            )
            .map_err(err)?;
        }
        crate::store::backfill_agent_prompts(&tx).map_err(err)?;
        // Local HOME reloads its declarations on boot. Shared catalogs only
        // seed once, so publish inherited changes through the normal revision
        // path, under the catalog lock. Existing Runs keep their event IDs.
        if crate::database::shared() {
            Self::publish_default_prompt(&tx)?;
        }
        tx.commit().map_err(err)
    }

    pub(super) fn publish_default_prompt(tx: &Connection) -> R<()> {
        let step = format!(
            "agent-default-{}",
            sha(&json!(crate::store::DEFAULT_SYSTEM_PROMPT))
        );
        if tx
            .execute(
                "INSERT INTO deployment_init(step,done) VALUES(?,1) ON CONFLICT DO NOTHING",
                [step],
            )
            .map_err(err)?
            == 0
        {
            return Ok(());
        }
        let documents = tx.prepare("SELECT document FROM catalog_current JOIN catalog_versions USING(kind,id,rev) WHERE kind='agent'").map_err(err)?
            .query_map([], |row| row.get::<_,String>(0)).map_err(err)?
            .collect::<Result<Vec<_>,_>>().map_err(err)?;
        for text in documents {
            let agent: Value = serde_json::from_str(&text).map_err(err)?;
            if agent["instructions"].get("owner") != Some(&Value::Null) {
                continue;
            }
            let next = super::management::normalized(agent.clone())?;
            if agent["system_prompt"] != next["system_prompt"] {
                Self::apply_locked(
                    tx,
                    "agent",
                    super::string(&agent, "id")?,
                    Some(super::string(&agent, "revision")?),
                    None,
                    || Ok(next),
                    json!({"source":"host_default"}),
                )?;
            }
        }
        Ok(())
    }
    pub(super) fn get(&self, kind: &str, key: &str) -> R<Value> {
        self.db()?.query_row("SELECT v.document FROM catalog_current c JOIN catalog_versions v USING(kind,id,rev) WHERE c.kind=?1 AND c.id=?2",params![kind,key],|r|r.get::<_,String>(0)).optional().map_err(err)?
            .map(|s|serde_json::from_str(&s).map_err(err)).transpose()?.ok_or_else(||format!("not found: {kind} {key}"))
    }
    pub(super) fn version(&self, kind: &str, key: &str, revision: &str) -> R<Value> {
        let s = self
            .db()?
            .query_row(
                "SELECT document FROM catalog_versions WHERE kind=?1 AND id=?2 AND rev=?3",
                params![kind, key, revision],
                |r| r.get::<_, String>(0),
            )
            .optional()
            .map_err(err)?
            .ok_or("not found: resource revision")?;
        serde_json::from_str(&s).map_err(err)
    }
    pub(super) fn all(&self, kind: &str) -> R<Vec<Value>> {
        let db = self.db()?;
        let stmt=db.prepare("SELECT v.document FROM catalog_current c JOIN catalog_versions v USING(kind,id,rev) WHERE c.kind=?1 ORDER BY c.id").map_err(err)?;
        let rows = stmt
            .query_map([kind], |r| r.get::<_, String>(0))
            .map_err(err)?;
        rows.map(|row| serde_json::from_str(&row.map_err(err)?).map_err(err))
            .collect()
    }
    // The write lock covers the expected revision check, file replacement and effective version.
    pub(super) fn save(
        &self,
        kind: &str,
        key: &str,
        value: Value,
        expect: Option<&str>,
        file: Option<&Path>,
    ) -> R<Value> {
        self.save_with(kind, key, expect, file.map(|path| (path, None)), || {
            Ok(value)
        })
    }

    pub(super) fn reload_agent(&self, key: &str, file: &Path) -> R<Value> {
        // Read the YAML under the same writer lock as API PATCH so a reload
        // cannot reinstall a stale file observed before another worker's save.
        self.save_with("agent", key, None, None, || {
            let mut value: Value = serde_yaml::from_str(&self.file(file)?).map_err(err)?;
            if value["id"] != key {
                return Err("invalid: agent ID".into());
            }
            if value.get("owner").is_none() {
                value["owner"] = json!("admin");
            }
            let previous = self.get("agent", key).ok();
            let value = super::management::normalized(value)?;
            self.validate_agent(&value, previous.as_ref())?;
            Ok(value)
        })
    }

    pub(super) fn save_with(
        &self,
        kind: &str,
        key: &str,
        expect: Option<&str>,
        file: Option<(&Path, Option<&Value>)>,
        document: impl FnOnce() -> R<Value>,
    ) -> R<Value> {
        let mut db = self.db()?;
        let tx = db
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(err)?;
        let value = Self::save_locked(&tx, kind, key, expect, file, document)?;
        tx.commit().map_err(err)?;
        Ok(value)
    }

    // A confirmed install and the initiating Session's selection share
    // the lease holder's transaction, including the Agent revision check.
    pub(super) fn save_locked(
        tx: &Connection,
        kind: &str,
        key: &str,
        expect: Option<&str>,
        file: Option<(&Path, Option<&Value>)>,
        document: impl FnOnce() -> R<Value>,
    ) -> R<Value> {
        Self::apply_locked(tx, kind, key, expect, file, document, Value::Null)
    }

    pub(super) fn save_agent_locked(
        tx: &Connection,
        key: &str,
        expect: Option<&str>,
        file: &Path,
        agent: Value,
        audit: Value,
    ) -> R<Value> {
        Self::apply_locked(
            tx,
            "agent",
            key,
            expect,
            Some((file, None)),
            || Ok(agent),
            audit,
        )
    }

    fn apply_locked(
        tx: &Connection,
        kind: &str,
        key: &str,
        expect: Option<&str>,
        file: Option<(&Path, Option<&Value>)>,
        document: impl FnOnce() -> R<Value>,
        audit: Value,
    ) -> R<Value> {
        if kind == "agent"
            && tx
                .query_row(
                    "SELECT EXISTS(SELECT 1 FROM agent_retired WHERE lower(agent)=lower(?))",
                    [key],
                    |r| r.get::<_, bool>(0),
                )
                .map_err(err)?
        {
            return Err("conflict: Agent ID retired".into());
        }
        if file.is_some() {
            let alias:bool=tx.query_row("SELECT EXISTS(SELECT 1 FROM catalog_current WHERE kind=?1 AND lower(id)=lower(?2) AND id<>?2)",params![kind,key],|r|r.get(0)).map_err(err)?;
            if alias {
                return Err("conflict: resource identifier differs only in case".into());
            }
        }
        let old = tx
            .query_row(
                "SELECT rev FROM catalog_current WHERE kind=?1 AND id=?2",
                params![kind, key],
                |r| r.get::<_, String>(0),
            )
            .optional()
            .map_err(err)?;
        if let Some(e) = expect
            && old.as_deref().unwrap_or("") != e
        {
            return Err("conflict: stale resource revision".into());
        }
        let mut value = document()?;
        let m = value
            .as_object_mut()
            .ok_or("invalid: expected resource object")?;
        m.remove("revision");
        m.remove("expected_revision");
        let mut rev = sha(&value);
        if kind == "agent"
            && let Some(prior) = &old
        {
            let previous: String = tx
                .query_row(
                    "SELECT document FROM catalog_versions WHERE kind='agent' AND id=? AND rev=?",
                    params![key, prior],
                    |r| r.get(0),
                )
                .map_err(err)?;
            let mut before: Value = serde_json::from_str(&previous).map_err(err)?;
            before.as_object_mut().unwrap().remove("revision");
            // A restore is a new change even if this content has existed before.
            rev = if before == value {
                prior.clone()
            } else {
                sha(&json!([prior, rev]))
            };
        }
        value["revision"] = json!(rev);
        tx.execute(
            "INSERT OR IGNORE INTO catalog_versions VALUES(?1,?2,?3,?4)",
            params![kind, key, rev, value.to_string()],
        )
        .map_err(err)?;
        let count=match expect {
            Some("")=>tx.execute("INSERT INTO catalog_current VALUES(?1,?2,?3) ON CONFLICT(kind,id) DO NOTHING",params![kind,key,rev]),
            Some(previous)=>tx.execute("UPDATE catalog_current SET rev=?1 WHERE kind=?2 AND id=?3 AND rev=?4",params![rev,kind,key,previous]),
            None=>tx.execute("INSERT INTO catalog_current VALUES(?1,?2,?3) ON CONFLICT(kind,id) DO UPDATE SET rev=excluded.rev",params![kind,key,rev])
        }.map_err(err)?;
        if count != 1 {
            return Err("conflict: stale resource revision".into());
        }
        if kind == "agent" {
            crate::store::record_agent_prompt(tx, &value).map_err(err)?;
            super::management::record_edit(tx, &value, old.as_deref(), audit)?;
        }
        tx.execute(
            "DELETE FROM catalog_diagnostics WHERE kind=?1 AND id=?2",
            params![kind, key],
        )
        .map_err(err)?;
        if let Some((p, yaml)) = file
            && !crate::database::shared()
        {
            write(
                p,
                serde_yaml::to_string(yaml.unwrap_or(&value))
                    .map_err(err)?
                    .as_bytes(),
            )?;
        }
        Ok(value)
    }
    pub(super) fn diagnose(&self, kind: &str, key: &str, error: &str, pending: &Value) -> R<()> {
        let val = json!({"kind":kind,"id":key,"error":error,"pending":pending,"effective_revision":self.get(kind,key).ok().map(|v|v["revision"].clone())});
        self.db()?
            .execute(
                "INSERT OR REPLACE INTO catalog_diagnostics VALUES(?1,?2,?3)",
                params![kind, key, val.to_string()],
            )
            .map_err(err)?;
        Ok(())
    }
    pub(super) fn diagnostics(&self) -> R<Value> {
        let db = self.db()?;
        let st = db
            .prepare("SELECT details FROM catalog_diagnostics ORDER BY kind,id")
            .map_err(err)?;
        let rows = st.query_map([], |r| r.get::<_, String>(0)).map_err(err)?;
        let mut out = vec![];
        for r in rows {
            out.push(serde_json::from_str::<Value>(&r.map_err(err)?).map_err(err)?)
        }
        Ok(json!(out))
    }
}

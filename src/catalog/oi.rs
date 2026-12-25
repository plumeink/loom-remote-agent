use super::{resources::scoped, *};
use loom_core::db::{Connection, OptionalExtension, TransactionBehavior, params};
use std::time::{Duration, Instant};

const PACKAGE: &str = "internal-tools";

enum Refresh {
    Published(Value),
    Superseded {
        generation: i64,
        plugin: Value,
        settings: Value,
    },
}

struct InstanceSnapshot {
    id: String,
    kind: String,
    host: Value,
    definitions: R<Vec<Value>>,
    host_display: BTreeMap<String, Value>,
}

// Descriptive metadata is stored with the directory, not in the immutable
// action definition. Renaming a computer cannot invalidate an in-flight call.
fn host_display(entry: &Value) -> BTreeMap<String, Value> {
    let mut display = BTreeMap::new();
    for action in array(&entry["actions"]) {
        let Some(host) = action["host"].as_str() else {
            continue;
        };
        let mut info = json!({});
        for key in ["host_name", "host_os"] {
            if let Some(value) = action[key].as_str().filter(|s| !s.is_empty()) {
                info[key] = json!(value);
            }
        }
        if info.as_object().is_some_and(|m| !m.is_empty()) {
            display.insert(host.to_owned(), info);
        }
    }
    display
}

impl Catalog {
    /// Use the existing official transport and workspace plugins. There is no
    /// second device catalog or host-specific discovery loop.
    pub(crate) fn device_recipient(&self, owner: &str, agent_id: &str, key: &str) -> R<String> {
        let agent = self.get_agent(owner, false, agent_id)?;
        let plugin = self.oi_instance(key)?;
        let settings = self.get("settings", key)?;
        if !self.workspace_enabled()
            || plugin["enabled"] != true
            || settings["auto_sync_instances"] == false
            || !matches!(self.managed_access(&agent, key)?, ManagedAccess::Automatic)
        {
            return Err("forbidden: 请启用官方 OI 和工作区插件、自动同步和自动接入。".into());
        }
        Ok(oi_workspace::enrollment_subject(&agent))
    }

    // Only the official connection used for enrollment can assert a device
    // grant. A catalog with the same subject on another OIS is unrelated.
    pub(super) fn device_app_subject(&self, agent: &Value, instance: &str) -> Option<String> {
        let settings = self.get("settings", instance).ok()?;
        let origin = |s: &str| {
            reqwest::Url::parse(s)
                .ok()
                .map(|u| u.origin().ascii_serialization())
        };
        let site = origin(&std::env::var("LOOM_OI_LOCAL_URL").ok()?)?;
        let identity = std::env::var("LOOM_OI_LOCAL_INSTANCE_ID").ok()?;
        if identity.is_empty()
            || settings["ois_instance_id"] != identity
            || origin(settings["base_url"].as_str()?)? != site
        {
            return None;
        }
        self.device_recipient(agent["owner"].as_str()?, agent["id"].as_str()?, instance)
            .ok()
    }

    pub(crate) fn device_connection_subject(
        &self,
        owner: &str,
        agent_id: &str,
        key: &str,
    ) -> R<String> {
        let settings = self.get("settings", key)?;
        if settings["transport"] != "oi-http" || self.oi_instance(key)?["oi_setup_pending"] == true
        {
            return Err("forbidden: device connection not active".into());
        }
        self.device_app_subject(&self.get_agent(owner, false, agent_id)?, key)
            .ok_or_else(|| "forbidden: unverified device connection".into())
    }

    fn oi_instance(&self, key: &str) -> R<Value> {
        let inst = self.get("plugin", id(key)?)?;
        if inst["package"] != PACKAGE || inst["version"] != OI_VERSION {
            return Err("not found: internal-tools instance".into());
        }
        if !bundled::is_official(&self.package_for(&inst)?) {
            return Err("forbidden: official internal-tools package required".into());
        }
        Ok(inst)
    }

    pub(super) fn oi_settings(&self, tool: &Value) -> R<Value> {
        let settings = self.get("settings", string(tool, "instance")?)?;
        if oi_workspace::binding_revision(&settings) != tool["settings_revision"] {
            return Err("conflict: OIS connection settings changed".into());
        }
        Ok(settings)
    }

    async fn oi_definitions(
        &self,
        inst: &Value,
        settings: &Value,
        entry: &Value,
        instance_peer: Option<&String>,
    ) -> R<Vec<Value>> {
        if entry["ready"] != true {
            return Err(entry["error"]
                .as_str()
                .unwrap_or("OI instance is unavailable")
                .into());
        }
        let instance = string(inst, "id")?;
        let sid = string(entry, "id")?;
        let mut actions = BTreeMap::new();
        let members = entry["actions"]
            .as_array()
            .ok_or("invalid: missing instance actions")?;
        for action in members {
            let source = &action["source"];
            for field in ["channel", "app", "action"] {
                string(source, field)?;
            }
            if actions.insert(string(action, "name")?, source).is_some() {
                return Err("invalid: duplicate instance member".into());
            }
        }
        let signatures = members;
        let set = scoped(instance, sid);
        let mut tools = Vec::with_capacity(signatures.len());
        for remote in signatures {
            let name = string(remote, "name")?;
            if name.is_empty()
                || name.len() > 64
                || !name
                    .bytes()
                    .all(|c| c.is_ascii_alphanumeric() || c == b'_' || c == b'-')
            {
                return Err(format!(
                    "invalid: instance {sid} published unsupported model function name {name}"
                ));
            }
            let source = actions
                .remove(name)
                .ok_or_else(|| format!("conflict: {sid}.{name} absent from instance directory"))?;
            let schema = &remote["inputSchema"];
            if !schema.is_object() {
                return Err(format!("invalid: {sid}.{name} input schema"));
            }
            jsonschema::validator_for(schema).map_err(err)?;
            let transport = "http";
            let mut binding = json!({"transport":transport,"instance":instance,"instance_ref":sid,"member":name,"source":source});
            oi_workspace::bind_source(&mut binding, settings, entry, remote)?;
            if let Some(peer) = instance_peer {
                binding["instance_peer"] = json!(peer);
            }
            tools.push(json!({"id":format!("{set}.{name}"), "source":"oi","instance":instance,"toolset":set,
                "binding":binding,"local_id":name,"input_schema":schema,
                "description":remote["description"].as_str().unwrap_or(name),"direct":false,"effectful":true,
                "instance_revision":inst["revision"],"settings_revision":oi_workspace::binding_revision(settings)}));
        }
        if !actions.is_empty() {
            return Err(format!("conflict: incomplete signatures for {sid}"));
        }
        oi_workspace::bind_managed(entry, &mut tools)?;
        for tool in &mut tools {
            oi_workspace::project_tool(tool, &Value::Null)?;
        }
        Ok(tools)
    }

    async fn oi_snapshot(
        &self,
        inst: &Value,
        settings: &Value,
        peers: Option<&oi_http::InstancePeers>,
    ) -> R<(Vec<InstanceSnapshot>, Vec<Value>, Option<Value>)> {
        let (instances, issues, binding) = if let Some(peers) = peers {
            // Authenticate one paginated catalog per credential, not per
            // action. A public entry may appear in every response.
            let mut scoped = Vec::new();
            for alias in peers.values().collect::<BTreeSet<_>>() {
                let (rows, _, _) = self.oi_http_instances(settings, Some(alias)).await?;
                for row in rows {
                    let entry = string(&row, "id")?;
                    if peers.get(entry) == Some(alias) {
                        scoped.push(row);
                    }
                }
            }
            // A previously accessible entry can disappear on revocation.
            // Keep its identity for diagnostics, never take a different peer.
            for entry in peers.keys() {
                if !scoped.iter().any(|row| row["id"] == *entry) {
                    scoped.push(json!({"id":entry,"ready":false,"error":"unavailable to the configured OIS consumer peer"}));
                }
            }
            (scoped, Vec::new(), None)
        } else {
            self.oi_http_instances(settings, None).await?
        };
        let mut seen = BTreeSet::new();
        let mut snapshots = vec![];
        for entry in &instances {
            let key = id(string(entry, "id")?)?;
            if !seen.insert(key) {
                return Err(format!("invalid: duplicate OI instance {key}"));
            }
            snapshots.push(InstanceSnapshot {
                id: key.into(),
                kind: oi_workspace::instance_kind(entry).into(),
                host: entry.get("host").unwrap_or(&entry["host_id"]).clone(),
                host_display: host_display(entry),
                definitions: self
                    .oi_definitions(inst, settings, entry, peers.and_then(|p| p.get(key)))
                    .await,
            });
        }
        Ok((snapshots, issues, binding))
    }

    pub async fn refresh_oi(&self, key: &str) -> R<Value> {
        match self.refresh_oi_once(key).await? {
            Refresh::Published(status) => Ok(status),
            Refresh::Superseded { .. } => Err("conflict: stale OI discovery".into()),
        }
    }

    // A Run needs a fresh snapshot, not ownership of a particular refresh.
    // If another replica or the periodic poll overtakes it, join the newer
    // publication. Never re-use the previous cache or publish a stale result.
    pub(super) async fn refresh_run_oi(&self, key: &str) -> R<Value> {
        let (generation, plugin, settings) = match self.refresh_oi_once(key).await? {
            Refresh::Published(status) => return Ok(status),
            Refresh::Superseded {
                generation,
                plugin,
                settings,
            } => (generation, plugin, settings),
        };
        let until = Instant::now() + Duration::from_secs(5);
        let published = format!("oi/{key}/published");
        loop {
            let current = self
                .db()?
                .query_row(
                    "SELECT generation FROM catalog_refresh WHERE id=?1",
                    [&published],
                    |r| r.get::<_, i64>(0),
                )
                .optional()
                .map_err(err)?;
            if current.is_some_and(|n| n > generation) {
                let state = self.oi_status(key)?;
                if state["instance_revision"] != plugin
                    || self.get("settings", key)?["revision"] != settings
                {
                    return Err("conflict: OI configuration changed during refresh".into());
                }
                return Ok(state);
            }
            if Instant::now() >= until {
                return Err("conflict: newer OI discovery has not completed".into());
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    }

    async fn refresh_oi_once(&self, key: &str) -> R<Refresh> {
        let inst = self.oi_instance(key)?;
        if inst["enabled"] != true {
            return Err("forbidden: internal-tools instance is disabled".into());
        }
        let settings = self.get("settings", key)?;
        let job = format!("oi/{key}");
        let generation: i64 = self.db()?.query_row(
            "INSERT INTO catalog_refresh VALUES(?1,1) ON CONFLICT(id) DO UPDATE SET generation=generation+1 RETURNING generation",
            [&job], |r|r.get(0)).map_err(err)?;
        let peer_scoped;
        let result = {
            let instance = string(&settings, "ois_instance_id")?;
            let previous = self.get("oi-discovery", key);
            let previously_scoped = match previous {
                Ok(status) => status["instance_peer_scope"] == instance,
                Err(e) if e.starts_with("not found:") => false,
                Err(e) => return Err(e),
            };
            match oi_http::instance_peers(instance, key) {
                Err(e) => {
                    peer_scoped = false;
                    Err(e)
                }
                Ok(None) if previously_scoped => {
                    peer_scoped = true;
                    Err("forbidden: missing OIS consumer peer mapping".into())
                }
                Ok(mapping) => {
                    peer_scoped = mapping.is_some();
                    self.oi_snapshot(&inst, &settings, mapping.as_ref()).await
                }
            }
        };
        let mut db = self.db()?;
        let tx = db
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(err)?;
        let current: i64 = tx
            .query_row(
                "SELECT generation FROM catalog_refresh WHERE id=?1",
                [&job],
                |r| r.get(0),
            )
            .map_err(err)?;
        for (kind, expected) in [("plugin", &inst), ("settings", &settings)] {
            if rev(&tx, kind, key)?.as_deref() != expected["revision"].as_str() {
                return Err("conflict: OI configuration changed during refresh".into());
            }
        }
        if current != generation {
            return Ok(Refresh::Superseded {
                generation,
                plugin: inst["revision"].clone(),
                settings: settings["revision"].clone(),
            });
        }
        let old_sets = owned(&tx, "toolset", key)?;
        let mut remaining_tools = owned(&tx, "tool", key)?;
        let mut remaining_sets: BTreeSet<_> = old_sets.keys().cloned().collect();
        let error = result.as_ref().err().cloned();
        let (instances, issues, binding) = match result {
            Ok(snapshot) => snapshot,
            Err(e) => (
                old_sets
                    .values()
                    .filter_map(|set| set["instance_ref"].as_str())
                    .map(|id| InstanceSnapshot {
                        id: id.into(),
                        kind: String::new(),
                        host: Value::Null,
                        host_display: BTreeMap::new(),
                        definitions: Err(e.clone()),
                    })
                    .collect(),
                Vec::new(),
                None,
            ),
        };
        let mut summary = vec![];
        for mut entry in instances {
            let set_id = scoped(key, &entry.id);
            remaining_sets.remove(&set_id);
            let mut set = json!({"id":set_id,"source":"oi","instance":key,"instance_ref":entry.id,"instance_revision":inst["revision"],"settings_revision":oi_workspace::binding_revision(&settings)});
            if let Some(old) = old_sets.get(&set_id) {
                let previous = old["kind"].as_str().unwrap_or("invalid");
                if previous != "ordinary" && previous != "invalid" && entry.kind != previous {
                    entry.definitions = Err("conflict: instance lost its verified purpose".into());
                }
                if entry.kind.is_empty() || entry.definitions.is_err() && previous != "ordinary" {
                    entry.kind = previous.to_string();
                    entry.host = old["host"].clone();
                }
            }
            set["kind"] = json!(entry.kind);
            set["host"] = entry.host;
            match entry.definitions {
                Ok(tools) => {
                    set["ready"] = json!(true);
                    if !entry.host_display.is_empty() {
                        set["host_display"] = json!(entry.host_display);
                    }
                    set["hosts"] = json!(
                        tools
                            .iter()
                            .filter_map(|t| t["binding"]["host"].as_str())
                            .collect::<BTreeSet<_>>()
                    );
                    let mut projects = BTreeMap::new();
                    for tool in &tools {
                        let managed = &tool["binding"]["managed"];
                        if let Some(reference) = managed["workspace_ref"].as_str() {
                            projects.entry(reference).or_insert_with(|| {
                                json!({
                                    "workspace_ref":reference, "host":managed["host"],
                                    "channel":managed["channel"], "revision":managed["revision"],
                                    "name":managed["name"],"alias":managed["alias"],
                                    "manager_ref":managed["manager_ref"]
                                })
                            });
                        }
                    }
                    if !projects.is_empty() {
                        set["workspaces"] = json!(projects.into_values().collect::<Vec<_>>());
                    }
                    let mut members = vec![];
                    for tool in tools {
                        let name = string(&tool, "id")?.to_owned();
                        remaining_tools.remove(&name);
                        put(&tx, "tool", &name, tool)?;
                        members.push(name);
                    }
                    set["members"] = json!(members);
                }
                Err(e) => {
                    if let Some(projects) = old_sets.get(&set_id).and_then(|s| s.get("workspaces"))
                    {
                        set["workspaces"] = projects.clone();
                    }
                    set["ready"] = json!(false);
                    set["error"] = json!(e);
                    let members = old_sets
                        .get(&set_id)
                        .and_then(|s| s["members"].as_array())
                        .cloned()
                        .unwrap_or_default();
                    for name in members.iter().filter_map(Value::as_str) {
                        remaining_tools.remove(name);
                    }
                    set["members"] = json!(members);
                }
            }
            summary.push(put(&tx, "toolset", &set_id, set)?);
        }
        for (kind, keys) in [
            ("tool", remaining_tools.into_keys().collect::<Vec<_>>()),
            ("toolset", remaining_sets.into_iter().collect()),
        ] {
            for key in keys {
                tx.execute(
                    "DELETE FROM catalog_current WHERE kind=?1 AND id=?2",
                    params![kind, key],
                )
                .map_err(err)?;
            }
        }
        // Retain the peer for outstanding receipts even if discovery failed
        // or no longer grants an executor. Never authorize from stale results.
        crate::store::native::bind(&tx, &inst, &settings, binding, &summary)?;
        // A poll of an unchanged directory must not append a new version.
        if error.is_none() {
            tx.execute(
                "INSERT OR REPLACE INTO oi_last_sync VALUES(?,?)",
                params![key, chrono::Utc::now().to_rfc3339()],
            )
            .map_err(err)?;
        }
        let mut status = json!({"id":key,"healthy":error.is_none() && summary.iter().all(|s|s["ready"]==true),"error":error,"instances":summary,"workspace_issues":issues,
            "source":"oi","instance_revision":inst["revision"],"settings_revision":oi_workspace::binding_revision(&settings)});
        if peer_scoped {
            status["instance_peer_scope"] = settings["ois_instance_id"].clone();
        }
        put(&tx, "oi-discovery", key, status.clone())?;
        // Keep the publication marker transactional and out of the versioned
        // directory so an unchanged poll never appends an identical snapshot.
        tx.execute(
            "INSERT INTO catalog_refresh VALUES(?1,?2) ON CONFLICT(id) DO UPDATE SET generation=excluded.generation",
            params![format!("oi/{key}/published"), generation],
        ).map_err(err)?;
        tx.commit().map_err(err)?;
        self.oi_status(key).map(Refresh::Published)
    }

    pub fn oi_status(&self, key: &str) -> R<Value> {
        let instance = self.oi_instance(key)?;
        let mut status = self
            .get("oi-discovery", key)
            .unwrap_or_else(|_| json!({"id":key,"instances":[],"healthy":false}));
        let settings = self.get("settings", key).unwrap_or(Value::Null);
        status["enabled"] = instance["enabled"].clone();
        status["last_success_at"] = json!(
            self.db()?
                .query_row(
                    "SELECT succeeded_at FROM oi_last_sync WHERE instance=?",
                    [key],
                    |r| r.get::<_, String>(0)
                )
                .optional()
                .map_err(err)?
        );
        if instance["enabled"] != true
            || status["error"].is_string()
            || status["instance_revision"] != instance["revision"]
            || status["settings_revision"] != oi_workspace::binding_revision(&settings)
        {
            status["healthy"] = json!(false);
            status["stale"] = json!(true);
        }
        let mut conflicts = Vec::new();
        for agent in self.all("agent")? {
            if let Err(error) = self.selected_tools(&agent)
                && error.starts_with("conflict: model tool ")
                && error.contains(&scoped(key, ""))
            {
                conflicts.push(json!({"agent_id":agent["id"],"error":error}));
            }
        }
        status["conflicts"] = json!(conflicts);
        Ok(status)
    }

    pub async fn sync_oi_instances(self) {
        let mut last = BTreeMap::<String, (Value, Instant, tokio::task::JoinHandle<()>)>::new();
        loop {
            if let Ok(instances) = self.all("plugin") {
                for inst in instances.into_iter().filter(|i| {
                    i["enabled"] == true && i["version"] == OI_VERSION && i["package"] == PACKAGE
                }) {
                    let Some(key) = inst["id"].as_str() else {
                        continue;
                    };
                    let Ok(settings) = self.get("settings", key) else {
                        continue;
                    };
                    if settings["auto_sync_instances"] == false {
                        continue;
                    }
                    let signature = json!([inst["revision"], settings["revision"]]);
                    if last.get(key).is_some_and(|(sig, next, job)| {
                        *sig == signature && (*next > Instant::now() || !job.is_finished())
                    }) {
                        continue;
                    }
                    let interval = settings["refresh_interval_secs"]
                        .as_u64()
                        .unwrap_or(30)
                        .clamp(1, 86400);
                    let catalog = self.clone();
                    let id = key.to_owned();
                    let job = tokio::spawn(async move {
                        let _ = catalog.refresh_oi(&id).await;
                    });
                    last.insert(
                        key.to_owned(),
                        (
                            signature,
                            Instant::now() + Duration::from_secs(interval),
                            job,
                        ),
                    );
                }
            }
            tokio::time::sleep(Duration::from_secs(1)).await;
        }
    }
}

fn rev(db: &Connection, kind: &str, key: &str) -> R<Option<String>> {
    db.query_row(
        "SELECT rev FROM catalog_current WHERE kind=?1 AND id=?2",
        params![kind, key],
        |r| r.get(0),
    )
    .optional()
    .map_err(err)
}

fn owned(db: &Connection, kind: &str, instance: &str) -> R<BTreeMap<String, Value>> {
    let q=db.prepare("SELECT id, document FROM catalog_current JOIN catalog_versions USING(kind,id,rev) WHERE kind=?1 AND json_extract(document,'$.source')='oi' AND json_extract(document,'$.instance')=?2").map_err(err)?;
    let rows = q
        .query_map(params![kind, instance], |r| {
            Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?))
        })
        .map_err(err)?;
    rows.map(|r| {
        let (key, doc) = r.map_err(err)?;
        Ok((key, serde_json::from_str(&doc).map_err(err)?))
    })
    .collect()
}

fn put(db: &Connection, kind: &str, key: &str, mut value: Value) -> R<Value> {
    let hash = sha(&value);
    value["revision"] = json!(hash);
    let previous:Option<String>=db.query_row("SELECT document FROM catalog_current JOIN catalog_versions USING(kind,id,rev) WHERE kind=?1 AND id=?2",params![kind,key],|r|r.get(0)).optional().map_err(err)?;
    if let Some(doc) = previous {
        let old: Value = serde_json::from_str(&doc).map_err(err)?;
        if old["source"] != "oi" || old["instance"] != value["instance"] {
            return Err(format!("conflict: {kind} {key} belongs to another source"));
        }
        if old["revision"] == hash {
            return Ok(old);
        }
    }
    db.execute(
        "INSERT OR IGNORE INTO catalog_versions VALUES(?1,?2,?3,?4)",
        params![kind, key, hash, value.to_string()],
    )
    .map_err(err)?;
    db.execute(
        "INSERT OR REPLACE INTO catalog_current VALUES(?1,?2,?3)",
        params![kind, key, hash],
    )
    .map_err(err)?;
    Ok(value)
}

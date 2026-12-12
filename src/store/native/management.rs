//! Bound SDK actions use the same Store transaction and authorizations on every replica.
//! Authority comes only from the pinned OIS peer and local entry, never the action body.
use super::*;
use sha2::{Digest, Sha256};
use std::collections::BTreeSet;
mod sessions;
pub(crate) use sessions::session_doc;

pub(super) fn schema(action: &str, fixed: bool) -> anyhow::Result<Value> {
    let (required, optional, description) = match action {
        "list_agents" => ("", "query cursor limit", "List visible Agents"),
        "get_agent" => (
            "agent_id",
            "fields",
            "Read an Agent definition and revision",
        ),
        "create_agent" => (
            "name spec",
            "",
            "Create an Agent within delegated permissions",
        ),
        "update_agent" => (
            "agent_id patch expected_revision",
            "",
            "Change another Agent's allowed fields at the observed revision",
        ),
        "delete_agent" => (
            "agent_id expected_revision",
            "",
            "Delete another Agent at the observed revision",
        ),
        "list_agent_revisions" => ("agent_id", "cursor limit", "List visible Agent revisions"),
        "restore_agent" => (
            "agent_id revision expected_revision",
            "",
            "Restore another Agent under current permissions",
        ),
        "preview_agent" => (
            "agent_id",
            "patch",
            "Preview an Agent without committing changes",
        ),
        "call_agent" if fixed => (
            "content",
            "occasion_key",
            "Deliver to the bound Agent, which selects the Session",
        ),
        "call_agent" => (
            "agent_id content",
            "occasion_key",
            "Deliver to an authorized Agent, which selects the Session",
        ),
        "list_sessions" => (
            "agent_id",
            "cursor limit",
            "List Sessions of the target Agent",
        ),
        "get_session" => ("session_id", "", "Read a Session and revision"),
        "create_session" => (
            "agent_id",
            "title workspaces services",
            "Open a Session, inheriting defaults only for omitted selections",
        ),
        "update_session" => (
            "session_id patch expected_revision",
            "",
            "Update title, workspaces or services at the observed revision",
        ),
        "send_message" => ("session_id content", "", "Deliver to an existing Session"),
        "list_runs" => ("", "session_id agent_id status cursor", "List visible Runs"),
        "get_run" => ("run_id", "", "Read Run status and authorized result"),
        "control_run" => (
            "run_id action",
            "input",
            "Stop a Run or continue its Session from the latest Run",
        ),
        "list_events" => (
            "",
            "agent_id session_id run_id cursor limit",
            "List visible event records",
        ),
        "list_tools" => ("", "query toolset cursor", "List registered tools"),
        "list_toolsets" => ("", "query cursor", "List registered toolsets"),
        "list_workspaces" => (
            "",
            "agent_id query",
            "List workspaces known to this deployment",
        ),
        "list_services" => (
            "",
            "agent_id query",
            "List services known to this deployment",
        ),
        "list_models" => ("", "query", "List available models"),
        "list_plugins" => ("", "query", "List authorized plugin instances"),
        "get_plugin" => ("instance_id", "", "Read plugin instance details"),
        "install_plugin" => (
            "package version source",
            "",
            "Install an authorized plugin from a trusted source",
        ),
        "update_plugin" => (
            "instance_id patch expected_revision",
            "",
            "Update or enable an authorized plugin instance",
        ),
        "refresh_catalog" => (
            "",
            "instance_id",
            "Schedule discovery of authorized OI instances, leaving active Runs unchanged",
        ),
        _ => anyhow::bail!("unsupported management action"),
    };
    let mut props = json!({});
    for key in required
        .split_whitespace()
        .chain(optional.split_whitespace())
    {
        props[key] = match key {
            "spec" | "patch" => json!({"type":"object"}),
            "fields" | "services" => {
                json!({"type":"array","items":{"type":"string","minLength":1},"uniqueItems":true})
            }
            "workspaces" => json!({"type":"array","items":{"type":"object"},"uniqueItems":true}),
            "limit" => json!({"type":"integer","minimum":1,"maximum":100}),
            "action" => json!({"type":"string","enum":["stop","continue"]}),
            "source" => json!({"type":["string","object"]}),
            "occasion_key" => json!({
                "oneOf":[
                    {"type":"string","maxLength":512},
                    {"type":"array","minItems":1,"maxItems":32,
                     "items":{"type":"string","minLength":1,"maxLength":512}}
                ]
            }),
            "title" | "query" | "input" => json!({"type":"string"}),
            _ => json!({"type":"string","minLength":1}),
        };
    }
    Ok(
        json!({"type":"object","description":description,"additionalProperties":false,
        "properties":props,"required":required.split_whitespace().collect::<Vec<_>>()}),
    )
}

fn contains(entry: &Value, kind: &str, id: &str) -> bool {
    entry[kind]
        .as_array()
        .is_some_and(|items| items.iter().any(|v| v == id))
}
fn invalid(msg: &str) -> StoreError {
    StoreError::Invalid(msg.into())
}
fn from_catalog(reason: String) -> StoreError {
    if reason.starts_with("conflict:") {
        StoreError::Conflict("revision changed".into())
    } else if reason.starts_with("invalid:") {
        invalid("invalid configuration")
    } else {
        StoreError::NotFound
    }
}

fn actor<'a>(c: &Connection, entry: &Value, p: &'a Value) -> Result<Option<&'a str>> {
    let Some(caller) = p.get("caller") else {
        if entry["service_principal"] == true
            && p.get("caller_peer").is_none()
            && entry.get("caller_peer").is_none()
            && entry.get("caller_agents").is_none()
        {
            return Ok(None);
        }
        return Err(StoreError::NotFound);
    };
    let aid = field(caller, "agent_id").map_err(|_| StoreError::NotFound)?;
    let deployment = field(caller, "deployment").map_err(|_| StoreError::NotFound)?;
    if entry["service_principal"] == true
        || field(entry, "caller_peer").map_err(|_| StoreError::NotFound)? != p["caller_peer"]
        || caller["owner"] != entry["owner"]
        || !contains(entry, "caller_agents", aid)
    {
        return Err(StoreError::NotFound);
    }
    let local = c
        .query_row(
            "SELECT value FROM instance_settings WHERE name='instance_id'",
            [],
            |r| r.get::<_, String>(0),
        )
        .optional()?;
    let expected = entry["caller_deployment"].as_str().or(local.as_deref());
    if expected != Some(deployment) {
        return Err(StoreError::NotFound);
    }
    if local.as_deref() != Some(deployment) {
        return Ok(None);
    }
    // An old Run cannot keep acting as a removed or reassigned Agent.
    let present: bool = c.query_row(
        "SELECT EXISTS(SELECT 1 FROM catalog_current a JOIN catalog_versions v USING(kind,id,rev)
         WHERE a.kind='agent' AND a.id=? AND v.document->>'owner'=?)",
        params![aid, field(entry, "owner")?],
        |row| row.get(0),
    )?;
    if !present {
        return Err(StoreError::NotFound);
    }
    Ok(Some(aid))
}

fn scope(realm: &str, from: &str, to: &str, entry: &Value, caller: &Value) -> String {
    json!([
        realm,
        from,
        to,
        entry["principal"],
        entry["service"],
        entry["caller_peer"],
        caller
    ])
    .to_string()
}
fn add_created(c: &Connection, entry: &mut Value, scope: &str) -> Result<()> {
    if entry["allow_created_agents"] != true {
        return Ok(());
    }
    let owner = field(entry, "owner")?.to_owned();
    let mut ids = entry["agents"].as_array().cloned().unwrap_or_default();
    for row in c
        .prepare("SELECT agent FROM oi_management_grants WHERE owner=? AND scope=?")?
        .query_map(params![owner, scope], |row| row.get::<_, String>(0))?
    {
        ids.push(row?.into());
    }
    entry["agents"] = ids.into();
    Ok(())
}

impl Store {
    pub(crate) fn can_manage(
        &self,
        owner: &str,
        actor: &str,
        action: &str,
        target: Option<&str>,
        field: Option<&str>,
        tool: &Value,
    ) -> bool {
        let b = &tool["binding"];
        if b["source"]["app"] != "remote-agent"
            || b["source"]["action"] != action
            || tool["source"] != "oi"
            || b.get("routing_key") != Some(&Value::Null)
        {
            return false;
        }
        let Some(source) = self
            .catalog
            .as_ref()
            .and_then(|catalog| catalog.native_config(tool).ok().flatten())
        else {
            return false;
        };
        let Ok(peers) = configured() else {
            return false;
        };
        let Ok(deployment) = self.instance_id() else {
            return false;
        };
        peers
            .values()
            .filter(|p| p.realm == source.realm && p.endpoint == source.endpoint)
            .flat_map(|p| p.entries.iter().map(move |entry| (p, entry)))
            .any(|(p, entry)| {
                entry["service"] == b["service"]
                    && entry["action"] == b["member"]
                    && entry["expected_source"] == b["source"]
                    && entry["owner"] == owner
                    && entry["caller_peer"] == source.peer
                    && entry["caller_deployment"]
                        .as_str()
                        .is_none_or(|d| d == deployment)
                    && contains(entry, "caller_agents", actor)
                    && field.is_none_or(|f| contains(entry, "fields", f))
                    && target.is_none_or(|t| match action {
                        "get_plugin" | "update_plugin" | "refresh_catalog" => {
                            contains(entry, "plugins", t)
                        }
                        "install_plugin" => contains(entry, "packages", t),
                        "call_agent" if entry["agent_id"].is_string() => entry["agent_id"] == t,
                        "update_agent" | "restore_agent" | "delete_agent" if t == actor => false,
                        _ if contains(entry, "agents", t) => true,
                        _ if entry["allow_created_agents"] == true => {
                            let caller =
                                json!({"deployment":deployment,"owner":owner,"agent_id":actor});
                            let key = scope(&p.realm, &p.endpoint, &p.peer, entry, &caller);
                            self.read(|c| {
                                let granted = c.query_row(
                                    "SELECT EXISTS(SELECT 1 FROM oi_management_grants
                                     WHERE owner=? AND scope=? AND agent=?)",
                                    params![owner, key, t],
                                    |r| r.get::<_, bool>(0),
                                )?;
                                Ok(granted)
                            })
                            .unwrap_or(false)
                        }
                        _ => false,
                    })
            })
    }

    pub(super) fn receive_action(
        &self,
        c: &Connection,
        e: &Envelope,
        entry: &Value,
        max_rounds: Option<u64>,
    ) -> Result<Value> {
        let p = &e["payload"];
        let args = &p["arguments"];
        let action = field(&entry["expected_source"], "action")?;
        let owner = field(entry, "owner")?;
        let fixed = entry["agent_id"].is_string();
        let catalog = self.catalog.as_ref();
        if entry["expected_source"]["app"] == "ra-home" {
            // File maintenance is an explicit non-Agent route. Agent operations
            // cannot fall through to a separate script identity.
            if p.get("caller").is_some()
                || entry.get("caller_agents").is_some()
                || entry.get("caller_peer").is_some()
            {
                return Err(StoreError::NotFound);
            }
            return catalog
                .ok_or(StoreError::NotFound)?
                .home_action(c, entry, args)
                .map_err(from_catalog);
        }
        if entry["expected_source"]["app"] != "remote-agent" {
            return Err(StoreError::NotFound);
        }
        let actor = actor(c, entry, p)?;
        let sch = schema(action, fixed).map_err(|_| StoreError::NotFound)?;
        if !jsonschema::validator_for(&sch)
            .map_err(map_err)?
            .is_valid(args)
        {
            return Err(invalid("invalid action arguments"));
        }
        let scope = scope(
            e.field("realm"),
            e.field("from"),
            e.field("to"),
            entry,
            &p["caller"],
        );
        let published_grant = entry;
        let mut entry = entry.clone();
        add_created(c, &mut entry, &scope)?;
        let decision = p["decision_id"]
            .as_str()
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| e.field("request_id"));
        let key = json!([scope, decision]).to_string();
        let mutation = matches!(
            action,
            "call_agent"
                | "create_agent"
                | "update_agent"
                | "restore_agent"
                | "delete_agent"
                | "create_session"
                | "update_session"
                | "send_message"
                | "control_run"
                | "install_plugin"
                | "update_plugin"
                | "refresh_catalog"
        );
        let digest = json!(format!(
            "{:x}",
            Sha256::digest(json!([published_grant, args]).to_string())
        ));
        if mutation && let Some(result) = replay(c, owner, "oi.manage", Some(&key), &digest)? {
            return Ok(serde_json::from_str(&result)?);
        }
        if matches!(action, "update_agent" | "delete_agent" | "restore_agent")
            && actor == args["agent_id"].as_str()
        {
            return Err(StoreError::NotFound);
        }
        let result = match action {
            "call_agent" => {
                field(p, "decision_id")?;
                if !fixed {
                    if !contains(&entry, "agents", field(args, "agent_id")?) {
                        return Err(StoreError::NotFound);
                    }
                    entry["agent_id"] = args["agent_id"].clone();
                }
                let delivery = self.deliver_invocation(c, e, &entry, max_rounds)?;
                json!({"delivery_id":delivery["id"]})
            }
            "create_session" | "get_session" | "list_sessions" | "update_session"
            | "send_message" | "list_runs" | "get_run" | "control_run" | "list_events" => {
                self.manage_session(c, &entry, action, args, &key, max_rounds)?
            }
            "refresh_catalog" => queue_refresh(c, &entry, args)?,
            _ => catalog
                .ok_or(StoreError::NotFound)?
                .remote_action(c, &entry, action, args, actor, e.field("request_id"))
                .map_err(from_catalog)?,
        };
        match action {
            "create_agent" if entry["allow_created_agents"] == true => {
                c.execute(
                    "INSERT INTO oi_management_grants(owner,scope,agent) VALUES(?,?,?)
                     ON CONFLICT DO NOTHING",
                    params![owner, scope, field(&result, "id")?],
                )?;
            }
            "delete_agent" => {
                c.execute(
                    "DELETE FROM oi_management_grants WHERE owner=? AND agent=?",
                    params![owner, field(args, "agent_id")?],
                )?;
            }
            _ => {}
        }
        if mutation {
            remember(
                c,
                owner,
                "oi.manage",
                Some(&key),
                &digest,
                &result.to_string(),
            )?;
        }
        Ok(result)
    }
}

// Queue the refresh in the same transaction as the SDK receipt. Discovery
// contacts OIS only after commit; the token fences overlapping deployments.
fn queue_refresh(c: &Connection, entry: &Value, args: &Value) -> Result<Value> {
    let mut targets = BTreeSet::new();
    for id in entry["plugins"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
    {
        if args["instance_id"]
            .as_str()
            .is_some_and(|requested| requested != id)
        {
            continue;
        }
        let doc: Option<String> = c.query_row(
            "SELECT v.document FROM catalog_current a JOIN catalog_versions v USING(kind,id,rev)
             WHERE a.kind='plugin' AND a.id=?",
            [id], |row| row.get(0),
        ).optional()?;
        let Some(doc) = doc else { continue };
        let plugin: Value = serde_json::from_str(&doc)?;
        if plugin["package"] != "internal-tools" || plugin["enabled"] != true {
            continue;
        }
        c.execute(
            "INSERT INTO oi_refresh_tasks(instance,token,ready_at) VALUES(?,?,0)
            ON CONFLICT(instance) DO UPDATE SET token=excluded.token,ready_at=0",
            params![id, Uuid::new_v4().to_string()],
        )?;
        targets.insert(id);
    }
    if targets.is_empty() {
        return Err(StoreError::NotFound);
    }
    Ok(json!({"accepted":true,"instances":targets}))
}
pub(super) fn start_refresh(app: App) {
    tokio::spawn(async move {
        loop {
            let pending = app.db.read(|c| {
                let row = c
                    .query_row(
                        "SELECT instance,token FROM oi_refresh_tasks
                     WHERE ready_at<=? ORDER BY ready_at,instance LIMIT 1",
                        [now(c)?],
                        |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)),
                    )
                    .optional()?;
                Ok(row)
            });
            if let Ok(Some((instance, token))) = pending {
                let leased = app.db.tx(|c| {
                    let at = now(c)?;
                    let affected = c.execute(
                        "UPDATE oi_refresh_tasks SET ready_at=?
                         WHERE instance=? AND token=? AND ready_at<=?",
                        params![at + 120, instance, token, at],
                    )?;
                    Ok(affected == 1)
                });
                if matches!(leased, Ok(true)) {
                    let _ = app.catalog.refresh_oi(&instance).await;
                    let _ = app.db.tx(|c| {
                        Ok(c.execute(
                            "DELETE FROM oi_refresh_tasks WHERE instance=? AND token=?",
                            params![instance, token],
                        )?)
                    });
                    continue;
                }
            }
            tokio::time::sleep(Duration::from_secs(1)).await;
        }
    });
}

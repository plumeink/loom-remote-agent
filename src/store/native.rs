//! Core is the durable transport. All Agent, Session and ToolCall semantics stay here.
use super::*;
mod control;
mod delegation;
mod management;
pub(crate) use management::session_doc;
#[cfg(test)]
mod tests;
use crate::App;
use anyhow::{Context, ensure};
use loom_core::{
    journal::{Journal, Progress},
    wire::{Envelope, Peer},
};
use loom_oic_sdk::{
    Publication,
    native::{Client, Host},
};
use serde::Deserialize;
use std::collections::BTreeMap;

#[derive(Clone, Deserialize, PartialEq)]
pub(crate) struct Endpoint {
    realm: String,
    endpoint: String,
    peer: String,
    #[serde(default)]
    redis_url: String,
    #[serde(default)]
    key: String,
    #[serde(default)]
    redis_url_env: String,
    #[serde(default)]
    key_env: String,
    #[serde(default)]
    consumer_token_env: String,
    #[serde(default)]
    origin: String,
    #[serde(default)]
    entries: Vec<Value>,
    #[serde(default)]
    exports: Vec<Value>,
    #[serde(default)]
    executor: Value,
    #[serde(default)]
    share_with_executor: Vec<String>,
    #[serde(default)]
    approval_services: Vec<String>,
}
fn secret(literal: &str, name: &str) -> anyhow::Result<String> {
    let value = if !name.is_empty() {
        std::env::var(name).context("missing peer secret")?
    } else {
        literal.into()
    };
    ensure!(!value.is_empty(), "missing peer credential");
    Ok(value)
}
impl Endpoint {
    fn manifest(&self) -> anyhow::Result<Option<Value>> {
        if self.entries.is_empty() && self.exports.is_empty() {
            return Ok(None);
        }
        let mut members: BTreeMap<String, BTreeMap<String, Value>> = BTreeMap::new();
        let mut channel = None;
        for entry in &self.entries {
            let item: Publication = serde_json::from_value(entry.clone())?;
            let source = item.expected_source;
            ensure!(
                entry["principal"].as_str().is_some_and(|p| !p.is_empty())
                    && entry["owner"].is_string(),
                "missing SDK entry identity"
            );
            ensure!(
                channel.get_or_insert(source.channel.clone()) == &source.channel,
                "SDK channel mismatch"
            );
            let schema = match (source.app.as_str(), source.action.as_str()) {
                ("ra-home", "list_directory" | "read_file") => {
                    json!({"required":["path"],"properties":{"path":{"type":"string"}}})
                }
                ("ra-home", "write_file") => {
                    json!({"required":["path","expected_revision","content"],"properties":{"path":{"type":"string"},"content":{"type":"string"},"expected_revision":{"type":"string"}}})
                }
                ("remote-agent", action) => {
                    management::schema(action, entry["agent_id"].is_string())?
                }
                _ => anyhow::bail!("unsupported SDK entry"),
            };
            let mut schema = schema;
            schema["type"] = "object".into();
            schema["additionalProperties"] = false.into();
            let descriptor = json!({"name":source.action,"ready":true,"input_schema":schema});
            if let Some(old) = members
                .entry(source.app)
                .or_default()
                .insert(source.action, descriptor.clone())
            {
                ensure!(old == descriptor, "ambiguous SDK action parameters");
            }
        }
        let mut events = BTreeMap::new();
        for export in &self.exports {
            let host = export["channel"].as_str().context("missing channel")?;
            ensure!(
                channel.get_or_insert(host.to_owned()) == host,
                "SDK channel mismatch"
            );
            ensure!(
                export["event"] == "run_completed"
                    && export["owner"].is_string()
                    && export["agent_id"].is_string(),
                "invalid event projection"
            );
            let app = export["app"].as_str().context("missing app")?.to_owned();
            members.entry(app.clone()).or_default();
            events.insert(app,json!([{"name":"run_completed","schema":{"type":"object","required":["status"],"properties":{"status":{"type":"string"}},"additionalProperties":false}}]));
        }
        let apps=members.into_iter().map(|(app,m)|json!({"app":app,"ready":true,"actions":m.into_values().collect::<Vec<_>>(),"events":events.get(&app).cloned().unwrap_or_else(||json!([])) })).collect::<Vec<_>>();
        loom_oic_sdk::registration(&channel.unwrap_or_default(), json!(apps)).map(Some)
    }
    fn wire(&self) -> anyhow::Result<Peer> {
        Peer::new(
            &self.realm,
            &self.peer,
            &self.endpoint,
            secret(&self.key, &self.key_env)?.as_bytes(),
        )
    }
    fn link(&self) -> anyhow::Result<Client> {
        Client::new(&secret(&self.redis_url, &self.redis_url_env)?, self.wire()?)
    }
    #[cfg(test)]
    fn command(&self, request: &str, body: Value) -> anyhow::Result<Envelope> {
        self.bound_command(request, body, None)
    }
    fn bound_command(
        &self,
        request: &str,
        body: Value,
        route: Option<&Value>,
    ) -> anyhow::Result<Envelope> {
        loom_oic_sdk::native::invoke(&self.wire()?, request, body, route)
    }
    fn existing(
        &self,
        c: &Connection,
        j: &Journal,
        id: &str,
    ) -> anyhow::Result<Option<(Envelope, Option<Envelope>)>> {
        j.lookup(c, &self.realm, &self.peer, &self.endpoint, "", id)
    }
}
fn configured() -> anyhow::Result<BTreeMap<String, Endpoint>> {
    let value = std::env::var("LOOM_OI_PEERS").unwrap_or_else(|_| "{}".into());
    serde_json::from_str(&value).context("invalid LOOM_OI_PEERS")
}
pub(crate) fn static_token(
    instance: &str,
    origin: &str,
) -> std::result::Result<Option<String>, String> {
    let Some(endpoint) = configured().map_err(|e| e.to_string())?.remove(instance) else {
        return Ok(None);
    };
    if endpoint.consumer_token_env.is_empty() {
        return Ok(None);
    }
    if endpoint.origin.trim_end_matches('/') != origin {
        return Err("conflict: unexpected OIS origin".into());
    }
    secret("", &endpoint.consumer_token_env)
        .map(Some)
        .map_err(|e| e.to_string())
}
/// Aliases are provisioned client identities, never OIS discovery identities.
/// Do not accept a dynamic link or substitute a default credential here.
pub(crate) fn service_peer(
    instance: &str,
    alias: &str,
    origin: &str,
) -> std::result::Result<(Endpoint, String), String> {
    let mut peers = configured().map_err(|e| e.to_string())?;
    let ep = peers.remove(alias).ok_or("missing OIS service peer")?;
    if ep.origin.trim_end_matches('/') != origin
        || alias == instance
        || ep.consumer_token_env.is_empty()
    {
        return Err("invalid OIS service credential binding".into());
    }
    if let Some(default) = peers.get(instance)
        && (ep.realm != default.realm
            || ep.endpoint != default.endpoint
            || (!default.origin.is_empty() && default.origin.trim_end_matches('/') != origin))
    {
        return Err("conflict: service peer belongs to another OIS".into());
    }
    if peers
        .values()
        .any(|p| p.realm == ep.realm && p.endpoint == ep.endpoint && p.peer == ep.peer)
    {
        return Err("conflict: service peer must have a distinct Core identity".into());
    }
    ep.link()
        .map_err(|_| "invalid OIS service peer transport")?;
    let token = secret("", &ep.consumer_token_env).map_err(|_| "missing OIS service credential")?;
    Ok((ep, token))
}
fn map_err(e: impl fmt::Display) -> StoreError {
    StoreError::Storage(e.to_string())
}
fn configs(c: &Connection) -> Result<BTreeMap<String, Endpoint>> {
    let mut peers = configured().map_err(map_err)?;
    for item in c
        .prepare("SELECT instance,config FROM oi_core_links")?
        .query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)))?
    {
        let (id, raw) = item?;
        if let std::collections::btree_map::Entry::Vacant(slot) = peers.entry(id) {
            slot.insert(serde_json::from_str(&raw)?);
        }
    }
    Ok(peers)
}
pub(crate) fn prepare_binding(
    data: Value,
    services: &[Value],
) -> std::result::Result<Value, String> {
    // Never accept env references or inbound grants through remote discovery.
    let mut safe = json!({"realm":data["realm"],"endpoint":data["endpoint"],"peer":data["peer"],"key":data["key"],"redis_url":data["redis_url"]});
    if let Ok(exec) = serde_json::from_value::<Publication>(data["executor"].clone())
        && exec.expected_source.app == "code-mode"
        && exec.expected_source.action == "execute"
        && services.iter().any(|s| {
            s["id"] == exec.service
                && s["ready"] == true
                && s["actions"].as_array().is_some_and(|members| {
                    members.iter().any(|m| {
                        m["name"] == exec.action
                            && m["ready"] != false
                            && m["source"] == data["executor"]["expected_source"]
                    })
                })
        })
    {
        // Only the identity in the approved catalog can be selected. No remote
        // configuration of trust lists, principals or response sharing.
        safe["executor"] = serde_json::to_value(exec).map_err(|e| e.to_string())?;
    }
    let peer: Endpoint =
        serde_json::from_value(safe.clone()).map_err(|_| "invalid core bootstrap")?;
    peer.link().map_err(|_| "invalid core endpoint")?;
    Ok(safe)
}

// Called inside the same transaction as the catalog revision. A link is
// retained to settle prior work, but is not itself a grant for new programs.
pub(crate) fn bind(
    c: &Connection,
    plugin: &Value,
    settings: &Value,
    binding: Option<Value>,
    sets: &[Value],
) -> std::result::Result<(), String> {
    let key = field(plugin, "id").map_err(|e| e.to_string())?;
    c.execute("DELETE FROM oi_executor_grants WHERE plugin=?", [key])
        .map_err(|e| e.to_string())?;
    let Some(safe) = binding else { return Ok(()) };
    let instance = field(settings, "ois_instance_id").map_err(|e| e.to_string())?;
    if configured()
        .map_err(|e| e.to_string())?
        .contains_key(instance)
    {
        // A statically provisioned peer must not silently gain a second,
        // unrestricted executor grant when removed from LOOM_OI_PEERS.
        return Ok(());
    }
    c.execute("INSERT INTO oi_core_links(instance,config) VALUES(?,?) ON CONFLICT(instance) DO UPDATE SET config=excluded.config",params![instance,safe.to_string()]).map_err(|e|e.to_string())?;
    c.execute(
        "DELETE FROM oi_executor_grants WHERE instance=?",
        [instance],
    )
    .map_err(|e| e.to_string())?;
    if safe["executor"].is_object()
        && sets
            .iter()
            .any(|s| s["ready"] == true && s["service"] == safe["executor"]["service"])
    {
        c.execute("INSERT INTO oi_executor_grants(plugin,instance,plugin_rev,settings_rev) VALUES(?,?,?,?)",
            params![key,instance,field(plugin,"revision").map_err(|e|e.to_string())?,field(settings,"revision").map_err(|e|e.to_string())?])
            .map_err(|e|e.to_string())?;
    }
    Ok(())
}
impl Store {
    pub(super) fn publish_completion(&self, c: &Connection, run: &Value, id: &str) -> Result<()> {
        for ep in configured().map_err(map_err)?.values() {
            for item in &ep.exports {
                if run["owner"] != item["owner"]
                    || run["agent_id"] != item["agent_id"]
                    || item["event"] != "run_completed"
                {
                    continue;
                }
                let projection = json!({"channel_id":item["channel"],"app":item["app"],"event":"run_completed","payload":{"status":"completed"}});
                let envelope =
                    loom_oic_sdk::native::publish(&ep.wire().map_err(map_err)?, id, projection)
                        .map_err(map_err)?;
                self.journal.enqueue(c, &envelope).map_err(map_err)?;
            }
        }
        Ok(())
    }

    fn deliver_invocation(
        &self,
        c: &Connection,
        e: &Envelope,
        entry: &Value,
        max_rounds: Option<u64>,
    ) -> Result<Value> {
        let p = &e["payload"];
        let args = &p["arguments"];
        let owner = field(entry, "owner")?;
        let agent = field(entry, "agent_id")?;
        // Keep a tuple distinct from a string containing the same JSON.
        // The input schema validates each segment before it reaches storage.
        let occasion = args.get("occasion_key").cloned().unwrap_or(json!(""));
        if occasion
            .as_str()
            .map_or_else(|| occasion.to_string().len(), str::len)
            > 512
        {
            return Err(StoreError::Invalid("invalid occasion".into()));
        }
        // Private session selection never crosses a peer, principal or entry binding.
        let mut scope = json!([
            e["realm"],
            e["from"],
            p["principal"],
            entry["service"],
            entry["action"],
            entry["expected_source"],
            agent
        ]);
        if let Some(caller) = p.get("caller") {
            scope
                .as_array_mut()
                .unwrap()
                .push(json!([p["caller_peer"], caller]));
        }
        let key = json!([scope, p["decision_id"]]).to_string();
        let event = json!({"type":"oi.invocation","source":e["from"],"content":args["content"],"occasion_key":occasion,"principal":p["principal"],"source_ref":p["source_ref"]});
        if let Some(did) = replay(c, owner, "oi.invocation", Some(&key), &event)? {
            return load(c, owner, "delivery", &did);
        }
        let doc = create_event(c, owner, event.clone())?;
        let route = json!([scope, occasion]).to_string();
        let sid = c
            .query_row(
                "SELECT sid FROM oi_occasions WHERE owner=? AND scope=?",
                [owner, &route],
                |r| r.get::<_, String>(0),
            )
            .optional()?;
        let mut target = json!({"agent_id":agent});
        if let Some(sid) = sid {
            target["session_id"] = sid.into();
        }
        let result = self.deliver_oi_message(c, &doc, target, &key, max_rounds)?;
        c.execute(
            "INSERT INTO oi_occasions(owner,scope,sid) VALUES(?,?,?) ON CONFLICT DO NOTHING",
            [owner, &route, field(&result, "session_id")?],
        )?;
        remember(
            c,
            owner,
            "oi.invocation",
            Some(&key),
            &event,
            field(&result, "id")?,
        )?;
        Ok(result)
    }

    // Both an occasion resolved by call_agent and an explicit send_message
    // follow the same in-flight Run policy under the admission transaction.
    fn deliver_oi_message(
        &self,
        c: &Connection,
        event: &Value,
        target: Value,
        key: &str,
        max_rounds: Option<u64>,
    ) -> Result<Value> {
        let owner = field(event, "owner")?;
        let mut request = json!({
            "action":"start_run", "target":target,
            "agent_snapshot":{"_max_rounds":max_rounds}
        });
        if let Some(sid) = target["session_id"].as_str() {
            let active = c.query_row(
                "SELECT id FROM objects WHERE kind='run' AND owner=? AND parent=?
                 AND json_extract(doc,'$.status') NOT IN ('completed','failed','cancelled','waiting_delivery')
                 ORDER BY seq DESC LIMIT 1",
                [owner,sid], |r| r.get::<_,String>(0),
            ).optional()?;
            if let Some(rid) = active {
                request["action"] = "add_input".into();
                request["run_id"] = rid.into();
            }
        }
        delivery::deliver_in(
            self.catalog.as_ref(),
            c,
            owner,
            field(event, "id")?,
            request,
            Some(key),
        )
    }

    pub(crate) fn submit_native(
        &self,
        w: &Work,
        cid: &str,
        endpoint: &Endpoint,
        mut tracking: Value,
        mut body: Value,
    ) -> Result<()> {
        // Bind the trusted calling Agent outside the model's arguments. This
        // includes Code Mode children, which always return to RA for dispatch.
        if matches!(
            body["expected_source"]["app"].as_str(),
            Some("remote-agent" | "ra-home")
        ) && tracking["binding"].get("routing_key") == Some(&Value::Null)
        {
            body["caller"] = json!({"deployment":self.instance_id()?,"owner":field(&w.run,"owner")?,"agent_id":field(&w.run,"agent_id")?});
        }
        let e = endpoint
            .bound_command(cid, body, tracking["binding"].get("routing_key"))
            .map_err(map_err)?;
        tracking["transport"] = "core".into();
        tracking["request_id"] = cid.into();
        self.tx(|c| {
            // A retry must reuse the original message ID and absolute deadline.
            // Do not extend a timed-out command or enqueue a second write.
            let original = endpoint.existing(c, &self.journal, cid).map_err(map_err)?;
            if let Some((old, _)) = &original
                && (old["payload"] != e["payload"]
                    || old["routing_key"] != e["routing_key"]
                    || old["type"] != e["type"])
            {
                return Err(StoreError::Conflict("changed OI command".into()));
            }
            tracking["message_id"] =
                original.as_ref().map_or(&e, |(old, _)| old)["message_id"].clone();
            let call = Self::begin_external_in(c, w, cid, tracking)?;
            if (call["_first_dispatch"] == true) == original.is_some() {
                return Err(StoreError::Conflict("inconsistent OI reservation".into()));
            }
            if call["_first_dispatch"] == true {
                if let Some(id) = call["external_dispatch"]["executor"].as_str() {
                    let active =
                        Self::executor_in(c, field(&w.run, "owner")?, field(&w.run, "agent_id")?)?;
                    if !active.is_some_and(|(key, current)| key == id && current == *endpoint) {
                        return Err(StoreError::Conflict(
                            "Code Mode executor authorization changed".into(),
                        ));
                    }
                }
                c.execute(
                    "INSERT INTO oi_active(request_id,run_id,peer,next_check) VALUES(?,?,?,?)",
                    params![
                        cid,
                        field(&w.run, "id")?,
                        endpoint.wire().map_err(map_err)?.stream(true),
                        now(c)? + 95
                    ],
                )?;
                self.journal.register(c, &e, "").map_err(map_err)?;
                self.journal.enqueue(c, &e).map_err(map_err)?;
            }
            Ok(())
        })
    }
    // Do not perform OIS I/O under a database lock. A positive result here
    // is only discovery evidence. accept_receipt authenticates and commits the
    // precise request once, then checks the current Agent and Session grants.
    async fn check_publication(&self, app: &App, config: &Endpoint, e: &Envelope) -> Result<bool> {
        if e["kind"] != "receipt"
            || e["type"] != "oi.invoke"
            || e["status"] != "succeeded"
            || e["payload"]["result"]["installed"] != true
        {
            return Ok(false);
        }
        let cid = e.field("request_id");
        let call = self.read(|c| {
            let Some((request, prior)) = config.existing(c, &self.journal, cid).map_err(map_err)?
            else {
                return Ok(None);
            };
            if prior.is_some_and(|p| p.final_status())
                || request["payload"]["expected_source"]["app"] != "oic"
                || request["payload"]["action"] != "install_app"
            {
                return Ok(None);
            }
            let owner: Option<String> = c
                .query_row(
                    "SELECT owner FROM objects WHERE kind='tool_call' AND id=?",
                    [cid],
                    |r| r.get(0),
                )
                .optional()?;
            let Some(owner) = owner else { return Ok(None) };
            let call = load(c, &owner, "tool_call", cid)?;
            if super::delivery::terminal(&call["status"])
                || call["external_dispatch"]["transport"] != "core"
                || call["external_dispatch"]["message_id"] != request["message_id"]
            {
                return Ok(None);
            }
            Ok(Some(call))
        })?;
        let Some(call) = call else { return Ok(false) };
        let Some(tool) = install_tool(&call) else {
            return Ok(false);
        };
        let verify = crate::engine::install::verify(
            app,
            tool,
            &call["install_review"],
            &e["payload"]["result"],
        );
        Ok(tokio::time::timeout(Duration::from_secs(12), verify)
            .await
            .unwrap_or(false))
    }
    fn accept_receipt(
        &self,
        app: &App,
        c: &Connection,
        e: &Envelope,
        verified: bool,
    ) -> Result<()> {
        let j = &self.journal;
        match j.receipt(c, e, "").map_err(map_err)? {
            Progress::Stale | Progress::Duplicate => return Ok(()),
            Progress::Conflict | Progress::Orphan => {
                return j
                    .quarantine(c, &e.key(), "unmatched receipt")
                    .map_err(map_err);
            }
            Progress::Updated => {}
        }
        if e["type"] != "oi.invoke" {
            return Ok(());
        }
        let cid = e.field("request_id");
        let owner: Option<String> = c
            .query_row(
                "SELECT owner FROM objects WHERE kind='tool_call' AND id=?",
                [cid],
                |r| r.get(0),
            )
            .optional()?;
        let Some(owner) = owner else { return Ok(()) };
        let call = load(c, &owner, "tool_call", cid)?;
        if call["external_dispatch"]["transport"] != "core"
            || call["external_dispatch"]["request_id"] != cid
        {
            return j
                .quarantine(c, &e.key(), "wrong request binding")
                .map_err(map_err);
        }
        if e.final_status() {
            c.execute("DELETE FROM oi_active WHERE request_id=?", [cid])?;
        }
        let mut patch = json!({});
        let mut body =
            json!({"status":e["status"],"oi_call_id":e["payload"]["call_id"],"seq":e["seq"]});
        if call["tool_id"] == "code_exec" && e["payload"].get("local_calls").is_some() {
            self.record_local_children(c, &owner, &call, e)?;
        }
        if call["tool_id"] == "code_exec"
            && e["status"] == "succeeded"
            && e["payload"].get("result").is_some()
        {
            body["result"] = crate::engine::store_parts(app, &call, e["payload"]["result"].clone())
                .map_err(map_err)?;
            body["status"] = "completed".into();
        } else if e.final_status() {
            let ok = e["status"] == "succeeded";
            let code = if ok {
                reqwest::StatusCode::OK
            } else {
                reqwest::StatusCode::BAD_REQUEST
            };
            match crate::catalog::oi_http::receipt(code, e["payload"].clone()) {
                Ok(mut value) => {
                    if ok && let Some(tool) = install_tool(&call) {
                        if verified {
                            value["_meta"]["ra_install_ready"] = json!(true)
                        }
                        crate::engine::install::receipt(tool, &mut value, &mut patch);
                    }
                    body["status"] = if ok {
                        "completed"
                    } else if e["status"] == "cancelled" {
                        "cancelled"
                    } else {
                        "failed"
                    }
                    .into();
                    body["result"] =
                        crate::engine::store_parts(app, &call, value).map_err(map_err)?;
                    if !ok {
                        body["error"] = e["payload"]["error"].clone();
                    }
                }
                Err(_) => {
                    body["status"] = "unknown".into();
                    j.quarantine(c, &e.key(), "invalid result")
                        .map_err(map_err)?;
                }
            }
        }
        self.receive_tool_result_in(c, &owner, cid, body, &e.key(), Some(patch))?;
        Ok(())
    }
    fn inbound(
        &self,
        c: &Connection,
        config: &Endpoint,
        e: &Envelope,
        max_rounds: Option<u64>,
        retired: &mut Option<String>,
    ) -> Result<()> {
        let j = &self.journal;
        let payload = &e["payload"];
        let principal = payload["principal"].as_str().unwrap_or_default();
        let rid = e.field("request_id");
        let registered = j.register(c, e, principal).map_err(map_err)?;
        if !registered {
            if let Some((_, Some(reply))) = j
                .lookup(
                    c,
                    e.field("realm"),
                    e.field("from"),
                    e.field("to"),
                    principal,
                    rid,
                )
                .map_err(map_err)?
            {
                j.enqueue(c, &reply).map_err(map_err)?;
            }
            return Ok(());
        }
        let matches = config
            .entries
            .iter()
            .filter(|entry| {
                serde_json::from_value::<Publication>((*entry).clone())
                    .is_ok_and(|p| p.matches(payload))
                    && entry["principal"] == principal
                    && !principal.is_empty()
            })
            .collect::<Vec<_>>();
        let bound = matches.len() == 1
            && e["type"] == "oi.invoke"
            && e["schema_version"] == 1
            && e["routing_key"].is_null()
            && !e.expired();
        let (status, output) = if bound {
            c.execute_batch("SAVEPOINT sdk_action")?;
            match self.receive_action(c, e, matches[0], max_rounds) {
                Ok(value) => {
                    c.execute_batch("RELEASE sdk_action")?;
                    if matches[0]["expected_source"]["action"] == "delete_agent"
                        && value["deleted"] == true
                    {
                        *retired = value["id"].as_str().map(str::to_owned);
                    }
                    ("succeeded", loom_oic_sdk::result(rid, value))
                }
                Err(err @ StoreError::Storage(_)) => return Err(err),
                Err(err) => {
                    c.execute_batch("ROLLBACK TO sdk_action; RELEASE sdk_action")?;
                    let (code, message) = match err {
                        StoreError::Conflict(_) => (
                            "CONFLICT",
                            "resource changed or request key reused; reload before retrying",
                        ),
                        StoreError::Invalid(_) => (
                            "INVALID_ARGUMENT",
                            "invalid arguments or resource configuration",
                        ),
                        _ => ("ENTRY_DENIED", "entry unavailable or unauthorized"),
                    };
                    ("rejected", loom_oic_sdk::reject(rid, code, message))
                }
            }
        } else {
            (
                "rejected",
                loom_oic_sdk::reject(rid, "ENTRY_DENIED", "entry unavailable or unauthorized"),
            )
        };
        let reply = e.receipt(1, status, output).map_err(map_err)?;
        j.receipt(c, &reply, principal).map_err(map_err)?;
        j.enqueue(c, &reply).map_err(map_err)
    }
    async fn ingest(&self, app: &App, config: &Endpoint, e: &Envelope) -> Result<()> {
        let verified = self.check_publication(app, config, e).await?;
        let mut retired = None;
        self.tx(|c| {
            let first = self.journal.receive(c, e).map_err(map_err)?;
            match e.field("kind") {
                "command" if e["type"] == "oi.delegate" => self.admit_child(c, config, e),
                "command" => self.inbound(c, config, e, app.cfg.max_rounds, &mut retired),
                _ if !first => Ok(()),
                "receipt" => self.accept_receipt(app, c, e, verified),
                _ => self
                    .journal
                    .quarantine(c, &e.key(), "no matching subscription")
                    .map_err(map_err),
            }
        })?;
        if let Some(key) = retired
            && !crate::database::shared()
        {
            // Local cleanup is retried on reload if interrupted after commit.
            let _ = app.catalog.cleanup_retired_agent(&key);
        }
        Ok(())
    }
}
fn install_tool(call: &Value) -> Option<&Value> {
    if call["external_dispatch"]["binding"]["host_manager"] != true {
        return None;
    }
    call["directory"].as_array()?.iter().find(|t| {
        t["id"] == call["tool_id"] && t["revision"] == call["external_dispatch"]["binding_revision"]
    })
}
pub fn start(app: App) -> anyhow::Result<()> {
    let peers = app.db.read(configs)?;
    for cfg in peers.values() {
        cfg.link()?;
        cfg.manifest()?;
    }
    if peers.values().any(|p| {
        p.entries.iter().any(|entry| {
            entry["expected_source"]["app"] == "remote-agent"
                && entry["expected_source"]["action"] == "refresh_catalog"
        })
    }) {
        management::start_refresh(app.clone());
    }
    tokio::spawn(async move {
        let mut running: BTreeMap<String, (Endpoint, tokio::task::JoinHandle<()>)> =
            BTreeMap::new();
        loop {
            if let Ok(peers) = app.db.read(configs) {
                running.retain(|id, (conf, task)| {
                    if task.is_finished() || peers.get(id) != Some(conf) {
                        task.abort();
                        false
                    } else {
                        true
                    }
                });
                for (id, cfg) in peers {
                    running
                        .entry(id)
                        .or_insert_with(|| (cfg.clone(), tokio::spawn(pump(app.clone(), cfg))));
                }
            }
            tokio::time::sleep(Duration::from_secs(2)).await;
        }
    });
    Ok(())
}
struct Adapter<'a> {
    app: &'a App,
    config: &'a Endpoint,
}
impl Host for Adapter<'_> {
    fn queue_registration(&self, cmd: &Envelope) -> anyhow::Result<()> {
        let db = &self.app.db;
        db.tx(|c| {
            db.journal.register(c, cmd, "").map_err(map_err)?;
            db.journal.enqueue(c, cmd).map_err(map_err)
        })?;
        Ok(())
    }
    fn reconcile(&self, stream: &str) -> anyhow::Result<()> {
        Ok(self.app.db.reconcile_native(self.config, stream)?)
    }
    fn pending(&self, stream: &str, limit: i64) -> anyhow::Result<Vec<Envelope>> {
        let db = &self.app.db;
        Ok(db.read(|c| db.journal.pending(c, stream, limit).map_err(map_err))?)
    }
    fn sent(&self, e: &Envelope) -> anyhow::Result<()> {
        let db = &self.app.db;
        Ok(db.tx(|c| db.journal.sent(c, e).map_err(map_err))?)
    }
    async fn receive(&self, e: &Envelope) -> anyhow::Result<()> {
        match self.app.db.ingest(self.app, self.config, e).await {
            Ok(()) => Ok(()),
            Err(StoreError::Storage(reason))
                if !matches!(
                    reason.as_str(),
                    "conflicting message ID" | "conflicting request ID"
                ) =>
            {
                Err(anyhow::anyhow!(reason))
            }
            Err(_) => self.quarantine(&e.key(), "conflicting identity or invalid command"),
        }
    }
    fn quarantine(&self, id: &str, reason: &str) -> anyhow::Result<()> {
        let db = &self.app.db;
        Ok(db.tx(|c| db.journal.quarantine(c, id, reason).map_err(map_err))?)
    }
    fn committed(&self) {
        self.app.ready.notify_waiters();
    }
}

async fn pump(app: App, config: Endpoint) {
    let Ok(mut link) = config.link() else { return };
    let Ok(manifest) = config.manifest() else {
        return;
    };
    let adapter = Adapter {
        app: &app,
        config: &config,
    };
    loop {
        let result = link.poll(&adapter, manifest.as_ref()).await;
        let delay = match result {
            Ok(true) => 1,
            Ok(false) => 80,
            Err(err) => {
                eprintln!(
                    "OI transport {} unavailable: {}",
                    config.endpoint,
                    err.root_cause()
                        .to_string()
                        .split(':')
                        .next()
                        .unwrap_or("connection")
                );
                1000
            }
        };
        tokio::time::sleep(Duration::from_millis(delay)).await;
    }
}
impl Store {
    // A local timeout does not cancel Core work. Record the request on the
    // Reply in the same transaction that makes it visible to the relay.
    pub(crate) fn submit_reply_oi(
        &self,
        work: &Work,
        ep: &Endpoint,
        body: Value,
        route: Option<&Value>,
    ) -> Result<String> {
        self.tx(|c| {
            if !super::replies::reply_active_in(c, work)? {
                return Err(StoreError::StaleLease);
            }
            let id = field(&work.run, "id")?;
            let mut reply = load(c, field(&work.run, "owner")?, "reply", id)?;
            let key = format!("reply:{id}:{}", reply["attempt"]);
            if let Some(previous) = reply["oi_request_id"].as_str() {
                let (old, receipt) = ep
                    .existing(c, &self.journal, previous)
                    .map_err(map_err)?
                    .ok_or_else(|| StoreError::Conflict("missing previous OI request".into()))?;
                if previous == key && old["payload"] == body {
                    return Ok(key);
                }
                if previous == key || !receipt.is_some_and(|r| r.final_status()) {
                    return Err(StoreError::Conflict(
                        "previous OI request unresolved".into(),
                    ));
                }
            }
            let cmd = ep.bound_command(&key, body, route).map_err(map_err)?;
            self.journal.register(c, &cmd, "").map_err(map_err)?;
            self.journal.enqueue(c, &cmd).map_err(map_err)?;
            reply["oi_request_id"] = json!(key);
            save(c, "reply", &reply)?;
            Ok(key)
        })
    }

    pub(crate) fn reply_oi_receipt(&self, ep: &Endpoint, key: &str) -> Result<Option<Envelope>> {
        self.read(|c| {
            let (_, receipt) = ep
                .existing(c, &self.journal, key)
                .map_err(map_err)?
                .ok_or_else(|| StoreError::Conflict("missing previous OI request".into()))?;
            Ok(receipt.filter(|r| r.final_status()))
        })
    }
}

pub fn standalone(
    mut db: Connection,
    config: &Endpoint,
    body: &Value,
    key: &str,
    route: Option<&Value>,
) -> anyhow::Result<String> {
    let j = Journal::attach(&mut db, "remote-agent")?;
    let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
    let request = format!("standalone:{key}");
    if let Some((old, _)) = config.existing(&tx, &j, &request)? {
        ensure!(old["payload"] == *body, "request conflict")
    } else {
        let cmd = config.bound_command(&request, body.clone(), route)?;
        j.register(&tx, &cmd, "")?;
        j.enqueue(&tx, &cmd)?;
    }
    tx.commit()?;
    Ok(request)
}
pub fn lookup(db: &Connection, config: &Endpoint, key: &str) -> anyhow::Result<Option<Envelope>> {
    Ok(config
        .existing(db, &Journal::handle("remote-agent"), key)?
        .and_then(|(_, reply)| reply))
}
pub fn find(db: &Connection, instance: &str) -> std::result::Result<Option<Endpoint>, String> {
    Ok(configs(db).map_err(|e| e.to_string())?.remove(instance))
}

//! Host side of the official Chat plugin. Only the host can choose the acting subject.
mod inbox;
mod tools;
use crate::{App, config::Identity};
use anyhow::{Context, Result, anyhow, bail, ensure};
pub(crate) use inbox::start;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{collections::BTreeMap, time::Duration};
pub(crate) use tools::tool;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Site {
    url: String,
    issuer: String,
    channel: String,
    app: String,
    instance_ref: String,
    token_env: String,
    owners: Vec<String>,
    #[serde(default)]
    ca_file: Option<String>,
}
pub(crate) struct Gateway {
    pub owners: Vec<String>,
    pub(crate) site: String,
    issuer: String,
    endpoint: String,
    channel: String,
    app: String,
    reference: String,
    token: String,
    http: reqwest::Client,
}
#[derive(Clone)]
pub(crate) struct Binding {
    pub owner: String,
    pub principal: String,
    pub subject: String,
    pub bound: bool,
    pub policy: Value,
}
impl Binding {
    pub fn agent(&self) -> Option<&str> {
        self.principal.strip_prefix("a:")
    }
    fn mode(&self, scope: &str) -> &str {
        let default = self.policy["default"].as_str().unwrap_or("default");
        if matches!(default, "paused" | "external") {
            return default;
        }
        self.policy["scopes"][scope].as_str().unwrap_or(default)
    }
}
#[derive(Default, PartialEq, Clone, Serialize, Deserialize)]
pub(crate) struct Progress {
    pub(crate) seen: u64,
    presented: u64,
    pub session: Option<String>,
    pub delivery: Option<String>,
    automatic_turns: u32,
    last_dm_activity_ms: Option<i64>,
    last_trigger: Option<String>,
}
fn strval<'a>(v: &'a Value, k: &str) -> Result<&'a str> {
    v[k].as_str()
        .filter(|x| !x.is_empty())
        .ok_or_else(|| anyhow!("missing Chat {k}"))
}
fn audience(info: &Value) -> String {
    use sha2::{Digest, Sha256};
    let mut rows: Vec<_> = info["members"]
        .as_array()
        .into_iter()
        .flatten()
        .map(|m| json!([m["actor"], m["revision"]]).to_string())
        .collect();
    rows.sort();
    format!(
        "{:x}",
        Sha256::digest(
            json!([info["audience_revision"], info["notify_after"], rows])
                .to_string()
                .as_bytes()
        )
    )
}
impl Gateway {
    async fn receipt(&self, b: &Binding, plan: &Value) -> Result<Value> {
        ensure!(b.bound, "inactive Chat account");
        self.invoke("chat_as",json!({"subject":b.subject,"action":"get_receipt",
            "arguments":{"scope_id":plan["scope"],"idempotency_key":plan["op"],"allow_missing":true}})).await
    }
    pub fn load() -> Result<Option<Self>> {
        let Some(raw) = std::env::var_os("LOOM_CHAT_JSON") else {
            return Ok(None);
        };
        let site: Site = serde_json::from_str(raw.to_str().context("invalid Chat config")?)
            .context("invalid LOOM_CHAT_JSON")?;
        let url = reqwest::Url::parse(&site.url)?;
        ensure!(
            (url.scheme() == "https"
                || (url.scheme() == "http"
                    && matches!(url.host_str(), Some("localhost" | "127.0.0.1" | "[::1]"))))
                && url.username().is_empty()
                && url.password().is_none()
                && url.path() == "/"
                && url.query().is_none()
                && url.fragment().is_none(),
            "Chat needs HTTPS or loopback OIS"
        );
        ensure!(
            !site.owners.is_empty()
                && site.owners.iter().all(|o| !o.is_empty())
                && !site.issuer.is_empty()
                && !site.app.is_empty()
                && !site.channel.is_empty()
                && !site.instance_ref.is_empty(),
            "invalid Chat binding"
        );
        let token = std::env::var(&site.token_env).context("missing Chat gateway credential")?;
        ensure!(!token.trim().is_empty(), "empty Chat gateway credential");
        let mut client = reqwest::Client::builder()
            .connect_timeout(Duration::from_secs(3))
            .redirect(reqwest::redirect::Policy::none());
        if let Some(path) = site.ca_file {
            client =
                client.add_root_certificate(reqwest::Certificate::from_pem(&std::fs::read(path)?)?);
        }
        Ok(Some(Self {
            site: json!([site.issuer, site.instance_ref]).to_string(),
            owners: site.owners,
            issuer: site.issuer,
            app: site.app,
            channel: site.channel,
            reference: site.instance_ref,
            endpoint: site.url.trim_end_matches('/').into(),
            token,
            http: client.build()?,
        }))
    }
    fn actor(&self, b: &Binding) -> Value {
        json!({"issuer":self.issuer,"subject":b.subject})
    }
    async fn invoke(&self, action: &str, args: Value) -> Result<Value> {
        let mut req = json!({
            "instance_ref":self.reference,
            "expected_source":{"channel":self.channel,"app":self.app,"action":action},
            "action":action,"arguments":args
        });
        if matches!(
            args["action"].as_str(),
            Some("create_group" | "invite_member")
        ) && let Some(key) = req["arguments"]["arguments"]
            .as_object_mut()
            .and_then(|v| v.remove("idempotency_key"))
        {
            ensure!(
                key.as_str()
                    .is_some_and(|x| !x.is_empty() && x.len() <= 200),
                "invalid Chat operation key"
            );
            req["idempotency_key"] = key;
        }
        let mut reply: Value = self
            .http
            .post(format!("{}/api/v1/exec", self.endpoint))
            .timeout(Duration::from_secs(12))
            .bearer_auth(&self.token)
            .json(&req)
            .send()
            .await?
            .error_for_status()?
            .json()
            .await?;
        ensure!(
            reply["error"].is_null() && reply["result"].is_object(),
            "Chat gateway refused {action}"
        );
        Ok(reply["result"].take())
    }
    async fn call(&self, b: &Binding, action: &str, args: &Value) -> Result<Value> {
        ensure!(
            b.bound && tools::ACTIONS.contains(&action) && args.is_object(),
            "unknown Chat action or binding"
        );
        self.invoke(
            "chat_as",
            json!({"subject":b.subject,"action":action,"arguments":args}),
        )
        .await
    }
    async fn bind(&self, app: &App, owner: &str, principal: &str) -> Result<Binding> {
        let mut b = app.db.chat_binding(&self.site, owner, principal)?;
        if !b.bound {
            let ack = self
                .invoke("bind_actor", json!({"subject":b.subject}))
                .await?;
            ensure!(
                ack["active"] == true && ack["actor"] == self.actor(&b),
                "unexpected Chat actor"
            );
            app.db.chat_bound(&b, true)?;
            b.bound = true;
        }
        Ok(b)
    }
    async fn scopes(&self, b: &Binding) -> Result<Vec<Value>> {
        let mut args = json!({"limit":100});
        let mut list = Vec::new();
        loop {
            let mut data = self.call(b, "list_scopes", &args).await?;
            list.append(
                data["scopes"]
                    .as_array_mut()
                    .context("invalid Chat scopes")?,
            );
            if data["next_cursor"].is_null() {
                return Ok(list);
            }
            ensure!(
                strval(&data, "next_cursor")? > args["cursor"].as_str().unwrap_or(""),
                "invalid Chat scope cursor"
            );
            args["cursor"] = data["next_cursor"].take();
        }
    }
}

fn change_policy(app: &App, b: &Binding, args: &Value, by_agent: bool) -> Result<Value> {
    let mut next = b.policy.clone();
    let mode = strval(args, "policy")?;
    let scope = args
        .get("scope_id")
        .map(|_| strval(args, "scope_id"))
        .transpose()?;
    ensure!(
        matches!(
            mode,
            "default" | "active" | "silent" | "external" | "paused" | "inherit"
        ),
        "invalid participation policy"
    );
    if by_agent {
        ensure!(
            next["self_manage"] == true
                && scope.is_some()
                && matches!(mode, "default" | "active" | "silent" | "inherit")
                && !matches!(b.mode(scope.unwrap()), "paused" | "external"),
            "Chat self management disabled"
        );
    } else if let Some(v) = args.get("self_manage") {
        ensure!(v.is_boolean(), "expected boolean");
        next["self_manage"] = v.clone();
    }
    if !by_agent && let Some(v) = args.get("expected_replies") {
        ensure!(
            v.is_boolean() && scope.is_none(),
            "expected_replies is an owner-wide boolean for this Agent"
        );
        next["expected_replies"] = v.clone();
    }
    if let Some(scope) = scope {
        if mode == "inherit" {
            next["scopes"]
                .as_object_mut()
                .context("invalid policy")?
                .remove(scope);
        } else {
            next["scopes"][scope] = json!(mode)
        }
    } else {
        ensure!(mode != "inherit", "only a Scope can inherit");
        next["default"] = json!(mode);
    }
    app.db.chat_policy(b, &next)?;
    Ok(json!({"ok":true}))
}

pub(crate) async fn api(app: &App, who: &Identity, method: &str, body: &Value) -> Result<Value> {
    let owner = &who.owner;
    let g = app.catalog.chat_gateway(owner).context("Chat disabled")?;
    let me = g
        .bind(
            app,
            owner,
            &format!("u:{}", who.subject.as_deref().unwrap_or(owner)),
        )
        .await?;
    if method == "GET" {
        let rows = app
            .catalog
            .list_agents(owner, false)
            .map_err(anyhow::Error::msg)?;
        let mut agents = Vec::new();
        for a in rows.as_array().context("invalid Agent list")? {
            let id = strval(a, "id")?;
            let b = g.bind(app, owner, &format!("a:{id}")).await?;
            agents.push(json!({"agent_id":id,"name":a["name"].as_str().unwrap_or(id),"actor":g.actor(&b),"policy":b.policy["default"],"scopes":b.policy["scopes"],"self_manage":b.policy["self_manage"],"expected_replies":b.policy["expected_replies"]==true}));
        }
        return Ok(
            json!({"enabled":true,"agents":agents,"me":g.actor(&me),"scopes":g.scopes(&me).await?}),
        );
    }
    if method != "POST" {
        bail!("Chat GET or POST required")
    }
    ensure!(
        body.as_object().is_some_and(|fields| fields.len() == 2) && body["arguments"].is_object(),
        "expected Chat action and arguments"
    );
    let action = strval(body, "action")?;
    let args = &body["arguments"];
    if action == "set_policy" {
        let id = strval(args, "agent_id")?;
        app.catalog
            .get_agent(owner, false, id)
            .map_err(anyhow::Error::msg)?;
        let b = g.bind(app, owner, &format!("a:{id}")).await?;
        return change_policy(app, &b, args, false);
    }
    g.call(&me, action, args).await
}

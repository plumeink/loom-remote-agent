//! Explicit, owner-scoped host integrations. No URLs or credentials in snapshots.
mod registration;
use super::*;
use reqwest::{Url, header::HeaderValue};
use serde::Deserialize;
use std::time::Duration;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Registration {
    url: String,
    token_env: String,
    owner: String,
    tools: Vec<Definition>,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Definition {
    id: String,
    description: String,
    input_schema: Value,
    #[serde(default)]
    deferred: bool,
    #[serde(default)]
    toolset: Option<String>,
    #[serde(default)]
    toolset_description: Option<String>,
}
struct Binding {
    url: Url,
    auth: HeaderValue,
    descriptor: Value,
}

#[derive(Default)]
pub(super) struct HostTools(BTreeMap<(String, String), Binding>);

pub(crate) enum Outcome {
    Returned {
        result: Value,
        context: Option<Value>,
    },
    Rejected(u16),
    Uncertain,
}

impl HostTools {
    pub(super) fn load(home: &Path) -> R<Self> {
        match registration::read(
            home,
            std::env::var_os("LOOM_HOST_TOOLS_JSON"),
            std::env::var_os("LOOM_HOST_TOOLS_FILE"),
        )? {
            None => Ok(Self::default()),
            Some(value) => Self::parse(&value, |name| std::env::var(name).ok()),
        }
    }

    fn parse(value: &str, env: impl Fn(&str) -> Option<String>) -> R<Self> {
        let configs: Vec<Registration> =
            serde_json::from_str(value).map_err(|_| "invalid host tool registration")?;
        let mut tools = BTreeMap::new();
        for config in configs {
            let url = Url::parse(&config.url).map_err(|_| "invalid host tool URL")?;
            if !matches!(url.scheme(), "http" | "https")
                || url.host().is_none()
                || !url.username().is_empty()
                || url.password().is_some()
                || url.query().is_some()
                || url.fragment().is_some()
                || config.owner.trim().is_empty()
                || config.tools.is_empty()
            {
                return Err("invalid host tool endpoint or owner".into());
            }
            if config.token_env.is_empty()
                || !config
                    .token_env
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b == b'_')
            {
                return Err("invalid host tool token environment name".into());
            }
            let token = env(&config.token_env)
                .filter(|s| !s.is_empty() && !s.contains(char::is_whitespace))
                .ok_or("missing host tool token")?;
            let mut auth = HeaderValue::from_str(&format!("Bearer {token}"))
                .map_err(|_| "invalid host tool token")?;
            auth.set_sensitive(true);
            for def in config.tools {
                let name = id(&def.id)?;
                if let Some(toolset) = &def.toolset {
                    id(toolset)?;
                }
                if (def.deferred && def.toolset.is_none())
                    || def.toolset_description.as_ref().is_some_and(|s| {
                        def.toolset.is_none()
                            || s.chars().count() > 100
                            || s.contains(char::is_control)
                    })
                {
                    return Err(format!("invalid deferred group for host tool {name}"));
                }
                if [DAILY, SELF, AUTHOR, SETTINGS]
                    .iter()
                    .any(|g| g.contains(&name))
                    || crate::store::matter::NAMES.contains(&name)
                    || matches!(
                        name,
                        "set_wakeup"
                            | "device_apps"
                            | "code_exec"
                            | "goal_complete"
                            | "refresh_context"
                            | "search_tools"
                            | "session_control"
                    )
                    || crate::engine::model_name(&Value::Null, name).len() > 64
                    || def.description.trim().is_empty()
                    || def.input_schema["type"] != "object"
                    || jsonschema::validator_for(&def.input_schema).is_err()
                {
                    return Err(format!("invalid or reserved host tool {name}"));
                }
                let revision = sha(&json!([
                    config.owner,
                    url.as_str(),
                    config.token_env,
                    name,
                    def.description,
                    def.input_schema,
                    def.deferred,
                    def.toolset,
                    def.toolset_description
                ]));
                let descriptor = json!({"source":"host","id":name,"description":def.description,
                    "input_schema":def.input_schema,"direct":true,"revision":revision,"deferred":def.deferred,
                    "toolset":def.toolset,"toolset_description":def.toolset_description,
                    "effectful":true,"requires_approval":false,"recovery":"idempotent"});
                let key = (config.owner.clone(), name.to_owned());
                let binding = Binding {
                    url: url.clone(),
                    auth: auth.clone(),
                    descriptor,
                };
                if tools.insert(key, binding).is_some() {
                    return Err(format!("duplicate host tool {name}"));
                }
            }
        }
        Ok(Self(tools))
    }

    pub(super) fn add_authorized(&self, agent: &Value, tools: &mut ToolDefinitions) -> R<()> {
        for ((owner, name), binding) in &self.0 {
            if agent["owner"] != *owner
                || !array(&agent["tools"]).any(|v| v == name || v["tool"] == *name)
            {
                continue;
            }
            if tools
                .insert(name.clone(), binding.descriptor.clone())
                .is_some()
            {
                return Err(format!("conflict: host tool {name} shadows another tool"));
            }
        }
        Ok(())
    }
}

impl Catalog {
    pub(crate) async fn invoke_host(&self, tool: &Value, request: &Value) -> R<Outcome> {
        let key = (
            string(request, "owner")?.to_owned(),
            string(request, "tool_id")?.to_owned(),
        );
        let binding = self
            .host_tools
            .0
            .get(&key)
            .ok_or("forbidden: host binding revoked")?;
        if tool["source"] != "host" || tool["revision"] != binding.descriptor["revision"] {
            return Err("conflict: host tool binding changed".into());
        }
        let response = self
            .http
            .post(binding.url.clone())
            .timeout(Duration::from_secs(12))
            .header(reqwest::header::AUTHORIZATION, binding.auth.clone())
            .header("Idempotency-Key", string(request, "tool_call_id")?)
            .json(request)
            .send()
            .await;
        let Ok(mut response) = response else {
            return Ok(Outcome::Uncertain);
        };
        if response.status().is_client_error() {
            return Ok(Outcome::Rejected(response.status().as_u16()));
        }
        if !response.status().is_success() {
            return Ok(Outcome::Uncertain);
        }
        // Only a trusted host can opt into the envelope. A tool returning
        // arbitrary JSON (including a key named host_context) cannot do so.
        let envelope = response
            .headers()
            .get("loom-host-context")
            .is_some_and(|v| v == "1");
        let mut data = Vec::new();
        loop {
            match response.chunk().await {
                Ok(Some(bytes)) if data.len() + bytes.len() <= 1024 * 1024 => {
                    data.extend_from_slice(&bytes)
                }
                Ok(None) => break,
                _ => return Ok(Outcome::Uncertain),
            }
        }
        // A peer returning its HTTP request for diagnostics must not expose
        // the authorization header through a stored or model-visible result.
        let secret = binding
            .auth
            .to_str()
            .map_err(|_| "invalid host credential")?
            .trim_start_matches("Bearer ");
        let Ok(mut result) = serde_json::from_slice::<Value>(&data) else {
            return Ok(Outcome::Uncertain);
        };
        if result.get("waiting_for").is_some() || result.to_string().contains(secret) {
            return Ok(Outcome::Uncertain);
        }
        let context = if envelope {
            if !result["host_context"]["data"].is_object()
                || result.get("result").is_none()
                || result["result"].get("waiting_for").is_some()
            {
                return Ok(Outcome::Uncertain);
            }
            let status = result["host_context"].take();
            result = result["result"].take();
            Some(status)
        } else {
            None
        };
        Ok(Outcome::Returned { result, context })
    }
}

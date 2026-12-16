//! Optional deployment-wide attempt accounting. No prompt, credentials or
//! provider response text is part of a meter call.
use super::{Client, Duration, ModelError, ModelReply, Url, Value, json};
use std::env;

pub struct ModelAttempt<'a> {
    pub scope: Value,
    pub inference: Option<&'a Value>,
}

impl ModelAttempt<'_> {
    pub fn identity(run: &Value, call: &str, number: u64, kind: &str) -> Value {
        json!({"owner":run["owner"],"run":run["id"],"session":run["session_id"],
               "agent":run["agent_id"],"matter":run["matter_id"],
               "call":call,"number":number,"kind":kind})
    }
}

pub(super) struct Meter {
    endpoint: Url,
    secret: String,
    identity: Value,
}

impl Meter {
    pub(super) async fn open(
        http: &Client,
        mut scope: Value,
        model: &str,
    ) -> Result<Option<Self>, ModelError> {
        if env::var_os("LOOM_MODEL_METER_URL").is_none()
            && env::var_os("LOOM_MODEL_METER_TOKEN").is_none()
        {
            return Ok(None);
        }
        let invalid = || ModelError::invalid("invalid model meter configuration");
        let endpoint = Url::parse(&env::var("LOOM_MODEL_METER_URL").map_err(|_| invalid())?)
            .map_err(|_| invalid())?;
        let secret = env::var("LOOM_MODEL_METER_TOKEN").map_err(|_| invalid())?;
        if secret.len() < 32
            || !scope.is_object()
            || !endpoint.username().is_empty()
            || endpoint.password().is_some()
            || endpoint.query().is_some()
            || endpoint.fragment().is_some()
            || !(endpoint.scheme() == "https"
                || endpoint.scheme() == "http"
                    && matches!(
                        endpoint.host_str(),
                        Some("localhost" | "127.0.0.1" | "[::1]")
                    ))
        {
            return Err(invalid());
        }
        scope["model"] = json!(model);
        let meter = Self {
            endpoint,
            secret,
            identity: scope,
        };
        if !meter.send(http, "open", Value::Null).await {
            return Err(ModelError::invalid("model attempt not admitted"));
        }
        Ok(Some(meter))
    }

    async fn send(&self, http: &Client, state: &str, usage: Value) -> bool {
        let result = http
            .post(self.endpoint.clone())
            .timeout(Duration::from_secs(4))
            .bearer_auth(&self.secret)
            .json(&json!({"attempt":self.identity,"state":state,"usage":usage}))
            .send()
            .await;
        matches!(result,Ok(r) if r.status()==reqwest::StatusCode::NO_CONTENT)
    }

    pub(super) async fn settle(
        &self,
        http: &Client,
        response: &Result<ModelReply, ModelError>,
        released: bool,
    ) -> Result<(), ModelError> {
        let (state, raw) = match response {
            Ok(reply) => ("settled", &reply.usage),
            Err(err) if err.rejected_response.is_some() => {
                ("settled", &err.rejected_response.as_ref().unwrap()["usage"])
            }
            Err(_) if released => ("released", &Value::Null),
            Err(_) => ("unknown", &Value::Null),
        };
        let mut usage = json!({});
        for key in ["prompt_tokens", "completion_tokens", "total_tokens"] {
            if let Some(n) = raw[key].as_u64() {
                usage[key] = json!(n);
            }
        }
        // Only a settlement can safely be retried after loss of its receipt.
        if !self.send(http, state, usage.clone()).await && !self.send(http, state, usage).await {
            return Err(ModelError::invalid("model attempt settlement unconfirmed"));
        }
        if state == "unknown" {
            return Err(ModelError::invalid(
                "model outcome unknown, reconciliation required",
            ));
        }
        Ok(())
    }
}

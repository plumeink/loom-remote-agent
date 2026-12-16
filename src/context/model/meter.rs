//! Optional deployment-wide attempt accounting. No prompt, credentials or
//! provider response text is part of a meter call.
use super::{Client, Duration, ModelError, ModelReply, Url, Value, json};
use sha2::{Digest, Sha256};
use std::env;

/// A provider ID can appear on many chunks. Preserve the first *digest*
/// through a partial stream so a later request ledger can resolve that attempt.
#[derive(Default)]
pub(super) struct Receipt {
    digest: Option<String>,
    ambiguous: bool,
}

impl Receipt {
    pub(super) fn observe(&mut self, id: &Value) {
        if id.is_null() || self.ambiguous {
            return;
        }
        let digest = id
            .as_str()
            .filter(|s| !s.is_empty() && s.len() <= 512 && !s.contains(char::is_control))
            .map(|s| format!("{:x}", Sha256::digest(s.as_bytes())));
        if digest.is_none() || self.digest.is_some() && self.digest != digest {
            self.ambiguous = true;
            self.digest = None;
        } else {
            self.digest = digest;
        }
    }
}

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
        endpoint_url: &Url,
        slot: Option<&str>,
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
        // Never hash the actual credential. This identifies an operator-bound
        // destination and credential slot, even if two routes use "lane".
        scope["route"] = json!(format!(
            "{:x}",
            Sha256::digest(json!([endpoint_url.as_str(), slot]).to_string().as_bytes())
        ));
        let meter = Self {
            endpoint,
            secret,
            identity: scope,
        };
        if !meter.send(http, "open", &Value::Null, None).await {
            return Err(ModelError::invalid("model attempt not admitted"));
        }
        Ok(Some(meter))
    }

    async fn send(&self, http: &Client, state: &str, usage: &Value, receipt: Option<&str>) -> bool {
        let result = http
            .post(self.endpoint.clone())
            .timeout(Duration::from_secs(4))
            .bearer_auth(&self.secret)
            .json(&json!({"attempt":self.identity,"state":state,"usage":usage,"receipt":receipt}))
            .send()
            .await;
        matches!(result,Ok(r) if r.status()==reqwest::StatusCode::NO_CONTENT)
    }

    pub(super) async fn settle(
        &self,
        http: &Client,
        response: &Result<ModelReply, ModelError>,
        released: bool,
        receipt: &Receipt,
    ) -> Result<(), ModelError> {
        let (mut state, raw) = match response {
            Ok(reply) => ("settled", &reply.usage),
            Err(err) if err.rejected_response.is_some() => {
                ("settled", &err.rejected_response.as_ref().unwrap()["usage"])
            }
            Err(_) if released => ("released", &Value::Null),
            Err(_) => ("unknown", &Value::Null),
        };
        if receipt.ambiguous {
            state = "unknown";
        }
        let mut usage = json!({});
        for key in ["prompt_tokens", "completion_tokens", "total_tokens"] {
            if let Some(n) = raw[key].as_u64() {
                usage[key] = json!(n);
            }
        }
        // Only a settlement can safely be retried after loss of its receipt.
        let id = receipt.digest.as_deref();
        if !self.send(http, state, &usage, id).await && !self.send(http, state, &usage, id).await {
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn one_receipt_across_chunks_with_conflicting_ids_never_reused() {
        let mut r = Receipt::default();
        for id in [json!("abc"), Value::Null, json!("abc")] {
            r.observe(&id);
        }
        assert_eq!(
            r.digest.as_deref(),
            Some("ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad")
        );
        r.observe(&json!("other"));
        r.observe(&json!("abc"));
        assert!(r.ambiguous && r.digest.is_none());
    }
}

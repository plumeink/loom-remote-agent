use super::*;
use crate::api::oi_connect::{
    local_workspace_token, origin, paired_token, secure_token_transport, verify_identity,
};
use reqwest::{Method, RequestBuilder, Response, StatusCode};

const MAX_RESPONSE: usize = 8 * 1024 * 1024;

pub(super) type ServicePeers = BTreeMap<String, String>;

pub(super) fn service_peers(instance: &str, plugin: &str) -> R<Option<ServicePeers>> {
    let raw = match std::env::var("LOOM_OI_SERVICE_PEERS") {
        Ok(raw) => raw,
        Err(std::env::VarError::NotPresent) => return Ok(None),
        Err(_) => return Err("invalid LOOM_OI_SERVICE_PEERS".into()),
    };
    let mut config: BTreeMap<String, BTreeMap<String, ServicePeers>> =
        serde_json::from_str(&raw).map_err(|_| "invalid LOOM_OI_SERVICE_PEERS")?;
    let Some(mapping) = config
        .get_mut(instance)
        .and_then(|plugins| plugins.remove(plugin))
    else {
        return Ok(None);
    };
    if mapping.is_empty()
        || mapping.iter().any(|(service, alias)| {
            id(service).is_err() || alias.trim().is_empty() || alias == instance
        })
    {
        return Err("invalid OIS service peer mapping".into());
    }
    Ok(Some(mapping))
}

impl Catalog {
    async fn oi_request(
        &self,
        settings: &Value,
        method: Method,
        path: &str,
        alias: Option<&str>,
    ) -> R<(RequestBuilder, bool)> {
        let base = origin(string(settings, "base_url")?).map_err(err)?;
        let instance = string(settings, "ois_instance_id")?;
        let authority = base.origin().ascii_serialization();
        let token = if let Some(alias) = alias {
            Some(crate::store::native::service_peer(instance, alias, &authority)?.1)
        } else if let Some(token) = crate::store::native::static_token(instance, &authority)? {
            Some(token)
        } else {
            paired_token(&self.home, &authority, instance)
                .map_err(err)?
                .or_else(|| local_workspace_token(&base, instance))
        };
        let mut request = self
            .oi_http
            .request(method, base.join(path).map_err(err)?)
            .header("Loom-Expected-Instance", instance);
        if let Some(token) = token {
            if !secure_token_transport(&base) {
                return Err("forbidden: paired OIS requires HTTPS or loopback".into());
            }
            verify_identity(&self.oi_http, &base, instance)
                .await
                .map_err(err)?;
            request = request.bearer_auth(token);
            return Ok((request, true));
        }
        Ok((request, false))
    }

    pub(super) async fn oi_http_services(
        &self,
        settings: &Value,
        alias: Option<&str>,
    ) -> R<(Vec<Value>, Vec<Value>, Option<Value>)> {
        let (req, authenticated) = self
            .oi_request(settings, Method::GET, "/api/v1/consumer/services", alias)
            .await?;
        let req = req.header("Loom-Catalog-Limit", "100");
        let mut services = Vec::new();
        let mut issues = Vec::new();
        let mut revision = None;
        let mut native = None;
        let mut cursor: Option<String> = None;
        let mut seen = BTreeSet::new();
        // Resolve one immutable authorized view, including every page, before
        // replacing anything in the local cache. Cursors are never URLs.
        loop {
            let mut page = req.try_clone().ok_or("invalid: OIS directory request")?;
            if let Some(ref key) = cursor {
                page = page.query(&[("cursor", key)]);
            }
            let response = page
                .send()
                .await
                .map_err(|e| format!("OI catalog: {}", e.without_url()))?;
            if !response.status().is_success() {
                return Err(format!("OI catalog HTTP status {}", response.status()));
            }
            let mut data = response_json(response).await?;
            if (alias.is_some()
                || data.get("instance_id").is_some()
                || cursor.is_some()
                || !data["next_cursor"].is_null())
                && data["instance_id"] != settings["ois_instance_id"]
            {
                return Err("conflict: OIS catalog identity changed".into());
            }
            // A scoped peer is already provisioned. Its permissions must
            // never replace the default OIS link or register an executor.
            if alias.is_none()
                && data["core_available"] == true
                && authenticated
                && cursor.is_none()
            {
                let (request, _) = self
                    .oi_request(settings, Method::GET, "/api/v1/consumer/core", None)
                    .await?;
                let response = request
                    .send()
                    .await
                    .map_err(|_| "core bootstrap unavailable")?;
                if !response.status().is_success() {
                    return Err("core bootstrap denied".into());
                }
                native = Some(response_json(response).await?);
            }
            if let Some(ref rev) = revision {
                if data["revision"] != *rev {
                    return Err("conflict: OIS catalog changed during pagination".into());
                }
            } else {
                issues.extend(
                    array(&data["workspace_issues"])
                        .filter(|i| authenticated && i["host"].is_string() && i["code"].is_string())
                        .map(|i| json!({"host":i["host"],"code":i["code"]})),
                );
            }
            let Some(Value::Array(items)) = data.get_mut("services").map(Value::take) else {
                return Err("invalid: OIS consumer catalog requires services".into());
            };
            if !authenticated
                && items
                    .iter()
                    .any(|s| oi_workspace::service_kind(s) != "ordinary")
            {
                return Err("forbidden: workspace catalog requires a paired OIS".into());
            }
            services.extend(items);
            if data["next_cursor"].is_null() {
                // Validate the bootstrap now, but only activate it together
                // with the catalog revision after the stale-refresh check.
                let binding = native
                    .map(|b| crate::store::native::prepare_binding(b, &services))
                    .transpose()?;
                return Ok((services, issues, binding));
            }
            let next = string(&data, "next_cursor")?;
            let rev = string(&data, "revision")?;
            if rev.is_empty()
                || next.is_empty()
                || next.len() > 4096
                || seen.len() >= 1024
                || !seen.insert(next.to_owned())
            {
                return Err("invalid: OIS catalog revision or cursor".into());
            }
            revision = Some(rev.to_owned());
            cursor = Some(next.to_owned());
        }
    }

    pub(crate) async fn oi_http_call(
        &self,
        tool: &Value,
        args: &Value,
        tracking: &Value,
        reauthorize: impl FnOnce() -> R<()>,
    ) -> R<Value> {
        let binding = &tool["binding"];
        let body = Self::invocation(tool, args, tracking);
        let key = string(tracking, "idempotency_key")?;
        if let Some(config) = self.native_config(tool)? {
            reauthorize()?;
            return self
                .request_native(&config, &body, key, binding.get("routing_key"))
                .await;
        }
        self.http_exec(tool, &body, key, reauthorize).await
    }

    pub(crate) async fn http_exec(
        &self,
        tool: &Value,
        body: &Value,
        key: &str,
        reauthorize: impl FnOnce() -> R<()>,
    ) -> R<Value> {
        let settings = self.oi_settings(tool)?;
        let binding = &tool["binding"];
        let (request, authenticated) = self
            .oi_request(&settings, Method::POST, "/api/v1/exec", None)
            .await?;
        if !authenticated
            && (body.get("workspace").is_some()
                || binding["manager"] == true
                || binding["host_manager"] == true)
        {
            return Err("forbidden: workspace calls require a paired OIS".into());
        }
        let request = request.header("Idempotency-Key", key).json(body);
        // A dropped response after OIS received the request cannot authorize a replay.
        reauthorize()?;
        let response = request.send().await.map_err(|e| unknown(e.without_url()))?;
        let status = response.status();
        let data = response_json(response).await.map_err(unknown)?;
        receipt(status, data).map_err(unknown)
    }
}

fn unknown(cause: impl std::fmt::Display) -> String {
    format!("external outcome unknown: OIS HTTP: {cause}")
}

async fn response_json(mut response: Response) -> R<Value> {
    let mut data = Vec::new();
    while let Some(chunk) = response.chunk().await.map_err(|e| err(e.without_url()))? {
        if data.len() + chunk.len() > MAX_RESPONSE {
            return Err("OI response too large".into());
        }
        data.extend_from_slice(&chunk);
    }
    serde_json::from_slice(&data).map_err(err)
}

// Use the same OI result shape for model history, Code Mode, and image attachments.
// Only an explicit format marker promotes business JSON into native content blocks.
pub(crate) fn receipt(status: StatusCode, mut data: Value) -> R<Value> {
    let call_id = data
        .get("call_id")
        .and_then(Value::as_str)
        .map(str::to_owned);
    let mut out = if !status.is_success() {
        if !status.is_client_error() && !status.is_server_error() {
            return Err(format!("unexpected status {status}"));
        }
        if data["error"]["code"].as_str().is_none() || data["error"]["message"].as_str().is_none() {
            return Err(format!("invalid error response, status {status}"));
        }
        let error = json!({"error": data["error"].take()});
        json!({"isError":true,"content":[{"type":"text","text":error.to_string()}],"structuredContent":error})
    } else {
        if call_id.as_deref().is_none_or(str::is_empty) || data.get("result").is_none() {
            return Err("invalid exec receipt".into());
        }
        let mut result = data["result"].take();
        match data["result_format"].as_str() {
            Some("content.v1") if result["content"].is_array() => {
                let mut out = json!({"isError":false,"content":result["content"].take()});
                if result["structuredContent"].is_object() {
                    out["structuredContent"] = result["structuredContent"].take();
                }
                out
            }
            None | Some("json") => {
                let mut out =
                    json!({"isError":false,"content":[{"type":"text","text":result.to_string()}]});
                if result.is_object() {
                    out["structuredContent"] = result;
                }
                out
            }
            _ => return Err("unsupported OI result format".into()),
        }
    };
    if let Some(id) = call_id {
        out["_meta"] = json!({"call_id":id});
    }
    Ok(out)
}

impl Catalog {
    pub(crate) fn native_config(&self, tool: &Value) -> R<Option<crate::store::native::Endpoint>> {
        Ok(self.native_target(tool)?.map(|(_, endpoint)| endpoint))
    }
    pub(crate) fn native_target(
        &self,
        tool: &Value,
    ) -> R<Option<(String, crate::store::native::Endpoint)>> {
        if tool["binding"]["transport"] != "http" {
            return Ok(None);
        }
        let settings = self.oi_settings(tool)?;
        let instance = string(&settings, "ois_instance_id")?;
        // A pinned tool cannot silently migrate to another credential, even
        // when the same service also appears in the default peer's directory.
        let mapping = service_peers(instance, string(tool, "instance")?)?;
        let service = string(&tool["binding"], "service")?;
        let pinned = tool["binding"]["service_peer"].as_str();
        if let Some(mapping) = mapping {
            let alias = mapping
                .get(service)
                .ok_or("forbidden: no peer for this OIS service")?;
            if pinned != Some(alias.as_str()) {
                return Err("conflict: OIS service credential changed; refresh tools".into());
            }
            let base = origin(string(&settings, "base_url")?).map_err(err)?;
            let (endpoint, _) = crate::store::native::service_peer(
                instance,
                alias,
                &base.origin().ascii_serialization(),
            )?;
            return Ok(Some((alias.clone(), endpoint)));
        }
        if pinned.is_some() {
            return Err("forbidden: OIS service credential mapping removed".into());
        }
        Ok(crate::store::native::find(&self.db()?, instance)?.map(|ep| (instance.to_string(), ep)))
    }
    async fn request_native(
        &self,
        config: &crate::store::native::Endpoint,
        body: &Value,
        key: &str,
        route: Option<&Value>,
    ) -> R<Value> {
        use crate::store::native::{lookup, standalone};
        let request = standalone(self.db()?, config, body, key, route).map_err(err)?;
        for _ in 0..900 {
            if let Some(reply) = lookup(&self.db()?, config, &request).map_err(err)?
                && reply.final_status()
            {
                return receipt(
                    if reply["status"] == "succeeded" {
                        StatusCode::OK
                    } else {
                        StatusCode::BAD_REQUEST
                    },
                    reply["payload"].clone(),
                );
            }
            tokio::time::sleep(std::time::Duration::from_millis(100)).await;
        }
        Err("external outcome unknown: OIS core".into())
    }
    pub(crate) fn invocation(tool: &Value, args: &Value, tracking: &Value) -> Value {
        let binding = &tool["binding"];
        let mut body = json!({"service":binding["service"],"action":binding["member"],
            "expected_source":binding["source"],"arguments":args});
        if binding["expected_revision"].is_string() {
            body["expected_revision"] = binding["expected_revision"].clone();
        } else if let Some(managed) = binding.get("managed").or_else(|| binding.get("execution")) {
            body["workspace"] =
                json!({"workspace_ref":managed["workspace_ref"],"revision":managed["revision"]});
        }
        if binding["manager"] == true
            || binding["managed"]["directory_policy"]["mode"] == "per_subject"
        {
            body["idempotency_key"] = tracking["idempotency_key"].clone();
        }
        body
    }
}

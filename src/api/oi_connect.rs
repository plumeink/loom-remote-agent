//! Administrator-driven OIS onboarding. Only the browser receives a short approval code.
pub(super) mod devices;
pub(crate) use devices::apps::{agent_device_action, agent_devices};
mod state;

use super::{ApiError, ApiResult, App, Identity, StatusCode, bad, catalog_err};
use anyhow::{Result, ensure};
use reqwest::{RequestBuilder, Response, Url};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
pub(crate) use state::paired_token;
use std::{collections::BTreeSet, net::IpAddr, time::Duration};

const DISCOVERY: &str = "/.well-known/loom-oi";
const CATALOG: &str = "/api/v1/consumer/instances";
const PAIRINGS: &str = "/api/v1/consumer/pairings";
const PROTOCOL: &str = "loom-oi-connect.v1";

pub(crate) fn origin(raw: &str) -> Result<Url> {
    let raw = raw.trim();
    ensure!(
        raw.len() <= 2048 && !raw.contains('\\') && !raw.chars().any(char::is_control),
        "请输入有效的 OIS 地址。"
    );
    let url = Url::parse(raw)?;
    ensure!(
        matches!(url.scheme(), "http" | "https")
            && url.host_str().is_some()
            && url.username().is_empty()
            && url.password().is_none()
            && url.query().is_none()
            && url.fragment().is_none()
            && url.path() == "/",
        "请输入 OIS 的协议、主机和端口。"
    );
    Ok(url)
}

fn loopback(url: &Url) -> bool {
    let host = url
        .host_str()
        .unwrap_or("")
        .trim_start_matches('[')
        .trim_end_matches(']');
    host.eq_ignore_ascii_case("localhost") || host.parse::<IpAddr>().is_ok_and(|a| a.is_loopback())
}

pub(crate) fn secure_token_transport(url: &Url) -> bool {
    url.scheme() == "https" || loopback(url)
}

// A co-installed OIS may pre-authorize just the workspace scope. The secret
// never becomes a plugin setting and cannot be redirected by editing a URL.
pub(crate) fn local_workspace_token(url: &Url, instance: &str) -> Option<String> {
    let configured = origin(&std::env::var("LOOM_OI_LOCAL_URL").ok()?).ok()?;
    if !secure_token_transport(url)
        || configured != *url
        || std::env::var("LOOM_OI_LOCAL_INSTANCE_ID").ok()?.trim() != instance
    {
        return None;
    }
    std::env::var("LOOM_OI_LOCAL_WORKSPACE_TOKEN")
        .ok()
        .filter(|s| !s.is_empty())
}

pub(crate) async fn bootstrap_local(app: &App) -> Result<()> {
    if std::env::var_os("LOOM_OI_LOCAL_WORKSPACE_TOKEN").is_none() {
        return Ok(());
    }
    let url = origin(&std::env::var("LOOM_OI_LOCAL_URL")?)?;
    let instance = std::env::var("LOOM_OI_LOCAL_INSTANCE_ID")?;
    ensure!(
        local_workspace_token(&url, &instance).is_some() && !instance.is_empty(),
        "local workspace needs a loopback or HTTPS OIS and a pinned instance"
    );
    let owner = std::env::var("LOOM_OI_LOCAL_OWNER").ok();
    let admins = app
        .cfg
        .tokens
        .values()
        .filter(|p| p.admin && owner.as_ref().is_none_or(|name| name == &p.owner))
        .collect::<Vec<_>>();
    let who = admins
        .first()
        .ok_or_else(|| anyhow::anyhow!("local workspace owner is not an administrator"))?;
    ensure!(
        admins.iter().all(|p| p.owner == who.owner),
        "multiple administrators: set LOOM_OI_LOCAL_OWNER"
    );
    let base = url.origin().ascii_serialization();
    let existing = connections(app, who)
        .await
        .map_err(|e| anyhow::anyhow!(e.1))?;
    if let Some(b) = existing
        .iter()
        .find(|b| b.identity.as_deref() == Some(&instance))
    {
        ensure!(
            b.url == base,
            "local OIS identity already linked at another address"
        );
        if !b.pending {
            return Ok(());
        }
    }
    // Seed only configuration. The normal catalog loop performs authenticated
    // discovery and retries while the separately supervised OIC/OIS start up.
    enable(app, who, &base, &instance)
        .await
        .map_err(|e| anyhow::anyhow!(e.1))?;
    Ok(())
}

fn upstream(msg: &str) -> ApiError {
    ApiError(StatusCode::BAD_GATEWAY, msg.to_owned())
}
fn storage(_: anyhow::Error) -> ApiError {
    ApiError(
        StatusCode::INTERNAL_SERVER_ERROR,
        "无法访问 OI 配对存储。".into(),
    )
}
fn string<'a>(v: &'a Value, k: &str, max: usize) -> Result<&'a str, ApiError> {
    v[k].as_str()
        .filter(|s| !s.is_empty() && s.len() <= max && !s.chars().any(char::is_control))
        .ok_or_else(|| upstream("OIS 响应缺少必要字段。"))
}
fn resource_id(v: &Value, k: &str) -> Result<String, ApiError> {
    let s = string(v, k, 128)?;
    if !s
        .bytes()
        .all(|b| b.is_ascii_alphanumeric() || b"-_.".contains(&b))
        || s == "."
        || s == ".."
    {
        return Err(upstream("OIS 实例或配对标识无效。"));
    }
    Ok(s.to_owned())
}

async fn send(request: RequestBuilder, timeout: Duration) -> Result<Response, ApiError> {
    request
        .timeout(timeout)
        .send()
        .await
        .map_err(|_| upstream("无法连接 OIS，请检查地址和服务状态。"))
}
async fn json_response(mut rsp: Response, max: usize) -> ApiResult {
    if !rsp.status().is_success() {
        return Err(upstream("OIS 拒绝了请求，请检查其版本和授权。"));
    }
    let mut buf = Vec::new();
    while let Some(chunk) = rsp
        .chunk()
        .await
        .map_err(|_| upstream("读取 OIS 响应失败。"))?
    {
        if chunk.len() > max.saturating_sub(buf.len()) {
            return Err(upstream("OIS 响应过大。"));
        }
        buf.extend_from_slice(&chunk);
    }
    serde_json::from_slice(&buf).map_err(|_| upstream("OIS 返回了无效的 JSON。"))
}

async fn identify(client: &reqwest::Client, url: &Url) -> Result<String, ApiError> {
    let rsp = send(
        client.get(url.join(DISCOVERY).expect("static OIS route")),
        Duration::from_secs(3),
    )
    .await?;
    if !rsp.status().is_success() {
        return Err(upstream(
            "此地址未提供 Loom OI 连接协议。请检查地址或升级 OIS。",
        ));
    }
    let v = json_response(rsp, 32 * 1024).await?;
    if v["product"] != "loom-oi" || v["protocol"] != PROTOCOL {
        return Err(upstream("该服务未声明兼容的 Loom OI 连接协议。"));
    }
    resource_id(&v, "instance_id")
}

pub(crate) async fn verify_identity(
    client: &reqwest::Client,
    url: &Url,
    expected: &str,
) -> Result<()> {
    let identity = identify(client, url)
        .await
        .map_err(|e| anyhow::anyhow!(e.1))?;
    ensure!(identity == expected, "OIS instance identity changed");
    Ok(())
}

async fn grants(
    app: &App,
    url: &Url,
    token: Option<&str>,
) -> Result<(usize, bool, bool), ApiError> {
    // The handshake only needs to know whether any instance is visible.
    let mut req = app
        .catalog
        .oi_http
        .get(url.join(CATALOG).expect("static OIS route"))
        .header("Loom-Catalog-Limit", "1");
    if let Some(token) = token {
        if !secure_token_transport(url) {
            return Err(bad("请使用 HTTPS 连接受保护的远端 OIS。"));
        }
        req = req.bearer_auth(token);
    }
    let rsp = send(req, Duration::from_secs(12)).await?;
    if token.is_some() && matches!(rsp.status().as_u16(), 401 | 403) {
        return Err(ApiError(
            StatusCode::FORBIDDEN,
            "OIS 授权已失效，请重新授权。".into(),
        ));
    }
    let v = json_response(rsp, 16 * 1024 * 1024).await?;
    let items = v["instances"]
        .as_array()
        .ok_or_else(|| upstream("OIS 缺少应用实例目录。"))?;
    let protected = v["requires_pairing"]
        .as_bool()
        .ok_or_else(|| upstream("OIS 缺少配对状态。"))?;
    Ok((items.len(), protected, v["workspace_pairing"] == true))
}

async fn manage(app: &App, who: &Identity, method: &str, path: &str, body: Value) -> ApiResult {
    app.catalog
        .manage(&who.owner, true, method, path, body)
        .await
        .map_err(catalog_err)
}

#[derive(Clone)]
struct Bound {
    key: String,
    url: String,
    identity: Option<String>,
    enabled: bool,
    pending: bool,
}
async fn connections(app: &App, who: &Identity) -> Result<Vec<Bound>, ApiError> {
    let instances = manage(app, who, "GET", "/plugins", json!({})).await?;
    let mut result = Vec::new();
    for p in
        instances.as_array().into_iter().flatten().filter(|p| {
            p["package"] == "internal-tools" && p["version"] == crate::catalog::OI_VERSION
        })
    {
        let Some(key) = p["id"].as_str() else {
            continue;
        };
        let v = manage(app, who, "GET", &format!("/settings/{key}"), json!({})).await?;
        let Some(url) = v["base_url"].as_str().and_then(|s| origin(s).ok()) else {
            continue;
        };
        result.push(Bound {
            key: key.to_owned(),
            url: url.origin().ascii_serialization(),
            enabled: p["enabled"] == true,
            pending: p["oi_setup_pending"] == true,
            identity: v["ois_instance_id"]
                .as_str()
                .filter(|_| v["transport"] == "oi-http")
                .map(str::to_owned),
        });
    }
    Ok(result)
}
fn connected(b: &Bound) -> Value {
    json!({"status":"connected","instance":b.key,"url":b.url,"enabled":b.enabled})
}

async fn discover_local(app: &App, who: &Identity) -> ApiResult {
    let bound = connections(app, who).await?;
    let mut urls: BTreeSet<_> = ["http://127.0.0.1:25100", "http://127.0.0.1:25220"]
        .into_iter()
        .map(str::to_owned)
        .collect();
    for b in &bound {
        if origin(&b.url).is_ok_and(|u| loopback(&u)) {
            urls.insert(b.url.clone());
        }
    }
    if let Ok(hint) = std::env::var("LOOM_OI_LOCAL_URL") {
        let url = origin(&hint).map_err(|_| bad("宿主配置的 LOOM_OI_LOCAL_URL 无效。"))?;
        urls.insert(url.origin().ascii_serialization());
    }
    let probes = urls.into_iter().map(|raw| {
        let bound = &bound;
        async move {
            let linked = bound.iter().find(|b| b.url == raw);
            let id = if let Some(b) = linked {
                b.identity.clone()
            } else {
                Some(identify(&app.catalog.oi_http, &origin(&raw).ok()?).await.ok()?)
            };
            let linked = linked.or_else(|| {
                id.as_ref().and_then(|id| bound.iter().find(|b| b.identity.as_ref() == Some(id)))
            });
            Some(json!({"url":raw,"instance_id":id,"connected":linked.is_some(),"instance":linked.map(|b|&b.key)}))
        }
    });
    let mut seen = BTreeSet::new();
    let mut rows: Vec<Value> = futures_util::future::join_all(probes)
        .await
        .into_iter()
        .flatten()
        .collect();
    rows.retain(|v| {
        v["instance_id"]
            .as_str()
            .is_none_or(|id| seen.insert(id.to_owned()))
    });
    Ok(json!({"candidates":rows}))
}

fn pairing(rec: &state::Pending) -> Value {
    json!({"status":"authorization_required","pairing_id":rec.key,"user_code":rec.user_code,
        "verification_url":rec.verification_url,"expires_in":(rec.expires-chrono::Utc::now().timestamp()).max(0)})
}
fn actor(who: &Identity) -> String {
    json!([who.owner, who.subject]).to_string()
}

fn verification(origin: &Url, path: &str) -> Result<String, ApiError> {
    if !path.starts_with('/') || path.starts_with("//") || path.contains('\\') {
        return Err(upstream("OIS 提供的授权链接无效。"));
    }
    let u = origin
        .join(path)
        .map_err(|_| upstream("OIS 提供的授权链接无效。"))?;
    if u.origin() != origin.origin()
        || !u.username().is_empty()
        || u.password().is_some()
        || u.fragment().is_some()
    {
        return Err(upstream("OIS 授权页必须与当前连接同源。"));
    }
    Ok(u.into())
}

async fn start_pairing(app: &App, who: &Identity, url: &Url, identity: &str) -> ApiResult {
    if !secure_token_transport(url) {
        return Err(bad(
            "请使用 HTTPS 连接受保护的远端 OIS，也可以在同机使用回环地址。",
        ));
    }
    let actor = actor(who);
    let base = url.origin().ascii_serialization();
    let now = chrono::Utc::now().timestamp();
    if let Some(rec) =
        state::active(&app.cfg.home, &actor, &base, identity, now).map_err(storage)?
    {
        return Ok(pairing(&rec));
    }
    let rsp = send(
        app.catalog
            .oi_http
            .post(url.join(PAIRINGS).expect("static OIS route"))
            .json(&json!({})),
        Duration::from_secs(10),
    )
    .await?;
    let v = json_response(rsp, 32 * 1024).await?;
    let expires = v["expires_in"]
        .as_i64()
        .filter(|x| *x > 0)
        .ok_or_else(|| upstream("OIS 的配对时限无效。"))?;
    let rec = state::Pending {
        key: uuid::Uuid::new_v4().simple().to_string(),
        origin: base,
        identity: identity.into(),
        remote_id: resource_id(&v, "id")?,
        device_code: string(&v, "device_code", 1024)?.to_owned(),
        user_code: string(&v, "user_code", 64)?.to_owned(),
        verification_url: verification(url, string(&v, "verification_path", 2048)?)?,
        expires: now + expires.min(3600),
        complete: false,
    };
    let saved = state::save(&app.cfg.home, &actor, rec, now).map_err(storage)?;
    Ok(pairing(&saved))
}

async fn enable(app: &App, who: &Identity, base: &str, identity: &str) -> Result<Bound, ApiError> {
    // Derive the instance key once from the OIS identity. A failed activation
    // leaves a disabled, tagged instance that retries can safely finish.
    let name = format!("oi-{:x}", Sha256::digest(identity.as_bytes()));
    let name = &name[..19];
    let path = format!("/plugins/{name}");
    let config = format!("/settings/{name}");
    for _ in 0..3 {
        let old = match manage(app, who, "GET", &path, json!({})).await {
            Ok(p) => p,
            Err(e) if e.0 == StatusCode::NOT_FOUND => {
                let new = json!({"id":name,"package":"internal-tools","version":crate::catalog::OI_VERSION,
                    "enabled":false,"oi_onboarding_id":identity,"oi_setup_pending":true});
                match manage(app, who, "POST", "/plugins", new).await {
                    Ok(p) => p,
                    Err(e) if e.0 == StatusCode::CONFLICT => continue,
                    Err(e) => return Err(e),
                }
            }
            Err(e) => return Err(e),
        };
        if old["package"] != "internal-tools" || old["oi_onboarding_id"] != identity {
            return Err(ApiError(
                StatusCode::CONFLICT,
                "OI 实例名称已被占用。".into(),
            ));
        }
        let settings = manage(app, who, "GET", &config, json!({})).await?;
        if settings.get("base_url").is_none() {
            let change = json!({"expected_revision":"","transport":"oi-http","ois_instance_id":identity,"base_url":base,
                "auto_workspaces":true,"workspace_owner":who.owner,"refresh_interval_secs":5});
            if let Err(e) = manage(app, who, "PATCH", &config, change).await {
                if e.0 == StatusCode::CONFLICT {
                    continue;
                }
                return Err(e);
            }
        } else if settings["ois_instance_id"] != identity || settings["base_url"] != base {
            return Err(ApiError(
                StatusCode::CONFLICT,
                "此 OIS 已通过另一个地址配置。".into(),
            ));
        }
        if old["enabled"] != true
            && let Err(e) = manage(
                app,
                who,
                "PATCH",
                &path,
                json!({"enabled":true,"oi_setup_pending":false,"expected_revision":old["revision"]}),
            )
            .await
            {
                if e.0 == StatusCode::CONFLICT {
                    continue;
                }
                return Err(e);
        }
        return Ok(Bound {
            key: name.into(),
            identity: Some(identity.into()),
            url: base.into(),
            enabled: true,
            pending: false,
        });
    }
    Err(ApiError(
        StatusCode::CONFLICT,
        "OI 连接正在变化，请重试。".into(),
    ))
}

async fn finish(
    app: &App,
    who: &Identity,
    base: &str,
    identity: &str,
    available: bool,
) -> ApiResult {
    let exist = connections(app, who)
        .await?
        .into_iter()
        .find(|b| b.url == base && b.identity.as_deref() == Some(identity) && !b.pending);
    let linked = match exist {
        Some(b) if !b.enabled => return Ok(connected(&b)),
        Some(b) => b,
        None => enable(app, who, base, identity).await?,
    };
    // Older HTTP connections can opt in through the same OIS approval step.
    // Don't overwrite an administrator's opt-out or change an existing owner.
    let path = format!("/settings/{}", linked.key);
    let settings = manage(app, who, "GET", &path, json!({})).await?;
    if settings.get("auto_workspaces").is_none()
        && settings.get("workspace_owner").is_none()
        && paired_token(&app.cfg.home, base, identity)
            .map_err(storage)?
            .is_some()
    {
        manage(
            app,
            who,
            "PATCH",
            &path,
            json!({"expected_revision":settings["revision"],
            "auto_workspaces":true, "workspace_owner":who.owner}),
        )
        .await?;
    }
    // Startup polling can win the same revision. Wait for that publisher rather
    // than reporting success while the first directory is still unavailable.
    let mut status = match app.catalog.refresh_oi(&linked.key).await {
        Ok(s) => s,
        Err(e) if e.contains("stale OI discovery") => {
            app.catalog.oi_status(&linked.key).map_err(catalog_err)?
        }
        Err(e) => return Err(catalog_err(e)),
    };
    for _ in 0..30 {
        if status["stale"] != true {
            break;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
        status = app.catalog.oi_status(&linked.key).map_err(catalog_err)?;
    }
    if status["stale"] == true {
        return Err(ApiError(
            StatusCode::SERVICE_UNAVAILABLE,
            "OI 目录正在刷新，请稍后重试。".into(),
        ));
    }
    if status["error"].is_string() {
        return Err(upstream("OIS 目录刷新失败，请检查连接并重试。"));
    }
    let mut result = connected(&linked);
    result["authorization_available"] = json!(available);
    Ok(result)
}

async fn connect(app: &App, who: &Identity, body: &Value) -> ApiResult {
    if body.as_object().is_none_or(|args| {
        args.keys()
            .any(|key| !matches!(key.as_str(), "url" | "authorize"))
    }) || body.get("authorize").is_some_and(|v| !v.is_boolean())
    {
        return Err(bad("连接只接受 url 和可选的 authorize 布尔值。"));
    }
    let url = origin(body["url"].as_str().unwrap_or(""))
        .map_err(|_| bad("请输入有效的 OIS 地址，只包含协议、主机和端口。"))?;
    let base = url.origin().ascii_serialization();
    let bound = connections(app, who).await?;
    let exact = bound.iter().find(|b| b.url == base);
    if let Some(existing) = exact.filter(|b| b.identity.is_none() || (!b.enabled && !b.pending)) {
        return Ok(connected(existing));
    }
    let identity = identify(&app.catalog.oi_http, &url).await?;
    if exact.is_some_and(|b| b.identity.as_deref() != Some(&identity)) {
        return Err(ApiError(
            StatusCode::CONFLICT,
            "该地址的 OIS 身份已变化，请检查已有连接。".into(),
        ));
    }
    if let Some(old) = bound
        .iter()
        .find(|b| b.url != base && b.identity.as_deref() == Some(&identity))
    {
        return Ok(connected(old));
    }
    if body["authorize"] == true {
        return start_pairing(app, who, &url, &identity).await;
    }
    let token = crate::store::native::static_token(&identity, &base)
        .map_err(|e| storage(anyhow::anyhow!(e)))?
        .or(paired_token(&app.cfg.home, &base, &identity).map_err(storage)?)
        .or_else(|| local_workspace_token(&url, &identity));
    let (count, more, workspace_pairing) = match grants(app, &url, token.as_deref()).await {
        Ok(v) => v,
        Err(e) if e.0 == StatusCode::FORBIDDEN && token.is_some() => {
            return start_pairing(app, who, &url, &identity).await;
        }
        Err(e) => return Err(e),
    };
    if (count == 0 && more) || (workspace_pairing && token.is_none()) {
        return start_pairing(app, who, &url, &identity).await;
    }
    finish(app, who, &base, &identity, more).await
}

async fn complete(app: &App, who: &Identity, key: &str) -> ApiResult {
    let rec = state::lookup(&app.cfg.home, &actor(who), key)
        .map_err(storage)?
        .ok_or_else(|| ApiError(StatusCode::NOT_FOUND, "未找到这个配对请求。".into()))?;
    if rec.complete {
        return finish(app, who, &rec.origin, &rec.identity, false).await;
    }
    if rec.expires <= chrono::Utc::now().timestamp() {
        return Err(ApiError(
            StatusCode::GONE,
            "配对已过期，请重新连接。".into(),
        ));
    }
    let url = origin(&rec.origin).map_err(storage)?;
    if !secure_token_transport(&url) || identify(&app.catalog.oi_http, &url).await? != rec.identity
    {
        return Err(ApiError(
            StatusCode::CONFLICT,
            "OIS 身份已变化，请重新连接。".into(),
        ));
    }
    let exchange = url
        .join(&format!("{PAIRINGS}/{}/token", rec.remote_id))
        .expect("validated OIS route");
    let rsp = send(
        app.catalog
            .oi_http
            .post(exchange)
            .json(&json!({"device_code":rec.device_code})),
        Duration::from_secs(10),
    )
    .await?;
    match rsp.status().as_u16() {
        202 => {
            return Ok(
                json!({"status":"pending","expires_in":rec.expires-chrono::Utc::now().timestamp()}),
            );
        }
        403 | 404 | 410 => {
            state::forget(&app.cfg.home, key).map_err(storage)?;
            return Err(ApiError(
                StatusCode::GONE,
                "配对已拒绝或已过期，请重新连接。".into(),
            ));
        }
        _ => (),
    }
    let v = json_response(rsp, 32 * 1024).await?;
    let token = string(&v, "access_token", 4096)?;
    let (_, more, _) = grants(app, &url, Some(token)).await?;
    if let Err(e) = state::grant(&app.cfg.home, &rec, token) {
        let already = state::lookup(&app.cfg.home, &actor(who), key)
            .map_err(storage)?
            .is_some_and(|r| r.complete);
        if !already {
            return Err(storage(e));
        }
    }
    finish(app, who, &rec.origin, &rec.identity, more).await
}

pub(super) async fn handle(
    app: &App,
    who: &Identity,
    method: &str,
    p: &[&str],
    body: &Value,
) -> ApiResult {
    match (method, p) {
        ("GET", ["local"]) => discover_local(app, who).await,
        ("POST", ["connect"]) => connect(app, who, body).await,
        ("POST", ["pairings", key, "complete"]) => complete(app, who, key).await,
        _ => Err(ApiError(StatusCode::NOT_FOUND, "unknown OI route".into())),
    }
}

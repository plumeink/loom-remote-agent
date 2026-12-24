//! Operator-only HTTP adapter. Invitations and their lifetime belong to OIS.
//! The installer is public, immutable, and separate from short-lived invitations.
use super::*;
pub(crate) mod apps;
use axum::response::{IntoResponse, Response as WebResponse};
use std::{env, path::PathBuf};

pub(crate) const DOWNLOAD: &str = "/api/oi/downloads/oic-windows-amd64.zip";

fn unavailable(message: &str) -> ApiError {
    ApiError(StatusCode::SERVICE_UNAVAILABLE, message.to_owned())
}

fn setting(key: &str) -> Result<String, ApiError> {
    env::var(key)
        .ok()
        .filter(|v| !v.trim().is_empty())
        .ok_or_else(|| unavailable(&format!("设备接入尚未配置 {key}，请联系部署管理员。")))
}

fn endpoint(key: &str) -> Result<Url, ApiError> {
    origin(&setting(key)?)
        .ok()
        .filter(secure_token_transport)
        .ok_or_else(|| {
            unavailable(&format!(
                "{key} 需为受信任的 HTTPS 地址，本机调试可用回环地址。"
            ))
        })
}

fn distribution() -> Result<(PathBuf, String), ApiError> {
    let path = PathBuf::from(setting("LOOM_OI_WINDOWS_ARCHIVE")?);
    let digest = setting("LOOM_OI_WINDOWS_SHA256")?;
    if !path.is_file() || digest.len() != 64 || !digest.bytes().all(|c| c.is_ascii_hexdigit()) {
        return Err(unavailable("Windows 接入包或校验信息不可用。"));
    }
    Ok((path, digest))
}

pub(crate) async fn download() -> Result<WebResponse, ApiError> {
    let (path, digest) = distribution()?;
    let data = tokio::fs::read(path)
        .await
        .map_err(|_| unavailable("无法读取 Windows 接入包。"))?;
    if !digest.eq_ignore_ascii_case(&format!("{:x}", Sha256::digest(&data))) {
        return Err(unavailable("Windows 接入包已变更，请重新发布。"));
    }
    Ok((
        [
            ("content-type", "application/zip"),
            ("cache-control", "no-cache"),
            ("x-content-type-options", "nosniff"),
        ],
        data,
    )
        .into_response())
}

fn ps_quote(s: &str) -> String {
    format!("'{}'", s.replace('\'', "''"))
}

// No script download, execution-policy changes, permanent credential, or admin
// installation. Confirm locally in OIC. Never overwrite a previous device.
fn windows_command(web: &Url, digest: &str, invite: &Value) -> String {
    let url = ps_quote(web.join(DOWNLOAD).unwrap().as_str());
    let data = ps_quote(&invite.to_string());
    let folder = ps_quote(&format!(
        "Loom\\devices\\{}",
        invite["host_id"].as_str().unwrap()
    ));
    format!(
        r#"& {{ $ErrorActionPreference='Stop'; $ProgressPreference='SilentlyContinue'; $root=Join-Path $env:LOCALAPPDATA {folder}; $dir=Join-Path $root ([guid]::NewGuid().ToString('N')); [void][IO.Directory]::CreateDirectory($dir); $zip=Join-Path $dir 'client.zip'; $i=Join-Path $dir 'invite.json'; try {{ Invoke-WebRequest -UseBasicParsing -Uri {url} -OutFile $zip; if ((Get-FileHash -LiteralPath $zip -Algorithm SHA256).Hash -ne '{digest}') {{ throw 'Invalid OIC package' }}; Expand-Archive -LiteralPath $zip -DestinationPath $dir; [IO.File]::WriteAllText($i,{data}); & (Join-Path $dir 'oic.exe') --config (Join-Path $root 'oic.yaml') join --invite $i --bundle (Join-Path $dir 'workspace-bundle\bundle.yaml'); if ($LASTEXITCODE -ne 0) {{ throw 'OIC join failed' }} }} finally {{ Remove-Item -LiteralPath $zip,$i -Force -ErrorAction SilentlyContinue }} }}"#
    )
}

struct Site {
    internal: Url,
    identity: String,
    connection: String,
    subject: String,
}

// Both enrollment and subsequent management are tied to the exact same
// instance, owner, Agent and official plugin settings. No browser endpoint,
// connection override or caller-supplied enrollment subject is accepted.
async fn site(app: &App, who: &Identity, agent: &str) -> Result<Site, ApiError> {
    let internal = endpoint("LOOM_OI_LOCAL_URL")?;
    let identity = setting("LOOM_OI_LOCAL_INSTANCE_ID")?;
    let bound = connections(app, who)
        .await?
        .into_iter()
        .find(|c| {
            c.enabled
                && !c.pending
                && c.identity.as_ref() == Some(&identity)
                && c.url == internal.origin().ascii_serialization()
        })
        .ok_or_else(|| unavailable("请先接入部署时指定的 OIS 并启用连接。"))?;
    let subject = app
        .catalog
        .device_recipient(&who.owner, agent, &bound.key)
        .map_err(catalog_err)?;
    Ok(Site {
        internal,
        identity,
        connection: bound.key,
        subject,
    })
}

pub(crate) async fn handle(
    app: &App,
    who: &Identity,
    method: &str,
    agent: &str,
    rest: &[&str],
    body: &Value,
) -> ApiResult {
    let Site {
        internal,
        identity,
        connection,
        subject,
    } = site(app, who, agent).await?;
    match (method, rest) {
        ("GET", [host]) => {
            let projects = app
                .catalog
                .workspaces_for(&who.owner, false, agent, false)
                .map_err(catalog_err)?;
            for w in projects.as_array().into_iter().flatten() {
                if w["instance"] == connection && w["host"] == *host {
                    let selection =
                        json!({"instance":connection,"workspace_ref":w["workspace_ref"]});
                    let tools = app
                        .catalog
                        .tools_for_workspace(&who.owner, false, agent, &selection)
                        .map_err(catalog_err)?;
                    if tools.as_array().is_some_and(|tools| {
                        tools.iter().any(|tool| {
                            let managed = &tool["binding"]["managed"];
                            tool["instance"] == connection
                                && managed["host"] == *host
                                && managed["enrollment_subject"] == subject
                                && managed["workspace_ref"] == w["workspace_ref"]
                        })
                    }) {
                        return Ok(json!({"state":"ready","workspace":w}));
                    }
                }
            }
            Ok(json!({"state":"waiting"}))
        }
        ("POST", []) if body == &json!({}) => {
            let web = endpoint("LOOM_RA_PUBLIC_URL")?;
            let external = endpoint("LOOM_OI_PUBLIC_URL")?;
            if loopback(&web) != loopback(&external) {
                return Err(unavailable("请配置设备能同时访问的 RA 和 OIS 地址。"));
            }
            let (_, digest) = distribution()?;
            let issuer = setting("LOOM_OI_DEVICE_ISSUER")?;
            let http = &app.catalog.oi_http;
            verify_identity(http, &internal, &identity)
                .await
                .map_err(|_| upstream("OIS 身份校验失败。"))?;
            let req = http
                .post(internal.join("/api/v1/host/invitations").unwrap())
                .header("Loom-Expected-Instance", &identity)
                .bearer_auth(issuer)
                .json(&json!({"subject":subject}));
            let v = json_response(send(req, Duration::from_secs(10)).await?, 16384).await?;
            if v["instance_id"] != identity {
                return Err(upstream("设备邀请来自其他 OIS。"));
            }
            let host = resource_id(&v, "host_id")?;
            let expires = string(&v, "expires_at", 64)?;
            if !chrono::DateTime::parse_from_rfc3339(expires).is_ok_and(|t| t > chrono::Utc::now())
            {
                return Err(upstream("设备邀请已过期。"));
            }
            let invite = json!({"url":external.origin().ascii_serialization(),"host_id":host,
                "instance_id":identity,"pairing_id":resource_id(&v,"pairing_id")?,
                "poll_token":string(&v,"poll_token",1024)?,"expires_at":expires});
            Ok(
                json!({"host_id":host,"instance_id":identity,"expires_at":expires,
                "command":windows_command(&web,&digest,&invite)}),
            )
        }
        _ => Err(bad("设备邀请只接受空参数或指定 Host 的状态查询。")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn single_line_with_pinned_download_and_no_ambient_credentials() {
        let command = windows_command(
            &origin("https://agent.example").unwrap(),
            &"a".repeat(64),
            &json!({"host_id":"device-1","poll_token":"once'only\nsecond"}),
        );
        assert_eq!(command.lines().count(), 1);
        assert!(command.contains("once''only\\nsecond"));
        assert!(command.contains("https://agent.example/api/oi/downloads/"));
        assert!(command.find("Get-FileHash").unwrap() < command.find("Expand-Archive").unwrap());
        assert!(command.contains("finally"));
        assert!(!command.contains("Bearer"));
    }
}

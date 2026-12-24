//! Operator-owned device management. No model tool, session or OI plugin
//! credential is minted here, and nothing from a device is added to a prompt.
use super::*;

#[cfg(test)]
mod tests;

fn allowed(action: &str) -> bool {
    matches!(
        action,
        "get_host"
            | "list_apps"
            | "list_instances"
            | "search_packages"
            | "plan_install"
            | "install_app"
            | "upgrade_app"
            | "uninstall_app"
            | "start_instance"
            | "stop_instance"
            | "remove_instance"
    )
}

fn route(method: &str, rest: &[&str], body: &Value) -> Result<(String, bool), ApiError> {
    match (method, rest) {
        ("GET", []) if body == &json!({}) => Ok(("/api/v1/host/devices".into(), true)),
        ("POST", [channel, action]) if allowed(action) => {
            let channel = resource_id(&json!({"channel":channel}), "channel")
                .map_err(|_| bad("无效的设备标识。"))?;
            if body.to_string().len() > 64 * 1024 {
                return Err(bad("设备操作参数过长。"));
            }
            if let Some(fields) = body.as_object()
                && fields.keys().any(|k| {
                    matches!(
                        k.as_str(),
                        "subject"
                            | "token"
                            | "channel"
                            | "url"
                            | "action"
                            | "connection"
                            | "registry"
                    )
                })
            {
                return Err(bad("不能改写当前设备、连接或授权对象。"));
            }
            // A modification must refer to a release the operator actually saw.
            // OIS validates the argument schema and OIC binds an install to its plan.
            if matches!(*action, "plan_install" | "upgrade_app")
                && (!body["sha256"]
                    .as_str()
                    .is_some_and(|v| v.len() == 64 && v.bytes().all(|c| c.is_ascii_hexdigit()))
                    || !body["version"]
                        .as_str()
                        .is_some_and(|v| !v.is_empty() && v != "latest"))
            {
                return Err(bad("请选择要安装的具体版本并核对摘要。"));
            }
            Ok((
                format!("/api/v1/host/devices/{channel}/actions/{action}"),
                false,
            ))
        }
        _ => Err(bad("不支持的设备管理操作。")),
    }
}

// Use the same signed-in site and checksum as 'Add device'. The original
// pairing stays in place; both identities are checked again by the local CLI.
// Never inject a display name, remote config path or bearer into the command.
fn enable_command(web: &Url, digest: &str, host: &str, instance: &str) -> String {
    let url = ps_quote(web.join(DOWNLOAD).unwrap().as_str());
    let host = ps_quote(host);
    let instance = ps_quote(instance);
    format!(
        r#"& {{ $ErrorActionPreference='Stop'; $ProgressPreference='SilentlyContinue'; $device={host}; $root=Join-Path $env:LOCALAPPDATA ('Loom\devices\'+$device); $cfg=Join-Path $root 'oic.yaml'; if (!(Test-Path -LiteralPath $cfg -PathType Leaf)) {{ $cfg=Read-Host 'Path to the existing oic.yaml'; $cfg=(Get-Item -LiteralPath $cfg -ErrorAction Stop).FullName; $root=Split-Path -Parent $cfg }}; $dir=Join-Path $root ([guid]::NewGuid().ToString('N')); [void][IO.Directory]::CreateDirectory($dir); $zip=Join-Path $dir 'client.zip'; try {{ Invoke-WebRequest -UseBasicParsing -Uri {url} -OutFile $zip; if ((Get-FileHash -LiteralPath $zip -Algorithm SHA256).Hash -ne '{digest}') {{ throw 'Invalid OIC package' }}; Expand-Archive -LiteralPath $zip -DestinationPath $dir; $ref=Get-Content -LiteralPath (Join-Path $dir 'workspace-bundle\bundle.yaml') -Raw | ConvertFrom-Json; if ($ref.registry_join -ne 1 -or $ref.publisher -notmatch '^[a-zA-Z0-9][a-zA-Z0-9._-]{{0,99}}$') {{ throw 'Registry installer required' }}; $opts=@(); $delegate=Read-Host 'Optional existing packages to manage (comma-separated, blank for none)'; if ($delegate) {{ $opts+=@('--delegate',$delegate) }}; $folder=Read-Host 'Optional directory for a new read-only workspace (blank for none)'; if ($folder) {{ $opts+=@('--workspace-root',$folder) }}; & (Join-Path $dir 'oic.exe') --config $cfg app-management enable --connection default --publisher $ref.publisher --expect-host $device --expect-instance {instance} --restart @opts; if ($LASTEXITCODE -ne 0) {{ throw 'OIC authorization was not completed' }} }} finally {{ Remove-Item -LiteralPath $zip -Force -ErrorAction SilentlyContinue }} }}"#
    )
}

fn device_list(value: &Value, identity: &str, installer: Option<(&Url, &str)>) -> ApiResult {
    let items = value["items"]
        .as_array()
        .ok_or_else(|| upstream("OIS 设备列表格式不正确。"))?;
    let mut devices = Vec::new();
    for item in items {
        let host = resource_id(item, "host")?;
        let channel = resource_id(item, "channel")?;
        let actions: Vec<_> = item["actions"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(Value::as_str)
            .filter(|a| allowed(a))
            .collect();
        let mut row = json!({"host":host,"channel":channel,"name":item["name"],
            "platform":item["platform"],"arch":item["arch"],"online":item["online"]==true,
            "managed":item["managed"]==true,"actions":actions});
        if (item["platform"] == "windows"
            || item["platform"].as_str().unwrap_or_default().is_empty())
            && let Some((web, digest)) = installer
        {
            row["enable_command"] = Value::String(enable_command(web, digest, &host, identity));
        }
        devices.push(row);
    }
    Ok(json!({"items":devices}))
}

// Never forward the raw OIC settings, source URLs, credential references,
// paths, worker diagnostics or environment to the WebUI.
fn projection(v: &Value, fields: &[&str]) -> Value {
    Value::Object(
        fields
            .iter()
            .filter_map(|&k| v.get(k).map(|v| (k.to_owned(), v.clone())))
            .collect(),
    )
}
fn project_result(value: &Value) -> ApiResult {
    if !value.is_object() {
        return Err(upstream("设备未返回有效操作结果。请刷新设备状态。"));
    }
    let mut result = projection(
        value,
        &[
            "name",
            "host",
            "channel",
            "platform",
            "arch",
            "version",
            "sha256",
            "plan_id",
            "installed",
            "bundle",
            "requires_stop",
            "restarted",
            "uninstalled",
            "retained_packages",
            "removed",
            "released_instances",
            "started",
            "stopped",
            "instance_id",
            "ready",
            "published",
            "registered",
            "manageable",
            "next_cursor",
        ],
    );
    for field in ["items", "apps", "packages", "bundles", "instances"] {
        if let Some(rows) = value[field].as_array() {
            result[field] = Value::Array(
                rows.iter()
                    .map(|row| {
                        let mut item = projection(
                            row,
                            &[
                                "kind",
                                "publisher",
                                "publisher_allowed",
                                "name",
                                "version",
                                "platform",
                                "arch",
                                "size_bytes",
                                "sha256",
                                "deprecated",
                                "description",
                                "actions",
                                "packages",
                                "manageable",
                                "instance_id",
                                "package",
                                "bundle",
                                "autostart",
                                "owned_instances",
                                "cleanup_revision",
                                "published",
                                "registered",
                                "ready",
                                "revision",
                            ],
                        );
                        if row["registry"].is_object() {
                            item["registry"] = projection(
                                &row["registry"],
                                &["name", "publisher", "kind", "package", "version"],
                            );
                        }
                        item
                    })
                    .collect(),
            );
        }
    }
    Ok(result)
}

async fn response(rsp: Response) -> ApiResult {
    if rsp.status().is_success() {
        return json_response(rsp, 4 * 1024 * 1024).await;
    }
    let status = rsp.status();
    let mut r = rsp;
    let mut data = Vec::new();
    while let Ok(Some(chunk)) = r.chunk().await {
        if data.len() + chunk.len() > 16384 {
            break;
        }
        data.extend_from_slice(&chunk);
    }
    let message = serde_json::from_slice::<Value>(&data)
        .ok()
        .and_then(|v| v["error"]["message"].as_str().map(str::to_owned))
        .unwrap_or_default();
    let hint = if status == StatusCode::UNAUTHORIZED {
        "OIS 设备管理授权无效，请检查站点配置。"
    } else if status == StatusCode::FORBIDDEN {
        "当前设备未允许这项操作，请核对本机授权和应用归属。"
    } else if status == StatusCode::NOT_FOUND {
        "未找到该设备或应用，请刷新设备列表并核对 OIS 版本。"
    } else if message.contains("release owned instances") {
        "仍有关联实例，请先停止管理实例，刷新后重新确认移除范围。"
    } else if message.contains("remove Bundle instance") {
        "请先停止并移除该 Bundle 的实例，再卸载 Bundle。"
    } else if message.contains("workspace installation") || message.contains("workspace root") {
        "请在设备本机授权只读目录，再输入完全相同的目录。"
    } else if message.contains("still used") || message.contains("in use") {
        "仍有实例或 Bundle 在使用这个包，请先移除引用。"
    } else if message.contains("offline") {
        "设备已离线，请在设备重新连接后重试。"
    } else if message.contains("another owner")
        || message.contains("local approval")
        || message.contains("delegated scope")
    {
        "此操作需要在设备本机确认权限。"
    } else if message.contains("already installed") {
        "应用已经安装，请在「我的设备」查看可用更新。"
    } else if message.contains("plan") {
        "安装计划已变化或不可用，请重新预览。"
    } else if message.contains("digest") || message.contains("sha256") {
        "发布内容与已选版本不一致，请刷新应用列表。"
    } else {
        "设备未完成操作，请检查授权、已安装版本和运行环境后刷新。"
    };
    Err(ApiError(
        if status == StatusCode::UNAUTHORIZED {
            StatusCode::BAD_GATEWAY
        } else {
            status
        },
        hint.to_owned(),
    ))
}

pub(crate) async fn handle(
    app: &App,
    who: &Identity,
    method: &str,
    agent: &str,
    rest: &[&str],
    body: &Value,
) -> ApiResult {
    let (path, list) = route(method, rest, body)?;
    let Site {
        internal,
        identity,
        subject,
        ..
    } = site(app, who, agent).await?;
    let http = &app.catalog.oi_http;
    let issuer = setting("LOOM_OI_DEVICE_ISSUER")?;
    verify_identity(http, &internal, &identity)
        .await
        .map_err(|_| upstream("OIS 身份校验失败。"))?;
    let payload = if list {
        json!({"subject": subject})
    } else {
        json!({"subject":subject,"arguments":body})
    };
    let req = http
        .post(internal.join(&path).unwrap())
        .header("Loom-Expected-Instance", &identity)
        .bearer_auth(issuer)
        .json(&payload);
    let v = response(send(req, Duration::from_secs(100)).await?).await?;
    if v["instance_id"] != identity {
        return Err(upstream("设备响应来自其他 OIS。"));
    }
    if list {
        let web = endpoint("LOOM_RA_PUBLIC_URL").ok();
        let archive = distribution().ok();
        let installer = web
            .as_ref()
            .zip(archive.as_ref().map(|(_, sha)| sha.as_str()));
        return device_list(&v, &identity, installer);
    }
    project_result(&v["result"])
}

//! Narrow capability for a policy-approved Run. No administrator identity,
//! management URL, enrollment subject or installer is accepted from the tool.
use super::*;
#[cfg(test)]
mod tests;

fn agent_site<'a>(
    app: &App,
    run: &'a Value,
    connection: &str,
) -> Result<(Site, &'a str, &'a str), ApiError> {
    let owner = string(run, "owner", 256)?;
    let agent = string(run, "agent_id", 256)?;
    let subject = app
        .catalog
        .device_connection_subject(owner, agent, connection)
        .map_err(|_| bad("当前 Agent 无法使用这条设备连接。"))?;
    Ok((
        Site {
            internal: endpoint("LOOM_OI_LOCAL_URL")?,
            identity: setting("LOOM_OI_LOCAL_INSTANCE_ID")?,
            connection: connection.to_owned(),
            subject,
        },
        owner,
        agent,
    ))
}

fn managed_devices(list: &Value, target: Option<(&str, &str)>) -> Value {
    let items = list["items"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|d| d["online"] == true && d["managed"] == true && d["host"] == d["channel"])
        .filter(|d| {
            target.is_none_or(|(host, action)| {
                d["host"] == host
                    && d["actions"]
                        .as_array()
                        .is_some_and(|a| a.iter().any(|v| v == action))
            })
        })
        .map(|d| projection(d, &["name", "host", "channel", "managed", "online"]))
        .collect::<Vec<_>>();
    json!({"items":items})
}

async fn inventory(app: &App, site: &Site) -> ApiResult {
    let (path, list) = route("GET", &[], &json!({}))?;
    let v = device_request(app, site, &path, list, &json!({})).await?;
    device_list(&v, &site.identity, None)
}

fn agent_error(e: ApiError) -> anyhow::Error {
    anyhow::Error::msg(e.1)
}

pub(crate) async fn agent_devices(app: &App, run: &Value, connection: &str) -> Result<Value> {
    let (site, _, _) = agent_site(app, run, connection).map_err(agent_error)?;
    let list = inventory(app, &site).await.map_err(agent_error)?;
    Ok(managed_devices(&list, None))
}

fn only(body: &Value, fields: &[&str]) -> bool {
    body.as_object()
        .is_some_and(|o| o.keys().all(|k| fields.contains(&k.as_str())))
}

fn registry_app(source: &Value) -> bool {
    let Some(s) = source.as_str() else {
        return false;
    };
    let mut parts = s.split('/');
    parts.next() == Some("app")
        && (0..2).all(|_| {
            parts
                .next()
                .is_some_and(|p| resource_id(&json!({"id":p}), "id").is_ok())
        })
        && parts.next().is_none()
}

// An ordinary OIC plan (including an operator's Bundle preview) is never
// eligible here. Only OIS verifies the signature, subject and target.
fn publication_plan(plan: &Value) -> Option<&str> {
    let mut fields = plan.as_str()?.strip_prefix("dev1.")?.split('.');
    let raw = fields.next()?;
    [raw, fields.next()?, fields.next()?]
        .iter()
        .all(|id| id.len() == 64 && id.bytes().all(|b| b.is_ascii_hexdigit()))
        .then_some(raw)
        .filter(|_| fields.next().is_none())
}

fn agent_route(host: &str, action: &str, body: &Value) -> Result<String, ApiError> {
    let (path, _) = route("POST", &[host, action], body)?;
    let ok = match action {
        "search_packages" => {
            only(body, &["keyword", "limit", "cursor"])
                && body["keyword"].is_string()
                && body.get("cursor").is_none_or(Value::is_string)
                && body
                    .get("limit")
                    .is_none_or(|n| n.as_u64().is_some_and(|i| (1..=100).contains(&i)))
        }
        "plan_install" => {
            only(body, &["source", "version", "sha256", "instance"])
                && registry_app(&body["source"])
                && only(&body["instance"], &["name"])
                && (body["instance"].get("name").is_none()
                    || resource_id(&body["instance"], "name").is_ok())
        }
        "install_app" => only(body, &["plan_id"]) && publication_plan(&body["plan_id"]).is_some(),
        _ => false,
    };
    if !ok {
        return Err(bad(
            "仅支持搜索设备应用、预览和安装已固定版本的 Registry 单个应用。",
        ));
    }
    Ok(path)
}

fn agent_result(host: &str, action: &str, body: &Value, data: &Value) -> ApiResult {
    let mut out = project_result(data)?;
    if action == "search_packages" {
        return Ok(projection(&out, &["items", "next_cursor"]));
    }
    if out["host"] != host || out["channel"] != host {
        return Err(upstream("设备回执与请求的目标不一致。"));
    }
    if action == "plan_install" {
        if publication_plan(&out["plan_id"]).is_none()
            || out["sha256"] != body["sha256"]
            || out["version"] != body["version"]
        {
            return Err(upstream("设备安装计划与所选版本不一致。"));
        }
    } else {
        if out["plan_id"].as_str() != publication_plan(&body["plan_id"]) {
            return Err(upstream(
                "设备回执与已确认的安装计划不一致。请检查设备状态。",
            ));
        }
        out["plan_id"] = body["plan_id"].clone();
    }
    Ok(out)
}

pub(crate) async fn agent_device_action(
    app: &App,
    run: &Value,
    connection: &str,
    host: &str,
    action: &str,
    body: &Value,
) -> Result<Value> {
    let path = agent_route(host, action, body).map_err(agent_error)?;
    let (site, owner, agent) = agent_site(app, run, connection).map_err(agent_error)?;
    let list = inventory(app, &site).await.map_err(agent_error)?;
    let matched = managed_devices(&list, Some((host, action)));
    ensure!(
        matched["items"]
            .as_array()
            .is_some_and(|rows| rows.len() == 1),
        "设备离线、未接入当前 Agent 或尚未授权此操作。"
    );
    // The delegated install tool requires use in this Session. Only this
    // server-side path can request a signed grant after validating the
    // delegation. The model cannot supply the grant flag or recipient.
    let mut request = body.clone();
    if action == "plan_install" {
        request["grant"] = json!(true);
    }
    let v = device_request(app, &site, &path, false, &request)
        .await
        .map_err(agent_error)?;
    let mut out = agent_result(host, action, body, &v["result"]).map_err(agent_error)?;
    reconcile_device(
        app,
        owner,
        agent,
        connection,
        &[host, action],
        body,
        &mut out,
    )
    .await;
    Ok(out)
}

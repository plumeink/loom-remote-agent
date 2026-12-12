//! Two-phase OIC installs. Only the verified management Service can propose a
//! plan. Model arguments reference the proposal but cannot supply grant data.
use super::*;

fn manager(tool: &Value, action: &str) -> bool {
    tool["source"] == "oi"
        && tool["binding"]["host_manager"] == true
        && tool["binding"]["source"]["action"] == action
}

fn matches_host(tool: &Value, data: &Value) -> bool {
    data["host"] == tool["binding"]["host"]
        && data["channel"] == tool["binding"]["source"]["channel"]
}

fn artifacts(data: &Value) -> Vec<Value> {
    objects(&data["packages"])
        .iter()
        .map(|p| {
            let source = p["source"]
                .as_str()
                .and_then(|s| reqwest::Url::parse(s).ok())
                .filter(|u| matches!(u.scheme(), "http" | "https"))
                .map(|u| format!("{}{}", u.origin().ascii_serialization(), u.path()));
            json!({"name":p["name"],"version":p["version"],"sha256":p["sha256"],"source":source})
        })
        .collect()
}

pub(crate) fn receipt(tool: &Value, out: &mut Value, patch: &mut Value) {
    if out["isError"] == true {
        return;
    }
    let data = &out["structuredContent"];
    if manager(tool, "plan_install")
        && matches_host(tool, data)
        && data["plan_id"].as_str().is_some_and(|v| !v.is_empty())
        && data["instances"].is_array()
        && data["packages"].as_array().is_some_and(|p| !p.is_empty())
    {
        // Keep private instance configuration and source URLs out of the review.
        let packages = artifacts(data);
        patch["oi_install_plan"] = json!({"plan_id":data["plan_id"],"host":data["host"],"channel":data["channel"],
            "instance":tool["instance"],"settings_revision":tool["settings_revision"],
            "toolset":tool["toolset"],"packages":packages,"instances":targets(data)});
    }
    if manager(tool, "install_app") {
        if out.pointer("/_meta/ra_install_ready") == Some(&Value::Bool(true)) {
            patch["install_ready"] = json!(true);
            out["_meta"]
                .as_object_mut()
                .unwrap()
                .remove("ra_install_ready");
        } else {
            out["install_access"] = json!({"state":"not_selected","reason":
                "No approved publication was verified in the OIS catalog. Check registration and permissions."});
        }
    }
}

fn targets(data: &Value) -> Vec<Value> {
    objects(&data["instances"])
        .iter()
        .map(|i| json!({"name":i["name"],"package":i["package"],"service":i["service"]}))
        .collect()
}

/// Returns whether to suspend the invocation for a single combined approval.
pub(super) fn prepare(app: &App, w: &Work, tool: &Value, call: &Value) -> Result<bool> {
    if tool["source"] != "oi" || tool["binding"]["workspace"].is_object() {
        return Ok(false);
    }
    let owner = s(&w.run, "owner")?;
    let session = app.db.get(owner, "session", s(&w.run, "session_id")?)?;
    if (session["services"].is_array() || tool["binding"]["host_manager"] == true)
        && !objects(&session["services"]).contains(&tool["toolset"])
    {
        bail!("Service is not selected in this Session")
    }
    if !manager(tool, "install_app") {
        return Ok(false);
    }
    let plan_id = s(&call["arguments"], "plan_id")?;
    let plans = app.db.installation_plans(owner, s(&w.run, "id")?)?;
    let plan = plans
        .iter()
        .rev()
        .find(|p| {
            p["plan_id"] == plan_id
                && matches_host(tool, p)
                && p["instance"] == tool["instance"]
                && p["settings_revision"] == tool["settings_revision"]
                && p["toolset"] == tool["toolset"]
        })
        .ok_or_else(|| anyhow!("Run plan_install on this Host in this Run before installing"))?;
    let review = app
        .catalog
        .install_review(&w.run, plan)
        .map_err(anyhow::Error::msg)?;
    if call["status"] == "approved" {
        if call["install_review"] != review || call["approval_decision"]["allow"] != true {
            bail!("installation plan or Agent permissions changed after approval")
        }
        return Ok(false);
    }
    let wait = review["needs_admin"] == true
        || tool["requires_approval"] == true
        || tool["approval"] == "required";
    let mut patch = json!({"install_review":review});
    if wait {
        patch["status"] = json!("awaiting_approval")
    }
    app.db.update_call(w, "tool_call", s(call, "id")?, patch)?;
    Ok(wait)
}

/// Registration alone proves neither publication nor authorization. Force an
/// authenticated lookup and let the receipt transaction verify actual sources.
pub(super) async fn reconcile(
    app: &App,
    w: &Work,
    tool: &Value,
    call: &Value,
    mut out: Value,
) -> Value {
    if !manager(tool, "install_app") || out["isError"] == true {
        return out;
    }
    if let Some(meta) = out.get_mut("_meta").and_then(Value::as_object_mut) {
        meta.remove("ra_install_ready");
    }
    let Ok(prior) = app.db.get(
        w.run["owner"].as_str().unwrap_or_default(),
        "tool_call",
        call["id"].as_str().unwrap_or_default(),
    ) else {
        return out;
    };
    if verify(
        app,
        tool,
        &prior["install_review"],
        &out["structuredContent"],
    )
    .await
    {
        if !out["_meta"].is_object() {
            out["_meta"] = json!({})
        }
        out["_meta"]["ra_install_ready"] = json!(true);
    }
    out
}

/// A preflight may refresh the authenticated catalog. It cannot authorize
/// activation; that requires the journal and ToolCall transaction as well.
pub(crate) async fn verify(app: &App, tool: &Value, review: &Value, data: &Value) -> bool {
    if !manager(tool, "install_app") || !review.is_object() {
        return false;
    }
    if data["installed"] != true
        || !matches_host(tool, data)
        || data["plan_id"] != review["plan_id"]
        || json!(targets(data)) != review["instances"]
        || json!(artifacts(data)) != review["packages"]
        || !objects(&data["instances"])
            .iter()
            .any(|i| i["service"].is_object())
        || objects(&data["instances"])
            .iter()
            .any(|i| i["service"].is_object() && i["ready"] != true)
    {
        return false;
    }
    let Some(instance) = tool["instance"].as_str() else {
        return false;
    };
    // Registration and publication race the installation receipt. Only a
    // fresh OIS catalog can prove publication, even when registered was true.
    let expected = objects(&review["instances"]);
    for delay in [0, 100, 300, 600, 1000, 1500] {
        if delay > 0 {
            tokio::time::sleep(std::time::Duration::from_millis(delay)).await;
        }
        let Ok(state) = app.catalog.refresh_oi(instance).await else {
            break;
        };
        if state["stale"] == true || state["error"].is_string() {
            break;
        }
        if expected
            .iter()
            .filter(|i| i["service"].is_object())
            .all(|i| {
                state["services"].as_array().is_some_and(|services| {
                    services
                        .iter()
                        .any(|s| s["service"] == i["service"]["name"] && s["ready"] == true)
                })
            })
        {
            return true;
        }
    }
    false
}

//! Agent-side Registry installation. Resolve the target and pinned artifact on
//! the server. Models supply neither credentials nor a Service or grant.
use super::*;
use crate::api::oi_connect::{agent_device_action, agent_devices};
use anyhow::ensure;
use std::collections::BTreeSet;

fn stable(version: &str) -> Option<[u64; 3]> {
    let parts = version
        .split('.')
        .map(|part| {
            if part.bytes().all(|c| c.is_ascii_digit()) && (part == "0" || !part.starts_with('0')) {
                part.parse().ok()
            } else {
                None
            }
        })
        .collect::<Option<Vec<_>>>()?;
    parts.try_into().ok()
}

fn eligible(row: &Value, publisher: &str) -> bool {
    row["kind"] == "app"
        && row["publisher_allowed"] == true
        && row["publisher"] == publisher
        && row["deprecated"] != true
        && row["name"].is_string()
        && row["version"].is_string()
        && row["sha256"]
            .as_str()
            .is_some_and(|s| s.len() == 64 && s.bytes().all(|c| c.is_ascii_hexdigit()))
}

fn release<'a>(rows: &'a [Value], name: &str, version: Option<&str>) -> Result<&'a Value> {
    ensure!(!name.is_empty(), "specify an exact package name");
    let mut matched: Vec<_> = rows
        .iter()
        .filter(|p| {
            p["name"]
                .as_str()
                .is_some_and(|n| n.eq_ignore_ascii_case(name))
                && match version {
                    Some(v) => p["version"] == v,
                    None => p["version"].as_str().and_then(stable).is_some(),
                }
        })
        .collect();
    matched.sort_by_key(|r| std::cmp::Reverse(r["version"].as_str().and_then(stable)));
    let r = *matched
        .first()
        .context("No matching trusted release. Search for exact package and version.")?;
    ensure!(
        !matched.iter().any(|x| x["name"] != r["name"]
            || (x["version"] == r["version"] && x["sha256"] != r["sha256"])),
        "ambiguous Registry release"
    );
    Ok(r)
}

async fn packages(
    app: &App,
    run: &Value,
    conn: &str,
    host: &str,
    publisher: &str,
    keyword: &str,
) -> Result<Vec<Value>> {
    let mut cursor = String::new();
    let mut matches = Vec::new();
    for _ in 0..16 {
        let data = agent_device_action(
            app,
            run,
            conn,
            host,
            "search_packages",
            &json!({"keyword":keyword,"limit":100,"cursor":cursor}),
        )
        .await?;
        matches.extend(
            objects(&data["items"])
                .into_iter()
                .filter(|p| eligible(p, publisher)),
        );
        let Some(next) = data["next_cursor"].as_str().filter(|s| !s.is_empty()) else {
            return Ok(matches);
        };
        ensure!(next != cursor, "Registry cursor did not advance");
        cursor = next.to_owned();
    }
    bail!("too many Registry results; narrow the package name")
}

fn check_release(receipt: &Value, artifact: &Value) -> Result<Value> {
    let [p] = receipt["packages"]
        .as_array()
        .context("missing package")?
        .as_slice()
    else {
        bail!("expected one Registry package")
    };
    let [i] = receipt["instances"]
        .as_array()
        .context("missing instance")?
        .as_slice()
    else {
        bail!("expected one new instance")
    };
    let name = s(artifact, "name")?;
    let registry = &p["registry"];
    ensure!(
        p["name"] == name
            && registry["kind"] == "app"
            && registry["package"] == name
            && registry["publisher"] == artifact["publisher"]
            && registry["version"] == artifact["version"]
            && ["version", "sha256"]
                .iter()
                .all(|k| p[*k] == artifact[*k] && receipt[*k] == artifact[*k])
            && i["package"] == name
            && i["name"] == name
            && i["service"]["name"].is_string(),
        "device plan does not match the selected Registry artifact or instance"
    );
    let actions = i["service"]["actions"]
        .as_array()
        .context("missing approved action set")?;
    let mut seen = BTreeSet::new();
    ensure!(
        !actions.is_empty()
            && actions.iter().all(
                |a| a.as_str().is_some_and(|v| !v.is_empty() && seen.insert(v))
                    && p["actions"].as_array().is_some_and(|all| all.contains(a))
            ),
        "invalid publication scope"
    );
    Ok(json!({"name":name,"package":name,"service":i["service"]}))
}

fn automatic(rule: &Value, name: &str) -> bool {
    rule["packages"]
        .as_array()
        .is_some_and(|l| l.iter().any(|x| x == name))
}

async fn prepare(app: &App, work: &Work, call: &Value, conn: &str, agent: &Value) -> Result<Value> {
    let args = &call["arguments"];
    let search = args["action"] == "search";
    ensure!(
        search || args["action"] == "install",
        "unknown device action"
    );
    if !search {
        ensure!(
            call["batch_size"].as_u64().unwrap_or(1) == 1,
            "call install alone, then use the published tools"
        )
    }
    let rules = &agent["grants"]["device_apps"];
    let devices = agent_devices(app, &work.run, conn).await?;
    let mut candidates = vec![];
    for d in objects(&devices["items"]) {
        let Some(host) = d["host"].as_str() else {
            continue;
        };
        if rules.get(host).is_none() {
            continue;
        }
        candidates.push(json!({"host":host,"name":d["name"],"publisher":rules[host]["publisher"]}))
    }
    let target = args["host"].as_str();
    // An offline device must not make a different one the implicit target.
    let only_grant = rules.as_object().is_some_and(|m| m.len() == 1);
    let matched: Vec<_> = candidates
        .iter()
        .filter(|d| {
            target.map_or(only_grant, |h| {
                d["host"] == h
                    || d["name"]
                        .as_str()
                        .is_some_and(|n| n.eq_ignore_ascii_case(h))
            })
        })
        .collect();
    let [d] = matched.as_slice() else {
        return Ok(
            json!({"installed":false,"devices":candidates,"next":"Choose the exact online authorized host. Do not guess a device."}),
        );
    };
    let host = s(d, "host")?;
    let rule = &rules[host];
    let publisher = s(rule, "publisher")?;
    let query = args["app"].as_str().unwrap_or("").trim();
    let rows = packages(
        app,
        &work.run,
        conn,
        host,
        publisher,
        &query.to_ascii_lowercase(),
    )
    .await?;
    if search {
        let items: Vec<_> = rows
            .iter()
            .take(30)
            .map(|r| {
                json!({"app":r["name"],"version":r["version"],
            "requires_admin":!automatic(rule,r["name"].as_str().unwrap_or_default())})
            })
            .collect();
        return Ok(json!({"device":d,"releases":items,"truncated":rows.len()>30}));
    }
    let r = release(&rows, query, args["version"].as_str())?;
    let name = s(r, "name")?;
    let source = format!("app/{publisher}/{name}");
    let plan = agent_device_action(
        app,
        &work.run,
        conn,
        host,
        "plan_install",
        &json!({
        "source":source,"version":r["version"],"sha256":r["sha256"],
        "instance":{"name":name},"publish":true}),
    )
    .await?;
    let instance = check_release(&plan, r)?;
    let set = app
        .catalog
        .device_service_id(conn, s(&instance["service"], "name")?)
        .map_err(anyhow::Error::msg)?;
    Ok(
        json!({"host":host,"channel":host,"instance":conn,"service_id":set,
        "plan_id":plan["plan_id"],"packages":[{"name":name,"version":r["version"],"source":source,"sha256":r["sha256"],"publisher":publisher}],
        "instances":[instance],"agent_id":agent["id"],"agent_revision":agent["revision"],
        "session_id":work.run["session_id"],"needs_admin":!automatic(rule,name)}),
    )
}

fn validated_selection(
    app: &App,
    work: &Work,
    call: &Value,
    review: &Value,
    session: &Value,
    result: &Value,
) -> Result<(Value, Value)> {
    let artifact = &review["packages"][0];
    let instance = check_release(result, artifact)?;
    ensure!(
        instance == review["instances"][0]
            && result["plan_id"] == review["plan_id"]
            && result["installed"] == true
            && result["instances"][0]["agent_available"] == true
            && result["refresh"] == "ready",
        "installation returned but the authorized publication has not been verified"
    );
    let run = &work.run;
    let owner = s(run, "owner")?;
    let agent = s(run, "agent_id")?;
    let mut next = session.clone();
    if next["services"].is_null() {
        next["services"] = app
            .catalog
            .legacy_services(owner, agent)
            .map_err(anyhow::Error::msg)?
    }
    let services = next["services"]
        .as_array_mut()
        .context("invalid Session selection")?;
    if !services.contains(&review["service_id"]) {
        services.push(review["service_id"].clone())
    }
    let (selection, refresh) = app
        .catalog
        .reselect_oi(run, &next, &objects(&call["directory"]))
        .map_err(anyhow::Error::msg)?;
    let (selected, _) = app
        .catalog
        .run_tools(owner, false, agent, &selection)
        .map_err(anyhow::Error::msg)?;
    let actions = instance["service"]["actions"]
        .as_array()
        .context("missing approved actions")?;
    let mut names = Vec::new();
    let mut actual = BTreeSet::new();
    let mut revision = None;
    for t in selected
        .as_array()
        .context("invalid selected tools")?
        .iter()
        .filter(|t| t["toolset"] == review["service_id"])
    {
        let b = &t["binding"];
        let action = s(&b["source"], "action")?;
        ensure!(
            t["source"] == "oi"
                && t["instance"] == review["instance"]
                && b["host"] == review["host"]
                && b["source"]["channel"] == review["channel"]
                && b["source"]["app"] == instance["name"]
                && b["device_app"]["publisher"] == artifact["publisher"]
                && b["device_app"]["package"] == artifact["name"]
                && actions.iter().any(|a| a == action)
                && actual.insert(action),
            "live Service binding differs from the approved device"
        );
        let expected = s(b, "expected_revision")?;
        ensure!(
            revision.replace(expected).is_none_or(|r| r == expected),
            "mixed Service revisions"
        );
        names.push(json!({"action":action,"name":s(t,"model_name")?, "target":s(t,"target")?}));
    }
    ensure!(
        actual.len() == actions.len(),
        "not all approved actions are available in this Run"
    );
    let receipt = json!({"installed":true,"host":review["host"],"app":artifact["name"],"version":artifact["version"],
        "service_id":review["service_id"],"service_revision":revision,"refresh":refresh,"tools":names,
        "next":"Ready in this Run. Continue the user's task using each returned name and target. Inspect parameters with top-level search_tools if offered or tools.describe(name) inside code_exec. Use tools.call(name, args) in Lua."});
    Ok((selection, receipt))
}

pub(super) async fn execute(app: &App, work: &Work, call: &Value) -> Result<Value> {
    let run = &work.run;
    let cid = s(call, "id")?;
    ensure!(
        call["entry"] == "direct"
            && call["parent_id"].is_null()
            && !run["context_branch"].is_object(),
        "device administration must be a direct Session call"
    );
    let owner = s(run, "owner")?;
    let agent_id = s(run, "agent_id")?;
    let sid = s(run, "session_id")?;
    let (conn, agent) = app
        .catalog
        .device_install_scope(run)
        .map_err(anyhow::Error::msg)?;
    let session = app.db.get(owner, "session", sid)?;
    let review = if call["install_review"].is_object() {
        call["install_review"].clone()
    } else {
        let planned = prepare(app, work, call, &conn, &agent).await?;
        if !planned["plan_id"].is_string() {
            return Ok(planned);
        }
        let mut patch = json!({"install_review":planned});
        let wait = planned["needs_admin"] == true;
        if wait {
            patch["status"] = json!("awaiting_approval")
        }
        app.db.update_call(work, "tool_call", cid, patch)?;
        if wait {
            return Ok(pending(cid));
        }
        planned
    };
    let host = s(&review, "host")?;
    let artifact = &review["packages"][0];
    let (current, now) = app
        .catalog
        .device_install_scope(run)
        .map_err(anyhow::Error::msg)?;
    let rule = &now["grants"]["device_apps"][host];
    ensure!(
        current == conn
            && review["instance"] == conn
            && review["session_id"] == sid
            && review["agent_id"] == agent_id
            && now["revision"] == review["agent_revision"]
            && rule["publisher"] == artifact["publisher"]
            && app
                .catalog
                .authorize(owner, false, agent_id, "device_apps", &call["directory"])
                .is_ok(),
        "device delegation changed during installation review"
    );
    ensure!(
        if review["needs_admin"] == true {
            call["status"] == "approved" && call["approval_decision"]["allow"] == true
        } else {
            automatic(rule, s(artifact, "name")?)
        },
        "installation requires admin approval"
    );
    ensure!(
        app.db.renew(work, app.cfg.lease_seconds)?,
        "run is no longer active"
    );
    // Never construct a replacement plan after approval or recovery. OIC
    // recognizes the persisted plan ID and returns its original receipt.
    let installed = agent_device_action(
        app,
        run,
        &conn,
        host,
        "install_app",
        &json!({"plan_id":review["plan_id"]}),
    )
    .await?;
    let admission = validated_selection(app, work, call, &review, &session, &installed).and_then(
        |(selection, receipt)| {
            let saved = app
                .db
                .commit_device_install(work, cid, &session, &selection, receipt)?;
            Ok(result_of(&saved))
        },
    );
    match admission {
        Ok(receipt) => Ok(receipt),
        Err(err) => Ok(
            json!({"installed":installed["installed"],"app":artifact["name"],"selected":false,
            "reason":err.to_string(),"next":"Do not repeat installation. Check publication and permission before using this app."}),
        ),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn release_is_pinned_to_exact_package_publisher_build_and_version() {
        let item = json!({"name":"viewer","kind":"app","publisher_allowed":true,"publisher":"lab","version":"1.0.2","sha256":"a".repeat(64)});
        assert!(eligible(&item, "lab"));
        assert!(!eligible(&item, "other"));
        let mut next = item.clone();
        next["version"] = json!("1.0.12");
        let mut rc = item.clone();
        rc["version"] = json!("2.0.0-rc");
        let mut rows = vec![next.clone(), item, rc];
        assert_eq!(release(&rows, "Viewer", None).unwrap()["version"], "1.0.12");
        assert_eq!(
            release(&rows, "viewer", Some("1.0.2")).unwrap()["version"],
            "1.0.2"
        );
        assert!(release(&rows, "view", None).is_err());
        next["sha256"] = json!("b".repeat(64));
        rows.push(next);
        assert!(release(&rows, "viewer", None).is_err());
    }

    #[test]
    fn publication_requires_exact_registry_origin_and_static_actions() {
        let item =
            json!({"name":"viewer","version":"1.0.2","sha256":"a".repeat(64),"publisher":"lab"});
        let mut package = item.clone();
        package["registry"] =
            json!({"package":"viewer","kind":"app","version":"1.0.2","publisher":"lab"});
        package["actions"] = json!(["read", "preview"]);
        let receipt = json!({"version":item["version"],"sha256":item["sha256"],"packages":[package],"instances":[
            {"name":"viewer","package":"viewer","service":{"name":"device-viewer","actions":["preview"]}}]});
        check_release(&receipt, &item).unwrap();
        for (path, bad) in [
            ("/packages/0/registry/publisher", json!("other")),
            ("/packages/0/sha256", json!("b".repeat(64))),
            ("/instances/0/name", json!("other")),
            ("/instances/0/service/actions", json!(["install"])),
            ("/instances/0/service/actions", json!(["read", "read"])),
            ("/instances/0/service/actions", json!([])),
        ] {
            let mut damaged = receipt.clone();
            *damaged.pointer_mut(path).unwrap() = bad;
            assert!(check_release(&damaged, &item).is_err(), "{path}");
        }
    }
}

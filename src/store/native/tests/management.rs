use super::*;

const ACTIONS: &[&str] = &[
    "list_agents",
    "get_agent",
    "create_agent",
    "update_agent",
    "delete_agent",
    "list_agent_revisions",
    "restore_agent",
    "preview_agent",
    "call_agent",
    "list_sessions",
    "get_session",
    "create_session",
    "update_session",
    "send_message",
    "list_runs",
    "get_run",
    "control_run",
    "list_events",
    "list_tools",
    "list_toolsets",
    "list_workspaces",
    "list_services",
    "list_models",
    "list_plugins",
    "get_plugin",
    "install_plugin",
    "update_plugin",
    "refresh_catalog",
];

fn peers() -> Endpoint {
    let mut ep = endpoint("ois");
    ep.entries = ACTIONS
        .iter()
        .map(|name| {
            json!({
                "service":"admin-tools","action":name,
                "expected_source":{"channel":"ra-main","app":"remote-agent","action":name},
                "principal":"test-client","owner":"user","agents":["research","manager"],
                "fields":["description"],"caller_agents":["manager"],"caller_peer":"ra",
                "allow_created_agents":true
            })
        })
        .collect();
    ep
}

fn replica(home: &Path) -> App {
    let mut a = app(home);
    a.db = Store::open(home.join("state/loom.db"))
        .unwrap()
        .with_catalog(a.catalog.clone())
        .unwrap();
    a
}

fn initial(home: &Path) -> App {
    let a = replica(home);
    for id in ["manager", "research", "outside"] {
        a.catalog
            .create_agent("user", false, json!({"id":id,"name":id}))
            .unwrap();
    }
    a
}

fn command(a: &App, ep: &Endpoint, action: &str, args: Value, decision: &str) -> Envelope {
    let sender = Peer::new(&ep.realm, &ep.endpoint, &ep.peer, ep.key.as_bytes()).unwrap();
    let entry = ep.entries.iter().find(|i| i["action"] == action).unwrap();
    let payload = json!({"service":entry["service"],"action":action,"expected_source":entry["expected_source"],
        "principal":entry["principal"],"arguments":args,"decision_id":decision,
        "caller":{"agent_id":"manager","owner":"user","deployment":a.db.instance_id().unwrap()},"caller_peer":"ra"});
    sender
        .command(
            "oi.invoke",
            &id("request"),
            None,
            &(chrono::Utc::now() + chrono::Duration::seconds(90))
                .to_rfc3339_opts(chrono::SecondsFormat::Millis, true),
            payload,
        )
        .unwrap()
}

async fn deliver(a: &App, ep: &Endpoint, packet: &Envelope) -> Value {
    receive(a, ep, packet).await;
    let reply =
        a.db.read(|c| {
            let found =
                a.db.journal
                    .lookup(
                        c,
                        &ep.realm,
                        &ep.endpoint,
                        &ep.peer,
                        "test-client",
                        packet.field("request_id"),
                    )
                    .unwrap()
                    .unwrap();
            Ok(found.1.unwrap())
        })
        .unwrap();
    reply["payload"].clone()
}
async fn call(a: &App, ep: &Endpoint, action: &str, args: Value) -> Value {
    let packet = command(a, ep, action, args, &id("decision"));
    let output = deliver(a, ep, &packet).await;
    assert!(output.get("error").is_none(), "{action} failed: {output}");
    output["result"].clone()
}

#[test]
fn all_publications_expose_actual_schemas_and_fixed_entry_has_no_recipient_override() {
    let mut ep = peers();
    let manifest = ep.manifest().unwrap().unwrap();
    let members = manifest["apps"][0]["actions"].as_array().unwrap();
    assert_eq!(members.len(), 28);
    for member in members {
        let schema = &member["input_schema"];
        assert_eq!(schema["additionalProperties"], false);
        assert!(jsonschema::validator_for(schema).is_ok());
        assert!(
            !schema["properties"]
                .as_object()
                .unwrap()
                .contains_key("caller")
        );
    }
    let index = ep
        .entries
        .iter()
        .position(|e| e["action"] == "call_agent")
        .unwrap();
    let mut fixed = ep.entries[index].clone();
    fixed["agent_id"] = "research".into();
    ep.entries.push(fixed.clone());
    assert!(ep.manifest().is_err());
    ep.entries = vec![fixed];
    let manifest = ep.manifest().unwrap().unwrap();
    let schema = &manifest["apps"][0]["actions"][0]["input_schema"];
    let validator = jsonschema::validator_for(schema).unwrap();
    assert!(validator.is_valid(&json!({"content":"hi"})));
    assert!(
        validator.is_valid(&json!({"content":"hi","occasion_key":["wechat","a1","group","g1"]}))
    );
    assert!(!validator.is_valid(&json!({"content":"hi","agent_id":"other"})));
    assert!(!validator.is_valid(&json!({"content":"hi","session_id":"s"})));
    ep.entries[0]["expected_source"]["app"] = json!("unknown");
    assert!(ep.manifest().is_err());
}

#[tokio::test]
async fn fixed_recipient_does_not_replace_caller_authorization() {
    let dir = tempfile::tempdir().unwrap();
    let a = initial(dir.path());
    let mut ep = peers();
    ep.entries.retain(|e| e["action"] == "call_agent");
    let config = ep.entries[0].as_object_mut().unwrap();
    config.insert("agent_id".into(), json!("research"));
    config.remove("caller_agents");
    config.remove("caller_peer");
    let packet = command(&a, &ep, "call_agent", json!({"content":"hi"}), "fixed");
    assert_eq!(
        deliver(&a, &ep, &packet).await["error"]["code"],
        "ENTRY_DENIED"
    );
}

#[tokio::test]
async fn session_revision_retries_and_runtime_controls_across_replicas() {
    let dir = tempfile::tempdir().unwrap();
    let a = initial(dir.path());
    let b = replica(dir.path());
    let ep = peers();
    let new = json!({"agent_id":"research","title":"check","services":[],"workspaces":[]});
    let packet = command(&a, &ep, "create_session", new.clone(), "first");
    let out = deliver(&a, &ep, &packet).await;
    assert!(out["result"]["revision"].is_string(), "{out}");
    let session = &out["result"];
    assert_eq!(session["services"], json!([]));
    assert_eq!(session["workspaces"], json!([]));
    assert_eq!(out, deliver(&b, &ep, &packet).await);
    let duplicate = command(&a, &ep, "create_session", new, "first");
    assert_eq!(session, &deliver(&b, &ep, &duplicate).await["result"]);
    let conflict = command(
        &a,
        &ep,
        "create_session",
        json!({"agent_id":"research","title":"changed"}),
        "first",
    );
    assert_eq!(
        deliver(&b, &ep, &conflict).await["error"]["code"],
        "CONFLICT"
    );
    let sid = &session["id"];
    let current = call(&b, &ep, "get_session", json!({"session_id":sid})).await;
    assert_eq!(&current, session);
    let patch = json!({"session_id":sid,"patch":{"title":"renamed"},"expected_revision":current["revision"]});
    let updated = call(&a, &ep, "update_session", patch.clone()).await;
    assert_ne!(updated["revision"], current["revision"]);
    assert_eq!(updated["title"], "renamed");
    let stale = command(&b, &ep, "update_session", patch, "stale");
    assert_eq!(deliver(&b, &ep, &stale).await["error"]["code"], "CONFLICT");
    let sessions = call(&a, &ep, "list_sessions", json!({"agent_id":"research"})).await;
    assert_eq!(sessions["items"], json!([updated]));

    let message = json!({"session_id":sid,"content":"investigate"});
    let submitted = call(&a, &ep, "send_message", message).await;
    let rid = &submitted["run_id"];
    assert!(rid.is_string(), "{submitted}");
    let next = call(
        &b,
        &ep,
        "send_message",
        json!({"session_id":sid,"content":"go on"}),
    )
    .await;
    assert_eq!(rid, &next["run_id"]);
    let runs = call(
        &a,
        &ep,
        "list_runs",
        json!({"agent_id":"research","session_id":sid}),
    )
    .await;
    assert_eq!(runs["items"].as_array().unwrap().len(), 1);
    let stopped = call(
        &b,
        &ep,
        "control_run",
        json!({"action":"stop","run_id":rid,"input":"stop now"}),
    )
    .await;
    assert_eq!(stopped["applied"], true);
    let stopped = call(&a, &ep, "get_run", json!({"run_id":rid})).await;
    assert_eq!(stopped["status"], "cancelled");
    assert!(stopped.get("agent_snapshot").is_none());
    let continued = call(
        &a,
        &ep,
        "control_run",
        json!({"action":"continue","run_id":rid}),
    )
    .await;
    assert_eq!(continued["applied"], true);
    assert_ne!(&continued["run_id"], rid);
    let events = call(
        &b,
        &ep,
        "list_events",
        json!({"agent_id":"research","session_id":sid,"limit":1}),
    )
    .await;
    assert_eq!(events["items"].as_array().unwrap().len(), 1);
    assert!(events["next_cursor"].is_string());
    let page = call(
        &a,
        &ep,
        "list_events",
        json!({"session_id":sid,"cursor":events["next_cursor"]}),
    )
    .await;
    assert!(
        page["items"]
            .as_array()
            .unwrap()
            .iter()
            .any(|v| v["type"] == "run.cancelled")
    );
}

#[tokio::test]
async fn actor_scope_and_implicit_vs_explicit_recipient() {
    let dir = tempfile::tempdir().unwrap();
    let a = initial(dir.path());
    let ep = peers();
    let outside =
        a.db.create_session("user", json!({"agent_id":"outside"}))
            .unwrap();
    for (action, body) in [
        ("get_session", json!({"session_id":outside["id"]})),
        (
            "send_message",
            json!({"session_id":outside["id"],"content":"private"}),
        ),
        ("create_session", json!({"agent_id":"outside"})),
        (
            "create_session",
            json!({"agent_id":"research","services":["forged"]}),
        ),
        (
            "call_agent",
            json!({"agent_id":"outside","content":"private"}),
        ),
        (
            "call_agent",
            json!({"agent_id":"research","content":"private","session_id":"injected"}),
        ),
        (
            "delete_agent",
            json!({"agent_id":"manager","expected_revision":"r1"}),
        ),
        (
            "list_sessions",
            json!({"agent_id":"research","caller":{"agent_id":"manager"}}),
        ),
    ] {
        let packet = command(&a, &ep, action, body, &id("decision"));
        assert!(
            deliver(&a, &ep, &packet).await.get("error").is_some(),
            "{action}"
        );
    }
    for mut changed in [
        json!({"caller_peer":"other"}),
        json!({"caller_agents":["other"]}),
        json!({"caller_deployment":"wrong"}),
    ] {
        let mut bad = ep.clone();
        for entry in &mut bad.entries {
            entry
                .as_object_mut()
                .unwrap()
                .extend(changed.as_object_mut().unwrap().clone());
        }
        let packet = command(
            &a,
            &bad,
            "create_session",
            json!({"agent_id":"research"}),
            &id("decision"),
        );
        assert!(deliver(&a, &bad, &packet).await.get("error").is_some());
    }
    assert!(
        a.db.list("user", "run", None)
            .unwrap()
            .as_array()
            .unwrap()
            .is_empty()
    );
    let args = json!({"agent_id":"research","content":"check","occasion_key":["wechat","a1","group","g1"]});
    let packet = command(&a, &ep, "call_agent", args.clone(), "one");
    let first = deliver(&a, &ep, &packet).await;
    let packet = command(&a, &ep, "call_agent", args.clone(), "one");
    let again = deliver(&a, &ep, &packet).await;
    assert_eq!(first["result"], again["result"]);
    assert!(first["result"]["delivery_id"].is_string());
    assert!(first["result"].get("session_id").is_none());
    let mut changed = args.clone();
    changed["agent_id"] = "manager".into();
    let packet = command(&a, &ep, "call_agent", changed, "one");
    assert_eq!(deliver(&a, &ep, &packet).await["error"]["code"], "CONFLICT");
    call(&a, &ep, "call_agent", args).await;
    let sessions = call(&a, &ep, "list_sessions", json!({"agent_id":"research"})).await;
    assert_eq!(sessions["items"].as_array().unwrap().len(), 1);
    assert_eq!(
        a.db.list("user", "run", None)
            .unwrap()
            .as_array()
            .unwrap()
            .len(),
        1
    );
}

#[tokio::test]
async fn creation_grant_only_follows_original_service_and_actor() {
    let dir = tempfile::tempdir().unwrap();
    let a = initial(dir.path());
    let b = replica(dir.path());
    let ep = peers();
    let body = json!({"name":"New","spec":{"description":"test"}});
    let one = command(&a, &ep, "create_agent", body.clone(), "create");
    let result = deliver(&a, &ep, &one).await;
    assert!(result["result"]["id"].is_string(), "{result}");
    let agent = &result["result"]["id"];
    let two = command(&b, &ep, "create_agent", body, "create");
    assert_eq!(result["result"], deliver(&b, &ep, &two).await["result"]);
    let detail = call(&b, &ep, "get_agent", json!({"agent_id":agent})).await;
    assert_eq!(detail["description"], "test");
    let patch = json!({"agent_id":agent,"expected_revision":detail["revision"],"patch":{"description":"changed"}});
    let receipt = call(&b, &ep, "update_agent", patch.clone()).await;
    assert_ne!(receipt["revision"], detail["revision"]);
    let stale = command(&a, &ep, "update_agent", patch, "stale");
    assert_eq!(deliver(&a, &ep, &stale).await["error"]["code"], "CONFLICT");
    let mut unrelated = ep.clone();
    for entry in &mut unrelated.entries {
        entry["service"] = "other".into();
    }
    let unapproved = command(
        &a,
        &unrelated,
        "get_agent",
        json!({"agent_id":agent}),
        "forbidden",
    );
    assert_eq!(
        deliver(&a, &unrelated, &unapproved).await["error"]["code"],
        "ENTRY_DENIED"
    );
    let current = call(&a, &ep, "get_agent", json!({"agent_id":"manager"})).await;
    let self_update = command(
        &a,
        &ep,
        "update_agent",
        json!({"agent_id":"manager","expected_revision":current["revision"],"patch":{"description":"changed"}}),
        "denied",
    );
    assert_eq!(
        deliver(&a, &ep, &self_update).await["error"]["code"],
        "ENTRY_DENIED"
    );
    let deleted = call(
        &a,
        &ep,
        "delete_agent",
        json!({"agent_id":agent,"expected_revision":receipt["revision"]}),
    )
    .await;
    assert_eq!(deleted["deleted"], true);
    let query = command(&a, &ep, "get_agent", json!({"agent_id":agent}), "gone");
    assert_eq!(
        deliver(&a, &ep, &query).await["error"]["code"],
        "ENTRY_DENIED"
    );
}

#[tokio::test]
async fn refresh_jobs_are_scoped_and_durable() {
    let dir = tempfile::tempdir().unwrap();
    let a = initial(dir.path());
    let mut ep = peers();
    for entry in &mut ep.entries {
        entry["plugins"] = json!(["office"]);
    }
    a.catalog
        .manage(
            "user",
            true,
            "POST",
            "plugins",
            json!({"id":"office","enabled":true,"package":"internal-tools","version":"1.0.0"}),
        )
        .await
        .unwrap();
    let submitted = command(&a, &ep, "refresh_catalog", json!({}), "refresh");
    let result = deliver(&a, &ep, &submitted).await;
    assert_eq!(result["result"]["instances"], json!(["office"]), "{result}");
    let read_token = |a: &App| {
        a.db.read(|c| {
            Ok(c.query_row(
                "SELECT token FROM oi_refresh_tasks WHERE instance='office'",
                [],
                |r| r.get::<_, String>(0),
            )?)
        })
        .unwrap()
    };
    let initial = read_token(&a);
    let b = replica(dir.path());
    let duplicate = command(&b, &ep, "refresh_catalog", json!({}), "refresh");
    deliver(&b, &ep, &duplicate).await;
    assert_eq!(initial, read_token(&b));
    let denied = command(
        &a,
        &ep,
        "refresh_catalog",
        json!({"instance_id":"outside"}),
        "denied",
    );
    assert_eq!(
        deliver(&a, &ep, &denied).await["error"]["code"],
        "ENTRY_DENIED"
    );
    assert_eq!(initial, read_token(&b));
}

#[test]
fn outbound_identity_is_bound_to_run_only_for_management_sdk() {
    let store = Store::open(":memory:").unwrap();
    let (_, _, w) = setup(&store);
    let ep = peers();
    let command = |app: &str, route: Value| {
        let call=store.record_call(&w,"tool_call",json!({"call_key":id("key"),"tool_id":"tools.get_agent","arguments":{"caller":"fake"}})).unwrap();
        let cid = field(&call, "id").unwrap();
        let data = json!({"service":"admin-tools","action":"get_agent","expected_source":{"channel":"ra-main","app":app,"action":"get_agent"},"arguments":{"caller":"fake"}});
        store
            .submit_native(&w, cid, &ep, json!({"binding":{"routing_key":route}}), data)
            .unwrap();
        store
            .read(|c| Ok(ep.existing(c, &store.journal, cid).unwrap().unwrap().0))
            .unwrap()
    };
    let sent = command("remote-agent", Value::Null);
    assert_eq!(
        sent["payload"]["caller"],
        json!({"owner":"u","agent_id":"reader","deployment":store.instance_id().unwrap()})
    );
    assert_eq!(sent["payload"]["arguments"]["caller"], "fake");
    assert!(
        command("ordinary", Value::Null)["payload"]
            .get("caller")
            .is_none()
    );
    assert!(
        command("remote-agent", json!("host"))["payload"]
            .get("caller")
            .is_none()
    );
}

#[tokio::test]
async fn missing_agent_identity_requires_an_explicit_service_principal() {
    let dir = tempfile::tempdir().unwrap();
    let a = initial(dir.path());
    let ep = peers();
    let no_agent = || {
        let packet = command(
            &a,
            &ep,
            "get_agent",
            json!({"agent_id":"research"}),
            &id("nonce"),
        );
        let mut raw = (*packet).clone();
        let p = raw["payload"].as_object_mut().unwrap();
        p.remove("caller");
        p.remove("caller_peer");
        Envelope::new(raw).unwrap()
    };
    let packet = no_agent();
    assert_eq!(
        deliver(&a, &ep, &packet).await["error"]["code"],
        "ENTRY_DENIED"
    );
    let mut script = ep.clone();
    for entry in &mut script.entries {
        let settings = entry.as_object_mut().unwrap();
        settings.remove("caller_peer");
        settings.remove("caller_agents");
        settings.insert("service_principal".into(), true.into());
    }
    let allowed = no_agent();
    let response = deliver(&a, &script, &allowed).await;
    assert_eq!(response["result"]["id"], "research", "{response}");
    let as_agent = command(
        &a,
        &script,
        "get_agent",
        json!({"agent_id":"research"}),
        "opaque",
    );
    assert_eq!(
        deliver(&a, &script, &as_agent).await["error"]["code"],
        "ENTRY_DENIED"
    );
}

#[tokio::test]
async fn home_file_maintenance_replays_receipt_and_rejects_agent_fallback() {
    let dir = tempfile::tempdir().unwrap();
    let a = initial(dir.path());
    let b = replica(dir.path());
    let mut ep = endpoint("ois");
    ep.entries=["read_file","write_file"].into_iter().map(|name|json!({
        "service":"home","action":name,"expected_source":{"channel":"ra-main","app":"ra-home","action":name},
        "principal":"test-client","owner":"user","agents":["research"]
    })).collect();
    let script = |packet: &Envelope| {
        let mut raw = (**packet).clone();
        let p = raw["payload"].as_object_mut().unwrap();
        p.remove("caller");
        p.remove("caller_peer");
        Envelope::new(raw).unwrap()
    };
    let path = "agents/research/agent.yaml";
    let read = script(&command(&a, &ep, "read_file", json!({"path":path}), "read"));
    let file = deliver(&a, &ep, &read).await;
    let data = &file["result"];
    let mut agent: Value = serde_yaml::from_str(data["content"].as_str().unwrap()).unwrap();
    agent["description"] = "after".into();
    let patch = json!({"path":path,"expected_revision":data["revision"],"content":serde_yaml::to_string(&agent).unwrap()});
    let as_agent = command(&b, &ep, "write_file", patch.clone(), "as-agent");
    assert_eq!(
        deliver(&b, &ep, &as_agent).await["error"]["code"],
        "ENTRY_DENIED"
    );
    let write = script(&command(&a, &ep, "write_file", patch.clone(), "script"));
    let result = deliver(&a, &ep, &write).await;
    assert!(result["result"]["revision"].is_string(), "{result}");
    assert_ne!(result["result"]["revision"], data["revision"]);
    assert_eq!(deliver(&b, &ep, &write).await, result);
    let stale = script(&command(&b, &ep, "write_file", patch, "stale"));
    assert_eq!(deliver(&b, &ep, &stale).await["error"]["code"], "CONFLICT");
}

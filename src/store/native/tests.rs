//! Two independently authenticated OIS installations exposing the same API.
//! Exercise the actual RA transaction and Core journal without a Redis server.
use super::*;
use crate::store::tests::setup;
use crate::{
    catalog::Catalog,
    config::{Config, EventBusConfig},
    context::NoteStore,
    ModelRoutes,
};
use std::sync::RwLock;

fn app(home: &Path) -> App {
    let cfg = Config {
        home: home.to_owned(),
        bind: "".into(),
        event_bus: EventBusConfig::Local,
        role: "all".into(),
        workers: 1,
        lease_seconds: 120,
        tokens: BTreeMap::new(),
        models: BTreeMap::new(),
        default_model: None,
        max_rounds: None,
        note_threshold: 4096,
        note_budget: 8192,
        notification_targets: vec![],
    };
    App {
        db: Store::open(":memory:").unwrap(),
        cfg: Arc::new(cfg),
        catalog: Catalog::open(home).unwrap(),
        notes: Arc::new(NoteStore::new(home.to_owned())),
        http: reqwest::Client::new(),
        ready: Default::default(),
        suggestion_slots: Arc::new(tokio::sync::Semaphore::new(1)),
        models: Arc::new(RwLock::new(ModelRoutes::default())),
    }
}

fn endpoint(id: &str) -> Endpoint {
    serde_json::from_value(json!({"realm":"tools","endpoint":id,"peer":"ra",
        "key":format!("test-{id}")}))
    .unwrap()
}

fn body() -> Value {
    json!({"instance_ref":"project","action":"write_file","expected_source":{
        "channel":"server","app":"files","action":"write_file"
    },"arguments":{"path":"shared.md","text":"sample"}})
}

fn submit(store: &Store, work: &Work, ep: &Endpoint) -> Envelope {
    let call=store.record_call(work,"tool_call",json!({
        "call_key":format!("0:{}",ep.endpoint),"tool_id":format!("{}.project.write_file",ep.endpoint),
        "arguments":body()["arguments"]
    })).unwrap();
    let id = call["id"].as_str().unwrap();
    store
        .submit_native(
            work,
            id,
            ep,
            json!({"binding":body()["expected_source"]}),
            body(),
        )
        .unwrap();
    store
        .read(|c| Ok(ep.existing(c, &store.journal, id).unwrap().unwrap().0))
        .unwrap()
}

#[test]
fn workspace_subject_comes_from_the_run_and_stays_outside_tool_arguments() {
    let store = Store::open(":memory:").unwrap();
    let (_, _, work) = setup(&store);
    let peer = endpoint("office");
    let args = json!({"path":"report.md","content":"data"});
    let call = store
        .record_call(
            &work,
            "tool_call",
            json!({"call_key":"business","tool_id":"office.write_file","arguments":args}),
        )
        .unwrap();
    let id = call["id"].as_str().unwrap();
    let mut request = body();
    request["arguments"] = args.clone();
    let tool = json!({"binding":{"managed":{"directory_policy":{"mode":"per_subject","subject_kind":"session"}},
        "instance_ref":"project","member":"write_file","source":request["expected_source"],"expected_revision":"rev"}});
    let tracking = json!({"binding":tool["binding"],"idempotency_key":id});
    let request = Catalog::invocation(&tool, &args, &tracking);
    store
        .submit_native(&work, id, &peer, tracking, request)
        .unwrap();
    let cmd = store
        .read(|c| Ok(peer.existing(c, &store.journal, id).unwrap().unwrap().0))
        .unwrap();
    let payload = &cmd["payload"];
    assert_eq!(payload["arguments"], args);
    assert_eq!(payload["idempotency_key"], id);
    assert_eq!(
        payload["invocation"],
        json!({
            "caller":{"issuer":store.instance_id().unwrap(),"subject":"actor1.dQ.cmVhZGVy"}
        })
    );
    assert_eq!(payload["session_id"], work.run["session_id"]);
    assert!(payload.get("subject").is_none());
}

async fn receive(app: &App, ep: &Endpoint, frame: &Envelope) {
    let sender = Peer::new(&ep.realm, &ep.endpoint, &ep.peer, ep.key.as_bytes()).unwrap();
    let (bytes, mac) = sender.sign(frame).unwrap();
    let verified = ep.wire().unwrap().verify(&bytes, &mac).unwrap();
    app.db.ingest(app, ep, &verified).await.unwrap();
}

fn consume(store: &Store) {
    for ev in store.pending_events(200).unwrap() {
        store
            .consume_event("runtime", ev["id"].as_str().unwrap())
            .unwrap();
    }
}

#[tokio::test]
async fn reply_timeout_cannot_race_a_pending_core_request() {
    let dir = tempfile::tempdir().unwrap();
    let app = app(dir.path());
    let db = &app.db;
    let (_, _, work) = setup(db);
    let ep = endpoint("east");
    db.prepare_reply(&work,json!({"target":{"tool_id":"east.project.reply"},"content":"x","capability":"query_by_key"})).unwrap();
    let first = db.claim_reply("first", 120).unwrap().unwrap();
    let key = db.submit_reply_oi(&first, &ep, body(), None).unwrap();
    db.settle_reply(&first, "retry", json!("timeout"), &[1])
        .unwrap();
    db.tx(|c| {
        c.execute("UPDATE replyq SET expires=0", [])?;
        Ok(())
    })
    .unwrap();
    let second = db.claim_reply("second", 120).unwrap().unwrap();
    assert!(!db.renew_reply(&first, 120).unwrap());
    assert!(db.renew_reply(&second, 120).unwrap());
    assert_eq!(second.run["oi_request_id"], key);
    assert!(db.submit_reply_oi(&first, &ep, body(), None).is_err());
    assert!(db.submit_reply_oi(&second, &ep, body(), None).is_err());
    assert!(db.reply_oi_receipt(&ep, &key).unwrap().is_none());
    assert!(db.reply_oi_receipt(&endpoint("west"), &key).is_err());
    let cmd = db
        .read(|c| Ok(ep.existing(c, &db.journal, &key).unwrap().unwrap().0))
        .unwrap();
    receive(
        &app,
        &ep,
        &cmd.receipt(
            1,
            "succeeded",
            json!({"call_id":"c","result":{"confirmed":true}}),
        )
        .unwrap(),
    )
    .await;
    assert_eq!(
        db.reply_oi_receipt(&ep, &key).unwrap().unwrap()["payload"]["result"]["confirmed"],
        true
    );
}

#[tokio::test]
async fn two_ois_reversed_results_wrong_peer_duplicate_and_unknown() {
    let dir = tempfile::tempdir().unwrap();
    let app = app(dir.path());
    let store = &app.db;
    let (_, rid, work) = setup(store);
    let (east, west) = (endpoint("east"), endpoint("west"));
    let a = submit(store, &work, &east);
    let b = submit(store, &work, &west);
    assert_eq!(a["payload"], b["payload"]);
    let first = a.field("request_id");
    let second = b.field("request_id");
    let load = |cid: &str| store.get("u", "tool_call", cid).unwrap();

    // Legitimate signatures from West have no authority over East's request.
    let crossed = west
        .command(first, body())
        .unwrap()
        .receipt(
            1,
            "succeeded",
            json!({"call_id":"wrong","result":{"written":true}}),
        )
        .unwrap();
    receive(&app, &west, &crossed).await;
    assert_eq!(load(first)["status"], "dispatched");
    assert!(
        store
            .receive_tool_result("u", first, json!({"result":"spoof"}), "http")
            .is_err()
    );

    let rejected = b
        .receipt(
            1,
            "rejected",
            json!({"call_id":"west-write","error":{
                "code":"REVOKED","message":"permission removed"
            }}),
        )
        .unwrap();
    receive(&app, &west, &rejected).await;
    receive(&app, &west, &rejected).await;
    assert_eq!(load(second)["error"]["code"], "REVOKED");
    let unknown = a
        .receipt(
            2,
            "unknown",
            json!({"call_id":"east-write","error":{
                "code":"CALL_RESULT_UNKNOWN","message":"timeout"
            }}),
        )
        .unwrap();
    receive(&app, &east, &unknown).await;
    assert_eq!(load(first)["status"], "unknown");
    receive(&app, &east, &a.receipt(1, "accepted", json!({})).unwrap()).await;
    assert_eq!(load(first)["status"], "unknown");
    assert_eq!(
        store
            .finish(&work, "waiting", json!({"waiting_for":[first,second]}))
            .unwrap()["status"],
        "waiting"
    );
    consume(store);
    assert!(store.claim("other", 120).unwrap().is_none());
    let final_reply = a
        .receipt(
            3,
            "succeeded",
            json!({"call_id":"east-write","result":{"written":true}}),
        )
        .unwrap();
    receive(&app, &east, &final_reply).await;
    receive(&app, &east, &final_reply).await;
    receive(
        &app,
        &east,
        &a.receipt(
            4,
            "failed",
            json!({"call_id":"late","error":{
                "code":"OTHER","message":"conflicting final"
            }}),
        )
        .unwrap(),
    )
    .await;
    consume(store);
    let next = store.claim("other", 120).unwrap().unwrap();
    assert_eq!(next.run["id"], rid);
    assert_eq!(next.run["wake_reason"], "tool_result");
    assert_eq!(load(first)["result"]["structuredContent"]["written"], true);
    assert_eq!(load(first)["oi_call_id"], "east-write");
    assert_eq!(load(second)["oi_call_id"], "west-write");
    assert_eq!(
        store
            .list("u", "event", None)
            .unwrap()
            .as_array()
            .unwrap()
            .iter()
            .filter(|v| v["type"] == "run.wait_satisfied")
            .count(),
        1
    );
    // Unknown never causes a second command or an HTTP fallback.
    let pending = store
        .read(|c| {
            store
                .journal
                .pending(c, &east.wire().unwrap().stream(true), 16)
                .map_err(map_err)
        })
        .unwrap();
    assert_eq!(pending, vec![a]);
}

#[test]
fn failed_submission_does_not_leave_a_dispatch_or_a_command() {
    let dir = tempfile::tempdir().unwrap();
    let app = app(dir.path());
    let store = &app.db;
    let (_, _, work) = setup(store);
    let ep = endpoint("east");
    let stream = ep.wire().unwrap().stream(true);
    let call = store
        .record_call(
            &work,
            "tool_call",
            json!({
                "call_key":"write:one","tool_id":"east.project.write_file",
                "arguments":body()["arguments"]
            }),
        )
        .unwrap();
    let id = call["id"].as_str().unwrap();
    store
        .tx(|c| {
            c.execute_batch(
                "CREATE TRIGGER abort_publish AFTER INSERT ON core_pending
            BEGIN SELECT RAISE(ABORT,'injected write failure'); END;",
            )?;
            Ok(())
        })
        .unwrap();
    let attempt = || {
        store.submit_native(
            &work,
            id,
            &ep,
            json!({"binding":body()["expected_source"]}),
            body(),
        )
    };
    assert!(attempt().is_err());
    assert_eq!(
        store.get("u", "tool_call", id).unwrap()["status"],
        call["status"]
    );
    store
        .tx(|c| {
            assert!(ep.existing(c, &store.journal, id).unwrap().is_none());
            assert!(store.journal.pending(c, &stream, 16).unwrap().is_empty());
            assert_eq!(
                c.query_row("SELECT COUNT(*) FROM oi_active", [], |r| r.get::<_, i64>(0))?,
                0
            );
            c.execute_batch("DROP TRIGGER abort_publish")?;
            Ok(())
        })
        .unwrap();
    attempt().unwrap();
    attempt().unwrap();
    let mut changed = body();
    changed["arguments"]["text"] = json!("changed");
    assert!(
        store
            .submit_native(
                &work,
                id,
                &ep,
                json!({"binding":body()["expected_source"]}),
                changed
            )
            .is_err()
    );
    store
        .read(|c| {
            let cmd = ep.existing(c, &store.journal, id).unwrap().unwrap().0;
            assert_eq!(store.journal.pending(c, &stream, 16).unwrap(), vec![cmd]);
            Ok(())
        })
        .unwrap();
}

#[tokio::test]
async fn signed_executor_can_delegate_only_the_advertised_nonlocal_names() {
    let dir = tempfile::tempdir().unwrap();
    let app = app(dir.path());
    let store = &app.db;
    let (_, _, work) = setup(store);
    let mut ep = endpoint("east");
    ep.executor = body();
    let call = store
        .record_call(
            &work,
            "tool_call",
            json!({
                "call_key":"aliases","tool_id":"code_exec","arguments":{"code":"return 1"}
            }),
        )
        .unwrap();
    let pid = call["id"].as_str().unwrap();
    let mut command = body();
    command["tools"] = json!([
        {"name":"west.project.read","input_schema":{}},
        {"name":"project_read","input_schema":{}},
        {"name":"local","input_schema":{}}
    ]);
    command["local_bindings"] = json!({"local":body()});
    store
        .submit_native(&work, pid, &ep, json!({}), command)
        .unwrap();
    let sender = Peer::new(&ep.realm, &ep.endpoint, &ep.peer, ep.key.as_bytes()).unwrap();
    let deadline = (chrono::Utc::now() + chrono::Duration::seconds(30))
        .to_rfc3339_opts(chrono::SecondsFormat::Millis, true);
    for (name, child) in [
        ("west.project.read", "id"),
        ("project_read", "alias"),
        ("local", "wrong-route"),
        ("west.project.write", "unlisted"),
    ] {
        let frame = sender
            .command(
                "oi.delegate",
                child,
                None,
                &deadline,
                json!({
                    "parent_request_id":pid, "child_id":child, "action":name, "arguments":{}
                }),
            )
            .unwrap();
        receive(&app, &ep, &frame).await;
        receive(&app, &ep, &frame).await;
    }
    let pending = store.children_pending(&work, pid).unwrap();
    assert_eq!(pending.len(), 2);
    assert_eq!(pending[0]["payload"]["action"], "west.project.read");
    assert_eq!(pending[1]["payload"]["action"], "project_read");
}

#[tokio::test]
async fn same_name_local_receipts_are_audited_under_the_selected_targets_once() {
    let dir = tempfile::tempdir().unwrap();
    let app = app(dir.path());
    let store = &app.db;
    let (_, rid, work) = setup(store);
    let ep = endpoint("east");
    let id = "east.loom-devops.status";
    let alias = "devops_status";
    let tool = |host: &str, id: &str| {
        json!({"id":id,"source":"oi","target":format!("{host}/devops"),"model_name":alias,"revision":"r1",
        "binding":{"instance_ref":"loom-devops","member":"status","source":{"app":"devops","action":"status","channel":host}}})
    };
    let a = tool("a", id);
    let b = tool("b", "west.loom-devops.status");
    let call = store.record_call(&work,"tool_call",json!({
        "call_key":"parallel","tool_id":"code_exec","arguments":{"code":"return 1"},"directory":[a,b]
    })).unwrap();
    let pid = call["id"].as_str().unwrap();
    let target = |tool: &Value| json!({"instance_ref":"loom-devops","action":"status","expected_source":tool["binding"]["source"]});
    let mut command = body();
    command["local_bindings"] = json!({(alias):{"selector":"target","required":true,"choices":{"a/devops":target(&a),"b/devops":target(&b)}}});
    store
        .submit_native(&work, pid, &ep, json!({}), command)
        .unwrap();
    let envelope = store
        .read(|c| Ok(ep.existing(c, &store.journal, pid).unwrap().unwrap().0))
        .unwrap();
    let reply = envelope.receipt(1,"succeeded",json!({"result":["a","b"],"local_calls":[
        {"action":alias,"child_id":"1","arguments":{"target":"a/devops"},"call_id":"alias","status":"succeeded","result":"a"},
        {"action":alias,"child_id":"2","arguments":{"target":"b/devops"},"call_id":"id","status":"succeeded","result":"b"}
    ]})).unwrap();
    receive(&app, &ep, &reply).await;
    receive(&app, &ep, &reply).await;
    let calls = store.list("u", "tool_call", Some(&rid)).unwrap();
    let children = calls
        .as_array()
        .unwrap()
        .iter()
        .filter(|c| c["parent_id"] == pid)
        .collect::<Vec<_>>();
    assert_eq!(children.len(), 2);
    assert!(
        children
            .iter()
            .all(|c| c["arguments"] == json!({}) && c["status"] == "completed")
    );
    for (cid, value, tool_id) in [("alias", "a", id), ("id", "b", "west.loom-devops.status")] {
        assert!(
            children
                .iter()
                .any(|c| c["oi_call_id"] == cid && c["result"] == value && c["tool_id"] == tool_id)
        );
    }
}

#[tokio::test]
async fn late_native_receipt_after_cancel_cannot_resume_the_run() {
    let dir = tempfile::tempdir().unwrap();
    let app = app(dir.path());
    let store = &app.db;
    let (sid, rid, work) = setup(store);
    let ep = endpoint("east");
    let cmd = submit(store, &work, &ep);
    let cid = cmd.field("request_id");
    let stop = store.post_event("u", json!({"text":"stop"}), None).unwrap();
    store
        .deliver(
            "u",
            stop["id"].as_str().unwrap(),
            json!({"run_id":rid,"target":{"session_id":sid},"action":"request_cancel"}),
            None,
        )
        .unwrap();
    // The control pump may run on another replica. Repeated scans enqueue
    // one cancellation linked to the original request, never another invoke.
    let stream = ep.wire().unwrap().stream(true);
    store.reconcile_native(&ep, &stream).unwrap();
    store.reconcile_native(&ep, &stream).unwrap();
    let pending = store
        .read(|c| store.journal.pending(c, &stream, 16).map_err(map_err))
        .unwrap();
    assert_eq!(pending.len(), 2);
    let cancel = pending.iter().find(|e| e["type"] == "oi.cancel").unwrap();
    assert_ne!(cancel["request_id"], cid);
    assert_eq!(cancel["payload"]["request_id"], cid);
    let late = cmd
        .receipt(
            1,
            "succeeded",
            json!({"call_id":"late-write","result":{"written":true}}),
        )
        .unwrap();
    receive(&app, &ep, &late).await;
    consume(store);
    assert_eq!(
        store.get("u", "tool_call", cid).unwrap()["oi_call_id"],
        "late-write"
    );
    assert_eq!(store.get("u", "run", &rid).unwrap()["status"], "cancelled");
    assert!(store.claim("other", 120).unwrap().is_none());
}

#[test]
fn dynamic_executor_requires_current_pairing_owner_and_agent_until_dispatch() {
    let store = Store::open(":memory:").unwrap();
    let (_, _, work) = setup(&store);
    let plugin = json!({"id":"office","revision":"p1","enabled":true,"package":"internal-tools","allowed_agents":["reader"]});
    let settings = json!({"transport":"oi-http","ois_instance_id":"office-id","workspace_owner":"u","revision":"s1"});
    let source = json!({"channel":"server","app":"code-mode","action":"execute"});
    let raw = json!({"realm":"r","endpoint":"ois","peer":"ra","key":"test-only","redis_url":"redis://127.0.0.1/",
        "executor":{"instance_ref":"runner","action":"run","expected_source":source,"agents":["other"]}});
    let service = json!({"id":"runner","ready":true,"actions":[{"name":"run","source":source}]});
    let safe = prepare_binding(raw.clone(), &[service]).unwrap();
    assert!(safe["executor"].get("agents").is_none());
    assert!(prepare_binding(raw, &[]).unwrap().get("executor").is_none());
    let ready = json!({"instance_ref":"runner","ready":true});
    let permitted = |owner: &str, agent: &str| matches!(store.executor(owner, agent), Ok(Some(_)));
    let publish = |binding: Option<Value>, service: Value| {
        store
            .tx(|c| bind(c, &plugin, &settings, binding, &[service]).map_err(map_err))
            .unwrap();
    };
    store
        .tx(|c| {
            for (kind, revision, value) in
                [("plugin", "p1", &plugin), ("settings", "s1", &settings)]
            {
                c.execute(
                    "INSERT INTO catalog_versions(kind,id,rev,document) VALUES(?,'office',?,?)",
                    params![kind, revision, value.to_string()],
                )?;
                c.execute(
                    "INSERT INTO catalog_current(kind,id,rev) VALUES(?,'office',?)",
                    params![kind, revision],
                )?;
            }
            // A pre-upgrade link has no associated authorization record.
            c.execute(
                "INSERT INTO oi_core_links(instance,config) VALUES('office-id',?)",
                [safe.to_string()],
            )?;
            Ok(())
        })
        .unwrap();
    assert!(!permitted("u", "reader"));
    publish(Some(safe.clone()), ready.clone());
    let (id, ep) = store.executor("u", "reader").unwrap().unwrap();
    assert_eq!(id, "office-id");
    assert!(!permitted("intruder", "reader"));
    assert!(!permitted("u", "other"));
    let call = |seq: &str| {
        store
            .record_call(
                &work,
                "tool_call",
                json!({"call_key":seq,"tool_id":"code_exec","arguments":{"code":"return 1"}}),
            )
            .unwrap()
    };
    let first = call("before");
    store
        .start_program(&work, &first, &id, &ep, vec![], json!({}))
        .unwrap();
    let last = call("after");
    // Disable the plugin after lookup but before enqueue.
    store
        .tx(|c| {
            c.execute(
                "INSERT INTO catalog_versions VALUES('plugin','office','p2',?)",
                [json!({"enabled":false}).to_string()],
            )?;
            c.execute(
                "UPDATE catalog_current SET rev='p2' WHERE kind='plugin' AND id='office'",
                [],
            )?;
            Ok(())
        })
        .unwrap();
    assert!(!permitted("u", "reader"));
    assert!(
        store
            .start_program(&work, &last, &id, &ep, vec![], json!({}))
            .is_err()
    );
    store
        .read(|c| {
            let retained = find(c, &id).unwrap().unwrap();
            assert!(
                retained
                    .existing(c, &store.journal, field(&first, "id")?)
                    .unwrap()
                    .is_some()
            );
            assert!(
                retained
                    .existing(c, &store.journal, field(&last, "id")?)
                    .unwrap()
                    .is_none()
            );
            assert!(load(c, "u", "tool_call", field(&last, "id")?)?["external_dispatch"].is_null());
            Ok(())
        })
        .unwrap();
    store
        .tx(|c| {
            c.execute(
                "UPDATE catalog_current SET rev='p1' WHERE kind='plugin' AND id='office'",
                [],
            )?;
            Ok(())
        })
        .unwrap();
    publish(None, ready.clone());
    assert!(!permitted("u", "reader"));
    publish(
        Some(safe.clone()),
        json!({"instance_ref":"runner","ready":false}),
    );
    assert!(!permitted("u", "reader"));
    publish(Some(safe), ready);
    assert!(permitted("u", "reader"));
    store
        .tx(|c| {
            c.execute(
                "UPDATE catalog_current SET rev='s2' WHERE kind='settings' AND id='office'",
                [],
            )?;
            Ok(())
        })
        .unwrap();
    assert!(!permitted("u", "reader"));
}

mod management;

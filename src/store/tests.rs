use super::*;

pub(super) fn setup(store: &Store) -> (String, String, Work) {
    store
        .tx(|c| {
            let agent = json!({"id":"reader","owner":"u","revision":12});
            c.execute(
                "INSERT INTO catalog_versions VALUES('agent','reader','12',?)",
                [agent.to_string()],
            )?;
            c.execute(
                "INSERT INTO catalog_current VALUES('agent','reader','12')",
                [],
            )?;
            record_agent_prompt(c, &agent)
        })
        .unwrap();
    let session = store
        .create_session("u", json!({"agent_id":"reader"}))
        .unwrap();
    let event = store
        .post_event(
            "u",
            json!({"type":"message","text":"check CI"}),
            Some("first"),
        )
        .unwrap();
    let d = store
        .deliver(
            "u",
            event["id"].as_str().unwrap(),
            json!({"target":{"session_id":session["id"]},
        "action":"start_run","agent_snapshot":{"id":"reader","revision":12}}),
            Some("start"),
        )
        .unwrap();
    let work = store.claim("one", 120).unwrap().unwrap();
    assert_eq!(work.run["agent_snapshot"]["revision"], 12);
    (
        session["id"].as_str().unwrap().into(),
        d["run_id"].as_str().unwrap().into(),
        work,
    )
}

#[test]
fn identical_agent_defaults_and_session_switches_are_pinned_on_run_admission() {
    let store = Store::open(":memory:").unwrap();
    let a = json!({"instance":"office","workspace_ref":"project-a"});
    let b = json!({"instance":"office","workspace_ref":"project-b"});
    store.tx(|c| {
        let agent = json!({"id":"reader","owner":"u","revision":"1","default_workspace":a});
        c.execute("INSERT INTO catalog_versions VALUES('agent','reader','1',?)", [agent.to_string()])?;
        c.execute("INSERT INTO catalog_current VALUES('agent','reader','1'),('settings','office','rev1')", [])?;
        record_agent_prompt(c, &agent)
    }).unwrap();
    let explicit = store
        .create_session("u", json!({"agent_id":"reader"}))
        .unwrap();
    assert_eq!(explicit["workspace"], a);
    let empty = store
        .create_session("u", json!({"agent_id":"reader","workspace":null}))
        .unwrap();
    assert!(empty["workspace"].is_null());
    let event = store
        .post_event("u", json!({"type":"message","text":"work"}), None)
        .unwrap();
    let eid = event["id"].as_str().unwrap();
    let start = |target: Value| {
        let delivery = store
            .deliver(
                "u",
                eid,
                json!({"action":"start_run","target":target}),
                None,
            )
            .unwrap();
        store
            .get("u", "run", delivery["run_id"].as_str().unwrap())
            .unwrap()
    };
    let first = start(json!({"agent_id":"reader"}));
    let sid = first["session_id"].as_str().unwrap();
    assert_eq!(store.get("u", "session", sid).unwrap()["workspace"], a);
    assert_eq!(first["workspace"]["settings_revision"], "rev1");
    assert_eq!(first["workspace"]["workspace_ref"], "project-a");
    let branched = store.branch("u", sid, 1, json!({})).unwrap();
    assert_eq!(branched["workspace"], a);
    store.select_workspace("u", sid, &b).unwrap();
    store
        .tx(|c| {
            c.execute(
                "UPDATE catalog_current SET rev='rev2' WHERE kind='settings' AND id='office'",
                [],
            )?;
            Ok(())
        })
        .unwrap();
    let next = start(json!({"session_id":sid}));
    assert_eq!(next["workspace"]["settings_revision"], "rev2");
    assert_eq!(next["workspace"]["workspace_ref"], "project-b");
    assert_eq!(
        store
            .get("u", "run", first["id"].as_str().unwrap())
            .unwrap()["workspace"],
        first["workspace"]
    );
    assert!(store.select_workspace("other", sid, &Value::Null).is_err());
    store
        .tx(|c| {
            c.execute(
                "DELETE FROM catalog_current WHERE kind='settings' AND id='office'",
                [],
            )?;
            Ok(())
        })
        .unwrap();
    let offline = start(json!({"session_id":sid}));
    assert_eq!(offline["workspace"]["workspace_ref"], "project-b");
    assert_eq!(
        offline["workspace"].get("settings_revision"),
        Some(&Value::Null)
    );
    store.select_workspace("u", sid, &Value::Null).unwrap();
    assert!(start(json!({"session_id":sid}))["workspace"].is_null());
}

#[test]
fn retries_and_tenant_reads_do_not_duplicate_runs_or_history() {
    let s = Store::open(":memory:").unwrap();
    let (sid, rid, _) = setup(&s);
    let event = s
        .post_event(
            "u",
            json!({"type":"message","text":"check CI"}),
            Some("first"),
        )
        .unwrap();
    let d = s
        .deliver(
            "u",
            event["id"].as_str().unwrap(),
            json!({"target":{"session_id":sid},
        "action":"start_run","agent_snapshot":{"revision":13}}),
            Some("start"),
        )
        .unwrap();
    assert_eq!(d["run_id"], rid);
    assert_eq!(s.history("u", &sid).unwrap().as_array().unwrap().len(), 1);
    assert!(matches!(s.get("v", "run", &rid), Err(StoreError::NotFound)));
    assert!(matches!(
        s.post_event("u", json!({"text":"oops"}), Some("first")),
        Err(StoreError::Conflict(_))
    ));
    let id = event["id"].as_str().unwrap();
    assert!(s.pending_events(100).unwrap().iter().any(|e| e["id"] == id));
    assert!(s.consume_event("audit", id).unwrap());
    assert!(!s.consume_event("audit", id).unwrap());
    assert!(s.consume_event("runner", id).unwrap());
    s.published(id).unwrap();
    assert!(!s.pending_events(100).unwrap().iter().any(|e| e["id"] == id));
}

#[test]
fn stream_commit_rolls_back_the_model_call_when_the_attempt_is_replaced() {
    use crate::context::{ModelReply, ModelTiming};
    let store = Store::open(":memory:").unwrap();
    let (_, run, job) = setup(&store);
    let call = store.record_call(&job, "model_call", json!({})).unwrap();
    let id = call["id"].as_str().unwrap();
    let old = store.start_text_stream(&job, id).unwrap();
    let current = store.start_text_stream(&job, id).unwrap();
    let reply = ModelReply {
        message: json!({"role":"assistant","content":"ready"}),
        content: Some("ready".into()),
        tool_calls: vec![],
        finish_reason: "stop".into(),
        usage: json!({"total_tokens":12}),
        timing: ModelTiming {
            request_started_us: 1,
            first_content_us: Some(2),
            first_reasoning_us: None,
            response_completed_us: Some(3),
            first_output_us: Some(2),
            generation_ended_us: Some(3),
        },
    };
    // The Run lease is valid, but this writer lost the per-attempt fence.
    assert!(matches!(
        old.commit(&job, &reply),
        Err(StoreError::StaleLease)
    ));
    assert_eq!(
        store.get("u", "model_call", id).unwrap()["status"],
        "pending"
    );
    current.commit(&job, &reply).unwrap();
    let rows = store.stream_page("u", &run, 0).unwrap().rows;
    assert_eq!(rows.len(), 3);
    assert_eq!(rows[2].event, "attempt_finished");
    assert_eq!(rows[2].attempt_id, rows[1].attempt_id);
    let call = store.get("u", "model_call", id).unwrap();
    assert_eq!(call["status"], "completed");
    assert_eq!(call["finish_reason"], "stop");
    assert_eq!(call["usage"], reply.usage);
    assert_eq!(call["timing"]["response_completed_us"], 3);
}

#[test]
fn stream_replay_across_connections_fences_attempts_and_ends_on_cancellation() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("loom.db");
    let worker = Store::open(&path).unwrap();
    let api = Store::open(&path).unwrap();
    let (_, run, old) = setup(&worker);
    let call = worker.record_call(&old, "model_call", json!({})).unwrap();
    let call_id = call["id"].as_str().unwrap();
    let mut old_writer = worker.start_text_stream(&old, call_id).unwrap();
    old_writer.push("first").unwrap();
    let page = api.stream_page("u", &run, 0).unwrap();
    assert_eq!(page.status, "active");
    assert_eq!(page.rows.len(), 2);
    assert_eq!(page.rows[1].event, "text_delta");
    assert_eq!(page.rows[1].text.as_deref(), Some("first"));
    let cursor = page.rows[1].seq;
    let original_attempt = page.rows[0].attempt_id.clone();
    assert!(matches!(
        api.stream_page("other-owner", &run, 0),
        Err(StoreError::NotFound)
    ));

    worker
        .tx(|c| {
            c.execute(
                "UPDATE workq SET expires=unixepoch()-1 WHERE run_id=?",
                [&run],
            )?;
            Ok(())
        })
        .unwrap();
    let replacement = worker.claim("replacement", 120).unwrap().unwrap();
    let mut writer = worker.start_text_stream(&replacement, call_id).unwrap();
    assert!(matches!(old_writer.discard(), Err(StoreError::StaleLease)));
    writer.push("replacement").unwrap();
    writer.discard().unwrap();

    let page = api.stream_page("u", &run, cursor).unwrap();
    assert_eq!(
        page.rows
            .iter()
            .map(|r| r.event.as_str())
            .collect::<Vec<_>>(),
        ["attempt_started", "text_delta", "attempt_discarded"]
    );
    assert_ne!(page.rows[0].attempt_id, original_attempt);
    assert!(
        page.rows
            .iter()
            .all(|row| row.attempt_id == page.rows[0].attempt_id)
    );
    let mut cancelled = worker.start_text_stream(&replacement, call_id).unwrap();
    worker.finish(&replacement, "cancelled", json!({})).unwrap();
    assert!(matches!(
        cancelled.push("late"),
        Err(StoreError::StaleLease)
    ));
    let terminal = api.stream_page("u", &run, page.rows[2].seq).unwrap();
    assert_eq!(terminal.status, "cancelled");
    assert_eq!(terminal.rows.len(), 1);
    assert_eq!(terminal.rows[0].event, "attempt_started");
    assert!(
        api.stream_page("u", &run, terminal.rows[0].seq)
            .unwrap()
            .rows
            .is_empty()
    );
}

#[test]
fn recovery_reclaims_once_and_fences_old_worker() {
    let dir = tempfile::tempdir().unwrap();
    let p = dir.path().join("loom.db");
    let a = Store::open(&p).unwrap();
    let (_, _, old) = setup(&a);
    let b = Store::open(&p).unwrap();
    assert!(b.claim("two", 120).unwrap().is_none());
    a.tx(|c| {
        c.execute("UPDATE workq SET expires=unixepoch()-1", [])?;
        Ok(())
    })
    .unwrap();
    let resumed = b.claim("two", 120).unwrap().unwrap();
    assert_eq!(old.run["id"], resumed.run["id"]);
    assert_ne!(old.token, resumed.token);
    assert!(!a.renew(&old, 60).unwrap());
    assert!(matches!(
        a.finish(&old, "completed", json!({})),
        Err(StoreError::StaleLease)
    ));
    b.finish(&resumed, "completed", json!({"output":"verified"}))
        .unwrap();
    assert!(a.claim("one", 120).unwrap().is_none());
    let history = a
        .history("u", resumed.run["session_id"].as_str().unwrap())
        .unwrap();
    assert_eq!(history[1]["content"], "verified");
}

#[test]
fn concurrent_workers_claim_one_ready_version() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("loom.db");
    let store = Store::open(&path).unwrap();
    let (_, _, old) = setup(&store);
    store
        .tx(|c| {
            c.execute("UPDATE workq SET expires=unixepoch()-1", [])?;
            Ok(())
        })
        .unwrap();

    let start = std::sync::Arc::new(std::sync::Barrier::new(2));
    let workers: Vec<_> = ["one", "two"]
        .into_iter()
        .map(|name| {
            let db = Store::open(&path).unwrap();
            let start = start.clone();
            std::thread::spawn(move || {
                start.wait();
                db.claim(name, 60).unwrap()
            })
        })
        .collect();
    let winners: Vec<_> = workers
        .into_iter()
        .filter_map(|w| w.join().unwrap())
        .collect();
    assert_eq!(winners.len(), 1);
    assert_eq!(winners[0].run["step"], old.run["step"]);
    assert!(matches!(
        store.finish(&old, "completed", json!({})),
        Err(StoreError::StaleLease)
    ));
    store
        .finish(&winners[0], "completed", json!({"output":"one answer"}))
        .unwrap();
}

#[test]
fn early_and_late_receipts_awaken_only_when_all_children_terminate() {
    let s = Store::open(":memory:").unwrap();
    let (_, rid, w) = setup(&s);
    let first = s
        .record_call(&w, "tool_call", json!({"call_key":"0:a"}))
        .unwrap();
    let same = s
        .record_call(&w, "tool_call", json!({"call_key":"0:a"}))
        .unwrap();
    assert_eq!(same["id"], first["id"]);
    assert_eq!(same["_created"], false);
    let a = first["id"].as_str().unwrap();
    let second = s
        .record_call(&w, "tool_call", json!({"call_key":"0:b"}))
        .unwrap();
    let b = second["id"].as_str().unwrap();
    s.receive_tool_result("u", a, json!({"result":2}), "r1")
        .unwrap();
    s.receive_tool_result("u", b, json!({"status":"accepted","job_id":"T42"}), "r2")
        .unwrap();
    assert_eq!(
        s.finish(&w, "waiting", json!({"waiting_for":[a,b]}))
            .unwrap()["status"],
        "waiting"
    );
    assert!(s.claim("two", 120).unwrap().is_none());
    let result = json!({"status":"failed","error":"E421"});
    s.receive_tool_result("u", b, result.clone(), "r3").unwrap();
    s.receive_tool_result("u", b, result, "another-delivery")
        .unwrap();
    assert!(s.claim("two", 120).unwrap().is_none());
    for entry in s.pending_events(100).unwrap() {
        s.consume_event("runtime", entry["id"].as_str().unwrap())
            .unwrap();
    }
    let next = s.claim("two", 120).unwrap().unwrap();
    assert_eq!(next.run["id"], rid);
    assert_eq!(next.run["wake_reason"], "tool_result");
    let events = s.list("u", "event", None).unwrap();
    assert_eq!(
        events
            .as_array()
            .unwrap()
            .iter()
            .filter(|v| v["type"] == "run.wait_satisfied")
            .count(),
        1
    );
}

#[test]
fn progress_reply_preserves_a_ci_receipt_consumed_while_the_worker_is_running() -> Result<()> {
    let store = Store::open(":memory:")?;
    let (sid, rid, initial) = setup(&store);
    let call = store.record_call(&initial, "tool_call", json!({"tool_id":"ci.submit"}))?;
    let cid = field(&call, "id")?;
    store.receive_tool_result(
        "u",
        cid,
        json!({"status":"accepted","job_id":"T42"}),
        "accepted",
    )?;
    let pending = json!([{"id":cid,"provider_id":"provider-ci"}]);
    let waiting = json!([cid]);
    let saved = store.finish(
        &initial,
        "waiting",
        json!({"waiting_for":waiting,"pending_batch":pending}),
    )?;
    assert_eq!(saved["status"], "waiting");

    let event = store.post_event(
        "u",
        json!({"type":"message","text":"What is the CI status?"}),
        None,
    )?;
    let request =
        json!({"action":"add_input","run_id":rid,"target":{"session_id":sid},"respond_now":true});
    let deliver = || {
        store.deliver(
            "u",
            field(&event, "id")?,
            request.clone(),
            Some("ci-progress"),
        )
    };
    let delivery = deliver()?;
    let progress = store.claim("progress", 120)?.unwrap();
    assert_eq!(progress.run["id"], rid);
    assert_eq!(progress.run["progress_requested"], true);

    let receipt = store.receive_tool_result(
        "u",
        cid,
        json!({"status":"failed","job_id":"T42","error":"E421"}),
        "final",
    )?;
    let eid = field(&receipt, "receipt_event_id")?;
    assert!(store.consume_event("runtime", eid)?);
    assert!(store.claim("analysis", 120)?.is_none());
    let message = "CI job T42 was accepted.";
    let queued = store.finish(&progress, "waiting", json!({"progress_message":message}))?;
    assert_eq!(queued["status"], "queued");
    assert_eq!(queued["wake_reason"], "tool_result");
    assert_eq!(queued["waiting_for"], waiting);
    assert_eq!(queued["pending_batch"], pending);

    assert_eq!(deliver()?["id"], delivery["id"]);
    assert!(!store.consume_event("runtime", eid)?);
    let analysis = store.claim("analysis", 120)?.unwrap();
    assert_eq!(analysis.run["id"], rid);
    assert_ne!(analysis.run["progress_requested"], true);
    let history = store.history("u", &sid)?;
    let replies: Vec<_> = history
        .as_array()
        .unwrap()
        .iter()
        .filter(|item| item["role"] == "assistant")
        .collect();
    assert_eq!(replies.len(), 1);
    assert_eq!(replies[0]["content"], message);
    let events = store.list("u", "event", None)?;
    assert_eq!(
        events
            .as_array()
            .unwrap()
            .iter()
            .filter(|event| event["run_id"] == rid && event["type"] == "run.wait_satisfied")
            .count(),
        1
    );
    store.finish(
        &analysis,
        "completed",
        json!({"output":"CI failed with E421."}),
    )?;
    assert!(store.claim("analysis", 120)?.is_none());
    Ok(())
}

#[test]
fn cancellation_fences_worker_and_late_receipt_only_updates_call() {
    let s = Store::open(":memory:").unwrap();
    let (sid, rid, w) = setup(&s);
    let call = s
        .record_call(&w, "tool_call", json!({"name":"ci"}))
        .unwrap();
    let stop = s.post_event("u", json!({"text":"stop"}), None).unwrap();
    s.deliver(
        "u",
        stop["id"].as_str().unwrap(),
        json!({"run_id":rid,"target":{"session_id":sid},"action":"request_cancel"}),
        None,
    )
    .unwrap();
    assert!(matches!(
        s.record_call(&w, "tool_call", json!({"name":"more"})),
        Err(StoreError::StaleLease)
    ));
    s.receive_tool_result(
        "u",
        call["id"].as_str().unwrap(),
        json!({"status":"failed","error":"CI failed"}),
        "late",
    )
    .unwrap();
    assert!(s.claim("two", 120).unwrap().is_none());
    assert_eq!(s.get("u", "run", &rid).unwrap()["status"], "cancelled");
}

#[test]
fn stopping_an_inflight_reply_prevents_a_late_retry() {
    let store = Store::open(":memory:").unwrap();
    let (sid, rid, work) = setup(&store);
    let reply = store
        .prepare_reply(&work, json!({"target":"test","content":"done"}))
        .unwrap();
    let pending = store.claim_reply("sender", 60).unwrap().unwrap();
    store
        .control_session(
            "u",
            &sid,
            &json!({"action":"stop","run_id":rid}),
            "stop",
            None,
        )
        .unwrap();
    assert!(!store.reply_is_active(&pending).unwrap());
    store
        .settle_reply(&pending, "retry", json!("recipient unavailable"), &[1])
        .unwrap();
    assert!(store.claim_reply("again", 60).unwrap().is_none());
    assert_eq!(
        store
            .get("u", "reply", reply["id"].as_str().unwrap())
            .unwrap()["status"],
        "unknown"
    );
}

#[test]
fn approval_arriving_before_wait_is_not_lost() {
    let store = Store::open(":memory:").unwrap();
    let (_, _, work) = setup(&store);
    let args = json!({"environment":"test"});
    let call = store
        .record_call(
            &work,
            "tool_call",
            json!({"arguments":args,"status":"awaiting_approval"}),
        )
        .unwrap();
    let cid = call["id"].as_str().unwrap();
    store
        .decide_approval("u", cid, "approver", true, &args, "once")
        .unwrap();
    let saved = store
        .finish(&work, "waiting", json!({"waiting_for":[cid]}))
        .unwrap();
    assert_eq!(saved["status"], "queued");
    let next = store.claim("other", 20).unwrap().unwrap();
    assert_eq!(next.run["approved_tool_call_id"], cid);
    assert_eq!(next.run["wake_reason"], "approval");
}

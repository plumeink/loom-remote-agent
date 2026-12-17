use super::*;
use crate::store::tests::setup;

fn tool(db: &Store, w: &Work, name: &str, args: Value) -> Result<Value> {
    let call = db.record_call(w, "tool_call", json!({"tool_id":name,"arguments":args}))?;
    let result = db.matter_tool(w, field(&call, "id")?, None)?;
    assert_eq!(result, db.matter_tool(w, field(&call, "id")?, None)?);
    Ok(result)
}
fn fork(db: &Store, w: &Work, wait: bool) -> Value {
    tool(db,w,"context.fork",json!({"branches":[{"name":"hypothesis","mode":"simulate","task":"what if?"}],"wait_for_results":wait})).unwrap()
}
fn claim(db: &Store) -> Work {
    db.claim("test", 120).unwrap().unwrap()
}
fn link(db: &Store, sid: &str) {
    db.bind_matter(
        "u",
        "reader",
        &json!({"matter_id":"task","session_id":sid,"title":"T","goal":"test"}),
    )
    .unwrap();
}
fn promote_request(sid: &str) -> Value {
    json!({"matter_id":"music","session_id":sid,"title":"Music","goal":"study music"})
}

#[test]
fn standalone_ready_before_yield_restarts_and_delivers_once() {
    let tmp = tempfile::tempdir().unwrap();
    let path = tmp.path().join("test.db");
    let db = Store::open(&path).unwrap();
    let (sid, _, parent) = setup(&db);
    let receipt = fork(&db, &parent, true);
    assert_eq!(receipt["cut_seq"], 0);
    let child = claim(&db);
    assert_eq!(child.run["context_branch"]["mode"], "simulate");
    assert_eq!(child.run["agent_snapshot"]["_max_rounds"], 3);
    assert!(
        child.run["input"]["content"]
            .as_str()
            .unwrap()
            .contains("check CI")
    );
    db.finish(&child, "completed", json!({"output":"conditional"}))
        .unwrap();
    let jid = field(&receipt, "join_id").unwrap();
    assert_eq!(db.context_join("u", jid).unwrap()["status"], "ready");
    assert!(db.context_join("other", jid).is_err());
    assert_eq!(db.pump_context(None).unwrap(), 0);
    let done = db.finish(&parent, "queued", json!({})).unwrap();
    assert_eq!(done["status"], "completed");
    assert!(done.get("output").is_none());
    drop(db);
    let db = Store::open(&path).unwrap();
    assert_eq!(db.pump_context(None).unwrap(), 1);
    assert_eq!(db.pump_context(None).unwrap(), 0);
    let next = claim(&db);
    assert_eq!(next.run["session_id"], sid);
    assert_eq!(next.run["input"]["type"], "context.joined");
    assert!(
        next.run["input"]["content"]
            .as_str()
            .unwrap()
            .contains("conditional")
    );
    let again = db.release_join("u", jid, &json!({}), None).unwrap();
    assert_eq!(again["run_id"], next.run["id"]);
    assert!(db.claim("none", 10).unwrap().is_none());
    let history = db.history("u", &sid).unwrap();
    assert_eq!(history.as_array().unwrap().len(), 3);
    assert!(
        !history
            .to_string()
            .contains("Private hypothetical investigation")
    );
}

#[test]
fn gated_join_rechecks_head_and_preserves_receipts() {
    let db = Store::open(":memory:").unwrap();
    let (sid, _, initial) = setup(&db);
    link(&db, &sid);
    db.finish(&initial, "completed", json!({"output":"first"}))
        .unwrap();
    let event=db.post_event("u",json!({"source":"user","type":"one.message","content":"please compare","context_join_gate":true}),None).unwrap();
    let first = db
        .post_matter_input(
            "u",
            "reader",
            "task",
            &json!({"event_id":event["id"]}),
            None,
        )
        .unwrap();
    let parent = claim(&db);
    let receipt = fork(&db, &parent, true);
    let jid = field(&receipt, "join_id").unwrap();
    db.finish(&parent, "queued", json!({})).unwrap();
    let child = claim(&db);
    let next = db
        .handoff_matter(
            "u",
            "reader",
            "task",
            &json!({"expected_revision":1,"expected_session_id":sid}),
        )
        .unwrap();
    db.finish(
        &child,
        "completed",
        json!({"output":"{\"conclusion\":\"possible\",\"effects\":[\"sent\"]}"}),
    )
    .unwrap();
    let wait = db.context_join("u", jid).unwrap();
    assert_eq!(wait["session_id"], next["session_id"]);
    assert_eq!(wait["parent_event_id"], first["event_id"]);
    assert_eq!(wait["status"], "ready");
    assert_eq!(db.pump_context(None).unwrap(), 0);
    assert!(db.claim("none", 10).unwrap().is_none());
    assert!(
        db.release_join("u", jid, &json!({"expected_session_id":sid}), None)
            .is_err()
    );
    let args = json!({"expected_session_id":next["session_id"],"expected_revision":2,"host_context":{"data":{"version":2}}});
    let d = db.release_join("u", jid, &args, None).unwrap();
    assert_eq!(d["delivery_id"], wait["delivery_id"]);
    assert_eq!(d["event_id"], wait["event_id"]);
    assert_eq!(d["state"], "accepted");
    assert_eq!(db.release_join("u", jid, &args, None).unwrap(), d);
    let r = claim(&db).run;
    assert_eq!(r["id"], d["run_id"]);
    assert_eq!(r["session_id"], next["session_id"]);
    assert_eq!(r["input"]["host_context"], args["host_context"]);
    assert!(r["input"]["content"].as_str().unwrap().contains("possible"));
    assert!(!r["input"]["content"].as_str().unwrap().contains("sent"));
    assert!(
        db.get("u", "event", field(&d, "event_id").unwrap())
            .unwrap()["content"]
            .is_null()
    );
    assert!(
        db.deliver(
            "u",
            field(&d, "event_id").unwrap(),
            json!({"action":"start_run","target":{"session_id":next["session_id"]}}),
            None
        )
        .is_err()
    );
    assert_eq!(
        db.matter_receipt("u", "reader", "task", field(&first, "event_id").unwrap())
            .unwrap(),
        first
    );
}

#[test]
fn read_only_branch_can_only_be_promoted_at_a_safe_point() {
    let db = Store::open(":memory:").unwrap();
    let (sid, _, p) = setup(&db);
    link(&db, &sid);
    let receipt = fork(&db, &p, false);
    let child = claim(&db);
    let s = field(&child.run, "session_id").unwrap();
    let args = promote_request(s);
    assert!(
        db.record_call(&child, "tool_call", json!({"tool_id":"code_exec"}))
            .is_err()
    );
    assert!(
        db.prepare_reply(&child, json!({"target":"not-a-peer","content":"hi"}))
            .is_err()
    );
    assert!(db.bind_matter("u", "reader", &args).is_err());
    assert!(db.branch("u", s, 1, json!({})).is_err());
    assert!(
        db.control_session("u", s, &json!({"action":"continue"}), "k", None)
            .is_err()
    );
    assert!(db.select_workspace("u", s, &Value::Null).is_err());
    for action in ["start_run", "attach", "add_input"] {
        assert!(
            db.deliver(
                "u",
                field(&p.run["input"], "id").unwrap(),
                json!({"target":{"session_id":s},"action":action,"run_id":child.run["id"]}),
                None
            )
            .is_err()
        );
    }
    assert_eq!(
        db.promote_context("u", "reader", &args).unwrap()["status"],
        "pending"
    );
    assert!(tool(&db, &p, "context.join", json!({"group":receipt["group"]})).is_err());
    assert!(db.matters("u", "reader", Some("music")).is_err());
    db.finish(&child, "completed", json!({"output":"a suggestion"}))
        .unwrap();
    let m = db.promote_context("u", "reader", &args).unwrap();
    assert_eq!(m["session_id"], s);
    assert_eq!(db.get("u", "session", s).unwrap()["parent_session_id"], sid);
    assert_eq!(
        db.matters("u", "reader", Some("task")).unwrap()["session_id"],
        sid
    );
    let e = db
        .post_event("u", json!({"type":"message","content":"new"}), None)
        .unwrap();
    db.post_matter_input("u", "reader", "music", &json!({"event_id":e["id"]}), None)
        .unwrap();
    let independent = claim(&db);
    assert!(independent.run["context_branch"].is_null());
    assert_eq!(independent.run["session_id"], s);
}

#[test]
fn group_cut_excludes_all_current_siblings_and_handles_partial_timeout() {
    let db = Store::open(":memory:").unwrap();
    let (sid, _, p) = setup(&db);
    let put = |w: &Work, text: &str| {
        let t = db
            .record_call(w, "tool_call", json!({"tool_id":"evidence"}))
            .unwrap();
        db.update_call(
            w,
            "tool_call",
            field(&t, "id").unwrap(),
            json!({"status":"completed","result":text}),
        )
        .unwrap();
    };
    put(&p, "previous");
    db.finish(&p, "queued", json!({})).unwrap();
    let p = claim(&db);
    put(&p, "same_batch");
    let group=tool(&db,&p,"context.fork",json!({"branches":[{"name":"A","mode":"simulate","task":"a"},{"name":"B","mode":"simulate","task":"b"}]})).unwrap();
    assert!(group["cut_seq"].as_i64().unwrap() > 0);
    let a = claim(&db);
    let b = claim(&db);
    for w in [&a, &b] {
        let id = field(&w.run, "session_id").unwrap();
        let session = db.get("u", "session", id).unwrap();
        assert_eq!(session["prefix_hash"], group["prefix_hash"]);
        let history = db.history("u", id).unwrap().to_string();
        assert!(history.contains("previous"));
        assert!(!history.contains("same_batch"));
    }
    assert!(db.branch("u", &sid, 3, json!({})).is_err());
    db.finish(&a, "completed", json!({"output":"A"})).unwrap();
    let waiting = tool(&db, &p, "context.join", json!({"group":group["group"]})).unwrap();
    db.finish(&p, "queued", json!({})).unwrap();
    assert!(
        db.promote_context(
            "u",
            "reader",
            &promote_request(field(&a.run, "session_id").unwrap())
        )
        .is_err()
    );
    db.tx(|c| {
        let jid = field(&waiting, "join_id")?;
        let raw: String = c.query_row(
            "SELECT doc FROM context_waits WHERE join_id=?",
            [jid],
            |r| r.get(0),
        )?;
        let mut doc: Value = serde_json::from_str(&raw)?;
        doc["deadline"] = json!(now(c)?);
        c.execute(
            "UPDATE context_waits SET doc=?,deadline=unixepoch() WHERE join_id=?",
            params![doc.to_string(), jid],
        )?;
        Ok(())
    })
    .unwrap();
    assert_eq!(db.pump_context(None).unwrap(), 1);
    assert!(
        db.finish(&b, "completed", json!({"output":"late"}))
            .is_err()
    );
    let reply = claim(&db).run;
    assert_eq!(reply["input"]["results"][1]["state"], "timeout");
    assert!(db.claim("none", 10).unwrap().is_none());
}

#[test]
fn cancelling_wait_fences_late_results() {
    let db = Store::open(":memory:").unwrap();
    let (sid, _, p) = setup(&db);
    let receipt = fork(&db, &p, true);
    db.finish(&p, "queued", json!({})).unwrap();
    let child = claim(&db);
    let e = db
        .post_event("u", json!({"content":"cancel"}), None)
        .unwrap();
    db.deliver(
        "u",
        field(&e, "id").unwrap(),
        json!({"action":"start_run","target":{"session_id":sid}}),
        None,
    )
    .unwrap();
    let next = claim(&db);
    let cancelled = tool(
        &db,
        &next,
        "context.join",
        json!({"group":receipt["group"],"action":"cancel"}),
    )
    .unwrap();
    assert_eq!(cancelled["status"], "cancelled");
    assert!(
        db.finish(&child, "completed", json!({"output":"late"}))
            .is_err()
    );
    assert_eq!(db.pump_context(None).unwrap(), 0);
}

#[test]
fn queued_result_cannot_be_pulled_or_batched_with_another_input() {
    let db = Store::open(":memory:").unwrap();
    let (sid, _, p) = setup(&db);
    link(&db, &sid);
    let waiting = fork(&db, &p, true);
    let jid = field(&waiting, "join_id").unwrap();
    db.finish(&p, "queued", json!({})).unwrap();
    let child = claim(&db);
    let post = |body: &str| {
        let event = db
            .post_event("u", json!({"type":"message","content":body}), None)
            .unwrap();
        db.post_matter_input(
            "u",
            "reader",
            "task",
            &json!({"event_id":event["id"]}),
            None,
        )
        .unwrap()
    };
    assert_eq!(post("new question")["state"], "accepted");
    let busy = claim(&db);
    db.finish(&child, "completed", json!({"output":"done"}))
        .unwrap();
    assert_eq!(db.pump_context(None).unwrap(), 1);
    let d = db.release_join("u", jid, &json!({}), None).unwrap();
    assert_eq!(d["state"], "queued");
    assert_eq!(
        tool(&db, &busy, "pull_messages", json!({})).unwrap()["accepted"],
        json!([])
    );
    let later = post("more");
    assert_eq!(later["state"], "queued");
    db.finish(
        &busy,
        "completed",
        json!({"output":"new question answered"}),
    )
    .unwrap();
    db.deliver_waiting_matters(None).unwrap();
    let joined = claim(&db);
    assert_eq!(joined.run["delivery_id"], d["delivery_id"]);
    assert_eq!(joined.run["inputs"].as_array().unwrap().len(), 1);
    assert!(tool(&db, &joined, "pull_messages", json!({})).is_err());
    db.finish(&joined, "completed", json!({"output":"first answer"}))
        .unwrap();
    db.deliver_waiting_matters(None).unwrap();
    assert_eq!(claim(&db).run["delivery_id"], later["delivery_id"]);
}

#[test]
fn model_retries_and_compaction_share_the_same_attempt_limit() {
    let db = Store::open(":memory:").unwrap();
    let (_, _, p) = setup(&db);
    fork(&db, &p, false);
    let child = claim(&db);
    let compact = db
        .record_call(&child, "compaction_call", json!({}))
        .unwrap();
    db.update_call(
        &child,
        "compaction_call",
        field(&compact, "id").unwrap(),
        json!({"provider_attempts":1}),
    )
    .unwrap();
    let model = db.record_call(&child, "model_call", json!({})).unwrap();
    for _ in 0..2 {
        db.start_text_stream(&child, field(&model, "id").unwrap())
            .unwrap()
            .discard()
            .unwrap();
    }
    assert!(matches!(
        db.start_text_stream(&child, field(&model, "id").unwrap()),
        Err(StoreError::Conflict(_))
    ));
    assert!(
        db.update_call(
            &child,
            "compaction_call",
            field(&compact, "id").unwrap(),
            json!({"provider_attempts":2})
        )
        .is_err()
    );
}

#[test]
fn selected_children_are_routed_atomically_even_with_two_dispatchers() {
    let tmp = tempfile::tempdir().unwrap();
    let path = tmp.path().join("test.db");
    let db = Store::open(&path).unwrap();
    let (_, _, p) = setup(&db);
    let group=tool(&db,&p,"context.fork",json!({"branches":[{"name":"A","mode":"simulate","task":"a"},{"name":"B","mode":"simulate","task":"b"}]})).unwrap();
    let a = claim(&db);
    let b = claim(&db);
    let bid = field(&b.run, "session_id").unwrap();
    db.promote_context("u", "reader", &promote_request(bid))
        .unwrap();
    assert!(
        db.bind_matter(
            "u",
            "reader",
            &json!({"matter_id":"music","title":"other","goal":"test"})
        )
        .is_err()
    );
    assert!(tool(&db, &p, "context.join", json!({"group":group["group"]})).is_err());
    let joined = tool(
        &db,
        &p,
        "context.join",
        json!({"group":group["group"],"child_session_ids":[a.run["session_id"]]}),
    )
    .unwrap();
    db.finish(&p, "queued", json!({})).unwrap();
    db.finish(&a, "completed", json!({"output":"A"})).unwrap();
    let jobs = [Store::open(&path).unwrap(), Store::open(&path).unwrap()]
        .map(|worker| std::thread::spawn(move || worker.pump_context(None).unwrap()));
    for job in jobs {
        job.join().unwrap();
    }
    let next = claim(&db);
    assert_eq!(next.run["input"]["join_id"], joined["join_id"]);
    assert_eq!(next.run["input"]["results"].as_array().unwrap().len(), 1);
    assert!(db.claim("extra", 10).unwrap().is_none());
    db.finish(&b, "completed", json!({"output":"B"})).unwrap();
    assert_eq!(
        db.matters("u", "reader", Some("music")).unwrap()["session_id"],
        bid
    );
}

use super::*;
use crate::store::tests::setup;
use std::thread;

fn link(db: &Store, sid: &str) -> Value {
    let req =
        json!({"matter_id":"report","session_id":sid,"title":"Report","goal":"Test the service"});
    db.bind_matter("u", "reader", &req).unwrap()
}
fn send(db: &Store, body: &str, attention: bool) -> Value {
    let e = db
        .post_event(
            "u",
            json!({"type":"message","source":"user","content":body}),
            None,
        )
        .unwrap();
    let mut r = json!({"event_id":e["id"]});
    if attention {
        r["attention"] = json!({"note":"!",
        });
    }
    db.post_matter_input("u", "reader", "report", &r, None)
        .unwrap()
}

#[test]
fn blocked_model_page_does_not_starve_the_next_matter() {
    let db = Store::open(":memory:").unwrap();
    setup(&db);
    let mut matters = (0..33)
        .map(|i| {
            db.bind_matter(
                "u",
                "reader",
                &json!({
                    "matter_id":format!("item-{i}"), "title":"Test", "goal":"Read pending input"
                }),
            )
            .unwrap()
        })
        .collect::<Vec<_>>();
    matters.sort_by_key(|m| m["session_id"].as_str().unwrap().to_owned());
    let event = db
        .post_event(
            "u",
            json!({"type":"message","source":"user","content":"hello"}),
            None,
        )
        .unwrap();
    db.tx(|c| {
        for (i, m) in matters.iter_mut().enumerate() {
            if i < 32 {
                m["model_override"] = json!({"model":"unavailable"});
                c.execute(
                    "UPDATE matters SET doc=? WHERE sid=?",
                    params![m.to_string(), field(m, "session_id")?],
                )?;
            }
            inbox::enqueue(c, "u", m, &json!({"event_id":event["id"]}))?;
        }
        Ok(())
    })
    .unwrap();
    assert_eq!(db.deliver_waiting_matters(None).unwrap(), 0);
    assert_eq!(db.deliver_waiting_matters(None).unwrap(), 1);
    assert_eq!(db.deliver_waiting_matters(None).unwrap(), 0);
}
fn tool(db: &Store, w: &Work, name: &str, args: Value) -> Value {
    let call = db
        .record_call(w, "tool_call", json!({"tool_id":name,"arguments":args}))
        .unwrap();
    let key = field(&call, "id").unwrap();
    let result = db.matter_tool(w, key, None).unwrap();
    assert_eq!(result, db.matter_tool(w, key, None).unwrap());
    result
}
#[test]
fn queued_input_survives_restart_and_competing_workers() {
    let dir = tempfile::tempdir().unwrap();
    let p = dir.path().join("test.db");
    let (a, b) = {
        let db = Store::open(&p).unwrap();
        let (sid, rid, w) = setup(&db);
        link(&db, &sid);
        let a = send(&db, "a", false);
        let b = send(&db, "b", true);
        assert_eq!(a["state"], "queued");
        assert_eq!(db.deliver_waiting_matters(None).unwrap(), 0);
        assert_eq!(
            db.get("u", "run", &rid).unwrap()["inputs"]
                .as_array()
                .unwrap()
                .len(),
            1
        );
        db.finish(&w, "completed", json!({})).unwrap();
        (a, b)
    };
    let a1 = Store::open(&p).unwrap();
    let a2 = Store::open(&p).unwrap();
    let workers =
        [a1, a2].map(|db| thread::spawn(move || db.deliver_waiting_matters(None).unwrap()));
    assert_eq!(
        workers
            .into_iter()
            .map(|x| x.join().unwrap())
            .sum::<usize>(),
        1
    );
    let db = Store::open(&p).unwrap();
    let mut run_id = Value::Null;
    for receipt in [a, b] {
        let delivered = db
            .matter_receipt(
                "u",
                "reader",
                "report",
                field(&receipt, "event_id").unwrap(),
            )
            .unwrap();
        assert_eq!(delivered["delivery_id"], receipt["delivery_id"]);
        assert_eq!(delivered["state"], "accepted");
        if run_id.is_null() {
            run_id = delivered["run_id"].clone()
        }
        assert_eq!(run_id, delivered["run_id"]);
    }
    let run = db.get("u", "run", run_id.as_str().unwrap()).unwrap();
    assert_eq!(run["inputs"][0]["content"], "a");
    assert_eq!(run["inputs"][1]["content"], "b");
    assert_eq!(db.deliver_waiting_matters(None).unwrap(), 0);
}
#[test]
fn handoff_is_atomic_and_accepted_deliveries_never_move() {
    let db = Store::open(":memory:").unwrap();
    let (sid, _, w) = setup(&db);
    link(&db, &sid);
    let e = send(&db, "one", false);
    let req = json!({"expected_revision":1});
    assert!(db.handoff_matter("u", "reader", "report", &req).is_err());
    db.finish(&w, "completed", json!({})).unwrap();
    let target = db.handoff_matter("u", "reader", "report", &req).unwrap();
    assert_eq!(
        target,
        db.handoff_matter("u", "reader", "report", &req).unwrap()
    );
    assert_eq!(target["previous_session_id"], sid);
    assert_eq!(target["revision"], 2);
    assert_eq!(db.deliver_waiting_matters(None).unwrap(), 1);
    let r = db
        .matter_receipt("u", "reader", "report", field(&e, "event_id").unwrap())
        .unwrap();
    assert_eq!(r["session_id"], target["session_id"]);
    assert_eq!(e["delivery_id"], r["delivery_id"]);
    let next = db.claim("worker", 60).unwrap().unwrap();
    db.finish(&next, "completed", json!({})).unwrap();
    let third = db
        .handoff_matter("u", "reader", "report", &json!({"expected_revision":2}))
        .unwrap();
    assert_ne!(third["session_id"], target["session_id"]);
    let repeated = db
        .post_matter_input(
            "u",
            "reader",
            "report",
            &json!({"event_id":e["event_id"]}),
            None,
        )
        .unwrap();
    assert_eq!(repeated, r);
    assert!(db.claim("worker", 60).unwrap().is_none());
}
#[test]
fn handoff_moves_unfired_reminders_and_revokes_the_old_session() {
    let db = Store::open(":memory:").unwrap();
    let (sid, _, w) = setup(&db);
    link(&db, &sid);
    db.finish(&w, "completed", json!({})).unwrap();
    let entry = send(&db, "secret note", false);
    let next = db.claim("worker", 60).unwrap().unwrap();
    db.finish(&next, "completed", json!({})).unwrap();
    let schedule =
        json!({"key":"mix","at":(chrono::Utc::now()+chrono::Duration::hours(1)).to_rfc3339()});
    let wake = db.set_wakeup("u", &sid, &schedule).unwrap();
    let mut req = json!({"expected_revision":1,"opening":{"source_session_id":sid,
        "event_id":"not-accepted","instruction":"Review revision 2"}});
    assert!(db.handoff_matter("u", "reader", "report", &req).is_err());
    assert_eq!(db.wakeup("u", &sid, "mix").unwrap(), wake);
    req["opening"]["event_id"] = entry["event_id"].clone();
    let result = db.handoff_matter("u", "reader", "report", &req).unwrap();
    assert_eq!(
        result,
        db.handoff_matter("u", "reader", "report", &req).unwrap()
    );
    let target = result["session_id"].as_str().unwrap();
    let history = db.history("u", target).unwrap();
    assert_eq!(history.as_array().unwrap().len(), 1);
    assert!(history.to_string().contains("Review revision 2"));
    assert!(!history.to_string().contains("secret note"));
    let moved = db.wakeup("u", target, "mix").unwrap();
    assert_eq!(moved["wakeup_id"], wake["wakeup_id"]);
    assert_eq!(moved["revision"], 2);
    assert_eq!(moved["due_at"], wake["due_at"]);
    assert!(db.set_wakeup("u", &sid, &schedule).is_err());
    assert!(
        db.bind_matter(
            "u",
            "reader",
            &json!({"matter_id":"other","session_id":sid,"title":"stale","goal":"retired"})
        )
        .is_err()
    );
    assert!(
        db.deliver(
            "u",
            entry["event_id"].as_str().unwrap(),
            json!({"target":{"session_id":sid},"action":"start_run"}),
            None
        )
        .is_err()
    );
    db.tx(|c| {
        c.execute("UPDATE wakeups SET due=unixepoch()-1", [])?;
        Ok(())
    })
    .unwrap();
    assert_eq!(db.deliver_due_wakeups(None).unwrap(), 1);
    assert_eq!(db.deliver_due_wakeups(None).unwrap(), 0);
    let delivered = db.claim("worker", 60).unwrap().unwrap();
    assert_eq!(delivered.run["session_id"], target);
    assert_eq!(delivered.run["input"]["wakeup_id"], wake["wakeup_id"]);
}

#[test]
fn snapshot_marks_and_batch_boundary_are_replay_safe() {
    let db = Store::open(":memory:").unwrap();
    let (sid, _, w) = setup(&db);
    link(&db, &sid);
    send(&db, "first", false);
    let marked = send(&db, "你a", true);
    let (fresh, pair) = db.inbox_boundary(&w, 2, true).unwrap();
    assert_eq!(pair.len(), 2);
    assert_eq!(pair[0]["tool_calls"][0]["id"], pair[1]["tool_call_id"]);
    assert_eq!(db.inbox_boundary(&w, 2, true).unwrap().1, pair);
    let status: Value = serde_json::from_str(pair[1]["content"].as_str().unwrap()).unwrap();
    assert_eq!(status["total"], 2);
    assert_eq!(status["marked"], 1);
    assert_eq!(status["items"][0]["chars"], 2);
    send(&db, "later", true);
    let accepted = tool(&db, &w, "pull_messages", json!({"filter":"marked"}));
    assert_eq!(accepted["accepted"], json!([2]));
    assert_eq!(
        tool(&db, &w, "pull_messages", json!({"filter":"marked"}))["accepted"],
        json!([])
    );
    assert_eq!(fresh["inputs"].as_array().unwrap().len(), 1);
    db.finish(&w, "queued", json!({})).unwrap();
    let next = db.claim("worker", 60).unwrap().unwrap();
    let (run, pair) = db.inbox_boundary(&next, 6, true).unwrap();
    assert_eq!(run["inputs"][1]["id"], marked["event_id"]);
    assert_eq!(
        run["input_positions"][field(&marked, "event_id").unwrap()],
        6
    );
    let status: Value = serde_json::from_str(pair[1]["content"].as_str().unwrap()).unwrap();
    assert_eq!(status["items"][0]["seq"], 3);
    assert_eq!(status["items"].as_array().unwrap().len(), 1);
    db.finish(&next, "completed", json!({})).unwrap();
    assert_eq!(db.deliver_waiting_matters(None).unwrap(), 1);
    let final_run = db.claim("worker", 60).unwrap().unwrap().run;
    assert_eq!(final_run["inputs"][0]["content"], "first");
    assert_eq!(final_run["inputs"][1]["content"], "later");
}
#[test]
fn transfer_requires_source_receipt_and_exposes_only_its_instruction() {
    let db = Store::open(":memory:").unwrap();
    let (sid, _, w) = setup(&db);
    let e = &w.run["input"]["id"];
    let req = json!({"title":"Task","goal":"private instruction","placement":"separate","event_id":e,"evidence_refs":[]});
    let m = tool(&db, &w, "start_matter", req);
    assert_ne!(m["session_id"], sid);
    let target = db
        .get("u", "run", field(&m["receipt"], "run_id").unwrap())
        .unwrap();
    assert!(
        target["input"]["content"]
            .as_str()
            .unwrap()
            .contains("private instruction")
    );
    assert!(!target.to_string().contains("check CI"));
    let unauthorized = db
        .post_event("u", json!({"type":"message","content":"not visible"}), None)
        .unwrap();
    let transfer =
        json!({"source_session_id":sid,"event_id":unauthorized["id"],"instruction":"stolen event"});
    assert!(matches!(
        db.post_matter_input(
            "u",
            "reader",
            field(&m, "matter_id").unwrap(),
            &transfer,
            None
        ),
        Err(StoreError::NotFound)
    ));
    assert!(matches!(
        db.matter_receipt(
            "another",
            "reader",
            field(&m, "matter_id").unwrap(),
            e.as_str().unwrap()
        ),
        Err(StoreError::NotFound)
    ));
}

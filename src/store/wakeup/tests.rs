use super::*;
use crate::store::tests::setup;

fn when(seconds: i64) -> String {
    (Utc::now() + chrono::Duration::seconds(seconds)).to_rfc3339_opts(SecondsFormat::Secs, true)
}

// Override only the timer index. The admission transaction still has to
// compare the active revision, target and database time.
fn expire(db: &Store, key: &str) {
    db.tx(|c| {
        assert_eq!(
            c.execute(
                "UPDATE wakeups SET due=unixepoch()-1 WHERE name=? AND due IS NOT NULL",
                [key]
            )?,
            1
        );
        Ok(())
    })
    .unwrap();
}

#[test]
fn wakeup_revisions_are_per_agent_and_never_reactivate_old_settings() {
    let db = Store::open(":memory:").unwrap();
    let (sid, _, _) = setup(&db);
    let first = json!({"key":"report","at":when(120),"reason":"Check the test results"});
    let receipt = db.set_wakeup("u", &sid, &first).unwrap();
    assert_eq!(receipt["revision"], 1);
    assert_eq!(receipt, db.set_wakeup("u", &sid, &first).unwrap());
    assert_eq!(db.deliver_due_wakeups(None).unwrap(), 0);
    assert!(matches!(
        db.wakeup("other", &sid, "report"),
        Err(StoreError::NotFound)
    ));
    assert!(matches!(
        db.set_wakeup("other", &sid, &first),
        Err(StoreError::NotFound)
    ));
    let other = db
        .create_session("u", json!({"agent_id":"reader"}))
        .unwrap();
    let other = field(&other, "id").unwrap();
    assert!(matches!(
        db.wakeup("u", other, "report"),
        Err(StoreError::NotFound)
    ));
    assert!(matches!(
        db.set_wakeup("u", other, &first),
        Err(StoreError::Conflict(_))
    ));
    let edit = json!({"key":"report","at":when(240),"expected_revision":1});
    expire(&db, "report");
    let second = db.set_wakeup("u", &sid, &edit).unwrap();
    let wid = field(&receipt, "wakeup_id").unwrap();
    assert_eq!(second["revision"], 2);
    assert_eq!(second["wakeup_id"], wid);
    assert!(matches!(
        db.set_wakeup(
            "u",
            &sid,
            &json!({"key":"report","at":null,"expected_revision":1})
        ),
        Err(StoreError::Conflict(_))
    ));
    expire(&db, "report");
    assert!(!db.deliver_wakeup(wid, 1, None).unwrap());
    let cancel = json!({"key":"report","at":null,"expected_revision":2});
    let cancelled = db.set_wakeup("u", &sid, &cancel).unwrap();
    assert_eq!(cancelled["revision"], 3);
    assert_eq!(cancelled["state"], "cancelled");
    assert_eq!(cancelled["due_at"], Value::Null);
    assert_eq!(cancelled, db.set_wakeup("u", &sid, &cancel).unwrap());
    for old in [first, edit] {
        let replay = db.set_wakeup("u", &sid, &old).unwrap();
        assert_eq!(replay["state"], "cancelled");
        assert_eq!(replay["original_receipt"]["state"], "scheduled");
    }
    assert!(!db.deliver_wakeup(wid, 2, None).unwrap());
    assert_eq!(db.deliver_due_wakeups(None).unwrap(), 0);
}

#[test]
fn wakeup_admission_is_atomic_and_follows_the_in_flight_run() {
    let db = Store::open(":memory:").unwrap();
    let (sid, rid, work) = setup(&db);
    let input = json!({"key":"clock","at":when(120)});
    db.set_wakeup("u", &sid, &input).unwrap();
    expire(&db, "clock");
    let before = db.pending_events(100).unwrap();
    db.tx(|c| {
        c.execute_batch(
            "CREATE TEMP TRIGGER fail_delivery BEFORE INSERT ON objects WHEN NEW.kind='delivery'
            BEGIN SELECT RAISE(ABORT, 'fail between event and delivery'); END;",
        )?;
        Ok(())
    })
    .unwrap();
    assert_eq!(db.deliver_due_wakeups(None).unwrap(), 0);
    assert_eq!(db.wakeup("u", &sid, "clock").unwrap()["state"], "scheduled");
    assert_eq!(db.pending_events(100).unwrap(), before);
    assert_eq!(
        db.get("u", "run", &rid).unwrap()["inputs"]
            .as_array()
            .unwrap()
            .len(),
        1
    );
    db.tx(|c| {
        c.execute_batch("DROP TRIGGER fail_delivery")?;
        Ok(())
    })
    .unwrap();
    expire(&db, "clock");
    assert_eq!(db.deliver_due_wakeups(None).unwrap(), 1);
    let receipt = db.wakeup("u", &sid, "clock").unwrap();
    assert_eq!(receipt["run_id"], rid);
    assert_eq!(
        db.get("u", "delivery", field(&receipt, "delivery_id").unwrap())
            .unwrap()["action"],
        "add_input"
    );
    assert_eq!(
        db.get("u", "run", &rid).unwrap()["inputs"][1]["id"],
        receipt["event_id"]
    );
    assert!(matches!(
        db.finish(&work, "completed", json!({})),
        Err(StoreError::StaleLease)
    ));
    assert_eq!(
        db.set_wakeup("u", &sid, &input).unwrap()["state"],
        "delivered"
    );
}

#[test]
fn wakeup_tool_receipt_and_timer_are_fenced_and_atomic() {
    let db = Store::open(":memory:").unwrap();
    let (sid, _, w) = setup(&db);
    let call = db
        .record_call(
            &w,
            "tool_call",
            json!({
                "tool_id":"set_wakeup","arguments":{"key":"check","at":when(120)}
            }),
        )
        .unwrap();
    let cid = field(&call, "id").unwrap();
    db.tx(|c| {
        c.execute_batch(
            "CREATE TEMP TRIGGER fail_history BEFORE INSERT ON history
            BEGIN SELECT RAISE(ABORT, 'fail after scheduling'); END;",
        )?;
        Ok(())
    })
    .unwrap();
    assert!(db.set_wakeup_tool(&w, cid).is_err());
    assert!(matches!(
        db.wakeup("u", &sid, "check"),
        Err(StoreError::NotFound)
    ));
    assert_eq!(db.get("u", "tool_call", cid).unwrap()["status"], "pending");
    db.tx(|c| {
        c.execute_batch("DROP TRIGGER fail_history")?;
        Ok(())
    })
    .unwrap();
    let result = db.set_wakeup_tool(&w, cid).unwrap();
    assert_eq!(result, db.set_wakeup_tool(&w, cid).unwrap());
    let receipts = db
        .pending_events(100)
        .unwrap()
        .into_iter()
        .filter(|e| e["type"] == "tool.result_received" && e["tool_call_id"] == cid)
        .collect::<Vec<_>>();
    assert_eq!(receipts.len(), 1);
    assert_eq!(receipts[0]["result"], result);
    let late = db
        .record_call(
            &w,
            "tool_call",
            json!({
                "tool_id":"set_wakeup","arguments":{"key":"check","at":null,"expected_revision":1}
            }),
        )
        .unwrap();
    db.finish(&w, "cancelled", json!({})).unwrap();
    assert!(matches!(
        db.set_wakeup_tool(&w, field(&late, "id").unwrap()),
        Err(StoreError::StaleLease)
    ));
    assert_eq!(db.wakeup("u", &sid, "check").unwrap(), result);
}

#[test]
fn wakeup_competing_workers_recover_once_after_restart() {
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("test.db");
    let sid = {
        let db = Store::open(&path).unwrap();
        let (sid, _, w) = setup(&db);
        db.finish(&w, "completed", json!({})).unwrap();
        db.set_wakeup(
            "u",
            &sid,
            &json!({"key":"recheck","at":when(120),"reason":"Review release"}),
        )
        .unwrap();
        expire(&db, "recheck");
        sid
    };
    let barrier = Arc::new(std::sync::Barrier::new(2));
    let workers = (0..2)
        .map(|_| {
            let db = Store::open(&path).unwrap();
            let barrier = barrier.clone();
            std::thread::spawn(move || {
                barrier.wait();
                db.deliver_due_wakeups(Some(3)).unwrap()
            })
        })
        .collect::<Vec<_>>();
    assert_eq!(
        workers
            .into_iter()
            .map(|h| h.join().unwrap())
            .sum::<usize>(),
        1
    );
    let db = Store::open(&path).unwrap();
    assert_eq!(db.deliver_due_wakeups(None).unwrap(), 0);
    let receipt = db.wakeup("u", &sid, "recheck").unwrap();
    assert_eq!(receipt["state"], "delivered");
    let eid = field(&receipt, "event_id").unwrap();
    let queued = db
        .pending_events(100)
        .unwrap()
        .into_iter()
        .filter(|e| e["type"] == "wakeup.due")
        .collect::<Vec<_>>();
    assert_eq!(queued.len(), 1);
    assert_eq!(queued[0]["id"], eid);
    assert_eq!(queued[0]["source"], "loom");
    assert_eq!(queued[0]["content"], "Review release");
    let run = db
        .get("u", "run", field(&receipt, "run_id").unwrap())
        .unwrap();
    assert_eq!(run["input"], queued[0]);
    assert_eq!(run["agent_snapshot"]["_max_rounds"], 3);
    assert_eq!(run["session_id"], sid);
    assert!(matches!(
        db.deliver(
            "u",
            eid,
            json!({"action":"start_run","target":{"session_id":sid}}),
            None
        ),
        Err(StoreError::Conflict(_))
    ));
    assert_eq!(
        db.list("u", "delivery", Some(eid))
            .unwrap()
            .as_array()
            .unwrap()
            .len(),
        1
    );
}

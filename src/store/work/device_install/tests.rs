use super::*;

#[test]
fn approval_is_bound_to_exact_args_service_and_directory() {
    let run = json!({"tool_directory_revision":1,"session_id":"s","agent_id":"a"});
    let selection = json!({"agent_revision":"v"});
    let receipt = json!({"service_id":"office.editor","refresh":{}});
    let mut call = json!({"status":"approved","tool_directory_revision":1,
        "arguments":{"action":"install","app":"editor"},
        "install_review":{"service_id":"office.editor","needs_admin":true,"agent_revision":"v",
            "session_id":"s","agent_id":"a"}});
    assert!(check_review(&call, &run, &selection, &receipt).is_err());
    call["approval_decision"] = json!({"allow":true,"arguments":call["arguments"]});
    check_review(&call, &run, &selection, &receipt).unwrap();
    for (path, value) in [
        ("/approval_decision/allow", json!(false)),
        ("/arguments/app", json!("other")),
        ("/install_review/service_id", json!("office.other")),
        ("/install_review/agent_revision", json!("revoked")),
        ("/install_review/agent_id", json!("other")),
        ("/install_review/session_id", json!("other")),
        ("/tool_directory_revision", json!(0)),
        ("/status", json!("awaiting_approval")),
    ] {
        let mut stale = call.clone();
        *stale.pointer_mut(path).unwrap() = value;
        assert!(
            check_review(&stale, &run, &selection, &receipt).is_err(),
            "{path}"
        );
    }
}

#[test]
fn install_adds_one_service_and_refreshes_current_run_exactly_once() -> Result<()> {
    let home = tempfile::tempdir().unwrap();
    let catalog = crate::catalog::Catalog::open(home.path()).unwrap();
    let db = Store::open(home.path().join("state/loom.db"))?.with_catalog(catalog.clone())?;
    // Local catalog fixture. The Agent already has read access to the member,
    // but this Session hasn't selected it yet.
    db.tx(|c| {
        for (kind, key, mut doc) in [
            (
                "plugin",
                "office",
                json!({"enabled":true,"package":"internal-tools","version":"1.0.0"}),
            ),
            ("settings", "office", json!({"transport":"oi-http"})),
            (
                "toolset",
                "office.editor",
                json!({"ready":true,"members":["office.editor.read"],
                "source":"oi","instance":"office","kind":"device-app","settings_revision":"r"}),
            ),
            (
                "tool",
                "office.editor.read",
                json!({"toolset":"office.editor","source":"oi","instance":"office",
                "settings_revision":"r","binding":{"service":"editor","member":"read","source":{"app":"editor","action":"read","channel":"pc"}}}),
            ),
        ] {
            doc["id"] = json!(key);
            doc["revision"] = json!("r");
            c.execute(
                "INSERT INTO catalog_versions VALUES(?,?,'r',?)",
                params![kind, key, doc.to_string()],
            )?;
            c.execute(
                "INSERT INTO catalog_current VALUES(?,?,'r')",
                params![kind, key],
            )?;
        }
        Ok(())
    })?;
    let agent = catalog
        .create_agent(
            "u",
            true,
            json!({"id":"reader",
        "tools":[{"toolset":"office.editor"}],"grants":{"toolsets":["office.editor"],
            "device_apps":{"pc":{"publisher":"lab","packages":["editor"]}}}}),
        )
        .unwrap();
    let session = db.create_session("u", json!({"agent_id":"reader","services":["prior"]}))?;
    let sid = field(&session, "id")?;
    let event = db.post_event("u", json!({"type":"message","text":"install editor"}), None)?;
    db.deliver(
        "u",
        field(&event, "id")?,
        json!({"target":{"session_id":sid},"action":"start_run"}),
        None,
    )?;
    let mut w = db.claim("worker", 120)?.unwrap();
    let mut proposed = session.clone();
    proposed["services"] = json!(["prior", "office.editor"]);
    for i in 1..=2 {
        let before = db.get("u", "session", sid)?;
        let directory = catalog.run_tools("u", false, "reader", &w.run).unwrap().0;
        let (selection, refresh) = catalog
            .reselect_oi(&w.run, &proposed, directory.as_array().unwrap())
            .unwrap();
        let call = db.record_call(
            &w,
            "tool_call",
            json!({"entry":"direct","tool_id":"device_apps",
            "arguments":{"action":"install","app":"editor"},"directory":directory,
            "install_review":{"service_id":"office.editor","agent_revision":agent["revision"],
                "session_id":sid,"agent_id":agent["id"],"needs_admin":false}}),
        )?;
        let cid = field(&call, "id")?;
        let receipt = json!({"service_id":"office.editor","refresh":refresh});
        let commit = |s: &Value| db.commit_device_install(&w, cid, s, &selection, receipt.clone());
        let mut stale = before.clone();
        stale["services"] = json!([]);
        assert!(commit(&stale).is_err());
        assert_eq!(db.get("u", "session", sid)?, before);
        assert_eq!(db.get("u", "tool_call", cid)?["status"], "pending");
        let saved = commit(&before)?;
        assert_eq!(saved["status"], "completed");
        assert_eq!(saved["result"]["refresh"]["revision"], 1);
        assert_eq!(commit(&before)?, saved);
        assert_eq!(db.history("u", sid)?.as_array().unwrap().len(), 1 + i);
        assert_eq!(
            db.get("u", "session", sid)?["services"],
            proposed["services"]
        );
        w.run = db.get("u", "run", field(&w.run, "id")?)?;
        assert_eq!(w.run["services"], proposed["services"]);
        assert_eq!(w.run["oi_bindings"][0]["id"], "office.editor.read");
        assert_eq!(w.run["tool_directory_revision"], 1);
        if i == 1 {
            assert_eq!(w.run["refresh_base_call_id"], cid);
        }
    }
    Ok(())
}

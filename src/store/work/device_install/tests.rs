use super::*;

#[test]
fn approval_is_bound_to_exact_args_instance_and_directory() {
    let run = json!({"tool_directory_revision":1,"session_id":"s","agent_id":"a"});
    let selection = json!({"agent_revision":"v"});
    let receipt = json!({"instance_ref":"office.editor","refresh":{}});
    let mut call = json!({"status":"approved","tool_directory_revision":1,
        "arguments":{"action":"install","app":"editor"},
        "install_review":{"instance_ref":"office.editor","needs_admin":true,"agent_revision":"v",
            "session_id":"s","agent_id":"a"}});
    assert!(check_review(&call, &run, &selection, &receipt).is_err());
    call["approval_decision"] = json!({"allow":true,"arguments":call["arguments"]});
    check_review(&call, &run, &selection, &receipt).unwrap();
    for (path, value) in [
        ("/approval_decision/allow", json!(false)),
        ("/arguments/app", json!("other")),
        ("/install_review/instance_ref", json!("office.other")),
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
fn install_adds_one_instance_and_refreshes_current_run_exactly_once() -> Result<()> {
    // The trusted OIS origin is process scoped. Keep this fixture isolated
    // from concurrent tests and use a local-only, synthetic device grant.
    if std::env::var_os("RA_DEVICE_INSTALL_FIXTURE").is_none() {
        let status = std::process::Command::new(std::env::current_exe().unwrap())
            .args([
                "install_adds_one_instance_and_refreshes_current_run_exactly_once",
                "--nocapture",
            ])
            .env("RA_DEVICE_INSTALL_FIXTURE", "1")
            .env("LOOM_OI_LOCAL_URL", "http://127.0.0.1:8001")
            .env("LOOM_OI_LOCAL_INSTANCE_ID", "office-1")
            .status()
            .unwrap();
        assert!(status.success());
        return Ok(());
    }
    use sha2::{Digest, Sha256};
    let hash = |v: &Value| format!("{:x}", Sha256::digest(v.to_string().as_bytes()));
    let settings = json!({"transport":"oi-http","base_url":"http://127.0.0.1:8001","ois_instance_id":"office-1","workspace_owner":"u","id":"office"});
    let revision = hash(&settings);
    let subject = hash(&json!([
        "workspace-device-v1",
        crate::catalog::workspace_subject("u", "reader")
    ]));
    let home = tempfile::tempdir().unwrap();
    let catalog = crate::catalog::Catalog::open(home.path()).unwrap();
    let db = Store::open(home.path().join("state/loom.db"))?.with_catalog(catalog.clone())?;
    db.tx(|c| {
        for (kind, key, mut doc) in [
            (
                "plugin",
                "office",
                json!({"enabled":true,"package":"internal-tools","version":crate::catalog::OI_VERSION}),
            ),
            ("settings", "office", {let mut row = settings.clone(); row["auto_workspaces"] = json!(true); row}),
            (
                "toolset",
                "office.editor",
                json!({"ready":true,"members":["office.editor.read"],
                "source":"oi","instance":"office","kind":"device-app","settings_revision":revision}),
            ),
            (
                "tool",
                "office.editor.read",
                json!({"toolset":"office.editor","source":"oi","instance":"office",
                "settings_revision":revision,"binding":{"instance_ref":"editor","member":"read","host":"pc",
                    "device_app":{"publisher":"lab","package":"editor","subject":subject},"source":{"app":"editor","action":"read","channel":"pc"}}}),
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
    catalog
        .create_agent(
            "u",
            true,
            json!({"id":"reader","allowed_selection":[],"grants":{
        "device_apps":{"pc":{"publisher":"lab","packages":["editor"]}}}}),
        )
        .unwrap();
    let session = db.create_session("u", json!({"agent_id":"reader","selection":[]}))?;
    let sid = field(&session, "id")?;
    let event = db.post_event("u", json!({"type":"message","text":"install editor"}), None)?;
    db.deliver(
        "u",
        field(&event, "id")?,
        json!({"target":{"session_id":sid},"action":"start_run"}),
        None,
    )?;
    let mut w = db.claim("worker", 120)?.unwrap();
    for i in 1..=2 {
        let before = db.get("u", "session", sid)?;
        let agent = catalog.get_agent("u", false, "reader").unwrap();
        let directory = catalog.run_tools("u", false, "reader", &w.run).unwrap().0;
        let review = json!({"instance_ref":"editor","agent_revision":agent["revision"],
            "instance":"office","host":"pc","channel":"pc","packages":[{"name":"editor","publisher":"lab"}],
            "instances":[{"name":"editor","package":"editor","exports":{"instance_ref":"editor","actions":["read"]}}],
            "session_id":sid,"agent_id":agent["id"],"needs_admin":false});
        let (_, selection, refresh, _) = catalog
            .preview_device_install(&w.run, &before, &review, directory.as_array().unwrap())
            .unwrap();
        let call = db.record_call(
            &w,
            "tool_call",
            json!({"entry":"direct","tool_id":"device_apps",
            "arguments":{"action":"install","app":"editor"},"directory":directory,
            "install_review":review}),
        )?;
        let cid = field(&call, "id")?;
        let receipt = json!({"instance_ref":"editor","refresh":refresh});
        let commit = |s: &Value| db.commit_device_install(&w, cid, s, &selection, receipt.clone());
        let mut stale = before.clone();
        stale["selection"] = json!([{"ref":"stale"}]);
        assert!(commit(&stale).is_err());
        assert_eq!(db.get("u", "session", sid)?, before);
        assert_eq!(db.get("u", "tool_call", cid)?["status"], "pending");
        let saved = commit(&before)?;
        assert_eq!(saved["status"], "completed");
        assert_eq!(saved["result"]["refresh"]["revision"], 1);
        assert_eq!(commit(&before)?, saved);
        assert_eq!(db.history("u", sid)?.as_array().unwrap().len(), 1 + i);
        assert_eq!(
            db.get("u", "session", sid)?["selection"],
            selection["selection"]
        );
        let current = catalog.get_agent("u", false, "reader").unwrap();
        assert_eq!(current["allowed_selection"], selection["selection"]);
        assert_eq!(selection["selection"][0]["actions"], json!(["read"]));
        assert_eq!(
            db.create_session("u", json!({"agent_id":"reader"}))?["selection"],
            json!([])
        );
        w.run = db.get("u", "run", field(&w.run, "id")?)?;
        assert_eq!(w.run["selection"], selection["selection"]);
        assert_eq!(w.run["oi_bindings"][0]["id"], "office.editor.read");
        assert_eq!(w.run["tool_directory_revision"], 1);
        if i == 1 {
            assert_eq!(w.run["refresh_base_call_id"], cid);
        }
    }
    Ok(())
}

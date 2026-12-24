use super::*;

#[tokio::test]
async fn context_selector_requires_a_registered_hook_on_save_and_execution() {
    let home = tempfile::tempdir().unwrap();
    let catalog = Catalog::open(home.path()).unwrap();
    let selection = json!({"context_plugin":"compaction","grants":{"plugins":["compaction"]}});
    let mut spec = json!({"id":"worker"});
    merge(&mut spec, &selection);
    let reject = |error: String| {
        assert!(
            error.starts_with("invalid:")
                && error.contains("compaction")
                && error.contains("loom.context"),
            "{error}"
        );
    };
    reject(catalog.create_agent("qa", true, spec).unwrap_err());
    let original = catalog
        .create_agent("qa", true, json!({"id":"worker"}))
        .unwrap();
    assert!(original["context_plugin"].is_null());
    reject(
        catalog
            .patch_agent("qa", true, "worker", selection.clone())
            .unwrap_err(),
    );
    assert_eq!(catalog.get_agent("qa", false, "worker").unwrap(), original);

    // A package revision can change after an otherwise valid Agent binding.
    let old = catalog.get("plugin", "compaction").unwrap();
    let source =
        "return function(loom) loom.register_context(function() return {'selected'} end) end";
    catalog
        .manage(
            "qa",
            true,
            "POST",
            "/api/plugins/compaction/versions",
            json!({"version":"2.0.0","code":source}),
        )
        .await
        .unwrap();
    catalog
        .manage(
            "qa",
            true,
            "PATCH",
            "/api/plugins/compaction",
            json!({"version":"2.0.0"}),
        )
        .await
        .unwrap();
    catalog
        .patch_agent("qa", true, "worker", selection)
        .unwrap();
    let invoke = || catalog.apply_hook("qa", "worker", "context", &json!({}));
    assert_eq!(invoke().unwrap(), Some(json!(["selected"])));
    catalog
        .manage(
            "qa",
            true,
            "PATCH",
            "/api/plugins/compaction",
            json!({"version":old["version"]}),
        )
        .await
        .unwrap();
    reject(invoke().unwrap_err());
}

fn oi_fixture() -> (tempfile::TempDir, Catalog) {
    let home = tempfile::tempdir().unwrap();
    let c = Catalog::open(home.path()).unwrap();
    c.save(
        "plugin",
        "office",
        json!({"id":"office","enabled":true,"package":"internal-tools","version":"1.0.0"}),
        None,
        None,
    )
    .unwrap();
    let settings = c
        .save(
            "settings",
            "office",
            json!({"transport":"oi-http"}),
            None,
            None,
        )
        .unwrap();
    for service in ["docs", "browser", "manage"] {
        let set = format!("office.{service}");
        let mut members = vec![];
        for action in ["read", "write"] {
            let key = format!("{set}.{action}");
            let tool = json!({"source":"oi","id":key,"toolset":set,"instance":"office","settings_revision":settings["revision"],
                "binding":{"service":service,"member":action,"source":{"action":action,"app":service,"channel":"desk"},"manager":service=="manage"}});
            c.save("tool", &key, tool, None, None).unwrap();
            members.push(key);
        }
        c.save("toolset",&set,json!({"source":"oi","id":set,"instance":"office","ready":true,"members":members,"settings_revision":settings["revision"]}),None,None).unwrap();
    }
    (home, c)
}

#[test]
fn oi_toolset_selection_requires_a_grant_without_broadening_member_access() {
    let (_home, c) = oi_fixture();
    let tools =
        json!([{"toolset":"office.docs"},{"toolset":"office.browser"},{"toolset":"loom.daily"}]);
    let denied = c
        .create_agent(
            "qa",
            false,
            json!({"id":"worker","tools":tools,"grants":{"toolsets":["office.docs"]}}),
        )
        .unwrap_err();
    assert!(
        denied.starts_with("invalid:")
            && denied.contains("office.docs")
            && denied.contains("office.browser")
            && !denied.contains("loom.daily"),
        "{denied}"
    );
    let agent = c
        .create_agent(
            "qa",
            true,
            json!({"id":"worker","grants":{"toolsets":["office.docs"]}}),
        )
        .unwrap();
    let denied = c
        .patch_agent("qa", false, "worker", json!({"tools":tools}))
        .unwrap_err();
    assert!(
        denied.contains("office.browser") && !denied.contains("office.docs"),
        "{denied}"
    );
    assert_eq!(c.get_agent("qa", false, "worker").unwrap(), agent);
    c.patch_agent("qa",true,"worker",json!({"tools":tools,"grants":{"toolsets":["office.docs"],"tools":["office.browser.read"]}})).unwrap();
    let directory = c.tools("qa", false, "worker").unwrap();
    assert!(array(&directory).any(|t| t["id"] == "office.browser.read"));
    assert!(!array(&directory).any(|t| t["id"] == "office.browser.write"));
}

#[test]
fn session_reports_agent_service_drift_without_widening_its_run_directory() {
    let (_home, c) = oi_fixture();
    let agent = c.create_agent("qa",true,json!({"id":"worker","tools":[{"toolset":"office.docs"}],"grants":{"toolsets":["office.docs"]}})).unwrap();
    let mut session = c.prepare_selection(&agent, None, &json!({})).unwrap();
    session["agent_id"] = json!("worker");
    assert_eq!(session["services"], json!(["office.docs"]));
    assert_eq!(c.unselected_toolsets("qa", &session).unwrap(), json!([]));
    let agent = c.patch_agent("qa",true,"worker",json!({
        "tools":[{"toolset":"office.docs"},{"toolset":"office.browser"},{"toolset":"office.manage"}],
        "grants":{"toolsets":["office.docs","office.browser","office.manage"]}
    })).unwrap();
    assert_eq!(
        c.unselected_toolsets("qa", &session).unwrap(),
        json!(["office.browser"])
    );
    assert!(c.unselected_toolsets("stranger", &session).is_err());
    assert_eq!(
        c.unselected_toolsets("qa", &json!({"agent_id":"worker","services":[]}))
            .unwrap(),
        json!(["office.browser", "office.docs"])
    );
    let contains_browser = |s| {
        let (dir, _) = c.run_tools("qa", false, "worker", s).unwrap();
        array(&dir).any(|t| t["id"] == "office.browser.read")
    };
    assert!(!contains_browser(&session));
    let updated = c
        .prepare_selection(
            &agent,
            Some(&session),
            &json!({"services":["office.docs","office.browser"]}),
        )
        .unwrap();
    assert!(contains_browser(&updated));
}

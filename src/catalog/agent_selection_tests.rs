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
        json!({"id":"office","enabled":true,"package":"internal-tools","version":crate::catalog::OI_VERSION}),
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
                "binding":{"instance_ref":service,"member":action,"source":{"action":action,"app":service,"channel":"desk"},"manager":service=="manage"}});
            c.save("tool", &key, tool, None, None).unwrap();
            members.push(key);
        }
        c.save("toolset",&set,json!({"source":"oi","id":set,"instance":"office","ready":true,"members":members,"settings_revision":settings["revision"]}),None,None).unwrap();
    }
    (home, c)
}

#[test]
fn agent_and_session_choose_members_without_ambient_access() {
    let (_home, c) = oi_fixture();
    let agent = c.create_agent("qa", true, json!({"id":"worker"})).unwrap();
    assert!(c.capabilities_for("qa", false, "worker", true).is_err());
    assert_eq!(
        c.capabilities_for("qa", false, "worker", false).unwrap(),
        json!([])
    );
    let rows = c.capabilities_for("qa", true, "worker", true).unwrap();
    let reference = |app: &str| array(&rows).find(|r| r["app"] == app).unwrap()["ref"].clone();
    let docs = reference("docs");
    let browser = reference("browser");
    let allowed = json!([{"ref":docs},{"ref":browser,"actions":["read"]}]);
    let defaults = json!([{"ref":docs,"actions":["write"]}]);
    for input in [
        json!({"allowed_selection":allowed}),
        json!({"spec":{"allowed_selection":allowed}}),
    ] {
        let mut input = input;
        input["id"] = json!("forged");
        assert!(c.create_agent("qa", false, input).is_err());
    }
    assert!(
        c.patch_agent("qa", false, "worker", json!({"allowed_selection":allowed}))
            .is_err()
    );
    assert!(
        c.prepare_selection(&agent, None, &json!({"selection":defaults}))
            .is_err()
    );
    let a = c
        .patch_agent(
            "qa",
            true,
            "worker",
            json!({"allowed_selection":allowed,"default_selection":defaults}),
        )
        .unwrap();
    let rows = c.capabilities_for("qa", false, "worker", false).unwrap();
    let item = array(&rows).find(|r| r["ref"] == browser).unwrap();
    assert_eq!(item["whole"], false);
    assert_eq!(item["actions"].as_array().unwrap().len(), 1);
    assert_eq!(
        c.prepare_selection(&a, None, &json!({})).unwrap()["selection"],
        defaults
    );
    assert_eq!(
        c.prepare_selection(&a, None, &json!({"selection":[]}))
            .unwrap()["selection"],
        json!([])
    );
    for input in [
        json!({"selection":[{"ref":browser}]}),
        json!({"selection":[{"ref":browser,"actions":["read","write"]}]}),
        json!({"selection":[{"ref":docs,"actions":["read","read"]}]}),
        json!({"selection":[{"ref":docs,"actions":[]}]}),
        json!({"selection":[{"ref":docs},{"ref":docs}]}),
        json!({"selection":[{"ref":"office.docs"}]}),
        json!({"services":[]}),
        json!({"workspaces":[]}),
        json!({"workspace":null}),
    ] {
        assert!(c.prepare_selection(&a, None, &input).is_err(), "{input}");
    }
    assert!(
        c.patch_agent(
            "qa",
            false,
            "worker",
            json!({"default_selection":[{"ref":browser}]})
        )
        .is_err()
    );
    for old_binding in [
        json!({"grants":{"tools":["office.docs.read"]}}),
        json!({"grants":{"toolsets":["office.docs"]}}),
        json!({"tools":[{"tool":"office.docs.read"}]}),
        json!({"tools":[{"toolset":"office.docs"}]}),
    ] {
        assert!(c.patch_agent("qa", true, "worker", old_binding).is_err());
    }
    let new = c
        .prepare_selection(&a, None, &json!({"selection":allowed}))
        .unwrap();
    let forged = json!({"selection":[{"ref":docs,"actions":["invented"]}]});
    assert!(c.prepare_selection(&a, Some(&new), &forged).is_err());
    assert!(
        c.patch_agent(
            "qa",
            true,
            "worker",
            json!({"allowed_selection":forged["selection"]})
        )
        .is_err()
    );
    let old = c.freeze_selection(&a, &new).unwrap();
    let contains = |snapshot: &Value, name: &str| {
        let (dir, _) = c.run_tools("qa", false, "worker", snapshot).unwrap();
        array(&dir).any(|t| t["id"] == name)
    };
    assert!(contains(&old, "office.browser.read"));
    assert!(!contains(&old, "office.browser.write"));
    let next = c
        .patch_agent(
            "qa",
            true,
            "worker",
            json!({"allowed_selection":[{"ref":docs}]}),
        )
        .unwrap();
    assert!(!contains(&old, "office.browser.read"));
    assert!(contains(&old, "office.docs.write"));
    assert_eq!(
        c.prepare_selection(&next, Some(&new), &json!({})).unwrap(),
        new
    );
    assert!(c.prepare_selection(&next, None, &new).is_err());
    let updated = c
        .prepare_selection(&next, Some(&new), &json!({"selection":defaults}))
        .unwrap();
    assert!(!contains(&updated, "office.docs.read"));
    assert!(contains(&updated, "office.docs.write"));
}

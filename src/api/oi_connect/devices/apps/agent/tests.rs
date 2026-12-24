use super::*;

fn signed_plan() -> Value {
    json!(format!(
        "dev1.{}.{}.{}",
        "a".repeat(64),
        "b".repeat(64),
        "c".repeat(64)
    ))
}

#[test]
fn agent_requests_are_limited_to_the_enrolled_registry_and_signed_install() {
    let preview = json!({"source":"app/lab/editor", "version":"1.0.0", "sha256":"a".repeat(64),
        "instance":{"name":"notes"}, "publish":true});
    let install = json!({"plan_id":signed_plan()});
    let search = json!({"keyword":"", "limit":100, "cursor":"next"});
    for (action, args) in [
        ("search_packages", &search),
        ("plan_install", &preview),
        ("install_app", &install),
    ] {
        assert!(agent_route("desk", action, args).is_ok());
        assert!(agent_route("../desk", action, args).is_err());
        for k in [
            "host", "subject", "token", "registry", "service", "config", "inputs", "extra",
        ] {
            let mut bad = args.clone();
            bad[k] = json!("other");
            assert!(agent_route("desk", action, &bad).is_err());
        }
    }
    for action in [
        "get_host",
        "start_instance",
        "add_registry",
        "upgrade_app",
        "uninstall_app",
    ] {
        assert!(agent_route("desk", action, &preview).is_err());
    }
    for source in [
        "app/lab/..",
        "app/lab/x/y",
        "app/lab/c:\\tmp",
        "bundle/lab/x",
        "https://other.test/x",
    ] {
        let mut bad = preview.clone();
        bad["source"] = json!(source);
        assert!(agent_route("desk", "plan_install", &bad).is_err());
    }
    for (field, value) in [
        ("instance", json!({"name":"notes", "config":{"root":"/"}})),
        ("instance", json!({"name":"../notes"})),
        ("publish", json!(false)),
        ("version", json!("latest")),
        ("sha256", json!("short")),
    ] {
        let mut bad = preview.clone();
        bad[field] = value;
        assert!(agent_route("desk", "plan_install", &bad).is_err());
    }
    for id in [json!("a".repeat(64)), json!("dev1.invalid"), Value::Null] {
        assert!(agent_route("desk", "install_app", &json!({"plan_id":id})).is_err());
    }
}

#[test]
fn agent_inventory_cannot_supply_a_management_command_or_use_another_host() {
    let list = json!({"items":[
        {"host":"desk","channel":"desk","name":"Desk","online":true,"managed":true,
         "actions":["search_packages"],"enable_command":"private","settings":"private"},
        {"host":"down","channel":"down","online":false,"managed":true},
        {"host":"other","channel":"desk","online":true,"managed":true},
        {"host":"unmanaged","channel":"unmanaged","online":true,"managed":false}
    ]});
    let expected = json!({"items":[{"host":"desk","channel":"desk","name":"Desk","online":true,"managed":true}]});
    assert_eq!(managed_devices(&list, None), expected);
    assert_eq!(
        managed_devices(&list, Some(("desk", "search_packages"))),
        expected
    );
    for target in [("other", "search_packages"), ("desk", "install_app")] {
        assert_eq!(managed_devices(&list, Some(target)), json!({"items":[]}));
    }
}

#[test]
fn agent_receipts_pin_the_host_and_plan_without_exposing_private_settings() {
    let plan = signed_plan();
    let receipt = json!({"host":"desk","channel":"desk","plan_id":"a".repeat(64),"installed":true,
        "instances":[{"instance_id":"notes","device_service":true,"ready":true,
            "service":{"name":"editor-service","actions":["read"],"secret":"private"},
            "config":{"secret":"private"}}], "token":"private"});
    let body = json!({"plan_id":plan});
    let out =
        agent_result("desk", "install_app", &body, &receipt).unwrap_or_else(|e| panic!("{}", e.1));
    assert_eq!(out["plan_id"], plan);
    assert_eq!(out["instances"][0]["service"]["actions"], json!(["read"]));
    assert_eq!(out["instances"][0]["device_service"], true);
    assert!(!out.to_string().contains("private"));
    for (k, v) in [
        ("host", "other"),
        ("channel", "other"),
        ("plan_id", "other"),
    ] {
        let mut bad = receipt.clone();
        bad[k] = json!(v);
        assert!(agent_result("desk", "install_app", &body, &bad).is_err());
    }
}

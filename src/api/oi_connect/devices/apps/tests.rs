use super::*;

#[test]
fn publication_is_automatic_and_availability_requires_matching_grant() {
    let mut body =
        json!({"version":"1","sha256":"4".repeat(64),"source":"app/lab/editor","publish":true});
    assert!(route("POST", &["pc", "plan_install"], &body).is_err());
    body.as_object_mut().unwrap().remove("publish");
    body["instance"] = json!({"name":"editor"});
    assert!(route("POST", &["pc", "plan_install"], &body).is_ok());
    assert!(changing("upgrade_app", &body));
    assert!(!changing("upgrade_app", &json!({"dry_run":true})));
    let capabilities = json!([{"kind":"app","instance":"oi","channel":"pc","instance_ref":"doc","name":"editor","ready":true,"actions":["open"]}]);
    let item = json!({"exports":{"instance_ref":"doc","private":"no"},"ready":true,"instance_id":"editor"});
    assert!(visible_to_agent(&capabilities, "oi", "pc", &item));
    assert!(!visible_to_agent(&capabilities, "oi", "other", &item));
    assert!(!visible_to_agent(&capabilities, "different", "pc", &item));
    assert!(!visible_to_agent(&json!([]), "oi", "pc", &item));
    let projected = project_result(&item).unwrap_or_else(|e| panic!("{}", e.1));
    assert_eq!(projected["exports"], json!({"instance_ref":"doc"}));
}

#[test]
fn operator_only_routes_pin_release_and_connection() {
    let digest = "7".repeat(64);
    assert!(route("GET", &[], &json!({})).is_ok());
    for action in ["update_config", "add_registry", "exec", "plan/install"] {
        assert!(route("POST", &["device", action], &json!({})).is_err());
    }
    for channel in [".", "..", "?override", "x/y", "a\\b", "device#2"] {
        assert!(route("POST", &[channel, "list_apps"], &json!({})).is_err());
    }
    for input in [
        json!({"version":"1.0.0"}),
        json!({"version":"latest","sha256":digest}),
        json!({"version":"1.0.0","sha256":digest,"subject":"other"}),
    ] {
        assert!(route("POST", &["device", "upgrade_app"], &input).is_err());
    }
    assert!(
        route(
            "POST",
            &["device", "upgrade_app"],
            &json!({"name":"code-mode","version":"1.0.0","sha256":digest})
        )
        .is_ok()
    );
}

#[test]
fn command_pins_site_and_host_and_cannot_contain_device_supplied_code() {
    let name = "$(untrusted-name)";
    let v = json!({"items":[{"channel":"host-desk","host":"host-desk","platform":"windows","name":name,
       "actions":["install_app","add_registry"],"secret":"masked","enable_command":"untrusted"}]});
    let web = origin("https://example.test").unwrap();
    let list = device_list(&v, "ois-123", Some((&web, &"e".repeat(64))))
        .unwrap_or_else(|e| panic!("{}", e.1));
    let cmd = list["items"][0]["enable_command"].as_str().unwrap();
    assert!(cmd.contains("--expect-instance 'ois-123'") && cmd.contains("--expect-host $device"));
    assert!(cmd.find("Get-FileHash").unwrap() < cmd.find("Expand-Archive").unwrap());
    assert!(!cmd.contains("untrusted") && !cmd.contains("--non-interactive"));
    assert_eq!(list["items"][0]["actions"], json!(["install_app"]));
    assert_eq!(cmd.lines().count(), 1);
    assert!(!list.to_string().contains("masked"));
    assert!(device_list(&v, "ois-123", None).unwrap_or_else(|e|panic!("{}",e.1))["items"][0]["enable_command"].is_null());
}

#[test]
fn receipts_omit_host_private_data() {
    let s=project_result(&json!({"plan_id":"1", "instances":[{"name":"editor","config":{"api_key":"private"}}],
       "packages":[{"name":"editor","version":"2","source":"private","registry":{"publisher":"lab","endpoint":"private"}}],
       "authorization":"private"})).unwrap_or_else(|e|panic!("{}",e.1));
    assert_eq!(s["packages"][0]["registry"]["publisher"], "lab");
    assert_eq!(s["instances"][0]["name"], "editor");
    assert!(!s.to_string().contains("private"));
}

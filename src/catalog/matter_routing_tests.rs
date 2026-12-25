use super::*;

fn ctx(candidates: Value) -> Value {
    json!({"message":{"source":"chat","text":"done"},"candidates":candidates,"conflict":false,"incomplete":false})
}

#[test]
fn metrics_count_only_live_bindings_for_this_owner_site_and_revision() {
    let home = tempfile::tempdir().unwrap();
    let catalog = Catalog::open(home.path()).unwrap();
    let _db = crate::store::Store::open(home.path().join("state/loom.db")).unwrap();
    let db = catalog.db().unwrap();
    let a = json!({"owner":"u","id":"agent","revision":"v2"});
    for (subject, site, owner, principal) in [
        ("right", "site1", "u", "a:agent"),
        ("another", "site2", "u", "a:agent"),
        ("wrong", "site1", "owner", "a:agent"),
        ("other", "site1", "u", "a:other"),
    ] {
        db.execute("INSERT INTO chat_bindings(site,owner,principal,subject,policy,bound) VALUES(?,?,?,?,'{}',1)",[site,owner,principal,subject]).unwrap();
        for rev in ["v1", "v2"] {
            db.execute("INSERT INTO chat_receipts(subject,scope,message,audience,peer,anchor,mid,reason,eid,revision,reply_mid)
                    VALUES(?,'private',?,'aud','private','a','m','bound',?,?,'m')",
                    [subject,rev,&format!("{subject}-{rev}"),rev]).unwrap();
        }
    }
    db.execute(
        "INSERT INTO chat_rule_failures(subject,revision,errors) VALUES('right','v2',3)",
        [],
    )
    .unwrap();
    assert_eq!(
        chat_metrics(&db, "site1", &a).unwrap().unwrap(),
        json!({"decisions":{"bound":1},"consecutive_errors":3,"fallback_active":true})
    );
    db.execute("UPDATE chat_bindings SET bound=0 WHERE subject='right'", [])
        .unwrap();
    assert_eq!(chat_metrics(&db, "site1", &a).unwrap(), None);
}

#[test]
fn only_the_current_unique_match_can_be_automatically_selected() {
    let a = json!({});
    let first = json!({"slot":1,"expected_form":true});
    let second = json!({"slot":2,"exact_ref":true});
    let opaque = ctx(json!([{"slot":1}]));
    assert_eq!(matter_route(&a, &opaque).unwrap()["kind"], "receive");
    let mut unique = ctx(json!([{"slot":1},second]));
    assert_eq!(matter_route(&a, &unique).unwrap()["slot"], 2);
    let force = json!({"matter":{"routing":{"code":"return function() return {kind='continue', slot=1} end"}}});
    assert!(matter_route(&force, &unique).is_err());
    let spoof = json!({"matter":{"routing":{"code":"return function() return {kind='continue',slot=1,reason='bound'} end"}}});
    assert_eq!(matter_route(&spoof, &opaque).unwrap()["reason"], "custom");
    unique["incomplete"] = json!(true);
    assert_eq!(matter_route(&force, &unique).unwrap()["kind"], "receive");
    let two = ctx(json!([first, second]));
    assert_eq!(matter_route(&force, &two).unwrap()["kind"], "receive");
    let bad_order = ctx(json!([second, first]));
    assert!(matter_route(&force, &bad_order).is_err());
    let mut conflict = opaque;
    conflict["conflict"] = json!(true);
    assert_eq!(matter_route(&force, &conflict).unwrap()["kind"], "receive");
}

#[test]
fn capability_and_output_limits_are_enforced_by_the_host() {
    let input = ctx(json!([{"slot":1}]));
    for body in [
        "return {kind='continue',slot=0}",
        "return {kind='continue',slot=2}",
        "return {kind='continue',slot='1'}",
        "return {kind='receive',slot=1}",
        "return {kind='discard'}",
        "return {kind='receive',text='extra'}",
        "return {kind='continue',slot=1,reason=ctx.message}",
        "return {kind='receive',reason='not a valid reason code'}",
        "return {kind='receive',extra=ctx}",
        "return {kind='receive', [1]='x'}",
        "return math.random()",
        "while true do end",
        "error('do not log private messages')",
    ] {
        let agent =
            json!({"matter":{"routing":{"code":format!("return function(ctx) {body} end")}}});
        let err = matter_route(&agent, &input).unwrap_err();
        assert!(!err.contains("private messages"));
    }
    let safe = json!({"matter":{"routing":{"code":r#"return function()
        assert(not io and not os and not require and not load and not math.random and not _G)
        calls=(calls or 0)+1
        assert(calls==1)
        return {kind='receive'}
    end"#}}});
    for _ in 0..2 {
        assert_eq!(matter_route(&safe, &input).unwrap()["kind"], "receive");
    }
}

#[test]
fn live_main_binding_required_for_preview_publication_restore_and_history() {
    let home = tempfile::tempdir().unwrap();
    let c = Catalog::open(home.path()).unwrap();
    let db = crate::store::Store::open(home.path().join("state/loom.db")).unwrap();
    let a = c
        .create_agent(
            "owner",
            false,
            json!({
                "id":"observer","matter":{"main_id":"life"},
                "self_management":{"enabled":true,"fields":["matter.routing"]}
            }),
        )
        .unwrap();
    let m = db
        .bind_matter(
            "owner",
            "observer",
            &json!({"matter_id":"life","title":"Life","goal":"Reflect"}),
        )
        .unwrap();
    let main = json!({"owner":"owner","agent_id":"observer","matter_id":"life","session_id":m["session_id"],"agent_snapshot":a});
    let call = |run: &Value, name: &str, args: Value, key: &str| {
        c.self_call(
            run,
            &json!([]),
            &json!({"id":key,"tool_id":name,"arguments":args}),
        )
    };
    let view = call(
        &main,
        "self.get",
        json!({"fields":["matter.routing"]}),
        "get",
    )
    .unwrap();
    assert_eq!(view["matter"]["default_code"], DEFAULT);
    assert_eq!(view["writable_fields"], json!(["matter.routing"]));
    let patch = json!({"matter":{"routing":{"code":r#"return function(ctx)
        if ctx.message.source == "ci" then
            local build = tonumber(ctx.message.text:match("^build (%d+) failed$") or "")
            if build then
                for _, c in ipairs(ctx.candidates) do
                    if c.build == build then return {kind="continue",slot=c.slot} end
                end
            end
        end
        return {kind="receive"}
    end"#}}});
    let cases = json!([{"message":{"source":"ci","text":"build 42 failed"},"candidates":[{"slot":1,"build":42}]},
        {"message":{"source":"person","text":"build 42 failed"},"candidates":[{"slot":1,"build":42}]}]);
    let proposal = json!({"patch":patch,"routing_cases":cases});
    let save = json!({"patch":patch,"expected_revision":a["revision"]});
    for op in [
        json!({"matter_id":"other"}),
        json!({"session_id":"stale"}),
        json!({"context_branch":{"mode":"inspect"}}),
    ] {
        let mut other = main.clone();
        merge(&mut other, &op);
        assert!(call(&other, "context.preview", proposal.clone(), "preview").is_err());
        assert_eq!(
            call(&other, "self.get", json!({}), "get").unwrap()["writable_fields"],
            json!([])
        );
        assert!(call(&other, "self.update", save.clone(), "attempt").is_err());
    }
    let preview = call(&main, "context.preview", proposal, "preview").unwrap();
    assert_eq!(preview["routing"][0]["current"]["kind"], "receive");
    assert_eq!(preview["routing"][0]["draft"]["slot"], 1);
    assert_eq!(preview["routing"][1]["draft"]["kind"], "receive");
    assert_eq!(a, c.get_agent("owner", false, "observer").unwrap());
    for invalid in [
        json!({"matter":{"main_id":"other","routing":null}}),
        json!({"matter.routing":{"code":"invalid"}}),
        json!({"matter":{"routing":{"code":"return function() return {kind='start'} end"}}}),
        json!({"matter":{"routing":{"code":"bad lua"}}}),
    ] {
        assert!(
            call(
                &main,
                "self.update",
                json!({"patch":invalid,"expected_revision":a["revision"]}),
                "bad"
            )
            .is_err()
        );
    }
    let saved = call(&main, "self.update", save.clone(), "publish").unwrap();
    assert_eq!(saved["effective"]["matter.routing"], "next_admission");
    assert!(call(&main, "self.update", save, "stale").is_err());
    let current = c.get_agent("owner", false, "observer").unwrap();
    assert_eq!(matter_route(&current, &cases[0]).unwrap()["slot"], 1);
    let history = call(&main, "self.history", json!({}), "history").unwrap();
    assert_eq!(history["items"][0]["matter_id"], "life");
    let restore = json!({"revision":a["revision"],"expected_revision":saved["revision"]});
    call(&main, "self.restore", restore, "restore").unwrap();
    let original = c.get_agent("owner", false, "observer").unwrap();
    assert_eq!(original["matter"]["main_id"], "life");
    assert_eq!(
        matter_route(&original, &cases[0]).unwrap()["kind"],
        "receive"
    );
    c.patch_agent(
        "owner",
        false,
        "observer",
        json!({"matter":{"main_id":"new"}}),
    )
    .unwrap();
    assert_eq!(
        call(&main, "self.get", json!({}), "get").unwrap()["writable_fields"],
        json!([])
    );
}

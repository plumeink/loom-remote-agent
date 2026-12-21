//! A host owns the contents and audience. RA only guards a monotonic,
//! event-local revision, never a cache keyed by agent, owner or Session.
use serde_json::{Value, json};

pub(crate) fn revision(status: &Value) -> Option<u64> {
    let view = &status["data"]["current_cognition"];
    view["items"].as_array()?;
    view["revision"].as_u64()
}

fn clear(status: &mut Value) {
    if let Some(data) = status["data"].as_object_mut() {
        data.remove("current_cognition");
    }
}

/// Never supply a malformed view to a hook, compaction or the model.
/// Authoritative input remains unchanged in the Event store.
pub(crate) fn prepare(status: &mut Value) {
    if revision(status).is_none() {
        clear(status);
    }
}

/// Run this inside the same transaction as the business receipt. Several
/// siblings may have been dispatched with the same (older) Work snapshot.
/// Omission is withdrawal; a later equal-revision reply cannot resurrect it.
pub(crate) fn replace(run: &mut Value, mut update: Value) {
    let previous = &run["current_host_context"];
    let event = &update["event_id"];
    let (old, floor) = if previous["event_id"] == *event {
        (
            &previous["context"],
            previous["cognition_revision"].as_u64(),
        )
    } else {
        let Some(input) = run["inputs"]
            .as_array()
            .and_then(|inputs| inputs.iter().rev().find(|e| e["id"] == *event))
        else {
            return;
        };
        let status = &input["host_context"];
        (status, revision(status))
    };
    let next = &mut update["context"];
    let incoming = revision(next);
    if incoming.is_none()
        || incoming < floor
        || (incoming == floor
            && next["data"]["current_cognition"] != old["data"]["current_cognition"])
    {
        // Do not compose independently authorized snapshots or silently fall
        // back to an older observation. A valid successor can restore visibility.
        clear(next);
    }
    if let Some(version) = incoming.max(floor) {
        update["cognition_revision"] = json!(version);
    }
    run["current_host_context"] = update;
}

#[cfg(test)]
mod tests {
    use super::*;

    fn view(revision: u64, item: &str) -> Value {
        json!({"revision": revision, "items": [item]})
    }

    #[test]
    fn revision_is_local_to_one_authorized_event_and_does_not_move_back() {
        let mut run = json!({"inputs":[
            {"id":"first","host_context":{"data":{"current_cognition":view(4,"first")}}},
            {"id":"next","host_context":{"data":{"current_cognition":view(0,"other")}}}
        ]});
        let update = |run: &mut Value, event: &str, candidate: Value| {
            replace(
                run,
                json!({"event_id":event,"context":{
                "data":{"current_cognition":candidate,"other":"preserved"}}}),
            );
            let data = &run["current_host_context"]["context"]["data"];
            assert_eq!(data["other"], "preserved");
            data["current_cognition"].clone()
        };
        assert_eq!(
            update(&mut run, "first", view(4, "first")),
            view(4, "first")
        );
        for v in [
            view(3, "late"),
            view(4, "first"),
            json!({"revision":9,"items":{}}),
        ] {
            assert!(update(&mut run, "first", v).is_null());
        }
        assert_eq!(update(&mut run, "first", view(5, "new")), view(5, "new"));
        assert!(update(&mut run, "first", view(5, "different")).is_null());
        assert_eq!(update(&mut run, "next", view(0, "other")), view(0, "other"));
    }

    #[test]
    fn withdrawn_or_revoked_status_requires_a_new_revision() {
        let mut run = json!({"inputs":[{"id":"a","host_context":{
            "data":{"current_cognition":view(6,"private")}
        }}]});
        replace(&mut run, json!({"event_id":"a","context":{"data":{}}}));
        let refresh = |rev| {
            json!({"event_id":"a","context":{"data":{
                "current_cognition":view(rev,"private")
            }}})
        };
        replace(&mut run, refresh(6));
        assert_eq!(run["current_host_context"]["context"]["data"], json!({}));
        replace(&mut run, refresh(7));
        assert_eq!(revision(&run["current_host_context"]["context"]), Some(7));
        run["current_host_context"]["context"] = Value::Null;
        replace(&mut run, refresh(7));
        assert_eq!(run["current_host_context"]["context"]["data"], json!({}));
        let withdrawn = json!({"revision":8,"items":[]});
        replace(
            &mut run,
            json!({"event_id":"a","context":{
                "data":{"current_cognition":withdrawn}
            }}),
        );
        assert_eq!(revision(&run["current_host_context"]["context"]), Some(8));
    }
}

use super::*;

// Speculative summaries have their own short lease. A completed Run releases
// its worker immediately; the only record the detached task can settle is its
// own compaction_call. No Run is scheduled on success, cancellation or expiry.
impl Store {
    pub(crate) fn begin_background_compaction(
        &self,
        work: &Work,
        source: &str,
        mut request: Value,
    ) -> Result<Option<Value>> {
        self.tx(|c| {
            let owner = field(&work.run, "owner")?;
            let sid = field(&work.run, "session_id")?;
            let rid = field(&work.run, "id")?;
            let now = now(c)?;
            // Store::tx serializes admission across all workers of this store,
            // including RA replicas sharing one PostgreSQL namespace.
            let last: Option<String> = c
                .query_row(
                    "SELECT doc FROM objects WHERE owner=? AND kind='compaction_call'
                     AND doc->>'mode'='background' AND json_extract(doc,'$.session_id')=?
                     ORDER BY seq DESC LIMIT 1",
                    params![owner, sid],
                    |r| r.get(0),
                )
                .optional()?;
            if let Some(raw) = last {
                let mut prior: Value = serde_json::from_str(&raw)?;
                match prior["status"].as_str() {
                    Some("pending") => {
                        if prior["expires_at"].as_i64().unwrap_or_default() > now {
                            return Ok(None);
                        }
                        prior["status"] = json!("failed");
                        prior["error"] = json!("background compaction lease expired");
                        save(c, "compaction_call", &prior)?;
                    }
                    Some("completed")
                        if [
                            "model",
                            "provider_model",
                            "input_hash",
                            "compaction_revision",
                            "range",
                        ]
                        .iter()
                        .all(|&k| prior[k] == request[k]) =>
                    {
                        return Ok(None);
                    }
                    Some("failed")
                        if now - prior["created_at"].as_i64().unwrap_or_default() < 60 =>
                    {
                        return Ok(None);
                    }
                    _ => {}
                }
            }
            let valid: bool = c.query_row(
                "SELECT EXISTS(SELECT 1 FROM workq WHERE run_id=? AND token=?
                 AND ready=1 AND expires>unixepoch())",
                params![rid, work.token],
                |r| r.get(0),
            )?;
            if !valid {
                return Ok(None);
            }
            request["run_id"] = json!(rid);
            request["session_id"] = json!(sid);
            request["step"] = work.run["step"].clone();
            request["mode"] = json!("background");
            request["call_key"] = json!(format!("background:{source}"));
            request["source_model_call_id"] = json!(source);
            request["status"] = json!("pending");
            request["provider_attempts"] = json!(1);
            // Outlive the 90s HTTP timeout. A lost process cannot hold the
            // Session slot forever or publish after another worker takes it.
            request["expires_at"] = json!(now + 120);
            create(
                c,
                owner,
                "compaction_call",
                &id("compaction_call"),
                Some(rid),
                request,
            )
            .map(Some)
        })
    }

    pub(crate) fn settle_background_compaction(
        &self,
        claim: &Value,
        mut patch: Value,
    ) -> Result<()> {
        self.tx(|c| {
            let owner = field(claim, "owner")?;
            let mut call = load(c, owner, "compaction_call", field(claim, "id")?)?;
            if call["mode"] != "background" || call["status"] != "pending" {
                return Err(StoreError::StaleLease);
            }
            let state: String = c.query_row(
                "SELECT doc->>'status' FROM objects WHERE kind='run' AND owner=? AND id=?",
                params![owner, field(&call, "run_id")?],
                |r| r.get(0),
            )?;
            if matches!(state.as_str(), "cancelled" | "failed")
                || call["expires_at"].as_i64().unwrap_or_default() <= now(c)?
            {
                patch["status"] = json!("cancelled");
                patch.as_object_mut().unwrap().remove("summary");
            }
            for key in [
                "status",
                "summary",
                "error",
                "finish_reason",
                "usage",
                "timing",
                "ctx_snapshot",
            ] {
                if let Some(v) = patch.get(key) {
                    call[key] = v.clone();
                }
            }
            save(c, "compaction_call", &call)
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn expired_and_cancelled_attempts_cannot_publish_or_wake_a_run() {
        let db = Store::open(":memory:").unwrap();
        let (sid, rid, work) = crate::store::tests::setup(&db);
        let claim = || {
            db.begin_background_compaction(
                &work,
                "inference",
                json!({"model":"fixture","provider_model":"p","input_hash":"sample"}),
            )
            .unwrap()
        };
        let old = claim().unwrap();
        assert!(claim().is_none());
        db.tx(|c| {
            let mut expired = old.clone();
            expired["expires_at"] = json!(0);
            save(c, "compaction_call", &expired)
        })
        .unwrap();
        let new = claim().unwrap();
        let receipt = json!({"status":"completed","summary":"stale","usage":{"total_tokens":4}});
        assert!(matches!(
            db.settle_background_compaction(&old, receipt.clone()),
            Err(StoreError::StaleLease)
        ));
        db.finish(&work, "cancelled", json!({})).unwrap();
        db.settle_background_compaction(&new, receipt).unwrap();
        let last = db
            .get("u", "compaction_call", new["id"].as_str().unwrap())
            .unwrap();
        assert_eq!(last["status"], "cancelled");
        assert_eq!(last["usage"]["total_tokens"], 4);
        assert!(last.get("summary").is_none());
        assert!(
            db.session_compactions("u", &sid, "fixture", "p", &rid, "next")
                .unwrap()
                .is_empty()
        );
        assert!(db.claim("other", 10).unwrap().is_none());
    }
}

use super::*;
use crate::chat::{Binding, Progress};

fn parse(row: (String, String, String, String, i64)) -> Result<Binding> {
    Ok(Binding {
        owner: row.0,
        principal: row.1,
        subject: row.2,
        policy: serde_json::from_str(&row.3)?,
        bound: row.4 != 0,
    })
}
fn binding(c: &Connection, site: &str, owner: &str, p: &str) -> Result<Option<Binding>> {
    c.query_row(
        "SELECT owner,principal,subject,policy,bound FROM chat_bindings
         WHERE site=? AND owner=? AND principal=?",
        params![site, owner, p],
        |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?)),
    )
    .optional()?
    .map(parse)
    .transpose()
}
fn progress(c: &Connection, subject: &str, scope: &str) -> Result<Progress> {
    let doc: Option<String> = c
        .query_row(
            "SELECT state FROM chat_routes WHERE subject=? AND scope=?",
            params![subject, scope],
            |r| r.get(0),
        )
        .optional()?;
    Ok(match doc {
        None => Progress::default(),
        Some(v) => serde_json::from_str(&v)?,
    })
}
impl Store {
    pub(crate) fn chat_lease(&self, site: &str, worker: &str) -> Result<bool> {
        self.tx(|c| {
            let t = chrono::Utc::now().timestamp_millis();
            Ok(c.execute(
                "INSERT INTO chat_reader(site,worker,expires) VALUES(?,?,?)
                 ON CONFLICT(site) DO UPDATE SET worker=excluded.worker,expires=excluded.expires
                 WHERE chat_reader.worker=? OR chat_reader.expires<?",
                params![site, worker, t + 15000, worker, t],
            )? == 1)
        })
    }
    pub(crate) fn chat_binding(&self, site: &str, owner: &str, principal: &str) -> Result<Binding> {
        if let Some(b) = self.read(|c| binding(c, site, owner, principal))? {
            return Ok(b);
        }
        self.tx(|c| {
            let subject = id(if principal.starts_with("a:") { "agent" } else { "user" });
            let defaults = json!({"default":"default","scopes":{},"self_manage":false});
            c.execute(
                "INSERT OR IGNORE INTO chat_bindings(site,owner,principal,subject,policy) VALUES(?,?,?,?,?)",
                params![site,owner,principal,subject,defaults.to_string()],
            )?;
            binding(c,site,owner,principal)?.ok_or(StoreError::NotFound)
        })
    }
    pub(crate) fn chat_list(&self, site: &str) -> Result<Vec<Binding>> {
        self.read(|c| {
            let stmt = c.prepare(
                "SELECT owner,principal,subject,policy,bound FROM chat_bindings WHERE site=?",
            )?;
            let rows = stmt.query_map([site], |r| {
                Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?))
            })?;
            rows.map(|r| parse(r?)).collect()
        })
    }
    pub(crate) fn chat_bound(&self, b: &Binding, enabled: bool) -> Result<()> {
        self.tx(|c| {
            c.execute(
                "UPDATE chat_bindings SET bound=? WHERE subject=?",
                params![if enabled { 1i64 } else { 0 }, b.subject],
            )?;
            Ok(())
        })
    }
    pub(crate) fn chat_policy(&self, b: &Binding, next: &Value) -> Result<()> {
        self.tx(|c| {
            if c.execute(
                "UPDATE chat_bindings SET policy=? WHERE subject=? AND policy=?",
                params![next.to_string(), b.subject, b.policy.to_string()],
            )? != 1
            {
                return Err(StoreError::Conflict("Chat policy changed".into()));
            }
            Ok(())
        })
    }
    pub(crate) fn chat_progress(&self, b: &Binding, scope: &str) -> Result<Progress> {
        self.read(|c| progress(c, &b.subject, scope))
    }
    // Re-check both the routing policy and cursor in the same transaction as admission.
    // A crashed subscriber can replay a whole page without re-opening an accepted Run.
    pub(crate) fn chat_admit(
        &self,
        b: &Binding,
        scope: &str,
        prior: &Progress,
        next: &mut Progress,
        event: Option<Value>,
        rounds: Option<u64>,
    ) -> Result<bool> {
        self.tx(|c| {
            if progress(c, &b.subject, scope)? != *prior {
                return Ok(false);
            }
            let authorized = c
                .query_row(
                    "SELECT 1 FROM chat_bindings WHERE subject=? AND bound=1 AND policy=?",
                    params![b.subject, b.policy.to_string()],
                    |_| Ok(true),
                )
                .optional()?
                .is_some();
            if !authorized {
                return Ok(false);
            }
            if let Some(event) = event {
                let key =
                    json!(["chat", &b.subject, scope, field(&event, "message_id")?]).to_string();
                let event = create_event(c, &b.owner, event)?;
                // Target the private Session even on the first message. An
                // Agent-only target would also appear in events.search from
                // unrelated work Sessions belonging to that same Agent.
                let agent = b.agent().ok_or(StoreError::NotFound)?;
                let sid = match &prior.session {
                    Some(sid) => sid.clone(),
                    None => {
                        let draft =
                            delivery::session_draft(self.catalog.as_ref(), &b.owner, agent)?;
                        let mut session = create_session_in(c, &b.owner, draft)?;
                        session["chat_route"] = json!(true);
                        save(c, "session", &session)?;
                        field(&session, "id")?.to_owned()
                    }
                };
                let target = json!({"agent_id":agent,"session_id":sid});
                let result = self.deliver_to_session(c, &event, target, &key, rounds)?;
                next.session = Some(field(&result, "session_id")?.to_string());
                next.delivery = Some(field(&result, "id")?.to_string());
            }
            c.execute(
                "INSERT INTO chat_routes(subject,scope,state) VALUES(?,?,?)
                 ON CONFLICT(subject,scope) DO UPDATE SET state=excluded.state",
                params![b.subject, scope, serde_json::to_string(next)?],
            )?;
            Ok(true)
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_route_accepts_once_and_reuses_the_running_session() -> Result<()> {
        let db = Store::open(":memory:")?;
        super::super::tests::setup(&db);
        let b = db.chat_binding("home", "u", "a:reader")?;
        db.chat_bound(&b, true)?;
        let first = Progress::default();
        let mut next = first.clone();
        next.seen = 1;
        let message =
            |id| Some(json!({"type":"chat.message_received","message_id":id,"content":"hello"}));
        assert!(db.chat_admit(&b, "room", &first, &mut next, message("m1"), None)?);
        let private = next.session.as_deref().unwrap();
        let receipt = db.get("u", "delivery", next.delivery.as_deref().unwrap())?;
        assert_eq!(receipt["target"]["session_id"], private);
        assert_eq!(db.get("u", "session", private)?["chat_route"], true);
        let sessions = db.sessions_with_previews("u", Some("reader"))?;
        let rows = sessions.as_array().unwrap();
        assert_eq!(rows.len(), 2);
        assert!(rows[0].get("chat_route").is_none());
        assert_eq!(rows[1]["chat_route"], true);
        assert!(rows[1].get("first_user_preview").is_none());
        assert!(db.create_session("u", json!({"chat_route":true})).is_err());
        let mut retry = first.clone();
        assert!(!db.chat_admit(&b, "room", &first, &mut retry, message("m1"), None)?);
        let mut following = next.clone();
        following.seen = 2;
        assert!(db.chat_admit(&b, "room", &next, &mut following, message("m2"), None)?);
        assert_eq!(next.session, following.session);
        assert_ne!(next.delivery, following.delivery);
        let receipt = db.get("u", "delivery", following.delivery.as_ref().unwrap())?;
        assert_eq!(receipt["action"], "add_input");
        assert!(db.chat_admit(&b, "other", &first, &mut retry, message("m3"), None)?);
        assert_ne!(retry.session, following.session);
        Ok(())
    }

    #[test]
    fn binding_lease_policy_and_revocation_fence_stale_pages() -> Result<()> {
        let db = Store::open(":memory:")?;
        let b = db.chat_binding("home", "u", "a:reader")?;
        assert_eq!(b.subject, db.chat_binding("home", "u", "a:reader")?.subject);
        assert_ne!(b.subject, db.chat_binding("home", "v", "a:reader")?.subject);
        assert_ne!(b.subject, db.chat_binding("home", "u", "u:reader")?.subject);
        assert!(db.chat_lease("home", "one")?);
        assert!(!db.chat_lease("home", "two")?);
        assert!(db.chat_lease("home", "one")?);
        db.chat_bound(&b, true)?;
        let mut updated = b.policy.clone();
        updated["default"] = json!("paused");
        db.chat_policy(&b, &updated)?;
        assert!(db.chat_policy(&b, &b.policy).is_err());
        let admit = |binding| {
            db.chat_admit(
                binding,
                "room",
                &Progress::default(),
                &mut Progress::default(),
                None,
                None,
            )
        };
        assert!(!admit(&b)?);
        let current = db.chat_binding("home", "u", "a:reader")?;
        db.chat_bound(&current, false)?;
        assert!(!admit(&current)?);
        Ok(())
    }
}

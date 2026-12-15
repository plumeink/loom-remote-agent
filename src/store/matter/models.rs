//! A Matter overrides one ordered list. It never expands its fallback path to
//! the Agent or deployment list when the override stops being available.
use super::*;

impl Store {
    pub(crate) fn matter_model_status(
        &self,
        owner: &str,
        agent: &str,
        sid: &str,
    ) -> Result<Option<Value>> {
        self.read(|c|{
            let Some(m)=current(c,owner,sid)? else {return Ok(None)};
            if m["agent_id"]!=agent {return Err(StoreError::NotFound)}
            let (live,_)=prompt::agent_for_run(c,owner,agent,None)?;
            let routes=self.catalog.as_ref().map(|cat|cat.matter_routes(&live)).unwrap_or_default();
            Ok(Some(json!({"matter_id":m["matter_id"],"revision":m["revision"],"model_override":m["model_override"],"selectable_routes":routes})))
        })
    }
    pub(super) fn authorize_model(
        &self,
        c: &Connection,
        owner: &str,
        agent: &str,
        request: &Value,
    ) -> Result<Value> {
        let primary = text(request, "model", 256)?;
        let fallbacks = request.get("fallbacks").cloned().unwrap_or(json!([]));
        let mut seen = std::collections::BTreeSet::new();
        let catalog = self
            .catalog
            .as_ref()
            .ok_or_else(|| invalid("model_unavailable"))?;
        let (live, _) = prompt::agent_for_run(c, owner, agent, None)?;
        let other = fallbacks
            .as_array()
            .ok_or_else(|| invalid("expected a list of fallback models"))?;
        for route in std::iter::once(Some(primary)).chain(other.iter().map(Value::as_str)) {
            let route = route.ok_or_else(|| invalid("expected a route ID"))?;
            if !seen.insert(route) {
                return Err(invalid("duplicate Matter route"));
            }
            if !catalog.matter_model_allowed(&live, route) {
                return Err(invalid(
                    "model_unavailable: route not configured or not granted",
                ));
            }
        }
        Ok(json!({"model":primary,"fallbacks":fallbacks}))
    }

    pub fn set_matter_model(
        &self,
        owner: &str,
        agent: &str,
        mid: &str,
        request: &Value,
    ) -> Result<Value> {
        self.tx(|c| self.set_model_in(c, owner, agent, mid, request))
    }

    pub(super) fn set_model_in(
        &self,
        c: &Connection,
        owner: &str,
        agent: &str,
        mid: &str,
        request: &Value,
    ) -> Result<Value> {
        keys(request, &["expected_revision", "model", "fallbacks"])?;
        let revision = request["expected_revision"]
            .as_i64()
            .filter(|n| *n > 0 && *n < i64::MAX)
            .ok_or_else(|| invalid("expected_revision must be positive"))?;
        let mut m = lookup(c, owner, agent, mid)?;
        let op = format!("matter.model:{agent}:{mid}");
        let key = revision.to_string();
        if let Some(saved) = replay(c, owner, &op, Some(&key), request)? {
            return Ok(serde_json::from_str(&saved)?);
        }
        if m["revision"] != revision {
            return Err(conflict("Matter revision has changed"));
        }
        let choice = if request.get("model") == Some(&Value::Null) {
            if request.get("fallbacks").is_some_and(|v| v != &json!([])) {
                return Err(invalid(
                    "cannot set fallbacks when clearing a Matter override",
                ));
            }
            Value::Null
        } else {
            self.authorize_model(c, owner, agent, request)?
        };
        m["model_override"] = choice.clone();
        m["revision"] = json!(revision + 1);
        c.execute(
            "UPDATE matters SET doc=? WHERE owner=? AND agent=? AND mid=?",
            params![m.to_string(), owner, agent, mid],
        )?;
        let receipt = json!({"matter_id":mid,"revision":revision+1,"model_override":choice,"effective":"next_run"});
        remember(c, owner, &op, Some(&key), request, &receipt.to_string())?;
        Ok(receipt)
    }
}

pub(super) fn available(
    catalog: Option<&crate::catalog::Catalog>,
    agent: &Value,
    m: &Value,
) -> bool {
    let choice = &m["model_override"];
    choice.is_null()
        || catalog.is_some_and(|catalog| {
            std::iter::once(&choice["model"])
                .chain(choice["fallbacks"].as_array().into_iter().flatten())
                .any(|v| {
                    v.as_str()
                        .is_some_and(|name| catalog.matter_model_allowed(agent, name))
                })
        })
}

pub(in crate::store) fn select_model(
    catalog: Option<&crate::catalog::Catalog>,
    c: &Connection,
    owner: &str,
    sid: &str,
    snapshot: &mut Value,
) -> Result<()> {
    snapshot["_matter"] = Value::Null;
    if let Some(m) = current(c, owner, sid)? {
        if !available(catalog, snapshot, &m) {
            return Err(conflict(
                "model_unavailable: no permitted route for this Matter",
            ));
        }
        let choice = &m["model_override"];
        snapshot["_matter"] =
            json!({"matter_id":m["matter_id"],"revision":m["revision"],"model_override":choice});
        if !choice.is_null() {
            snapshot["model"] = json!({"default":choice["model"],"fallbacks":choice["fallbacks"]});
        }
    }
    Ok(())
}

//! An Agent's editable view is always derived from the authenticated Run.
//! Only the owner can grant fields. Bindings are selections within live grants.
use super::*;
use loom_core::db::{Connection, OptionalExtension, TransactionBehavior, params};

const DEFAULTS: &[&str] = &[
    "description",
    "instructions.self",
    "tools",
    "default_services",
    "default_workspaces",
    "extensions",
];
const EXTRA: &[&str] = &["name", "avatar", "model", "inference"];

pub(super) fn descriptor(name: &str) -> Value {
    let patch = json!({"type":"object","minProperties":1,"description":"Only writable fields returned by self.get. Use {instructions:{self:...}} to change your working instructions."});
    let revision = json!({"type":"string","minLength":1});
    let cursor = json!({"type":"string"});
    let (description, properties, required) = match name {
        "self.get" => (
            "For configuration questions or changes, read your saved settings, revision and writable fields.",
            json!({"fields":{"type":"array","items":{"type":"string"}}}),
            json!([]),
        ),
        "self.capabilities" => (
            "Check grants and active selections for tools, toolsets, workspaces, services or models when diagnosing access or configuring the agent.",
            json!({"kind":{"enum":["tool","toolset","workspace","service","model"]},"query":{"type":"string"},"cursor":cursor}),
            json!([]),
        ),
        "self.history" => (
            "Look up previous configuration changes and revision IDs for this agent.",
            json!({"cursor":cursor,"limit":{"type":"integer","minimum":1,"maximum":100}}),
            json!([]),
        ),
        "self.update" => (
            "Change only your own permitted settings. Read self.get first. On conflict reload before merging.",
            json!({"patch":patch,"expected_revision":revision,"reason":{"type":"string","maxLength":512}}),
            json!(["patch", "expected_revision"]),
        ),
        "self.restore" => (
            "Restore your writable fields from a prior revision under current permissions.",
            json!({"revision":revision,"expected_revision":revision}),
            json!(["revision", "expected_revision"]),
        ),
        "context.preview" => (
            "Inspect the assembled context and tools for debugging or preview a self.update patch. Changes nothing and calls no model.",
            json!({"patch":patch}),
            json!([]),
        ),
        _ => unreachable!(),
    };
    json!({"id":name,"description":description,"input_schema":{"type":"object","properties":properties,"required":required,"additionalProperties":false},"direct":true,"source":"builtin","requires_approval":false,"revision":"2"})
}

// system_prompt is the effective text assembled from the two instruction sources.
pub(super) fn normalized(mut a: Value) -> R<Value> {
    if !a.is_object() {
        return Err("invalid: expected Agent".into());
    }
    if a.get("instructions").is_none() {
        let owner = a["system_prompt"].as_str();
        a["instructions"] = json!({"owner":owner,"self":""});
    }
    let ins = &a["instructions"];
    if !ins.as_object().is_some_and(|m| {
        m.iter().all(|(k, v)| match k.as_str() {
            "owner" => v.is_string() || v.is_null(),
            "self" => v.is_string(),
            _ => false,
        })
    }) {
        return Err("invalid: instructions must contain owner or self strings".into());
    }
    if ins.get("self").is_none() {
        a["instructions"]["self"] = json!("");
    }
    if a["instructions"].get("owner").is_none() {
        a["instructions"]["owner"] = Value::Null;
    }
    let ins = &a["instructions"];
    let owner = ins["owner"]
        .as_str()
        .unwrap_or(crate::store::DEFAULT_SYSTEM_PROMPT);
    let own = ins["self"].as_str().unwrap_or("");
    a["system_prompt"] = json!(if own.is_empty() {
        owner.to_string()
    } else if owner.is_empty() {
        own.to_owned()
    } else {
        format!("{owner}\n\n{own}")
    });
    if a.get("self_management").is_none() {
        a["self_management"] = json!({"enabled":false,"fields":[]});
    }
    let p = &a["self_management"];
    if !p["enabled"].is_boolean()
        || p.as_object().is_none_or(|m| {
            m.keys()
                .any(|k| !matches!(k.as_str(), "enabled" | "fields"))
        })
        || p.get("fields").is_some_and(|v| {
            v.as_array().is_none_or(|fields| {
                fields.iter().any(|v| {
                    v.as_str()
                        .is_none_or(|f| !DEFAULTS.contains(&f) && !EXTRA.contains(&f))
                })
            })
        })
    {
        return Err("invalid: self_management fields".into());
    }
    if let Some(inference) = a.get("inference") {
        for (key, v) in inference.as_object().ok_or("invalid: inference")? {
            let valid = match key.as_str() {
                "temperature" => v.as_f64().is_some_and(|n| (0.0..=2.0).contains(&n)),
                "top_p" => v.as_f64().is_some_and(|n| n > 0.0 && n <= 1.0),
                "max_tokens" => v.as_u64().is_some_and(|n| n > 0 && n <= i32::MAX as u64),
                _ => false,
            };
            if !valid {
                return Err("invalid: inference parameter".into());
            }
        }
    }
    Ok(a)
}

pub(super) fn owner_patch(a: &mut Value, p: &mut Value) -> R<()> {
    if let Some(part) = p.get("instructions") {
        if !part.is_object() {
            return Err("invalid: instructions".into());
        }
        let mut old = normalized(a.clone())?["instructions"].clone();
        merge(&mut old, part);
        p["instructions"] = old;
    } else if let Some(prompt) = p.get("system_prompt") {
        if !prompt.is_string() && !prompt.is_null() {
            return Err("invalid: system_prompt".into());
        }
        if a["system_prompt"] != *prompt || prompt.is_null() {
            let mut old = normalized(a.clone())?["instructions"].clone();
            old["owner"] = prompt.clone();
            p["instructions"] = old;
        }
    }
    Ok(())
}
pub(super) fn self_fields(a: &Value) -> Vec<&str> {
    if a["self_management"]["enabled"] != true {
        return vec![];
    }
    if let Some(fields) = a["self_management"]["fields"].as_array() {
        return fields.iter().filter_map(Value::as_str).collect();
    }
    DEFAULTS.to_vec()
}

pub(super) fn record_edit(
    tx: &Connection,
    agent: &Value,
    previous: Option<&str>,
    mut audit: Value,
) -> R<()> {
    let key = string(agent, "id")?;
    let rev = string(agent, "revision")?;
    if previous == Some(rev) {
        return Ok(());
    }
    if audit.is_null() {
        audit = json!({"source":"catalog"});
    }
    if let Some(old) = previous {
        tx.execute(
            "INSERT INTO agent_edits(agent,rev,details) VALUES(?,?,?) ON CONFLICT DO NOTHING",
            params![
                key,
                old,
                json!({"revision":old,"source":"prior"}).to_string()
            ],
        )
        .map_err(err)?;
    }
    audit["previous_revision"] = json!(previous);
    audit["revision"] = json!(rev);
    audit["at"] = json!(chrono::Utc::now().to_rfc3339());
    tx.execute(
        "INSERT INTO agent_edits(agent,rev,details) VALUES(?,?,?) ON CONFLICT DO NOTHING",
        params![key, rev, audit.to_string()],
    )
    .map_err(err)?;
    if previous.is_some() {
        crate::store::emit(tx,string(agent,"owner")?,"agent.revision_applied",json!({"agent_id":key,"revision":rev,"previous_revision":previous,"source_kind":audit["source"]})).map_err(err)?;
    }
    Ok(())
}

pub(super) fn page(mut items: Vec<Value>, args: &Value) -> R<Value> {
    let start = match args.get("cursor") {
        None => 0,
        Some(v) => v
            .as_str()
            .and_then(|s| s.parse::<usize>().ok())
            .ok_or("invalid: cursor")?,
    };
    let limit = args["limit"].as_u64().unwrap_or(30).clamp(1, 100) as usize;
    let query = args["query"].as_str().unwrap_or("").to_lowercase();
    if !query.is_empty() {
        items.retain(|x| x.to_string().to_lowercase().contains(&query));
    }
    let more = items.len() > start.saturating_add(limit);
    let page = items
        .into_iter()
        .skip(start)
        .take(limit)
        .collect::<Vec<_>>();
    Ok(json!({"items":page,"next_cursor":more.then(||(start+limit).to_string())}))
}

pub(super) fn history(c: &Connection, key: &str, args: &Value) -> R<Value> {
    let limit = args["limit"].as_u64().unwrap_or(30).clamp(1, 100) as i64;
    let cursor = match args.get("cursor") {
        None => i64::MAX,
        Some(v) => v
            .as_str()
            .and_then(|s| s.parse::<i64>().ok())
            .ok_or("invalid: cursor")?,
    };
    let st = c
        .prepare(
            "SELECT seq,details FROM agent_edits WHERE agent=? AND seq<? ORDER BY seq DESC LIMIT ?",
        )
        .map_err(err)?;
    let rows = st
        .query_map(params![key, cursor, limit + 1], |r| {
            Ok((r.get::<_, i64>(0)?, r.get::<_, String>(1)?))
        })
        .map_err(err)?;
    let mut out: Vec<Value> = vec![];
    let mut last = 0;
    for row in rows {
        let (seq, doc) = row.map_err(err)?;
        if out.len() == limit as usize {
            return Ok(json!({"items":out,"next_cursor":last.to_string()}));
        }
        last = seq;
        out.push(serde_json::from_str(&doc).map_err(err)?);
    }
    Ok(json!({"items":out,"next_cursor":null}))
}

pub(super) fn project(mut raw: Value, fields: &Value) -> Value {
    let allowed = [
        "id",
        "revision",
        "name",
        "description",
        "instructions",
        "tools",
        "default_services",
        "default_workspaces",
        "model",
        "inference",
        "avatar",
        "extensions",
    ];
    let avatar = raw["webui"]["avatar"].clone();
    if !avatar.is_null() {
        raw["avatar"] = avatar;
    }
    raw.as_object_mut().unwrap().retain(|k, _| {
        allowed.contains(&k.as_str())
            && (matches!(k.as_str(), "id" | "revision") || fields.is_null() || includes(fields, k))
    });
    redact(&mut raw);
    raw
}
pub(crate) fn redact(v: &mut Value) {
    match v {
        Value::Array(a) => a.iter_mut().for_each(redact),
        Value::Object(o) => {
            o.retain(|k, _| {
                k == "max_tokens"
                    || ![
                        "password",
                        "credential",
                        "api_key",
                        "apikey",
                        "secret",
                        "private_key",
                        "token",
                        "authorization",
                    ]
                    .iter()
                    .any(|s| k.to_ascii_lowercase().contains(s))
            });
            o.values_mut().for_each(redact);
        }
        _ => (),
    }
}

pub(crate) fn receipt(a: &Value, patch: &Value) -> Value {
    let mut when = json!({});
    if let Some(fields) = patch.as_object() {
        for field in fields.keys() {
            let key = if field == "instructions" {
                "instructions.self"
            } else {
                field
            };
            when[key] = json!(match key {
                "name" | "avatar" | "description" => "immediate",
                "default_workspaces" | "default_services" => "new_session",
                "tools" | "instructions.self" => "next_run_or_refresh",
                _ => "next_run",
            });
        }
    }
    json!({"id":a["id"],"revision":a["revision"],"effective":when})
}

impl Catalog {
    pub(crate) fn with_models(self, models: impl Iterator<Item = String>) -> Self {
        {
            let mut values = match self.models.write() {
                Ok(value) => value,
                Err(value) => value.into_inner(),
            };
            *values = models.collect();
        }
        self
    }
    pub(crate) fn set_models(&self, models: impl Iterator<Item = String>) -> Result<(), String> {
        let mut values = self
            .models
            .write()
            .map_err(|_| "catalog model lock poisoned".to_string())?;
        *values = models.collect();
        Ok(())
    }
    pub(crate) fn can_edit_self(&self, a: &Value, field: Option<&str>) -> bool {
        let fields = self_fields(a);
        !fields.is_empty() && field.is_none_or(|name| fields.contains(&name))
    }
    pub(super) fn allowed_models(&self, a: &Value) -> Vec<String> {
        let models = match self.models.read() {
            Ok(value) => value,
            Err(value) => value.into_inner(),
        };
        models
            .iter()
            .filter(|id| !a["grants"]["models"].is_array() || includes(&a["grants"]["models"], id))
            .cloned()
            .collect()
    }
    pub(crate) fn matter_model_allowed(&self, a: &Value, route: &str) -> bool {
        (match self.models.read() {
            Ok(value) => value.contains(route),
            Err(value) => value.into_inner().contains(route),
        })
            && match a["grants"].get("models") {
                Some(list) => includes(list, route),
                None => {
                    a["model"] == route
                        || a["model"]["default"] == route
                        || includes(&a["model"]["fallbacks"], route)
                }
            }
    }
    pub(crate) fn matter_routes(&self, a: &Value) -> Vec<String> {
        let models = match self.models.read() {
            Ok(value) => value,
            Err(value) => value.into_inner(),
        };
        models
            .iter()
            .filter(|r| self.matter_model_allowed(a, r))
            .cloned()
            .collect()
    }
    pub(super) fn restore_patch(&self, a: &Value, fields: &[&str], rev: &str) -> R<Value> {
        let old = normalized(self.version("agent", string(a, "id")?, rev)?)?;
        if a["owner"] != old["owner"] {
            return Err("forbidden: different owner".into());
        }
        let mut change = json!({});
        for &field in fields {
            if field == "instructions.self" {
                if old["instructions"]["self"] != a["instructions"]["self"] {
                    change["instructions"] =
                        json!({"self":old["instructions"]["self"].as_str().unwrap_or("")});
                }
            } else if field == "avatar" {
                if old["webui"]["avatar"] != a["webui"]["avatar"] {
                    change["avatar"] = old["webui"]["avatar"].clone();
                }
            } else if (DEFAULTS.contains(&field) || EXTRA.contains(&field))
                && a[field] != old[field]
            {
                change[field] = old[field].clone();
            }
        }
        if change == json!({}) {
            return Err("invalid: no restorable changes".into());
        }
        Ok(change)
    }
    pub(super) fn limited_patch(
        &self,
        a: &Value,
        patch: &Value,
        fields: &[&str],
        restoring: bool,
    ) -> R<Value> {
        let mut next = a.clone();
        let changes = patch
            .as_object()
            .filter(|m| !m.is_empty())
            .ok_or("invalid: empty patch")?;
        for (key, value) in changes {
            let field = if key == "instructions" {
                "instructions.self"
            } else {
                key.as_str()
            };
            if !fields.contains(&field) || !(DEFAULTS.contains(&field) || EXTRA.contains(&field)) {
                return Err(format!("forbidden: cannot change {key}"));
            }
            if field == "instructions.self" {
                if key != "instructions"
                    || !value
                        .as_object()
                        .is_some_and(|v| v.len() == 1 && value["self"].is_string())
                {
                    return Err("forbidden: only instructions.self is writable".into());
                }
                next["instructions"]["self"] = value["self"].clone();
                continue;
            }
            if field == "avatar" {
                if restoring && value.is_null() {
                    if let Some(m) = next.get_mut("webui").and_then(Value::as_object_mut) {
                        m.remove("avatar");
                    }
                    continue;
                }
                let preset = value
                    .as_str()
                    .or(value["preset"].as_str())
                    .ok_or("invalid: avatar preset")?;
                id(preset)?;
                if value.as_object().is_some_and(|v| v.len() != 1)
                    || next
                        .get("webui")
                        .is_some_and(|v| !v.is_null() && !v.is_object())
                {
                    return Err("invalid: expected avatar preset".into());
                }
                next["webui"]["avatar"] = json!({"preset":preset});
                continue;
            }
            if field == "default_workspaces" {
                next.as_object_mut().unwrap().remove("default_workspace");
            }
            if restoring && value.is_null() {
                if field == "default_services" || field == "default_workspaces" {
                    // Absence meant implicit selection in old versions. Never recover
                    // obsolete permissions or silently enable unrelated new services.
                    next[field] = json!([]);
                    continue;
                }
                if field == "extensions" {
                    let mut visible = a["extensions"].clone();
                    redact(&mut visible);
                    if visible != a["extensions"] {
                        return Err("forbidden: protected extension settings".into());
                    }
                }
                next.as_object_mut().unwrap().remove(field);
                continue;
            }
            match field {
                "description" | "name" if value.is_string() => {}
                "model" => {
                    let valid = self.allowed_models(a);
                    let first = value
                        .as_str()
                        .or(value["default"].as_str())
                        .ok_or("invalid: expected model")?;
                    if value.as_object().is_some_and(|o| {
                        o.keys()
                            .any(|k| !matches!(k.as_str(), "default" | "fallbacks"))
                    }) || value
                        .get("fallbacks")
                        .is_some_and(|v| !v.is_array() || array(v).any(|i| !i.is_string()))
                        || std::iter::once(first)
                            .chain(array(&value["fallbacks"]).filter_map(Value::as_str))
                            .any(|m| !valid.iter().any(|id| id == m))
                    {
                        return Err("forbidden: model unavailable".into());
                    }
                }
                "tools" => {
                    let AuthorizedMembers { tools, sets, .. } =
                        self.authorized_members(a, OiScope::ListWorkspaces)?;
                    for b in value.as_array().ok_or("invalid: tools")? {
                        if b.as_object().is_some_and(|o| o.len() != 1) {
                            return Err("invalid: tool binding".into());
                        }
                        let ok = if let Some(t) = b.as_str().or(b["tool"].as_str()) {
                            tools.contains_key(t)
                        } else if let Some(s) = b["toolset"].as_str() {
                            sets.get(s).is_some_and(|members| {
                                members.iter().any(|t| tools.contains_key(t))
                            })
                        } else {
                            false
                        };
                        if !ok && (restoring || !array(&a["tools"]).any(|x| x == b)) {
                            return Err("forbidden: tool outside grants".into());
                        }
                    }
                }
                "extensions" if value.is_object() => {
                    // A redacted read must not become a blind overwrite of private settings.
                    for data in [&a["extensions"], value] {
                        let mut visible = data.clone();
                        redact(&mut visible);
                        if visible != *data {
                            return Err("forbidden: protected extension settings".into());
                        }
                    }
                    for k in value.as_object().unwrap().keys() {
                        let plugin = self.get("plugin", id(k)?)?;
                        if plugin["enabled"] != true
                            || (a["extensions"].get(k).is_none()
                                && !includes(&a["grants"]["plugins"], k))
                        {
                            return Err("forbidden: extension outside Agent scope".into());
                        }
                    }
                }
                "inference" if value.is_object() => {}
                "default_workspaces" | "default_services" if value.is_array() => {}
                _ => return Err(format!("invalid: value for {field}")),
            }
            next[field] = value.clone();
        }
        let next = normalized(next)?;
        self.validate_agent(&next, Some(a))?;
        Ok(next)
    }

    pub(crate) fn proposed_self(&self, a: &Value, patch: &Value) -> R<Value> {
        self.limited_patch(a, patch, &self_fields(a), false)
    }

    fn capabilities(&self, a: &Value, args: &Value, run: &Value, dir: &Value) -> R<Value> {
        let owner = string(a, "owner")?;
        let agent = string(a, "id")?;
        let mut items = vec![];
        let selected = self.selected_members(a, OiScope::ListWorkspaces)?;
        let bound = |id: &Value| selected.iter().any(|t| t["id"] == *id);
        let active = |id: &Value| array(dir).any(|t| t["id"] == *id);
        let want = |k: &str| args["kind"].is_null() || args["kind"] == k;
        if want("tool") || want("toolset") {
            let opts = self.tool_options(owner, false, agent)?;
            let mut known = BTreeSet::new();
            if want("tool") {
                for t in array(&opts["tools"]).chain(array(dir)) {
                    if known.insert(t["id"].to_string()) {
                        let configured = bound(&t["id"]);
                        let available = configured && active(&t["id"]);
                        let status = if available {
                            "active"
                        } else if !configured {
                            "not_bound"
                        } else if t["source"] == "oi" {
                            "not_selected_or_needs_refresh"
                        } else {
                            "next_run"
                        };
                        items.push(json!({"kind":"tool","id":t["id"],"description":t["description"],"active":available,"status":status}));
                    }
                }
                for b in array(&a["tools"]) {
                    if let Some(t) = b["tool"].as_str().or(b.as_str())
                        && !known.contains(&json!(t).to_string())
                    {
                        items.push(
                            json!({"kind":"tool","id":t,"active":false,"status":"unavailable"}),
                        );
                    }
                }
            }
            if want("toolset") {
                for g in array(&opts["toolsets"]) {
                    items.push(json!({"kind":"toolset","id":g["id"],"bound":array(&g["members"]).any(bound),"active":array(&g["members"]).any(|id|bound(id)&&active(id))}));
                }
            }
        }
        if want("model") {
            for m in self.allowed_models(a) {
                items.push(json!({"kind":"model","id":m,"active":run["agent_snapshot"]["model"]["default"]==m||run["agent_snapshot"]["model"]==m}));
            }
        }
        if want("workspace") {
            for w in array(&self.workspaces_for(owner, false, agent, false)?) {
                items.push(json!({"kind":"workspace","instance":w["instance"],"workspace_ref":w["workspace_ref"],"name":w["name"],
                    "active":array(dir).any(|t|t["instance"]==w["instance"]&&t["binding"]["workspace"]["workspace_ref"]==w["workspace_ref"])}));
            }
        }
        if want("service") {
            let authorized = self.authorized_members(a, OiScope::ListWorkspaces)?;
            let mut services = BTreeMap::new();
            for t in authorized
                .tools
                .values()
                .filter(|t| t["source"] == "oi" && t["binding"]["managed"].is_null())
            {
                let key = string(t, "toolset")?;
                let item=services.entry(key).or_insert_with(||json!({"kind":"service","id":key,"instance":t["instance"],"name":t["binding"]["service"],"active":false,"bound":false}));
                if bound(&t["id"]) {
                    item["bound"] = json!(true);
                    if active(&t["id"]) {
                        item["active"] = json!(true);
                    }
                }
            }
            items.extend(services.into_values());
        }
        page(items, args)
    }

    pub(crate) fn self_call(&self, run: &Value, dir: &Value, call: &Value) -> R<Value> {
        let owner = string(run, "owner")?;
        let agent = string(run, "agent_id")?;
        let a = self.get_agent(owner, false, agent)?;
        let name = string(call, "tool_id")?;
        let args = &call["arguments"];
        schema(&descriptor(name)["input_schema"], args)?;
        match name {
            "self.get" => {
                let mut result = project(a.clone(), &args["fields"]);
                result["writable_fields"] = json!(self_fields(&a));
                result["run_revision"] = run["agent_snapshot"]["revision"].clone();
                return Ok(result);
            }
            "self.capabilities" => return self.capabilities(&a, args, run, dir),
            "self.history" => return history(&self.db()?, agent, args),
            "self.update" | "self.restore" => {}
            _ => return Err("invalid: unknown self operation".into()),
        }
        let request = string(call, "id")?;
        let digest = sha(&json!([owner, name, args]));
        let mut db = self.db()?;
        let tx = db
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(err)?;
        let cached: Option<(String, String)> = tx
            .query_row(
                "SELECT digest,result FROM self_receipts WHERE agent=? AND request_id=?",
                params![agent, request],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()
            .map_err(err)?;
        if let Some((old, result)) = cached {
            if old != digest {
                return Err("conflict: reused self request".into());
            }
            return serde_json::from_str(&result).map_err(err);
        }
        let expect = string(args, "expected_revision")?;
        if a["revision"] != expect {
            return Err("conflict: stale revision, reload self.get".into());
        }
        let restoring = name == "self.restore";
        let fields = self_fields(&a);
        if fields.is_empty() {
            return Err("forbidden: self modification disabled".into());
        }
        let patch = if restoring {
            self.restore_patch(&a, &fields, string(args, "revision")?)?
        } else {
            args["patch"].clone()
        };
        let next = self.limited_patch(&a, &patch, &fields, restoring)?;
        let path = self.agent_path(agent)?;
        let mut audit = json!({"source":name,"actor":agent,"request_id":request,"reason":args["reason"],"restored_from":args["revision"]});
        audit["fields"] = receipt(&a, &patch)["effective"].clone();
        let saved = Self::save_agent_locked(&tx, agent, Some(expect), &path, next, audit)?;
        let result = receipt(&saved, &patch);
        tx.execute(
            "INSERT INTO self_receipts(agent,request_id,digest,result) VALUES(?,?,?,?)",
            params![agent, request, digest, result.to_string()],
        )
        .map_err(err)?;
        tx.commit().map_err(err)?;
        Ok(result)
    }
}

#[cfg(test)]
mod tests;

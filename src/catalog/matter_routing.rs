//! Agent-local, pure choice over one bounded host snapshot. Never evaluate
//! these scripts as generic Dispatch rules (which can create new deliveries).
use super::*;
use loom_core::db::Connection;
use mlua::{ChunkMode, Function, Lua, LuaSerdeExt, Table, Value as LuaValue};

pub(super) const FIELD: &str = "matter.routing";
pub(super) const DEFAULT: &str = include_str!("matter_route.lua");
#[cfg(test)]
#[path = "matter_routing_tests.rs"]
mod tests;
const MAX_CODE: usize = 16 * 1024;
const MAX_INPUT: usize = 64 * 1024;

pub(super) fn validate(a: &Value, previous: Option<&Value>) -> R<()> {
    let Some(m) = a.get("matter") else {
        return Ok(());
    };
    if m.as_object().is_none_or(|o| {
        o.keys()
            .any(|k| !matches!(k.as_str(), "main_id" | "routing"))
    }) {
        return Err("invalid: matter expects main_id and routing".into());
    }
    if !m["main_id"].is_null()
        && m["main_id"].as_str().is_none_or(|s| {
            s.is_empty()
                || s.len() > 160
                || matches!(s, "." | "..")
                || !s
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b"_-.".contains(&b))
        })
    {
        return Err("invalid: matter.main_id".into());
    }
    let rule = &m["routing"];
    if rule.is_null() || previous.is_some_and(|old| old["matter"]["routing"] == *rule) {
        return Ok(());
    }
    if rule.as_object().is_none_or(|o| o.len() != 1)
        || rule["code"]
            .as_str()
            .is_none_or(|s| s.trim().is_empty() || s.len() > MAX_CODE)
    {
        return Err(
            "invalid: matter.routing expects {code: Lua source up to 16 KiB} or null".into(),
        );
    }
    // No real messages or live mutations during publication. Faults that depend
    // on actual input are still handled by the admission path.
    for items in [
        json!([]),
        json!([{"slot":1}]),
        json!([{"slot":1},{"slot":2,"exact_ref":true}]),
    ] {
        let sample = json!({"message":{"source":"preview","text":""},"candidates":items,
                            "incomplete":false,"conflict":false});
        matter_route(a, &sample).map_err(|e| format!("invalid: matter.routing preview: {e}"))?;
    }
    Ok(())
}

// Check both the trusted Run and the latest Session binding. A copied
// conversation, fork, stale Session or caller-supplied ID cannot grant access.
pub(super) fn writable(db: &Connection, agent: &Value, run: &Value) -> R<bool> {
    let Some(main) = agent["matter"]["main_id"].as_str() else {
        return Ok(false);
    };
    let Some(sid) = run["session_id"].as_str() else {
        return Ok(false);
    };
    if run["matter_id"] != main || run["context_branch"].is_object() {
        return Ok(false);
    }
    db.query_row(
        "SELECT EXISTS(SELECT 1 FROM matters WHERE owner=? AND agent=? AND mid=? AND sid=?)",
        [string(agent, "owner")?, string(agent, "id")?, main, sid],
        |row| row.get(0),
    )
    .map_err(err)
}

// Only aggregate this revision of the active gateway binding. Never hand an
// agent's maintainer a list of private messages, participants or scopes.
pub(super) fn chat_metrics(db: &Connection, site: &str, agent: &Value) -> R<Option<Value>> {
    let revision = string(agent, "revision")?;
    let principal = format!("a:{}", string(agent, "id")?);
    let sql = db
        .prepare(
            "SELECT COALESCE(f.errors,0),r.reason,COUNT(r.message)
          FROM chat_bindings b
          LEFT JOIN chat_rule_failures f ON f.subject=b.subject AND f.revision=?
          LEFT JOIN chat_receipts r ON r.subject=b.subject AND r.revision=?
          WHERE b.site=? AND b.owner=? AND b.principal=? AND b.bound=1
          GROUP BY b.subject,f.errors,r.reason",
        )
        .map_err(err)?;
    let rows = sql
        .query_map(
            [
                revision,
                revision,
                site,
                string(agent, "owner")?,
                &principal,
            ],
            |row| {
                Ok((
                    row.get::<_, i64>(0)?,
                    row.get::<_, Option<String>>(1)?,
                    row.get::<_, i64>(2)?,
                ))
            },
        )
        .map_err(err)?;
    let mut failures = None;
    let mut decisions = json!({});
    for row in rows {
        let (errors, reason, n) = row.map_err(err)?;
        failures = Some(errors);
        if let Some(reason) = reason {
            decisions[reason] = json!(n);
        }
    }
    Ok(failures
        .map(|n| json!({"decisions":decisions,"consecutive_errors":n,"fallback_active":n>=3})))
}

fn load(lua: &Lua, code: &str) -> mlua::Result<Function> {
    // A fresh core VM supplies the memory and fuel limits. No package loader,
    // ambient globals, random source, iteration over unordered keys or host I/O.
    let env = lua.create_table()?;
    let globals = lua.globals();
    for key in [
        "assert", "error", "ipairs", "select", "tonumber", "type", "string", "table", "utf8",
    ] {
        env.raw_set(key, globals.raw_get::<LuaValue>(key)?)?;
    }
    let math = globals.raw_get::<Table>("math")?;
    for key in ["random", "randomseed"] {
        math.raw_set(key, LuaValue::Nil)?;
    }
    env.raw_set("math", math)?;
    lua.load(code)
        .set_mode(ChunkMode::Text)
        .set_environment(env)
        .eval::<Function>()
}

fn decide(code: &str, ctx: &Value) -> R<Value> {
    let lua = loom_core::plugin::vm().map_err(|_| "route VM unavailable")?;
    let f = load(&lua, code).map_err(|_| "route must return a Lua function")?;
    let input = lua.to_value(ctx).map_err(|_| "invalid route input")?;
    let output = f
        .call::<Table>(input)
        .map_err(|_| "route failed or exceeded its budget")?;
    // Read only scalar fields, not a user-defined recursive graph. Do not
    // expose arbitrary Lua exception text or generated content to the model.
    let mut result = json!({});
    for pair in output.pairs::<LuaValue, LuaValue>() {
        let (key, v) = pair.map_err(|_| "invalid route output")?;
        let key = key
            .as_string()
            .and_then(|s| s.to_str().ok())
            .ok_or("invalid route field")?;
        match (&*key, v) {
            ("kind" | "reason", LuaValue::String(s))
                if s.as_bytes().len() <= 32
                    && s.as_bytes()
                        .iter()
                        .all(|b| b.is_ascii_lowercase() || *b == b'_') =>
            {
                result[&*key] = json!(s.to_str().map_err(|_| "invalid route value")?.as_ref());
            }
            ("slot", LuaValue::Integer(n)) => result["slot"] = json!(n),
            _ => return Err("invalid route output".into()),
        }
    }
    Ok(result)
}

pub(crate) fn matter_route(agent: &Value, ctx: &Value) -> R<Value> {
    let candidates = ctx["candidates"]
        .as_array()
        .ok_or("missing route candidates")?;
    if ctx["incomplete"] == true
        || ctx["conflict"] == true
        || candidates.len() > 8
        || ctx.to_string().len() > MAX_INPUT
    {
        return Ok(json!({"kind":"receive","reason":"uncertain"}));
    }
    if !ctx["message"]["source"].is_string()
        || !ctx["message"]["text"].is_string()
        || ["conflict", "incomplete"]
            .iter()
            .any(|k| ctx.get(*k).is_some_and(|v| !v.is_boolean()))
    {
        return Err("invalid route snapshot".into());
    }
    let mut matched = None;
    for (i, item) in candidates.iter().enumerate() {
        if item["slot"].as_u64() != Some((i + 1) as u64) {
            return Err("invalid candidate slot".into());
        }
        if item["expected_form"] == true || item["exact_ref"] == true {
            if matched.is_some() {
                return Ok(json!({"kind":"receive","reason":"ambiguous"}));
            }
            matched = Some(i + 1);
        }
    }
    let code = agent["matter"]["routing"]["code"]
        .as_str()
        .unwrap_or(DEFAULT);
    if code.len() > MAX_CODE {
        return Err("route code too long".into());
    }
    let mut result = decide(code, ctx)?;
    match result["kind"].as_str() {
        Some("receive") if result.get("slot").is_none() => (),
        Some("continue")
            if result["slot"].as_u64().is_some_and(|n| {
                n >= 1 && n <= candidates.len() as u64 && matched.is_none_or(|m| m as u64 == n)
            }) =>
        {
            ()
        }
        _ => return Err("invalid route choice".into()),
    }
    // Route receipts are persisted by the host. Never relay user-supplied
    // reason strings as trusted binding decisions or private message content.
    if agent["matter"]["routing"].is_object() {
        result["reason"] = if result["kind"] == "continue" {
            json!("custom")
        } else {
            json!("custom_receive")
        };
    }
    Ok(result)
}

pub(super) fn preview(current: &Value, draft: &Value, cases: &Value) -> R<Value> {
    let cases = cases
        .as_array()
        .ok_or("invalid: routing_cases must be an array")?;
    if cases.is_empty() || cases.len() > 16 {
        return Err("invalid: expected 1 to 16 routing cases".into());
    }
    let routing = cases
        .iter()
        .map(|ctx| {
            let run = |agent| {
                matter_route(agent, ctx).unwrap_or_else(
                    |error| json!({"kind":"receive","reason":"error","error":error}),
                )
            };
            json!({"current":run(current),"draft":run(draft)})
        })
        .collect::<Vec<_>>();
    Ok(json!({"revision":current["revision"],"routing":routing}))
}

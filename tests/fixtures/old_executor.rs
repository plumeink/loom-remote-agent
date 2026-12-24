// Kept solely to replay the pre-migration fixture suite without an OIS.
use super::*;
use mlua::{HookTriggers, Lua, LuaSerdeExt, Table, VmState};
use std::sync::{
    Arc,
    atomic::{AtomicUsize, Ordering},
};

#[derive(Clone)]
struct Program {
    app: App,
    work: Work,
    dir: Vec<Value>,
    parent: String,
    ordinal: Arc<AtomicUsize>,
}
impl Program {
    async fn call(&self, name: String, args: Value) -> Result<Value> {
        let n = self.ordinal.fetch_add(1, Ordering::Relaxed);
        if n >= 64 {
            bail!("program tool-call limit exceeded")
        }
        let mut args = args;
        let id = routing::resolve(&self.dir, &name, &mut args, |t| {
            !crate::catalog::Catalog::direct_only(t)
        })
        .ok();
        let entry=self.app.db.record_call(&self.work,"tool_call",json!({"call_key":format!("{}:{n}",self.parent),"parent_id":self.parent,"tool_id":id.unwrap_or(&name),"arguments":args,"entry":"program","directory":self.dir}))?;
        if done(&entry) {
            return Ok(result_of(&entry));
        }
        if id.is_none() {
            return settle(
                &self.app,
                &self.work,
                &entry,
                Err(anyhow!("not available through Code Mode")),
            );
        }
        if entry["_created"] != true {
            return recover_member(&self.app, &self.work, &entry).await;
        }
        invoke(&self.app, &self.work, &self.dir, &entry).await
    }
}
pub(super) async fn code_exec(
    app: &App,
    w: &Work,
    dir: &[Value],
    parent: &str,
    code: &str,
) -> Result<Value> {
    if code.len() > 65536 {
        bail!("program too large")
    }
    let lua = Lua::new();
    lua.set_memory_limit(8 * 1024 * 1024)?;
    let ticks = AtomicUsize::new(0);
    lua.set_global_hook(
        HookTriggers::new().every_nth_instruction(1000),
        move |_, _| {
            if ticks.fetch_add(1, Ordering::Relaxed) > 1000 {
                return Err(mlua::Error::runtime("Lua instruction budget exhausted"));
            }
            Ok(VmState::Continue)
        },
    )?;
    let env = lua.create_table()?;
    let globals = lua.globals();
    for name in [
        "ipairs", "pairs", "next", "select", "tonumber", "tostring", "type", "assert", "error",
        "math", "table", "string", "utf8",
    ] {
        env.set(name, globals.get::<mlua::Value>(name)?)?;
    }
    let program = Program {
        app: app.clone(),
        work: w.clone(),
        dir: dir.to_vec(),
        parent: parent.into(),
        ordinal: Default::default(),
    };
    let api = lua.create_table()?;
    let one = program.clone();
    api.set(
        "call",
        lua.create_async_function(move |lua, (id, params): (String, Option<Table>)| {
            let pr = one.clone();
            async move {
                let args = params
                    .map(|t| lua.from_value::<Value>(mlua::Value::Table(t)))
                    .transpose()?
                    .unwrap_or(json!({}));
                let out = pr.call(id, args).await.map_err(mlua::Error::external)?;
                lua.to_value(&out)
            }
        })?,
    )?;
    api.set(
        "parallel",
        lua.create_async_function(move |lua, (list, rest): (Table, mlua::MultiValue)| {
            let pr = program.clone();
            async move {
                if !rest.is_empty()
                    || !(1..=16).contains(&list.raw_len())
                    || list.clone().pairs::<mlua::Value, mlua::Value>().count() != list.raw_len()
                {
                    return Err(mlua::Error::runtime(
                        "tools.parallel expects one non-empty array of {id, args} entries",
                    ));
                }
                let mut jobs = Vec::new();
                for index in 1..=list.raw_len() {
                    let item: Table = list.raw_get(index)?;
                    let id = item.get::<String>("id")?;
                    let args = item
                        .get::<Option<Table>>("args")?
                        .map(|t| lua.from_value::<Value>(mlua::Value::Table(t)))
                        .transpose()?
                        .unwrap_or(json!({}));
                    jobs.push(pr.call(id, args));
                }
                let out = futures_util::future::try_join_all(jobs)
                    .await
                    .map_err(mlua::Error::external)?;
                lua.to_value(&out)
            }
        })?,
    )?;
    env.set("tools", api)?;
    env.set("wait_for", lua.create_function(|_, v: mlua::Value| Ok(v))?)?;
    let value: mlua::Value = lua
        .load(code)
        .set_mode(mlua::ChunkMode::Text)
        .set_environment(env)
        .eval_async()
        .await?;
    let all = app
        .db
        .list(s(&w.run, "owner")?, "tool_call", Some(s(&w.run, "id")?))?;
    let waits = objects(&all)
        .into_iter()
        .filter(|c| c["parent_id"] == parent && !done(c))
        .map(|c| c["id"].clone())
        .collect::<Vec<_>>();
    if !waits.is_empty() {
        return Ok(json!({"waiting_for":waits}));
    }
    Ok(lua.from_value(value)?)
}

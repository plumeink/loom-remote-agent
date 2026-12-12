//! A Run keeps its admission snapshot. Only an explicit refresh follows the
//! Agent head. An independent pointer prevents a worker checkpoint from
//! overwriting a concurrent owner edit, including when another pod owns the Run.
use super::*;

fn head(c: &Connection, owner: &str, agent: &str) -> Result<String> {
    Ok(c.query_row(
        "SELECT event_id FROM agent_prompt_heads WHERE owner=? AND agent_id=?",
        params![owner, agent],
        |r| r.get(0),
    )?)
}

fn select(
    c: &Connection,
    owner: &str,
    rid: &str,
    initial: Option<&str>,
    event: &str,
) -> Result<bool> {
    let previous: Option<String> = c
        .query_row(
            "SELECT event_id FROM run_instruction_refresh WHERE owner=? AND run_id=?",
            params![owner, rid],
            |r| r.get(0),
        )
        .optional()?;
    if previous.as_deref().or(initial) == Some(event) {
        return Ok(false);
    }
    c.execute(
        "INSERT INTO run_instruction_refresh(owner,run_id,event_id) VALUES(?,?,?)
        ON CONFLICT(owner,run_id) DO UPDATE SET event_id=excluded.event_id,position=NULL",
        params![owner, rid, event],
    )?;
    Ok(true)
}

// Owner opt-in runs in the same transaction as the revision change. Never
// overwrite a Run, schedule a new Run, or attach the option to the Agent spec.
pub(crate) fn refresh_agent_runs(c: &Connection, agent: &Value) -> Result<Value> {
    let owner = field(agent, "owner")?;
    let id = field(agent, "id")?;
    let event = head(c, owner, id)?;
    let stmt = c.prepare(
        "SELECT id,json_extract(doc,'$.system_prompt_event_id') FROM objects
        WHERE kind='run' AND owner=? AND json_extract(doc,'$.agent_id')=?
        AND json_extract(doc,'$.status') NOT IN ('completed','failed','cancelled','waiting_delivery')",
    )?;
    let targets = stmt
        .query_map(params![owner, id], |row| {
            Ok((row.get::<_, String>(0)?, row.get::<_, Option<String>>(1)?))
        })?
        .collect::<std::result::Result<Vec<_>, _>>()?;
    let mut count = 0;
    for (rid, base) in targets {
        if select(c, owner, &rid, base.as_deref(), &event)? {
            count += 1;
        }
    }
    Ok(json!({"scopes":["instructions"],"run_count":count,"event_id":event}))
}

pub(super) fn refresh_instructions(c: &Connection, run: &Value) -> Result<Value> {
    let owner = field(run, "owner")?;
    let event = head(c, owner, field(run, "agent_id")?)?;
    let changed = select(
        c,
        owner,
        field(run, "id")?,
        run["system_prompt_event_id"].as_str(),
        &event,
    )?;
    Ok(json!({"changed":changed,"event_id":event}))
}

impl Store {
    /// One current overlay, regardless of how many edits happened between calls.
    /// Old ModelCalls still carry exactly the version they were sent.
    pub(crate) fn instruction_refresh(
        &self,
        owner: &str,
        rid: &str,
    ) -> Result<Option<(Value, Option<i64>)>> {
        self.read(|c| {
            let row: Option<(String, Option<i64>)> = c
                .query_row(
                    "SELECT e.doc,f.position FROM run_instruction_refresh f
                 JOIN objects e ON e.kind='event' AND e.owner=f.owner AND e.id=f.event_id
                 WHERE f.owner=? AND f.run_id=?",
                    params![owner, rid],
                    |r| Ok((r.get(0)?, r.get(1)?)),
                )
                .optional()?;
            row.map(|(doc, position)| Ok((serde_json::from_str(&doc)?, position)))
                .transpose()
        })
    }
}

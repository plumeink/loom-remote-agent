use super::*;

/// Pin a provider request and its already-observed tail in the same transaction
/// that admits Continue. The potentially large frozen message list stays in its
/// original ModelCall. Nothing in this snapshot is executable.
pub(super) fn checkpoint(c: &Connection, owner: &str, sid: &str) -> Result<Option<Value>> {
    let rows = fetch_many(c,
        "SELECT json_object('id',m.id,'run_id',m.parent,'key',m.doc->>'call_key',
             'message',m.doc->'message','status',m.doc->>'status')
         FROM objects r CROSS JOIN objects m
         WHERE r.owner=?1 AND r.kind='run' AND r.parent=?2 AND m.seq=(
             SELECT n.seq FROM objects n WHERE n.owner=r.owner AND n.kind='model_call' AND n.parent=r.id
               AND json_type(n.doc,'$.messages')='array' AND coalesce(n.doc->>'reason','')!='progress'
             ORDER BY n.seq DESC LIMIT 1)
         ORDER BY r.seq DESC LIMIT 1", params![owner,sid])?;
    let Some(call) = rows.first() else {
        return Ok(None);
    };
    let run_id = field(call, "run_id")?;
    let key = field(call, "key")?;
    let mut parts = key.split(':');
    let (Some("model"), Some(step), Some(count)) = (parts.next(), parts.next(), parts.next())
    else {
        return Ok(None);
    };
    let Ok(count) = count.parse::<usize>() else {
        return Ok(None);
    };
    let input_ids = {
        let stmt = c.prepare(
            "SELECT i.value->>'id' FROM objects r,json_each(r.doc,'$.inputs') i
             WHERE r.owner=?1 AND r.kind='run' AND r.id=?2 ORDER BY i.key LIMIT ?3",
        )?;
        stmt.query_map(params![owner, run_id, count], |r| r.get::<_, String>(0))?
            .collect::<loom_core::db::Result<Vec<_>>>()?
    };
    let mut tail = Vec::new();
    if call["status"] == "completed" && call["message"]["role"] == "assistant" {
        let message = &call["message"];
        tail.push(message.clone());
        for (index, request) in message["tool_calls"]
            .as_array()
            .into_iter()
            .flatten()
            .enumerate()
        {
            let request_id = field(request, "id")?;
            let tool_key = format!("tool:{step}:{count}:{index}");
            let tool = fetch_many(c,
                "SELECT json_object('tool_call_id',t.id,'tool_id',t.doc->>'tool_id','status',t.doc->>'status',
                    'job_id',t.doc->'job_id','result',t.doc->'result','error',t.doc->'error')
                 FROM requests k JOIN objects t ON t.owner=k.owner AND t.kind='tool_call' AND t.id=k.resource
                 WHERE k.owner=?1 AND k.op=?2 AND k.key=?3",params![owner,format!("record:{run_id}:tool_call"),tool_key])?.pop();
            let result = match tool {
                Some(t) if t["status"] == "completed" => t["result"].clone(),
                Some(t) => {
                    let mut recorded = json!({"tool_call_id":t["tool_call_id"],"tool_id":t["tool_id"],
                        "recorded_status":t["status"],"job_id":t["job_id"],"error":t["error"],
                        "notice":"Use the recorded call to verify its outcome before repeating an operation."});
                    if t["tool_id"] == "code_exec" {
                        let children = fetch_many(c,
                            "SELECT json_object('tool_id',doc->>'tool_id','tool_call_id',id,'status',doc->>'status',
                                  'job_id',doc->'job_id','result',doc->'result','error',doc->'error')
                             FROM objects WHERE owner=?1 AND kind='tool_call' AND parent=?2 AND doc->>'parent_id'=?3 ORDER BY seq",
                            params![owner,run_id,field(&t,"tool_call_id")?])?;
                        recorded["children"] = json!(children);
                    }
                    recorded
                }
                None if request["function"]["name"] == "goal_complete" => {
                    let receipt: Option<String> = c.query_row(
                        "SELECT e.value->>'content' FROM objects r,json_each(r.doc,'$.transcript') e
                         WHERE r.owner=?1 AND r.kind='run' AND r.id=?2 AND e.value->>'role'='tool'
                           AND e.value->>'tool_call_id'=?3 LIMIT 1",params![owner,run_id,request_id],|r|r.get(0)).optional()?;
                    json!({"recorded_completion":receipt})
                }
                None => json!({"recorded_status":"no_tool_call_record"}),
            };
            tail.push(
                json!({"role":"tool","tool_call_id":request_id,"content":result.to_string()}),
            );
        }
    }
    Ok(Some(
        json!({"model_call_id":call["id"],"run_id":run_id,"input_ids":input_ids,"tail":tail}),
    ))
}

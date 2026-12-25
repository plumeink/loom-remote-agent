use super::*;
use sha2::{Digest, Sha256};

pub(crate) const NAMES: &[&str] = &[
    "context.fork",
    "context.join",
    "start_matter",
    "forward_to_matter",
    "set_matter_model",
    "inbox_status",
    "pull_messages",
];

pub(crate) fn descriptor(name: &str) -> Value {
    if matches!(name, "context.fork" | "context.join") {
        return forks::descriptor(name);
    }
    let refs = json!({"type":"array","maxItems":32,"items":{"type":"string"},"description":"IDs of supporting Events visible in the source Session. Use [] if none."});
    let retain = json!({"type":"boolean","description":"For a split Chat request keep the reply here and give the other Matter internal work only. By default the first handoff takes the reply."});
    let event = json!({"type":"string","minLength":1});
    let (description, fields, required) = match name {
        "start_matter" => (
            "Claim this Session for an ongoing Matter, or open a separate Session for part of an actual input. For separate use an input event_id and put only that recipient's instructions in goal.",
            json!({"title":{"type":"string","minLength":1,"maxLength":256},"goal":{"type":"string","minLength":1,"maxLength":16384},
                "retain_reply":retain,"placement":{"type":"string","enum":["current","separate"]},"event_id":event,"evidence_refs":refs,
                "initial_model":{"type":"object","properties":{"model":{"type":"string"},"fallbacks":{"type":"array","items":{"type":"string"}}},"required":["model"],"additionalProperties":false}}),
            json!(["title", "goal", "evidence_refs"]),
        ),
        "forward_to_matter" => (
            "Transfer an input to an existing Matter of this Agent. Only instruction is delivered. Omit attention to queue silently, use {} to flag or add a note up to 15 graphemes.",
            json!({"matter_id":event,"event_id":event,"instruction":{"type":"string","minLength":1,"maxLength":16384},"evidence_refs":refs,"retain_reply":retain,"continue_exchange":{"type":"boolean","description":"Assign follow-ups of this Chat exchange to that same Matter. Default transfers one input only."},
            "attention":{"type":"object","properties":{"note":{"type":"string"}},"additionalProperties":false}}),
            json!(["matter_id", "event_id", "instruction"]),
        ),
        "set_matter_model" => (
            "Set a permitted route and optional ordered fallbacks only for this Agent's Matter, effective next Run. Send model=null to inherit again. Use the current Matter revision.",
            json!({"matter_id":event,"model":{"type":["string","null"],"minLength":1},"fallbacks":{"type":"array","uniqueItems":true,"items":event},"expected_revision":{"type":"integer","minimum":1}}),
            json!(["matter_id", "model", "expected_revision"]),
        ),
        _ => (
            if name == "inbox_status" {
                "Check pending Inbox metadata for this Session. Filter, select sequence numbers or reuse a snapshot. Does not consume messages."
            } else {
                "Claim pending messages. The selected inputs arrive after all tool results. Use the last snapshot or supply an explicit one."
            },
            json!({"filter":{"type":"string","enum":["all","marked"]},"snapshot":event,"limit":{"type":"integer","minimum":1},
                "seqs":{"type":"array","maxItems":256,"items":{"type":"integer","minimum":1}}}),
            json!([]),
        ),
    };
    json!({"id":name,"source":"builtin","direct":matches!(name,"start_matter"|"forward_to_matter"|"set_matter_model"),"requires_approval":false,
        "revision":"1","description":description,"input_schema":{"type":"object","properties":fields,"required":required,"additionalProperties":false}})
}
fn snapshot(m: &Value, owner: &str, position: i64) -> String {
    let key = json!([
        owner,
        m["agent_id"],
        m["matter_id"],
        m["session_id"],
        m["revision"],
        position
    ]);
    format!("{position}.{:x}", Sha256::digest(key.to_string()))
}
fn inspect(c: &Connection, m: &Value, run: &mut Value, args: &Value, pull: bool) -> Result<Value> {
    if pull && (crate::store::wakeup::single_input(run) || run["input"]["type"] == "context.joined")
    {
        return Err(conflict("this Run cannot pull additional inputs"));
    }
    let owner = field(run, "owner")?;
    let agent = field(run, "agent_id")?;
    let mid = field(m, "matter_id")?;
    let now: i64 = c.query_row(
        "SELECT position_id FROM matters WHERE owner=? AND agent=? AND mid=?",
        [owner, agent, mid],
        |r| r.get(0),
    )?;
    let saved = args["snapshot"].as_str().or_else(|| {
        if pull {
            run["inbox_snapshot"].as_str()
        } else {
            None
        }
    });
    let position = match saved {
        Some(s) => s
            .split_once('.')
            .and_then(|(i, _)| i.parse::<i64>().ok())
            .filter(|&i| i >= 0 && i <= now && snapshot(m, owner, i) == s)
            .ok_or_else(|| conflict("Inbox snapshot is stale or belongs to another Session"))?,
        None => now,
    };
    let token = snapshot(m, owner, position);
    let total:i64=c.query_row("SELECT COUNT(*) FROM matter_inbox WHERE owner=? AND agent=? AND mid=? AND consumed=0 AND claim IS NULL AND stamp<=? AND json_extract(doc,'$.context_join_id') IS NULL",params![owner,agent,mid,position],|r|r.get(0))?;
    let marked:i64=c.query_row("SELECT COUNT(*) FROM matter_inbox WHERE owner=? AND agent=? AND mid=? AND consumed=0 AND claim IS NULL AND stamp<=? AND marked=1",params![owner,agent,mid,position],|r|r.get(0))?;
    let mut sql="SELECT doc FROM matter_inbox WHERE owner=? AND agent=? AND mid=? AND consumed=0 AND claim IS NULL AND stamp<=? AND json_extract(doc,'$.context_join_id') IS NULL".to_owned();
    if args["filter"] == "marked" {
        sql.push_str(" AND marked=1")
    }
    if let Some(seqs) = args["seqs"].as_array() {
        let numbers = seqs
            .iter()
            .map(|v| {
                v.as_i64()
                    .filter(|n| *n > 0)
                    .map(|n| n.to_string())
                    .ok_or_else(|| invalid("invalid Inbox seq"))
            })
            .collect::<Result<Vec<_>>>()?;
        if numbers.is_empty() {
            sql.push_str(" AND 1=0")
        } else {
            sql.push_str(&format!(" AND ordinal IN ({})", numbers.join(",")))
        }
    }
    sql.push_str(" ORDER BY ordinal DESC LIMIT ?");
    let limit = args["limit"].as_i64().unwrap_or(20);
    let mut items = fetch_many(c, &sql, params![owner, agent, mid, position, limit])?;
    items.reverse();
    let mut result = vec![];
    for e in items {
        if pull {
            let n=c.execute("UPDATE matter_inbox SET claim=? WHERE owner=? AND agent=? AND mid=? AND eid=? AND consumed=0 AND claim IS NULL",
                [field(run,"id")?,owner,agent,mid,field(&e,"event_id")?])?;
            if n == 1 {
                result.push(e["seq"].clone())
            }
        } else {
            let mut item = json!({"seq":e["seq"],"chars":e["chars"],"marked":e["marked"]});
            if e["marked"] == true {
                item["attention"] = e["attention"].clone()
            }
            result.push(item);
        }
    }
    if pull {
        Ok(json!({"snapshot":token,"accepted":result}))
    } else {
        run["inbox_snapshot"] = json!(token);
        Ok(json!({"snapshot":token,"total":total,"marked":marked,"items":result}))
    }
}
fn start(c: &Connection, owner: &str, agent: &str, sid: &str, request: &Value) -> Result<Value> {
    let mut spec =
        json!({"matter_id":id("matter"),"title":request["title"],"goal":request["goal"]});
    let separate = request["placement"] == "separate";
    if !separate {
        spec["session_id"] = json!(sid)
    }
    if !separate
        && let Some(m) = current(c, owner, sid)?
        && m["reception"] == true
    {
        return super::super::chat::claim(c, owner, agent, m, request);
    }
    let matter = bind(c, owner, agent, &spec)?;
    if separate {
        super::super::chat::transfer(c, owner, agent, sid, &matter, request, true)?;
        inbox::enqueue(
            c,
            owner,
            &matter,
            &json!({"source_session_id":sid,"event_id":field(request,"event_id")?,
            "instruction":request["goal"],"evidence_refs":request["evidence_refs"]}),
        )?;
    }
    Ok(matter)
}

impl Store {
    /// Called only after all pending tool pairs have been closed. A worker
    /// takeover of the same step uses the same reminder ID and input positions.
    pub fn inbox_boundary(
        &self,
        w: &Work,
        offset: usize,
        notify: bool,
    ) -> Result<(Value, Vec<Value>)> {
        self.tx(|c| {
            let mut run=work::run_for_lease(c,w)?;
            let sid=field(&w.run,"session_id")?;
            let owner=field(&w.run,"owner")?;
            let agent=field(&w.run,"agent_id")?;
            let rid=field(&w.run,"id")?;
            if crate::store::wakeup::single_input(&run) {return Ok((run,vec![]));}
            let Some(m)=current(c,owner,sid)? else{return Ok((run,vec![]))};
            let mid=field(&m,"matter_id")?;
            if run["inbox_boundary"]["step"]==run["step"] {
                let pair=run["inbox_boundary"]["pair"].as_array().cloned().unwrap_or_default();
                return Ok((run,pair))
            }
            let reserved=fetch_many(c,"SELECT doc FROM matter_inbox WHERE owner=? AND agent=? AND mid=? AND consumed=0 AND claim=? ORDER BY ordinal",
                [owner,agent,mid,rid])?;
            for entry in reserved {inbox::append(c,owner,&mut run,entry,offset)?;}
            let entries=if notify {
                fetch_many(c,"SELECT doc FROM matter_inbox WHERE owner=? AND agent=? AND mid=? AND consumed=0 AND marked=1 AND shown=0 AND claim IS NULL ORDER BY ordinal LIMIT 20",
                    [owner,agent,mid])?
            }else{vec![]};
            let mut pair=vec![];
            if !entries.is_empty(){
                let mut seqs=vec![];
                let mut sources=vec![];
                for entry in entries {
                    let seq=entry["seq"].as_i64().ok_or_else(||invalid("invalid Inbox ordinal"))?;
                    seqs.push(seq);
                    sources.push(json!({"event_id":entry["event_id"],"source_session_id":entry["source_session_id"],"seq":seq}));
                    c.execute("UPDATE matter_inbox SET shown=1 WHERE owner=? AND agent=? AND mid=? AND ordinal=?",
                        params![owner,agent,mid,seq])?;
                }
                let options=json!({"filter":"marked","seqs":seqs});
                let status=inspect(c,&m,&mut run,&options,false)?;
                let cid=id("host_mark");
                // The generated Lua literal contains only host-issued positive
                // integers. The handler executes this single read locally.
                let indices=seqs.iter().map(i64::to_string).collect::<Vec<_>>().join(",");
                let args=json!({"code":format!("return tools.call('inbox_status', {{filter='marked',seqs={{{indices}}}}})")});
                let request=json!({"role":"assistant","content":null,"tool_calls":[{"id":cid,"type":"function","function":{"name":"code_exec","arguments":args.to_string()}}]});
                let result=json!({"role":"tool","tool_call_id":cid,"content":status.to_string()});
                let call=create(c,owner,"tool_call",&cid,Some(rid),json!({"tool_id":"code_exec","entry":"host","initiator":"host","operation":"inbox_status","arguments":args,
                    "run_id":rid,"session_id":sid,"step":run["step"],"matter_id":mid,"sources":sources,"status":"completed","result":status}))?;
                emit(c,owner,"tool.call_requested",json!({"call_id":cid,"run_id":rid,"session_id":sid,"initiator":"host"}))?;
                work::tool_history(c,owner,&run,&call,&status)?;
                pair=vec![request,result];
            }
            run["inbox_boundary"]=json!({"step":run["step"],"pair":pair});
            save(c,"run",&run)?;
            Ok((run,pair))
        })
    }

    pub fn matter_tool(&self, w: &Work, cid: &str, max_rounds: Option<u64>) -> Result<Value> {
        self.tx(|c| {
            let mut run = work::run_for_lease(c, w)?;
            let owner = field(&w.run, "owner")?;
            let sid = field(&w.run, "session_id")?;
            let agent = field(&w.run, "agent_id")?;
            let mut call = load(c, owner, "tool_call", cid)?;
            let name = field(&call, "tool_id")?;
            if call["run_id"] != run["id"] || !NAMES.contains(&name) {
                return Err(StoreError::NotFound);
            }
            if call["status"] == "completed" {
                return Ok(call["result"].clone());
            }
            if call["status"] != "pending" {
                return Err(conflict("Matter call is not pending"));
            }
            let args = &call["arguments"];
            let mut result = match name {
                "context.fork" | "context.join" => {
                    let receipt = self.context_action(c, &mut run, &call)?;
                    save(c, "run", &run)?;
                    receipt
                }
                "start_matter" => {
                    let mut m = start(c, owner, agent, sid, args)?;
                    if let Some(model) = args.get("initial_model") {
                        keys(model, &["model", "fallbacks"])?;
                        m["model_override"] = self.authorize_model(c, owner, agent, model)?;
                        c.execute(
                            "UPDATE matters SET doc=? WHERE owner=? AND agent=? AND mid=?",
                            params![m.to_string(), owner, agent, field(&m, "matter_id")?],
                        )?;
                    }
                    if args["placement"] == "separate" {
                        self.admit_inbox(c, owner, &m, max_rounds)?;
                        m["receipt"] = inbox::receipt(
                            c,
                            owner,
                            agent,
                            field(&m, "matter_id")?,
                            field(args, "event_id")?,
                        )?;
                    }
                    m
                }
                "set_matter_model" => {
                    let mid = field(args, "matter_id")?;
                    let mut request = args.clone();
                    request.as_object_mut().unwrap().remove("matter_id");
                    self.set_model_in(c, owner, agent, mid, &request)?
                }
                "forward_to_matter" => {
                    let mid = field(args, "matter_id")?;
                    let mut request = args.clone();
                    request.as_object_mut().unwrap().remove("matter_id");
                    request["source_session_id"] = json!(sid);
                    let m = lookup(c, owner, agent, mid)?;
                    super::super::chat::transfer(c, owner, agent, sid, &m, args, false)?;
                    request.as_object_mut().unwrap().remove("continue_exchange");
                    request.as_object_mut().unwrap().remove("retain_reply");
                    inbox::enqueue(c, owner, &m, &request)?;
                    self.admit_inbox(c, owner, &m, max_rounds)?;
                    self.matter_receipt_in(c, owner, agent, mid, field(args, "event_id")?)?
                }
                _ => {
                    let m =
                        current(c, owner, sid)?.ok_or_else(|| invalid("Session has no Matter"))?;
                    let receipt = inspect(c, &m, &mut run, args, name == "pull_messages")?;
                    save(c, "run", &run)?;
                    receipt
                }
            };
            if run["chat_input"] == true
                && (name == "forward_to_matter"
                    || (name == "start_matter" && args["placement"] == "separate"))
            {
                let here = c.query_row(
                    "SELECT EXISTS(SELECT 1 FROM chat_receipts WHERE eid=? AND reply_mid=?)",
                    [field(&run, "chat_event_id")?, field(&run, "matter_id")?],
                    |r| r.get::<_, bool>(0),
                )?;
                result["chat_reply_here"] = here.into();
            }
            call["status"] = "completed".into();
            call["result"] = result.clone();
            save(c, "tool_call", &call)?;
            work::tool_history(c, owner, &run, &call, &result)?;
            Ok(result)
        })
    }
}

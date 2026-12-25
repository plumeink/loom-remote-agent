//! A Chat scope is an address, not a permanent assignment to a single Session.
use super::*;

fn invalid(s: &str) -> StoreError {
    StoreError::Invalid(s.into())
}
fn sender(event: &Value) -> String {
    event["author"].to_string()
}
fn audience(event: &Value) -> &str {
    event["audience"].as_str().unwrap_or_default()
}

#[derive(PartialEq)]
pub(super) struct Snapshot {
    policy: Value,
    revision: String,
    errors: i64,
    precise: Vec<String>,
    mids: Vec<String>,
    ctx: Value,
    waits: Vec<(String, String)>,
}
pub(super) struct Decision {
    original: Snapshot,
    target: Option<String>,
    reason: String,
    failed: bool,
}
impl Snapshot {
    pub(super) fn decide(self) -> Decision {
        let mut failed = false;
        let mut target = None;
        let why = match self.precise.as_slice() {
            [mid] => {
                target = Some(mid.clone());
                "bound".to_string()
            }
            [] => {
                let fallback = json!({});
                let agent = if self.errors >= 3 {
                    &fallback
                } else {
                    &self.policy
                };
                match crate::catalog::matter_route(agent, &self.ctx) {
                    Ok(result) => {
                        if result["kind"] == "continue" {
                            target = result["slot"]
                                .as_u64()
                                .and_then(|n| n.checked_sub(1))
                                .and_then(|i| self.mids.get(i as usize))
                                .cloned();
                        }
                        result["reason"]
                            .as_str()
                            .unwrap_or(if target.is_some() {
                                "selected"
                            } else {
                                "receive"
                            })
                            .to_owned()
                    }
                    Err(_) => {
                        failed = true;
                        "rule_error".to_owned()
                    }
                }
            }
            _ => "conflict".to_string(),
        };
        Decision {
            original: self,
            target,
            reason: why,
            failed,
        }
    }
}
pub(super) fn snapshot(
    c: &Connection,
    b: &Binding,
    scope: &str,
    event: &Value,
) -> Result<Snapshot> {
    let a = b.agent().ok_or(StoreError::NotFound)?;
    let (policy,revision):(String,String)=c.query_row("SELECT v.document,CAST(v.rev AS TEXT) FROM catalog_current a JOIN catalog_versions v USING(kind,id,rev) WHERE a.kind='agent' AND a.id=? AND json_extract(v.document,'$.owner')=?",[a,&b.owner],|r|Ok((r.get(0)?,r.get(1)?)))?;
    let policy: Value = serde_json::from_str(&policy)?;
    let errors = c
        .query_row(
            "SELECT errors FROM chat_rule_failures WHERE subject=? AND revision=?",
            [&b.subject, &revision],
            |r| r.get(0),
        )
        .optional()?
        .unwrap_or(0);
    let mut precise = Vec::new();
    let peer = sender(event);
    let aud = audience(event);
    let time = now(c)?;
    for key in ["reply_to_message_id", "continuation_of"] {
        if let Some(anchor) = event[key].as_str() {
            let hit:Option<String>=c.query_row("SELECT mid FROM chat_links WHERE subject=? AND scope=? AND audience=? AND peer=? AND anchor=? AND expires>?",
                params![b.subject,scope,aud,peer,anchor,time],|r|r.get(0)).optional()?;
            if let Some(mid) = hit
                && !precise.contains(&mid)
            {
                precise.push(mid);
            }
        }
    }
    let text = event["text"].as_str().unwrap_or("").trim();
    let mut waits = Vec::new();
    let mut incomplete = event["truncated"] == true;
    let mut mids = Vec::new();
    let mut candidates = Vec::new();
    if precise.is_empty() {
        let q=c.prepare("SELECT mid,anchor,answers FROM chat_links WHERE subject=? AND scope=? AND audience=? AND peer=? AND expires>? AND answers<>'[]' ORDER BY expires DESC,anchor LIMIT 65")?;
        for (i, row) in q
            .query_map(params![b.subject, scope, aud, peer, time], |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, String>(2)?,
                ))
            })?
            .enumerate()
        {
            if i >= 64 {
                incomplete = true;
                break;
            }
            let (mid, anchor, forms) = row?;
            if serde_json::from_str::<Vec<String>>(&forms)?
                .iter()
                .any(|f| f.trim() == text)
            {
                waits.push((mid, anchor));
            }
        }
        // Exact answers remain candidates even when their Matter is older than the recent page.
        for (mid, _) in &waits {
            if !mids.contains(mid) {
                mids.push(mid.clone());
            }
        }
        let q=c.prepare("SELECT mid FROM chat_matters WHERE subject=? AND scope=? AND audience=? AND reception=0 AND private_return=0 ORDER BY (SELECT MAX(expires) FROM chat_links l WHERE l.subject=chat_matters.subject AND l.mid=chat_matters.mid) DESC,mid LIMIT 9")?;
        for row in q.query_map(params![b.subject, scope, aud], |r| r.get::<_, String>(0))? {
            let mid = row?;
            if !mids.contains(&mid) {
                mids.push(mid);
            }
        }
        incomplete |= mids.len() > 8 && waits.len() != 1;
        mids.truncate(8);
        for (i, mid) in mids.iter().enumerate() {
            let m = matter::lookup(c, &b.owner, a, mid)?;
            candidates.push(json!({"slot":i+1,"title":m["title"],"expected_form":waits.iter().any(|(x,_)|x==mid)}));
        }
    }
    let ctx = json!({"message":{"source":"chat","scope":scope,"author":event["author"],"text":text},
        "candidates":candidates,"incomplete":incomplete,"conflict":waits.len()>1});
    Ok(Snapshot {
        policy,
        revision,
        errors,
        precise,
        mids,
        ctx,
        waits,
    })
}

pub(in crate::store) fn mark_chat_session(c: &Connection, owner: &str, sid: &str) -> Result<()> {
    let mut session = load(c, owner, "session", sid)?;
    session["chat_route"] = true.into();
    save(c, "session", &session)
}

pub(super) fn reception(c: &Connection, b: &Binding, scope: &str, aud: &str) -> Result<Value> {
    let agent = b.agent().ok_or(StoreError::NotFound)?;
    if let Some(mid)=c.query_row("SELECT mid FROM chat_matters WHERE subject=? AND scope=? AND audience=? AND reception=1",
        params![b.subject,scope,aud],|r|r.get::<_,String>(0)).optional()?{
        return matter::lookup(c,&b.owner,agent,&mid);
    }
    let mut m = matter::bind(
        c,
        &b.owner,
        agent,
        &json!({"matter_id":id("matter"),"title":"接待","goal":"接待当前场合中尚未确定归属的交流"}),
    )?;
    let mid = field(&m, "matter_id")?;
    mark_chat_session(c, &b.owner, field(&m, "session_id")?)?;
    c.execute(
        "INSERT INTO chat_matters(subject,scope,audience,mid,reception) VALUES(?,?,?,?,1)",
        params![b.subject, scope, aud, mid],
    )?;
    m["reception"] = true.into();
    c.execute(
        "UPDATE matters SET doc=? WHERE owner=? AND agent=? AND mid=?",
        params![m.to_string(), b.owner, agent, field(&m, "matter_id")?],
    )?;
    Ok(m)
}

pub(super) fn link(
    c: &Connection,
    subject: &str,
    scope: &str,
    aud: &str,
    peer: &str,
    anchor: &str,
    mid: &str,
    answers: &Value,
) -> Result<()> {
    let expires = now(c)?
        + if answers.as_array().is_some_and(|a| !a.is_empty()) {
            86400
        } else {
            30 * 86400
        };
    c.execute("INSERT INTO chat_links(subject,scope,audience,peer,anchor,mid,answers,expires) VALUES(?,?,?,?,?,?,?,?)
      ON CONFLICT(subject,scope,audience,peer,anchor) DO UPDATE SET mid=excluded.mid,answers=excluded.answers,expires=excluded.expires",
      params![subject,scope,aud,peer,anchor,mid,answers.to_string(),expires])?;
    Ok(())
}
impl Store {
    pub(super) fn admit_chat_message(
        &self,
        c: &Connection,
        b: &Binding,
        scope: &str,
        next: &mut Progress,
        raw: &Value,
        rounds: Option<u64>,
        d: &Decision,
    ) -> Result<()> {
        let agent = b.agent().ok_or(StoreError::NotFound)?;
        let s = &d.original;
        let message = field(raw, "message_id")?;
        if c.query_row(
            "SELECT EXISTS(SELECT 1 FROM chat_receipts WHERE subject=? AND scope=? AND message=?)",
            params![b.subject, scope, message],
            |r| r.get::<_, bool>(0),
        )? {
            return Ok(());
        }
        if &snapshot(c, b, scope, raw)? != s {
            return Err(StoreError::Conflict("Chat routing facts changed".into()));
        }
        if s.precise.is_empty() && s.errors < 3 && (d.failed || s.errors > 0) {
            c.execute("INSERT INTO chat_rule_failures(subject,revision,errors) VALUES(?,?,?) ON CONFLICT(subject) DO UPDATE SET revision=excluded.revision,errors=excluded.errors",
                params![b.subject,s.revision,if d.failed{s.errors+1}else{0}])?;
        }
        let aud = audience(raw);
        let peer = sender(raw);
        let m = match &d.target {
            Some(mid) => matter::lookup(c, &b.owner, agent, mid)?,
            None => reception(c, b, scope, aud)?,
        };
        let mid = field(&m, "matter_id")?;
        let mut anchor = message;
        if s.precise.len() == 1 {
            for key in ["continuation_of", "reply_to_message_id"] {
                if let Some(k)=raw[key].as_str() && c.query_row("SELECT EXISTS(SELECT 1 FROM chat_links WHERE subject=? AND scope=? AND audience=? AND peer=? AND anchor=? AND mid=? AND expires>?)",params![b.subject,scope,aud,peer,k,mid,now(c)?],|r|r.get::<_,bool>(0))? {anchor=k;break;}
            }
        } else if s.waits.len() == 1 && d.target.as_ref() == Some(&s.waits[0].0) {
            anchor = &s.waits[0].1;
        }
        // Correlation by an exact answer consumes just that question, not every open wait.
        if anchor != message {
            link(c, &b.subject, scope, aud, &peer, anchor, mid, &json!([]))?;
        }
        link(c, &b.subject, scope, aud, &peer, message, mid, &json!([]))?;
        let mut event = raw.clone();
        event["routing"] = json!({"matter_id":mid,"reason":d.reason,"revision":s.revision,"reception":m["reception"]==true});
        let mut content = field(raw, "content")?.to_owned();
        if m["reception"] == true {
            let hints: Vec<_> = s
                .mids
                .iter()
                .zip(s.ctx["candidates"].as_array().unwrap())
                .map(|(id, item)| json!({"matter_id":id,"title":item["title"]}))
                .collect();
            if !hints.is_empty() {
                content.push_str(&format!("\n本场合已有事项 {}。确定在跟进已有事项时，用 forward_to_matter 转交本次 event_id，说明本次要求和如何回复。交给原事项回复后勿重复发送。不能确定就先澄清。",json!(hints)));
            }
        }
        if m["reception"] != true {
            let current = json!({"matter_id":mid,"title":m["title"]});
            content.push_str(&format!(
                "\n本条已交给你当前负责的事项 {current}。在这里处理，无需转交给自己。"
            ));
        }
        let relation = if s.precise.len() > 1 || s.waits.len() > 1 {
            "有多个可能归属，需要结合上下文核实。"
        } else if s.precise.len() == 1 && raw["answer_to_self"] == true {
            "对方正在回复你之前的发言。answer_to_my_message 是你发过的原话，只用于理解本次答复。已得到所需结果时可以直接结束，避免相互确认。"
        } else if s.precise.len() == 1 {
            "本条沿已确认的交流继续。"
        } else if s.waits.len() == 1 && d.target.is_some() {
            "本条是对你先前提问的选项答复。当前发言人在此处只有这个事项的一条待答问题匹配。该关联只证明答复对象，不额外授权任何操作。"
        } else if d.target.is_some() {
            "本条与此事项关联，先核对实际内容。"
        } else {
            "本条没有已确认的前序关联。请独立判断它的诉求，上一轮的答复不算对本条的处理。"
        };
        content.push_str(&format!("\n{relation}"));
        event["content"] = content.into();
        let mut event = create_event(c, &b.owner, event)?;
        let message_text = format!(
            "{}\n本次可转交的 event_id 为 {}",
            field(&event, "content")?,
            field(&event, "id")?
        );
        event["content"] = message_text.into();
        save(c, "event", &event)?;
        let eid = field(&event, "id")?;
        c.execute("INSERT INTO chat_receipts(subject,scope,message,audience,peer,anchor,mid,reason,eid,revision,reply_mid) VALUES(?,?,?,?,?,?,?,?,?,?,?)",
          params![b.subject,scope,message,aud,peer,anchor,mid,d.reason,eid,s.revision,mid])?;
        matter::inbox::enqueue(c, &b.owner, &m, &json!({"event_id":eid}))?;
        self.admit_inbox(c, &b.owner, &m, rounds)?;
        let rec = self.matter_receipt_in(c, &b.owner, agent, mid, eid)?;
        next.session = Some(field(&m, "session_id")?.to_owned());
        next.delivery = Some(field(&rec, "delivery_id")?.to_owned());
        Ok(())
    }
}

pub(in crate::store) fn claim(
    c: &Connection,
    owner: &str,
    agent: &str,
    mut m: Value,
    request: &Value,
) -> Result<Value> {
    let mid = field(&m, "matter_id")?.to_owned();
    if c.query_row("SELECT EXISTS(SELECT 1 FROM matter_inbox WHERE owner=? AND agent=? AND mid=? AND consumed=0)",[owner,agent,&mid],|r|r.get::<_,bool>(0))?{
        return Err(invalid("Other input is pending. Start a separate Matter for this event."));
    }
    if c.query_row("SELECT COUNT(DISTINCT anchor) FROM chat_receipts r JOIN chat_bindings b ON r.subject=b.subject WHERE r.mid=? AND b.owner=? AND b.principal=?", params![mid,owner,format!("a:{agent}")], |r|r.get::<_,i64>(0))?>1 {
        return Err(invalid("This reception contains several exchanges. Use placement=separate with this event_id."));
    }
    if c.execute("UPDATE chat_matters SET reception=0 WHERE subject IN (SELECT subject FROM chat_bindings WHERE owner=? AND principal=?) AND mid=? AND reception=1",params![owner,format!("a:{agent}"),mid])?!=1{return Err(StoreError::NotFound);}
    m["reception"] = false.into();
    m["revision"] = json!(m["revision"].as_i64().unwrap_or(0) + 1);
    for (key, limit) in [("title", 256), ("goal", 16384)] {
        let value = field(request, key)?;
        if value.trim().is_empty() || value.contains('\0') || value.chars().count() > limit {
            return Err(invalid("invalid Matter description"));
        }
        m[key] = value.into();
    }
    c.execute(
        "UPDATE matters SET doc=? WHERE owner=? AND agent=? AND mid=?",
        params![m.to_string(), owner, agent, mid],
    )?;
    let sid = field(&m, "session_id")?;
    let mut session = load(c, owner, "session", sid)?;
    session["title"] = m["title"].clone();
    save(c, "session", &session)?;
    Ok(m)
}

pub(in crate::store) fn transfer(
    c: &Connection,
    owner: &str,
    agent: &str,
    sid: &str,
    m: &Value,
    request: &Value,
    new: bool,
) -> Result<()> {
    let eid = field(request, "event_id")?;
    let dest = field(m, "matter_id")?;
    let Some((subject, scope, aud, peer, anchor, message)) = c
        .query_row(
            "SELECT subject,scope,audience,peer,anchor,message FROM chat_receipts WHERE eid=?",
            [eid],
            |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, String>(2)?,
                    r.get::<_, String>(3)?,
                    r.get::<_, String>(4)?,
                    r.get::<_, String>(5)?,
                ))
            },
        )
        .optional()?
    else {
        return Ok(());
    };
    let source = matter::current(c, owner, sid)?.ok_or(StoreError::NotFound)?;
    if source["matter_id"] == dest {
        return Err(invalid("Already in this Matter. Handle the input here."));
    }
    if !c.query_row("SELECT EXISTS(SELECT 1 FROM chat_matters WHERE subject=? AND scope=? AND audience=? AND mid=?)",
        params![subject,scope,aud,field(&source,"matter_id")?],|r|r.get::<_,bool>(0))? || field(m,"agent_id")?!=agent {
        return Err(StoreError::NotFound);
    }
    if new {
        c.execute(
            "INSERT INTO chat_matters(subject,scope,audience,mid,reception) VALUES(?,?,?,?,0)",
            params![subject, scope, aud, dest],
        )?;
        mark_chat_session(c, owner, field(m, "session_id")?)?;
    }
    if !new && !c.query_row("SELECT EXISTS(SELECT 1 FROM chat_matters WHERE subject=? AND scope=? AND audience=? AND mid=? AND reception=0)",
            params![subject,scope,aud,dest],|r|r.get::<_,bool>(0))? {return Err(invalid("Chat transfers must keep the same audience"))}
    // Only one Matter may speak for this input. A split may still assign
    // additional internal work. Never take the reply from another handler
    // or move it after an outbound call started (even on a timeout).
    let moved = request["retain_reply"] != true
        && c.execute(
            "UPDATE chat_receipts SET reply_mid=? WHERE eid=? AND reply_mid=? AND sending=0",
            params![dest, eid, field(&source, "matter_id")?],
        )? == 1;
    if moved && (new || request["continue_exchange"] == true) {
        for key in [anchor, message] {
            link(c, &subject, &scope, &aud, &peer, &key, dest, &json!([]))?;
        }
    }
    Ok(())
}

pub(in crate::store) fn return_address(
    c: &Connection,
    owner: &str,
    entry: &Value,
) -> Result<Option<Value>> {
    let eid = field(entry, "event_id")?;
    let addr=c.query_row("SELECT r.scope,r.peer,r.message FROM chat_receipts r JOIN chat_matters t ON t.subject=r.subject AND t.scope=r.scope AND t.audience=r.audience
        JOIN chat_bindings b ON b.subject=r.subject WHERE r.eid=? AND r.reply_mid=t.mid AND t.mid=? AND b.owner=? AND b.bound=1",
        params![eid,field(entry,"matter_id")?,owner],|r|Ok((r.get::<_,String>(0)?,r.get::<_,String>(1)?,r.get::<_,String>(2)?))).optional()?;
    addr.map(|(scope,peer,msg)|Ok(json!({"scope_id":scope,"author":serde_json::from_str::<Value>(&peer)?,"message_id":msg}))).transpose()
}

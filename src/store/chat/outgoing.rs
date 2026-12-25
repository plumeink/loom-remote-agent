use super::*;
use crate::store::chat::routing::{link, reception};

impl Store {
    pub(crate) fn chat_origin(&self, b: &Binding, run: &Value) -> Result<Option<(String, String)>> {
        self.read(|c| {
            Ok(c.query_row(
                "SELECT t.scope,t.audience FROM chat_matters t JOIN matters m ON t.mid=m.mid
            WHERE t.subject=? AND m.owner=? AND m.agent=? AND m.sid=?",
                params![
                    b.subject,
                    b.owner,
                    b.agent().ok_or(StoreError::NotFound)?,
                    field(run, "session_id")?
                ],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()?)
        })
    }
    pub(crate) fn chat_can_reply(&self, run: &Value) -> Result<bool> {
        if run["chat_input"] != true {
            return Ok(true);
        }
        self.read(|c| {
            Ok(c.query_row(
                "SELECT EXISTS(SELECT 1 FROM chat_receipts WHERE eid=? AND reply_mid=?)",
                [field(run, "chat_event_id")?, field(run, "matter_id")?],
                |r| r.get::<_, bool>(0),
            )?)
        })
    }
    /// Reserve the origin before the network call. This table only contains
    /// addresses and expectations, never the outgoing message or credentials.
    pub(crate) fn prepare_chat_send(
        &self,
        b: &Binding,
        run: &Value,
        scope: &str,
        aud: &str,
        op: &str,
        peers: &[Value],
        args: &Value,
    ) -> Result<Value> {
        self.tx(|c|{
            if let Some(doc)=c.query_row("SELECT doc FROM chat_outgoing WHERE subject=? AND op=?",
                [&b.subject,op],|r|r.get::<_,String>(0)).optional()?{
                let pending:Value=serde_json::from_str(&doc)?;
                if pending["audience"]!=aud || pending["scope"]!=scope {return Err(StoreError::Conflict("Chat recipient changed".into()))}
                return Ok(pending)
            }
            if run["chat_input"]==true && c.execute(
                "UPDATE chat_receipts SET sending=1 WHERE eid=? AND reply_mid=? AND subject=?",
                params![field(run,"chat_event_id")?,field(run,"matter_id")?,b.subject])?!=1{
                return Err(StoreError::Conflict("Another Matter owns this Chat reply".into()));
            }
            let sid=field(run,"session_id")?;
            let current=matter::current(c,&b.owner,sid)?;
            let location=current.as_ref().map(|m|c.query_row("SELECT scope,audience FROM chat_matters WHERE subject=? AND mid=?",
                params![b.subject,m["matter_id"].as_str().unwrap_or("")],|r|Ok((r.get::<_,String>(0)?,r.get::<_,String>(1)?))).optional()).transpose()?.flatten();
            let same=location.as_ref().is_some_and(|(s,_)|s==scope);
            if same && location.as_ref().unwrap().1!=aud {return Err(StoreError::Conflict("Chat audience changed. Recheck the recipients before sending.".into()))}
            let target=if same{current.unwrap()}else if location.is_some(){
                // An outbound delegation can cross audiences. Its replies must have
                // a private destination, never re-open the original group's history.
                let m=matter::bind(c,&b.owner,b.agent().ok_or(StoreError::NotFound)?,&json!({
                    "matter_id":id("matter"),"title":"联络回报","goal":"核对本次联络的答复，保持当前受众范围"}))?;
                mark_chat_session(c,&b.owner,field(&m,"session_id")?)?;
                c.execute("INSERT INTO chat_matters(subject,scope,audience,mid,reception,private_return) VALUES(?,?,?,?,0,1)",
                    params![b.subject,scope,aud,field(&m,"matter_id")?])?;
                m
            }else{reception(c,b,scope,aud)?};
            let mid=field(&target,"matter_id")?;
            let mut causal=Vec::new();
            let mut recipients=peers.to_owned();
            if same && args["new_topic"]!=true {
                let q=c.prepare("SELECT r.anchor,r.message,r.peer FROM chat_receipts r JOIN matter_inbox i ON i.eid=r.eid
                    WHERE r.subject=? AND r.scope=? AND r.audience=? AND i.owner=? AND i.mid=? AND json_extract(i.doc,'$.run_id')=?")?;
                for row in q.query_map(params![b.subject,scope,aud,b.owner,mid,field(run,"id")?],|r|
                    Ok((r.get::<_,String>(0)?,r.get::<_,String>(1)?,r.get::<_,String>(2)?)))?{
                    let (anchor,msg,peer)=row?;
                    if let Some(x)=args["continue_from"].as_str() {
                        if x!=msg {continue}
                    } else if let Some(x)=args["reply_to"].as_str() && x!=msg {continue}
                    if !peers.is_empty() && !peers.iter().any(|p|p.to_string()==peer){continue}
                    if !causal.contains(&anchor){causal.push(anchor);}
                    // A plain group response does not have to mention the
                    // interlocutor again for their next quote to find us.
                    if peers.is_empty() {
                        let actor:Value=serde_json::from_str(&peer)?;
                        if !recipients.contains(&actor){recipients.push(actor);}
                    }
                }
            }
            if args.get("continue_from").is_some() && causal.len()!=1 {
                return Err(StoreError::Invalid("Choose a single current input in this conversation".into()))
            }
            let answers=args.get("expected_answers").cloned().unwrap_or_else(||json!([]));
            if answers.as_array().is_some_and(|a|!a.is_empty()) && peers.is_empty(){
                return Err(StoreError::Invalid("Group questions with expected answers require an explicit mention".into()))
            }
            if causal.len()>1 {
                return Err(StoreError::Invalid("Several inputs are active. Choose continue_from or explicitly start a new topic.".into()));
            }
            let origin=location.as_ref().and_then(|_|run["matter_id"].as_str());
            let mut doc=json!({"mid":mid,"scope":scope,"audience":aud,"peers":recipients,"answers":answers,"origin_mid":origin,"op":op,"created":now(c)?});
            if causal.len()==1 {doc["continuation_of"]=json!(causal[0]);}
            c.execute("INSERT INTO chat_outgoing(subject,scope,op,doc) VALUES(?,?,?,?)",params![b.subject,scope,op,doc.to_string()])?;
            Ok(doc)
        })
    }
    pub(crate) fn pending_chat_sends(&self, b: &Binding, scope: &str) -> Result<Vec<Value>> {
        self.read(|c|fetch_many(c,"SELECT doc FROM chat_outgoing WHERE subject=? AND scope=? AND json_extract(doc,'$.message') IS NULL AND CAST(json_extract(doc,'$.created') AS BIGINT)>? ORDER BY CAST(json_extract(doc,'$.created') AS BIGINT) DESC",params![b.subject,scope,now(c)?-30*86400]))
    }
    pub(crate) fn finish_chat_send(&self, b: &Binding, doc: &Value, receipt: &Value) -> Result<()> {
        let scope = field(doc, "scope")?;
        let msg = field(receipt, "message_id")?;
        if receipt["scope_id"] != scope {
            return Err(StoreError::Invalid("Chat receipt changed scope".into()));
        }
        self.tx(|c|{
            let mut done=doc.clone();
            done["message"]=msg.into();
            if c.execute("UPDATE chat_outgoing SET doc=? WHERE subject=? AND op=? AND doc=? AND json_extract(doc,'$.message') IS NULL",
                params![done.to_string(),b.subject,field(doc,"op")?,doc.to_string()])?==0{
                let saved:String=c.query_row("SELECT doc FROM chat_outgoing WHERE subject=? AND op=?",params![b.subject,field(doc,"op")?],|r|r.get(0))?;
                if saved!=done.to_string(){return Err(StoreError::Conflict("Chat operation has a different receipt".into()))}
                return Ok(())
            }
            for peer in doc["peers"].as_array().ok_or(StoreError::NotFound)?{
                link(c,&b.subject,scope,field(doc,"audience")?,&peer.to_string(),msg,field(doc,"mid")?,&doc["answers"])?;
            }
            Ok(())
        })
    }
}

impl Store {
    pub(crate) fn chat_sent_to(
        &self,
        b: &Binding,
        scope: &str,
        aud: &str,
        key: &str,
        peer: &Value,
    ) -> Result<bool> {
        self.read(|c|Ok(c.query_row("SELECT EXISTS(SELECT 1 FROM chat_links WHERE subject=? AND scope=? AND audience=? AND peer=? AND anchor=? AND expires>?)",params![b.subject,scope,aud,peer.to_string(),key,now(c)?],|r|r.get::<_,bool>(0))?))
    }
    pub(crate) fn chat_expects(
        &self,
        b: &Binding,
        scope: &str,
        aud: &str,
        msg: &Value,
    ) -> Result<bool> {
        self.read(|c|{
            let text=msg["content"].as_str().unwrap_or("").trim();
            let q=c.prepare("SELECT answers FROM chat_links WHERE subject=? AND scope=? AND audience=? AND peer=? AND answers<>'[]' AND expires>? LIMIT 65")?;
            let rows=q.query_map(params![b.subject,scope,aud,msg["author"].to_string(),now(c)?],|r|r.get::<_,String>(0))?;
            for row in rows {if serde_json::from_str::<Vec<String>>(&row?)?.iter().any(|x|x.trim()==text){return Ok(true)}}
            Ok(false)
        })
    }
}

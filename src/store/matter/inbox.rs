use super::*;
use unicode_segmentation::UnicodeSegmentation;

fn parts(m: &Value) -> Result<(&str, &str, &str)> {
    Ok((
        field(m, "agent_id")?,
        field(m, "matter_id")?,
        field(m, "session_id")?,
    ))
}
fn row(c: &Connection, owner: &str, agent: &str, mid: &str, eid: &str) -> Result<Option<Value>> {
    let doc: Option<String> = c
        .query_row(
            "SELECT doc FROM matter_inbox WHERE owner=? AND agent=? AND mid=? AND eid=?",
            [owner, agent, mid, eid],
            |r| r.get(0),
        )
        .optional()?;
    Ok(doc.map(|d| serde_json::from_str(&d)).transpose()?)
}
pub(super) fn receipt(
    c: &Connection,
    owner: &str,
    agent: &str,
    mid: &str,
    eid: &str,
) -> Result<Value> {
    let mut v = row(c, owner, agent, mid, eid)?.ok_or(StoreError::NotFound)?;
    for key in [
        "instruction",
        "evidence_refs",
        "attention",
        "stamp",
        "chars",
    ] {
        v.as_object_mut().unwrap().remove(key);
    }
    Ok(v)
}
fn advance(c: &Connection, owner: &str, agent: &str, mid: &str) -> Result<i64> {
    Ok(c.query_row("UPDATE matters SET position_id=position_id+1 WHERE owner=? AND agent=? AND mid=? RETURNING position_id",[owner,agent,mid],|r| r.get(0))?)
}
fn validate_mark(body: &Value) -> Result<()> {
    if let Some(mark) = body.get("attention") {
        keys(mark, &["note"])?;
        if let Some(note) = mark.get("note") {
            let s = note
                .as_str()
                .ok_or_else(|| invalid("attention.note must be text"))?;
            if s.len() > 4096 || s.contains('\0') || s.graphemes(true).take(16).count() > 15 {
                return Err(invalid("attention.note must be at most 15 graphemes"));
            }
        }
    }
    Ok(())
}

pub(in crate::store) fn enqueue(
    c: &Connection,
    owner: &str,
    m: &Value,
    request: &Value,
) -> Result<()> {
    enqueue_input(c, owner, m, request, None)
}
pub(super) fn enqueue_input(
    c: &Connection,
    owner: &str,
    m: &Value,
    request: &Value,
    reserved_delivery: Option<&str>,
) -> Result<()> {
    keys(
        request,
        &[
            "event_id",
            "source_session_id",
            "instruction",
            "attention",
            "evidence_refs",
            "expected_revision",
            "expected_session_id",
        ],
    )?;
    let (agent, mid, sid) = parts(m)?;
    let eid = field(request, "event_id")?;
    let event = load(c, owner, "event", eid)?;
    // Both the public inbox API and the model tools use this entry point.
    // The persisted receipt is authoritative. An event source string is not.
    let chat_input = if event["source"] == "chat" {
        let target = c
            .query_row(
                "SELECT r.mid FROM chat_receipts r
            JOIN chat_matters t ON t.subject=r.subject AND t.scope=r.scope AND t.audience=r.audience
            JOIN chat_bindings b ON b.subject=r.subject
            WHERE r.eid=? AND t.mid=? AND b.owner=? AND b.principal=? AND b.bound=1",
                params![eid, mid, owner, format!("a:{agent}")],
                |r| r.get::<_, String>(0),
            )
            .optional()?;
        match target {
            Some(original) if original == mid || request.get("source_session_id").is_some() => true,
            _ if c.query_row(
                "SELECT EXISTS(SELECT 1 FROM chat_receipts WHERE eid=?)",
                [eid],
                |r| r.get::<_, bool>(0),
            )? =>
            {
                return Err(StoreError::NotFound);
            }
            _ => false,
        }
    } else {
        false
    };
    validate_mark(request)?;
    let marked = request.get("attention").is_some();
    let instruction = if request.get("source_session_id").is_some() {
        let from = field(request, "source_session_id")?;
        let source = load(c, owner, "session", from)?;
        if from == sid
            || source["agent_id"] != agent
            || !c.query_row(
                "SELECT EXISTS(SELECT 1 FROM objects WHERE owner=? AND kind='delivery' AND parent=?
             AND json_extract(doc,'$.session_id')=? AND json_extract(doc,'$.status')='processed')",
                [owner, eid, from],
                |r| r.get::<_, bool>(0),
            )?
        {
            return Err(StoreError::NotFound);
        }
        if let Some(refs) = request.get("evidence_refs") {
            let refs = refs
                .as_array()
                .filter(|r| r.len() <= 32)
                .ok_or_else(|| invalid("invalid evidence_refs"))?;
            for item in refs {
                let evidence = item
                    .as_str()
                    .ok_or_else(|| invalid("expected evidence Event ID"))?;
                if !c.query_row("SELECT EXISTS(SELECT 1 FROM history WHERE owner=? AND session=? AND json_extract(doc,'$.event_id')=?)",[owner,from,evidence],|r|r.get::<_,bool>(0))? {
                    return Err(StoreError::NotFound)
                }
            }
        }
        Some(text(request, "instruction", 16384)?)
    } else {
        if reserved_delivery.is_some() {
            if event["source"] != "loom"
                || event["type"] != "context.joined"
                || event["matter_id"] != mid
                || event["agent_id"] != agent
            {
                return Err(StoreError::NotFound);
            }
        } else if request.get("instruction").is_some()
            || request.get("evidence_refs").is_some()
            || event["source"] == "loom"
        {
            return Err(invalid(
                "expected a direct external message or a verified transfer",
            ));
        }
        if reserved_delivery.is_none() && delivery::event_content(&event).is_null() {
            return Err(invalid("missing message content"));
        }
        None
    };

    if let Some(mut entry) = row(c, owner, agent, mid, eid)? {
        if entry["source_session_id"] != request["source_session_id"] {
            return Err(conflict("source Session mismatch"));
        }
        if request.get("expected_revision").is_some()
            && instruction.is_some()
            && (entry["instruction"] != request["instruction"]
                || entry["evidence_refs"]
                    != request.get("evidence_refs").cloned().unwrap_or(json!([])))
        {
            return Err(conflict(
                "the transfer was already bound to a different instruction",
            ));
        }
        // A later notification never replaces content or transfers an accepted item again.
        if marked && entry["state"] == "queued" && entry.get("attention").is_none() {
            let stamp = advance(c, owner, agent, mid)?;
            entry["attention"] = request["attention"].clone();
            entry["marked"] = true.into();
            entry["stamp"] = stamp.into();
            c.execute("UPDATE matter_inbox SET marked=1,stamp=?,doc=? WHERE owner=? AND agent=? AND mid=? AND eid=? AND consumed=0",
                params![stamp,entry.to_string(),owner,agent,mid,eid])?;
        }
        return Ok(());
    }
    if request
        .get("expected_revision")
        .is_some_and(|expected| expected != &m["revision"])
    {
        return Err(conflict("Matter revision has changed"));
    }
    if request
        .get("expected_session_id")
        .is_some_and(|expected| expected != &m["session_id"])
    {
        return Err(conflict("Matter Session changed"));
    }
    if let Some(source) = request["source_session_id"].as_str() {
        ensure_current(c, owner, source)?;
    }
    let ordinal: i64 = c.query_row(
        "SELECT COALESCE(MAX(ordinal),0)+1 FROM matter_inbox WHERE owner=? AND agent=? AND mid=?",
        [owner, agent, mid],
        |r| r.get(0),
    )?;
    let stamp = advance(c, owner, agent, mid)?;
    let did = reserved_delivery
        .map(str::to_owned)
        .unwrap_or_else(|| id("del"));
    let target = json!({"agent_id":agent,"session_id":sid});
    create(
        c,
        owner,
        "delivery",
        &did,
        Some(eid),
        json!({"target":target,"session_id":sid,"matter_id":mid,
        "matter_revision":m["revision"],"event_id":eid,"action":"enqueue","status":"queued","received":true,"seq":ordinal}),
    )?;
    emit(
        c,
        owner,
        "delivery.received",
        json!({"delivery_id":did,"target":target,"source_event_id":eid}),
    )?;
    let content = delivery::event_content(&event);
    let chars = instruction.or_else(|| content.as_str()).map_or_else(
        || {
            content
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(|p| p["text"].as_str())
                .map(|v| v.chars().count())
                .sum()
        },
        |s| s.chars().count(),
    );
    let mut entry = json!({"agent_id":agent,"matter_id":mid,"session_id":sid,"event_id":eid,"delivery_id":did,"seq":ordinal,
        "state":"queued","marked":marked,"stamp":stamp,"chars":chars,"matter_revision":m["revision"]});
    if chat_input {
        entry["chat_input"] = true.into();
    }
    if marked {
        entry["attention"] = request["attention"].clone()
    }
    if reserved_delivery.is_some() {
        entry["context_join_id"] = event["join_id"].clone();
    }
    if let Some(goal) = instruction {
        entry["instruction"] = goal.into();
        entry["source_session_id"] = request["source_session_id"].clone();
        entry["evidence_refs"] = request.get("evidence_refs").cloned().unwrap_or(json!([]));
    }
    c.execute("INSERT INTO matter_inbox(owner,agent,mid,eid,ordinal,stamp,marked,doc) VALUES(?,?,?,?,?,?,?,?)",
        params![owner,agent,mid,eid,ordinal,stamp,i64::from(marked),entry.to_string()])?;
    Ok(())
}
fn projection(c: &Connection, owner: &str, entry: &Value) -> Result<Value> {
    let eid = field(entry, "event_id")?;
    let mut event = load(c, owner, "event", eid)?;
    if let Some(goal) = entry.get("instruction") {
        let content = json!({"instruction":goal,"source_session_id":entry["source_session_id"],"event_id":eid,
            "evidence_refs":entry["evidence_refs"],"matter_id":entry["matter_id"]});
        // Release remains the host's responsibility after a transfer. Do not
        // copy the source Matter's private context into this projection.
        let address = super::super::chat::return_address(c, owner, entry)?;
        let hosted = event["context_join_gate"] == true;
        event = json!({"id":eid,"event_id":eid,"type":"matter.transfer","source":"loom","owner":owner,
            "source_session_id":entry["source_session_id"],"content":format!("[Internal transfer] {content}")});
        if let Some(address) = address {
            event["content"] = json!(format!(
                "[Internal transfer] {content}\nChat return address {address}"
            ));
            event["chat_address"] = address;
        } else if entry["chat_input"] == true {
            event["content"] = json!(format!(
                "[Internal transfer] {content}
仅内部办理。对外回复由其他事项负责。"
            ));
        }
        if hosted {
            event["context_join_gate"] = json!(true);
        }
    } else if event["source"] == "loom" && event["type"] == "context.joined" {
        event = forks::result_input(c, owner, event)?;
    } else {
        event["content"] = delivery::event_content(&event);
    }
    Ok(event)
}
fn consume(c: &Connection, owner: &str, mut entry: Value, rid: &str) -> Result<()> {
    entry["state"] = "accepted".into();
    entry["run_id"] = rid.into();
    let n=c.execute("UPDATE matter_inbox SET consumed=1,claim=NULL,doc=? WHERE owner=? AND agent=? AND mid=? AND eid=? AND consumed=0",
        params![entry.to_string(),owner,field(&entry,"agent_id")?,field(&entry,"matter_id")?,field(&entry,"event_id")?])?;
    if n != 1 {
        return Err(conflict("Matter item was already consumed"));
    }
    Ok(())
}
pub(super) fn append(
    c: &Connection,
    owner: &str,
    run: &mut Value,
    entry: Value,
    position: usize,
) -> Result<()> {
    let did = field(&entry, "delivery_id")?;
    let event = projection(c, owner, &entry)?;
    let eid = field(&entry, "event_id")?;
    let mut receipt = load(c, owner, "delivery", did)?;
    let sid = field(run, "session_id")?;
    if entry["session_id"] != sid
        || entry["agent_id"] != run["agent_id"]
        || receipt["status"] != "queued"
    {
        return Err(conflict("Inbox recipient changed"));
    }
    let rid = field(run, "id")?;
    receipt["status"] = "processed".into();
    receipt["run_id"] = json!(rid);
    save(c, "delivery", &receipt)?;
    append_history(
        c,
        owner,
        sid,
        did,
        &delivery::input_item(&event, did, Some(rid)),
    )?;
    emit(
        c,
        owner,
        "run.input_received",
        json!({"run_id":rid,"session_id":sid,"delivery_id":did}),
    )?;
    run["input_positions"][eid] = position.into();
    run["inputs"]
        .as_array_mut()
        .ok_or_else(|| invalid("invalid Run inputs"))?
        .push(event);
    consume(c, owner, entry, field(run, "id")?)
}
impl Store {
    pub(in crate::store) fn admit_inbox(
        &self,
        c: &Connection,
        owner: &str,
        m: &Value,
        max_rounds: Option<u64>,
    ) -> Result<bool> {
        let (agent, mid, sid) = parts(m)?;
        if active(c, owner, sid)? {
            return Ok(false);
        }
        if !m["model_override"].is_null()
            && !models::available(
                self.catalog.as_ref(),
                &prompt::agent_for_run(c, owner, agent, None)?.0,
                m,
            )
        {
            // Leave the original entry unread until the host supplies a
            // permitted route. Do not open an empty or billable fallback Run.
            return Ok(false);
        }
        // An abandoned pull has no consumer after its old Run terminated.
        let batch = fetch_many(
            c,
            "SELECT doc FROM matter_inbox WHERE owner=? AND agent=? AND mid=? AND consumed=0 ORDER BY ordinal LIMIT 32",
            [owner, agent, mid],
        )?;
        let mut items = batch.into_iter();
        let Some(first) = items.next() else {
            return Ok(false);
        };
        let receipt = load(c, owner, "delivery", field(&first, "delivery_id")?)?;
        if receipt["status"] != "queued" || receipt["session_id"] != sid {
            return Err(conflict("invalid Inbox delivery"));
        }
        let input = projection(c, owner, &first)?;
        let accepted = delivery::apply_delivery(
            self.catalog.as_ref(),
            c,
            owner,
            field(&first, "event_id")?,
            json!({"target":receipt["target"],"action":"start_run","agent_snapshot":{"_max_rounds":max_rounds}}),
            None,
            delivery::Admission::Inbox(&receipt, &input),
        )?;
        let rid = field(&accepted, "run_id")?;
        let dedicated = first["chat_input"] == true
            || first["context_join_id"].is_string()
            || input["source"] == "chat"
            || input["chat_address"].is_object();
        let chat_input = first["chat_input"]==true && c.query_row(
            "SELECT EXISTS(SELECT 1 FROM chat_receipts r JOIN chat_matters t ON r.subject=t.subject AND r.scope=t.scope AND r.audience=t.audience WHERE r.eid=? AND t.mid=?)",
            params![field(&first,"event_id")?,mid],|r|r.get::<_,bool>(0))?;
        let chat_event = first["event_id"].clone();
        consume(c, owner, first, rid)?;
        let mut run = load(c, owner, "run", rid)?;
        // A continuation has a distinct delivery obligation. Never combine it
        // with fresh input or let an unrelated busy Run claim it as a pull.
        for entry in items
            .take_while(|e| !dedicated && e["context_join_id"].is_null() && e["chat_input"] != true)
        {
            append(c, owner, &mut run, entry, 0)?;
        }
        if chat_input {
            run["chat_input"] = true.into();
            run["chat_event_id"] = chat_event;
            run["chat_has_targets"]=json!(c.query_row(
                "SELECT EXISTS(SELECT 1 FROM chat_receipts r JOIN chat_matters t ON r.subject=t.subject
                 AND r.scope=t.scope AND r.audience=t.audience WHERE r.eid=? AND t.mid<>?
                 AND t.reception=0 AND t.private_return=0)",params![field(&run,"chat_event_id")?,mid],|r|r.get::<_,bool>(0))?);
        }
        run["matter_id"] = m["matter_id"].clone();
        run["matter_revision"] = m["revision"].clone();
        save(c, "run", &run)?;
        Ok(true)
    }
    pub fn deliver_waiting_matters(&self, max_rounds: Option<u64>) -> Result<usize> {
        let candidates=self.read(|c|{
            // Advance past unavailable models too. Otherwise 32 blocked inboxes
            // at the start of a page could starve every later Session indefinitely.
            let mut cursor=self.matter_cursor.lock().map_err(|_|StoreError::Storage("matter scan cursor poisoned".into()))?;
            let q=c.prepare("SELECT m.owner,m.agent,m.mid,m.sid FROM matters m WHERE m.sid>? AND EXISTS(
                SELECT 1 FROM matter_inbox i WHERE i.owner=m.owner AND i.agent=m.agent AND i.mid=m.mid AND i.consumed=0)
                AND NOT EXISTS(SELECT 1 FROM objects o WHERE o.owner=m.owner AND o.kind='run' AND o.parent=m.sid
                    AND json_extract(o.doc,'$.status') NOT IN ('completed','failed','cancelled')) ORDER BY m.sid LIMIT 32")?;
            let rows=q.query_map([cursor.as_str()],|r|Ok((r.get::<_,String>(0)?,r.get::<_,String>(1)?,r.get::<_,String>(2)?,r.get::<_,String>(3)?)))?
                .collect::<std::result::Result<Vec<_>,_>>()?;
            *cursor=if rows.len()==32 {rows[31].3.clone()} else {String::new()};
            Ok(rows)
        })?;
        let mut count = 0;
        for (owner, agent, mid, _) in candidates {
            let result = self
                .tx(|c| self.admit_inbox(c, &owner, &lookup(c, &owner, &agent, &mid)?, max_rounds));
            match result {
                Ok(true) => count += 1,
                Err(e) => eprintln!("Matter {mid} admission deferred: {e}"),
                _ => {}
            }
        }
        Ok(count)
    }
}

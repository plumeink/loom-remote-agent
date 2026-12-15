use super::NoteStore;
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::{collections::HashMap, io};

fn is_receipt(message: &Value) -> bool {
    // Host session_control records have a source event, never a tool result.
    message["source"] == "tool_evidence"
        || (message["role"] == "tool" && message.get("source_event_id").is_none())
}

fn add_texts<'a>(message: &'a mut Value, texts: &mut Vec<&'a mut String>) {
    match message.get_mut("content") {
        Some(Value::String(text)) => texts.push(text),
        Some(Value::Array(parts)) => {
            for part in parts {
                if let Some(Value::String(text)) = part.get_mut("text") {
                    texts.push(text);
                }
            }
        }
        _ => {}
    }
}

// Cost inside a JSON string, including escapes. Never split a UTF-8 scalar.
fn cost(ch: char) -> usize {
    match ch {
        '"' | '\\' | '\n' | '\r' | '\t' | '\u{8}' | '\u{c}' => 2,
        '\0'..='\u{1f}' => 6,
        _ => ch.len_utf8(),
    }
}

fn prefix(text: &str, mut bytes: usize) -> &str {
    for (at, ch) in text.char_indices() {
        if cost(ch) > bytes {
            return &text[..at];
        }
        bytes -= cost(ch);
    }
    text
}

fn suffix(text: &str, mut bytes: usize) -> &str {
    for (at, ch) in text.char_indices().rev() {
        if cost(ch) > bytes {
            return &text[at + ch.len_utf8()..];
        }
        bytes -= cost(ch);
    }
    text
}

fn batch_key(message: &Value, decision: usize) -> Value {
    message
        .get("source_batch")
        .cloned()
        .unwrap_or_else(|| Value::from(decision))
}

pub(crate) fn is_note_page(page: &Value) -> bool {
    page.get("next_cursor").is_some()
        && page["size_bytes"].is_u64()
        && page["line_count"].is_u64()
        && page["note_ref"]
            .as_str()
            .is_some_and(|r| r.starts_with("note:"))
}

/// Apply one allowance to a parallel tool batch, including stored and
/// asynchronous projections. Small receipts release unused space to larger
/// ones. Never mutate the ToolCall, transcript, image or provider call ID.
pub(crate) fn bound_tool_results(
    messages: &mut [Value],
    limit: usize,
    threshold: usize,
    notes: &NoteStore,
    session: &str,
) -> io::Result<()> {
    // A live assistant decision starts a new batch. Session history stores
    // the original Run and step instead of a provider-native assistant pair.
    // An interleaved user input does not grant another allowance.
    let mut batches = HashMap::new();
    let mut decision = 0;
    for message in messages {
        if message["role"] == "assistant" {
            decision += 1;
        }
        if is_receipt(message) {
            let key = batch_key(message, decision);
            add_texts(message, batches.entry(key).or_default());
        }
    }
    for mut fields in batches.into_values() {
        let mut remaining = limit / 8;
        fields.sort_by_cached_key(|text| text.chars().map(cost).sum::<usize>());
        let count = fields.len();
        for (index, text) in fields.into_iter().enumerate() {
            let mut cap = (remaining / (count - index)).saturating_sub(2);
            let body = text.strip_prefix("Stored tool result: ").unwrap_or(text);
            let over_budget = prefix(text, cap).len() < text.len();
            // Old ToolCalls and frozen continuations can predate storage
            // thresholds. Bound each one independently of the batch budget.
            if over_budget || body.len() > threshold {
                // A saved Code Mode child and its parent may both contain
                // the same page. Never externalize an existing Note page
                // as a new Note when replaying a smaller history allowance.
                let saved = body
                    .contains("\"note_ref\"")
                    .then(|| serde_json::from_str::<Value>(body).ok())
                    .flatten()
                    .filter(|v| {
                        is_note_page(v)
                            || (v["note_ref"]
                                .as_str()
                                .is_some_and(|r| r.starts_with("note:"))
                                && v["created_at"].is_string()
                                && v["line_count"].is_u64()
                                && v.get("preview").is_some()
                                && v.get("content").is_none()
                                && v.get("structuredContent").is_none())
                    });
                if !over_budget && (saved.is_some() || body.starts_with("[truncated; read_note ")) {
                    remaining = remaining.saturating_sub(2 + text.chars().map(cost).sum::<usize>());
                    continue;
                }
                if body.len() > threshold {
                    cap = cap.min(512);
                }
                let reference = match saved.as_ref().and_then(|v| v["note_ref"].as_str()) {
                    Some(reference) => reference.to_owned(),
                    None => notes.receipt_note(session, body)?,
                };
                let marker = format!("[truncated; read_note {reference}]\n");
                let marker_cost = marker.chars().map(cost).sum::<usize>();
                *text = if marker_cost <= cap {
                    format!("{marker}{}", prefix(text, cap - marker_cost))
                } else {
                    prefix("[truncated]", cap).to_owned()
                };
            }
            remaining = remaining.saturating_sub(2 + text.chars().map(cost).sum::<usize>());
        }
    }
    Ok(())
}

/// Try a temporary projection of *old* tool evidence before paying for a
/// summary. The caller has already checked read_note access and selected a
/// balanced range. Leave the original messages and all checkpoints intact.
pub(crate) fn fit_receipts(
    messages: &[Value],
    (start, end): (usize, usize),
    limit: usize,
    notes: &NoteStore,
    session: &str,
) -> io::Result<Option<Vec<Value>>> {
    let mut remaining = super::input_bytes(messages).saturating_sub(limit);
    if remaining == 0 || start >= end || end > messages.len() {
        return Ok(None);
    }
    let mut decision = 0;
    let mut calls: &[Value] = &[];
    let mut latest = Value::Null;
    let mut candidates = Vec::new();
    for (i, m) in messages.iter().enumerate() {
        if m["role"] == "assistant" {
            decision += 1;
            calls = m["tool_calls"].as_array().map_or(&[], Vec::as_slice);
        }
        if !is_receipt(m) {
            continue;
        }
        latest = batch_key(m, decision);
        if !(start..end).contains(&i)
            || m["context_protected"] == true
            || m["tool_id"] == "read_note"
            || calls.iter().any(|c| {
                c["id"] == m["tool_call_id"]
                    && matches!(
                        c["function"]["name"].as_str(),
                        Some("read_note" | "read_unote")
                    )
            })
        {
            continue;
        }
        // Keep image captions, control pairs and structured parts together.
        if let Some(text) = m["content"].as_str() {
            candidates.push((i, latest.clone(), text));
        }
    }

    // Plan edits first. A failed fit must not publish a pile of useless Notes.
    // receipt_note returns a SHA-256 content address, independent of the body size.
    let reference_size = "note::receipt-".len() + session.len() + 64;
    let size = |s: &str| s.chars().map(cost).sum::<usize>();
    let gap = "\n[…]\n";
    let mut edits = Vec::new();
    for (i, batch, text) in candidates {
        if batch == latest {
            continue;
        }
        let body = if messages[i]["source"] == "tool_evidence" {
            text.strip_prefix("Stored tool result: ").unwrap_or(text)
        } else {
            text
        };
        let (reference, preview) = match body
            .strip_prefix("[truncated; read_note ")
            .and_then(|s| s.split_once("]\n"))
        {
            Some((reference, preview)) if reference.starts_with(&format!("note:{session}:")) => {
                (Some(reference), preview)
            }
            _ if body.contains("note_ref") || body.contains("[truncated; read_note ") => continue,
            _ => (None, body),
        };
        if preview.contains("note_ref") && preview.contains("next_cursor") {
            continue;
        }
        let before = size(text);
        let label = &text[..text.len() - body.len()];
        let overhead = size("[truncated; read_note ]\n")
            + reference.map_or(reference_size, size)
            + size(label)
            + size(gap);
        // Leave at least 256 encoded bytes on either side. If only a few
        // bytes are missing, retain more of this receipt and stop there.
        let keep = before.saturating_sub(remaining + overhead).max(512);
        if before <= overhead + keep {
            continue;
        }
        let head = prefix(preview, keep / 2);
        let tail = suffix(preview, keep - keep / 2);
        remaining = remaining.saturating_sub(before - overhead - size(head) - size(tail));
        edits.push((i, reference, body, label, head, tail));
        if remaining == 0 {
            break;
        }
    }
    if remaining != 0 {
        return Ok(None);
    }
    let mut result = messages.to_vec();
    for (i, reference, body, label, head, tail) in edits {
        let reference = match reference {
            Some(existing) => existing.to_owned(),
            None => notes.receipt_note(session, body)?,
        };
        result[i]["content"] = Value::String(format!(
            "[truncated; read_note {reference}]\n{label}{head}{gap}{tail}"
        ));
    }
    Ok((super::input_bytes(&result) <= limit).then_some(result))
}

/// A summary needs the outcome and Note reference, not a second copy of
/// every large preview. Include a digest so replay still checks the tail.
pub(super) fn shorten_summary_receipts(messages: &mut [Value]) {
    let mut texts = Vec::new();
    for message in messages.iter_mut().filter(|m| is_receipt(m)) {
        add_texts(message, &mut texts);
    }
    for text in texts {
        if !text.starts_with("[truncated; read_note note:") {
            continue;
        }
        let head = prefix(text, 2048);
        if head.len() < text.len() {
            *text = format!(
                "{head}\n[truncated sha256={:x}]",
                Sha256::digest(text.as_bytes())
            );
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::context::input_bytes;
    use serde_json::json;

    #[test]
    fn storage_threshold_does_not_create_notes_of_notes() {
        let temp = tempfile::tempdir().unwrap();
        let notes = NoteStore::new(temp.path());
        let mut saved = json!(notes.externalize("s", "call", 0, "data", "x").unwrap());
        saved["preview"] = json!("x");
        let mut messages = [json!({"role":"tool","content":saved.to_string()})];
        bound_tool_results(&mut messages, 32000, 100, &notes, "s").unwrap();
        assert_eq!(messages[0]["content"], saved.to_string());
        assert_eq!(notes.search("s", None, None, 10).unwrap().items.len(), 1);
    }

    #[test]
    fn temporary_fit_saves_exact_old_evidence_and_keeps_the_last_batch() {
        let temp = tempfile::tempdir().unwrap();
        let notes = NoteStore::new(temp.path());
        let body = format!("START{}FINAL_ERROR", "\n蓝🍎\\\"\0".repeat(500));
        let messages = vec![
            json!({"role":"user","content":body}),
            json!({"role":"user","source":"tool_evidence","source_batch":["r",9],"content":body}),
            json!({"role":"user","source":"tool_evidence","source_batch":["r",7],
                   "content":format!("Stored tool result: {body}")}),
            json!({"role":"user","source":"tool_evidence","source_batch":["r",8],"content":body}),
            json!({"role":"user","source":"tool_evidence","source_batch":["r",9],"content":body}),
            json!({"role":"user","content":"latest input"}),
        ];
        let before = messages.clone();
        let limit = input_bytes(&messages) - 1700;
        assert!(
            fit_receipts(&messages, (0, 4), 1, &notes, "s")
                .unwrap()
                .is_none()
        );
        assert!(notes.search("s", None, None, 10).unwrap().items.is_empty());
        let fitted = fit_receipts(&messages, (0, 4), limit, &notes, "s")
            .unwrap()
            .unwrap();
        assert_eq!(messages, before);
        assert!(input_bytes(&fitted) <= limit);
        assert_eq!(messages[..2], fitted[..2]);
        assert_eq!(messages[3..], fitted[3..]);
        let preview = fitted[2]["content"].as_str().unwrap();
        assert!(preview.contains("Stored tool result: START"));
        assert!(preview.ends_with("FINAL_ERROR"));
        let items = notes.search("s", None, None, 10).unwrap().items;
        assert_eq!(items.len(), 1);
        assert!(preview.contains(&items[0].note_ref));
        let saved = notes
            .read("s", &items[0].note_ref, None, None, body.len())
            .unwrap();
        assert_eq!(saved.body.unwrap(), body);
    }

    #[test]
    fn temporary_fit_reuses_note_and_skips_pages_and_protected_items() {
        let temp = tempfile::tempdir().unwrap();
        let notes = NoteStore::new(temp.path());
        let body = "abc".repeat(1000);
        let reference = notes.write("s", "existing", &body).unwrap().note_ref;
        let messages = vec![
            json!({"role":"assistant","tool_calls":[{"id":"a","function":{"name":"read_note"}}]}),
            json!({"role":"tool","tool_call_id":"a","content":body}),
            json!({"role":"tool","tool_call_id":"b","context_protected":true,"content":body}),
            json!({"role":"user","source":"tool_evidence","content":format!("Stored tool result: {}",
                json!({"note_ref":reference,"next_cursor":"resume","body":body}))}),
            json!({"role":"tool","source_event_id":"control","content":body}),
            json!({"role":"user","source":"tool_evidence","content":[{"type":"image_url","image_url":{"url":body}}]}),
            json!({"role":"tool","tool_call_id":"c","content":format!("[truncated; read_note {reference}]\n{body}")}),
            json!({"role":"assistant","tool_calls":[{"id":"d"},{"id":"e"}]}),
            json!({"role":"tool","tool_call_id":"d","content":body}),
            json!({"role":"tool","tool_call_id":"e","content":body}),
        ];
        let limit = input_bytes(&messages) - 1000;
        let fitted = fit_receipts(&messages, (0, 9), limit, &notes, "s")
            .unwrap()
            .unwrap();
        assert_eq!(messages[..6], fitted[..6]);
        assert_eq!(messages[7..], fitted[7..]);
        assert!(
            fitted[6]["content"]
                .as_str()
                .unwrap()
                .starts_with(&format!("[truncated; read_note {reference}]\n"))
        );
        assert!(input_bytes(&fitted) <= limit);
        assert!(
            fit_receipts(&messages, (0, 6), limit, &notes, "s")
                .unwrap()
                .is_none()
        );
        assert!(
            fit_receipts(&messages, (0, 10), 10, &notes, "s")
                .unwrap()
                .is_none()
        );
        assert_eq!(notes.search("s", None, None, 10).unwrap().items.len(), 1);
    }

    #[test]
    fn clip_escaped_text_only_within_the_originating_batch() {
        let temp = tempfile::tempdir().unwrap();
        let notes = NoteStore::new(temp.path());
        let body = "\r\n\\\"\t\0蓝🍎".repeat(2000);
        let user = json!({"role":"user", "content":body});
        let control = json!({"role":"tool","source_event_id":"control","content":body});
        let mut messages = vec![
            json!({"role":"assistant","tool_calls":[{"id":"a"},{"id":"b"}]}),
            json!({"role":"tool","tool_call_id":"a","content":body}),
            user.clone(),
            json!({"role":"tool","tool_call_id":"b","content":"ok"}),
            control.clone(),
            json!({"role":"user","source":"tool_evidence","source_batch":["r",2],
                "content":[{"type":"text","text":body},{"type":"image_url","image_url":{"url":"image"}}]}),
            json!({"role":"user","source":"tool_evidence","source_batch":["r",3],"content":"x".repeat(900)}),
            user.clone(),
            json!({"role":"user","source":"tool_evidence","source_batch":["r",2],"content":body}),
        ];
        bound_tool_results(&mut messages, 8192, usize::MAX, &notes, "s").unwrap();
        assert_eq!(messages[2], user);
        assert_eq!(messages[4], control);
        assert_eq!(messages[3]["content"], "ok");
        assert_eq!(messages[1]["tool_call_id"], "a");
        assert!(
            messages[1]["content"].to_string().len() + messages[3]["content"].to_string().len()
                <= 1024
        );
        assert_eq!(messages[5]["content"][1]["image_url"]["url"], "image");
        assert!(messages[5]["content"][0]["text"].to_string().len() <= 1024);
        assert_eq!(messages[6]["content"], "x".repeat(900));
        assert!(
            messages[5]["content"][0]["text"].to_string().len()
                + messages[8]["content"].to_string().len()
                <= 1024
        );
        let items = notes.search("s", None, None, 10).unwrap().items;
        assert_eq!(items.len(), 1);
        let saved = notes
            .read("s", &items[0].note_ref, None, None, body.len())
            .unwrap();
        assert_eq!(saved.body.unwrap(), body);
    }
}

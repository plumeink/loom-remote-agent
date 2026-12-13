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

/// Apply one allowance to a parallel tool batch, including stored and
/// asynchronous projections. Small receipts release unused space to larger
/// ones. Never mutate the ToolCall, transcript, image or provider call ID.
pub(crate) fn bound_tool_results(
    messages: &mut [Value],
    limit: usize,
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
            let key = message
                .get("source_batch")
                .cloned()
                .unwrap_or_else(|| Value::from(decision));
            add_texts(message, batches.entry(key).or_default());
        }
    }
    for mut fields in batches.into_values() {
        let mut remaining = limit / 8;
        fields.sort_by_cached_key(|text| text.chars().map(cost).sum::<usize>());
        let count = fields.len();
        for (index, text) in fields.into_iter().enumerate() {
            let cap = (remaining / (count - index)).saturating_sub(2);
            if prefix(text, cap).len() < text.len() {
                let body = text.strip_prefix("Stored tool result: ").unwrap_or(text);
                // A saved Code Mode child and its parent may both contain
                // the same page. Never externalize an existing Note page
                // as a new Note when replaying a smaller history allowance.
                let page = body
                    .contains("\"next_cursor\"")
                    .then(|| serde_json::from_str::<Value>(body).ok())
                    .flatten()
                    .filter(|p| {
                        p.get("next_cursor").is_some()
                            && p["size_bytes"].is_u64()
                            && p["line_count"].is_u64()
                    });
                let reference = match page.as_ref().and_then(|page| page["note_ref"].as_str()) {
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
    use serde_json::json;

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
        bound_tool_results(&mut messages, 8192, &notes, "s").unwrap();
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

use super::{NoteStore, grep, invalid};
use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
use grep::Position;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{
    fs::File,
    io::{self, BufRead, BufReader, Read, Seek, SeekFrom},
};

const PAGE_BYTES: usize = 8 * 1024;
const PAGE_LINES: usize = 100;
const PAGE_MATCHES: usize = 10;
const MAX_MATCHES: usize = 100;
const MAX_QUERY_BYTES: usize = 512;

#[derive(Default, Deserialize)]
pub struct NoteReadOptions {
    pub start_line: Option<usize>,
    pub end_line: Option<usize>,
    pub grep: Option<String>,
    pub limit: Option<usize>,
    pub cursor: Option<String>,
    #[serde(default)]
    pub full: bool,
}

#[derive(Deserialize, Serialize)]
struct Cursor {
    note_ref: String,
    position: Position,
    grep: Option<String>,
    limit: usize,
    end_line: Option<usize>,
}

impl Cursor {
    fn encode(&self) -> String {
        let bytes = serde_json::to_vec(self).expect("Note cursor contains only JSON scalars");
        format!("n1.{}", URL_SAFE_NO_PAD.encode(bytes))
    }

    fn decode(token: &str, note_ref: &str) -> io::Result<Self> {
        let bad = || invalid("invalid Note read cursor");
        // A maximal query made of control characters can expand sixfold in JSON.
        if token.len() > 8 * 1024 {
            return Err(bad());
        }
        let bytes = URL_SAFE_NO_PAD
            .decode(token.strip_prefix("n1.").ok_or_else(bad)?)
            .map_err(|_| bad())?;
        let cursor: Self = serde_json::from_slice(&bytes).map_err(|_| bad())?;
        if cursor.note_ref != note_ref {
            return Err(invalid("cursor belongs to another Note"));
        }
        Ok(cursor)
    }
}

fn line_start(reader: &mut BufReader<File>, line: usize, lines: usize) -> io::Result<Position> {
    if line == 0 || line > lines.max(1) {
        return Err(invalid("start_line is outside the Note body"));
    }
    let mut offset = 0;
    for _ in 1..line {
        let bytes = reader.skip_until(b'\n')?;
        if bytes == 0 {
            return Err(invalid("Note ended before start_line"));
        }
        offset += bytes as u64;
    }
    Ok(Position {
        offset,
        line,
        column_bytes: 1,
    })
}

fn read_page(
    reader: &mut BufReader<File>,
    state: &Cursor,
    size: u64,
    last_line: usize,
    budget: usize,
) -> io::Result<(String, Option<Position>)> {
    let pos = state.position;
    let mut bytes = Vec::new();
    reader.take(budget as u64).read_to_end(&mut bytes)?;
    let max_lines = state.limit.min(last_line - pos.line + 1);
    if let Some((last, _)) = bytes
        .iter()
        .enumerate()
        .filter(|(_, b)| **b == b'\n')
        .nth(max_lines - 1)
    {
        bytes.truncate(last + 1);
    }
    let body = match std::str::from_utf8(&bytes) {
        Ok(text) => text,
        Err(err) if err.error_len().is_none() && pos.offset + (bytes.len() as u64) < size => {
            std::str::from_utf8(&bytes[..err.valid_up_to()]).expect("validated UTF-8 prefix")
        }
        Err(_) => return Err(invalid("Note body is not UTF-8")),
    };
    if body.is_empty() && pos.offset < size {
        return Err(invalid(
            "read budget is too small for the next UTF-8 character",
        ));
    }
    let mut next = pos;
    next.advance(body.as_bytes())?;
    let more = next.offset < size && next.line <= last_line;
    Ok((body.to_owned(), more.then_some(next)))
}

impl NoteStore {
    #[cfg(test)]
    pub fn read_tool(
        &self,
        session: &str,
        note_ref: &str,
        opts: &NoteReadOptions,
        max_bytes: usize,
    ) -> io::Result<Value> {
        self.read_tool_bounded(session, note_ref, opts, max_bytes, usize::MAX)
    }

    pub fn read_tool_bounded(
        &self,
        session: &str,
        note_ref: &str,
        opts: &NoteReadOptions,
        max_bytes: usize,
        wire_budget: usize,
    ) -> io::Result<Value> {
        // A JSON result is itself carried as a JSON string in tool.content.
        // Count both encodings and the actual cursor, including grep literals.
        let fits = |page: &Value| {
            wire_budget == usize::MAX
                || Value::String(page.to_string()).to_string().len() <= wire_budget
        };
        let too_small =
            || invalid("Note page exceeds the tool budget; request fewer tools at once");
        if opts.cursor.is_some()
            && (opts.start_line.is_some()
                || opts.end_line.is_some()
                || opts.grep.is_some()
                || opts.limit.is_some()
                || opts.full)
        {
            return Err(invalid("continue with only note_ref and cursor"));
        }
        let exact = opts.full || opts.end_line.is_some();
        if exact
            && (opts.grep.is_some()
                || opts.limit.is_some()
                || (opts.full && (opts.start_line.is_some() || opts.end_line.is_some())))
        {
            return Err(invalid(
                "Use note_ref with one mode: full=true alone, end_line with optional start_line, or a page with optional grep/limit and no full or end_line",
            ));
        }
        // Exact reads either deliver the entire requested range or return a cursor
        // that starts pagination at its first byte and retains its inclusive end.
        if exact {
            let read = self.read(session, note_ref, opts.start_line, opts.end_line, max_bytes)?;
            if !read.over_budget {
                let mut result = json!(read);
                result["truncated"] = json!(false);
                result["next_cursor"] = Value::Null;
                if fits(&result) {
                    return Ok(result);
                }
            }
        }
        let (mut reader, meta, size) = self.open_body(session, note_ref)?;
        let body_start = reader.stream_position()?;
        let mut state = match &opts.cursor {
            Some(token) => Cursor::decode(token, note_ref)?,
            None => Cursor {
                note_ref: note_ref.to_owned(),
                position: line_start(&mut reader, opts.start_line.unwrap_or(1), meta.line_count)?,
                grep: opts.grep.clone(),
                limit: opts.limit.unwrap_or(if opts.grep.is_some() {
                    PAGE_MATCHES
                } else {
                    PAGE_LINES
                }),
                end_line: opts.end_line,
            },
        };
        let mut budget = PAGE_BYTES.min(max_bytes).min(wire_budget);
        let last_line = state.end_line.unwrap_or(meta.line_count.max(1));
        let pos = state.position;
        if state.limit == 0
            || last_line > meta.line_count.max(1)
            || pos.line == 0
            || pos.line > last_line
            || pos.offset > size
            || pos.column_bytes == 0
            || pos.column_bytes - 1 > pos.offset
            || (state.grep.is_some() && state.end_line.is_some())
        {
            return Err(invalid("invalid Note read limit or position"));
        }
        let mut result = json!({
            "note_ref":note_ref, "line_count":meta.line_count, "size_bytes":size,
            "over_budget":exact, "truncated":false, "next_cursor":null, "body":null,
        });
        if exact {
            result["truncated"] = json!(true);
            result["next_cursor"] = json!(state.encode());
            // Never return a partial body as an exact read. Keep the recovery
            // instruction optional so it cannot crowd out the usable cursor.
            result["hint"] = json!(
                "No body: use only note_ref and cursor=next_cursor for the first page, or note_ref and grep for matches[].snippet."
            );
            if !fits(&result) {
                result.as_object_mut().unwrap().remove("hint");
            }
            return fits(&result).then_some(result).ok_or_else(too_small);
        }
        loop {
            state.position = pos;
            let next = if let Some(query) = &state.grep {
                if query.len() > MAX_QUERY_BYTES {
                    return Err(invalid("grep literal exceeds the 512-byte maximum"));
                }
                let (matches, next) = grep::search(
                    &mut reader,
                    body_start,
                    pos,
                    query,
                    state.limit.min(MAX_MATCHES),
                    budget,
                )?;
                result["matches"] = json!(matches);
                next
            } else {
                reader.seek(SeekFrom::Start(body_start + pos.offset))?;
                let (body, next) = read_page(&mut reader, &state, size, last_line, budget)?;
                result["body"] = json!(body);
                next
            };
            if let Some(position) = next {
                state.position = position;
                result["truncated"] = json!(true);
                result["next_cursor"] = json!(state.encode());
            }
            if fits(&result) {
                return Ok(result);
            }
            // Retry on the same reader at the original offset. Only the
            // returned bytes advance the cursor, including for multi-byte text.
            let minimum = state.grep.as_ref().map_or(4, String::len);
            if budget <= minimum {
                return Err(too_small());
            }
            budget = (budget / 2).max(minimum);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn encoded_page_budget_preserves_cursor_and_entire_escaped_text() {
        let home = tempfile::tempdir().unwrap();
        let store = NoteStore::new(home.path());
        let body = format!(
            "{}{}{}",
            "\\".repeat(992),
            "\"".repeat(992),
            "🛠\t\r\n".repeat(100)
        );
        let note = store.write("s", "escaped", &body).unwrap();
        for wire_budget in [4000, 1000] {
            let mut options = NoteReadOptions::default();
            let mut recovered = String::new();
            loop {
                let page = store
                    .read_tool_bounded("s", &note.note_ref, &options, 6000, wire_budget)
                    .unwrap();
                assert!(Value::String(page.to_string()).to_string().len() <= wire_budget);
                let text = page["body"].as_str().unwrap();
                assert!(!text.is_empty());
                recovered.push_str(text);
                assert!(body.starts_with(&recovered));
                let Some(cursor) = page["next_cursor"].as_str() else {
                    break;
                };
                options.cursor = Some(cursor.to_owned());
            }
            assert_eq!(recovered, body);
        }
    }

    #[test]
    fn pages_reconstruct_long_utf8_lines_and_resume_on_another_worker() {
        let home = tempfile::tempdir().unwrap();
        let store = NoteStore::new(home.path());
        let body = format!("{}\r\nlast", "甲🙂".repeat(2500));
        let note = store.write("s", "long line", &body).unwrap();
        let mut page = store
            .read_tool("s", &note.note_ref, &Default::default(), 65536)
            .unwrap();
        assert!(page["truncated"].as_bool().unwrap());
        let other = NoteStore::new(home.path());
        let mut reconstructed = String::new();
        loop {
            let part = page["body"].as_str().unwrap();
            assert!(!part.is_empty() && part.len() <= PAGE_BYTES);
            reconstructed.push_str(part);
            let Some(token) = page["next_cursor"].as_str() else {
                break;
            };
            let options = NoteReadOptions {
                cursor: Some(token.to_owned()),
                ..Default::default()
            };
            page = other
                .read_tool("s", &note.note_ref, &options, 65536)
                .unwrap();
        }
        assert_eq!(reconstructed, body);
        assert_eq!(page["truncated"], false);
    }

    #[test]
    fn defaults_exact_ranges_and_invalid_combinations_are_distinct() {
        let home = tempfile::tempdir().unwrap();
        let store = NoteStore::new(home.path());
        let log: String = (1..=102).map(|i| format!("{i}\n")).collect();
        let first = store.write("s", "one", &log).unwrap();
        let second = store.write("s", "two", "").unwrap();
        let read = |options: Value, budget| {
            let options: NoteReadOptions = serde_json::from_value(options).unwrap();
            store.read_tool("s", &first.note_ref, &options, budget)
        };
        let page = read(json!({}), 65536).unwrap();
        assert_eq!(page["body"].as_str().unwrap().lines().count(), 100);
        let cursor = &page["next_cursor"];
        assert_eq!(
            read(json!({"cursor":cursor}), 65536).unwrap()["body"],
            "101\n102\n"
        );
        assert_eq!(
            read(json!({"start_line":101,"limit":1}), 65536).unwrap()["body"],
            "101\n"
        );
        assert_eq!(read(json!({"full":true}), 65536).unwrap()["body"], log);
        assert_eq!(
            read(json!({"start_line":1,"end_line":2}), 65536).unwrap()["body"],
            "1\n2\n"
        );
        let over = read(json!({"start_line":100,"end_line":101}), 4).unwrap();
        assert_eq!(over["over_budget"], true);
        assert!(over["body"].is_null());
        assert!(
            over["hint"]
                .as_str()
                .unwrap()
                .contains("cursor=next_cursor")
        );
        let mixed = read(json!({"full":true,"limit":5}), 65536).unwrap_err();
        assert!(mixed.to_string().contains("full=true alone"));
        let a = read(json!({"cursor":over["next_cursor"]}), 4).unwrap();
        let b = read(json!({"cursor":a["next_cursor"]}), 4).unwrap();
        assert_eq!(a["body"], "100\n");
        assert_eq!(b["body"], "101\n");
        assert!(b["next_cursor"].is_null());
        for bad in [
            json!({"start_line":0}),
            json!({"limit":0}),
            json!({"cursor":cursor,"grep":"z"}),
            json!({"end_line":2,"limit":1}),
            json!({"grep":""}),
            json!({"cursor":"?"}),
        ] {
            assert!(read(bad, 65536).is_err());
        }
        let continuation: NoteReadOptions =
            serde_json::from_value(json!({"cursor":cursor})).unwrap();
        assert!(
            store
                .read_tool("s", &second.note_ref, &continuation, 65536)
                .is_err()
        );
        let empty = store
            .read_tool("s", &second.note_ref, &Default::default(), 65536)
            .unwrap();
        assert_eq!(empty["body"], "");
        assert!(empty["next_cursor"].is_null());
    }

    #[test]
    fn skips_oversized_queries_and_bounds_metadata_for_tiny_hits() {
        let home = tempfile::tempdir().unwrap();
        let store = NoteStore::new(home.path());
        let note = store
            .write("s", "many matches", &"甲\n".repeat(150))
            .unwrap();
        let read = |args: Value, budget| {
            let opts = serde_json::from_value(args).unwrap();
            store.read_tool("s", &note.note_ref, &opts, budget)
        };
        let page = read(json!({"grep":"甲","limit":1000}), 65536).unwrap();
        assert_eq!(page["matches"].as_array().unwrap().len(), 100);
        let tail = read(json!({"cursor":page["next_cursor"]}), 65536).unwrap();
        assert_eq!(tail["matches"].as_array().unwrap().len(), 50);
        assert!(read(json!({"grep":"z".repeat(513)}), 65536).is_err());
        assert!(read(json!({"grep":"甲"}), 1).is_err());
        assert!(read(json!({}), 1).is_err());
        let mut bad =
            Cursor::decode(page["next_cursor"].as_str().unwrap(), &note.note_ref).unwrap();
        bad.position.column_bytes = u64::MAX;
        assert!(read(json!({"cursor":bad.encode()}), 65536).is_err());
    }
}

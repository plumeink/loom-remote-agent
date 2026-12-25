use super::*;
use serde::Deserialize;
use std::collections::{HashMap, HashSet};
mod ranking;

const DEFAULT_LIMIT: usize = 5;
const MAX_LIMIT: usize = 20;
pub(super) const REFRESH_SCOPES: [&str; 3] = ["instructions", "tools", "skills"];

pub(super) fn enabled(directory: &[Value]) -> bool {
    refreshable(directory) || progressive_hosts(directory)
}

pub(super) fn refreshable(directory: &[Value]) -> bool {
    directory
        .iter()
        .any(|tool| tool["source"] == "oi" || tool["id"] == "self.get")
}

pub(super) fn deferred(t: &Value) -> bool {
    matches!(t["source"].as_str(), Some("host" | "chat")) && t["deferred"] == true
}

// An Agent with just a few delegated operations should not have to search.
pub(super) fn progressive_hosts(directory: &[Value]) -> bool {
    directory.iter().filter(|t| deferred(t)).nth(3).is_some()
}

pub(super) fn shown(tool: &Value, visible: &Value, progressive: bool) -> bool {
    !progressive
        || !deferred(tool)
        || visible
            .as_array()
            .is_some_and(|ids| ids.contains(&tool["id"]))
}

// A host can nominate one signature for the first request. Never scan
// conversation history, tool replies, transferred work or the host's snapshot.
pub(super) fn nomination<'a>(run: &Value, directory: &'a [Value]) -> Option<&'a Value> {
    let [event] = run["inputs"].as_array()?.as_slice() else {
        return None;
    };
    let hint = event["host_context"]["discovery_hint"].as_str()?;
    let text = event["content"].as_str()?;
    if run["round"].as_u64().unwrap_or_default() != 0
        || run["context_branch"].is_object()
        || event["source"] != "user"
        || event.get("source_session_id").is_some()
        || matches!(
            event["type"].as_str(),
            Some("matter.transfer" | "context.joined")
        )
        || (event["payload"].is_object() && event["payload"]["text"] != text)
        || text.len() > 16384
        || text.contains("search_tools")
        || !progressive_hosts(directory)
    {
        return None;
    }
    let words: HashSet<_> = text
        .split(|ch: char| !ch.is_ascii_alphanumeric() && !matches!(ch, '_' | '.' | '-'))
        .map(|word| word.trim_end_matches('.'))
        .filter(|word| !word.is_empty())
        .collect();
    let mut matches = directory
        .iter()
        .filter(|tool| tool["id"].as_str().is_some_and(|id| words.contains(id)));
    let tool = matches.next()?;
    (matches.next().is_none() && tool["id"] == hint && deferred(tool) && tool["direct"] == true)
        .then_some(tool)
}

const MAX_HOST_RESULTS: usize = 8;

// Only compare actual, freshly authorized catalog pages. A new offset,
// revision, input, or previously evicted signature is useful again. Do not
// cache or short-circuit reads or effects based on their arguments.
pub(super) fn receipt(
    run: &Value,
    transcript: &[Value],
    visible: &Value,
    request: &Value,
    result: &Value,
) -> Value {
    use sha2::{Digest, Sha256};
    let mut receipt =
        json!({"role":"tool","tool_call_id":request["id"],"content":result.to_string()});
    let Some(items) = result["items"].as_array() else {
        return receipt;
    };
    let args: Value = serde_json::from_str(request["function"]["arguments"].as_str().unwrap_or(""))
        .unwrap_or_default();
    let key = json!([
        run["tool_directory_revision"],
        run["inputs"].as_array().map(Vec::len),
        args["offset"].as_u64().unwrap_or(0),
        items.is_empty().then_some(&args),
        result
    ]);
    let fingerprint = json!(format!("{:x}", Sha256::digest(key.to_string())));
    let available = items.iter().all(|item| {
        item["available"] != "next_request"
            || visible.as_array().is_some_and(|ids| {
                ids.iter()
                    .filter_map(Value::as_str)
                    .any(|id| item["name"] == wire_name(id))
            })
    });
    if available
        && transcript
            .iter()
            .rev()
            .any(|m| m["discovery_page"] == fingerprint)
    {
        receipt["content"] = json!(json!({"unchanged":true,"has_more":result["has_more"],
            "next_offset":result["next_offset"],
            "notice":"This authorized page adds no tools. Use an already listed operation if needed or answer with the available evidence."}).to_string());
        receipt["discovery_repeated"] = true.into();
    }
    receipt["discovery_page"] = fingerprint;
    receipt
}

/// Closing is a projection, never an edit of an accepted ModelCall or
/// a replayable transcript. Keep the inventory itself when listing tools
/// was the last operation. Otherwise omit superseded discovery pairs, even
/// within a mixed batch. Provider IDs are only unique within one batch.
pub(super) fn close(messages: &mut Vec<Value>) {
    let last_action = messages.iter().rposition(|m| {
        m["role"] == "assistant"
            && m.get("source_event_id").is_none()
            && m["tool_calls"].as_array().is_some_and(|calls| {
                calls
                    .iter()
                    .any(|c| c["function"]["name"] != "search_tools")
            })
    });
    let mut omit = HashSet::new();
    let mut index = 0;
    messages.retain_mut(|m| {
        let before_action = last_action.is_some_and(|i| index <= i);
        index += 1;
        if m["role"] == "tool" {
            if m["source"] == "host_context"
                && let Some(text) = m["content"].as_str()
                && let Ok(mut status) = serde_json::from_str::<Value>(text)
                && let Some(fields) = status.as_object_mut()
            {
                fields.remove("discovery");
                m["content"] = json!(status.to_string());
            }
            return !m["tool_call_id"].as_str().is_some_and(|id| omit.remove(id));
        }
        if m["role"] != "assistant" {
            return true;
        }
        omit.clear();
        m.as_object_mut().unwrap().remove("reasoning_content");
        if let Some(calls) = m.get_mut("tool_calls").and_then(Value::as_array_mut) {
            calls.retain(|c| {
                if before_action
                    && c["function"]["name"] == "search_tools"
                    && let Some(id) = c["id"].as_str()
                {
                    omit.insert(id.to_owned());
                    return false;
                }
                true
            });
            if calls.is_empty() {
                return false;
            }
            m["content"] = Value::Null;
        }
        true
    });
}

// Only the trusted discovery handler can extend this presentation list.
// It belongs to a single Run. A lookup never mutates the permission scope.
pub(super) fn disclose(directory: &[Value], previous: &Value, result: &Value) -> Value {
    let mut ids = vec![];
    let added = result["items"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|item| item["available"] == "next_request")
        .filter_map(|item| {
            directory.iter().find(|t| {
                deferred(t)
                    && t["id"]
                        .as_str()
                        .is_some_and(|id| item["name"] == model_name(t, id))
            })
        })
        .map(|t| &t["id"]);
    for id in added.chain(previous.as_array().into_iter().flatten()) {
        if !ids.contains(&id) && directory.iter().any(|t| deferred(t) && t["id"] == *id) {
            ids.push(id);
            if ids.len() >= MAX_HOST_RESULTS {
                break;
            }
        }
    }
    json!(ids)
}

pub(super) fn host_schema(directory: &[Value]) -> Value {
    let mut groups = std::collections::BTreeMap::new();
    for t in directory.iter().filter(|t| deferred(t)) {
        if let Some(k) = t["toolset"].as_str() {
            groups.insert(k, t["toolset_description"].as_str().unwrap_or_default());
        }
    }
    let mut f = schema();
    let provider = &mut f["function"];
    let mut description = format!(
        "顶层工具。多步任务先用一个组名或 App 名查一次，避免并行改写同一查询。也可按操作名或关键词查。related=true 表示同组相关项，需核对签名。翻页用 next_offset。必填 query，可用 toolset 限定范围。下一轮按已显示的 name 调用，最近八项可见。可用组 {}",
        json!(groups)
    );
    if directory.iter().any(|t| t["source"] == "oi") {
        description.push_str(" 查询 environment 获取环境目录，也可按 Host 或 target 搜索。非直连操作可通过已显示的 code_exec 调用。");
    }
    // A single required field is unambiguous to tool decoders which compile
    // anyOf branches as independent grammars and discard sibling properties.
    provider["parameters"]
        .as_object_mut()
        .unwrap()
        .remove("anyOf");
    provider["parameters"]["required"] = json!(["query"]);
    provider["parameters"]["properties"]["query"]["description"] =
        json!("填一个组名、英文关键词或操作名，例如 work、memory 或 read_file。");
    provider["description"] = json!(description);
    provider["parameters"]["properties"]["limit"]["maximum"] = json!(MAX_HOST_RESULTS);
    provider["parameters"]["properties"]["limit"]["default"] = json!(MAX_HOST_RESULTS);
    f
}

// Project only the consumer contract. The connection, transport, settings
// revision and physical directory never belong in the model's environment.
fn workspace_entry(tool: &Value) -> Option<Value> {
    if tool["source"] != "oi" {
        return None;
    }
    let workspace = &tool["binding"]["workspace"];
    let mut entry = json!({
        "host":workspace["host"].as_str()?,
        "workspace_ref":workspace["workspace_ref"].as_str()?,
        "alias":workspace["alias"].as_str()
    });
    if let Some(revision) = workspace["managed_revision"].as_str().filter(|r| {
        !r.is_empty()
            && r.len() <= 128
            && r.bytes()
                .all(|c| c.is_ascii_alphanumeric() || b"._-".contains(&c))
    }) {
        entry["binding_revision"] = json!(revision);
    }
    let policy = &tool["binding"]["managed"]["directory_policy"];
    match (policy["mode"].as_str(), policy["subject_kind"].as_str()) {
        (Some("shared"), _) => entry["scope"] = json!("shared"),
        (Some("per_subject"), Some(kind @ ("session" | "agent" | "user"))) => {
            entry["scope"] = json!(kind);
        }
        _ => {}
    }
    Some(entry)
}

// These workspace actions locate candidates without returning file contents.
// Never classify by a model alias, execute a probe or infer an authorization.
fn discovery_action(tool: &Value) -> bool {
    matches!(
        tool["binding"]["source"]["action"].as_str(),
        Some("directory_info" | "list_directory" | "find_files" | "list_skills")
    )
}

// Budget the RA default plus its workspace section, never user or plugin text.
const DEFAULT_SYSTEM_BYTES: usize = 500;

// Host labels are untrusted display data. Only target, from the authorized
// projection, is a routing key. Never send a connection, path or grant here.
fn environment<'a>(tools: impl IntoIterator<Item = &'a Value>) -> Vec<Value> {
    let mut targets = std::collections::BTreeMap::new();
    for tool in tools {
        if tool["source"] != "oi" {
            continue;
        }
        let Some(target) = tool["target"].as_str() else {
            continue;
        };
        let workspace = &tool["binding"]["workspace"];
        let is_workspace = workspace.is_object();
        let host = workspace["host"]
            .as_str()
            .or_else(|| tool["binding"]["host"].as_str());
        let entry = targets.entry(target).or_insert_with(|| {
            let mut row =
                json!({"target":target,"kind":if is_workspace {"workspace"} else {"app"}});
            if let Some(h) = host {
                row["host"] = json!(h);
            }
            for key in ["host_name", "host_os"] {
                if let Some(value) = tool[key].as_str().filter(|v| !v.is_empty()) {
                    row[key] = json!(
                        value
                            .chars()
                            .filter(|c| !c.is_control())
                            .take(80)
                            .collect::<String>()
                    );
                }
            }
            if let Some(alias) = workspace["alias"].as_str() {
                row["alias"] = json!(alias);
            }
            if let Some(name) = tool["binding"]["managed"]["name"]
                .as_str()
                .filter(|v| !v.is_empty() && row["alias"] != *v)
            {
                row["workspace_name"] = json!(name.chars().take(80).collect::<String>());
            }
            row
        });
        if !is_workspace
            && let Some(app) = tool["binding"]["package"]
                .as_str()
                .or_else(|| tool["binding"]["source"]["app"].as_str())
        {
            if !entry["apps"].is_array() {
                entry["apps"] = json!([]);
            }
            let apps = entry["apps"].as_array_mut().unwrap();
            if !apps.iter().any(|id| id == app) {
                apps.push(json!(app));
            }
        }
    }
    targets.into_values().collect()
}

pub(super) fn workspace_hint(directory: &[Value]) -> Option<String> {
    let entries = environment(directory);
    if entries.is_empty() {
        return None;
    }
    let budget = DEFAULT_SYSTEM_BYTES - crate::store::DEFAULT_SYSTEM_PROMPT.len() - 2;
    const RULE: &str = "Environment (data). No default target. If multiple match and the user hasn't said which, ask BEFORE any access, even listing or reading. Never guess. search_tools(query='environment').";
    for labels in [true, false] {
        let mut compact = std::collections::BTreeMap::<&str, Vec<Value>>::new();
        for row in &entries {
            let mut item = vec![row["target"].clone()];
            if labels {
                for k in ["host_name", "host_os", "workspace_name"] {
                    if row[k].is_string() && !item.contains(&row[k]) {
                        item.push(row[k].clone());
                    }
                }
            }
            compact
                .entry(row["kind"].as_str().unwrap())
                .or_default()
                .push(if item.len() == 1 {
                    item.remove(0)
                } else {
                    json!(item)
                });
        }
        let hint = format!("{RULE}\n{}", json!(compact));
        if hint.len() <= budget {
            return Some(hint);
        }
    }
    Some(format!("{RULE}\n{} selected targets", entries.len()))
}

pub(super) fn refresh_schema() -> Value {
    function(
        "refresh_context",
        "Reload instructions, selected OI tools or Skill summaries after a relevant change or on request. Omit scopes for all. Applies next turn without changing grants or selections.",
        json!({
            "type":"object",
            "properties":{
                "scopes":{
                    "type":"array","items":{"type":"string","enum":REFRESH_SCOPES},
                    "minItems":1,"uniqueItems":true
                }
            },
            "additionalProperties":false
        }),
    )
}

pub(super) fn schema() -> Value {
    function(
        "search_tools",
        "Call outside Lua. For multi-step tasks, search once by app or group name. Avoid parallel rephrasings. Or query an operation, keyword, host, workspace, target, or 'environment' for selected targets. Check signatures for related=true suggestions. Page with next_offset. Call non-direct results via code_exec when available.",
        json!({
            "type":"object",
            "properties":{
                "query":{"type":"string","minLength":1,"maxLength":256},
                "toolset":{"type":"string","minLength":1,"maxLength":512},
                "limit":{"type":"integer","minimum":1,"maximum":MAX_LIMIT,"default":DEFAULT_LIMIT},
                "offset":{"type":"integer","minimum":0}
            },
            "anyOf":[{"required":["query"]},{"required":["toolset"]}],
            "additionalProperties":false
        }),
    )
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Search {
    #[serde(default)]
    query: String,
    #[serde(default)]
    toolset: String,
    #[serde(default = "default_limit")]
    limit: usize,
    #[serde(default)]
    offset: usize,
}

fn default_limit() -> usize {
    DEFAULT_LIMIT
}

#[cfg(test)]
fn search(directory: &[Value], current: &[Value], args: &Value) -> Result<Value> {
    search_page(directory, current, args, usize::MAX, usize::MAX)
}

pub(super) fn search_page(
    directory: &[Value],
    current: &[Value],
    args: &Value,
    max_bytes: usize,
    wire_budget: usize,
) -> Result<Value> {
    let mut search: Search = serde_json::from_value(args.clone())?;
    let query = search.query.trim().to_lowercase();
    let toolset = search.toolset.trim();
    if query.is_empty() && toolset.is_empty() {
        bail!("search_tools requires query or toolset")
    }
    let progressive = progressive_hosts(directory);
    if progressive && query.is_empty() {
        bail!("search_tools requires query")
    }
    let group = progressive
        && toolset.is_empty()
        && directory.iter().any(|t| {
            deferred(t)
                && t["toolset"]
                    .as_str()
                    .is_some_and(|g| g.to_lowercase() == query)
        });
    let limit = if progressive {
        if args.get("limit").is_none() {
            search.limit = MAX_HOST_RESULTS;
        }
        MAX_HOST_RESULTS
    } else {
        MAX_LIMIT
    };
    if (args.get("query").is_some() && (query.is_empty() || search.query.chars().count() > 256))
        || (args.get("toolset").is_some()
            && (toolset.is_empty() || search.toolset.chars().count() > 512))
        || !(1..=limit).contains(&search.limit)
    {
        bail!("invalid search_tools filters or limit")
    }
    let live: HashMap<_, _> = current
        .iter()
        .filter_map(|tool| Some((tool["id"].as_str()?, tool)))
        .collect();
    let available: Vec<_> = directory
        .iter()
        .filter(|tool| {
            let Some(id) = tool["id"].as_str() else {
                return false;
            };
            let Some(now) = live.get(id) else {
                return false;
            };
            [
                "revision",
                "settings_revision",
                "agent_config_revision",
                "binding",
                "target",
                "model_name",
            ]
            .iter()
            .all(|k| now[*k] == tool[*k])
                && (toolset.is_empty() || tool["toolset"] == toolset)
                && (!group
                    || tool["toolset"]
                        .as_str()
                        .is_some_and(|g| g.to_lowercase() == query))
        })
        .collect();
    let mut hits = Vec::new();
    let mut related = false;
    if query == "environment" {
        hits = environment(available);
    } else {
        let mut counts = HashMap::new();
        for t in directory.iter().filter(|t| t["target"].is_string()) {
            *counts.entry(&t["model_name"]).or_insert(0usize) += 1;
        }
        let groups = routing::groups(available);
        let (ranked, partial) = ranking::rank(&groups, &query, directory);
        related = partial;
        for (family, tool) in ranked {
            let name = &family.name;
            let item = if progressive && deferred(tool) {
                json!({"name":name,"toolset":tool["toolset"],"direct":true,
                    "description":tool["description"],"available":"next_request"})
            } else {
                let multiple = counts.get(&tool["model_name"]).copied().unwrap_or(0) > 1;
                let params = family.project_parameters(multiple);
                let mut item = json!({"name":name,"direct":tool["direct"]==true,"description":tool["description"],
                    "parameters":params});
                if tool["source"] != "oi" {
                    item["toolset"] = tool["toolset"].clone();
                } else if family.members.len() == 1
                    && let Some(workspace) = workspace_entry(tool)
                {
                    item["workspace"] = workspace;
                }
                item
            };
            hits.push(item);
        }
    }
    let total = hits.len();
    let candidates = hits.into_iter().skip(search.offset).take(search.limit);
    let page = |items: Vec<Value>, next: usize| {
        let more = next < total;
        let mut result = json!({"items":items,"has_more":more,"next_offset":more.then_some(next)});
        if related {
            result["related"] = true.into();
        }
        result
    };
    // Stop at a complete signature, never halfway through a schema. A single
    // oversized item still advances by one and is available in full as a Note.
    let mut items = Vec::new();
    let mut raw = 0;
    let mut wire = 0;
    for item in candidates {
        let next = search.offset + items.len() + 1;
        let envelope = page(vec![], next).to_string();
        let text = item.to_string();
        let comma = usize::from(!items.is_empty());
        raw += text.len() + comma;
        wire += Value::String(text).to_string().len() - 2 + comma;
        if !items.is_empty()
            && (raw + envelope.len() > max_bytes
                || wire + Value::String(envelope).to_string().len() > wire_budget)
        {
            break;
        }
        items.push(item);
    }
    let next = search.offset + items.len();
    Ok(page(items, next))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn related_actions_stay_within_a_live_scope_and_preserve_all_routes() {
        let action = |host: &str, operation: &str| {
            let mut t = tool(
                &format!("{host}.music.{operation}"),
                &format!("music_{operation}"),
                false,
            );
            t["host_name"] = json!(host);
            t["target"] = json!(format!("{host}/music"));
            t["toolset"] = json!(format!("{host}.music"));
            t["binding"] = json!({"package":"music"});
            t["description"] = json!(match operation {
                "record" => "录制一段音频",
                "export" => "导出为指定格式",
                _ => "暂停",
            });
            t
        };
        let dir = vec![
            action("desk", "record"),
            action("desk", "export"),
            action("desk", "pause"),
            action("lab", "record"),
        ];
        let find = |live: &[Value], q: &str| search(&dir, live, &json!({"query":q})).unwrap();
        let page = find(&dir, "music desk record export file");
        assert_eq!(page["related"], true);
        let names = |v: &Value| {
            v["items"]
                .as_array()
                .unwrap()
                .iter()
                .map(|i| i["name"].as_str().unwrap().to_owned())
                .collect::<Vec<_>>()
        };
        assert_eq!(
            names(&page),
            ["music_export", "music_record", "music_pause"]
        );
        let params = &page["items"][1]["parameters"];
        assert_eq!(
            params["properties"]["target"]["enum"],
            json!(["desk/music", "lab/music"])
        );
        assert!(
            params["required"]
                .as_array()
                .unwrap()
                .contains(&json!("target"))
        );
        assert_eq!(
            find(&dir, "录制 导出 音频 文件")["items"]
                .as_array()
                .unwrap()
                .len(),
            2
        );
        for q in [
            "lab record export",
            "lab/music record export",
            "absent/music record export",
            "music impossible",
            "record record unknown",
            "music missing export",
        ] {
            assert_eq!(find(&dir, q)["items"], json!([]), "{q}");
        }
        let narrowed = search(
            &dir,
            &dir,
            &json!({"query":"record export","toolset":"lab.music"}),
        )
        .unwrap();
        assert_eq!(narrowed["items"], json!([]));
        assert_eq!(find(&dir[..3], "lab record export")["items"], json!([]));
        let mut revoked = dir.clone();
        revoked[0]["revision"] = json!("2");
        assert_eq!(find(&revoked, "record export")["items"], json!([]));
        assert_eq!(
            find(&dir, "music export")["items"]
                .as_array()
                .unwrap()
                .len(),
            1
        );
        assert!(find(&dir, "music export").get("related").is_none());
        let page2 = search_page(
            &dir,
            &dir,
            &json!({"query":"music desk record export file","offset":1}),
            1,
            1,
        )
        .unwrap();
        assert_eq!(page2["related"], true);
        assert_eq!(page2["next_offset"], 2);
        assert_eq!(page2["items"][0], page["items"][1]);
    }

    #[test]
    fn related_host_operations_must_share_a_group() {
        let mut dir: Vec<_> = ["reserve", "cancel", "list", "delete"]
            .iter()
            .map(|op| {
                json!({
                    "id":format!("calendar.{op}"), "toolset":"calendar", "deferred":true,
                    "source":"host","direct":true,"description":"Manage reservations"
                })
            })
            .collect();
        dir[3]["toolset"] = json!("private");
        let page = search(&dir, &dir, &json!({"query":"reserve cancel dates"})).unwrap();
        assert_eq!(page["related"], true);
        assert_eq!(page["items"].as_array().unwrap().len(), 2);
        assert!(
            page["items"]
                .as_array()
                .unwrap()
                .iter()
                .all(|i| i["available"] == "next_request")
        );
        assert_eq!(
            search(&dir, &dir, &json!({"query":"reserve delete"})).unwrap()["items"],
            json!([])
        );
    }

    #[test]
    fn only_an_unchanged_still_visible_page_is_repeated() {
        let run = json!({"inputs":[{}],"tool_directory_revision":1});
        let result =
            json!({"items":[{"name":"docs_read","available":"next_request"}],"has_more":false});
        let query = |offset: usize| json!({"id":"x","function":{"arguments":json!({"query":"docs","offset":offset}).to_string()}});
        let visible = json!(["docs.read"]);
        let prior = [receipt(&run, &[], &Value::Null, &query(0), &result)];
        let repeated = |r: &Value, ids: &Value, offset, page: &Value| {
            receipt(r, &prior, ids, &query(offset), page)["discovery_repeated"] == true
        };
        assert!(repeated(&run, &visible, 0, &result));
        assert!(!repeated(&run, &visible, 1, &result));
        assert!(!repeated(&run, &json!([]), 0, &result));
        assert!(!repeated(&run, &visible, 0, &json!({"items":[]})));
        for (key, value) in [
            ("inputs", json!([{}, {}])),
            ("tool_directory_revision", json!(2)),
        ] {
            let mut changed = run.clone();
            changed[key] = value;
            assert!(!repeated(&changed, &visible, 0, &result));
        }
    }

    #[test]
    fn close_preserves_mixed_batches_and_handles_reused_provider_ids() {
        let mut messages = vec![
            json!({"role":"user","content":"original"}),
            json!({"role":"assistant","content":"draft","tool_calls":[
                {"id":"a","function":{"name":"search_tools"}},{"id":"b","function":{"name":"read"}}]}),
            json!({"role":"tool","tool_call_id":"b","content":"read receipt"}),
            json!({"role":"tool","tool_call_id":"a","content":"prior inventory"}),
            json!({"role":"assistant","tool_calls":[{"id":"a","function":{"name":"verify"}}]}),
            json!({"role":"tool","tool_call_id":"a","content":"verification"}),
            json!({"role":"assistant","tool_calls":[{"id":"a","function":{"name":"search_tools"}}]}),
            json!({"role":"tool","tool_call_id":"a","content":"requested inventory"}),
        ];
        close(&mut messages);
        assert_eq!(messages.len(), 7);
        assert_eq!(messages[0]["content"], "original");
        assert_eq!(messages[1]["tool_calls"].as_array().unwrap().len(), 1);
        assert_eq!(messages[1]["tool_calls"][0]["id"], "b");
        assert_eq!(messages[1]["content"], Value::Null);
        assert_eq!(messages[2]["content"], "read receipt");
        assert_eq!(messages[4]["content"], "verification");
        assert_eq!(messages[6]["content"], "requested inventory");
    }

    #[test]
    fn nomination_needs_one_user_input_and_one_exact_authorized_host_id() {
        let dir: Vec<_> = [
            "obsidian.search_notes",
            "notes.read",
            "media.open",
            "work.status",
        ]
        .map(|id| json!({"source":"host","id":id,"direct":true,"deferred":true}))
        .into();
        let input = |text: &str| {
            json!({"type":"one.channel.message_observed","source":"user",
            "content":text,"payload":{"channel":"one","text":text},
            "host_context":{"data":{},"discovery_hint":"obsidian.search_notes"}})
        };
        let event = input("请用 obsidian.search_notes 查询一次。");
        let run = json!({"inputs":[event], "round":0});
        assert_eq!(nomination(&run, &dir), Some(&dir[0]));
        assert!(nomination(&run, &dir[..3]).is_none());
        for invalid in [
            json!({"inputs":[event,event]}),
            json!({"inputs":[event],"round":1}),
            json!({"inputs":[event],"context_branch":{"mode":"inspect"}}),
            json!({"inputs":[input("x.obsidian.search_notes")]}),
            json!({"inputs":[input("obsidian.search_notes_extra")]}),
            json!({"inputs":[input("search_tools obsidian.search_notes")]}),
            json!({"inputs":[input("obsidian.search_notes 或 notes.read")]}),
            json!({"inputs":[input("obsidian_dsearch_unotes")]}),
            json!({"inputs":[input("查看近况")],"transcript":[event]}),
        ] {
            assert!(nomination(&invalid, &dir).is_none(), "{invalid}");
        }
        for (path, value) in [
            ("/source", json!("loom")),
            ("/type", json!("matter.transfer")),
            ("/host_context/discovery_hint", json!("notes.read")),
            ("/payload/text", json!("outer channel message")),
            (
                "/content",
                json!([{"type":"text","text":"obsidian.search_notes"}]),
            ),
        ] {
            let mut altered = event.clone();
            *altered.pointer_mut(path).unwrap() = value;
            assert!(
                nomination(&json!({"inputs":[altered]}), &dir).is_none(),
                "{path}"
            );
        }
        for (key, value) in [
            ("source", json!("oi")),
            ("id", json!("other")),
            ("direct", json!(false)),
        ] {
            let mut altered = dir.clone();
            altered[0][key] = value;
            assert!(nomination(&run, &altered).is_none());
        }
    }

    fn tool(id: &str, name: &str, direct: bool) -> Value {
        json!({"id":id,"source":"oi","model_name":name,"direct":direct,"toolset":"office.docs",
            "description":"Search engineering notes","revision":"1",
            "input_schema":{"type":"object","properties":{"pattern":{"type":"string"}}}})
    }

    #[test]
    fn progressive_search_uses_a_flat_schema_and_accepts_group_queries() {
        let tools =
            vec![json!({"source":"host","id":"example","toolset":"work","deferred":true}); 4];
        let mut tools = tools;
        for (i, t) in tools.iter_mut().enumerate() {
            t["id"] = json!(format!("example.{i}"));
        }
        tools.push(json!({"source":"host","id":"work.name","toolset":"notes","deferred":true}));
        assert!(search(&tools, &tools, &json!({"toolset":"work"})).is_err());
        let f = host_schema(&tools);
        let params = &f["function"]["parameters"];
        assert!(params.get("anyOf").is_none());
        assert_eq!(params["required"], json!(["query"]));
        let reply = search(&tools, &tools, &json!({"query":"work"})).unwrap();
        assert_eq!(reply["items"][0]["name"], "example_0");
        assert_eq!(reply["items"].as_array().unwrap().len(), 4);
    }

    #[test]
    fn model_request_discloses_only_workspace_signatures() {
        let workspace = tool("office.work.read_file", "mac_read_file", true);
        let deferred = tool("office.docs.lookup", "documents_lookup", false);
        let direct_only = schemas(std::slice::from_ref(&workspace), false);
        let both = schemas(&[workspace, deferred], false);
        assert_eq!(
            both, direct_only,
            "adding a deferred member must preserve the prompt prefix"
        );
        let names: Vec<_> = both
            .iter()
            .map(|t| t["function"]["name"].as_str().unwrap())
            .collect();
        assert_eq!(
            names,
            [
                "mac_read_file",
                "search_tools",
                "refresh_context",
                "code_exec"
            ]
        );
        let ordinary_only = schemas(
            &[tool("office.docs.lookup", "documents_lookup", false)],
            false,
        );
        assert_eq!(ordinary_only.len(), 3);
        assert!(
            !json!(ordinary_only)
                .to_string()
                .contains("documents_lookup")
        );
        assert!(schemas(&[], false).is_empty());
    }

    #[test]
    fn selected_project_is_visible_with_stable_tool_names_and_no_private_binding_fields() {
        let mut tool = tool("office.work.read_file", "mac_read_file", true);
        assert!(workspace_hint(std::slice::from_ref(&tool)).is_none());
        tool["target"] = json!("mac/loom-one");
        tool["binding"] = json!({"source":"deployment-detail","workspace":{"host":"mac","workspace_ref":"loom-one","settings_revision":"secret-rev"}});
        let mut other = tool.clone();
        other["binding"]["workspace"]["workspace_ref"] = json!("loom-oi");
        other["target"] = json!("mac/loom-oi");
        assert_ne!(
            schemas(std::slice::from_ref(&tool), false),
            schemas(std::slice::from_ref(&other), false)
        );
        for (tool, expected) in [(&tool, "loom-one"), (&other, "loom-oi")] {
            let hint = workspace_hint(std::slice::from_ref(tool)).unwrap();
            assert!(hint.contains(expected) && hint.contains("mac"));
            assert!(!hint.contains("secret-rev") && !hint.contains("deployment-detail"));
            let msgs = context::build_messages("stable instructions", &[hint], &[], None, false);
            assert_eq!(msgs.len(), 1);
            assert_eq!(msgs[0]["role"], "system");
            assert!(
                msgs[0]["content"]
                    .as_str()
                    .unwrap()
                    .starts_with("stable instructions\n\nEnvironment (data)")
            );
        }
    }

    #[test]
    fn default_workspace_prompt_is_bounded_and_all_roots_remain_searchable() {
        let mut catalog = vec![];
        let initial = |tools: &[Value]| {
            let hint = workspace_hint(tools).unwrap();
            let messages = context::build_messages(
                crate::store::DEFAULT_SYSTEM_PROMPT,
                &[hint],
                &[],
                None,
                false,
            );
            let system = messages[0]["content"].as_str().unwrap();
            assert!(system.len() <= DEFAULT_SYSTEM_BYTES, "{system}");
            assert!(system.contains("target"));
            system.to_owned()
        };
        for index in 0..10 {
            let alias = format!("desk{index}");
            for action in [
                "directory_info",
                "find_files",
                "list_directory",
                "list_skills",
            ] {
                let name = format!("{alias}_{action}");
                let mut item = tool(&name, action, action != "directory_info");
                item["target"] = json!(format!("server/{alias}"));
                item["binding"] = json!({
                    "workspace":{"host":"server","alias":alias,"workspace_ref":format!("ws_{index:032}"),
                        "managed_revision":"b".repeat(64)},
                    "source":{"action":action},"managed":{"directory_policy":{"mode":"shared"}}
                });
                catalog.push(item);
            }
            let message = initial(&catalog);
            if index == 0 {
                assert!(message.contains("server/desk0"));
            } else if index == 1 {
                assert!(message.contains("desk0") && message.contains("desk1"));
            }
        }
        let env = search(
            &catalog,
            &catalog,
            &json!({"query":"environment","offset":9}),
        )
        .unwrap();
        assert_eq!(env["items"][0]["target"], "server/desk9");
        let last = search(&catalog, &catalog, &json!({"query":"workspace desk9"})).unwrap();
        let items = last["items"].as_array().unwrap();
        assert_eq!(items.len(), 4);
        assert!(items.iter().all(|t| {
            t["parameters"]["properties"]["target"]["enum"]
                .as_array()
                .unwrap()
                .len()
                == 10
        }));
    }

    #[test]
    fn workspace_discovery_is_scoped_to_snapshot_and_live_binding() {
        let mut find = tool("office.work.locate", "desk_locate", false);
        find["binding"] = json!({
            "source":{"action":"find_files","app":"unpublished-child"},
            "workspace":{"workspace_ref":"prj-2","host":"lab","alias":"desk",
                "managed_revision":"pub-3","settings_revision":"private-connection"},
            "managed":{"directory_policy":{"mode":"per_subject","subject_kind":"session"},
                "root":"/secret/root","name":"desk"}
        });
        find["target"] = json!("lab/desk");
        let mut list = find.clone();
        list["id"] = json!("office.work.list");
        list["model_name"] = json!("desk_list");
        list["binding"]["source"]["action"] = json!("list_directory");
        list["direct"] = json!(true);
        let mut edit = find.clone();
        edit["id"] = json!("office.work.edit");
        edit["model_name"] = json!("desk_find_files");
        edit["binding"]["source"]["action"] = json!("edit_file");
        let mut unselected = find.clone();
        unselected["id"] = json!("office.other.locate");
        unselected["binding"]["workspace"]["workspace_ref"] = json!("prj-other");
        let directory = vec![edit.clone(), list.clone(), find.clone()];
        let hint = workspace_hint(&directory).unwrap();
        assert_eq!(hint.matches("lab/desk").count(), 1);
        assert!(!hint.contains("prj-2"));
        assert!(!hint.contains("desk_find_files"));
        let first = search(&directory, &directory, &json!({"query":"LAB","limit":1})).unwrap();
        assert_eq!(first["items"][0]["name"], "desk_list");
        assert_eq!(
            first["items"][0]["workspace"],
            json!({
                "workspace_ref":"prj-2","host":"lab","alias":"desk",
                "binding_revision":"pub-3","scope":"session"
            })
        );
        for secret in [
            "unpublished-child",
            "private-connection",
            "/secret/root",
            "private-display-name",
        ] {
            assert!(!hint.contains(secret) && !first.to_string().contains(secret));
        }

        // The Run keeps its prefix. A new search sees neither revoked entries
        // nor a rebound target or a sibling project outside its selection.
        list["binding"]["workspace"]["managed_revision"] = json!("pub-4");
        let live = [find, list, unselected];
        let available = search(&directory, &live, &json!({"query":"prj-2"})).unwrap();
        assert_eq!(available["items"].as_array().unwrap().len(), 1);
        assert_eq!(available["items"][0]["name"], "desk_locate");
        assert_eq!(
            search(&directory, &live, &json!({"query":"prj-other"})).unwrap()["items"],
            json!([])
        );
    }

    #[test]
    fn discovery_pages_follow_signature_bytes_without_skipping_or_splitting() {
        let dir: Vec<_> = (0..18)
            .map(|i| {
                let mut t = tool(
                    &format!("office.docs.op{i:02}"),
                    &format!("docs_op{i:02}"),
                    false,
                );
                t["description"] = json!("查询".repeat(380));
                t
            })
            .collect();
        let mut seen = vec![];
        let mut offset = 0;
        loop {
            let page = search_page(
                &dir,
                &dir,
                &json!({"query":"docs","limit":20,"offset":offset}),
                8192,
                7400,
            )
            .unwrap();
            assert!(page.to_string().len() <= 8192);
            assert!(Value::String(page.to_string()).to_string().len() <= 7400);
            let items = page["items"].as_array().unwrap();
            assert!(!items.is_empty());
            seen.extend(items.iter().map(|item| item["name"].clone()));
            if page["has_more"] == false {
                assert!(page["next_offset"].is_null());
                break;
            }
            offset += items.len();
            assert_eq!(page["next_offset"], offset);
        }
        assert_eq!(
            seen,
            dir.iter()
                .map(|t| t["model_name"].clone())
                .collect::<Vec<_>>()
        );
        let huge = search_page(&dir, &dir, &json!({"query":"docs"}), 1, 1).unwrap();
        assert_eq!(huge["next_offset"], 1);
        assert_eq!(huge["items"][0]["parameters"], dir[0]["input_schema"]);
    }

    #[test]
    fn searches_only_current_snapshot_members_and_paginates_deterministically() {
        let directory = vec![
            tool("office.docs.lookup", "documents_lookup", false),
            tool("office.docs.scan", "documents_scan", false),
            tool("office.docs.revoked", "documents_revoked", false),
            tool("office.docs.changed", "documents_changed", false),
        ];
        let live = vec![
            directory[0].clone(),
            directory[1].clone(),
            tool("office.docs.new_only", "new_only", false),
            {
                let mut changed = directory[3].clone();
                changed["revision"] = json!("2");
                changed
            },
        ];
        let exact = search(&directory, &live, &json!({"query":"documents_lookup"})).unwrap();
        assert!(exact["items"][0].get("id").is_none());
        assert_eq!(exact["items"][0]["name"], "documents_lookup");
        assert_eq!(
            exact["items"][0]["parameters"],
            directory[0]["input_schema"]
        );
        let first = search(
            &directory,
            &live,
            &json!({"query":"ENGINEERING notes","toolset":"office.docs","limit":1}),
        )
        .unwrap();
        assert_eq!(first["items"].as_array().unwrap().len(), 1);
        assert_eq!(first["next_offset"], 1);
        let page = search(
            &directory,
            &live,
            &json!({"toolset":"office.docs","offset":1}),
        )
        .unwrap();
        assert_eq!(page["items"].as_array().unwrap().len(), 1);
        assert_eq!(page["items"][0]["name"], "documents_scan");
        assert_eq!(page["has_more"], false);
        for args in [
            json!({}),
            json!({"query":"  "}),
            json!({"query":"x","limit":21}),
            json!({"query":"x","unknown":true}),
        ] {
            assert!(search(&directory, &live, &args).is_err());
        }
    }
}

use super::*;
use serde::Deserialize;
use std::collections::HashMap;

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
    t["source"] == "host" && t["deferred"] == true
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

const MAX_HOST_RESULTS: usize = 8;

// Only the trusted discovery handler can extend this presentation list.
// It belongs to a single Run. A lookup never mutates the permission scope.
pub(super) fn disclose(directory: &[Value], previous: &Value, result: &Value) -> Value {
    let mut ids = vec![];
    for item in result["items"]
        .as_array()
        .into_iter()
        .flatten()
        .map(|x| &x["id"])
        .chain(previous.as_array().into_iter().flatten())
    {
        if !ids.contains(item) && directory.iter().any(|t| deferred(t) && t["id"] == *item) {
            ids.push(item.clone());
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
        "搜索授权工具。必填 query，输入组名、关键词或操作名。可用 toolset 进一步限定范围。搜索后下一轮直接调用返回的 name，按新显示的参数填写。可用组 {}",
        json!(groups)
    );
    if directory.iter().any(|t| t["source"] == "oi") {
        description.push_str(" Use code_exec for non-direct OI operations.");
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

pub(super) fn workspace_hint(directory: &[Value]) -> Option<String> {
    let mut projects = std::collections::BTreeSet::new();
    for tool in directory
        .iter()
        .filter(|t| t["source"] == "oi" && t["binding"]["workspace"].is_object())
    {
        let workspace = &tool["binding"]["workspace"];
        let host = workspace["host"].as_str()?;
        let reference = workspace["workspace_ref"].as_str()?;
        projects.insert(
            json!({"host":host,"workspace_ref":reference,"alias":workspace["alias"]}).to_string(),
        );
    }
    if projects.is_empty() {
        return None;
    }
    Some(format!(
        "Current workspace: {}. Each tool prefix selects its own project. Relative paths and terminal commands start there. Do not reuse handles or Skill references across projects.",
        projects.into_iter().collect::<Vec<_>>().join(", ")
    ))
}

pub(super) fn refresh_schema() -> Value {
    function(
        "refresh_context",
        "Refresh instructions, selected OI tools and Skill summaries for the next model turn. Omit scopes for all three. Does not grant or select access. Check the result, then use search_tools and code_exec for new operations.",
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
        "Find authorized tools by name, description, or toolset. Supply query or an exact toolset ID. Call a result's name or ID with code_exec.",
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

pub(super) fn search(directory: &[Value], current: &[Value], args: &Value) -> Result<Value> {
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
    let terms: Vec<_> = query.split_whitespace().collect();
    let mut matches = Vec::new();
    for tool in directory {
        let Some(id) = tool["id"].as_str() else {
            continue;
        };
        let Some(now) = live.get(id) else { continue };
        if [
            "revision",
            "settings_revision",
            "agent_config_revision",
            "binding",
        ]
        .iter()
        .any(|key| now[*key] != tool[*key])
            || (!toolset.is_empty() && tool["toolset"].as_str() != Some(toolset))
            || (group
                && tool["toolset"]
                    .as_str()
                    .is_none_or(|g| g.to_lowercase() != query))
        {
            continue;
        }
        let name = if tool["source"] == "oi" || tool["direct"] == true {
            tools::model_name(tool, id)
        } else {
            id.to_owned()
        };
        let fields = format!(
            "{id} {name} {} {}",
            tool["toolset"].as_str().unwrap_or_default(),
            tool["description"].as_str().unwrap_or_default()
        )
        .to_lowercase();
        let topic = tool["toolset_description"]
            .as_str()
            .unwrap_or_default()
            .to_lowercase();
        if terms
            .iter()
            .all(|term| fields.contains(term) || topic.contains(term))
        {
            let exact = id.eq_ignore_ascii_case(&query) || name.eq_ignore_ascii_case(&query);
            matches.push((
                (!exact, !terms.iter().all(|term| fields.contains(term))),
                id,
                name,
                tool,
            ));
        }
    }
    matches.sort_unstable_by(|a, b| (a.0, a.1).cmp(&(b.0, b.1)));
    let next = search.offset.saturating_add(search.limit);
    let has_more = matches.len() > next;
    let items: Vec<_> = matches
        .into_iter()
        .skip(search.offset)
        .take(search.limit)
        .map(|(_, id, name, tool)| {
            if progressive && deferred(tool) {
                return json!({"id":id,"name":name,"toolset":tool["toolset"],"direct":true,
                    "description":tool["description"],"available":"next_request"});
            }
            json!({
                "id":id, "name":name, "toolset":tool["toolset"], "direct":tool["direct"] == true,
                "description":tool["description"], "parameters":tool["input_schema"]
            })
        })
        .collect();
    Ok(json!({"items":items, "has_more":has_more, "next_offset":has_more.then_some(next)}))
}

#[cfg(test)]
mod tests {
    use super::*;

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
        tools.push(json!({"source":"host","id":"work.name","toolset":"notes","deferred":true}));
        assert!(search(&tools, &tools, &json!({"toolset":"work"})).is_err());
        let f = host_schema(&tools);
        let params = &f["function"]["parameters"];
        assert!(params.get("anyOf").is_none());
        assert_eq!(params["required"], json!(["query"]));
        let reply = search(&tools, &tools, &json!({"query":"work"})).unwrap();
        assert_eq!(reply["items"][0]["id"], "example");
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
        tool["binding"] = json!({"source":"deployment-detail","workspace":{"host":"mac","workspace_ref":"loom-one","settings_revision":"secret-rev"}});
        let mut other = tool.clone();
        other["binding"]["workspace"]["workspace_ref"] = json!("loom-oi");
        assert_eq!(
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
                    .starts_with("stable instructions\n\nCurrent workspace:")
            );
        }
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
        assert_eq!(exact["items"][0]["id"], "office.docs.lookup");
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

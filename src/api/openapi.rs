use serde_json::{Value, json};

const PUBLIC: &[(&str, &str)] = &[
    ("identity", "get"),
    ("console/overview", "get"),
    ("sessions/{id}/notes", "get"),
    ("sessions/{id}/notes/{note_id}", "get"),
    ("models", "get"),
    ("agent-templates", "get"),
    ("agents", "get post"),
    ("agents/{id}", "get patch delete"),
    ("agents/{id}/tools", "get"),
    ("agents/{id}/tool-options", "get"),
    ("agents/{id}/workspaces", "get"),
    ("agents/{id}/oi-services", "get"),
    ("agents/{id}/tools/preview", "post"),
    ("sessions", "get post"),
    ("sessions/{id}", "get patch"),
    ("sessions/{id}/runs", "get"),
    ("sessions/{id}/control", "post"),
    ("sessions/{id}/usage", "get"),
    ("sessions/{id}/context/items", "get"),
    ("sessions/{id}/context/previews", "post"),
    ("sessions/{id}/branches", "post"),
    ("context/joins/{id}", "get"),
    ("context/joins/{id}/release", "post"),
    ("agents/{id}/matters/promote", "post"),
    ("sessions/{id}/suggestions", "post"),
    ("events", "get post"),
    ("events/{id}", "get"),
    ("events/{id}/deliveries", "get post"),
    ("event-deliveries/{id}", "get"),
    ("runs", "get"),
    ("runs/{id}", "get"),
    ("runs/{id}/stream", "get"),
    ("runs/{id}/steps", "get"),
    ("runs/{id}/usage", "get"),
    ("runs/{id}/tools", "get"),
    ("runs/{id}/model-calls", "get"),
    ("runs/{id}/tool-calls", "get"),
    ("model-calls/{id}", "get"),
    ("tool-calls/{id}", "get"),
    ("tool-calls/{id}/results/{part}/content", "get"),
    ("attachments", "post"),
    ("attachments/{id}", "delete"),
    ("attachments/{id}/content", "get"),
    ("dispatches", "get post"),
    ("dispatches/{id}", "get patch"),
    ("dispatches/{id}/previews", "post"),
    ("dispatches/{id}/evaluations", "get"),
    ("dispatches/{id}/deliveries", "get"),
    ("replies/{id}", "get"),
    (
        "plugins/{instance}/subscriptions/{subscription}/events/{event}",
        "get",
    ),
    ("docs", "get"),
    ("docs/{reference}", "get"),
    ("openapi.json", "get"),
];
const ADMIN: &[(&str, &str)] = &[
    ("model-routes", "get post"),
    ("model-routes/{id}", "patch delete"),
    ("replies/{id}/retry", "post"),
    ("agents/{id}/device-invitations", "post"),
    ("agents/{id}/device-invitations/{host_id}", "get"),
    ("agents/{id}/device-apps", "get"),
    ("agents/{id}/device-apps/{channel}/{action}", "post"),
    ("workspace-managers", "get"),
    ("workspace-managers/{instance}/{service}/{action}", "post"),
    ("oi/local", "get"),
    ("oi/connect", "post"),
    ("oi/pairings/{pairing_id}/complete", "post"),
    ("plugins", "get post"),
    ("plugins/{instance}", "get patch"),
    ("plugins/{instance}/versions", "get post"),
    ("plugins/{instance}/versions/{version}", "get"),
    ("settings/{instance}", "get patch"),
    ("settings/{instance}/schema", "get"),
    ("catalog/apply", "post"),
    ("catalog/diagnostics", "get"),
    ("catalog/packages", "get"),
    ("catalog/tools", "get post"),
    ("catalog/tools/{id}", "patch"),
    ("catalog/toolsets", "get post"),
    ("catalog/toolsets/{id}", "patch"),
    ("plugins/{instance}/refresh", "post"),
    ("plugins/{instance}/discovery", "get"),
    ("catalog/tools/{tool}/versions/{revision}", "get"),
    ("mcp/connections", "get post"),
    ("mcp/connections/{instance}/{connection}", "get patch"),
    ("mcp/connections/{instance}/{connection}/refresh", "post"),
    ("mcp/connections/{instance}/{connection}/discovery", "get"),
];
pub(super) fn document(mut paths: Value, who: &crate::config::Identity) -> Value {
    let mut routes = PUBLIC.to_vec();
    if !who.source {
        routes.push(("agents/{id}/interpret", "post"));
    }
    if !who.source || who.admin {
        routes.push(("sessions/{id}/wakeups", "get post"));
        routes.extend([
            ("agents/{id}/matters", "get post"),
            ("agents/{id}/matters/{matter_id}", "get"),
            ("agents/{id}/matters/{matter_id}/handoff", "post"),
            ("agents/{id}/matters/{matter_id}/model", "post"),
            ("agents/{id}/matters/{matter_id}/inbox", "get post"),
        ]);
    }
    if who.admin {
        routes.extend_from_slice(ADMIN)
    }
    if who.approve || who.admin {
        routes.push(("tool-calls/{id}/approval", "post"))
    }
    if who.source {
        routes.push(("tool-calls/{id}/results", "post"))
    }
    for (path, methods) in routes {
        let entry = &mut paths[format!("/api/{path}")];
        let parameters = path
            .split('/')
            .filter_map(|s| s.strip_prefix('{')?.strip_suffix('}'))
            .map(|s| json!({"name":s,"in":"path","required":true,"schema":{"type":"string"}}))
            .collect::<Vec<_>>();
        if !parameters.is_empty() {
            entry["parameters"] = json!(parameters);
        }
        for method in methods.split_whitespace() {
            let status = if path == "events/{id}/deliveries" && method == "post" {
                "202"
            } else {
                "200"
            };
            let mut op = json!({"responses":{status:{"description":"Success","content":{"application/json":{"schema":{}}}}}});
            if method == "get" {
                if path == "console/overview" {
                    op["summary"] = json!(
                        "Session count, Run counts by status and the six newest Sessions and Runs for the authenticated owner"
                    );
                }
                let filter = match path {
                    "runs" => Some((
                        "system_prompt_event_id",
                        "Find Runs bound to this Agent prompt event or the Run that used this effective prompt event.",
                    )),
                    "runs/{id}/model-calls" => Some((
                        "system_prompt_event_id",
                        "Find calls whose effective system message came from this event.",
                    )),
                    "events" => Some((
                        "agent_id",
                        "Filter events by Agent ID. Combine with type=agent.system_prompt_updated for base prompt history.",
                    )),
                    _ => None,
                };
                if let Some((name, description)) = filter {
                    op["parameters"] = json!([{"name":name,"in":"query","schema":{"type":"string"},"description":description}]);
                }
                if path == "sessions" {
                    op["parameters"] = json!([
                        {"name":"agent_id","in":"query","schema":{"type":"string"},"description":"Filter sessions by Agent ID."},
                        {"name":"include","in":"query","schema":{"type":"string","enum":["preview"]},"description":"Include first_user_preview for untitled sessions with user text. The first message is flattened to at most 48 Unicode characters."}
                    ]);
                }
                if path == "agents/{id}/tool-options" {
                    op["summary"] = json!(
                        "List authorized tools and toolset members available for binding, including unbound tools. Workspace-managed tools are excluded."
                    );
                }
                if path == "agents/{id}/tools" {
                    op["parameters"] = json!([
                        {"name":"instance","in":"query","schema":{"type":"string"},"description":"OI connection for an authorized Workspace. Supply together with workspace_ref."},
                        {"name":"workspace_ref","in":"query","schema":{"type":"string"},"description":"Project reference for projecting tool names and invocation modes."}
                    ]);
                }
            }
            if path == "runs/{id}/stream" {
                op = json!({
                    "summary":"Stream provisional assistant text for one Run",
                    "description":"Read ordered Server-Sent Events. A new attempt_started replaces earlier text for the same model_call_id. Append text_delta.text for that attempt. attempt_discarded invalidates its text. attempt_finished commits atomically with the completed ModelCall. Read its finish_reason immediately to distinguish progress from a final answer. Use the Run for the final delivery outcome, including on run_end after cancellation or failure. A tool-only call can finish without text.",
                    "parameters":[
                        {"name":"Last-Event-ID","in":"header","schema":{"type":"string"},"description":"Resume after this event ID. Takes precedence over after."},
                        {"name":"after","in":"query","schema":{"type":"string"},"description":"Exclusive cursor. Omit to replay from the beginning."}
                    ],
                    "responses":{
                        "200":{"description":"attempt_started, text_delta, attempt_finished, attempt_discarded, then run_end when the Run reaches a terminal state","content":{"text/event-stream":{"schema":{"type":"string"}}}},
                        "204":{"description":"The supplied cursor already includes run_end"},
                        "400":{"description":"Invalid cursor"},"401":{"description":"Missing credential"},
                        "404":{"description":"Run not accessible"}
                    }
                });
            }
            if matches!(method, "post" | "patch") {
                op["requestBody"] =
                    json!({"content":{"application/json":{"schema":{"type":"object"}}}});
            }
            if path == "agents/{id}/interpret" {
                op["summary"] = json!(
                    "One stateless JSON interpretation using the owned Agent's default model"
                );
                op["requestBody"] = json!({"required":true,"content":{"application/json":{"schema":{
                    "type":"object","additionalProperties":false,"required":["instruction","input"],
                    "properties":{"instruction":{"type":"string","minLength":1,"description":"Up to 8192 UTF-8 bytes"},
                        "input":{"type":"object","description":"Up to 65536 bytes of compact JSON"}}
                }}}});
                op["responses"]["422"] = json!({
                    "description":"Rejected interpretation. No partial output is returned.",
                    "content":{"application/json":{"schema":{"type":"object","required":["error"],
                    "properties":{"error":{"enum":["interpret_truncated","interpret_incomplete_json","interpret_invalid_json","interpret_invalid_output"]}}}}}
                });
                op["responses"]["429"] = json!({"description":"Background capacity exhausted"});
            }
            if path == "sessions/{id}/wakeups" {
                if method == "get" {
                    op["parameters"] = json!([{"name":"key","in":"query","required":true,"schema":{"type":"string"}}]);
                } else {
                    op["requestBody"] = json!({"required":true,"content":{"application/json":{"schema":crate::store::Store::wakeup_http_schema()}}});
                    op["responses"]["409"] = json!({"description":"Conflicting key, revision or state. Read the current wakeup before editing."});
                }
                op["summary"] = json!("One-time wakeup for the authenticated owner's Session");
                op["responses"]["200"]["content"]["application/json"]["schema"] = json!({
                    "type":"object","required":["wakeup_id","wakeup_key","revision","agent_id","session_id","state","due_at","reason"],
                    "properties":{
                        "wakeup_id":{"type":"string"},"wakeup_key":{"type":"string"},
                        "revision":{"type":"integer","minimum":1},
                        "agent_id":{"type":"string"},"session_id":{"type":"string"},
                        "state":{"enum":["scheduled","cancelled","delivered"]},
                        "due_at":{"type":["string","null"],"format":"date-time"},
                        "reason":{"type":"string"},"event_id":{"type":"string"},
                        "delivery_id":{"type":"string"},"run_id":{"type":"string"},
                        "original_receipt":{"type":"object","description":"Original result on replay after a later transition"}
                    }
                });
            }
            if path == "agents/{id}" && method == "delete" {
                op["summary"] = json!(
                    "Retire an unreferenced Agent. Owner or admin only. IDs cannot be reused."
                );
                op["requestBody"] = json!({"content":{"application/json":{"schema":{
                    "type":"object","additionalProperties":false,"properties":{"expected_revision":{"type":"string"}}
                }}}});
                op["responses"]["409"] = json!({"description":"Stale revision or a Session or Run still references this Agent."});
            }
            if path == "sessions/{id}" && method == "get" {
                op["responses"]["200"]["content"]["application/json"]["schema"] = json!({
                    "type":"object","properties":{
                        "services":{"$ref":"#/components/schemas/ServiceList"},
                        "unselected_toolsets":{"type":["array","null"],"items":{"type":"string"},
                            "description":"Ordinary OI services selected and granted on the Agent but absent from this Session's pinned services. Null when the catalog is unavailable."}
                    }
                });
            }
            if path == "oi/local" {
                op["summary"] =
                    json!("Find OIS instances on the RA host and indicate existing connections");
            }
            if path == "oi/connect" {
                op["summary"] = json!("Connect an OIS by origin or start a scoped OIS approval");
                op["requestBody"] = json!({"required":true,"content":{"application/json":{"schema":{
                    "type":"object","additionalProperties":false,"required":["url"],"properties":{
                    "url":{"type":"string","format":"uri"},"authorize":{"type":"boolean","default":false}}}}}});
                op["responses"]["200"]["description"] = json!(
                    "connected (instance) or authorization_required (pairing_id, verification_url, user_code, expires_in)"
                );
            }
            if path == "events/{id}/deliveries" && method == "post" {
                op["requestBody"]["content"]["application/json"]["schema"]["properties"]["delivery_contract"] = json!({
                    "type":"object","properties":{
                        "target":{"oneOf":[{"type":"string","format":"uri"},{"type":"object",
                            "properties":{"tool_id":{"type":"string"},"query_tool_id":{"type":"string"}},
                            "required":["tool_id"],"additionalProperties":false}]},
                        "capability":{"type":"string"},"when":{"type":"string"}},
                    "description":"HTTP allowlisted URL or an authorized OI Action ID in the Session. OI requires idempotent or query_by_key with a separate query_tool_id from the same Service."
                });
            }
            if path == "oi/pairings/{pairing_id}/complete" {
                op["summary"] = json!("Poll OIS approval and activate the authorized connection");
                op["responses"]["200"]["description"] =
                    json!("pending or connected; the RA retains the token");
                op["responses"]["410"] = json!({"description":"Pairing expired or rejected"});
            }
            if matches!(
                (path, method),
                ("sessions", "post")
                    | ("sessions/{id}", "patch")
                    | ("sessions/{id}/branches", "post")
                    | ("agents/{id}/tools/preview", "post")
            ) {
                op["requestBody"]["content"]["application/json"]["schema"]["properties"]["workspace"] =
                    json!({"$ref":"#/components/schemas/WorkspaceSelection"});
                let props =
                    &mut op["requestBody"]["content"]["application/json"]["schema"]["properties"];
                props["workspaces"] = json!({"$ref":"#/components/schemas/WorkspaceList"});
                props["services"] = json!({"$ref":"#/components/schemas/ServiceList"});
                if path == "agents/{id}/tools/preview" {
                    props["session_id"] = json!({"type":"string","description":"Preview an existing Session, retaining previously selected unavailable resources."});
                }
            }
            if matches!(
                (path, method),
                ("agents", "post") | ("agents/{id}", "patch")
            ) {
                op["requestBody"]["content"]["application/json"]["schema"]["properties"]["default_workspace"] =
                    json!({"$ref":"#/components/schemas/WorkspaceSelection"});
                let props =
                    &mut op["requestBody"]["content"]["application/json"]["schema"]["properties"];
                props["workspace_policy"] = json!({"enum":["all","selected","none"]});
                props["allowed_workspaces"] = json!({"$ref":"#/components/schemas/WorkspaceList"});
                props["default_workspaces"] = json!({"$ref":"#/components/schemas/WorkspaceList"});
                props["default_services"] = json!({"$ref":"#/components/schemas/ServiceList"});
                props["workspace_code_mode_only"] = json!({"type":"boolean"});
                props["context_plugin"] = json!({"type":["string","null"],"description":"Plugin instance registering loom.context via register_context."});
                props["grants"]["type"] = json!("object");
                props["grants"]["properties"]["toolsets"] = json!({"type":"array","items":{"type":"string"},"description":"Full OI Toolset grants. Selecting an OI Toolset requires this grant or access to individual members."});
                props["grants"]["properties"]["service_hosts"] = json!({
                    "type":"object","description":"Full ordinary Toolset ID to allowed Host IDs. Omit an entry to allow all hosts. An empty list allows none.",
                    "additionalProperties":{"type":"array","uniqueItems":true,"items":{"type":"string","minLength":1}}});
            }
            if path == "agents/{id}/workspaces" {
                op["summary"] = json!(
                    "List project Workspaces available through this Agent's granted OI Services"
                );
            }
            if path == "sessions/{id}" && method == "patch" {
                op["summary"] = json!(
                    "Change workspace or Service sets for future Runs; [] clears, omitted sets stay unchanged"
                );
                op["requestBody"]["required"] = json!(true);
                let schema = &mut op["requestBody"]["content"]["application/json"]["schema"];
                schema["properties"]["expected_revision"] = json!({"type":"string"});
                schema["properties"]["title"] = json!({"type":"string"});
                schema["minProperties"] = json!(1);
                schema["not"] = json!({"required":["workspace","workspaces"]});
                schema["additionalProperties"] = json!(false);
            }
            entry[method] = op;
        }
    }
    let workspace = json!({"oneOf":[{"type":"null"},{"type":"object","additionalProperties":false,
        "required":["instance","workspace_ref"],"properties":{"instance":{"type":"string","minLength":1},
        "workspace_ref":{"type":"string","minLength":1}}}]});
    json!({"openapi":"3.1.0","info":{"title":"Loom Harness","version":env!("CARGO_PKG_VERSION")},"security":[{"bearer":[]}],
        "components":{"securitySchemes":{"bearer":{"type":"http","scheme":"bearer"}},"schemas":{"WorkspaceSelection":workspace,
            "WorkspaceList":{"type":"array","uniqueItems":true,"items":workspace["oneOf"][1]},
            "ServiceList":{"type":"array","uniqueItems":true,"items":{"type":"string","minLength":1},"description":"Full authorized OI Toolset IDs"}}},"paths":paths})
}

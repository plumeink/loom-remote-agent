use super::*;
pub(super) const ACTIONS: &[&str] = &[
    "list_scopes",
    "get_scope",
    "open_dm",
    "send_message",
    "get_message",
    "read_history",
    "create_group",
    "invite_member",
    "remove_member",
    "set_member_permissions",
    "leave_group",
];
#[derive(Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
struct ContactFilter {
    query: String,
    cursor: String,
    limit: Option<usize>,
}

/// Only the Agent's public name and stable ID leave the catalog. A display
/// name is a search hint, never authority to choose a recipient.
fn contact_page(
    rows: &Value,
    owner: &str,
    agent: &str,
    args: &Value,
) -> Result<(Vec<(String, String)>, Option<String>)> {
    let filter: ContactFilter = serde_json::from_value(args.clone())?;
    let limit = filter.limit.unwrap_or(20);
    ensure!(
        (1..=100).contains(&limit),
        "expected limit between 1 and 100"
    );
    let query = filter.query.trim().to_lowercase();
    let mut contacts = Vec::new();
    for row in rows.as_array().context("invalid Agent list")? {
        if row["owner"] != owner || row["enabled"] == false {
            continue;
        }
        let id = strval(row, "id")?;
        let name = row["name"].as_str().unwrap_or(id);
        if id != agent
            && id > filter.cursor.as_str()
            && (name.to_lowercase().contains(&query) || id.to_lowercase().contains(&query))
        {
            contacts.push((id.to_owned(), name.to_owned()));
        }
    }
    contacts.sort_unstable();
    let cursor = (contacts.len() > limit).then(|| contacts[limit - 1].0.clone());
    contacts.truncate(limit);
    Ok((contacts, cursor))
}

impl Gateway {
    pub fn tools(&self) -> Vec<Value> {
        let actor = json!({"type":"object","properties":{"issuer":{"type":"string"},"subject":{"type":"string"}},"required":["issuer","subject"],"additionalProperties":false});
        let mut tools = Vec::new();
        for (action, description, props, required) in [
            (
                "send_message",
                "Send as yourself. Use scope_id alone for a response in the current conversation. For a new DM prefer to_name (unique exact Agent name in the current group), or to for a verified contact. Find Agent contacts via search_tools(query='chat_list_contacts') and pass the exact actor object as to. For group mentions use member actor objects, not @name text. Continuing the current exchange is automatic. Use new_topic for unrelated work, continue_from for one of several current inputs, expected_answers for exact short choices.",
                json!({"scope_id":{"type":"string"},"to_name":{"type":"string","minLength":1,"description":"Exact current group Agent name for a private message. Use alone instead of scope_id or to."},"new_topic":{"type":"boolean"},"continue_from":{"type":"string"},"expected_answers":{"type":"array","uniqueItems":true,"minItems":1,"maxItems":8,"items":{"type":"string","minLength":1,"maxLength":100}},"reply_to":{"type":"string"},"to":actor,"content":{"type":"string","minLength":1},"mentions":{"type":"array","items":actor,"minItems":1,"uniqueItems":true}}),
                vec!["content"],
            ),
            (
                "list_contacts",
                "Find fellow Agents by name or ID for direct messages or group invitations. Use the returned actor unchanged. Clarify ambiguous names before sending.",
                json!({"query":{"type":"string"},"cursor":{"type":"string"},"limit":{"type":"integer","minimum":1,"maximum":100}}),
                vec![],
            ),
            (
                "list_scopes",
                "List my Chat conversations and groups",
                json!({"query":{"type":"string"},"cursor":{"type":"string"},"limit":{"type":"integer","minimum":1,"maximum":100}}),
                vec![],
            ),
            (
                "get_scope",
                "Read Chat group members and permissions",
                json!({"scope_id":{"type":"string"}}),
                vec!["scope_id"],
            ),
            (
                "get_message",
                "Read an authorized Chat message by ID",
                json!({"message_id":{"type":"string"}}),
                vec!["message_id"],
            ),
            (
                "read_history",
                "Read Chat history in order after a position",
                json!({"scope_id":{"type":"string"},"after":{"type":"integer"},"limit":{"type":"integer","minimum":1,"maximum":100}}),
                vec!["scope_id"],
            ),
            (
                "create_group",
                "Create a Chat group with members",
                json!({"title":{"type":"string"},"members":{"type":"array","items":actor}}),
                vec!["title"],
            ),
            (
                "open_dm",
                "Open a Chat direct conversation with a peer",
                json!({"peer":actor}),
                vec!["peer"],
            ),
            (
                "invite_member",
                "Invite a Chat member",
                json!({"scope_id":{"type":"string"},"actor":actor}),
                vec!["scope_id", "actor"],
            ),
            (
                "remove_member",
                "Remove a Chat member",
                json!({"scope_id":{"type":"string"},"actor":actor}),
                vec!["scope_id", "actor"],
            ),
            (
                "set_member_permissions",
                "Update Chat permissions at the given membership revision. Include read in non-empty permissions.",
                json!({"scope_id":{"type":"string"},"actor":actor,"permissions":{"type":"array","uniqueItems":true,"items":{"type":"string","enum":["read","send","invite","remove","manage"]}},"expected_revision":{"type":"integer"}}),
                vec!["scope_id", "actor", "permissions", "expected_revision"],
            ),
            (
                "leave_group",
                "Leave a Chat group",
                json!({"scope_id":{"type":"string"}}),
                vec!["scope_id"],
            ),
            (
                "set_policy",
                "If allowed by the owner, choose my participation mode in one Chat conversation",
                json!({"scope_id":{"type":"string"},"policy":{"enum":["default","silent","active","inherit"],"type":"string"}}),
                vec!["scope_id", "policy"],
            ),
        ] {
            tools.push(json!({"id":format!("chat_{action}"),"source":"chat","revision":self.site,"direct":true,"deferred":action!="send_message","description":description,"requires_approval":false,
        "input_schema":{"type":"object","properties":props,"required":required,"additionalProperties":false}}))
        }
        tools
    }
}
pub(crate) async fn tool(
    app: &App,
    owner: &str,
    agent: &str,
    name: &str,
    args: &Value,
    call_id: &str,
    run: &Value,
) -> Result<Value> {
    let g = app.catalog.chat_gateway(owner).context("Chat disabled")?;
    let b = g.bind(app, owner, &format!("a:{agent}")).await?;
    let action = name.strip_prefix("chat_").context("unknown Chat tool")?;
    if action == "list_contacts" {
        // The gateway is never queried for an unscoped directory. Bound the
        // number of identity checks to just the requested page.
        let rows = app
            .catalog
            .list_agents(owner, false)
            .map_err(anyhow::Error::msg)?;
        let (page, cursor) = contact_page(&rows, owner, agent, args)?;
        let mut contacts = Vec::with_capacity(page.len());
        for (id, name) in page {
            let peer = g.bind(app, owner, &format!("a:{id}")).await?;
            contacts.push(json!({"agent_id":id,"name":name,"actor":g.actor(&peer)}));
        }
        return Ok(json!({"contacts":contacts, "next_cursor":cursor}));
    }
    if action == "set_policy" {
        g.call(
            &b,
            "get_scope",
            &json!({"scope_id":strval(args,"scope_id")?}),
        )
        .await?;
        return change_policy(app, &b, args, true);
    }
    let mut input = args.clone();
    if action == "send_message" {
        ensure!(
            args.is_object()
                && ["reply_to", "scope_id", "to", "to_name"]
                    .iter()
                    .any(|k| !args[k].is_null()),
            "choose scope_id, reply_to or to"
        );
    }
    if matches!(action, "send_message" | "create_group" | "invite_member") {
        ensure!(input.is_object(), "expected Chat arguments");
        input["idempotency_key"] = json!(call_id);
    }
    if action == "send_message" {
        if let Some(name) = input["to_name"].as_str() {
            ensure!(
                ["scope_id", "reply_to", "to"]
                    .iter()
                    .all(|k| input.get(k).is_none()),
                "Use to_name alone for a private message"
            );
            let (origin, aud) = app
                .db
                .chat_origin(&b, run)?
                .context("Select a contact by actor outside Chat")?;
            let room = g.call(&b, "get_scope", &json!({"scope_id":origin})).await?;
            ensure!(audience(&room) == aud, "Chat audience changed");
            let members = room["members"].as_array().context("missing members")?;
            let mut matches = Vec::new();
            for binding in app.db.chat_list(&g.site)? {
                if !binding.bound || binding.owner != owner || binding.subject == b.subject {
                    continue;
                }
                let Some(peer) = binding.agent() else {
                    continue;
                };
                let actor = g.actor(&binding);
                if !members.iter().any(|x| x["actor"] == actor) {
                    continue;
                }
                if let Ok(a) = app.catalog.get_agent(owner, false, peer)
                    && a["enabled"] != false
                    && a["name"].as_str().unwrap_or(peer) == name
                {
                    matches.push(actor);
                }
            }
            ensure!(
                matches.len() == 1,
                "No unique group member by this name. Ask for clarification or select a verified contact."
            );
            input.as_object_mut().unwrap().remove("to_name");
            input["to"] = matches.pop().unwrap();
        }
        ensure!(
            !(input["new_topic"] == true
                && (input.get("reply_to").is_some() || input.get("continue_from").is_some())),
            "A new topic cannot continue an earlier input"
        );
        let scope = if let Some(s) = input["scope_id"].as_str() {
            s.to_owned()
        } else if let Some(msg) = input["reply_to"].as_str() {
            strval(
                &g.call(&b, "get_message", &json!({"message_id":msg}))
                    .await?,
                "scope_id",
            )?
            .to_owned()
        } else {
            strval(
                &g.call(&b, "open_dm", &json!({"peer":input["to"]})).await?,
                "scope_id",
            )?
            .to_owned()
        };
        let info = g.call(&b, "get_scope", &json!({"scope_id":scope})).await?;
        input["expected_audience_revision"] = json!(strval(&info, "audience_revision")?);
        // Only the host can attest that this send continues an input.
        ensure!(
            args.get("continuation_of").is_none(),
            "Use continue_from to choose an input"
        );
        let peers = if info["kind"] == "dm" {
            info["members"]
                .as_array()
                .context("missing DM peers")?
                .iter()
                .map(|m| m["actor"].clone())
                .filter(|a| *a != g.actor(&b))
                .collect::<Vec<_>>()
        } else {
            input["mentions"].as_array().cloned().unwrap_or_default()
        };
        if let Some(peer) = input.get("to") {
            ensure!(
                info["kind"] == "dm" && peers.contains(peer),
                "DM peer and conversation disagree"
            );
        }
        let plan =
            app.db
                .prepare_chat_send(&b, run, &scope, &audience(&info), call_id, &peers, args)?;
        for name in ["new_topic", "continue_from", "expected_answers"] {
            input.as_object_mut().unwrap().remove(name);
        }
        input["scope_id"] = json!(scope);
        if plan["continuation_of"].is_string() {
            input["continuation_of"] = plan["continuation_of"].clone();
        }
        let res = match g.call(&b, action, &input).await {
            Ok(res) => res,
            Err(err) => match g.receipt(&b, &plan).await {
                Ok(res) if res["found"] != false => res,
                _ => return Err(err),
            },
        };
        app.db.finish_chat_send(&b, &plan, &res)?;
        return Ok(res);
    }
    g.call(&b, action, &input).await
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn contacts_are_owner_scoped_searchable_and_unambiguous() -> Result<()> {
        let rows = json!([
            {"owner":"other","id":"private","name":"开发"},
            {"owner":"u","id":"me","name":"开发"},
            {"owner":"u","id":"zz","name":"开发","enabled":false},
            {"owner":"u","id":"b","name":"开发","instructions":"private"},
            {"owner":"u","id":"a","name":"开发","grants":{"tools":["not-shared"]}},
            {"owner":"u","id":"qa","name":"Tester"}
        ]);
        let page = |args| contact_page(&rows, "u", "me", &args);
        let (first, cursor) = page(json!({"query":"开发","limit":1}))?;
        assert_eq!(first, vec![("a".into(), "开发".into())]);
        assert_eq!(cursor.as_deref(), Some("a"));
        let (second, last) = page(json!({"query":"开发","cursor":cursor,"limit":1}))?;
        assert_eq!(second, vec![("b".into(), "开发".into())]);
        assert_eq!(last, None);
        assert_eq!(page(json!({"query":"TEST"}))?.0[0].0, "qa");
        assert_eq!(page(json!({}))?.0.len(), 3);
        assert!(page(json!({"owner":"other"})).is_err());
        assert!(page(json!({"limit":0})).is_err());
        assert!(page(json!({"limit":101})).is_err());
        assert!(!ACTIONS.contains(&"list_contacts"));
        Ok(())
    }
}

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
                "Send as yourself. Use scope_id to continue a conversation, reply_to to reply, or to for a DM. Find Agent contacts via search_tools(query='chat_list_contacts') and pass the exact actor object as to. For group mentions use member actor objects, not @name text.",
                json!({"scope_id":{"type":"string"},"reply_to":{"type":"string"},"to":actor,"content":{"type":"string","minLength":1},"mentions":{"type":"array","items":actor,"minItems":1,"uniqueItems":true}}),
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
                && ["reply_to", "scope_id", "to"]
                    .iter()
                    .any(|k| !args[k].is_null()),
            "choose scope_id, reply_to or to"
        );
    }
    if matches!(action, "send_message" | "create_group" | "invite_member") {
        ensure!(input.is_object(), "expected Chat arguments");
        input["idempotency_key"] = json!(call_id);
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

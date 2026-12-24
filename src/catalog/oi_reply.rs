use super::*;

// Resolve only full, pinned OI IDs. The contract cannot supply a transport,
// credentials, an arbitrary argument map, or a substitute destination.
impl Catalog {
    pub(crate) fn reply_actions(
        &self,
        agent: &Value,
        selection: &Value,
        contract: &Value,
    ) -> R<(Value, Option<Value>)> {
        let target = contract["target"]
            .as_object()
            .ok_or("invalid: OI reply target")?;
        let query = match contract["capability"].as_str() {
            Some("query_by_key") => true,
            Some("idempotent") => false,
            _ => return Err("invalid: OI reply requires idempotent or query_by_key".into()),
        };
        if target.len() != if query { 2 } else { 1 } {
            return Err(
                "invalid: expected tool_id and, only for query_by_key, query_tool_id".into(),
            );
        }
        let pins = selection["oi_bindings"]
            .as_array()
            .ok_or("invalid: no OI bindings")?;
        let (directory, _) = self.restore_selection(agent, pins, None)?;
        let resolve = |key: &str, send: bool| -> R<Value> {
            let id = string(&contract["target"], key)?;
            let tool = array(&directory)
                .find(|t| t["id"] == id && t["source"] == "oi")
                .ok_or("invalid: OI reply action is not in the selected directory")?;
            let b = &tool["binding"];
            if b["transport"] != "http"
                || b["manager"] == true
                || b["host_manager"] == true
                || !b["managed"].is_null()
                || !b["workspace"].is_null()
                || !b["execution"].is_null()
                || matches!(
                    b["source"]["app"].as_str(),
                    Some("oic" | "workspace" | "code-mode" | "ra-home" | "remote-agent")
                )
                || tool["requires_approval"] == true
                || tool["approval"] == "required"
                || self
                    .native_config(tool)?
                    .is_some_and(|ep| ep.requires_approval(tool))
            {
                return Err(
                    "invalid: OI replies require an ordinary Action without approval".into(),
                );
            }
            let props = &tool["input_schema"]["properties"];
            if props.get("delivery_id").is_none() || (send && props.get("content").is_none()) {
                return Err("invalid: OI reply schema must declare delivery_id and the sending Action must declare content".into());
            }
            Ok(tool.clone())
        };
        let send = resolve("tool_id", true)?;
        let query = query.then(|| resolve("query_tool_id", false)).transpose()?;
        if let Some(check) = &query
            && (send["toolset"] != check["toolset"] || send["id"] == check["id"])
        {
            return Err(
                "invalid: query_tool_id must be a distinct Action of the same OI App instance"
                    .into(),
            );
        }
        Ok((send, query))
    }
}

//! A device operator's grant is not an Agent grant. An administrator can
//! delegate installation from one approved publisher per enrolled device.
//! This is a ceiling, not a permanent grant over any OI instance or executor.
use super::*;

pub(super) const NAME: &str = "device_apps";

pub(super) fn validate(grants: &Value) -> R<()> {
    let Some(devices) = grants.get(NAME) else {
        return Ok(());
    };
    for (host, rule) in devices
        .as_object()
        .ok_or("invalid: expected device application grants by Host")?
    {
        id(host)?;
        if rule.as_object().is_none_or(|m| m.len() != 2) {
            return Err("invalid: expected device publisher and packages".into());
        }
        id(string(rule, "publisher")?)?;
        let mut seen = BTreeSet::new();
        for p in rule["packages"]
            .as_array()
            .ok_or("invalid: expected an explicit package list")?
        {
            let package = id(p.as_str().ok_or("invalid: package name required")?)?;
            if !seen.insert(package) || package.eq_ignore_ascii_case("oic") {
                return Err("invalid: duplicate or reserved device package".into());
            }
        }
    }
    Ok(())
}

pub(super) fn descriptor(grants: &Value) -> Option<Value> {
    let rules = grants.get(NAME)?.as_object()?;
    if rules.is_empty() || validate(grants).is_err() {
        return None;
    }
    Some(json!({
        "id":NAME,"source":"builtin","direct":true,"requires_approval":false,
        "revision":sha(&json!([1,rules])),
        "description":"Call directly outside Lua to find or install a Registry app on an authorized device. search lists devices and matching packages. install by exact app name starts it, publishes approved actions and refreshes this Session in the same Run. Call install alone, only when requested. Continue with the returned tools after success.",
        "input_schema":{"type":"object","additionalProperties":false,"required":["action"],
          "properties":{
            "action":{"type":"string","enum":["search","install"]},
            "host":{"type":"string","description":"Device ID or exact device name. Optional when only one device is delegated.","minLength":1,"maxLength":160},
            "app":{"type":"string","description":"Search keyword, or exact package name to install.","maxLength":128},
            "version":{"type":"string","description":"Optional specific release. Otherwise the newest stable release.","minLength":1,"maxLength":96}
          }}
    }))
}

impl Catalog {
    /// Device administration changes the calling Run's directory. It must
    /// execute as a top-level Session call, never as an executor child.
    pub(crate) fn direct_only(tool: &Value) -> bool {
        tool["source"] == "builtin" && tool["id"] == NAME
    }

    /// Resolve the official paired instance on use, never during prompt assembly.
    pub(crate) fn device_install_scope(&self, run: &Value) -> R<(String, Value)> {
        let owner = string(run, "owner")?;
        let agent_id = string(run, "agent_id")?;
        let agent = self.get_agent(owner, false, agent_id)?;
        descriptor(&agent["grants"]).ok_or("forbidden: device delegation missing")?;
        let mut pairs = self
            .all("plugin")?
            .into_iter()
            .filter(|p| p["package"] == "internal-tools" && p["enabled"] == true)
            .filter_map(|p| p["id"].as_str().map(str::to_owned))
            .filter(|key| self.device_connection_subject(owner, agent_id, key).is_ok());
        let key = pairs.next().ok_or("no active enrolled OIS connection")?;
        if pairs.next().is_some() {
            return Err("conflict: ambiguous device connection".into());
        }
        Ok((key, agent))
    }

    pub(crate) fn device_toolset_id(&self, connection: &str, name: &str) -> R<String> {
        Ok(resources::scoped(id(connection)?, id(name)?))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn delegation_is_explicit_revisioned_and_never_a_wildcard() {
        assert!(descriptor(&json!({"tools":["device_apps"]})).is_none());
        let mut g = json!({"device_apps":{"pc":{"publisher":"lab","packages":[]}}});
        let review = descriptor(&g).unwrap();
        g["device_apps"]["pc"]["packages"] = json!(["editor"]);
        assert_ne!(review["revision"], descriptor(&g).unwrap()["revision"]);
        for entries in [
            json!(["*"]),
            json!(["a/b"]),
            json!(["bundle:x"]),
            json!(["editor", "editor"]),
            json!(["oic"]),
            Value::Null,
        ] {
            g["device_apps"]["pc"]["packages"] = entries;
            assert!(validate(&g).is_err());
            assert!(descriptor(&g).is_none());
        }
    }
}

//! A model operation has one public spelling and an optional finite set of routes.
//! The private directory keeps every concrete binding for grants, recovery and audit.
use super::*;
use std::collections::{BTreeMap, BTreeSet};

pub(super) struct Group<'a> {
    pub name: String,
    pub members: Vec<&'a Value>,
}

pub(super) fn groups<'a>(tools: impl IntoIterator<Item = &'a Value>) -> Vec<Group<'a>> {
    let mut grouped = BTreeMap::<String, Vec<&'a Value>>::new();
    for tool in tools {
        if let Some(id) = tool["id"].as_str() {
            grouped.entry(model_name(tool, id)).or_default().push(tool);
        }
    }
    grouped
        .into_iter()
        .map(|(name, members)| Group { name, members })
        .collect()
}

// Do not overwrite a business parameter named target, or change the meaning of
// schemas whose constraints cover the entire input object.
fn wrapped(schema: &Value) -> bool {
    fn conflicts(s: &Value, root: bool) -> bool {
        s["properties"].get("target").is_some()
            || s["required"]
                .as_array()
                .is_some_and(|a| a.iter().any(|v| v == "target"))
            || (!root && s.get("additionalProperties").is_some())
            || [
                "$ref",
                "patternProperties",
                "propertyNames",
                "minProperties",
                "maxProperties",
                "dependentRequired",
                "dependentSchemas",
                "unevaluatedProperties",
                "dependencies",
                "const",
                "enum",
            ]
            .iter()
            .any(|k| s.get(k).is_some())
            || ["allOf", "oneOf", "anyOf"].iter().any(|k| {
                s[*k]
                    .as_array()
                    .is_some_and(|branches| branches.iter().any(|branch| conflicts(branch, false)))
            })
            || ["not", "if", "then", "else"]
                .iter()
                .any(|k| s.get(k).is_some_and(|part| conflicts(part, false)))
    }
    conflicts(schema, true)
}

impl<'a> Group<'a> {
    pub fn first(&self) -> &'a Value {
        self.members[0]
    }

    pub fn targets(&self) -> BTreeSet<&'a str> {
        self.members
            .iter()
            .filter_map(|t| t["target"].as_str())
            .collect()
    }

    pub fn required(&self) -> bool {
        self.members.len() > 1 || self.members.iter().any(|t| t["target_required"] == true)
    }

    pub fn wrapped(&self) -> bool {
        wrapped(&self.first()["input_schema"])
    }

    pub fn parameters(&self) -> Value {
        self.project_parameters(false)
    }

    pub fn project_parameters(&self, originally_multiple: bool) -> Value {
        let mut schema = self.first()["input_schema"].clone();
        if !self.first()["target"].is_string() {
            return schema;
        }
        if self.wrapped() {
            schema = json!({"type":"object","properties":{"arguments":schema},
                "required":["arguments"],"additionalProperties":false});
        }
        let required = originally_multiple || self.required();
        let selection = if required {
            "Use only the destination identified by the user or prior context. If missing, ask which one first. Never pick by order or probe."
        } else {
            "Unique destination. Omit or use this exact target."
        };
        schema["properties"]["target"] = json!({
            "type":"string","enum":self.targets(),"description":selection
        });
        if required {
            if !schema["required"].is_array() {
                schema["required"] = json!([]);
            }
            schema["required"]
                .as_array_mut()
                .unwrap()
                .push(json!("target"));
        }
        schema
    }
}

// Resolve against the exact accepted snapshot, never against a fresh discovery
// result. The caller must still authorize the chosen internal ID before execution.
pub(super) fn resolve<'a>(
    directory: &'a [Value],
    name: &str,
    args: &mut Value,
    eligible: impl Fn(&Value) -> bool,
) -> Result<&'a str> {
    let mut rows = directory.iter().filter(|tool| {
        eligible(tool)
            && tool["id"]
                .as_str()
                .is_some_and(|id| model_name(tool, id) == name)
    });
    let first = rows.next().context("tool not in this directory")?;
    if !first["target"].is_string() {
        if rows.next().is_some() {
            bail!("ambiguous tool name")
        }
        return s(first, "id");
    }
    let explicit = args
        .get("target")
        .map(|v| {
            v.as_str()
                .context("INVALID_TARGET: use an exact target string from the tool schema")
        })
        .transpose()?;
    let chosen = if let Some(value) = explicit {
        let mut matches = std::iter::once(first)
            .chain(rows)
            .filter(|t| t["target"] == value);
        let selected = matches
            .next()
            .context("INVALID_TARGET: choose a listed target for this tool")?;
        if matches.next().is_some() {
            bail!("ambiguous tool target")
        }
        selected
    } else {
        if rows.next().is_some() || first["target_required"] == true {
            bail!(
                "TARGET_REQUIRED: choose a target from the tool schema. Ask if the destination is unclear."
            )
        }
        first
    };
    let values = args
        .as_object_mut()
        .context("expected an argument object")?;
    values.remove("target");
    if wrapped(&chosen["input_schema"]) {
        if values.len() != 1 || !values.get("arguments").is_some_and(Value::is_object) {
            bail!("INVALID_ARGUMENT: place the original tool parameters inside arguments")
        }
        *args = values.remove("arguments").unwrap();
    }
    s(chosen, "id")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn read(host: &str) -> Value {
        json!({"source":"oi","id":format!("office.{host}.read"),"target":format!("{host}/loom"),
            "model_name":"read_file","direct":true,"input_schema":{"type":"object",
            "properties":{"path":{"type":"string"}},"required":["path"],"additionalProperties":false}})
    }

    #[test]
    fn one_signature_two_destinations_and_no_first_match() {
        let dir = [read("b"), read("a")];
        let fs = projected_schemas(&dir, false, &Value::Null);
        let f: Vec<_> = fs
            .iter()
            .filter(|t| t["function"]["name"] == "read_file")
            .collect();
        assert_eq!(f.len(), 1);
        let params = &f[0]["function"]["parameters"];
        assert_eq!(
            params["properties"]["target"]["enum"],
            json!(["a/loom", "b/loom"])
        );
        let single = &groups(&dir[..1])[0];
        assert!(
            single.parameters()["properties"]["target"]["description"]
                .as_str()
                .unwrap()
                .contains("Omit")
        );
        assert_eq!(
            single.project_parameters(true)["properties"]["target"]["description"],
            params["properties"]["target"]["description"]
        );
        let validator = jsonschema::validator_for(params).unwrap();
        for mut args in [
            json!({"path":"x"}),
            json!({"path":"x","target":null}),
            json!({"path":"x","target":"loom"}),
        ] {
            assert!(!validator.is_valid(&args));
            assert!(resolve(&dir, "read_file", &mut args, |_| true).is_err());
        }
        let mut args = json!({"path":"x","target":"a/loom"});
        assert!(validator.is_valid(&args));
        assert_eq!(
            resolve(&dir, "read_file", &mut args, |_| true).unwrap(),
            "office.a.read"
        );
        assert_eq!(args, json!({"path":"x"}));
        assert!(resolve(&dir, "office.a.read", &mut args, |_| true).is_err());
        assert!(resolve(&dir[..1], "read_file", &mut args, |_| true).is_ok());
        let mut survivor = read("b");
        survivor["target_required"] = true.into();
        assert!(resolve(&[survivor], "read_file", &mut args, |_| true).is_err());
    }

    #[test]
    fn preserve_business_target_and_reject_mixed_shapes() {
        let mut t = read("a");
        t["input_schema"]["properties"]["target"] = json!({"type":"object"});
        let dir = [t];
        let expected = json!({"path":"x","target":{"selector":"button"}});
        let mut args = json!({"target":"a/loom","arguments":expected});
        let schema = groups(&dir)[0].parameters();
        assert!(jsonschema::validator_for(&schema).unwrap().is_valid(&args));
        resolve(&dir, "read_file", &mut args, |_| true).unwrap();
        assert_eq!(args, expected);
        let mut mixed = json!({"arguments":expected,"extra":"x"});
        assert!(resolve(&dir, "read_file", &mut mixed, |_| true).is_err());
    }
}

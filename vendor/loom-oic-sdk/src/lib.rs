//! OIC SDK host binding. The embedding host supplies the Core transport
//! and transaction; no Redis credentials enter an action or its arguments.
use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct Source {
    pub channel: String,
    pub app: String,
    pub action: String,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Publication {
    pub instance_ref: String,
    pub action: String,
    pub expected_source: Source,
}
impl Publication {
    pub fn parse(body: &Value) -> Result<Self> {
        let p: Self = serde_json::from_value(body.clone())?;
        for part in [
            &p.instance_ref,
            &p.action,
            &p.expected_source.app,
            &p.expected_source.channel,
            &p.expected_source.action,
        ] {
            ensure!(!part.trim().is_empty(), "missing source binding");
        }
        ensure!(body["arguments"].is_object(), "expected action arguments");
        Ok(p)
    }
    pub fn routing_key(&self) -> String {
        format!("channel:{}", self.expected_source.channel)
    }
    pub fn matches(&self, body: &Value) -> bool {
        self.instance_ref == body["instance_ref"]
            && self.action == body["action"]
            && serde_json::from_value::<Source>(body["expected_source"].clone())
                .is_ok_and(|s| s == self.expected_source)
    }
    pub fn invoke(&self, args: Value) -> Result<Value> {
        ensure!(args.is_object(), "expected action arguments");
        let mut body = serde_json::to_value(self)?;
        body["arguments"] = args;
        Ok(body)
    }
}
pub fn result(id: &str, output: Value) -> Value {
    json!({"call_id":id,"result":output})
}
pub fn reject(id: &str, code: &str, message: &str) -> Value {
    json!({"call_id":id,"error":{"code":code,"message":message}})
}
pub fn registration(channel: &str, apps: Value) -> Result<Value> {
    ensure!(!channel.is_empty(), "empty channel");
    for app in apps.as_array().context("empty app registration")? {
        ensure!(
            app["app"].is_string() && app["actions"].is_array(),
            "invalid app"
        );
    }
    Ok(json!({"channel_id":channel,"apps":apps}))
}

pub mod native;

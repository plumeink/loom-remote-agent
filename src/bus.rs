//! Transports deliver stable event references. SQLite owns the outbox and
//! each logical consumer's committed effects.

use crate::store::Store;
use anyhow::{Context, Result};
use serde_json::Value;
use std::{sync::Arc, time::Duration};
use tokio::{task::JoinHandle, task::JoinSet, time::sleep};

mod local;
pub use local::LocalBus;
mod lua_subscriptions;
pub(crate) use lua_subscriptions::{spawn_plugin_bus, subscription_group};
#[cfg(test)]
mod tests;

use loom_core::bus::dispatch::{Consumer, EventSource, consume_batch, pace};
#[cfg(test)]
use loom_core::bus::{BATCH, Batch, BusFuture, Entry, OutboxPublisher, dispatch::publish_pending};
pub use loom_core::bus::{EventBus, RedisBus, dispatch::spawn_bus};

type Commit = dyn Fn(&Store, &str, &Value) -> Result<()> + Send + Sync;

#[derive(Clone)]
pub struct Subscription {
    group: String,
    owner: Option<String>,
    event_types: Vec<String>,
    commit: Arc<Commit>,
}

impl Subscription {
    /// Internal host subscription. No unrestricted constructor is exposed to plugins.
    pub fn runtime() -> Self {
        Self::new("runtime".into(), None, vec![])
    }

    /// `id` includes the plugin instance and its stable subscription identity.
    /// Group names include the authorization scope so two tenants never share progress.
    pub fn scoped(id: &str, owner: &str, event_types: Vec<String>) -> Self {
        let group = serde_json::json!(["subscription", owner, id]).to_string();
        Self::new(group, Some(owner.to_owned()), event_types)
    }

    fn new(group: String, owner: Option<String>, event_types: Vec<String>) -> Self {
        Self {
            group,
            owner,
            event_types,
            commit: Arc::new(|store, group, event| {
                store.consume_event(group, event_key(event)?)?;
                Ok(())
            }),
        }
    }

    /// For a plugin handler, commit its resulting actions and the deduplication
    /// marker together. A transient failure leaves the transport entry pending.
    pub fn with_commit(
        mut self,
        commit: impl Fn(&Store, &str, &Value) -> Result<()> + Send + Sync + 'static,
    ) -> Self {
        self.commit = Arc::new(commit);
        self
    }

    pub fn group(&self) -> &str {
        &self.group
    }

    fn matches(&self, event: &Value) -> bool {
        self.owner
            .as_ref()
            .is_none_or(|owner| event["owner"].as_str() == Some(owner))
            && (self.event_types.is_empty()
                || self
                    .event_types
                    .iter()
                    .any(|ty| event["type"].as_str() == Some(ty)))
    }
}

fn event_key(event: &Value) -> Result<&str> {
    event["event_id"]
        .as_str()
        .or_else(|| event["id"].as_str())
        .context("stored event has no stable ID")
}

impl EventSource for Store {
    fn unpublished(&self, limit: usize) -> Result<Vec<String>> {
        self.pending_events(limit)?
            .iter()
            .map(|e| Ok(event_key(e)?.to_string()))
            .collect()
    }
    fn mark_published(&self, id: &str) -> Result<()> {
        Ok(self.published(id)?)
    }
}

impl Consumer<Store> for Subscription {
    fn group(&self) -> &str {
        &self.group
    }
    fn commit(&self, store: &Store, id: &str) -> Result<()> {
        if let Some(event) = store.event_by_id(id)?
            && self.matches(&event)
        {
            (self.commit)(store, self.group(), &event)?;
        }
        Ok(())
    }
}

#[cfg(test)]
use super::{BATCH, EventBus};
use crate::store::Store;
use anyhow::Result;
use loom_core::bus::dispatch::LocalQueue;

pub type LocalBus = loom_core::bus::dispatch::LocalBus<Store>;

impl LocalQueue for Store {
    fn claim(
        &self,
        group: &str,
        limit: usize,
        lease_ms: i64,
    ) -> Result<Vec<(i64, String, String)>> {
        Ok(self.claim_local_events(group, limit, lease_ms)?)
    }
    fn confirm(&self, group: &str, seq: i64, lease: &str) -> Result<()> {
        Ok(self.ack_local_event(group, seq, lease)?)
    }
}

#[cfg(test)]
mod tests;

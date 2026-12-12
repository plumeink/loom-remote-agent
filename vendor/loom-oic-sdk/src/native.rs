//! OIS protocol v1 over a Core link. The host commits application effects
//! and the outbox in its own transaction. Never hold that transaction over IO.
use crate::Publication;
use anyhow::Result;
use chrono::{SecondsFormat, Utc};
use loom_core::{
    bus::Link,
    wire::{Envelope, Peer},
};
use serde_json::{Value, json};
use std::time::{Duration, Instant};
use uuid::Uuid;

fn deadline(seconds: i64) -> String {
    (Utc::now() + chrono::Duration::seconds(seconds)).to_rfc3339_opts(SecondsFormat::Millis, true)
}

/// A catalog can explicitly specify no routing key for a shared receiver.
/// Older device publications derive the key from their channel.
pub fn invoke(peer: &Peer, request: &str, body: Value, route: Option<&Value>) -> Result<Envelope> {
    let binding = Publication::parse(&body)?;
    let fallback = binding.routing_key();
    let routing = match route {
        Some(Value::Null) => None,
        Some(Value::String(key)) if !key.is_empty() => Some(key.as_str()),
        None => Some(fallback.as_str()),
        _ => anyhow::bail!("invalid OIS resource binding"),
    };
    peer.command("oi.invoke", request, routing, &deadline(90), body)
}

pub fn publish(peer: &Peer, id: &str, projection: Value) -> Result<Envelope> {
    peer.event(
        "oi.publish",
        id,
        json!([{"id":"oi.events","revision":"1"}]),
        projection,
    )
}

pub fn control(peer: &Peer, request: &str, cancel: bool) -> Result<Envelope> {
    peer.command(
        if cancel { "oi.cancel" } else { "oi.status" },
        &format!("control:{}", Uuid::new_v4()),
        None,
        &deadline(60),
        json!({"request_id":request}),
    )
}

/// Completion of receive/quarantine means the transaction has committed.
/// Returning an error leaves the frame pending for the same consumer group.
pub trait Host: Sync {
    fn queue_registration(&self, command: &Envelope) -> Result<()>;
    fn reconcile(&self, stream: &str) -> Result<()>;
    fn pending(&self, stream: &str, limit: i64) -> Result<Vec<Envelope>>;
    fn sent(&self, message: &Envelope) -> Result<()>;
    fn receive(&self, message: &Envelope) -> impl std::future::Future<Output = Result<()>> + Send;
    fn quarantine(&self, id: &str, reason: &str) -> Result<()>;
    fn committed(&self) {}
}

/// A single worker of the endpoint. Multiple workers share a durable outbox
/// and a consumer group. A client-only host supplies no manifest.
pub struct Client {
    link: Link,
    stream: String,
    advertise: Instant,
    inspect: Instant,
}

impl Client {
    pub fn new(redis_url: &str, peer: Peer) -> Result<Self> {
        let now = Instant::now();
        Ok(Self {
            stream: peer.stream(true),
            link: Link::new(redis_url, peer)?,
            advertise: now,
            inspect: now,
        })
    }
    /// Call again on transient errors with a bounded delay. This retains the
    /// pending-claim cursor and the original host-side request identities.
    pub async fn poll(&mut self, host: &impl Host, manifest: Option<&Value>) -> Result<bool> {
        if let Some(doc) = manifest.filter(|_| Instant::now() >= self.advertise) {
            let cmd = self.link.peer.command(
                "oi.register",
                &format!("register:{}", Uuid::new_v4()),
                None,
                &deadline(45),
                doc.clone(),
            )?;
            host.queue_registration(&cmd)?;
            self.advertise = Instant::now() + Duration::from_secs(60);
        }
        if Instant::now() >= self.inspect {
            host.reconcile(&self.stream)?;
            self.inspect = Instant::now() + Duration::from_millis(750);
        }
        let out = host.pending(&self.stream, 32)?;
        for e in &out {
            self.link.publish(e).await?;
            host.sent(e)?;
        }
        let frames = self.link.receive().await?;
        let busy = !out.is_empty() || !frames.is_empty();
        for frame in frames {
            match frame.envelope {
                Ok(e) => host.receive(&e).await?,
                Err(_) => host.quarantine(&frame.id, "invalid envelope")?,
            }
            self.link.ack(&frame.id).await?;
            host.committed();
        }
        Ok(busy)
    }
}

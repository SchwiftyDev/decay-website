//! Transactional outbox.
//!
//! Producers enqueue inside the same transaction as the state change. Consumers
//! are idempotent and deduplicated by the producer's idempotency key. The trait
//! has a Postgres implementation and an in-memory test double with the same
//! observable rules.
//!
//! @requirements F-10

use std::collections::BTreeMap;
use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use serde::{Deserialize, Serialize};
use sqlx::{PgPool, Row};
use uuid::Uuid;

use crate::error::{Error, Result};
use crate::ids::IdempotencyKey;

/// A new event, before it is stored.
#[derive(Clone, Debug)]
pub struct NewOutboxEvent {
    /// Consumer family.
    pub topic: String,
    /// Producer idempotency key.
    pub idempotency_key: IdempotencyKey,
    /// Opaque JSON body. Never a password, token or personal narrative.
    pub payload: serde_json::Value,
}

impl NewOutboxEvent {
    /// Validate and construct.
    pub fn new(
        topic: impl Into<String>,
        idempotency_key: IdempotencyKey,
        payload: serde_json::Value,
    ) -> Result<Self> {
        let topic = topic.into();
        if topic.is_empty()
            || topic.len() > 64
            || !topic
                .bytes()
                .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'.' | b'_' | b'-'))
        {
            return Err(Error::Parse("invalid outbox topic".to_owned()));
        }
        Ok(Self {
            topic,
            idempotency_key,
            payload,
        })
    }
}

/// A stored event.
#[derive(Clone, Debug)]
pub struct OutboxEvent {
    /// Message identity.
    pub id: Uuid,
    /// Consumer family.
    pub topic: String,
    /// Producer key.
    pub idempotency_key: IdempotencyKey,
    /// Body.
    pub payload: serde_json::Value,
    /// Creation time.
    pub created_at: i64,
    /// Attempts so far.
    pub attempts: u32,
}

impl From<StoredEvent> for OutboxEvent {
    fn from(stored: StoredEvent) -> Self {
        Self {
            id: stored.id,
            topic: stored.topic,
            idempotency_key: stored.idempotency_key,
            payload: stored.payload,
            created_at: stored.created_at,
            attempts: stored.attempts,
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
struct StoredEvent {
    id: Uuid,
    topic: String,
    idempotency_key: IdempotencyKey,
    payload: serde_json::Value,
    created_at: i64,
    claimed_at: Option<i64>,
    completed_at: Option<i64>,
    attempts: u32,
    last_error: Option<String>,
}

impl Serialize for IdempotencyKey {
    fn serialize<S: serde::Serializer>(
        &self,
        serializer: S,
    ) -> std::result::Result<S::Ok, S::Error> {
        serializer.serialize_str(self.as_str())
    }
}

impl<'de> Deserialize<'de> for IdempotencyKey {
    fn deserialize<D: serde::Deserializer<'de>>(
        deserializer: D,
    ) -> std::result::Result<Self, D::Error> {
        let value = String::deserialize(deserializer)?;
        Self::parse(&value).map_err(serde::de::Error::custom)
    }
}

/// Outbox persistence.
#[async_trait]
pub trait OutboxStore: Send + Sync + std::fmt::Debug {
    /// Enqueue, returning the existing id when the key was already used.
    async fn enqueue(&self, event: NewOutboxEvent, now: i64) -> Result<Uuid>;
    /// Claim up to `limit` pending events with a lease.
    async fn claim(&self, limit: usize, now: i64, lease_secs: i64) -> Result<Vec<OutboxEvent>>;
    /// Mark an event complete.
    async fn complete(&self, id: Uuid, now: i64) -> Result<()>;
    /// Release an event for retry with an error note.
    async fn fail(&self, id: Uuid, error: &str) -> Result<()>;
}

/// In-memory outbox.
#[derive(Clone, Debug, Default)]
pub struct MemoryOutbox {
    events: Arc<Mutex<BTreeMap<Uuid, StoredEvent>>>,
}

impl MemoryOutbox {
    /// Empty outbox.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    fn lock(&self) -> Result<std::sync::MutexGuard<'_, BTreeMap<Uuid, StoredEvent>>> {
        self.events
            .lock()
            .map_err(|_| Error::Crypto("outbox lock poisoned".to_owned()))
    }
}

#[async_trait]
impl OutboxStore for MemoryOutbox {
    async fn enqueue(&self, event: NewOutboxEvent, now: i64) -> Result<Uuid> {
        let mut events = self.lock()?;
        if let Some(existing) = events
            .values()
            .find(|stored| stored.idempotency_key == event.idempotency_key)
        {
            return Ok(existing.id);
        }
        let id = Uuid::new_v4();
        events.insert(
            id,
            StoredEvent {
                id,
                topic: event.topic,
                idempotency_key: event.idempotency_key,
                payload: event.payload,
                created_at: now,
                claimed_at: None,
                completed_at: None,
                attempts: 0,
                last_error: None,
            },
        );
        Ok(id)
    }

    async fn claim(&self, limit: usize, now: i64, lease_secs: i64) -> Result<Vec<OutboxEvent>> {
        let mut events = self.lock()?;
        let mut claimed = Vec::new();
        let mut ids = Vec::new();
        let lease_cutoff = now.saturating_sub(lease_secs);
        for event in events.values().filter(|event| {
            event.completed_at.is_none()
                && event
                    .claimed_at
                    .is_none_or(|claimed_at| claimed_at < lease_cutoff)
        }) {
            if claimed.len() >= limit {
                break;
            }
            ids.push(event.id);
            claimed.push(OutboxEvent {
                id: event.id,
                topic: event.topic.clone(),
                idempotency_key: event.idempotency_key.clone(),
                payload: event.payload.clone(),
                created_at: event.created_at,
                attempts: event.attempts + 1,
            });
        }
        for id in ids {
            if let Some(event) = events.get_mut(&id) {
                event.claimed_at = Some(now);
                event.attempts = event.attempts.saturating_add(1);
            }
        }
        Ok(claimed)
    }

    async fn complete(&self, id: Uuid, now: i64) -> Result<()> {
        let mut events = self.lock()?;
        if let Some(event) = events.get_mut(&id) {
            event.completed_at = Some(now);
            event.claimed_at = None;
            event.last_error = None;
        }
        Ok(())
    }

    async fn fail(&self, id: Uuid, error: &str) -> Result<()> {
        let mut events = self.lock()?;
        if let Some(event) = events.get_mut(&id) {
            event.claimed_at = None;
            event.last_error = Some(error.chars().take(512).collect());
        }
        Ok(())
    }
}

#[derive(Debug, sqlx::FromRow)]
struct PgRow {
    id: Uuid,
    topic: String,
    idempotency_key: String,
    payload: serde_json::Value,
    created_at: i64,
    attempts: i32,
}

/// Postgres outbox.
#[derive(Clone, Debug)]
pub struct PgOutbox {
    pool: PgPool,
}

impl PgOutbox {
    /// Wrap a pool.
    #[must_use]
    pub fn new(pool: PgPool) -> Self {
        Self { pool }
    }
}

#[async_trait]
impl OutboxStore for PgOutbox {
    async fn enqueue(&self, event: NewOutboxEvent, now: i64) -> Result<Uuid> {
        sqlx::query(
            "INSERT INTO outbox (id, topic, idempotency_key, payload, created_at, attempts) \
             VALUES ($1, $2, $3, $4, $5, 0) ON CONFLICT (idempotency_key) DO NOTHING",
        )
        .bind(Uuid::new_v4())
        .bind(event.topic)
        .bind(event.idempotency_key.as_str())
        .bind(event.payload)
        .bind(now)
        .execute(&self.pool)
        .await?;
        let row = sqlx::query("SELECT id FROM outbox WHERE idempotency_key = $1")
            .bind(event.idempotency_key.as_str())
            .fetch_one(&self.pool)
            .await?;
        Ok(row.try_get("id")?)
    }

    async fn claim(&self, limit: usize, now: i64, lease_secs: i64) -> Result<Vec<OutboxEvent>> {
        let limit = i64::try_from(limit).unwrap_or(i64::MAX);
        let lease_cutoff = now.saturating_sub(lease_secs);
        let rows = sqlx::query_as::<_, PgRow>(
            "WITH picked AS ( \
               SELECT id FROM outbox \
               WHERE completed_at IS NULL AND (claimed_at IS NULL OR claimed_at < $3) \
               ORDER BY created_at \
               LIMIT $1 FOR UPDATE SKIP LOCKED \
             ) \
             UPDATE outbox AS target SET claimed_at = $2, attempts = target.attempts + 1 \
             FROM picked WHERE target.id = picked.id \
             RETURNING target.id, target.topic, target.idempotency_key, target.payload, \
                       target.created_at, target.attempts",
        )
        .bind(limit)
        .bind(now)
        .bind(lease_cutoff)
        .fetch_all(&self.pool)
        .await?;
        rows.into_iter()
            .map(|row| {
                let key = IdempotencyKey::parse(&row.idempotency_key)
                    .map_err(|error| Error::Parse(error.to_string()))?;
                Ok(OutboxEvent {
                    id: row.id,
                    topic: row.topic,
                    idempotency_key: key,
                    payload: row.payload,
                    created_at: row.created_at,
                    attempts: u32::try_from(row.attempts).unwrap_or(u32::MAX),
                })
            })
            .collect()
    }

    async fn complete(&self, id: Uuid, now: i64) -> Result<()> {
        sqlx::query(
            "UPDATE outbox SET completed_at = $2, claimed_at = NULL, last_error = NULL \
             WHERE id = $1",
        )
        .bind(id)
        .bind(now)
        .execute(&self.pool)
        .await?;
        Ok(())
    }

    async fn fail(&self, id: Uuid, error: &str) -> Result<()> {
        sqlx::query(
            "UPDATE outbox SET claimed_at = NULL, last_error = left($2, 512) WHERE id = $1",
        )
        .bind(id)
        .bind(error)
        .execute(&self.pool)
        .await?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn key(value: &str) -> IdempotencyKey {
        IdempotencyKey::parse(value).unwrap()
    }

    #[tokio::test]
    async fn f10_idempotent_enqueue_and_claim() {
        let outbox = MemoryOutbox::new();
        let event = NewOutboxEvent::new(
            "content.published",
            key("evt_01JABCDEF0123456789"),
            serde_json::json!({"content": "abc"}),
        )
        .unwrap();
        let first = outbox.enqueue(event.clone(), 1_000).await.unwrap();
        let second = outbox.enqueue(event, 1_001).await.unwrap();
        assert_eq!(first, second);
        let claimed = outbox.claim(10, 1_002, 30).await.unwrap();
        assert_eq!(claimed.len(), 1);
        assert_eq!(claimed[0].attempts, 1);
        outbox.complete(first, 1_003).await.unwrap();
        assert!(outbox.claim(10, 1_004, 30).await.unwrap().is_empty());
    }

    #[tokio::test]
    async fn f10_failed_events_are_released() {
        let outbox = MemoryOutbox::new();
        let id = outbox
            .enqueue(
                NewOutboxEvent::new(
                    "content.published",
                    key("evt_01JABCDEF0123456789"),
                    serde_json::json!({}),
                )
                .unwrap(),
                1_000,
            )
            .await
            .unwrap();
        outbox.claim(1, 1_001, 30).await.unwrap();
        outbox.fail(id, "consumer unavailable").await.unwrap();
        let claimed = outbox.claim(1, 1_002, 30).await.unwrap();
        assert_eq!(claimed.len(), 1);
        assert_eq!(claimed[0].attempts, 2);
    }

    #[test]
    fn keys_serialize_as_strings() {
        let raw = serde_json::to_string(&key("evt_01JABCDEF0123456789")).unwrap();
        assert_eq!(raw, "\"evt_01JABCDEF0123456789\"");
        let parsed: IdempotencyKey = serde_json::from_str(&raw).unwrap();
        assert_eq!(parsed.as_str(), "evt_01JABCDEF0123456789");
    }
}

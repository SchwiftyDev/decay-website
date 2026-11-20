//! Idempotency keys for commands.
//!
//! A repeated key with the same request returns the original outcome. The same
//! key with a different request is a conflict, not a new command. The website
//! never executes a money or state command without this seam.
//!
//! @requirements F-10

use std::collections::BTreeMap;
use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use serde_json::Value;
use sqlx::{PgPool, Row};

use crate::error::{Error, Result};
use crate::ids::IdempotencyKey;

/// Stored response for replay.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct StoredResponse {
    /// HTTP-like status chosen by the command.
    pub status: u16,
    /// Typed body.
    pub body: Value,
}

/// Result of starting a keyed command.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum BeginOutcome {
    /// First use; execute and then call [`IdempotencyStore::complete`].
    Fresh,
    /// Another request with this key is still executing.
    InProgress,
    /// The key was used for the same request; replay this response.
    Replay(StoredResponse),
    /// The key was reused with a different request or scope.
    Conflict,
}

/// Idempotency persistence.
#[async_trait]
pub trait IdempotencyStore: Send + Sync + std::fmt::Debug {
    /// Begin or look up a keyed command.
    async fn begin(
        &self,
        key: &IdempotencyKey,
        scope: &str,
        request_hash: [u8; 32],
        now: i64,
        ttl_secs: i64,
    ) -> Result<BeginOutcome>;
    /// Store the response for replay.
    async fn complete(&self, key: &IdempotencyKey, response: StoredResponse) -> Result<()>;
}

fn validate_scope(scope: &str) -> Result<()> {
    if scope.is_empty()
        || scope.len() > 64
        || !scope
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'.' | b'_' | b'-'))
    {
        return Err(Error::Parse("invalid idempotency scope".to_owned()));
    }
    Ok(())
}

#[derive(Clone, Debug)]
struct Entry {
    scope: String,
    request_hash: [u8; 32],
    response: Option<StoredResponse>,
    expires_at: i64,
}

/// In-memory implementation for tests and local development.
#[derive(Clone, Debug, Default)]
pub struct MemoryIdempotency {
    entries: Arc<Mutex<BTreeMap<String, Entry>>>,
}

impl MemoryIdempotency {
    /// Empty store.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    fn lock(&self) -> Result<std::sync::MutexGuard<'_, BTreeMap<String, Entry>>> {
        self.entries
            .lock()
            .map_err(|_| Error::Crypto("idempotency lock poisoned".to_owned()))
    }
}

#[async_trait]
impl IdempotencyStore for MemoryIdempotency {
    async fn begin(
        &self,
        key: &IdempotencyKey,
        scope: &str,
        request_hash: [u8; 32],
        now: i64,
        ttl_secs: i64,
    ) -> Result<BeginOutcome> {
        validate_scope(scope)?;
        if ttl_secs <= 0 {
            return Err(Error::Parse("idempotency ttl must be positive".to_owned()));
        }
        let mut entries = self.lock()?;
        if let Some(entry) = entries.get(key.as_str()) {
            if entry.expires_at > now {
                if entry.scope != scope || entry.request_hash != request_hash {
                    return Ok(BeginOutcome::Conflict);
                }
                return Ok(match &entry.response {
                    Some(response) => BeginOutcome::Replay(response.clone()),
                    None => BeginOutcome::InProgress,
                });
            }
            entries.remove(key.as_str());
        }
        entries.insert(
            key.as_str().to_owned(),
            Entry {
                scope: scope.to_owned(),
                request_hash,
                response: None,
                expires_at: now.saturating_add(ttl_secs),
            },
        );
        Ok(BeginOutcome::Fresh)
    }

    async fn complete(&self, key: &IdempotencyKey, response: StoredResponse) -> Result<()> {
        let mut entries = self.lock()?;
        let entry = entries
            .get_mut(key.as_str())
            .ok_or_else(|| Error::Parse("idempotency key is not in progress".to_owned()))?;
        entry.response = Some(response);
        Ok(())
    }
}

/// Postgres implementation.
#[derive(Clone, Debug)]
pub struct PgIdempotency {
    pool: PgPool,
}

impl PgIdempotency {
    /// Wrap a pool.
    #[must_use]
    pub fn new(pool: PgPool) -> Self {
        Self { pool }
    }
}

#[async_trait]
impl IdempotencyStore for PgIdempotency {
    async fn begin(
        &self,
        key: &IdempotencyKey,
        scope: &str,
        request_hash: [u8; 32],
        now: i64,
        ttl_secs: i64,
    ) -> Result<BeginOutcome> {
        validate_scope(scope)?;
        if ttl_secs <= 0 {
            return Err(Error::Parse("idempotency ttl must be positive".to_owned()));
        }
        let inserted = sqlx::query(
            "INSERT INTO idempotency_key \
             (key, scope, request_hash, created_at, expires_at) \
             VALUES ($1, $2, $3, $4, $5) ON CONFLICT (key) DO NOTHING",
        )
        .bind(key.as_str())
        .bind(scope)
        .bind(request_hash.as_slice())
        .bind(now)
        .bind(now.saturating_add(ttl_secs))
        .execute(&self.pool)
        .await?
        .rows_affected();
        if inserted == 1 {
            return Ok(BeginOutcome::Fresh);
        }
        let row = sqlx::query(
            "SELECT scope, request_hash, response_status, response_body, expires_at \
             FROM idempotency_key WHERE key = $1",
        )
        .bind(key.as_str())
        .fetch_one(&self.pool)
        .await?;
        let stored_scope: String = row.try_get("scope")?;
        let stored_hash: Vec<u8> = row.try_get("request_hash")?;
        let expires_at: i64 = row.try_get("expires_at")?;
        if stored_scope != scope || stored_hash.as_slice() != request_hash.as_slice() {
            return Ok(BeginOutcome::Conflict);
        }
        if expires_at <= now {
            sqlx::query("DELETE FROM idempotency_key WHERE key = $1")
                .bind(key.as_str())
                .execute(&self.pool)
                .await?;
            return Ok(BeginOutcome::Fresh);
        }
        let status: Option<i32> = row.try_get("response_status")?;
        let body: Option<Value> = row.try_get("response_body")?;
        match (status, body) {
            (Some(status), Some(body)) => Ok(BeginOutcome::Replay(StoredResponse {
                status: u16::try_from(status).unwrap_or(500),
                body,
            })),
            _ => Ok(BeginOutcome::InProgress),
        }
    }

    async fn complete(&self, key: &IdempotencyKey, response: StoredResponse) -> Result<()> {
        sqlx::query(
            "UPDATE idempotency_key SET response_status = $2, response_body = $3 WHERE key = $1",
        )
        .bind(key.as_str())
        .bind(i32::from(response.status))
        .bind(response.body)
        .execute(&self.pool)
        .await?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    fn key() -> IdempotencyKey {
        IdempotencyKey::parse("cmd_01JABCDEF0123456789").unwrap()
    }

    #[tokio::test]
    async fn f10_idempotency_key_is_typed() {
        let store = MemoryIdempotency::new();
        let request_hash = [7_u8; 32];
        assert_eq!(
            store
                .begin(&key(), "payout.create", request_hash, 1_000, 60)
                .await
                .unwrap(),
            BeginOutcome::Fresh
        );
        assert_eq!(
            store
                .begin(&key(), "payout.create", request_hash, 1_001, 60)
                .await
                .unwrap(),
            BeginOutcome::InProgress
        );
        store
            .complete(
                &key(),
                StoredResponse {
                    status: 201,
                    body: json!({"ok": true}),
                },
            )
            .await
            .unwrap();
        assert_eq!(
            store
                .begin(&key(), "payout.create", request_hash, 1_002, 60)
                .await
                .unwrap(),
            BeginOutcome::Replay(StoredResponse {
                status: 201,
                body: json!({"ok": true}),
            })
        );
        assert_eq!(
            store
                .begin(&key(), "payout.create", [8_u8; 32], 1_002, 60)
                .await
                .unwrap(),
            BeginOutcome::Conflict
        );
        assert_eq!(
            store
                .begin(&key(), "other.scope", request_hash, 1_003, 60)
                .await
                .unwrap(),
            BeginOutcome::Conflict
        );
    }
}

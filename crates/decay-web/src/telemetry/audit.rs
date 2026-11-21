//! Append-only audit chain.
//!
//! Every staff or destructive action appends one entry. Entries hash their
//! predecessor, so a deleted or edited row breaks the chain. The payload carries
//! identifiers and outcomes, never passwords, tokens or private text.
//!
//! @requirements F-16

use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use serde::Serialize;
use serde_json::Value;
use sha2::{Digest, Sha256};
use sqlx::{PgPool, Row};

use crate::error::{Error, Result};
use crate::telemetry::redact::scrub;

const MAX_PAYLOAD_BYTES: usize = 16 * 1024;
const AUDIT_LOCK: i64 = 0x0000_DECA_0A0D_1717;

/// A request to append an audit entry.
#[derive(Clone, Debug)]
pub struct AuditInput {
    /// Staff pseudonym, not a username.
    pub actor: String,
    /// Stable action verb such as `moderation.decide`.
    pub action: String,
    /// Stable subject reference such as `content:abc`.
    pub subject: String,
    /// Structured details.
    pub payload: Value,
}

impl AuditInput {
    /// Validate lengths and payload size.
    pub fn new(
        actor: impl Into<String>,
        action: impl Into<String>,
        subject: impl Into<String>,
        mut payload: Value,
    ) -> Result<Self> {
        let actor = actor.into();
        let action = action.into();
        let subject = subject.into();
        // A token passed by mistake is scrubbed before it is hashed or stored.
        scrub(&mut payload);
        if actor.is_empty() || actor.chars().count() > 64 {
            return Err(Error::Parse("invalid audit actor".to_owned()));
        }
        if action.is_empty() || action.chars().count() > 128 {
            return Err(Error::Parse("invalid audit action".to_owned()));
        }
        if subject.is_empty() || subject.chars().count() > 256 {
            return Err(Error::Parse("invalid audit subject".to_owned()));
        }
        let encoded = serde_json::to_vec(&payload)
            .map_err(|error| Error::Parse(format!("audit payload: {error}")))?;
        if encoded.len() > MAX_PAYLOAD_BYTES {
            return Err(Error::Parse("audit payload too large".to_owned()));
        }
        Ok(Self {
            actor,
            action,
            subject,
            payload,
        })
    }
}

/// One chained entry.
#[derive(Clone, Debug, Serialize)]
pub struct AuditEntry {
    /// Monotonic sequence assigned by the store.
    pub seq: i64,
    /// Unix seconds.
    pub at: i64,
    /// Staff pseudonym.
    pub actor: String,
    /// Action.
    pub action: String,
    /// Subject.
    pub subject: String,
    /// Details.
    pub payload: Value,
    /// Hash of the previous entry, or zeros for the first.
    pub prev_hash: [u8; 32],
    /// Hash of this entry.
    pub entry_hash: [u8; 32],
}

impl AuditEntry {
    fn compute_hash(&self) -> [u8; 32] {
        entry_hash(
            &self.prev_hash,
            self.at,
            &self.actor,
            &self.action,
            &self.subject,
            &self.payload,
        )
    }
}

fn entry_hash(
    prev: &[u8; 32],
    at: i64,
    actor: &str,
    action: &str,
    subject: &str,
    payload: &Value,
) -> [u8; 32] {
    let mut hasher = Sha256::new();
    hasher.update(b"decay.audit.v1");
    hasher.update(prev);
    hasher.update(at.to_be_bytes());
    for field in [actor, action, subject] {
        hasher.update((field.len() as u64).to_be_bytes());
        hasher.update(field.as_bytes());
    }
    if let Ok(encoded) = serde_json::to_vec(payload) {
        hasher.update((encoded.len() as u64).to_be_bytes());
        hasher.update(encoded);
    }
    hasher.finalize().into()
}

/// Verify a complete chain in order.
#[must_use]
pub fn verify_chain(entries: &[AuditEntry]) -> bool {
    let mut previous: Option<[u8; 32]> = None;
    for (index, entry) in entries.iter().enumerate() {
        if entry.seq <= 0 || usize::try_from(entry.seq).ok() != Some(index + 1) {
            return false;
        }
        if let Some(prev) = previous
            && entry.prev_hash != prev
        {
            return false;
        }
        if entry.entry_hash != entry.compute_hash() {
            return false;
        }
        previous = Some(entry.entry_hash);
    }
    true
}

/// Audit storage.
#[async_trait]
pub trait AuditStore: Send + Sync + std::fmt::Debug {
    /// Append one entry to the chain.
    async fn append(&self, input: AuditInput, now: i64) -> Result<AuditEntry>;
}

/// In-memory chain for tests and local development.
#[derive(Clone, Debug, Default)]
pub struct MemoryAudit {
    entries: Arc<Mutex<Vec<AuditEntry>>>,
}

impl MemoryAudit {
    /// Empty log.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Read the chain. Used by tests and the local admin view.
    pub fn entries(&self) -> Result<Vec<AuditEntry>> {
        self.entries
            .lock()
            .map(|entries| entries.clone())
            .map_err(|_| Error::Crypto("audit lock poisoned".to_owned()))
    }
}

#[async_trait]
impl AuditStore for MemoryAudit {
    async fn append(&self, input: AuditInput, now: i64) -> Result<AuditEntry> {
        let mut entries = self
            .entries
            .lock()
            .map_err(|_| Error::Crypto("audit lock poisoned".to_owned()))?;
        let prev_hash = entries.last().map_or([0_u8; 32], |entry| entry.entry_hash);
        #[allow(clippy::cast_possible_wrap)]
        let seq = entries.len() as i64 + 1;
        let mut entry = AuditEntry {
            seq,
            at: now,
            actor: input.actor,
            action: input.action,
            subject: input.subject,
            payload: input.payload,
            prev_hash,
            entry_hash: [0_u8; 32],
        };
        entry.entry_hash = entry.compute_hash();
        entries.push(entry.clone());
        Ok(entry)
    }
}

/// Postgres chain.
#[derive(Clone, Debug)]
pub struct PgAudit {
    pool: PgPool,
}

impl PgAudit {
    /// Wrap a pool.
    #[must_use]
    pub fn new(pool: PgPool) -> Self {
        Self { pool }
    }
}

#[async_trait]
impl AuditStore for PgAudit {
    async fn append(&self, input: AuditInput, now: i64) -> Result<AuditEntry> {
        let mut transaction = self.pool.begin().await?;
        sqlx::query("SELECT pg_advisory_xact_lock($1)")
            .bind(AUDIT_LOCK)
            .execute(&mut *transaction)
            .await?;
        let previous: Option<Vec<u8>> =
            sqlx::query_scalar("SELECT entry_hash FROM audit_log ORDER BY seq DESC LIMIT 1")
                .fetch_optional(&mut *transaction)
                .await?;
        let prev_hash: [u8; 32] = match previous {
            Some(bytes) => bytes
                .as_slice()
                .try_into()
                .map_err(|_| Error::Internal("audit hash length".to_owned()))?,
            None => [0_u8; 32],
        };
        let mut entry = AuditEntry {
            seq: 0,
            at: now,
            actor: input.actor,
            action: input.action,
            subject: input.subject,
            payload: input.payload,
            prev_hash,
            entry_hash: [0_u8; 32],
        };
        entry.entry_hash = entry.compute_hash();
        let row = sqlx::query(
            "INSERT INTO audit_log \
             (at, actor_pseudonym, action, subject, prev_hash, entry_hash, payload) \
             VALUES ($1, $2, $3, $4, $5, $6, $7) RETURNING seq",
        )
        .bind(entry.at)
        .bind(&entry.actor)
        .bind(&entry.action)
        .bind(&entry.subject)
        .bind(entry.prev_hash.as_slice())
        .bind(entry.entry_hash.as_slice())
        .bind(&entry.payload)
        .fetch_one(&mut *transaction)
        .await?;
        entry.seq = row.try_get("seq")?;
        transaction.commit().await?;
        Ok(entry)
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;
    use crate::telemetry::redact::REDACTED;

    async fn chain() -> Vec<AuditEntry> {
        let audit = MemoryAudit::new();
        for (index, action) in ["moderation.decide", "content.unpublish", "account.recover"]
            .iter()
            .enumerate()
        {
            audit
                .append(
                    AuditInput::new(
                        "staff_01JABCDEF",
                        *action,
                        format!("content:{index}"),
                        json!({"outcome": "ok"}),
                    )
                    .unwrap(),
                    1_700_000_000 + i64::try_from(index).unwrap(),
                )
                .await
                .unwrap();
        }
        audit.entries().unwrap()
    }

    #[tokio::test]
    async fn f16_audit_chain_detects_tamper() {
        let mut entries = chain().await;
        assert!(verify_chain(&entries));
        entries[1].payload = json!({"outcome": "tampered"});
        assert!(!verify_chain(&entries));
        let mut entries = chain().await;
        entries.remove(1);
        assert!(!verify_chain(&entries));
    }

    #[tokio::test]
    async fn f16_audit_entries_link() {
        let entries = chain().await;
        assert_eq!(entries.len(), 3);
        assert_eq!(entries[0].prev_hash, [0_u8; 32]);
        assert_eq!(entries[1].prev_hash, entries[0].entry_hash);
        assert_eq!(entries[2].prev_hash, entries[1].entry_hash);
    }

    #[test]
    fn f16_a_planted_token_is_scrubbed_before_the_chain_stores_it() {
        let input = AuditInput::new(
            "staff_01JABCDEF",
            "moderation.decide",
            "content:1",
            json!({
                "token": "planted-secret",
                "nested": {"authorization": "planted-secret"},
                "outcome": "ok",
            }),
        )
        .expect("input");
        let stored = serde_json::to_string(&input.payload).expect("json");
        assert!(!stored.contains("planted-secret"), "{stored}");
        assert_eq!(input.payload["token"], REDACTED);
        assert_eq!(input.payload["nested"]["authorization"], REDACTED);
        assert_eq!(input.payload["outcome"], "ok");
    }

    #[test]
    fn f16_audit_payload_is_bounded() {
        let oversized = "x".repeat(MAX_PAYLOAD_BYTES);
        assert!(AuditInput::new("staff_01JABCDEF", "x.y", "content:1", json!(oversized)).is_err());
    }
}

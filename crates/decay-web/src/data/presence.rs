//! Presence: who is in which game, per shard batch (A5).
//!
//! A shard claims presence for accounts, but the claim is only accepted when this origin issued that account a launch
//! code for that experience and a launcher consumed it within [`BINDING_TTL_SECS`]. The signature on the batch proves
//! the shard's key, not the fact, so the fact is checked against the consumed ticket.
//!
//! Arbitration is by `joined_ms`, which the origin takes from its own `consumed_at`. A newer join replaces an older one;
//! an older join is refused rather than merged, so two shards cannot flip the answer by heartbeating faster.
//!
//! @requirements F-11

use std::collections::HashMap;
use std::fmt;
use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use sqlx::{PgPool, Row};
use uuid::Uuid;

use crate::error::{Error, Result};
use crate::ids::{ExperienceId, Pseudonym};

/// How long one accepted presence row lives without a heartbeat.
pub const PRESENCE_TTL_SECS: i64 = 60;
/// How long a consumed launch ticket can authorise a presence claim.
pub const BINDING_TTL_SECS: i64 = 600;
/// Most claims one batch may carry.
pub const MAX_BATCH: usize = 512;

/// One account's presence in one experience.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Presence {
    /// The account, as a pseudonym.
    pub account: Pseudonym,
    /// The experience.
    pub experience: ExperienceId,
    /// The shard's session identity.
    pub session: Uuid,
    /// Coarse region label.
    pub region: String,
    /// True when the session is an editor test, not play.
    pub is_editor: bool,
    /// The origin's consumed-ticket time in milliseconds.
    pub joined_ms: i64,
    /// Unix seconds after which the row is not read.
    pub expires_at: i64,
}

/// A batch of claims from one shard.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Batch {
    /// The shard's session.
    pub session: Uuid,
    /// The experience everyone in the batch is in.
    pub experience: ExperienceId,
    /// Coarse region.
    pub region: String,
    /// Editor session rather than play.
    pub is_editor: bool,
    /// One `(jti, account)` pair per player.
    pub claims: Vec<(Uuid, Pseudonym)>,
}

/// What a batch did. Both refusal lists name accounts so a shard can log them.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct Upsert {
    /// Rows written or refreshed.
    pub accepted: usize,
    /// Claims with no consumed ticket for that account and experience, or a ticket older than the binding window.
    pub refused_unbound: Vec<(Pseudonym, Uuid)>,
    /// Claims that lost the newest-join arbitration.
    pub refused_older: Vec<Pseudonym>,
}

/// Presence storage.
#[async_trait]
pub trait PresenceStore: Send + Sync + fmt::Debug {
    /// Apply one signed batch.
    async fn upsert(&self, batch: &Batch, now: i64) -> Result<Upsert>;

    /// Remove players that left, scoped to their session.
    async fn remove(&self, session: Uuid, accounts: &[Pseudonym], now: i64) -> Result<u64>;

    /// Every live presence row for one account.
    async fn for_account(&self, account: &Pseudonym, now: i64) -> Result<Vec<Presence>>;

    /// Live rows for one experience, for a panel or a test.
    async fn count_for(&self, experience: ExperienceId, now: i64) -> Result<i64>;

    /// Live rows for one experience filtered to play or editor sessions.
    async fn count_role(&self, experience: ExperienceId, is_editor: bool, now: i64) -> Result<i64>;
}

/// One binding: a consumed ticket.
#[derive(Clone, Debug)]
struct Binding {
    account: Pseudonym,
    experience: ExperienceId,
    consumed_at: i64,
}

/// In-memory presence for tests and local development. Bindings must be registered explicitly, so an ingest without a
/// consumed ticket is refused here exactly as it is in Postgres.
#[derive(Clone, Debug, Default)]
pub struct MemoryPresence {
    rows: Arc<Mutex<HashMap<(String, Uuid), Presence>>>,
    bindings: Arc<Mutex<HashMap<Uuid, Binding>>>,
}

impl MemoryPresence {
    /// Empty store.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Record a consumed ticket, which is what makes a claim acceptable.
    pub fn bind(&self, jti: Uuid, account: &Pseudonym, experience: ExperienceId, consumed_at: i64) {
        if let Ok(mut bindings) = self.bindings.lock() {
            bindings.insert(
                jti,
                Binding {
                    account: account.clone(),
                    experience,
                    consumed_at,
                },
            );
        }
    }
}

fn lock<T>(lock: &Mutex<T>) -> Result<std::sync::MutexGuard<'_, T>> {
    lock.lock()
        .map_err(|_| Error::Crypto("presence store lock poisoned".to_owned()))
}

#[async_trait]
impl PresenceStore for MemoryPresence {
    async fn upsert(&self, batch: &Batch, now: i64) -> Result<Upsert> {
        let mut result = Upsert::default();
        let mut rows = lock(&self.rows)?;
        let bindings = lock(&self.bindings)?;
        for (jti, account) in &batch.claims {
            let binding = bindings.get(jti).filter(|binding| {
                &binding.account == account && binding.experience == batch.experience
            });
            let Some(binding) = binding else {
                result.refused_unbound.push((account.clone(), *jti));
                continue;
            };
            if now.saturating_sub(binding.consumed_at) > BINDING_TTL_SECS {
                result.refused_unbound.push((account.clone(), *jti));
                continue;
            }
            let joined_ms = binding.consumed_at.saturating_mul(1_000);
            let key = (account.as_str().to_owned(), batch.experience.into_inner());
            if let Some(existing) = rows.get(&key)
                && existing.expires_at > now
                && existing.joined_ms >= joined_ms
            {
                result.refused_older.push(account.clone());
                continue;
            }
            rows.insert(
                key,
                Presence {
                    account: account.clone(),
                    experience: batch.experience,
                    session: batch.session,
                    region: batch.region.clone(),
                    is_editor: batch.is_editor,
                    joined_ms,
                    expires_at: now.saturating_add(PRESENCE_TTL_SECS),
                },
            );
            result.accepted += 1;
        }
        Ok(result)
    }

    async fn remove(&self, session: Uuid, accounts: &[Pseudonym], _now: i64) -> Result<u64> {
        let mut rows = lock(&self.rows)?;
        let mut removed = 0_u64;
        rows.retain(|(account, _), presence| {
            if presence.session == session && accounts.iter().any(|name| name.as_str() == account) {
                removed = removed.saturating_add(1);
                false
            } else {
                true
            }
        });
        Ok(removed)
    }

    async fn for_account(&self, account: &Pseudonym, now: i64) -> Result<Vec<Presence>> {
        let rows = lock(&self.rows)?;
        Ok(rows
            .values()
            .filter(|presence| &presence.account == account && presence.expires_at > now)
            .cloned()
            .collect())
    }

    async fn count_for(&self, experience: ExperienceId, now: i64) -> Result<i64> {
        let rows = lock(&self.rows)?;
        let count = rows
            .values()
            .filter(|presence| presence.experience == experience && presence.expires_at > now)
            .count();
        Ok(i64::try_from(count).unwrap_or(i64::MAX))
    }

    async fn count_role(&self, experience: ExperienceId, is_editor: bool, now: i64) -> Result<i64> {
        let rows = lock(&self.rows)?;
        let count = rows
            .values()
            .filter(|presence| {
                presence.experience == experience
                    && presence.expires_at > now
                    && presence.is_editor == is_editor
            })
            .count();
        Ok(i64::try_from(count).unwrap_or(i64::MAX))
    }
}

/// Postgres presence.
#[derive(Clone, Debug)]
pub struct PgPresence {
    pool: PgPool,
}

impl PgPresence {
    /// Wrap a pool.
    #[must_use]
    pub fn new(pool: PgPool) -> Self {
        Self { pool }
    }
}

#[async_trait]
impl PresenceStore for PgPresence {
    async fn upsert(&self, batch: &Batch, now: i64) -> Result<Upsert> {
        let mut transaction = self.pool.begin().await?;
        let mut result = Upsert::default();
        for (jti, account) in &batch.claims {
            let consumed: Option<i64> = sqlx::query_scalar(
                "SELECT consumed_at FROM launch_code \
                 WHERE consumed_jti = $1 AND account_pseudonym = $2 AND experience = $3 \
                   AND consumed_at IS NOT NULL",
            )
            .bind(jti)
            .bind(account.as_str())
            .bind(batch.experience.into_inner())
            .fetch_optional(&mut *transaction)
            .await?;
            let Some(consumed_at) = consumed else {
                result.refused_unbound.push((account.clone(), *jti));
                continue;
            };
            if now.saturating_sub(consumed_at) > BINDING_TTL_SECS {
                result.refused_unbound.push((account.clone(), *jti));
                continue;
            }
            let joined_ms = consumed_at.saturating_mul(1_000);
            let written = sqlx::query(
                "INSERT INTO presence \
                 (account_pseudonym, experience, session, region, is_editor, joined_ms, expires_at) \
                 VALUES ($1, $2, $3, $4, $5, $6, $7) \
                 ON CONFLICT (account_pseudonym, experience) DO UPDATE \
                 SET session = EXCLUDED.session, region = EXCLUDED.region, \
                     is_editor = EXCLUDED.is_editor, joined_ms = EXCLUDED.joined_ms, \
                     expires_at = EXCLUDED.expires_at \
                 WHERE EXCLUDED.joined_ms > presence.joined_ms",
            )
            .bind(account.as_str())
            .bind(batch.experience.into_inner())
            .bind(batch.session)
            .bind(&batch.region)
            .bind(batch.is_editor)
            .bind(joined_ms)
            .bind(now.saturating_add(PRESENCE_TTL_SECS))
            .execute(&mut *transaction)
            .await?;
            if written.rows_affected() == 0 {
                result.refused_older.push(account.clone());
            } else {
                result.accepted += 1;
            }
        }
        transaction.commit().await?;
        Ok(result)
    }

    async fn remove(&self, session: Uuid, accounts: &[Pseudonym], _now: i64) -> Result<u64> {
        if accounts.is_empty() {
            return Ok(0);
        }
        let names: Vec<String> = accounts
            .iter()
            .map(|account| account.as_str().to_owned())
            .collect();
        let removed = sqlx::query(
            "DELETE FROM presence WHERE session = $1 AND account_pseudonym = ANY($2::text[])",
        )
        .bind(session)
        .bind(&names)
        .execute(&self.pool)
        .await?;
        Ok(removed.rows_affected())
    }

    async fn for_account(&self, account: &Pseudonym, now: i64) -> Result<Vec<Presence>> {
        let rows = sqlx::query(
            "SELECT experience, session, region, is_editor, joined_ms, expires_at \
             FROM presence WHERE account_pseudonym = $1 AND expires_at > $2",
        )
        .bind(account.as_str())
        .bind(now)
        .fetch_all(&self.pool)
        .await?;
        rows.into_iter()
            .map(|row| {
                Ok(Presence {
                    account: account.clone(),
                    experience: ExperienceId::new(row.try_get("experience")?),
                    session: row.try_get("session")?,
                    region: row.try_get("region")?,
                    is_editor: row.try_get("is_editor")?,
                    joined_ms: row.try_get("joined_ms")?,
                    expires_at: row.try_get("expires_at")?,
                })
            })
            .collect()
    }

    async fn count_for(&self, experience: ExperienceId, now: i64) -> Result<i64> {
        let count: i64 = sqlx::query_scalar(
            "SELECT COUNT(*) FROM presence WHERE experience = $1 AND expires_at > $2",
        )
        .bind(experience.into_inner())
        .bind(now)
        .fetch_one(&self.pool)
        .await?;
        Ok(count)
    }

    async fn count_role(&self, experience: ExperienceId, is_editor: bool, now: i64) -> Result<i64> {
        let count: i64 = sqlx::query_scalar(
            "SELECT COUNT(*) FROM presence \
             WHERE experience = $1 AND expires_at > $2 AND is_editor = $3",
        )
        .bind(experience.into_inner())
        .bind(now)
        .bind(is_editor)
        .fetch_one(&self.pool)
        .await?;
        Ok(count)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn account(name: &str) -> Pseudonym {
        Pseudonym::parse(name).expect("account")
    }

    fn batch(experience: ExperienceId, session: Uuid, jti: Uuid, who: &Pseudonym) -> Batch {
        Batch {
            session,
            experience,
            region: "eu".to_owned(),
            is_editor: false,
            claims: vec![(jti, who.clone())],
        }
    }

    #[tokio::test]
    async fn f11_a_claim_without_a_consumed_ticket_is_refused() {
        let store = MemoryPresence::new();
        let experience = ExperienceId::new(Uuid::new_v4());
        let session = Uuid::new_v4();
        let jti = Uuid::new_v4();
        let result = store
            .upsert(&batch(experience, session, jti, &account("moon")), 1_000)
            .await
            .expect("upsert");
        assert_eq!(result.accepted, 0);
        assert_eq!(result.refused_unbound.len(), 1);
        assert_eq!(
            store
                .for_account(&account("moon"), 1_000)
                .await
                .expect("read")
                .len(),
            0
        );
    }

    #[tokio::test]
    async fn f11_newest_join_wins_and_an_older_join_is_refused_not_merged() {
        let store = MemoryPresence::new();
        let experience = ExperienceId::new(Uuid::new_v4());
        let moon = account("moon");
        let first = Uuid::new_v4();
        let second = Uuid::new_v4();
        store.bind(first, &moon, experience, 1_000);
        store.bind(second, &moon, experience, 1_100);

        let old = store
            .upsert(&batch(experience, Uuid::new_v4(), first, &moon), 1_200)
            .await
            .expect("old");
        assert_eq!(old.accepted, 1);
        let older = store
            .upsert(&batch(experience, Uuid::new_v4(), first, &moon), 1_210)
            .await
            .expect("older");
        assert_eq!(older.accepted, 0);
        assert_eq!(older.refused_older, vec![moon.clone()]);
        let newer = store
            .upsert(&batch(experience, Uuid::new_v4(), second, &moon), 1_220)
            .await
            .expect("newer");
        assert_eq!(newer.accepted, 1);

        let rows = store.for_account(&moon, 1_220).await.expect("read");
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].joined_ms, 1_100_000);
    }

    #[tokio::test]
    async fn f11_an_expired_row_is_not_read_and_a_departed_player_is_removed() {
        let store = MemoryPresence::new();
        let experience = ExperienceId::new(Uuid::new_v4());
        let moon = account("moon");
        let jti = Uuid::new_v4();
        let session = Uuid::new_v4();
        store.bind(jti, &moon, experience, 1_000);
        store
            .upsert(&batch(experience, session, jti, &moon), 1_000)
            .await
            .expect("upsert");
        assert_eq!(
            store
                .for_account(&moon, 1_000 + PRESENCE_TTL_SECS)
                .await
                .expect("read")
                .len(),
            0,
            "the expiry second is already gone"
        );
        assert_eq!(
            store
                .remove(session, std::slice::from_ref(&moon), 1_010)
                .await
                .expect("remove"),
            1
        );
    }
}

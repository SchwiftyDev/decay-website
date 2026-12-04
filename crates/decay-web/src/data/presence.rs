//! Presence: who is in which game, per shard batch (A5).
//!
//! A shard claims presence for accounts, but the claim is only accepted when this origin issued that account a launch
//! code for that game and a launcher consumed it within [`BINDING_TTL_SECS`]. The signature on the batch proves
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
use crate::ids::{GameId, Pseudonym};

/// How long one accepted presence row lives without a heartbeat.
pub const PRESENCE_TTL_SECS: i64 = 60;
/// How long a consumed launch ticket can authorise a presence claim.
pub const BINDING_TTL_SECS: i64 = 600;
/// Most claims one batch may carry.
pub const MAX_BATCH: usize = 512;

/// One account's presence in one game.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Presence {
    /// The account, as a pseudonym.
    pub account: Pseudonym,
    /// The game.
    pub game: GameId,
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
    /// The game everyone in the batch is in.
    pub game: GameId,
    /// Coarse region.
    pub region: String,
    /// Editor session rather than play.
    pub is_editor: bool,
    /// One `(jti, account)` pair per player. The account is `None` when the shard carried only the `jti`: a shard has
    /// no account name and one it was told would be a claim rather than a fact, so the origin derives the account from
    /// the consumed launch row it already checks. `Some` is the older and the stricter form - the name must match the
    /// same row, which is what makes a stolen `jti` useless to the thief.
    pub claims: Vec<(Uuid, Option<Pseudonym>)>,
}

/// What a batch did. Both refusal lists name accounts so a shard can log them.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct Upsert {
    /// Rows written or refreshed.
    pub accepted: usize,
    /// Claims with no consumed ticket for that account and game, or a ticket older than the binding window. The
    /// name is the one the batch carried, so a derived claim that resolved to nothing names nothing.
    pub refused_unbound: Vec<(Option<Pseudonym>, Uuid)>,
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

    /// Remove the players whose launches are named, scoped to their session. A shard knows the `jti` it admitted and
    /// never the account, so a clean leave arrives as tickets rather than as names.
    async fn remove_claims(&self, session: Uuid, jtis: &[Uuid], now: i64) -> Result<u64>;

    /// Every live presence row for one account.
    async fn for_account(&self, account: &Pseudonym, now: i64) -> Result<Vec<Presence>>;

    /// Live rows for one game, for a panel or a test.
    async fn count_for(&self, game: GameId, now: i64) -> Result<i64>;

    /// Live rows for one game filtered to play or editor sessions.
    async fn count_role(&self, game: GameId, is_editor: bool, now: i64) -> Result<i64>;

    /// Live play sessions for one game, grouped by the region their shard announced.
    ///
    /// **This is the list of servers a `client`-hosted world can honestly publish.** Such a world has no directory, but
    /// every player in it holds a presence row, and a shard's region is the only grouping the origin has: ten rows in
    /// `eu` are one world ten people are in, not ten worlds. Editor sessions are left out - a test session is not
    /// somebody to join.
    async fn by_region(&self, game: GameId, now: i64) -> Result<Vec<(String, i64)>>;
}

/// One binding: a consumed ticket.
#[derive(Clone, Debug)]
struct Binding {
    account: Pseudonym,
    game: GameId,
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
    pub fn bind(&self, jti: Uuid, account: &Pseudonym, game: GameId, consumed_at: i64) {
        if let Ok(mut bindings) = self.bindings.lock() {
            bindings.insert(
                jti,
                Binding {
                    account: account.clone(),
                    game,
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
    async fn by_region(&self, game: GameId, now: i64) -> Result<Vec<(String, i64)>> {
        let rows = lock(&self.rows)?;
        let mut counts: std::collections::BTreeMap<String, i64> = std::collections::BTreeMap::new();
        for presence in rows.values() {
            if presence.game == game && presence.expires_at > now && !presence.is_editor {
                *counts.entry(presence.region.clone()).or_default() += 1;
            }
        }
        Ok(counts.into_iter().collect())
    }

    async fn upsert(&self, batch: &Batch, now: i64) -> Result<Upsert> {
        let mut result = Upsert::default();
        let mut rows = lock(&self.rows)?;
        let bindings = lock(&self.bindings)?;
        for (jti, claimed) in &batch.claims {
            let binding = bindings.get(jti).filter(|binding| {
                binding.game == batch.game
                    && claimed.as_ref().is_none_or(|name| &binding.account == name)
            });
            let Some(binding) = binding else {
                result.refused_unbound.push((claimed.clone(), *jti));
                continue;
            };
            if now.saturating_sub(binding.consumed_at) > BINDING_TTL_SECS {
                result.refused_unbound.push((claimed.clone(), *jti));
                continue;
            }
            let account = &binding.account;
            let joined_ms = binding.consumed_at.saturating_mul(1_000);
            let key = (account.as_str().to_owned(), batch.game.into_inner());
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
                    game: batch.game,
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

    async fn remove_claims(&self, session: Uuid, jtis: &[Uuid], _now: i64) -> Result<u64> {
        let bindings = lock(&self.bindings)?;
        let names: Vec<String> = jtis
            .iter()
            .filter_map(|jti| bindings.get(jti))
            .map(|binding| binding.account.as_str().to_owned())
            .collect();
        drop(bindings);
        if names.is_empty() {
            return Ok(0);
        }
        let mut rows = lock(&self.rows)?;
        let mut removed = 0_u64;
        rows.retain(|(account, _), presence| {
            if presence.session == session && names.iter().any(|name| name == account) {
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

    async fn count_for(&self, game: GameId, now: i64) -> Result<i64> {
        let rows = lock(&self.rows)?;
        let count = rows
            .values()
            .filter(|presence| presence.game == game && presence.expires_at > now)
            .count();
        Ok(i64::try_from(count).unwrap_or(i64::MAX))
    }

    async fn count_role(&self, game: GameId, is_editor: bool, now: i64) -> Result<i64> {
        let rows = lock(&self.rows)?;
        let count = rows
            .values()
            .filter(|presence| {
                presence.game == game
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
    async fn by_region(&self, game: GameId, now: i64) -> Result<Vec<(String, i64)>> {
        let rows: Vec<(String, i64)> = sqlx::query_as(
            "SELECT region, COUNT(*) FROM presence \\
             WHERE game = $1 AND expires_at > $2 AND NOT is_editor \\
             GROUP BY region ORDER BY region",
        )
        .bind(game.into_inner())
        .bind(now)
        .fetch_all(&self.pool)
        .await?;
        Ok(rows)
    }

    async fn upsert(&self, batch: &Batch, now: i64) -> Result<Upsert> {
        let mut transaction = self.pool.begin().await?;
        let mut result = Upsert::default();
        for (jti, claimed) in &batch.claims {
            // One query shape per form. A named account is checked against the row, which is what refuses a stolen
            // ticket; an unnamed one is resolved *from* the row, which is the form a shard sends.
            let bound: Option<(i64, String)> = match claimed {
                Some(account) => {
                    sqlx::query_as(
                        "SELECT consumed_at, account_pseudonym FROM launch_code \
                     WHERE consumed_jti = $1 AND account_pseudonym = $2 AND game = $3 \
                       AND consumed_at IS NOT NULL",
                    )
                    .bind(jti)
                    .bind(account.as_str())
                    .bind(batch.game.into_inner())
                    .fetch_optional(&mut *transaction)
                    .await?
                }
                None => {
                    sqlx::query_as(
                        "SELECT consumed_at, account_pseudonym FROM launch_code \
                     WHERE consumed_jti = $1 AND game = $2 AND consumed_at IS NOT NULL",
                    )
                    .bind(jti)
                    .bind(batch.game.into_inner())
                    .fetch_optional(&mut *transaction)
                    .await?
                }
            };
            let Some((consumed_at, resolved)) = bound else {
                result.refused_unbound.push((claimed.clone(), *jti));
                continue;
            };
            // A pseudonym the row holds always parses (it was written by a signed-in session), but a store that
            // handed back something else is a refusal rather than a panic in an ingest path.
            let Ok(account) = Pseudonym::parse(&resolved) else {
                result.refused_unbound.push((claimed.clone(), *jti));
                continue;
            };
            if now.saturating_sub(consumed_at) > BINDING_TTL_SECS {
                result.refused_unbound.push((Some(account), *jti));
                continue;
            }
            let joined_ms = consumed_at.saturating_mul(1_000);
            let written = sqlx::query(
                "INSERT INTO presence \
                 (account_pseudonym, game, session, region, is_editor, joined_ms, expires_at) \
                 VALUES ($1, $2, $3, $4, $5, $6, $7) \
                 ON CONFLICT (account_pseudonym, game) DO UPDATE \
                 SET session = EXCLUDED.session, region = EXCLUDED.region, \
                     is_editor = EXCLUDED.is_editor, joined_ms = EXCLUDED.joined_ms, \
                     expires_at = EXCLUDED.expires_at \
                 WHERE EXCLUDED.joined_ms > presence.joined_ms",
            )
            .bind(account.as_str())
            .bind(batch.game.into_inner())
            .bind(batch.session)
            .bind(&batch.region)
            .bind(batch.is_editor)
            .bind(joined_ms)
            .bind(now.saturating_add(PRESENCE_TTL_SECS))
            .execute(&mut *transaction)
            .await?;
            if written.rows_affected() == 0 {
                result.refused_older.push(account);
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

    async fn remove_claims(&self, session: Uuid, jtis: &[Uuid], _now: i64) -> Result<u64> {
        if jtis.is_empty() {
            return Ok(0);
        }
        let removed = sqlx::query(
            "DELETE FROM presence p USING launch_code l \
             WHERE p.session = $1 AND l.consumed_jti = ANY($2::uuid[]) \
               AND p.account_pseudonym = l.account_pseudonym",
        )
        .bind(session)
        .bind(jtis)
        .execute(&self.pool)
        .await?;
        Ok(removed.rows_affected())
    }

    async fn for_account(&self, account: &Pseudonym, now: i64) -> Result<Vec<Presence>> {
        let rows = sqlx::query(
            "SELECT game, session, region, is_editor, joined_ms, expires_at \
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
                    game: GameId::new(row.try_get("game")?),
                    session: row.try_get("session")?,
                    region: row.try_get("region")?,
                    is_editor: row.try_get("is_editor")?,
                    joined_ms: row.try_get("joined_ms")?,
                    expires_at: row.try_get("expires_at")?,
                })
            })
            .collect()
    }

    async fn count_for(&self, game: GameId, now: i64) -> Result<i64> {
        let count: i64 =
            sqlx::query_scalar("SELECT COUNT(*) FROM presence WHERE game = $1 AND expires_at > $2")
                .bind(game.into_inner())
                .bind(now)
                .fetch_one(&self.pool)
                .await?;
        Ok(count)
    }

    async fn count_role(&self, game: GameId, is_editor: bool, now: i64) -> Result<i64> {
        let count: i64 = sqlx::query_scalar(
            "SELECT COUNT(*) FROM presence \
             WHERE game = $1 AND expires_at > $2 AND is_editor = $3",
        )
        .bind(game.into_inner())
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

    fn batch(game: GameId, session: Uuid, jti: Uuid, who: &Pseudonym) -> Batch {
        Batch {
            session,
            game,
            region: "eu".to_owned(),
            is_editor: false,
            claims: vec![(jti, Some(who.clone()))],
        }
    }

    #[tokio::test]
    async fn f11_a_claim_without_a_consumed_ticket_is_refused() {
        let store = MemoryPresence::new();
        let game = GameId::new(Uuid::new_v4());
        let session = Uuid::new_v4();
        let jti = Uuid::new_v4();
        let result = store
            .upsert(&batch(game, session, jti, &account("moon")), 1_000)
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
        let game = GameId::new(Uuid::new_v4());
        let moon = account("moon");
        let first = Uuid::new_v4();
        let second = Uuid::new_v4();
        store.bind(first, &moon, game, 1_000);
        store.bind(second, &moon, game, 1_100);

        let old = store
            .upsert(&batch(game, Uuid::new_v4(), first, &moon), 1_200)
            .await
            .expect("old");
        assert_eq!(old.accepted, 1);
        let older = store
            .upsert(&batch(game, Uuid::new_v4(), first, &moon), 1_210)
            .await
            .expect("older");
        assert_eq!(older.accepted, 0);
        assert_eq!(older.refused_older, vec![moon.clone()]);
        let newer = store
            .upsert(&batch(game, Uuid::new_v4(), second, &moon), 1_220)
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
        let game = GameId::new(Uuid::new_v4());
        let moon = account("moon");
        let jti = Uuid::new_v4();
        let session = Uuid::new_v4();
        store.bind(jti, &moon, game, 1_000);
        store
            .upsert(&batch(game, session, jti, &moon), 1_000)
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

    /// A shard holds tickets, not accounts: the batch it sends names the `jti` and nothing else, and the row it writes
    /// belongs to the account the origin's own launch row named. The other direction is the refusal - a ticket nobody
    /// consumed resolves to no account and writes nothing, and a name that disagrees with the row is still refused.
    #[tokio::test]
    async fn f11_a_ticket_alone_resolves_to_the_account_the_launch_named() {
        let store = MemoryPresence::new();
        let game = GameId::new(Uuid::new_v4());
        let moon = account("moon");
        let jti = Uuid::new_v4();
        let session = Uuid::new_v4();
        store.bind(jti, &moon, game, 1_000);

        let derived = Batch {
            session,
            game,
            region: "eu".to_owned(),
            is_editor: false,
            claims: vec![(jti, None)],
        };
        let written = store.upsert(&derived, 1_010).await.expect("upsert");
        assert_eq!(written.accepted, 1, "the ticket alone is enough");
        let rows = store.for_account(&moon, 1_010).await.expect("read");
        assert_eq!(rows.len(), 1, "and the row belongs to the launch's account");

        let unknown = Batch {
            claims: vec![(Uuid::new_v4(), None)],
            ..derived.clone()
        };
        let refused = store.upsert(&unknown, 1_020).await.expect("upsert");
        assert_eq!(
            refused.accepted, 0,
            "a ticket nobody consumed writes nothing"
        );
        assert_eq!(refused.refused_unbound.len(), 1);
        assert!(
            refused.refused_unbound[0].0.is_none(),
            "and there is no name to report, because none was carried"
        );

        let stolen = Batch {
            claims: vec![(jti, Some(account("other")))],
            ..derived
        };
        let refused = store.upsert(&stolen, 1_030).await.expect("upsert");
        assert_eq!(
            refused.accepted, 0,
            "a named account still has to match the row"
        );

        // The leave is the other half of the same claim, and it arrives the same way: a ticket, not a name.
        assert_eq!(
            store
                .remove_claims(session, &[Uuid::new_v4()], 1_040)
                .await
                .expect("remove unknown"),
            0,
            "a ticket this session never wrote removes nothing"
        );
        assert_eq!(
            store
                .remove_claims(session, &[jti], 1_050)
                .await
                .expect("remove"),
            1
        );
    }
}

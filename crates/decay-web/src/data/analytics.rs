//! Daily analytics: what a dashboard reads, and the suppression that keeps a small day from naming a player (A6).
//!
//! Raw events live in R2 and are never the origin's to read. This module owns the rollup shape, the owner lookup that
//! authorises a dashboard, and the k-anonymity projection a public page would use. A cell below [`K_ANONYMITY`] is
//! suppressed, and so is the largest cell, because a total minus every other cell recovers the small one.
//!
//! @requirements F-12

use std::collections::BTreeMap;
use std::fmt;
use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use sqlx::{PgPool, Row};
use uuid::Uuid;

use crate::error::{Error, Result};
use crate::ids::ExperienceId;

/// Below this many players, a day is not published as a cell.
pub const K_ANONYMITY: i64 = 5;
/// How many days a dashboard asks for at most.
pub const MAX_DAYS: i64 = 366;
/// Seconds in a day, the unit a `day` number counts.
pub const DAY_SECS: i64 = 86_400;

/// One rollup row.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct Daily {
    /// Days since the Unix epoch.
    pub day: i64,
    /// Sessions started.
    pub sessions: i64,
    /// Unique per-experience `player_id`s.
    pub players: i64,
    /// Total playtime in milliseconds, from shard ticks.
    pub playtime_ms: i64,
    /// Highest concurrent players.
    pub peak: i64,
    /// Sessions that ended without a `session_end`.
    pub crashes: i64,
    /// Refused joins.
    pub refusals: i64,
    /// Median session length, in milliseconds.
    pub median_ms: i64,
}

/// The owner of a handle, which is what authorises the dashboard.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct OwnedExperience {
    /// Experience identity.
    pub id: ExperienceId,
    /// Owning account.
    pub account_id: Uuid,
    /// The handle as published.
    pub handle: String,
}

/// Daily rollups.
#[async_trait]
pub trait AnalyticsStore: Send + Sync + fmt::Debug {
    /// Write or refresh one day.
    async fn record(&self, experience: ExperienceId, row: &Daily) -> Result<()>;

    /// The newest days for one experience, newest first.
    async fn days(&self, experience: ExperienceId, limit: i64) -> Result<Vec<Daily>>;

    /// Resolve a handle to its owner, refusing a removed experience.
    async fn experience_for_handle(&self, handle: &str) -> Result<Option<OwnedExperience>>;
}

/// In-memory rollups for tests and local development.
#[derive(Clone, Debug, Default)]
pub struct MemoryAnalytics {
    days: Arc<Mutex<BTreeMap<(Uuid, i64), Daily>>>,
    owners: Arc<Mutex<BTreeMap<String, OwnedExperience>>>,
}

impl MemoryAnalytics {
    /// Empty store.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Register a handle for an owner, which is what a dashboard needs in memory.
    pub fn own(&self, experience: OwnedExperience) {
        if let Ok(mut owners) = self.owners.lock() {
            owners.insert(experience.handle.clone(), experience);
        }
    }
}

fn lock<T>(lock: &Mutex<T>) -> Result<std::sync::MutexGuard<'_, T>> {
    lock.lock()
        .map_err(|_| Error::Internal("analytics store lock poisoned".to_owned()))
}

#[async_trait]
impl AnalyticsStore for MemoryAnalytics {
    async fn record(&self, experience: ExperienceId, row: &Daily) -> Result<()> {
        let mut days = lock(&self.days)?;
        days.insert((experience.into_inner(), row.day), row.clone());
        Ok(())
    }

    async fn days(&self, experience: ExperienceId, limit: i64) -> Result<Vec<Daily>> {
        let days = lock(&self.days)?;
        let mut rows: Vec<Daily> = days
            .iter()
            .filter(|((id, _), _)| *id == experience.into_inner())
            .map(|(_, row)| row.clone())
            .collect();
        rows.sort_by_key(|row| std::cmp::Reverse(row.day));
        rows.truncate(usize::try_from(limit.clamp(0, MAX_DAYS)).unwrap_or(0));
        Ok(rows)
    }

    async fn experience_for_handle(&self, handle: &str) -> Result<Option<OwnedExperience>> {
        Ok(lock(&self.owners)?.get(handle).cloned())
    }
}

/// Postgres rollups.
#[derive(Clone, Debug)]
pub struct PgAnalytics {
    pool: PgPool,
}

impl PgAnalytics {
    /// Wrap a pool.
    #[must_use]
    pub fn new(pool: PgPool) -> Self {
        Self { pool }
    }
}

#[async_trait]
impl AnalyticsStore for PgAnalytics {
    async fn record(&self, experience: ExperienceId, row: &Daily) -> Result<()> {
        sqlx::query(
            "INSERT INTO game_daily \
             (experience, day, sessions, players, playtime_ms, peak_players, crashes, refusals, median_session_ms) \
             VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9) \
             ON CONFLICT (experience, day) DO UPDATE \
             SET sessions = EXCLUDED.sessions, players = EXCLUDED.players, \
                 playtime_ms = EXCLUDED.playtime_ms, peak_players = EXCLUDED.peak_players, \
                 crashes = EXCLUDED.crashes, refusals = EXCLUDED.refusals, \
                 median_session_ms = EXCLUDED.median_session_ms",
        )
        .bind(experience.into_inner())
        .bind(row.day)
        .bind(row.sessions)
        .bind(row.players)
        .bind(row.playtime_ms)
        .bind(row.peak)
        .bind(row.crashes)
        .bind(row.refusals)
        .bind(row.median_ms)
        .execute(&self.pool)
        .await?;
        Ok(())
    }

    async fn days(&self, experience: ExperienceId, limit: i64) -> Result<Vec<Daily>> {
        let rows = sqlx::query(
            "SELECT day, sessions::BIGINT, players::BIGINT, playtime_ms, peak_players::BIGINT, \
                    crashes::BIGINT, refusals::BIGINT, median_session_ms \
             FROM game_daily WHERE experience = $1 ORDER BY day DESC LIMIT $2",
        )
        .bind(experience.into_inner())
        .bind(limit.clamp(0, MAX_DAYS))
        .fetch_all(&self.pool)
        .await?;
        rows.into_iter()
            .map(|row| {
                Ok(Daily {
                    day: row.try_get("day")?,
                    sessions: row.try_get("sessions")?,
                    players: row.try_get("players")?,
                    playtime_ms: row.try_get("playtime_ms")?,
                    peak: row.try_get("peak_players")?,
                    crashes: row.try_get("crashes")?,
                    refusals: row.try_get("refusals")?,
                    median_ms: row.try_get("median_session_ms")?,
                })
            })
            .collect()
    }

    async fn experience_for_handle(&self, handle: &str) -> Result<Option<OwnedExperience>> {
        let row = sqlx::query(
            "SELECT id, account_id, handle FROM experience \
             WHERE handle = $1 AND moderation <> 'removed'",
        )
        .bind(handle)
        .fetch_optional(&self.pool)
        .await?;
        row.map(|row| {
            Ok(OwnedExperience {
                id: ExperienceId::new(row.try_get("id")?),
                account_id: row.try_get("account_id")?,
                handle: row.try_get("handle")?,
            })
        })
        .transpose()
    }
}

/// The public projection: a small day is hidden, and so is the largest day, so a total cannot restore it.
#[must_use]
pub fn public_days(days: &[Daily]) -> Vec<Option<Daily>> {
    let mut view: Vec<Option<Daily>> = days.iter().cloned().map(Some).collect();
    let small: Vec<usize> = days
        .iter()
        .enumerate()
        .filter(|(_, row)| row.players > 0 && row.players < K_ANONYMITY)
        .map(|(index, _)| index)
        .collect();
    if small.is_empty() {
        return view;
    }
    for index in &small {
        view[*index] = None;
    }
    // Secondary suppression: hide the largest remaining cell so totals cannot subtract the small one back.
    if let Some((index, _)) = days
        .iter()
        .enumerate()
        .filter(|(index, _)| view[*index].is_some())
        .max_by_key(|(_, row)| row.players)
    {
        view[index] = None;
    }
    view
}

#[cfg(test)]
mod tests {
    use super::*;

    fn day(day: i64, players: i64) -> Daily {
        Daily {
            day,
            players,
            sessions: players,
            ..Daily::default()
        }
    }

    #[test]
    fn f12_a_small_day_is_suppressed_with_a_complement() {
        let days = vec![day(1, 3), day(2, 40), day(3, 12)];
        let view = public_days(&days);
        assert!(view[0].is_none(), "a three-player day is not a cell");
        assert!(view[1].is_none(), "the largest cell is the complement");
        assert!(view[2].is_some(), "the rest still reads");
    }

    #[test]
    fn f12_a_large_day_is_published_unchanged() {
        let days = vec![day(1, 40), day(2, 12)];
        let view = public_days(&days);
        assert!(view.iter().all(Option::is_some));
        assert_eq!(view[0].as_ref().expect("day").players, 40);
    }

    #[tokio::test]
    async fn f12_memory_store_orders_days_and_resolves_the_owner() {
        let store = MemoryAnalytics::new();
        let experience = ExperienceId::new(Uuid::new_v4());
        store.own(OwnedExperience {
            id: experience,
            account_id: Uuid::new_v4(),
            handle: "moon".to_owned(),
        });
        store.record(experience, &day(1, 4)).await.expect("record");
        store.record(experience, &day(2, 9)).await.expect("record");
        let days = store.days(experience, 30).await.expect("days");
        assert_eq!(
            days.iter().map(|row| row.day).collect::<Vec<_>>(),
            vec![2, 1]
        );
        assert_eq!(
            store
                .experience_for_handle("moon")
                .await
                .expect("owner")
                .expect("some")
                .id,
            experience
        );
    }
}

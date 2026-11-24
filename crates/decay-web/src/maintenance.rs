//! Retention that actually runs.
//!
//! The windows are enforced by sweep functions rather than by the writes that start them: an `avatar_look`, a stored
//! object or a content object becomes reclaimable seven days after its last reference goes, and expired sessions,
//! device codes, launch codes and presence rows stop being useful the moment they lapse. Nothing ran those sweeps, so
//! every window was decorative and the rows accumulated. This module is one bounded pass over all of them, and the
//! loop [`run`] starts beside the listeners.
//!
//! The pass is idempotent and bounded: each statement deletes only rows whose window has already closed, so a second
//! run in the same second removes nothing. Every helper takes the instant as an argument, which is what lets a test
//! run a pass at any point in time instead of waiting seven days.
//!
//! @requirements F-23

use std::time::Duration;

use crate::app::AppState;
use crate::data::Db;
use crate::data::avatar::{AvatarStore, PgAvatars};
use crate::data::storage::Storage;
use crate::error::Result;
use crate::shutdown::Shutdown;

/// How often the pass runs. Half an hour sits far below every window this module enforces - seven days for content,
/// minutes for codes - and a pass on an idle database is a handful of index lookups.
pub const SWEEP_INTERVAL: Duration = Duration::from_secs(30 * 60);

/// What one pass removed.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct Swept {
    /// Looks past their window that nothing names.
    pub looks: u64,
    /// Stored objects past their window that nothing names.
    pub objects: i64,
    /// Content objects past their window that no version names.
    pub contents: i64,
    /// Browser sessions that expired or were revoked.
    pub sessions: u64,
    /// Device codes and launch codes that expired.
    pub codes: u64,
    /// Presence heartbeats that lapsed.
    pub presence: u64,
}

impl Swept {
    /// Everything removed, as one number a metric or a log line can carry.
    #[must_use]
    pub fn total(&self) -> i64 {
        i64::try_from(self.looks).unwrap_or(i64::MAX)
            + self.objects
            + self.contents
            + i64::try_from(self.sessions).unwrap_or(i64::MAX)
            + i64::try_from(self.codes).unwrap_or(i64::MAX)
            + i64::try_from(self.presence).unwrap_or(i64::MAX)
    }
}

/// Delete every row whose retention window has closed by `now`, in Unix seconds.
pub async fn sweep_once(db: &Db, now: i64) -> Result<Swept> {
    let pool = db.pool();
    let looks = PgAvatars::new(pool.clone()).sweep(now).await?;
    let objects = Storage::new(pool.clone()).sweep(now).await?;
    let contents: i64 = sqlx::query_scalar("SELECT content_object_sweep($1)")
        .bind(now)
        .fetch_one(pool)
        .await?;
    // A revoked session is useless the moment it is revoked: the token can never authenticate again, so keeping the
    // row only keeps a hash of it. Expiry is the same argument one TTL later.
    let sessions =
        sqlx::query("DELETE FROM web_session WHERE expires_at <= $1 OR revoked_at IS NOT NULL")
            .bind(now)
            .execute(pool)
            .await?
            .rows_affected();
    let device_codes = sqlx::query("DELETE FROM device_code WHERE expires_at <= $1")
        .bind(now)
        .execute(pool)
        .await?
        .rows_affected();
    let launch_codes = sqlx::query("DELETE FROM launch_code WHERE expires_at <= $1")
        .bind(now)
        .execute(pool)
        .await?
        .rows_affected();
    let presence = sqlx::query("DELETE FROM presence WHERE expires_at <= $1")
        .bind(now)
        .execute(pool)
        .await?
        .rows_affected();
    Ok(Swept {
        looks,
        objects,
        contents,
        sessions,
        codes: device_codes.saturating_add(launch_codes),
        presence,
    })
}

/// Run the pass on a timer until shutdown. Returns immediately when no database is configured, because every window
/// is enforced in Postgres and there is nothing to collect in the in-memory stores the development build uses.
pub async fn run(state: AppState, shutdown: Shutdown) {
    let Some(db) = state.db.clone() else {
        return;
    };
    tracing::info!(
        interval_secs = SWEEP_INTERVAL.as_secs(),
        "retention sweep armed"
    );
    let mut ticker = tokio::time::interval(SWEEP_INTERVAL);
    ticker.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    // `interval` completes its first tick immediately; skip it so a restart does not sweep before the listeners answer.
    ticker.tick().await;
    loop {
        tokio::select! {
            () = shutdown.wait() => break,
            _ = ticker.tick() => {}
        }
        let now = state.now();
        match sweep_once(&db, now).await {
            Ok(swept) => {
                if let Some(metrics) = state.metrics.as_ref() {
                    let total = u64::try_from(swept.total()).unwrap_or(u64::MAX);
                    metrics.retention_swept(total);
                }
                tracing::info!(
                    looks = swept.looks,
                    objects = swept.objects,
                    contents = swept.contents,
                    sessions = swept.sessions,
                    codes = swept.codes,
                    presence = swept.presence,
                    "retention sweep"
                );
            }
            // A failed pass is not a reason to stop: the next tick retries, and the windows only grow wider.
            Err(error) => tracing::error!(error = %error, "retention sweep failed"),
        }
    }
}

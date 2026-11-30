//! Postgres launch-code store (A4).
//!
//! The code is stored as a hash; the row keeps the account, origin and `jti` until it is spent. Consuming one is a
//! single transaction with `FOR UPDATE`, so two launchers cannot both redeem it, and a mismatch leaves `consumed_at`
//! null so the rightful owner can still use it.
//!
//! @requirements F-08, F-09

use async_trait::async_trait;
use sqlx::{PgPool, Row};
use uuid::Uuid;

use crate::error::{Error, Result};
use crate::ids::{GameId, Pseudonym};

use super::play::{Consume, LaunchCode, LaunchCodeStore, LaunchIntent, LaunchTicket, Origin, Take};

/// Postgres launch codes.
#[derive(Clone, Debug)]
pub struct PgLaunchCodeStore {
    pool: PgPool,
}

impl PgLaunchCodeStore {
    /// Wrap a pool.
    #[must_use]
    pub fn new(pool: PgPool) -> Self {
        Self { pool }
    }
}

#[async_trait]
impl LaunchCodeStore for PgLaunchCodeStore {
    async fn live_for(&self, account: &Pseudonym, now: i64) -> Result<usize> {
        let count: i64 = sqlx::query_scalar(
            "SELECT COUNT(*) FROM launch_code \
             WHERE account_pseudonym = $1 AND consumed_at IS NULL AND expires_at > $2",
        )
        .bind(account.as_str())
        .bind(now)
        .fetch_one(&self.pool)
        .await?;
        Ok(usize::try_from(count).unwrap_or(usize::MAX))
    }

    async fn revoke(&self, code_hash: &[u8; 32]) -> Result<()> {
        sqlx::query("DELETE FROM launch_code WHERE code_hash = $1")
            .bind(code_hash.as_slice())
            .execute(&self.pool)
            .await?;
        Ok(())
    }

    async fn issue(&self, ticket: &LaunchTicket, origin: &Origin) -> Result<()> {
        sqlx::query(
            "INSERT INTO launch_code \
             (code_hash, account_pseudonym, game, origin, jti, created_at, expires_at) \
             VALUES ($1, $2, $3, $4, $5, $6, $7)",
        )
        .bind(ticket.code.hash().as_slice())
        .bind(ticket.account.as_str())
        .bind(ticket.game.into_inner())
        .bind(origin.as_str())
        .bind(ticket.jti)
        .bind(
            ticket
                .expires_at
                .saturating_sub(super::play::TICKET_TTL_SECS),
        )
        .bind(ticket.expires_at)
        .execute(&self.pool)
        .await?;
        Ok(())
    }

    async fn consume(
        &self,
        code: &LaunchCode,
        origin: &Origin,
        account: &Pseudonym,
        now: i64,
    ) -> Result<Consume> {
        let mut transaction = self.pool.begin().await?;
        let row = sqlx::query(
            "SELECT account_pseudonym, game, jti, origin, expires_at, consumed_at \
             FROM launch_code WHERE code_hash = $1 FOR UPDATE",
        )
        .bind(code.hash().as_slice())
        .fetch_optional(&mut *transaction)
        .await?;
        let Some(row) = row else {
            return Ok(Consume::Unknown);
        };
        let expires_at: i64 = row.try_get("expires_at")?;
        let stored_origin: String = row.try_get("origin")?;
        let stored_account: String = row.try_get("account_pseudonym")?;
        let consumed_at: Option<i64> = row.try_get("consumed_at")?;
        // Ownership first, then the clock, then the spent flag. The order is the rule: a code spent by somebody else
        // is a `mismatch` and not a `unknown`, and a code retried by its owner is the same intent again, because a
        // launcher that lost the response must not be told its launch never happened.
        if stored_origin != origin.as_str() || stored_account != account.as_str() {
            return Ok(Consume::Mismatch);
        }
        let jti: Uuid = row.try_get("jti")?;
        let game: Uuid = row.try_get("game")?;
        let intent = LaunchIntent {
            game: GameId::new(game),
            account: Pseudonym::parse(&stored_account)
                .map_err(|error| Error::Parse(format!("stored pseudonym invalid: {error}")))?,
            jti,
        };
        // The clock comes before the spent flag, as it does in the memory store: past its minute a code is
        // expired even if it was already redeemed. A spent row stays because presence checks the `jti` it
        // recorded; an unspent one is swept.
        if now >= expires_at {
            if consumed_at.is_none() {
                sqlx::query("DELETE FROM launch_code WHERE code_hash = $1")
                    .bind(code.hash().as_slice())
                    .execute(&mut *transaction)
                    .await?;
            }
            transaction.commit().await?;
            return Ok(Consume::Expired);
        }
        if consumed_at.is_some() {
            // The retry path. Nothing is written: the row already holds the `jti` presence is checked against.
            transaction.commit().await?;
            return Ok(Consume::Consumed(intent));
        }
        sqlx::query(
            "UPDATE launch_code SET consumed_at = $2, consumed_jti = $3 WHERE code_hash = $1",
        )
        .bind(code.hash().as_slice())
        .bind(now)
        .bind(jti)
        .execute(&mut *transaction)
        .await?;
        transaction.commit().await?;
        Ok(Consume::Consumed(intent))
    }

    async fn take(&self, code: &LaunchCode, origin: &Origin, now: i64) -> Result<Take> {
        let mut transaction = self.pool.begin().await?;
        let row = sqlx::query(
            "SELECT account_pseudonym, game, jti, origin, expires_at, consumed_at \
             FROM launch_code WHERE code_hash = $1 FOR UPDATE",
        )
        .bind(code.hash().as_slice())
        .fetch_optional(&mut *transaction)
        .await?;
        let Some(row) = row else {
            return Ok(Take::Unknown);
        };
        let expires_at: i64 = row.try_get("expires_at")?;
        let stored_origin: String = row.try_get("origin")?;
        let stored_account: String = row.try_get("account_pseudonym")?;
        let consumed_at: Option<i64> = row.try_get("consumed_at")?;
        if stored_origin != origin.as_str() {
            return Ok(Take::Mismatch);
        }
        let jti: Uuid = row.try_get("jti")?;
        let game: Uuid = row.try_get("game")?;
        let intent = LaunchIntent {
            game: GameId::new(game),
            account: Pseudonym::parse(&stored_account)
                .map_err(|error| Error::Parse(format!("stored pseudonym invalid: {error}")))?,
            jti,
        };
        // Same order as `consume`: expiry is absolute, retries are only inside the minute.
        if now >= expires_at {
            if consumed_at.is_none() {
                sqlx::query("DELETE FROM launch_code WHERE code_hash = $1")
                    .bind(code.hash().as_slice())
                    .execute(&mut *transaction)
                    .await?;
            }
            transaction.commit().await?;
            return Ok(Take::Expired);
        }
        if consumed_at.is_some() {
            // The retry, inside the code's own minute: a launcher that lost the response binds again rather than being
            // told its launch never happened.
            transaction.commit().await?;
            return Ok(Take::Taken(intent));
        }
        sqlx::query(
            "UPDATE launch_code SET consumed_at = $2, consumed_jti = $3 WHERE code_hash = $1",
        )
        .bind(code.hash().as_slice())
        .bind(now)
        .bind(jti)
        .execute(&mut *transaction)
        .await?;
        transaction.commit().await?;
        Ok(Take::Taken(intent))
    }
}

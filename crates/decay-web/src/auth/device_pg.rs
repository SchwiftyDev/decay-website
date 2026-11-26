//! Postgres-backed device authorization and refresh chains.
//!
//! A row here cannot be replayed as a credential: the device code is a hash and a chain is a counter. The
//! user-code lookup is deliberately partial, so a spent code stops existing for approval and description.
//!
//! @requirements F-04, F-09, F-10

use async_trait::async_trait;
use sqlx::{PgPool, Row};
use uuid::Uuid;

use crate::error::{Error, Result};
use crate::ids::Pseudonym;

use super::device::{
    Approval, ChainRecord, DeviceRequest, DeviceStore, Platform, Polled, RequestView,
};

/// Postgres device store.
#[derive(Clone, Debug)]
pub struct PgDeviceStore {
    pool: PgPool,
}

impl PgDeviceStore {
    /// Wrap a pool.
    #[must_use]
    pub fn new(pool: PgPool) -> Self {
        Self { pool }
    }
}

#[async_trait]
impl DeviceStore for PgDeviceStore {
    async fn start(
        &self,
        code_hash: &[u8; 32],
        user_code: &str,
        request: &DeviceRequest,
        created_at: i64,
        expires_at: i64,
    ) -> Result<()> {
        let result = sqlx::query(
            "INSERT INTO device_code \
             (id, code_hash, user_code, device_name, platform, created_at, expires_at) \
             VALUES ($1, $2, $3, $4, $5, $6, $7)",
        )
        .bind(Uuid::new_v4())
        .bind(code_hash.as_slice())
        .bind(user_code)
        .bind(&request.name)
        .bind(request.platform.as_str())
        .bind(created_at)
        .bind(expires_at)
        .execute(&self.pool)
        .await;
        match result {
            Ok(_) => Ok(()),
            Err(sqlx::Error::Database(error)) if error.code().as_deref() == Some("23505") => {
                Err(Error::Conflict("user code already live".to_owned()))
            }
            Err(error) => Err(Error::Database(error)),
        }
    }

    async fn describe(&self, user_code: &str, now: i64) -> Result<Option<RequestView>> {
        let row = sqlx::query(
            "SELECT device_name, platform, created_at FROM device_code \
             WHERE user_code = $1 AND expires_at > $2 \
               AND approved_at IS NULL AND consumed_at IS NULL \
             ORDER BY created_at DESC LIMIT 1",
        )
        .bind(user_code)
        .bind(now)
        .fetch_optional(&self.pool)
        .await?;
        row.map(|row| {
            let name: String = row.try_get("device_name")?;
            let platform: String = row.try_get("platform")?;
            Ok(RequestView {
                name,
                platform: Platform::parse(&platform)
                    .map_err(|error| Error::Parse(format!("stored platform invalid: {error}")))?,
                requested_at: row.try_get("created_at")?,
            })
        })
        .transpose()
    }

    async fn approve(&self, user_code: &str, account: &Pseudonym, now: i64) -> Result<Approval> {
        let mut transaction = self.pool.begin().await?;
        let row = sqlx::query(
            "SELECT id, expires_at, approved_at FROM device_code \
             WHERE user_code = $1 AND consumed_at IS NULL AND approved_at IS NULL \
             ORDER BY created_at DESC LIMIT 1 FOR UPDATE",
        )
        .bind(user_code)
        .fetch_optional(&mut *transaction)
        .await?;
        let Some(row) = row else {
            return Ok(Approval::Unknown);
        };
        let expires_at: i64 = row.try_get("expires_at")?;
        let approved_at: Option<i64> = row.try_get("approved_at")?;
        if now >= expires_at {
            return Ok(Approval::Expired);
        }
        if approved_at.is_some() {
            return Ok(Approval::AlreadyApproved);
        }
        let id: Uuid = row.try_get("id")?;
        sqlx::query("UPDATE device_code SET approved_account = $2, approved_at = $3 WHERE id = $1")
            .bind(id)
            .bind(account.as_str())
            .bind(now)
            .execute(&mut *transaction)
            .await?;
        transaction.commit().await?;
        Ok(Approval::Approved)
    }

    async fn poll(&self, code_hash: &[u8; 32], now: i64) -> Result<Polled> {
        let mut transaction = self.pool.begin().await?;
        let row = sqlx::query(
            "SELECT id, expires_at, last_poll_at, approved_account FROM device_code \
             WHERE code_hash = $1 AND consumed_at IS NULL FOR UPDATE",
        )
        .bind(code_hash.as_slice())
        .fetch_optional(&mut *transaction)
        .await?;
        let Some(row) = row else {
            return Ok(Polled::Unknown);
        };
        let id: Uuid = row.try_get("id")?;
        let expires_at: i64 = row.try_get("expires_at")?;
        if now >= expires_at {
            sqlx::query("UPDATE device_code SET consumed_at = $2 WHERE id = $1")
                .bind(id)
                .bind(now)
                .execute(&mut *transaction)
                .await?;
            transaction.commit().await?;
            return Ok(Polled::Expired);
        }
        if let Some(last) = row.try_get::<Option<i64>, _>("last_poll_at")?
            && now.saturating_sub(last) < super::device::POLL_INTERVAL_SECS
        {
            return Ok(Polled::SlowDown);
        }
        sqlx::query("UPDATE device_code SET last_poll_at = $2 WHERE id = $1")
            .bind(id)
            .bind(now)
            .execute(&mut *transaction)
            .await?;
        let approved: Option<String> = row.try_get("approved_account")?;
        let Some(account) = approved else {
            transaction.commit().await?;
            return Ok(Polled::Pending);
        };
        let account = Pseudonym::parse(&account)
            .map_err(|error| Error::Parse(format!("stored pseudonym invalid: {error}")))?;
        let chain = Uuid::new_v4();
        sqlx::query(
            "INSERT INTO device_chain (id, account_pseudonym, counter, created_at, last_rotation) \
             VALUES ($1, $2, 0, $3, $3)",
        )
        .bind(chain)
        .bind(account.as_str())
        .bind(now)
        .execute(&mut *transaction)
        .await?;
        sqlx::query("UPDATE device_code SET consumed_at = $2 WHERE id = $1")
            .bind(id)
            .bind(now)
            .execute(&mut *transaction)
            .await?;
        transaction.commit().await?;
        Ok(Polled::Approved { account, chain })
    }

    async fn bind(&self, account: &Pseudonym, now: i64) -> Result<Uuid> {
        let chain = Uuid::new_v4();
        sqlx::query(
            "INSERT INTO device_chain (id, account_pseudonym, counter, created_at, last_rotation) \
             VALUES ($1, $2, 0, $3, $3)",
        )
        .bind(chain)
        .bind(account.as_str())
        .bind(now)
        .execute(&self.pool)
        .await?;
        Ok(chain)
    }

    async fn chain(&self, id: Uuid) -> Result<Option<ChainRecord>> {
        let row = sqlx::query(
            "SELECT account_pseudonym, counter, last_rotation, created_at, revoked_at \
             FROM device_chain WHERE id = $1",
        )
        .bind(id)
        .fetch_optional(&self.pool)
        .await?;
        row.map(|row| {
            let account: String = row.try_get("account_pseudonym")?;
            Ok(ChainRecord {
                account: Pseudonym::parse(&account)
                    .map_err(|error| Error::Parse(format!("stored pseudonym invalid: {error}")))?,
                counter: u64::try_from(row.try_get::<i64, _>("counter")?).unwrap_or(0),
                last_rotation: row.try_get("last_rotation")?,
                created_at: row.try_get("created_at")?,
                revoked: row.try_get::<Option<i64>, _>("revoked_at")?.is_some(),
            })
        })
        .transpose()
    }

    async fn advance(&self, id: Uuid, counter: u64, now: i64) -> Result<()> {
        sqlx::query("UPDATE device_chain SET counter = $2, last_rotation = $3 WHERE id = $1")
            .bind(id)
            .bind(i64::try_from(counter).unwrap_or(i64::MAX))
            .bind(now)
            .execute(&self.pool)
            .await?;
        Ok(())
    }

    async fn revoke(&self, id: Uuid, now: i64) -> Result<bool> {
        let result = sqlx::query(
            "UPDATE device_chain SET revoked_at = COALESCE(revoked_at, $2) WHERE id = $1",
        )
        .bind(id)
        .bind(now)
        .execute(&self.pool)
        .await?;
        Ok(result.rows_affected() > 0)
    }

    async fn chains_for(&self, account: &Pseudonym) -> Result<Vec<(Uuid, ChainRecord)>> {
        let rows = sqlx::query(
            "SELECT id, counter, last_rotation, created_at, revoked_at FROM device_chain \
             WHERE account_pseudonym = $1 ORDER BY created_at ASC, id ASC",
        )
        .bind(account.as_str())
        .fetch_all(&self.pool)
        .await?;
        rows.into_iter()
            .map(|row| {
                let id: Uuid = row.try_get("id")?;
                Ok((
                    id,
                    ChainRecord {
                        account: account.clone(),
                        counter: u64::try_from(row.try_get::<i64, _>("counter")?).unwrap_or(0),
                        last_rotation: row.try_get("last_rotation")?,
                        created_at: row.try_get("created_at")?,
                        revoked: row.try_get::<Option<i64>, _>("revoked_at")?.is_some(),
                    },
                ))
            })
            .collect()
    }

    async fn revoke_pending(&self, account: &Pseudonym, now: i64) -> Result<u64> {
        let result = sqlx::query(
            "UPDATE device_code SET consumed_at = $2 \
             WHERE approved_account = $1 AND consumed_at IS NULL",
        )
        .bind(account.as_str())
        .bind(now)
        .execute(&self.pool)
        .await?;
        Ok(result.rows_affected())
    }

    async fn revoke_all(&self, account: &Pseudonym, now: i64) -> Result<u64> {
        let result = sqlx::query(
            "UPDATE device_chain SET revoked_at = COALESCE(revoked_at, $2) \
             WHERE account_pseudonym = $1 AND revoked_at IS NULL",
        )
        .bind(account.as_str())
        .bind(now)
        .execute(&self.pool)
        .await?;
        Ok(result.rows_affected())
    }
}

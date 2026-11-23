//! Postgres session store.
//!
//! Only the hash is stored. The app role has INSERT/UPDATE/SELECT on this table
//! and no DDL rights; migrations use a separate credential.
//!
//! @requirements F-04, F-09

use async_trait::async_trait;
use sqlx::{PgPool, Row};

use crate::error::{Error, Result};
use crate::ids::Pseudonym;

use super::session::{AuthLevel, AuthMethod, Session, SessionHash, SessionStore};

/// Postgres-backed sessions.
#[derive(Clone, Debug)]
pub struct PgSessionStore {
    pool: PgPool,
}

impl PgSessionStore {
    /// Wrap a pool.
    #[must_use]
    pub fn new(pool: PgPool) -> Self {
        Self { pool }
    }
}

fn read_session(row: &sqlx::postgres::PgRow) -> Result<Session> {
    let subject: String = row.try_get("subject_pseudonym")?;
    let auth_level: String = row.try_get("auth_level")?;
    let amr: Vec<String> = row.try_get("amr")?;
    Ok(Session {
        subject: Pseudonym::parse(&subject)
            .map_err(|error| Error::Parse(format!("stored pseudonym invalid: {error}")))?,
        auth_level: AuthLevel::parse(&auth_level)
            .ok_or_else(|| Error::Parse("stored session has an unknown auth level".to_owned()))?,
        amr: amr
            .iter()
            .filter_map(|method| AuthMethod::parse(method))
            .collect(),
        issued_at: row.try_get("issued_at")?,
        expires_at: row.try_get("expires_at")?,
        revoked_at: row.try_get("revoked_at")?,
    })
}

#[async_trait]
impl SessionStore for PgSessionStore {
    async fn create(&self, hash: &SessionHash, session: &Session) -> Result<()> {
        let amr: Vec<String> = session
            .amr
            .iter()
            .map(|method| method.as_str().to_owned())
            .collect();
        sqlx::query(
            "INSERT INTO web_session \
             (session_hash, subject_pseudonym, auth_level, amr, issued_at, expires_at, revoked_at) \
             VALUES ($1, $2, $3, $4, $5, $6, $7)",
        )
        .bind(hash.as_bytes().as_slice())
        .bind(session.subject.as_str())
        .bind(session.auth_level.as_str())
        .bind(amr)
        .bind(session.issued_at)
        .bind(session.expires_at)
        .bind(session.revoked_at)
        .execute(&self.pool)
        .await?;
        Ok(())
    }

    async fn find(&self, hash: &SessionHash, now: i64) -> Result<Option<Session>> {
        let row = sqlx::query(
            "SELECT subject_pseudonym, auth_level, amr, issued_at, expires_at, revoked_at \
             FROM web_session \
             WHERE session_hash = $1 AND revoked_at IS NULL AND expires_at > $2",
        )
        .bind(hash.as_bytes().as_slice())
        .bind(now)
        .fetch_optional(&self.pool)
        .await?;
        row.map(|row| read_session(&row)).transpose()
    }

    async fn list_for(&self, subject: &Pseudonym, now: i64) -> Result<Vec<(SessionHash, Session)>> {
        let rows = sqlx::query(
            "SELECT session_hash, subject_pseudonym, auth_level, amr, issued_at, expires_at, \
                    revoked_at \
             FROM web_session \
             WHERE subject_pseudonym = $1 AND revoked_at IS NULL AND expires_at > $2 \
             ORDER BY issued_at ASC, expires_at ASC",
        )
        .bind(subject.as_str())
        .bind(now)
        .fetch_all(&self.pool)
        .await?;
        rows.into_iter()
            .map(|row| {
                let bytes: Vec<u8> = row.try_get("session_hash")?;
                let hash = SessionHash::from_slice(&bytes)
                    .ok_or_else(|| Error::Parse("stored session hash invalid".to_owned()))?;
                Ok((hash, read_session(&row)?))
            })
            .collect()
    }

    async fn revoke(&self, hash: &SessionHash, now: i64) -> Result<()> {
        sqlx::query(
            "UPDATE web_session SET revoked_at = COALESCE(revoked_at, $2) \
             WHERE session_hash = $1",
        )
        .bind(hash.as_bytes().as_slice())
        .bind(now)
        .execute(&self.pool)
        .await?;
        Ok(())
    }

    async fn revoke_all(&self, subject: &Pseudonym, now: i64) -> Result<()> {
        sqlx::query(
            "UPDATE web_session SET revoked_at = COALESCE(revoked_at, $2) \
             WHERE subject_pseudonym = $1 AND revoked_at IS NULL",
        )
        .bind(subject.as_str())
        .bind(now)
        .execute(&self.pool)
        .await?;
        Ok(())
    }
}

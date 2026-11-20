//! Postgres access.
//!
//! The app role may not run DDL. Migrations run through the `migrate` command
//! with a separate credential. Multi-row invariants use SERIALIZABLE; use
//! [`Db::begin_serializable`] rather than the pool default.
//!
//! @requirements F-09

use std::str::FromStr;
use std::time::Duration;

use sqlx::postgres::{PgConnectOptions, PgPoolOptions};
use sqlx::{PgPool, Postgres, Transaction};

use crate::config::DatabaseConfig;
use crate::error::{Error, Result};

/// A bounded Postgres pool.
#[derive(Clone, Debug)]
pub struct Db {
    pool: PgPool,
}

impl Db {
    /// Connect with strict timeouts and a statement budget.
    pub async fn connect(config: &DatabaseConfig) -> Result<Self> {
        let url = config.url().ok_or(Error::NotConfigured("database.url"))?;
        let options = PgConnectOptions::from_str(url)
            .map_err(|error| Error::Config(format!("invalid database URL: {error}")))?
            .application_name("decay-web")
            .options([
                ("statement_timeout", config.statement_timeout_ms.to_string()),
                ("idle_in_transaction_session_timeout", "15000".to_owned()),
            ]);
        let pool = PgPoolOptions::new()
            .max_connections(config.max_connections)
            .min_connections(0)
            .acquire_timeout(Duration::from_secs(config.acquire_timeout_secs))
            .connect_with(options)
            .await?;
        Ok(Self { pool })
    }

    /// Wrap an existing pool. Used by tests and migrations.
    #[must_use]
    pub fn from_pool(pool: PgPool) -> Self {
        Self { pool }
    }

    /// Underlying pool for repositories.
    #[must_use]
    pub fn pool(&self) -> &PgPool {
        &self.pool
    }

    /// Round-trip check for readiness.
    pub async fn ping(&self) -> Result<()> {
        sqlx::query("SELECT 1").execute(&self.pool).await?;
        Ok(())
    }

    /// Begin a SERIALIZABLE transaction for a multi-row invariant.
    pub async fn begin_serializable(&self) -> Result<Transaction<'_, Postgres>> {
        let mut transaction = self.pool.begin().await?;
        sqlx::query("SET TRANSACTION ISOLATION LEVEL SERIALIZABLE")
            .execute(&mut *transaction)
            .await?;
        Ok(transaction)
    }

    /// Close the pool, waiting for checked-out connections.
    pub async fn close(&self) {
        self.pool.close().await;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn f09_config_debug_redacts_database_url() {
        let config = DatabaseConfig {
            url: Some(secrecy::SecretString::from(
                "postgres://user:super-secret@localhost/db".to_owned(),
            )),
            max_connections: 2,
            acquire_timeout_secs: 3,
            statement_timeout_ms: 1_000,
        };
        let debug = format!("{config:?}");
        assert!(!debug.contains("super-secret"));
        assert!(config.is_configured());
    }
}

//! Favourites (D10): an account's own saved assets.
//!
//! A favourite is a pointer, not a purchase: it grants nothing, has no price and no pending state. The pair is the
//! primary key, so saving twice is one row and unsaving is a delete. A saved asset may later be hidden or removed;
//! the list applies the same visibility rule as the catalog, so a hidden asset appears only to its owner.
//!
//! @requirements F-25

use sqlx::PgPool;
use uuid::Uuid;

use crate::data::catalog::{Asset, row_asset};
use crate::error::Result;

/// Favourite storage, backed by the web database.
#[derive(Clone, Debug)]
pub struct Favourites {
    pool: PgPool,
}

impl Favourites {
    /// Bind a store to a pool.
    #[must_use]
    pub fn new(pool: PgPool) -> Self {
        Self { pool }
    }

    /// Save an asset. Returns whether a row was written; saving twice answers false.
    pub async fn add(&self, account: Uuid, asset: Uuid, now: i64) -> Result<bool> {
        let written = sqlx::query(
            "INSERT INTO favourite (account, asset, created_at) VALUES ($1, $2, $3) \
             ON CONFLICT (account, asset) DO NOTHING",
        )
        .bind(account)
        .bind(asset)
        .bind(now)
        .execute(&self.pool)
        .await?
        .rows_affected();
        Ok(written > 0)
    }

    /// Remove a saved asset. Returns whether a row was removed.
    pub async fn remove(&self, account: Uuid, asset: Uuid) -> Result<bool> {
        let removed = sqlx::query("DELETE FROM favourite WHERE account = $1 AND asset = $2")
            .bind(account)
            .bind(asset)
            .execute(&self.pool)
            .await?
            .rows_affected();
        Ok(removed > 0)
    }

    /// Whether this account has saved this asset.
    pub async fn is_favourite(&self, account: Uuid, asset: Uuid) -> Result<bool> {
        let exists = sqlx::query_scalar::<_, bool>(
            "SELECT EXISTS (SELECT 1 FROM favourite WHERE account = $1 AND asset = $2)",
        )
        .bind(account)
        .bind(asset)
        .fetch_one(&self.pool)
        .await?;
        Ok(exists)
    }

    /// Flip the saved state and answer the new one.
    pub async fn toggle(&self, account: Uuid, asset: Uuid, now: i64) -> Result<bool> {
        if self.is_favourite(account, asset).await? {
            self.remove(account, asset).await?;
            Ok(false)
        } else {
            self.add(account, asset, now).await?;
            Ok(true)
        }
    }

    /// The account's saved assets, newest save first, under the catalog's visibility rule.
    pub async fn list(&self, account: Uuid, limit: usize) -> Result<Vec<Asset>> {
        let rows = sqlx::query(
            "SELECT a.id, a.account_id, a.slug, a.title, a.kind, a.moderation, a.custody, \
                    a.price_debucks, a.license, a.current_version, a.created_at, a.updated_at, \
                    v.content_hash, v.bytes \
               FROM favourite f \
               JOIN asset a ON a.id = f.asset \
               LEFT JOIN asset_version v ON v.asset_id = a.id AND v.version = a.current_version \
              WHERE f.account = $1 \
                AND (a.moderation = 'visible' OR a.account_id = $1) \
              ORDER BY f.created_at DESC, a.id \
              LIMIT $2",
        )
        .bind(account)
        .bind(i64::try_from(limit).unwrap_or(i64::MAX))
        .fetch_all(&self.pool)
        .await?;
        rows.iter().map(row_asset).collect()
    }
}

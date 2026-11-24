//! Following: one account pointing at another (D9).
//!
//! Unlike friendship there is no request and no acceptance: a follow exists or it does not. Following twice is one
//! row, unfollowing is a delete, and nothing here can follow yourself. The profile reads two counts and one boolean;
//! that is the whole surface until there is a page that lists followers.
//!
//! @requirements F-11

use sqlx::PgPool;
use uuid::Uuid;

use crate::error::Result;

/// Follow storage, backed by the web database.
#[derive(Clone, Debug)]
pub struct Follows {
    pool: PgPool,
}

impl Follows {
    /// Bind a store to a pool.
    #[must_use]
    pub fn new(pool: PgPool) -> Self {
        Self { pool }
    }

    /// Follow somebody. Returns whether a row was written: following twice answers false, and following yourself is
    /// refused without a write.
    pub async fn follow(&self, from: Uuid, to: Uuid, now: i64) -> Result<bool> {
        if from == to {
            return Ok(false);
        }
        let written = sqlx::query(
            "INSERT INTO follow (follower, followed, created_at) VALUES ($1, $2, $3) \
             ON CONFLICT (follower, followed) DO NOTHING",
        )
        .bind(from)
        .bind(to)
        .bind(now)
        .execute(&self.pool)
        .await?
        .rows_affected();
        Ok(written > 0)
    }

    /// Stop following. Returns whether a row was removed.
    pub async fn unfollow(&self, from: Uuid, to: Uuid) -> Result<bool> {
        let removed = sqlx::query("DELETE FROM follow WHERE follower = $1 AND followed = $2")
            .bind(from)
            .bind(to)
            .execute(&self.pool)
            .await?
            .rows_affected();
        Ok(removed > 0)
    }

    /// Whether `follower` follows `followed`.
    pub async fn is_following(&self, from: Uuid, to: Uuid) -> Result<bool> {
        let exists = sqlx::query_scalar::<_, bool>(
            "SELECT EXISTS (SELECT 1 FROM follow WHERE follower = $1 AND followed = $2)",
        )
        .bind(from)
        .bind(to)
        .fetch_one(&self.pool)
        .await?;
        Ok(exists)
    }

    /// How many accounts follow this one.
    pub async fn followers(&self, account: Uuid) -> Result<i64> {
        let count = sqlx::query_scalar::<_, i64>("SELECT count(*) FROM follow WHERE followed = $1")
            .bind(account)
            .fetch_one(&self.pool)
            .await?;
        Ok(count)
    }

    /// How many accounts this one follows.
    pub async fn following(&self, account: Uuid) -> Result<i64> {
        let count = sqlx::query_scalar::<_, i64>("SELECT count(*) FROM follow WHERE follower = $1")
            .bind(account)
            .fetch_one(&self.pool)
            .await?;
        Ok(count)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_follow_store_is_cheap_to_clone() {
        let _: fn(PgPool) -> Follows = Follows::new;
    }
}

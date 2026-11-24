//! Friendship: requests, the friends list and removal (D9).
//!
//! A friendship is one row between two accounts with one direction and one state. `pending` means the requester asked
//! and the addressee has not answered; `accepted` means both did. The pair is unique whichever direction it was asked
//! in, so the reverse request cannot become a second row and the accept and the remove always agree.
//!
//! A reciprocal request is an acceptance: asking somebody who already asked you makes the two friends rather than
//! leaving two pendings that each wait on the other. Asking a person who is already a friend, or asking twice, changes
//! nothing and says which case it was.
//!
//! Accounts are looked up by handle inside the same transaction as the write, so a request cannot name a person who
//! was closed or had not finished their profile a moment before.
//!
//! @requirements F-11

use sqlx::{PgPool, Row};
use uuid::Uuid;

use crate::error::Result;

/// Most friends or requests one page reads. The page is a list, not an export.
pub const LIST_LIMIT: i64 = 200;

/// One friend, as the page shows them.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Friend {
    /// The other account.
    pub account: Uuid,
    /// Their handle, which is also their profile path.
    pub handle: String,
    /// Their display name, when they chose one.
    pub display_name: Option<String>,
    /// Their number, for a profile link that survives a rename.
    pub user_number: i64,
    /// When the row last changed: requested, or accepted.
    pub since: i64,
}

/// What a request did. Every answer names itself, so the page can say it rather than look successful and do nothing.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum RequestOutcome {
    /// A pending request was written.
    Pending,
    /// The other person had already asked, so the two are now friends.
    Accepted,
    /// They were already friends; nothing changed.
    AlreadyFriends,
    /// This account already asked and the other person has not answered.
    AlreadyPending,
    /// The handle names no live, finished account.
    UnknownHandle,
    /// The handle is this account's own.
    SelfRequest,
}

/// What an acceptance did.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum AcceptOutcome {
    /// The pending request became a friendship.
    Accepted,
    /// There was no pending request from that account.
    Nothing,
}

/// Friend storage, backed by the web database.
#[derive(Clone, Debug)]
pub struct Friends {
    pool: PgPool,
}

impl Friends {
    /// Bind a store to a pool.
    #[must_use]
    pub fn new(pool: PgPool) -> Self {
        Self { pool }
    }

    /// Ask a handle to be friends. The lookup and the write share one transaction.
    pub async fn request(&self, account: Uuid, handle: &str, now: i64) -> Result<RequestOutcome> {
        let mut tx = self.pool.begin().await?;
        let target = sqlx::query(
            "SELECT id FROM account \
              WHERE handle = $1 AND state = 'active' \
              FOR UPDATE",
        )
        .bind(handle)
        .fetch_optional(&mut *tx)
        .await?
        .map(|row| row.try_get::<Uuid, _>("id"))
        .transpose()?;
        let Some(target) = target else {
            tx.rollback().await?;
            return Ok(RequestOutcome::UnknownHandle);
        };
        if target == account {
            tx.rollback().await?;
            return Ok(RequestOutcome::SelfRequest);
        }
        let existing = sqlx::query(
            "SELECT requester, addressee, state FROM friendship \
              WHERE (requester = $1 AND addressee = $2) OR (requester = $2 AND addressee = $1) \
              FOR UPDATE",
        )
        .bind(account)
        .bind(target)
        .fetch_optional(&mut *tx)
        .await?;
        let outcome = if let Some(row) = existing {
            let requester: Uuid = row.try_get("requester")?;
            let state: String = row.try_get("state")?;
            if state == "accepted" {
                RequestOutcome::AlreadyFriends
            } else if requester == account {
                RequestOutcome::AlreadyPending
            } else {
                sqlx::query(
                    "UPDATE friendship SET state = 'accepted', updated_at = $1 \
                      WHERE requester = $2 AND addressee = $3",
                )
                .bind(now)
                .bind(target)
                .bind(account)
                .execute(&mut *tx)
                .await?;
                RequestOutcome::Accepted
            }
        } else {
            sqlx::query(
                "INSERT INTO friendship (requester, addressee, state, created_at, updated_at) \
                 VALUES ($1, $2, 'pending', $3, $3)",
            )
            .bind(account)
            .bind(target)
            .bind(now)
            .execute(&mut *tx)
            .await?;
            RequestOutcome::Pending
        };
        tx.commit().await?;
        Ok(outcome)
    }

    /// Accept one pending request addressed to this account.
    pub async fn accept(&self, account: Uuid, from: Uuid, now: i64) -> Result<AcceptOutcome> {
        let updated = sqlx::query(
            "UPDATE friendship SET state = 'accepted', updated_at = $1 \
              WHERE requester = $2 AND addressee = $3 AND state = 'pending'",
        )
        .bind(now)
        .bind(from)
        .bind(account)
        .execute(&self.pool)
        .await?
        .rows_affected();
        Ok(if updated == 0 {
            AcceptOutcome::Nothing
        } else {
            AcceptOutcome::Accepted
        })
    }

    /// Remove a friendship or withdraw a request, in either direction.
    pub async fn remove(&self, account: Uuid, other: Uuid) -> Result<bool> {
        let removed = sqlx::query(
            "DELETE FROM friendship \
              WHERE (requester = $1 AND addressee = $2) OR (requester = $2 AND addressee = $1)",
        )
        .bind(account)
        .bind(other)
        .execute(&self.pool)
        .await?
        .rows_affected();
        Ok(removed > 0)
    }

    /// How many accepted friends one account has.
    pub async fn count(&self, account: Uuid) -> Result<i64> {
        let count = sqlx::query_scalar::<_, i64>(
            "SELECT count(*) FROM friendship \
              WHERE state = 'accepted' AND (requester = $1 OR addressee = $1)",
        )
        .bind(account)
        .fetch_one(&self.pool)
        .await?;
        Ok(count)
    }

    /// How many accepted friends two accounts share. The pair itself is not counted unless they are friends, in which
    /// case neither is the other in the shared list, so the answer is the intersection only.
    pub async fn mutual(&self, first: Uuid, second: Uuid) -> Result<i64> {
        let count = sqlx::query_scalar::<_, i64>(
            "SELECT count(*) FROM ( \
               SELECT CASE WHEN f1.requester = $1 THEN f1.addressee ELSE f1.requester END AS other \
                 FROM friendship f1 \
                WHERE f1.state = 'accepted' AND (f1.requester = $1 OR f1.addressee = $1) \
             ) mine \
             JOIN friendship f2 ON f2.state = 'accepted' \
              AND ((f2.requester = $2 AND f2.addressee = mine.other) \
                OR (f2.addressee = $2 AND f2.requester = mine.other))",
        )
        .bind(first)
        .bind(second)
        .fetch_one(&self.pool)
        .await?;
        Ok(count)
    }

    /// Whether the two are accepted friends, in either direction.
    pub async fn is_friend(&self, first: Uuid, second: Uuid) -> Result<bool> {
        let exists = sqlx::query_scalar::<_, bool>(
            "SELECT EXISTS (SELECT 1 FROM friendship WHERE state = 'accepted' \
              AND ((requester = $1 AND addressee = $2) OR (requester = $2 AND addressee = $1)))",
        )
        .bind(first)
        .bind(second)
        .fetch_one(&self.pool)
        .await?;
        Ok(exists)
    }

    /// Whether `from` has an unanswered request to `to`.
    pub async fn has_pending(&self, from: Uuid, to: Uuid) -> Result<bool> {
        let exists = sqlx::query_scalar::<_, bool>(
            "SELECT EXISTS (SELECT 1 FROM friendship \
              WHERE requester = $1 AND addressee = $2 AND state = 'pending')",
        )
        .bind(from)
        .bind(to)
        .fetch_one(&self.pool)
        .await?;
        Ok(exists)
    }

    /// Accepted friends, by handle.
    pub async fn friends(&self, account: Uuid) -> Result<Vec<Friend>> {
        let rows = sqlx::query(
            "SELECT a.id, a.handle, a.display_name, a.user_number, f.updated_at AS since \
               FROM friendship f \
               JOIN account a ON a.id = CASE WHEN f.requester = $1 THEN f.addressee ELSE f.requester END \
              WHERE f.state = 'accepted' AND (f.requester = $1 OR f.addressee = $1) \
              ORDER BY a.handle ASC LIMIT $2",
        )
        .bind(account)
        .bind(LIST_LIMIT)
        .fetch_all(&self.pool)
        .await?;
        rows.iter().map(friend_from_row).collect()
    }

    /// Requests addressed to this account, newest first.
    pub async fn incoming(&self, account: Uuid) -> Result<Vec<Friend>> {
        let rows = sqlx::query(
            "SELECT a.id, a.handle, a.display_name, a.user_number, f.created_at AS since \
               FROM friendship f \
               JOIN account a ON a.id = f.requester \
              WHERE f.addressee = $1 AND f.state = 'pending' \
              ORDER BY f.created_at DESC LIMIT $2",
        )
        .bind(account)
        .bind(LIST_LIMIT)
        .fetch_all(&self.pool)
        .await?;
        rows.iter().map(friend_from_row).collect()
    }

    /// Requests this account sent that are still unanswered, newest first.
    pub async fn outgoing(&self, account: Uuid) -> Result<Vec<Friend>> {
        let rows = sqlx::query(
            "SELECT a.id, a.handle, a.display_name, a.user_number, f.created_at AS since \
               FROM friendship f \
               JOIN account a ON a.id = f.addressee \
              WHERE f.requester = $1 AND f.state = 'pending' \
              ORDER BY f.created_at DESC LIMIT $2",
        )
        .bind(account)
        .bind(LIST_LIMIT)
        .fetch_all(&self.pool)
        .await?;
        rows.iter().map(friend_from_row).collect()
    }
}

fn friend_from_row(row: &sqlx::postgres::PgRow) -> Result<Friend> {
    Ok(Friend {
        account: row.try_get("id")?,
        handle: row.try_get("handle")?,
        display_name: row.try_get("display_name")?,
        user_number: row.try_get("user_number")?,
        since: row.try_get("since")?,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_outcome_names_itself_once() {
        let outcomes = [
            RequestOutcome::Pending,
            RequestOutcome::Accepted,
            RequestOutcome::AlreadyFriends,
            RequestOutcome::AlreadyPending,
            RequestOutcome::UnknownHandle,
            RequestOutcome::SelfRequest,
        ];
        for (index, outcome) in outcomes.iter().enumerate() {
            assert!(
                !outcomes[..index].contains(outcome),
                "each outcome is distinct"
            );
        }
    }
}

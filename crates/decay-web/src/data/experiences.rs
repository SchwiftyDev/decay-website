//! Published experiences: the public list and one experience's page (F-27).
//!
//! An experience is a row the publish path owns: a handle, a moderation state and the stored documents under it. The
//! site's list shows only `visible`, because `hidden` is a takedown in progress and `removed` does not exist. Its
//! creator can still open a hidden experience's page, so a takedown is something they can see rather than guess at.
//!
//! The list is keyset-paged by handle, which is unique among live experiences, so a page boundary survives a new
//! publish. The cursor is the handle itself, encoded so a caller cannot page by hand-tuning a sort key.
//!
//! @requirements F-27

use sqlx::{PgPool, Row};
use uuid::Uuid;

use crate::crypto::{decode_base64url, encode_base64url};
use crate::error::Result;

/// Most experiences one page shows.
pub const PAGE_LIMIT: usize = 24;
/// Most stored documents one experience's page lists. The count and the total are over every live object.
pub const DOCUMENT_LIMIT: i64 = 10;

/// Where a page of experiences stopped.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ExperienceCursor(String);

impl ExperienceCursor {
    /// A cursor at one handle, when the handle is one the schema would accept.
    #[must_use]
    pub fn new(handle: &str) -> Option<Self> {
        handle_ok(handle).then(|| Self(handle.to_owned()))
    }

    /// The opaque form that rides in a URL.
    #[must_use]
    pub fn encode(&self) -> String {
        encode_base64url(self.0.as_bytes())
    }

    /// Read a cursor, refusing anything that is not one encoded handle.
    #[must_use]
    pub fn parse(value: &str) -> Option<Self> {
        let bytes = decode_base64url(value).ok()?;
        let handle = String::from_utf8(bytes).ok()?;
        Self::new(&handle)
    }

    /// The handle the next page starts after.
    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

/// Whether a handle is the shape the schema enforces: three to thirty-two characters, starting with a letter or a
/// digit and otherwise lower-case letters, digits, dashes and underscores.
#[must_use]
pub fn handle_ok(value: &str) -> bool {
    let bytes = value.as_bytes();
    if bytes.len() < 3 || bytes.len() > 32 {
        return false;
    }
    let first = bytes[0];
    if !(first.is_ascii_lowercase() || first.is_ascii_digit()) {
        return false;
    }
    bytes.iter().all(|byte| {
        byte.is_ascii_lowercase() || byte.is_ascii_digit() || matches!(byte, b'_' | b'-')
    })
}

/// Whether this moderation state may be shown to this viewer. `removed` is never shown, to anyone, because the
/// experience no longer exists; `hidden` is shown only to the account that owns it.
#[must_use]
pub fn visible_to(moderation: &str, owner: bool) -> bool {
    match moderation {
        "visible" => true,
        "hidden" => owner,
        _ => false,
    }
}

/// Whether the launcher may be offered this experience. Only a visible one: a takedown in progress must not mint a
/// launch code, which is the same rule `POST /v1/play` applies.
#[must_use]
pub fn playable(moderation: &str) -> bool {
    moderation == "visible"
}

/// One experience as the list shows it.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ExperienceCard {
    /// The experience's id, which a launch code names.
    pub id: Uuid,
    /// The public name and URL key.
    pub handle: String,
    /// `visible` or `hidden`; the list only ever returns `visible`.
    pub moderation: String,
    /// First publish in unix milliseconds, when it has one.
    pub published_ms: Option<i64>,
    /// Live stored documents.
    pub documents: i64,
    /// Bytes those documents hold.
    pub bytes: i64,
    /// The owner's profile number.
    pub owner_number: i64,
    /// The owner's handle, when it has one.
    pub owner_handle: Option<String>,
    /// The owner's display name, when it differs from the handle.
    pub owner_name: Option<String>,
}

/// One stored document under an experience.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ExperienceDocument {
    /// The content hash, which is the object's identity everywhere.
    pub hash: String,
    /// Its size in bytes.
    pub bytes: i64,
    /// When it was committed, in unix milliseconds.
    pub committed_ms: i64,
}

/// One experience's page: its facts and its most recent documents.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ExperienceDetail {
    /// The experience's id.
    pub id: Uuid,
    /// The account that owns it.
    pub account_id: Uuid,
    /// The public name and URL key.
    pub handle: String,
    /// `visible` or `hidden`; `removed` is never returned.
    pub moderation: String,
    /// When the row was created, in unix milliseconds.
    pub created_ms: i64,
    /// First publish in unix milliseconds, when it has one.
    pub published_ms: Option<i64>,
    /// The owner's profile number.
    pub owner_number: i64,
    /// The owner's handle, when it has one.
    pub owner_handle: Option<String>,
    /// The owner's display name, when it differs from the handle.
    pub owner_name: Option<String>,
    /// Bytes every live document holds.
    pub bytes: i64,
    /// The newest live documents, newest first, capped at [`DOCUMENT_LIMIT`].
    pub documents: Vec<ExperienceDocument>,
    /// Who runs the simulation (`R-HOST-AXES`): `client` or `dedicated`, as the published document said it.
    pub host: String,
    /// The author's page visibility (`R-LISTING-SCOPE`): `public`, `unlisted` or `closed`.
    pub listing: String,
    /// The session-directory URL (`R-DIRECTORY-OWNER`), or empty when the experience publishes none.
    pub directory: String,
}

/// One experience a profile lists: what it is called, when it was first published and how much is stored.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct OwnerExperience {
    /// The public name.
    pub handle: String,
    /// First publish in unix milliseconds, when it has one.
    pub published_ms: Option<i64>,
    /// Live stored documents.
    pub documents: i64,
}

/// What a claim answered.
#[derive(Debug)]
pub enum CreateOutcome {
    /// The name is this account's from now on.
    Created {
        /// The row's id, which is what a publish ticket names.
        id: Uuid,
    },
    /// Somebody else's live experience already holds it. Final: a name is not a draft, and taking it from whoever has
    /// it is not something a retry would make true.
    Taken,
    /// The account already holds the ceiling's worth. The number is the ceiling, because "too many" without it is a
    /// sentence a creator cannot act on.
    OverLimit {
        /// The ceiling that stopped the claim.
        limit: i64,
    },
    /// The handle is not one the column would accept (length or characters). Refused before the row is attempted, so the
    /// answer says which rule rather than echoing a database error.
    Invalid,
}

/// The experiences store. The publish path owns writes to a *published* experience; claiming a name is the one write
/// that comes before any publish, and it lives here because the handle's rules do.
#[derive(Clone, Debug)]
pub struct PgExperiences {
    pool: PgPool,
}

impl PgExperiences {
    /// Bind to a pool.
    #[must_use]
    pub fn new(pool: PgPool) -> Self {
        Self { pool }
    }

    /// Claim a handle for an account.
    ///
    /// The rules are the database's own: `handle_ok` mirrors the column's `CHECK`, the live-handle index is what makes
    /// two claims of one name a conflict rather than a race, and the per-account ceiling is the storage ledger's
    /// `max_experiences`, so a creator meets one limit rather than two that disagree. A refused claim writes nothing.
    pub async fn create(&self, account_id: Uuid, handle: &str, now: i64) -> Result<CreateOutcome> {
        if !handle_ok(handle) {
            return Ok(CreateOutcome::Invalid);
        }
        let limit = crate::data::storage::Limits::for_account(false).max_experiences;
        let held: i64 = sqlx::query_scalar(
            "SELECT COUNT(*)::BIGINT FROM experience WHERE account_id = $1 AND moderation <> 'removed'",
        )
        .bind(account_id)
        .fetch_one(&self.pool)
        .await?;
        if held >= limit {
            return Ok(CreateOutcome::OverLimit { limit });
        }
        let inserted: std::result::Result<Uuid, sqlx::Error> = sqlx::query_scalar(
            "INSERT INTO experience (id, account_id, handle, created_at) VALUES ($1, $2, $3, $4) \
             RETURNING id",
        )
        .bind(Uuid::new_v4())
        .bind(account_id)
        .bind(handle)
        .bind(now)
        .fetch_one(&self.pool)
        .await;
        match inserted {
            Ok(id) => Ok(CreateOutcome::Created { id }),
            // 23505 is the partial unique index on live handles. Anything else is a database the route cannot answer for.
            Err(sqlx::Error::Database(failure)) if failure.code().as_deref() == Some("23505") => {
                Ok(CreateOutcome::Taken)
            }
            Err(error) => Err(crate::error::Error::Database(error)),
        }
    }

    /// One page of visible experiences, in handle order, starting after a cursor.
    pub async fn page(
        &self,
        after: Option<&ExperienceCursor>,
        limit: usize,
    ) -> Result<Vec<ExperienceCard>> {
        let limit = i64::from(u32::try_from(limit.clamp(1, PAGE_LIMIT)).unwrap_or(1));
        let rows = sqlx::query(
            "SELECT e.id, e.handle, e.moderation, e.published_at, \
                    a.user_number, a.handle AS owner_handle, a.display_name, \
                    COALESCE(o.bytes, 0)::BIGINT AS bytes, COALESCE(o.documents, 0)::BIGINT AS documents \
               FROM experience e \
               JOIN account a ON a.id = e.account_id \
               LEFT JOIN (SELECT experience_id, SUM(bytes)::BIGINT AS bytes, COUNT(*)::BIGINT AS documents \
                            FROM storage_object WHERE reclaim_after IS NULL \
                           GROUP BY experience_id) o ON o.experience_id = e.id \
              WHERE e.moderation = 'visible' AND ($1::TEXT IS NULL OR e.handle > $1) \
              ORDER BY e.handle \
              LIMIT $2",
        )
        .bind(after.map(ExperienceCursor::as_str))
        .bind(limit)
        .fetch_all(&self.pool)
        .await?;
        rows.into_iter()
            .map(|row| {
                Ok(ExperienceCard {
                    id: row.try_get("id")?,
                    handle: row.try_get("handle")?,
                    moderation: row.try_get("moderation")?,
                    published_ms: row.try_get("published_at")?,
                    documents: row.try_get("documents")?,
                    bytes: row.try_get("bytes")?,
                    owner_number: row.try_get("user_number")?,
                    owner_handle: row.try_get("owner_handle")?,
                    owner_name: row.try_get("display_name")?,
                })
            })
            .collect()
    }

    /// The visible experiences one account owns, in handle order. A profile shows these; a hidden or removed one is
    /// not on it, because takedown state is not something a stranger's page should carry.
    pub async fn by_owner(&self, account_id: Uuid, limit: usize) -> Result<Vec<OwnerExperience>> {
        let limit = i64::from(u32::try_from(limit.clamp(1, PAGE_LIMIT)).unwrap_or(1));
        let rows = sqlx::query(
            "SELECT e.handle, e.published_at, COALESCE(o.documents, 0)::BIGINT AS documents \
               FROM experience e \
               LEFT JOIN (SELECT experience_id, COUNT(*)::BIGINT AS documents \
                            FROM storage_object WHERE reclaim_after IS NULL \
                           GROUP BY experience_id) o ON o.experience_id = e.id \
              WHERE e.account_id = $1 AND e.moderation = 'visible' \
              ORDER BY e.handle \
              LIMIT $2",
        )
        .bind(account_id)
        .bind(limit)
        .fetch_all(&self.pool)
        .await?;
        rows.into_iter()
            .map(|row| {
                Ok(OwnerExperience {
                    handle: row.try_get("handle")?,
                    published_ms: row.try_get("published_at")?,
                    documents: row.try_get("documents")?,
                })
            })
            .collect()
    }

    /// One live experience by handle, with its newest documents. `removed` is not found.
    pub async fn find(&self, handle: &str) -> Result<Option<ExperienceDetail>> {
        let row = sqlx::query(
            // The three page facts come from the head, with the defaults reading exactly like a document that never
            // wrote the field: `LEFT JOIN` because an experience that has never published has no head at all, and a
            // page must still be a page.
            "SELECT e.id, e.account_id, e.handle, e.moderation, e.created_at, e.published_at, \
                    a.user_number, a.handle AS owner_handle, a.display_name, \
                    COALESCE(m.host, 'client') AS host, \
                    COALESCE(m.listing, 'public') AS listing, \
                    COALESCE(m.directory, '') AS directory \
               FROM experience e \
               JOIN account a ON a.id = e.account_id \
               LEFT JOIN experience_manifest m ON m.experience_id = e.id \
              WHERE e.handle = $1 AND e.moderation <> 'removed'",
        )
        .bind(handle)
        .fetch_optional(&self.pool)
        .await?;
        let Some(row) = row else {
            return Ok(None);
        };
        let id: Uuid = row.try_get("id")?;
        let bytes: i64 = sqlx::query_scalar(
            "SELECT COALESCE(SUM(bytes), 0)::BIGINT FROM storage_object \
              WHERE experience_id = $1 AND reclaim_after IS NULL",
        )
        .bind(id)
        .fetch_one(&self.pool)
        .await?;
        let rows = sqlx::query(
            "SELECT hash, bytes, committed_at FROM storage_object \
              WHERE experience_id = $1 AND reclaim_after IS NULL \
              ORDER BY committed_at DESC, hash ASC \
              LIMIT $2",
        )
        .bind(id)
        .bind(DOCUMENT_LIMIT)
        .fetch_all(&self.pool)
        .await?;
        let documents = rows
            .into_iter()
            .map(|row| {
                Ok(ExperienceDocument {
                    hash: row.try_get("hash")?,
                    bytes: row.try_get("bytes")?,
                    committed_ms: row.try_get("committed_at")?,
                })
            })
            .collect::<Result<Vec<_>>>()?;
        Ok(Some(ExperienceDetail {
            id,
            account_id: row.try_get("account_id")?,
            handle: row.try_get("handle")?,
            moderation: row.try_get("moderation")?,
            created_ms: row.try_get("created_at")?,
            published_ms: row.try_get("published_at")?,
            owner_number: row.try_get("user_number")?,
            owner_handle: row.try_get("owner_handle")?,
            owner_name: row.try_get("display_name")?,
            bytes,
            documents,
            host: row.try_get("host")?,
            listing: row.try_get("listing")?,
            directory: row.try_get("directory")?,
        }))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn f27_a_cursor_round_trips_and_refuses_a_hand_tuned_key() {
        let cursor = ExperienceCursor::new("moon-base").expect("cursor");
        let encoded = cursor.encode();
        let parsed = ExperienceCursor::parse(&encoded).expect("parse");
        assert_eq!(parsed.as_str(), "moon-base");
        // A URL-safe alphabet, so it survives a query string unchanged.
        assert!(
            encoded
                .bytes()
                .all(|byte| byte.is_ascii_alphanumeric() || byte == b'-' || byte == b'_')
        );
        assert!(ExperienceCursor::parse("").is_none());
        assert!(ExperienceCursor::parse("!!").is_none());
        assert!(ExperienceCursor::parse(&encode_base64url(b"MOON")).is_none());
        assert!(ExperienceCursor::parse(&encode_base64url(b"moon base")).is_none());
    }

    #[test]
    fn f27_a_handle_is_the_shape_the_schema_enforces() {
        for good in [
            "moon",
            "moon-base",
            "moon_base",
            "3am",
            "a".repeat(32).as_str(),
        ] {
            assert!(handle_ok(good), "{good}");
        }
        for bad in [
            "",
            "mo",
            "Moon",
            "moon base",
            "moon.base",
            "-moon",
            "_moon",
            "moon/",
            "a".repeat(33).as_str(),
        ] {
            assert!(!handle_ok(bad), "{bad:?}");
        }
    }

    #[test]
    fn f27_only_a_visible_experience_is_offered_and_only_its_owner_sees_a_hidden_one() {
        assert!(visible_to("visible", false));
        assert!(visible_to("visible", true));
        assert!(visible_to("hidden", true));
        assert!(!visible_to("hidden", false));
        assert!(!visible_to("removed", true));
        assert!(!visible_to("removed", false));
        assert!(!visible_to("unknown", true));

        assert!(playable("visible"));
        assert!(!playable("hidden"));
        assert!(!playable("removed"));
    }
}

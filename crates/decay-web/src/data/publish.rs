//! Publish tickets (A7): the start of an upload, bound to one account and one game.
//!
//! The ticket is a web-local MAC, never a platform signing key. It names the account, the game, the byte ceiling
//! and an expiry; the reservation endpoint verifies it before touching the ledger, and the stamp means a captured ticket
//! cannot be re-pointed at another game or extended. The ticket authorises the start, not the bytes: the publish
//! worker still enforces the cap and the hash while it streams.
//!
//! @requirements F-09, F-23

use serde::{Deserialize, Serialize};
use sqlx::PgPool;
use uuid::Uuid;

use crate::crypto::{LocalKey, ct_eq, decode_base64url, decode_hex, encode_base64url, hex_lower};
use crate::error::Result;

/// How long one ticket authorises a start.
pub const TICKET_TTL_SECS: i64 = 600;
/// Most slots one reservation may ask for.
pub const MAX_SLOTS: usize = 512;
/// The platform storage ceiling a reservation is checked against: 80% of the 10 GB line.
pub const PLATFORM_STORAGE_CAP: i64 = 8 * 1024 * 1_048_576;

/// What a ticket says.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Ticket {
    /// The account the upload belongs to.
    pub account: Uuid,
    /// The game it may write.
    pub game: Uuid,
    /// Total bytes this ticket starts.
    pub max_bytes: i64,
    /// Unique ticket identity.
    pub jti: Uuid,
    /// Unix seconds after which it is refused.
    pub exp: i64,
}

/// Mints and verifies publish tickets.
#[derive(Clone)]
pub struct TicketSigner {
    key: LocalKey,
}

impl TicketSigner {
    /// Bind a signer.
    #[must_use]
    pub fn new(key: LocalKey) -> Self {
        Self { key }
    }

    /// Mint a ticket for one account and game, returning the opaque value and the claims.
    #[must_use]
    pub fn mint(&self, account: Uuid, game: Uuid, max_bytes: i64, now: i64) -> (String, Ticket) {
        let ticket = Ticket {
            account,
            game,
            max_bytes,
            jti: Uuid::new_v4(),
            exp: now.saturating_add(TICKET_TTL_SECS),
        };
        let payload = serde_json::to_vec(&ticket).unwrap_or_default();
        let encoded = encode_base64url(&payload);
        let signature = hex_lower(
            &self
                .key
                .keyed_hash(&[b"publish-ticket", encoded.as_bytes()]),
        );
        (format!("v1.{encoded}.{signature}"), ticket)
    }

    /// Verify a presented ticket and its expiry.
    #[must_use]
    pub fn open(&self, value: &str, now: i64) -> Option<Ticket> {
        let mut parts = value.split('.');
        if parts.next()? != "v1" {
            return None;
        }
        let encoded = parts.next()?;
        let signature = parts.next()?;
        if parts.next().is_some() {
            return None;
        }
        let given = decode_hex::<32>(signature).ok()?;
        let expected = self
            .key
            .keyed_hash(&[b"publish-ticket", encoded.as_bytes()]);
        if !ct_eq(&given, &expected) {
            return None;
        }
        let payload = decode_base64url(encoded).ok()?;
        let ticket: Ticket = serde_json::from_slice(&payload).ok()?;
        if ticket.exp <= now {
            return None;
        }
        Some(ticket)
    }
}

impl std::fmt::Debug for TicketSigner {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str("TicketSigner(<redacted>)")
    }
}

/// One published head: the manifest a launcher fetches, the document a shard loads, where those bytes live, and the
/// creator key that signed the manifest. Hashes are 64 lowercase hex and the signature is 128 hex - Ed25519 over the
/// manifest bytes - which is the shape `game_manifest` enforces, so a value that reaches this struct was bounded by
/// the database as well as by the route.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ManifestHead {
    /// The manifest hash the chunks hang off.
    pub manifest: String,
    /// The document hash a shard loads.
    pub document: String,
    /// The head this publish replaced, as the writer named it. `None` for a first publish.
    pub previous: Option<String>,
    /// Where the bytes can be fetched, in the order the launcher should try.
    pub mirrors: Vec<String>,
    /// The creator key's fingerprint.
    pub signer: String,
    /// The creator key's signature over the manifest bytes.
    pub signature: String,
    /// Unix seconds of the publish that produced this head.
    pub published_at: i64,
    /// The `bundleVersion` the cooked manifest declares. Zero on a head published before the site read manifests.
    pub bundle_version: u32,
    /// How many objects the manifest's entry table names.
    pub objects: u32,
    /// When the head was withdrawn, if it was. A revoked head stays readable so a rollback can name it.
    pub revoked_at: Option<i64>,
}

/// The document's three page facts, read by the creator's gate and stored with the head (`R-HOST-AXES`,
/// `R-LISTING-SCOPE`, `R-DIRECTORY-OWNER`). Bounded strings rather than an enum because they cross a wire whose
/// authoritative reader is C++ (`engine/doc/publish.h`); this side checks the same three sets so a hand-written request
/// cannot store a word the page has no state for.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct HostingFacts {
    /// `client` or `dedicated`.
    pub host: String,
    /// `public`, `unlisted` or `closed`.
    pub listing: String,
    /// An `https://` URL, or empty.
    pub directory: String,
}

/// What a publish did.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum HeadOutcome {
    /// The head now names this manifest.
    Published(ManifestHead),
    /// The caller's `previous` is not the head any more, so somebody else published first. The current head travels with
    /// the answer because a rebase needs to know what it is rebasing onto - returning a bare 409 makes the client guess
    /// or re-read, and the two are one read here.
    Conflict(Option<ManifestHead>),
}

/// What a rollback did.
///
/// The names are the SQL function's own statuses, so the route can say what happened without inventing a second
/// vocabulary between the database and the browser.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum RollbackOutcome {
    /// The head now names the record that was in front of it.
    RolledBack(ManifestHead),
    /// The caller believed a head that is no longer current; the answer carries what is there now.
    Conflict(Option<ManifestHead>),
    /// The game has never published.
    NoHead,
    /// The current head replaced nothing.
    NoPrevious,
    /// The previous head's record was published before the archive existed.
    NoFacts,
}

/// The published head per game, and the compare-and-swap that writes it.
///
/// One table for the head and one append-only table for every hash the game has ever published. The second exists
/// for retention rather than for history: a head move does not release the previous bundle's objects, so a shard still
/// running the old manifest keeps its bytes, and `docs/capacity.md`'s neighbouring row is not the only place that promise
/// is kept.
#[derive(Clone)]
pub struct Manifests {
    pool: PgPool,
}

/// One `game_manifest` row, in the column order both readers select.
///
/// The head read and the compare-and-swap select the same ten columns; sharing the tuple is what stops the two from
/// drifting, which is the failure mode where a rollback writes a row the readers cannot read back.
type HeadRow = (
    String,
    String,
    Option<String>,
    Vec<String>,
    String,
    String,
    i64,
    i32,
    i32,
    Option<i64>,
);

/// The row as a head, with the two integers narrowed once.
fn head_from_row(row: HeadRow) -> ManifestHead {
    let (
        manifest,
        document,
        previous,
        mirrors,
        signer,
        signature,
        published_at,
        build,
        objects,
        revoked,
    ) = row;
    ManifestHead {
        manifest,
        document,
        previous,
        mirrors,
        signer,
        signature,
        published_at,
        bundle_version: u32::try_from(build).unwrap_or(0),
        objects: u32::try_from(objects).unwrap_or(0),
        revoked_at: revoked,
    }
}

impl Manifests {
    /// Bind the store to a pool.
    #[must_use]
    pub fn new(pool: PgPool) -> Self {
        Self { pool }
    }

    /// The current head, or `None` when the game has never been published.
    pub async fn head(&self, game: Uuid) -> Result<Option<ManifestHead>> {
        let row: Option<HeadRow> = sqlx::query_as(
            "SELECT manifest_hash, document_hash, previous_hash, mirrors, signer, signature, published_at, \
                    bundle_version, object_count, revoked_at \
             FROM game_manifest WHERE game_id = $1",
        )
        .bind(game)
        .fetch_optional(&self.pool)
        .await?;
        Ok(row.map(head_from_row))
    }

    /// Move the head back to the record it replaced, if the caller's `expected` is still the head.
    ///
    /// The move is `game_manifest_rollback` in `migrations/0029_manifest_rollback.sql`: one locked read, one pointer
    /// write, and the status the route renders. It is deliberately not implemented here as a publish - a rollback must
    /// republish the record the creator signed, not a record this store assembled from what it remembers.
    pub async fn rollback(&self, game: Uuid, expected: &str, now: i64) -> Result<RollbackOutcome> {
        let (status, _manifest): (String, Option<String>) =
            sqlx::query_as("SELECT status, manifest FROM game_manifest_rollback($1, $2, $3)")
                .bind(game)
                .bind(expected)
                .bind(now)
                .fetch_one(&self.pool)
                .await?;
        Ok(match status.as_str() {
            "rolled-back" => match self.head(game).await? {
                Some(head) => RollbackOutcome::RolledBack(head),
                None => RollbackOutcome::NoHead,
            },
            "conflict" => RollbackOutcome::Conflict(self.head(game).await?),
            "no-previous" => RollbackOutcome::NoPrevious,
            "no-facts" => RollbackOutcome::NoFacts,
            // `no-head` today, and anything a later migration adds: a status this build does not know is a refusal,
            // never a success.
            _ => RollbackOutcome::NoHead,
        })
    }

    /// Write `head` if and only if its `previous` is still the stored head.
    ///
    /// The read and the write are one transaction with the row locked, which is what makes two editors publishing at once
    /// produce one winner and one conflict instead of two silent overwrites. Republishing the same manifest is not a
    /// history entry: the head is updated (a mirror list may have changed) and `published_at` keeps the moment the hash
    /// first became the head.
    pub async fn publish(
        &self,
        game: Uuid,
        head: &ManifestHead,
        hosting: &HostingFacts,
    ) -> Result<HeadOutcome> {
        let mut transaction = self.pool.begin().await?;
        let current: Option<HeadRow> = sqlx::query_as(
            "SELECT manifest_hash, document_hash, previous_hash, mirrors, signer, signature, published_at, \
                    bundle_version, object_count, revoked_at \
             FROM game_manifest WHERE game_id = $1 FOR UPDATE",
        )
        .bind(game)
        .fetch_optional(&mut *transaction)
        .await?;

        let current_head = current.map(head_from_row);
        let stored = current_head.as_ref().map(|value| value.manifest.clone());
        if stored != head.previous {
            transaction.rollback().await?;
            return Ok(HeadOutcome::Conflict(current_head));
        }

        sqlx::query(
            "INSERT INTO game_manifest \
                 (game_id, manifest_hash, document_hash, previous_hash, mirrors, signer, signature, published_at, \
                  host, listing, directory, bundle_version, object_count) \
             VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, $12, $13) \
             ON CONFLICT (game_id) DO UPDATE SET \
                 bundle_version = EXCLUDED.bundle_version, \
                 object_count  = EXCLUDED.object_count, \
                 manifest_hash = EXCLUDED.manifest_hash, \
                 document_hash = EXCLUDED.document_hash, \
                 previous_hash = EXCLUDED.previous_hash, \
                 mirrors       = EXCLUDED.mirrors, \
                 signer        = EXCLUDED.signer, \
                 signature     = EXCLUDED.signature, \
                 host          = EXCLUDED.host, \
                 listing       = EXCLUDED.listing, \
                 directory     = EXCLUDED.directory, \
                 published_at  = CASE WHEN game_manifest.manifest_hash = EXCLUDED.manifest_hash \
                                      THEN game_manifest.published_at ELSE EXCLUDED.published_at END",
        )
        .bind(game)
        .bind(&head.manifest)
        .bind(&head.document)
        .bind(&head.previous)
        .bind(&head.mirrors)
        .bind(&head.signer)
        .bind(&head.signature)
        .bind(head.published_at)
        .bind(&hosting.host)
        .bind(&hosting.listing)
        .bind(&hosting.directory)
        .bind(i32::try_from(head.bundle_version).unwrap_or(0))
        .bind(i32::try_from(head.objects).unwrap_or(0))
        .execute(&mut *transaction)
        .await?;

        if stored.as_deref() != Some(head.manifest.as_str()) {
            sqlx::query(
                "INSERT INTO game_manifest_history \
                     (game_id, manifest_hash, document_hash, published_at) VALUES ($1, $2, $3, $4)",
            )
            .bind(game)
            .bind(&head.manifest)
            .bind(&head.document)
            .bind(head.published_at)
            .execute(&mut *transaction)
            .await?;
        }
        // **The answer is the row, not the request.** A republish keeps the moment its hash first became the head, so
        // echoing what the caller wrote would report a `published_at` the table does not hold.
        let stored: HeadRow = sqlx::query_as(
            "SELECT manifest_hash, document_hash, previous_hash, mirrors, signer, signature, published_at, \
                    bundle_version, object_count, revoked_at \
             FROM game_manifest WHERE game_id = $1",
        )
        .bind(game)
        .fetch_one(&mut *transaction)
        .await?;
        transaction.commit().await?;
        let (
            manifest,
            document,
            previous,
            mirrors,
            signer,
            signature,
            published_at,
            build,
            objects,
            revoked,
        ) = stored;
        Ok(HeadOutcome::Published(ManifestHead {
            manifest,
            document,
            previous,
            mirrors,
            signer,
            signature,
            published_at,
            bundle_version: u32::try_from(build).unwrap_or(0),
            objects: u32::try_from(objects).unwrap_or(0),
            revoked_at: revoked,
        }))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn signer() -> TicketSigner {
        TicketSigner::new(LocalKey::parse_encoded(&"A".repeat(43)).expect("key"))
    }

    #[test]
    fn f23_a_ticket_round_trips_and_expires() {
        let signer = signer();
        let account = Uuid::new_v4();
        let game = Uuid::new_v4();
        let (value, ticket) = signer.mint(account, game, 1_000, 5_000);
        assert_eq!(
            signer.open(&value, 5_001),
            Some(ticket.clone()),
            "the claims survive the round trip"
        );
        assert!(signer.open(&value, 5_000 + TICKET_TTL_SECS).is_none());
        assert_eq!(ticket.account, account);
        assert_eq!(ticket.game, game);
    }

    #[test]
    fn f23_a_tampered_ticket_is_refused_by_name() {
        let signer = signer();
        let (value, _) = signer.mint(Uuid::new_v4(), Uuid::new_v4(), 1_000, 5_000);
        let mut parts: Vec<&str> = value.split('.').collect();
        let forged = parts[1].replace('A', "B");
        parts[1] = &forged;
        assert!(signer.open(&parts.join("."), 5_001).is_none());
        assert!(signer.open("v1.not-a-ticket", 5_001).is_none());
    }
}

//! Publish start and storage reservation (A7). The ledger is charged here; no bytes move here.
//!
//! `POST /v1/publish/ticket` names an experience the caller owns, and it takes one of two credentials: a browser session
//! cookie, or the editor's device refresh token. The second exists because the only client that publishes is a native
//! editor, which has a device chain and never has a session cookie - a ticket flow the one client cannot call is a flow
//! nothing calls (`R-MANIFEST-PUBLISH`). `POST /v1/upload/reserve`
//! verifies that ticket, checks every ceiling through the same `storage_reserve` function the ledger uses, and returns
//! already-present hashes plus reservations. The streaming PUT belongs to the publish worker (D28), which is the only
//! process holding an R2 token; this endpoint deliberately cannot write an object.
//!
//! @requirements F-09, F-23

use axum::body::Bytes;
use axum::extract::{Path, State};
use axum::http::{HeaderMap, HeaderValue, StatusCode, header};
use axum::response::{IntoResponse, Response};
use serde::Deserialize;
use serde_json::json;
use uuid::Uuid;

use crate::app::AppState;
use crate::data::accounts::Accounts;
use crate::data::publish::{HeadOutcome, MAX_SLOTS, Manifests, PLATFORM_STORAGE_CAP};
use crate::data::storage::{Claim, Limits, Reservation, Storage};
use crate::error::AppError;
use crate::routes::device::current_session_checked;

const WINDOW_SECS: i64 = 30 * 86_400;

/// The body a ticket request carries.
#[derive(Debug, Deserialize)]
pub struct TicketBody {
    /// The experience handle or id being published.
    pub experience: String,
    /// The editor's device refresh token. Absent for a browser caller, which presents its session cookie instead; present
    /// for the editor, which has no cookie and cannot get one without a human typing a code into a browser.
    #[serde(default)]
    pub refresh_token: Option<String>,
}

/// One object a caller wants to reserve.
#[derive(Debug, Deserialize)]
pub struct SlotBody {
    /// Lowercase hex SHA-256 of the bytes.
    pub hash: String,
    /// Size in bytes.
    pub bytes: i64,
}

/// The reservation request.
#[derive(Debug, Deserialize)]
pub struct ReserveBody {
    /// The opaque ticket from `/v1/publish/ticket`.
    pub ticket: String,
    /// The objects.
    #[serde(default)]
    pub objects: Vec<SlotBody>,
}

/// Mint a publish ticket for an owned experience.
pub async fn ticket_endpoint(
    State(state): State<AppState>,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    let Some(signer) = state.tickets.as_ref() else {
        return AppError::Unavailable.into_response();
    };
    let Some(db) = state.db.as_ref() else {
        return AppError::Unavailable.into_response();
    };
    let Ok(parsed) = serde_json::from_slice::<TicketBody>(&body) else {
        return AppError::BadRequest.into_response();
    };
    // Two credentials, one question: whose account is this? A refresh token is the editor's, a cookie is a browser's, and
    // neither is trusted further than the pseudonym it names - the ownership read below is what decides.
    let pseudonym = match parsed
        .refresh_token
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty())
    {
        Some(token) => match state
            .device_flow
            .account_for_token(token, state.now())
            .await
        {
            Ok(Some(pseudonym)) => pseudonym,
            Ok(None) => return AppError::Unauthorized.into_response(),
            Err(error) => {
                tracing::error!(error = %error, "device chain could not be read for a publish ticket");
                return AppError::Unavailable.into_response();
            }
        },
        None => match current_session_checked(&state, &headers).await {
            Ok(Some((_token, session))) => session.subject,
            Ok(None) => return AppError::Unauthorized.into_response(),
            Err(error) => {
                tracing::error!(error = %error, "session could not be read for a publish ticket");
                return AppError::Unavailable.into_response();
            }
        },
    };
    let accounts = Accounts::new(db.pool().clone());
    let account = match accounts.find_by_pseudonym(pseudonym.as_str()).await {
        Ok(Some(account)) => account,
        Ok(None) => return AppError::Unauthorized.into_response(),
        Err(error) => {
            tracing::error!(error = %error, "account could not be read for a publish ticket");
            return AppError::Unavailable.into_response();
        }
    };
    let fingerprint = parsed.experience.trim().to_owned();
    let owned: Option<(Uuid, String)> = match sqlx::query_as(
        "SELECT id, handle FROM experience \
         WHERE account_id = $1 AND moderation <> 'removed' \
           AND (id::text = $2 OR handle = $2)",
    )
    .bind(account.id)
    .bind(&fingerprint)
    .fetch_optional(db.pool())
    .await
    {
        Ok(owned) => owned,
        Err(error) => {
            tracing::error!(error = %error, "owned experience could not be read for a publish ticket");
            return AppError::Unavailable.into_response();
        }
    };
    let Some((experience, handle)) = owned else {
        return AppError::NotFound.into_response();
    };
    let limits = Limits::for_account(false);
    let (ticket, claims) = signer.mint(account.id, experience, limits.account, state.now());
    no_store(
        (
            StatusCode::OK,
            axum::Json(json!({
                "ticket": ticket,
                "experience": handle,
                "max_bytes": claims.max_bytes,
                "expires_at": claims.exp,
            })),
        )
            .into_response(),
    )
}

/// Reserve storage for a batch of objects.
// One request's ownership, ledger and per-object refusal answer. Splitting this would move a ledger decision away from
// the evidence it reads.
#[allow(clippy::too_many_lines)]
pub async fn reserve_endpoint(
    State(state): State<AppState>,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    let (_token, session) = match current_session_checked(&state, &headers).await {
        Ok(Some(found)) => found,
        Ok(None) => return AppError::Unauthorized.into_response(),
        Err(error) => {
            tracing::error!(error = %error, "session could not be read for a reservation");
            return AppError::Unavailable.into_response();
        }
    };
    let Some(signer) = state.tickets.as_ref() else {
        return AppError::Unavailable.into_response();
    };
    let Some(db) = state.db.as_ref() else {
        return AppError::Unavailable.into_response();
    };
    let now = state.now();
    let Ok(parsed) = serde_json::from_slice::<ReserveBody>(&body) else {
        return AppError::BadRequest.into_response();
    };
    let Some(ticket) = signer.open(&parsed.ticket, now) else {
        return AppError::Unauthorized.into_response();
    };
    let accounts = Accounts::new(db.pool().clone());
    let account = match accounts.find_by_pseudonym(session.subject.as_str()).await {
        Ok(Some(account)) => account,
        Ok(None) => return AppError::Unauthorized.into_response(),
        Err(error) => {
            tracing::error!(error = %error, "account could not be read for a reservation");
            return AppError::Unavailable.into_response();
        }
    };
    // A ticket is a bearer capability, so the session must own it too. Without this check any signed-in account could
    // spend a ticket captured from another account and reserve against that creator's ledger.
    if account.id != ticket.account {
        return AppError::Forbidden.into_response();
    }
    if !objects_valid(&parsed.objects, ticket.max_bytes) {
        return AppError::BadRequest.into_response();
    }
    let handle: Option<String> = match sqlx::query_scalar(
        "SELECT handle FROM experience WHERE id = $1 AND account_id = $2 AND moderation <> 'removed'",
    )
    .bind(ticket.experience)
    .bind(ticket.account)
    .fetch_optional(db.pool())
    .await
    {
        Ok(handle) => handle,
        Err(error) => {
            tracing::error!(error = %error, "experience could not be read for a reservation");
            return AppError::Unavailable.into_response();
        }
    };
    let Some(handle) = handle else {
        return AppError::NotFound.into_response();
    };
    let storage = Storage::new(db.pool().clone());
    let limits = Limits::for_account(false);
    let window_start = now.saturating_sub(now.rem_euclid(WINDOW_SECS));
    let mut present = Vec::new();
    let mut slots = Vec::new();
    let mut refused = Vec::new();
    for object in &parsed.objects {
        let claim = Claim {
            experience: &handle,
            hash: &object.hash,
            bytes: object.bytes,
        };
        let outcome = storage
            .reserve(
                ticket.account,
                ticket.experience,
                &claim,
                &limits,
                PLATFORM_STORAGE_CAP,
                window_start,
                now,
            )
            .await;
        match outcome {
            Ok(Reservation::Present) => present.push(object.hash.clone()),
            Ok(Reservation::Reserved(reservation)) => slots.push(json!({
                "reservation": reservation,
                "hash": object.hash,
                "bytes": object.bytes,
                "key": format!(
                    "experiences/{}/{}/{}.enc",
                    ticket.account, ticket.experience, object.hash
                ),
            })),
            Ok(Reservation::Refused(reason)) => refused.push(json!({
                "hash": object.hash,
                "reason": reason.sentence(),
            })),
            Err(error) => {
                tracing::error!(error = %error, "storage reserve failed");
                return AppError::Unavailable.into_response();
            }
        }
    }
    no_store(
        (
            StatusCode::OK,
            axum::Json(json!({
                "present": present,
                "slots": slots,
                "refused": refused,
                "experience": handle,
                "expires_at": ticket.exp,
            })),
        )
            .into_response(),
    )
}

/// Most mirrors one manifest may name.
pub const MAX_MIRRORS: usize = 8;
/// Longest a single mirror URL may be.
pub const MAX_MIRROR_LEN: usize = 512;

/// The head a publish writes.
#[derive(Debug, Deserialize)]
pub struct ManifestBody {
    /// The opaque ticket from `/v1/publish/ticket`.
    pub ticket: String,
    /// The head itself.
    pub manifest: ManifestFields,
}

/// The manifest a publish writes, as the editor serialises it.
///
/// Strict on purpose: an unknown field is a client and a site that disagree about the format, and ignoring it would record
/// a head that means something else than the caller thinks - the same rule `serde(deny_unknown_fields)` applies to
/// publish tickets.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ManifestFields {
    /// The manifest hash the chunks hang off.
    pub manifest: String,
    /// The document hash a shard loads.
    pub document: String,
    /// The head this publish replaces. Absent or empty means "this is the first publish".
    #[serde(default)]
    pub previous: Option<String>,
    /// Where the bytes can be fetched.
    pub mirrors: Vec<String>,
    /// The creator key's fingerprint.
    pub signer: String,
    /// The creator key's signature over the manifest bytes.
    pub signature: String,
    /// Who runs the simulation (`R-HOST-AXES`). Absent means `client`, which is what every document that never wrote
    /// the field means, so an older editor keeps publishing exactly as it did.
    #[serde(default)]
    pub host: Option<String>,
    /// The author's page visibility (`R-LISTING-SCOPE`). Absent means `public`.
    #[serde(default)]
    pub listing: Option<String>,
    /// The session-directory URL (`R-DIRECTORY-OWNER`). Absent means the experience publishes none.
    #[serde(default)]
    pub directory: Option<String>,
}

/// Most a directory URL may be, the same cap the document reader and the catalogue file use.
pub const MAX_DIRECTORY_LEN: usize = 200;

/// The suffixes `EgressPolicy` refuses as local names. A list rather than three literals so the comparison reads as a
/// name rule rather than as a file-extension test (`clippy::case_sensitive_file_extension_comparisons` says so).
const LOCAL_NAME_SUFFIXES: [&str; 3] = [".local", ".internal", ".home.arpa"];

/// The document's three page facts, refused here rather than stored as a word the page has no state for.
///
/// The authoritative reader is C++ (`engine/doc/publish.h`), and this is not a second opinion about a document - the
/// route never sees one. It is the same three sets and the same URL grammar applied to a *request*: a hand-written
/// `POST /v1/publish/manifest` is a caller this deployment cannot assume ran the gate.
fn hosting_facts(manifest: &ManifestFields) -> Option<crate::data::publish::HostingFacts> {
    let host = manifest.host.as_deref().unwrap_or("client");
    let listing = manifest.listing.as_deref().unwrap_or("public");
    let directory = manifest.directory.as_deref().unwrap_or("");
    if !matches!(host, "client" | "dedicated") {
        return None;
    }
    if !matches!(listing, "public" | "unlisted" | "closed") {
        return None;
    }
    if !directory.is_empty() && !directory_url_ok(directory) {
        return None;
    }
    Some(crate::data::publish::HostingFacts {
        host: host.to_owned(),
        listing: listing.to_owned(),
        directory: directory.to_owned(),
    })
}

/// Whether `EgressClient` could fetch this URL: `https://`, a public name, and a path with no escaped or dot segments.
///
/// **One grammar per side of a wire that is one string.** `engine/doc/hosting.h`'s `is_directory_url` is the writer's
/// rule and the page's guarantee; this is the reader's, because the origin parses no document and must not trust a
/// request that claims the gate ran.
fn directory_url_ok(value: &str) -> bool {
    if value.len() > MAX_DIRECTORY_LEN {
        return false;
    }
    let Some(rest) = value.strip_prefix("https://") else {
        return false;
    };
    let (authority, path) = match rest.find('/') {
        Some(at) => (&rest[..at], &rest[at..]),
        None => (rest, ""),
    };
    if authority.is_empty() || authority.len() > 253 {
        return false;
    }
    let mut labels = 0;
    for label in authority.split('.') {
        if label.is_empty() || label.len() > 63 {
            return false;
        }
        if label.starts_with('-') || label.ends_with('-') {
            return false;
        }
        if !label
            .bytes()
            .all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit() || byte == b'-')
        {
            return false;
        }
        labels += 1;
    }
    // A single label is `localhost` or a name only one machine resolves; `EgressPolicy` refuses both.
    if labels < 2 {
        return false;
    }
    // An address wearing a name, and the three suffixes the policy refuses as local - the same refusals the fetch would
    // make, moved to the moment the publisher can see them.
    if authority
        .bytes()
        .all(|byte| byte.is_ascii_digit() || byte == b'.')
    {
        return false;
    }
    if authority.starts_with("0x")
        || LOCAL_NAME_SUFFIXES
            .iter()
            .any(|suffix| authority.ends_with(suffix))
    {
        return false;
    }
    if path.is_empty() {
        return true;
    }
    if !path.bytes().all(|byte| {
        byte.is_ascii_lowercase()
            || byte.is_ascii_digit()
            || matches!(byte, b'_' | b'.' | b'-' | b'/' | b'~')
    }) {
        return false;
    }
    !path.contains("//") && !path.contains("/.")
}

/// Publish one head: compare-and-swap on the previous manifest hash (R-MANIFEST-PUBLISH).
///
/// The ticket authorises writing this name and nothing else, which is the whole reason the route takes no session: an
/// editor is a device, not a browser, and a credential minted for one experience for ten minutes is the smallest thing
/// that answers "may this caller move this head". The bytes are never here - the site records hashes and mirrors, and a
/// manifest that names none is refused, because a publish nobody can fetch is a game nobody can install.
pub async fn manifest_endpoint(State(state): State<AppState>, body: Bytes) -> Response {
    let Some(signer) = state.tickets.as_ref() else {
        return AppError::Unavailable.into_response();
    };
    let Some(db) = state.db.as_ref() else {
        return AppError::Unavailable.into_response();
    };
    let Ok(parsed) = serde_json::from_slice::<ManifestBody>(&body) else {
        return AppError::BadRequest.into_response();
    };
    let now = state.now();
    let Some(ticket) = signer.open(&parsed.ticket, now) else {
        return AppError::Unauthorized.into_response();
    };
    let previous = parsed
        .manifest
        .previous
        .as_deref()
        .filter(|value| !value.is_empty())
        .map(str::to_owned);
    if !is_hash(&parsed.manifest.manifest)
        || !is_hash(&parsed.manifest.document)
        || previous.as_deref().is_some_and(|value| !is_hash(value))
        || !is_hash(&parsed.manifest.signer)
        || !is_signature(&parsed.manifest.signature)
        || !mirrors_valid(&parsed.manifest.mirrors)
    {
        return AppError::BadRequest.into_response();
    }
    let Some(hosting) = hosting_facts(&parsed.manifest) else {
        return AppError::BadRequest.into_response();
    };

    // The ticket names an experience and an account. The handle is read here rather than trusted from the body, so a
    // caller cannot decorate another creator's name with its own mirror list.
    let handle: Option<String> = match sqlx::query_scalar(
        "SELECT handle FROM experience \
         WHERE id = $1 AND account_id = $2 AND moderation <> 'removed'",
    )
    .bind(ticket.experience)
    .bind(ticket.account)
    .fetch_optional(db.pool())
    .await
    {
        Ok(handle) => handle,
        Err(error) => {
            tracing::error!(error = %error, "experience could not be read for a publish");
            return AppError::Unavailable.into_response();
        }
    };
    let Some(handle) = handle else {
        return AppError::NotFound.into_response();
    };

    let head = crate::data::publish::ManifestHead {
        manifest: parsed.manifest.manifest,
        document: parsed.manifest.document,
        previous,
        mirrors: parsed.manifest.mirrors,
        signer: parsed.manifest.signer,
        signature: parsed.manifest.signature,
        published_at: now,
    };
    match Manifests::new(db.pool().clone())
        .publish(ticket.experience, &head, &hosting)
        .await
    {
        Ok(HeadOutcome::Published(head)) => no_store(
            (
                StatusCode::OK,
                axum::Json(json!({
                    "experience": handle,
                    "manifest": head.manifest,
                    "document": head.document,
                    "previous": head.previous,
                    "mirrors": head.mirrors,
                    "signer": head.signer,
                    "host": hosting.host,
                    "listing": hosting.listing,
                    "directory": hosting.directory,
                    "published_at": head.published_at,
                })),
            )
                .into_response(),
        ),
        Ok(HeadOutcome::Conflict(current)) => no_store(
            (
                StatusCode::CONFLICT,
                axum::Json(json!({
                    "cause": "the head moved since this publish read it",
                    "head": current.map(|value| value.manifest),
                })),
            )
                .into_response(),
        ),
        Err(error) => {
            tracing::error!(error = %error, "publish head could not be written");
            AppError::Unavailable.into_response()
        }
    }
}

/// The current head for an experience: the name -> manifest hash a launcher reads.
///
/// Public because it is a listing, not a secret: a mirror list is where bytes are, and a signature is what proves where
/// they came from. Nothing here can write, and the removed-moderation test is what keeps a taken-down experience's head
/// from answering.
pub async fn head_endpoint(State(state): State<AppState>, Path(handle): Path<String>) -> Response {
    let Some(db) = state.db.as_ref() else {
        return AppError::Unavailable.into_response();
    };
    let experience: Option<Uuid> = match sqlx::query_scalar(
        "SELECT id FROM experience WHERE handle = $1 AND moderation <> 'removed'",
    )
    .bind(&handle)
    .fetch_optional(db.pool())
    .await
    {
        Ok(found) => found,
        Err(error) => {
            tracing::error!(error = %error, "experience could not be read for a manifest");
            return AppError::Unavailable.into_response();
        }
    };
    let Some(experience) = experience else {
        return AppError::NotFound.into_response();
    };
    match Manifests::new(db.pool().clone()).head(experience).await {
        Ok(Some(head)) => no_store(
            (
                StatusCode::OK,
                axum::Json(json!({
                    "experience": handle,
                    "manifest": head.manifest,
                    "document": head.document,
                    "previous": head.previous,
                    "mirrors": head.mirrors,
                    "signer": head.signer,
                    "signature": head.signature,
                    "published_at": head.published_at,
                })),
            )
                .into_response(),
        ),
        Ok(None) => no_store(
            (
                StatusCode::NOT_FOUND,
                axum::Json(json!({"cause": "this experience has no published head"})),
            )
                .into_response(),
        ),
        Err(error) => {
            tracing::error!(error = %error, "publish head could not be read");
            AppError::Unavailable.into_response()
        }
    }
}

/// Where a bundle may be fetched from. Bounded because the list is caller-authored, and a scheme check because the
/// launcher dereferences what this answer names: `file:` and `data:` are not places a launcher fetches a bundle from.
fn mirrors_valid(mirrors: &[String]) -> bool {
    !mirrors.is_empty()
        && mirrors.len() <= MAX_MIRRORS
        && mirrors.iter().all(|mirror| {
            !mirror.is_empty()
                && mirror.len() <= MAX_MIRROR_LEN
                && (mirror.starts_with("https://") || mirror.starts_with("http://"))
        })
}

fn is_signature(signature: &str) -> bool {
    signature.len() == 128
        && signature
            .bytes()
            .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
}

fn objects_valid(objects: &[SlotBody], max_bytes: i64) -> bool {
    if objects.is_empty() || objects.len() > MAX_SLOTS {
        return false;
    }
    let object_limit = Limits::for_account(false).object;
    let mut total = 0_i64;
    for object in objects {
        if !is_hash(&object.hash) || object.bytes <= 0 || object.bytes > object_limit {
            return false;
        }
        total = total.saturating_add(object.bytes);
    }
    total <= max_bytes
}

fn is_hash(hash: &str) -> bool {
    hash.len() == 64
        && hash
            .bytes()
            .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
}

fn no_store(mut response: Response) -> Response {
    response
        .headers_mut()
        .insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    response
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn f23_a_hash_is_lowercase_hex_and_the_batch_is_bounded() {
        assert!(is_hash(&"a".repeat(64)));
        assert!(!is_hash(&"A".repeat(64)));
        assert!(!is_hash(&"g".repeat(64)));
        assert!(!is_hash(&"a".repeat(63)));
    }

    #[test]
    fn f09_a_manifest_names_a_fetchable_mirror_and_a_whole_signature() {
        assert!(mirrors_valid(
            &["https://mirror.example/bundles".to_owned()]
        ));
        assert!(mirrors_valid(&["http://127.0.0.1:8080".to_owned()]));
        // A manifest nobody can fetch is a game nobody can install, and a scheme a launcher cannot dereference is the same.
        assert!(!mirrors_valid(&[]));
        assert!(!mirrors_valid(&["file:///tmp/bundle".to_owned()]));
        assert!(!mirrors_valid(&[String::new()]));
        assert!(!mirrors_valid(&[format!(
            "https://{}",
            "a".repeat(MAX_MIRROR_LEN)
        )]));
        assert!(!mirrors_valid(
            &(0..=MAX_MIRRORS)
                .map(|_| "https://mirror.example".to_owned())
                .collect::<Vec<_>>()
        ));
        assert!(is_signature(&"a".repeat(128)));
        assert!(!is_signature(&"a".repeat(127)));
        assert!(!is_signature(&"A".repeat(128)));
    }

    fn facts(host: Option<&str>, listing: Option<&str>, directory: Option<&str>) -> ManifestFields {
        ManifestFields {
            manifest: String::new(),
            document: String::new(),
            previous: None,
            mirrors: Vec::new(),
            signer: String::new(),
            signature: String::new(),
            host: host.map(str::to_owned),
            listing: listing.map(str::to_owned),
            directory: directory.map(str::to_owned),
        }
    }

    /// `R-DIRECTORY-OWNER`: the page's one fetcher gets one grammar, and this is the reader's half of it.
    #[test]
    fn a_directory_url_is_one_grammar() {
        assert!(directory_url_ok("https://directory.example/v1/directory"));
        assert!(directory_url_ok("https://d8.ie"));
        assert!(directory_url_ok("https://shards.example.com/d-.x/v1"));
        for bad in [
            "",
            "http://directory.example/v1/directory",
            "ftp://directory.example/v1/directory",
            // A name only one machine resolves, and an address: `EgressPolicy` refuses both.
            "https://localhost/directory",
            "https://10.0.0.1/directory",
            // Credentials, a non-default port, an escaped path, a dot segment and a doubled slash.
            "https://user@directory.example/directory",
            "https://directory.example:8443/directory",
            "https://directory.example/a%20b",
            "https://directory.example/a/../b",
            "https://directory.example/a//b",
            "https://Directory.example/directory",
        ] {
            assert!(
                !directory_url_ok(bad),
                "{bad} is not a URL the page can ask"
            );
        }
    }

    /// The three sets the page has a state for, refused by name and defaulted to what an older editor sent.
    #[test]
    fn the_page_facts_default_and_refuse() {
        let absent = hosting_facts(&facts(None, None, None)).expect("defaults");
        assert_eq!(absent.host, "client");
        assert_eq!(absent.listing, "public");
        assert_eq!(absent.directory, "");

        let dedicated =
            hosting_facts(&facts(Some("dedicated"), Some("unlisted"), None)).expect("stated");
        assert_eq!(dedicated.host, "dedicated");
        assert_eq!(dedicated.listing, "unlisted");

        assert!(hosting_facts(&facts(Some("lan"), None, None)).is_none());
        assert!(hosting_facts(&facts(None, Some("private"), None)).is_none());
        assert!(hosting_facts(&facts(None, None, Some("http://d8.ie/d"))).is_none());
    }
}

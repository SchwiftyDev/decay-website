//! Publish start and storage reservation (A7). The ledger is charged here; no bytes move here.
//!
//! `POST /v1/publish/ticket` names a game the caller owns, and it takes one of two credentials: a browser session
//! cookie, or the editor's device refresh token. The second exists because the only client that publishes is a native
//! editor, which has a device chain and never has a session cookie - a ticket flow the one client cannot call is a flow
//! nothing calls (`R-MANIFEST-PUBLISH`). `POST /v1/upload/reserve`
//! verifies that ticket, checks every ceiling through the same `storage_reserve` function the ledger uses, and returns
//! already-present hashes plus reservations. The streaming PUT belongs to the publish worker (D28), which is the only
//! process holding an R2 token; this endpoint deliberately cannot write an object.
//!
//! @requirements F-09, F-23

use axum::body::{Bytes, to_bytes};
use axum::extract::{Form, Path, State};
use axum::http::{HeaderMap, HeaderValue, StatusCode, header};
use axum::response::{IntoResponse, Redirect, Response};
use serde::Deserialize;
use serde_json::json;
use uuid::Uuid;

use crate::app::AppState;
use crate::data::accounts::Accounts;
use crate::data::analytics::AnalyticsStore;
use crate::data::publish::{
    HeadOutcome, MAX_SLOTS, Manifests, PLATFORM_STORAGE_CAP, RollbackOutcome,
};
use crate::data::storage::{Claim, CommitOutcome, Limits, Reservation, Storage};
use crate::error::AppError;
use crate::routes::device::current_session_checked;

const WINDOW_SECS: i64 = 30 * 86_400;

/// The body a ticket request carries.
#[derive(Debug, Deserialize)]
pub struct TicketBody {
    /// The game handle or id being published.
    pub game: String,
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

/// Mint a publish ticket for an owned game.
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
    let fingerprint = parsed.game.trim().to_owned();
    let owned: Option<(Uuid, String)> = match sqlx::query_as(
        "SELECT id, handle FROM game \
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
            tracing::error!(error = %error, "owned game could not be read for a publish ticket");
            return AppError::Unavailable.into_response();
        }
    };
    let Some((game, handle)) = owned else {
        return AppError::NotFound.into_response();
    };
    let limits = Limits::for_account(false);
    let (ticket, claims) = signer.mint(account.id, game, limits.account, state.now());
    no_store(
        (
            StatusCode::OK,
            axum::Json(json!({
                "ticket": ticket,
                "game": handle,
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
        "SELECT handle FROM game WHERE id = $1 AND account_id = $2 AND moderation <> 'removed'",
    )
    .bind(ticket.game)
    .bind(ticket.account)
    .fetch_optional(db.pool())
    .await
    {
        Ok(handle) => handle,
        Err(error) => {
            tracing::error!(error = %error, "game could not be read for a reservation");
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
            game: &handle,
            hash: &object.hash,
            bytes: object.bytes,
        };
        let outcome = storage
            .reserve(
                ticket.account,
                ticket.game,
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
                    "games/{}/{}/{}.enc",
                    ticket.account, ticket.game, object.hash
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
                "game": handle,
                "expires_at": ticket.exp,
            })),
        )
            .into_response(),
    )
}

/// One reservation row: account, game, hash, bytes, and the two endings.
type ReservationRow = (Uuid, Uuid, String, i64, Option<i64>, Option<i64>);

/// The header that carries the ticket an upload spends.
pub const TICKET_HEADER: &str = "x-decay-ticket";
/// The header that names the reservation an upload fills.
pub const RESERVATION_HEADER: &str = "x-decay-reservation";

fn header_text<'a>(headers: &'a HeaderMap, name: &str) -> Option<&'a str> {
    headers.get(name)?.to_str().ok()
}

fn refusal(status: StatusCode, error: &str, sentence: impl Into<String>) -> Response {
    let sentence = sentence.into();
    let mut response = (
        status,
        axum::Json(json!({ "error": error, "sentence": sentence })),
    )
        .into_response();
    response
        .headers_mut()
        .insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    response
}

/// One reserved object, streamed through the origin to the worker that holds the token.
///
/// Four proofs in order, and each one refuses before the next is attempted:
///
/// 1. the ticket names an account and a game (`signer.open`);
/// 2. the reservation is live, belongs to that account and game, and names this hash and size;
/// 3. the declared length is the reserved length, checked before a byte of the body is read;
/// 4. the worker stores the bytes under the name they hash to.
///
/// Only then is the reservation committed, which is what charges the ledger. A refused upload releases its claim, so a
/// corrupt body costs zero bytes rather than holding the ceiling until the window resets.
// A handler whose whole job is a sequence of refusals reads better as the sequence than as an extraction per step.
#[allow(clippy::too_many_lines)]
pub async fn upload_endpoint(
    State(state): State<AppState>,
    Path(hash): Path<String>,
    headers: HeaderMap,
    request: axum::extract::Request,
) -> Response {
    let Some(signer) = state.tickets.as_ref() else {
        return AppError::Unavailable.into_response();
    };
    let Some(db) = state.db.as_ref() else {
        return AppError::Unavailable.into_response();
    };
    let Some(worker) = state.publish_worker.as_ref() else {
        return refusal(
            StatusCode::SERVICE_UNAVAILABLE,
            "no-worker",
            "this deployment moves no bytes: the publish worker is not configured".to_owned(),
        );
    };
    if !is_hash(&hash) {
        return refusal(
            StatusCode::BAD_REQUEST,
            "bad-hash",
            format!("{hash} is not a lowercase SHA-256"),
        );
    }
    let Some(ticket) =
        header_text(&headers, TICKET_HEADER).and_then(|value| signer.open(value, state.now()))
    else {
        return AppError::Unauthorized.into_response();
    };
    let Some(reservation_id) = header_text(&headers, RESERVATION_HEADER)
        .and_then(|value| Uuid::parse_str(value.trim()).ok())
    else {
        return refusal(
            StatusCode::BAD_REQUEST,
            "no-reservation",
            format!("a {RESERVATION_HEADER} header naming a reservation is required"),
        );
    };
    let row: Option<ReservationRow> = match sqlx::query_as(
        "SELECT account_id, game_id, hash, bytes, committed_at, released_at \
         FROM storage_reservation WHERE id = $1",
    )
    .bind(reservation_id)
    .fetch_optional(db.pool())
    .await
    {
        Ok(row) => row,
        Err(error) => {
            tracing::error!(error = %error, "reservation could not be read for an upload");
            return AppError::Unavailable.into_response();
        }
    };
    let Some((account, game, claim_hash, claim_bytes, committed_at, released_at)) = row else {
        return refusal(
            StatusCode::NOT_FOUND,
            "no-reservation",
            format!("no reservation {reservation_id}"),
        );
    };
    // The ticket and the reservation are two witnesses to the same ownership; a reservation that belongs to another
    // account or another game is a key that does not fit this lock rather than a body to refuse on its merits.
    if account != ticket.account || game != ticket.game {
        return AppError::Forbidden.into_response();
    }
    if claim_hash != hash {
        return refusal(
            StatusCode::CONFLICT,
            "reservation-hash",
            format!("the reservation is for {claim_hash}, not {hash}"),
        );
    }
    if committed_at.is_some() {
        return refusal(
            StatusCode::CONFLICT,
            "already-committed",
            format!("reservation {reservation_id} was already committed"),
        );
    }
    if released_at.is_some() {
        return refusal(
            StatusCode::CONFLICT,
            "released",
            format!("reservation {reservation_id} was released"),
        );
    }
    let Ok(reserved) = u64::try_from(claim_bytes) else {
        return refusal(
            StatusCode::INTERNAL_SERVER_ERROR,
            "reservation-bytes",
            format!("reservation {reservation_id} claims {claim_bytes} bytes"),
        );
    };
    // Before a byte is read: an honest client says how much it is sending, and a body that says more than the claim is
    // refused without being buffered at all.
    if let Some(declared) = header_text(&headers, header::CONTENT_LENGTH.as_str())
        .and_then(|value| value.parse::<u64>().ok())
    {
        if declared > reserved {
            // Nothing will fill this claim, so it goes back to the ceiling now rather than at the window's end.
            release(&state, reservation_id).await;
            return refusal(
                StatusCode::PAYLOAD_TOO_LARGE,
                "too-large",
                format!("max-bytes={reserved} for {hash}, got {declared}"),
            );
        }
        if declared != reserved {
            release(&state, reservation_id).await;
            return refusal(
                StatusCode::BAD_REQUEST,
                "size-mismatch",
                format!(
                    "the reservation is for {reserved} bytes and the request declares {declared}"
                ),
            );
        }
    }
    let limit = usize::try_from(reserved)
        .unwrap_or(usize::MAX)
        .saturating_add(1);
    let body = match to_bytes(request.into_body(), limit).await {
        Ok(body) => body,
        Err(error) => {
            release(&state, reservation_id).await;
            return refusal(
                StatusCode::PAYLOAD_TOO_LARGE,
                "too-large",
                format!("max-bytes={reserved} for {hash}: {error}"),
            );
        }
    };
    let arrived = u64::try_from(body.len()).unwrap_or(u64::MAX);
    if arrived != reserved {
        release(&state, reservation_id).await;
        return refusal(
            StatusCode::BAD_REQUEST,
            "size-mismatch",
            format!("the reservation is for {reserved} bytes and {arrived} arrived"),
        );
    }
    match worker.put(&hash, &body, "application/octet-stream").await {
        Ok(stored) => {
            let storage = Storage::new(db.pool().clone());
            match storage.commit(reservation_id, state.now()).await {
                Ok(CommitOutcome::Committed | CommitOutcome::AlreadyCommitted) => no_store(
                    (
                        StatusCode::OK,
                        axum::Json(json!({
                            "hash": hash,
                            "bytes": arrived,
                            "stored": stores(stored),
                            "reservation": reservation_id,
                        })),
                    )
                        .into_response(),
                ),
                Ok(outcome) => {
                    let sentence =
                        format!("the object is stored and the ledger answered {outcome:?}");
                    tracing::error!(%sentence, %reservation_id, "an uploaded object could not be charged");
                    refusal(StatusCode::CONFLICT, "ledger", sentence)
                }
                Err(error) => {
                    tracing::error!(error = %error, "reservation could not be committed");
                    AppError::Unavailable.into_response()
                }
            }
        }
        Err(error) => {
            release(&state, reservation_id).await;
            worker_refusal(&error)
        }
    }
}

fn stores(stored: crate::data::publish_worker::Stored) -> bool {
    stored == crate::data::publish_worker::Stored::New
}

/// Give a claim back after a refused upload, and never let that failure replace the refusal a person needs to read.
async fn release(state: &AppState, reservation: Uuid) {
    let Some(db) = state.db.as_ref() else {
        return;
    };
    if let Err(error) = Storage::new(db.pool().clone())
        .release(reservation, state.now())
        .await
    {
        tracing::error!(error = %error, %reservation, "a refused upload could not release its reservation");
    }
}

/// The status a worker refusal becomes, with the worker's own sentence kept rather than replaced.
fn worker_refusal(error: &crate::data::publish_worker::WorkerError) -> Response {
    use crate::data::publish_worker::WorkerError;
    match error {
        WorkerError::HashMismatch(sentence) => refusal(
            StatusCode::UNPROCESSABLE_ENTITY,
            "hash-mismatch",
            sentence.clone(),
        ),
        WorkerError::TooLarge(sentence) => {
            refusal(StatusCode::PAYLOAD_TOO_LARGE, "too-large", sentence.clone())
        }
        WorkerError::Refused { status, sentence } => refusal(
            StatusCode::BAD_GATEWAY,
            "store",
            format!("the worker answered {status}: {sentence}"),
        ),
        WorkerError::Unreachable(detail) => refusal(
            StatusCode::SERVICE_UNAVAILABLE,
            "no-worker",
            format!("the publish worker is unreachable: {detail}"),
        ),
    }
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
    /// The session-directory URL (`R-DIRECTORY-OWNER`). Absent means the game publishes none.
    #[serde(default)]
    pub directory: Option<String>,
}

/// Most a directory URL may be, the same cap the document reader and the market file use.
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
/// editor is a device, not a browser, and a credential minted for one game for ten minutes is the smallest thing
/// that answers "may this caller move this head". The bytes are never here - the site records hashes and mirrors, and a
/// manifest that names none is refused, because a publish nobody can fetch is a game nobody can install.
// One route's ownership, shape, presence and compare-and-swap read as one story; the split would move the presence
// evidence away from the write it authorises.
#[allow(clippy::too_many_lines)]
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

    // The ticket names a game and an account. The handle is read here rather than trusted from the body, so a
    // caller cannot decorate another creator's name with its own mirror list.
    let handle: Option<String> = match sqlx::query_scalar(
        "SELECT handle FROM game \
         WHERE id = $1 AND account_id = $2 AND moderation <> 'removed'",
    )
    .bind(ticket.game)
    .bind(ticket.account)
    .fetch_optional(db.pool())
    .await
    {
        Ok(handle) => handle,
        Err(error) => {
            tracing::error!(error = %error, "game could not be read for a publish");
            return AppError::Unavailable.into_response();
        }
    };
    let Some(handle) = handle else {
        return AppError::NotFound.into_response();
    };

    // A head may not name objects that are not there. The manifest object itself is read back through the worker, its
    // entry table is walked, and every entry must be both stored for this game and present under its hash. This is the
    // difference between "the client said so" and "the bytes can be installed".
    let facts = match check_head_objects(&state, db, ticket.game, &parsed.manifest).await {
        Ok(facts) => facts,
        Err(response) => return response,
    };

    let head = crate::data::publish::ManifestHead {
        manifest: parsed.manifest.manifest,
        document: parsed.manifest.document,
        previous,
        mirrors: parsed.manifest.mirrors,
        signer: parsed.manifest.signer,
        signature: parsed.manifest.signature,
        published_at: now,
        bundle_version: facts.bundle_version,
        objects: facts.objects,
        revoked_at: None,
    };
    match Manifests::new(db.pool().clone())
        .publish(ticket.game, &head, &hosting)
        .await
    {
        Ok(HeadOutcome::Published(head)) => {
            // The game page names this head, so the rendered page is stale the moment the row moved. The site publisher
            // re-renders on this wake instead of waiting for its minute, which is what makes a publish visible inside
            // D25's sixty seconds rather than two of them.
            state.site_refresh.notify_waiters();
            no_store(
                (
                    StatusCode::OK,
                    axum::Json(json!({
                        "game": handle,
                        "manifest": head.manifest,
                        "document": head.document,
                        "previous": head.previous,
                        "mirrors": head.mirrors,
                        "signer": head.signer,
                        "build": head.bundle_version,
                        "objects": head.objects,
                        "revoked": false,
                        "host": hosting.host,
                        "listing": hosting.listing,
                        "directory": hosting.directory,
                        "published_at": head.published_at,
                    })),
                )
                    .into_response(),
            )
        }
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

/// Check that every object a manifest names can actually be installed, returning how many there are.
///
/// The site holds no manifest bytes of its own; it holds the hash the publisher uploaded. Reading that object back is
/// what makes the check possible: the entry table is inside the signed bytes, so an entry the publisher names is an
/// entry they signed. Each entry then has to pass two tests - a committed `storage_object` row for this game (the
/// ledger says the bytes were paid for) and a `HEAD` at the worker (R2 says they are there).
///
/// A deployment with no worker configured answers zero, which is the old behaviour: the site recorded hashes and the
/// launcher was the only proof. That is a deployment that moves no bytes, and pretending to verify there would be a
/// lie in the answer rather than a check.
async fn check_head_objects(
    state: &AppState,
    db: &crate::data::Db,
    game: Uuid,
    manifest: &ManifestFields,
) -> std::result::Result<HeadCheck, Response> {
    let Some(worker) = state.publish_worker.as_ref() else {
        return Ok(HeadCheck::default());
    };
    let bytes = match worker.get(&manifest.manifest).await {
        Ok(Some(bytes)) => bytes,
        Ok(None) => {
            return Err(refusal(
                StatusCode::UNPROCESSABLE_ENTITY,
                "missing-object",
                format!("missing-object {}", manifest.manifest),
            ));
        }
        Err(error) => return Err(worker_refusal(&error)),
    };
    let parsed = match crate::data::manifest::read(&bytes) {
        Ok(parsed) => parsed,
        Err(detail) => {
            return Err(refusal(
                StatusCode::UNPROCESSABLE_ENTITY,
                "malformed-manifest",
                detail,
            ));
        }
    };
    // With an anchor configured, the site can only accept what a launcher could: an unsigned bundle is refused here
    // rather than becoming a head that every release client would refuse at install time.
    if state.settings.security.release_anchor.is_some() && parsed.signature_offset == 0 {
        return Err(refusal(
            StatusCode::UNPROCESSABLE_ENTITY,
            "unsigned-bundle",
            "the manifest is unsigned and this deployment accepts only signed bundles".to_owned(),
        ));
    }
    // **The signature before the table.** An entry list is only worth checking against R2 once the key that signed it has
    // been believed: otherwise a manifest whose bytes were edited in flight is answered with "missing object", which
    // names the edit as a storage problem and teaches a publisher to re-upload rather than to look at their signature.
    // The check runs when this site is the thing that can check it: the anchor is the release key, and a bundle whose
    // signer is a creator key is one only a launcher holding that key can judge.
    if let Some(anchor) = state.settings.security.release_anchor.as_deref() {
        let anchor = anchor.trim();
        if manifest.signer.eq_ignore_ascii_case(anchor)
            && let Err(detail) = crate::data::manifest::verify(&bytes, &parsed, anchor)
        {
            return Err(refusal(
                StatusCode::UNPROCESSABLE_ENTITY,
                "signature-refused",
                detail,
            ));
        }
    }
    for entry in &parsed.entries {
        let stored: Option<i64> = match sqlx::query_scalar(
            "SELECT bytes FROM storage_object WHERE game_id = $1 AND hash = $2",
        )
        .bind(game)
        .bind(&entry.hash)
        .fetch_optional(db.pool())
        .await
        {
            Ok(stored) => stored,
            Err(error) => {
                tracing::error!(error = %error, "a manifest entry could not be read from the ledger");
                return Err(AppError::Unavailable.into_response());
            }
        };
        if stored.is_none() {
            return Err(refusal(
                StatusCode::UNPROCESSABLE_ENTITY,
                "missing-object",
                format!("missing-object {} ({})", entry.hash, entry.path),
            ));
        }
        match worker.head(&entry.hash).await {
            Ok(Some(_)) => {}
            Ok(None) => {
                return Err(refusal(
                    StatusCode::UNPROCESSABLE_ENTITY,
                    "missing-object",
                    format!("missing-object {} ({})", entry.hash, entry.path),
                ));
            }
            Err(error) => return Err(worker_refusal(&error)),
        }
    }
    Ok(HeadCheck {
        bundle_version: parsed.bundle_version,
        objects: u32::try_from(parsed.entries.len()).unwrap_or(0),
    })
}

/// What the site learned from the manifest object it read back before moving the head.
#[derive(Clone, Copy, Debug, Default)]
struct HeadCheck {
    /// The cooked manifest's `bundleVersion`.
    bundle_version: u32,
    /// How many objects its entry table names.
    objects: u32,
}

/// Which keyspace a head read is addressing.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum HeadKey {
    /// `game_number`: what a launcher that stored a number asks for.
    Number,
    /// The UUID `POST /v1/publish/ticket` names, which is what a publisher compares against.
    Id,
    /// The handle: a link, a page, or an install older than the number.
    Handle,
}

/// **The publisher's own read is by id.** The ticket names the game by UUID, so the head it compares against has to be
/// addressable the same way; otherwise the compare-and-swap a publisher performs reads nothing, sends `previous: null`,
/// and is refused as `409 the head moved since this publish read it` on every republish of an existing game. Handles and
/// numbers keep resolving for launchers and for links written before games were numbered; handles are never all digits
/// and never `Uuid`-parseable, so the three keyspaces cannot collide.
fn head_key(handle: &str) -> HeadKey {
    let trimmed = handle.trim();
    if !trimmed.is_empty() && trimmed.bytes().all(|byte| byte.is_ascii_digit()) {
        HeadKey::Number
    } else if Uuid::parse_str(trimmed).is_ok() {
        HeadKey::Id
    } else {
        HeadKey::Handle
    }
}

/// The current head for a game: the name -> manifest hash a launcher reads.
///
/// Public because it is a listing, not a secret: a mirror list is where bytes are, and a signature is what proves where
/// they came from. Nothing here can write, and the removed-moderation test is what keeps a taken-down game's head
/// from answering.
///
/// **A number is an id.** A launcher that stored a game's number before it was renamed asks for that number, and it has
/// to keep resolving - that is what a rename promises (I7). The number is the product's own stable id (`game_number`),
/// handles never consist of digits alone, so the two keyspaces cannot collide.
pub async fn head_endpoint(State(state): State<AppState>, Path(handle): Path<String>) -> Response {
    let Some(db) = state.db.as_ref() else {
        return AppError::Unavailable.into_response();
    };
    let sql = match head_key(&handle) {
        HeadKey::Number => {
            "SELECT id, game_number, handle FROM game WHERE game_number = $1::bigint AND moderation <> 'removed'"
        }
        HeadKey::Id => {
            "SELECT id, game_number, handle FROM game WHERE id = $1::uuid AND moderation <> 'removed'"
        }
        HeadKey::Handle => {
            "SELECT id, game_number, handle FROM game WHERE handle = $1 AND moderation <> 'removed'"
        }
    };
    let game: Option<(Uuid, i64, String)> = match sqlx::query_as(sql)
        .bind(&handle)
        .fetch_optional(db.pool())
        .await
    {
        Ok(found) => found,
        Err(error) => {
            tracing::error!(error = %error, "game could not be read for a manifest");
            return AppError::Unavailable.into_response();
        }
    };
    let Some((game, number, name)) = game else {
        return AppError::NotFound.into_response();
    };
    let handle = name;
    match Manifests::new(db.pool().clone()).head(game).await {
        Ok(Some(head)) => {
            // Public and short-lived: installing is not an account action, and sixty seconds is the window D25 promises
            // between a publish and a page that names it. A revoked head still answers - a rollback needs to name it -
            // and the flag is what an installer refuses on.
            let mut response = (
                StatusCode::OK,
                axum::Json(json!({
                    "game": handle,
                    "number": number,
                    "manifest": head.manifest,
                    "document": head.document,
                    "previous": head.previous,
                    "mirrors": head.mirrors,
                    "signer": head.signer,
                    "signature": head.signature,
                    "build": head.bundle_version,
                    "objects": head.objects,
                    "revoked": head.revoked_at.is_some(),
                    "published_at": head.published_at,
                })),
            )
                .into_response();
            response.headers_mut().insert(
                header::CACHE_CONTROL,
                HeaderValue::from_static("public, max-age=60"),
            );
            response
        }
        Ok(None) => no_store(
            (
                StatusCode::NOT_FOUND,
                axum::Json(json!({"cause": "this game has no published head"})),
            )
                .into_response(),
        ),
        Err(error) => {
            tracing::error!(error = %error, "publish head could not be read");
            AppError::Unavailable.into_response()
        }
    }
}

/// The body a rollback carries: the CSRF token the dashboard rendered, and the head the tab believed was current.
#[derive(Debug, Deserialize)]
pub struct RollbackBody {
    /// The form's token, minted with the session.
    pub csrf_token: String,
    /// The manifest hash the page showed. A tab that has been open across somebody else's publish names a stale head and
    /// is refused with a `conflict`, which is the same answer the publish path gives.
    pub expected: String,
}

/// Put the owner's game back on the record its current head replaced (I7).
///
/// A creator's undo is a pointer write: every object of the old head is still in the store, so nothing is uploaded and
/// nothing is re-signed. The store's compare-and-swap is what keeps a stale tab from overwriting a newer publish, and the
/// session plus the ownership test are what keep a stranger from moving somebody else's name.
pub async fn rollback_endpoint(
    State(state): State<AppState>,
    Path(handle): Path<String>,
    headers: HeaderMap,
    Form(body): Form<RollbackBody>,
) -> Response {
    let (token, session) = match current_session_checked(&state, &headers).await {
        Ok(Some(found)) => found,
        Ok(None) => return Redirect::to("/login").into_response(),
        Err(error) => {
            tracing::error!(error = %error, "session could not be read for a rollback");
            return AppError::Unavailable.into_response();
        }
    };
    let now = state.now();
    if !state
        .csrf
        .verify(&body.csrf_token, token.hash().as_bytes(), now)
    {
        return AppError::Forbidden.into_response();
    }
    let Some(db) = state.db.as_ref() else {
        return AppError::Unavailable.into_response();
    };
    let accounts = Accounts::new(db.pool().clone());
    let account = match accounts.find_by_pseudonym(session.subject.as_str()).await {
        Ok(Some(account)) => account,
        Ok(None) => return AppError::NotFound.into_response(),
        Err(error) => {
            tracing::error!(error = %error, "account could not be read for a rollback");
            return AppError::Unavailable.into_response();
        }
    };
    // Resolved through the same reader the dashboard uses, and a stranger gets the 404 a missing handle gets, so this
    // path is not an existence oracle for other creators' games.
    let analytics = crate::data::analytics::PgAnalytics::new(db.pool().clone());
    let game = match analytics.game_for_handle(&handle).await {
        Ok(Some(game)) => game,
        Ok(None) => return AppError::NotFound.into_response(),
        Err(error) => {
            tracing::error!(error = %error, "game could not be read for a rollback");
            return AppError::Unavailable.into_response();
        }
    };
    if game.account_id != account.id {
        return AppError::NotFound.into_response();
    }
    match Manifests::new(db.pool().clone())
        .rollback(game.id.into_inner(), &body.expected, now)
        .await
    {
        Ok(RollbackOutcome::RolledBack(head)) => {
            record_rollback(
                &state,
                session.subject.as_str(),
                game.id,
                &body.expected,
                &head.manifest,
                now,
            )
            .await;
            // The game page names the head, so the rendered page is stale: re-render now, not at the next tick.
            state.site_refresh.notify_waiters();
            let mut response =
                Redirect::to(&format!("/creators/{handle}/analytics")).into_response();
            response.headers_mut().insert(
                header::HeaderName::from_static("x-decay-rollback"),
                HeaderValue::from_str(&head.manifest)
                    .unwrap_or(HeaderValue::from_static("rolled-back")),
            );
            response
        }
        Ok(RollbackOutcome::Conflict(current)) => (
            StatusCode::CONFLICT,
            axum::Json(json!({
                "status": "conflict",
                "cause": "the head moved since this page was rendered; reload before rolling back",
                "head": current.map(|head| head.manifest),
            })),
        )
            .into_response(),
        Ok(RollbackOutcome::NoPrevious) => (
            StatusCode::CONFLICT,
            axum::Json(json!({
                "status": "no-previous",
                "cause": "this build replaced nothing, so there is nothing to go back to",
            })),
        )
            .into_response(),
        Ok(RollbackOutcome::NoFacts) => (
            StatusCode::CONFLICT,
            axum::Json(json!({
                "status": "no-facts",
                "cause": "the previous build's record is not archived, so it cannot be republished",
            })),
        )
            .into_response(),
        Ok(RollbackOutcome::NoHead) => (
            StatusCode::NOT_FOUND,
            axum::Json(json!({"cause": "this game has no published head"})),
        )
            .into_response(),
        Err(error) => {
            tracing::error!(error = %error, "publish head could not be rolled back");
            AppError::Unavailable.into_response()
        }
    }
}

/// Append the one audit entry a rollback owes.
///
/// A rollback changes what players install, so it is audited like every other destructive action. The move has already
/// happened by the time this runs, so a store that cannot write the entry is logged rather than turned into a 503 that
/// would say the head had not moved.
async fn record_rollback(
    state: &AppState,
    actor: &str,
    game: crate::ids::GameId,
    from: &str,
    to: &str,
    now: i64,
) {
    let entry = crate::telemetry::audit::AuditInput::new(
        actor,
        "game.rollback",
        game.into_inner().to_string(),
        json!({"from": from, "to": to}),
    );
    match entry {
        Ok(input) => {
            if let Err(error) = state.audit.append(input, now).await {
                tracing::error!(error = %error, "a creator rollback was not audited");
            }
        }
        Err(error) => tracing::error!(error = %error, "the rollback audit entry was refused"),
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
        // Zero is a length: an empty file has a hash, and a cooked bundle names several empty blob tables. A negative
        // length is the only impossible one.
        if !is_hash(&object.hash) || object.bytes < 0 || object.bytes > object_limit {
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
    fn f23_a_head_reads_a_number_a_handle_and_the_ticket_s_own_id() {
        // The three ways the same game is addressed. The id branch is the publisher's own read: without it a republish
        // of an existing game sends no `previous` and is refused as a conflict it cannot resolve.
        assert_eq!(head_key("1"), HeadKey::Number);
        assert_eq!(head_key("natural-disaster-survival"), HeadKey::Handle);
        assert_eq!(
            head_key("77ad60a3-7843-597c-9ade-571d0e2ee591"),
            HeadKey::Id
        );
        // An id arrives from a JSON body read into a path, so padding is not a different game.
        assert_eq!(
            head_key("  77ad60a3-7843-597c-9ade-571d0e2ee591 "),
            HeadKey::Id
        );
        // A handle that looks like a number's neighbour stays a handle, and an empty path is not an id.
        assert_eq!(head_key("1a"), HeadKey::Handle);
        assert_eq!(head_key(""), HeadKey::Handle);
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

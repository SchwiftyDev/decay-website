//! `/catalog` (D10): the browsable catalog and one asset's page.
//!
//! The list is the read `/v1/catalog` already makes, rendered as a page: the same visibility rule, the same
//! `(slug, id)` cursor, and the same in-memory fallback when no database is configured. An asset's page resolves
//! by id rather than by slug, because an owner may rename a slug and a link should not stop working.
//!
//! @requirements F-25

use std::collections::HashMap;

use axum::extract::{Form, Path, Query, State};
use axum::http::{HeaderMap, HeaderValue, StatusCode, header};
use axum::response::{Html, IntoResponse, Redirect, Response};
use serde::Deserialize;
use uuid::Uuid;

use crate::app::AppState;
use crate::cli::first_party_garments;
use crate::data::accounts::{AccountRow, Accounts};
use crate::data::avatar::{AssetPin, Look, Piece, SaveOutcome};
use crate::data::catalog::{
    Asset, CatalogCursor, CatalogPage, CatalogQuery, PAGE_LIMIT, PgCatalog,
};
use crate::data::favourites::Favourites;
use crate::error::AppError;
use crate::render::civil_date;
use crate::routes::catalog::viewer_account;
use crate::routes::device::{current_session_checked, locale};
use crate::templates::{
    AssetDependencyRow, AssetKindContractView, AssetVersionRow, AssetView, AssetWear, AvatarStage,
    CatalogCard, CatalogOwner, CatalogPageView, FavouriteAction, asset_page, avatar_stage_for,
    catalog_page,
};

/// The query string `/catalog` accepts.
#[derive(Debug, Deserialize)]
pub struct BrowseParams {
    /// Show only one kind registry entry.
    kind: Option<String>,
    /// Where the previous page stopped.
    cursor: Option<String>,
    /// `recent` puts the newest first and needs no cursor, because that order has no stable page boundary.
    sort: Option<String>,
    /// A case-insensitive substring of a title or slug.
    q: Option<String>,
}

/// `GET /catalog`: every visible asset, one page at a time.
pub async fn catalog_page_endpoint(
    State(state): State<AppState>,
    headers: HeaderMap,
    Query(params): Query<BrowseParams>,
) -> Response {
    let locale = locale(&state, &headers);
    let viewer = viewer_account(&state, &headers).await;
    let kind = params
        .kind
        .as_deref()
        .map(|kind| kind.trim().to_lowercase())
        .filter(|kind| !kind.is_empty());
    let search = params
        .q
        .as_deref()
        .map(str::trim)
        .filter(|q| !q.is_empty())
        .map(str::to_owned);
    let query = CatalogQuery {
        kind: kind.clone(),
        search: search.clone(),
        owner: None,
        viewer,
        after: params.cursor.as_deref().and_then(CatalogCursor::parse),
        limit: PAGE_LIMIT,
    };
    let newest_first = params.sort.as_deref() == Some("recent");

    let page = if newest_first {
        match read_recent(&state, viewer, PAGE_LIMIT).await {
            Ok(items) => CatalogPage { items, next: None },
            Err(PageFailure::Refused(error)) => {
                tracing::warn!(error = %error, "the recent catalog was refused");
                return AppError::BadRequest.into_response();
            }
            Err(PageFailure::Unavailable(error)) => {
                tracing::error!(error = %error, "the recent catalog could not be read");
                return AppError::Unavailable.into_response();
            }
        }
    } else {
        match read_page(&state, &query).await {
            Ok(page) => page,
            Err(PageFailure::Refused(error)) => {
                tracing::warn!(error = %error, "catalog page refused");
                return AppError::BadRequest.into_response();
            }
            Err(PageFailure::Unavailable(error)) => {
                tracing::error!(error = %error, "catalog could not be read");
                return AppError::Unavailable.into_response();
            }
        }
    };

    let kinds = kinds_of(&state, viewer).await;
    let owners = owners_of(&state, &page.items).await;
    let cards = page
        .items
        .iter()
        .map(|asset| card(asset, &owners))
        .collect();
    let next = page
        .next
        .as_ref()
        .map(|cursor| next_href(query.kind.as_deref(), search.as_deref(), cursor));
    let view = CatalogPageView {
        kind,
        query: search,
        kinds,
        cards,
        next,
        recent: newest_first,
    };
    respond(
        locale,
        catalog_page(locale, &state.i18n, &state.asset_urls, &view),
        StatusCode::OK,
    )
}

/// `GET /catalog/{id}`: one asset, its facts and its versions.
pub async fn asset_page_endpoint(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(id): Path<String>,
) -> Response {
    let locale = locale(&state, &headers);
    let Some(id) = Uuid::parse_str(id.trim()).ok() else {
        return AppError::NotFound.into_response();
    };
    let viewer = viewer_account(&state, &headers).await;
    let asset = match read_asset(&state, id, viewer).await {
        Ok(asset) => asset,
        Err(error) => {
            tracing::error!(error = %error, "asset could not be read");
            return AppError::Unavailable.into_response();
        }
    };
    let Some(asset) = asset else {
        return AppError::NotFound.into_response();
    };
    let owner = match state.db.as_ref() {
        Some(db) => match Accounts::new(db.pool().clone())
            .find_by_id(asset.account_id)
            .await
        {
            Ok(owner) => owner.as_ref().map(owner_link),
            Err(error) => {
                tracing::error!(error = %error, "asset owner could not be read");
                return AppError::Unavailable.into_response();
            }
        },
        None => None,
    };
    let contract = contract_of(&state, &asset.kind).await;
    let fit = if contract.as_ref().is_some_and(|contract| {
        contract
            .capabilities
            .iter()
            .any(|capability| capability == "fit-surface")
    }) {
        crate::data::avatar::FIT_CHANNELS
            .iter()
            .map(|channel| (*channel).to_owned())
            .collect()
    } else {
        Vec::new()
    };
    let dependencies = dependencies_of(&state, asset.id, viewer).await;
    let (channel, worn_by_viewer) = worn_here(&state, asset.id, viewer).await;
    let view = AssetView {
        id: asset.id.to_string(),
        title: asset.title.clone(),
        kind: asset.kind.clone(),
        slug: asset.slug.clone(),
        owner,
        license: asset.license,
        custody: asset.custody,
        moderation: asset.moderation,
        price: asset.price_debucks,
        created: day(asset.created_at),
        updated: day(asset.updated_at),
        versions: asset
            .versions
            .iter()
            .map(|version| AssetVersionRow {
                version: version.version,
                hash: version.content_hash.clone(),
                bytes: version.bytes.to_string(),
                published: day(version.created_at),
            })
            .collect(),
        favourite: favourite_action(&state, &headers, viewer, asset.id).await,
        wear: wear_action(&state, &headers, asset.id).await,
        preview: preview_of(&state, &asset),
        channel,
        worn_by_viewer,
        contract: contract.map(|contract| AssetKindContractView {
            capabilities: contract.capabilities,
            manifest_schema: contract.manifest_schema,
            validation_profile: contract.validation_profile,
            runtime_policy: contract.runtime_policy,
        }),
        fit,
        dependencies,
    };
    respond(
        locale,
        asset_page(locale, &state.i18n, &state.asset_urls, &view),
        StatusCode::OK,
    )
}

/// The form that wears one of the platform's garments.
#[derive(Debug, Deserialize)]
pub struct WearForm {
    /// Session-bound CSRF token.
    pub csrf_token: String,
}

/// `POST /catalog/{id}/wear`: put a shipped garment on and open the editor.
///
/// The catalog names every first-party garment, so the page that shows one can offer it. The write is an ordinary look
/// save carrying the revision it read, retried once on a conflict, so a click here cannot silently overwrite an edit
/// somebody is making in another tab.
pub async fn wear_endpoint(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(id): Path<String>,
    Form(form): Form<WearForm>,
) -> Response {
    let Some((token, session)) = current_session_checked(&state, &headers)
        .await
        .ok()
        .flatten()
    else {
        return redirect_no_store("/login");
    };
    if !state
        .csrf
        .verify(&form.csrf_token, token.hash().as_bytes(), state.now())
    {
        // Forbidden, not a hop. `http/csrf.rs` documents a refused token as a forbidden
        // response; a 303 to `/catalog` is indistinguishable from the success path for any
        // client that does not follow the redirect, and hides the refusal from monitoring.
        return AppError::Forbidden.into_response();
    }
    let Some(asset) = Uuid::parse_str(id.trim()).ok() else {
        return AppError::NotFound.into_response();
    };
    let Some(garment) = first_party_garments()
        .iter()
        .find(|garment| garment.id == asset)
    else {
        return AppError::NotFound.into_response();
    };
    let Some(db) = state.db.as_ref() else {
        return AppError::Unavailable.into_response();
    };
    let account = match Accounts::new(db.pool().clone())
        .find_by_pseudonym(session.subject.as_str())
        .await
    {
        Ok(Some(account)) => account,
        Ok(None) => return redirect_no_store("/login"),
        Err(error) => {
            tracing::error!(error = %error, "account could not be read for a wear form");
            return AppError::Unavailable.into_response();
        }
    };
    for _ in 0..2 {
        let stored = match state.avatars.load(account.id).await {
            Ok(stored) => stored,
            Err(error) => {
                tracing::error!(error = %error, "saved look could not be read for a wear form");
                return AppError::Unavailable.into_response();
            }
        };
        let (mut look, revision) = stored.map_or_else(
            || {
                (
                    Look::new(AssetPin {
                        asset: default_body(),
                        version: 1,
                    }),
                    0,
                )
            },
            |saved| (saved.look, saved.revision),
        );
        look.slots
            .insert(garment.channel.to_owned(), vec![Piece::new(garment.id, 1)]);
        if let Err(refusal) = look.validate() {
            tracing::error!(refusal = %refusal, "a worn garment made the look invalid");
            return AppError::BadRequest.into_response();
        }
        match state
            .avatars
            .save(account.id, &look, Some(revision), state.now())
            .await
        {
            Ok(SaveOutcome::Saved { .. }) => return redirect_no_store("/character?saved=1"),
            // Another tab wrote between the read and the save: read again and retry once.
            Ok(SaveOutcome::Conflict { .. }) => {}
            Err(error) => {
                tracing::error!(error = %error, "a worn garment could not be saved");
                return AppError::Unavailable.into_response();
            }
        }
    }
    // Two conflicts means another tab is writing. The editor shows the current look, so nothing is hidden by that.
    redirect_no_store("/character")
}

/// The channel a shipped garment is worn in, and its place on the reader's own look when it is worn there.
///
/// Both answers are the record's, not the page's: the channel is the platform's own table and the placement is the
/// saved look the editor would show. A store that asked a reader to remember what they own would be lying about the
/// one thing it is in a position to know.
async fn worn_here(
    state: &AppState,
    asset: Uuid,
    viewer: Option<Uuid>,
) -> (Option<String>, Option<AssetWear>) {
    let Some(garment) = first_party_garments()
        .iter()
        .find(|garment| garment.id == asset)
    else {
        return (None, None);
    };
    let channel = garment.channel.to_owned();
    let Some(viewer) = viewer else {
        return (Some(channel), None);
    };
    let stored = match state.avatars.load(viewer).await {
        Ok(stored) => stored,
        Err(error) => {
            tracing::error!(error = %error, "a saved look could not be read for an asset page");
            return (Some(channel), None);
        }
    };
    let worn = stored
        .as_ref()
        .and_then(|saved| saved.look.slots.get(&channel))
        .and_then(|pieces| pieces.iter().find(|piece| piece.pin.asset == asset))
        .map(|piece| AssetWear {
            channel: channel.clone(),
            adjusted: piece.adjust.is_some(),
        });
    (Some(channel), worn)
}

/// The stage that draws a shipped garment on its own page, or nothing when this asset is one the island cannot draw.
///
/// The piece is worn on the platform's first body, so the page answers "what is this?" without asking the reader to
/// sign in or to have a look of their own. Nothing is read from the store: the stage is the same one the editor builds.
fn preview_of(state: &AppState, asset: &Asset) -> Option<AvatarStage> {
    let garment = first_party_garments()
        .iter()
        .find(|garment| garment.id == asset.id)?;
    let mut look = Look::new(AssetPin {
        asset: default_body(),
        version: 1,
    });
    look.slots
        .insert(garment.channel.to_owned(), vec![Piece::new(garment.id, 1)]);
    Some(avatar_stage_for(&look, &state.asset_urls))
}

/// The body a first save starts from: the platform's own, so a garment worn from the catalog always has a body.
fn default_body() -> Uuid {
    crate::cli::first_party_bodies()
        .first()
        .map_or(Uuid::nil(), |(id, _)| *id)
}

/// The wear form's token, when the asset is a shipped garment and the reader is signed in.
async fn wear_action(state: &AppState, headers: &HeaderMap, asset: Uuid) -> Option<String> {
    first_party_garments()
        .iter()
        .find(|garment| garment.id == asset)?;
    let (token, _) = current_session_checked(state, headers).await.ok()??;
    state.csrf.issue(token.hash().as_bytes(), state.now()).ok()
}

/// The form that saves or unsaves one asset.
#[derive(Debug, Deserialize)]
pub struct FavouriteForm {
    /// Session-bound CSRF token.
    pub csrf_token: String,
    /// The asset being saved.
    pub asset: String,
}

/// `POST /catalog/favourite`: flip one saved pointer, then return to the asset.
pub async fn favourite_endpoint(
    State(state): State<AppState>,
    headers: HeaderMap,
    Form(form): Form<FavouriteForm>,
) -> Response {
    let Some((token, session)) = current_session_checked(&state, &headers)
        .await
        .ok()
        .flatten()
    else {
        return redirect_no_store("/login");
    };
    if !state
        .csrf
        .verify(&form.csrf_token, token.hash().as_bytes(), state.now())
    {
        // Forbidden, not a hop. `http/csrf.rs` documents a refused token as a forbidden
        // response; a 303 to `/catalog` is indistinguishable from the success path for any
        // client that does not follow the redirect, and hides the refusal from monitoring.
        return AppError::Forbidden.into_response();
    }
    let Some(asset) = Uuid::parse_str(form.asset.trim()).ok() else {
        return AppError::BadRequest.into_response();
    };
    let Some(db) = state.db.as_ref() else {
        return AppError::Unavailable.into_response();
    };
    let account = match Accounts::new(db.pool().clone())
        .find_by_pseudonym(session.subject.as_str())
        .await
    {
        Ok(Some(account)) => account,
        Ok(None) => return redirect_no_store("/login"),
        Err(error) => {
            tracing::error!(error = %error, "account could not be read for a favourite");
            return AppError::Unavailable.into_response();
        }
    };
    match Favourites::new(db.pool().clone())
        .toggle(account.id, asset, state.now())
        .await
    {
        Ok(_) => redirect_no_store(&format!("/catalog/{asset}")),
        Err(error) => {
            tracing::error!(error = %error, "favourite could not be toggled");
            AppError::Unavailable.into_response()
        }
    }
}

/// The save form, when there is a signed-in account and a store to ask.
async fn favourite_action(
    state: &AppState,
    headers: &HeaderMap,
    viewer: Option<Uuid>,
    asset: Uuid,
) -> Option<FavouriteAction> {
    let viewer = viewer?;
    let (token, _) = current_session_checked(state, headers).await.ok()??;
    let db = state.db.as_ref()?;
    let is_favourite = match Favourites::new(db.pool().clone())
        .is_favourite(viewer, asset)
        .await
    {
        Ok(saved) => saved,
        Err(error) => {
            tracing::error!(error = %error, "favourite state could not be read");
            return None;
        }
    };
    let csrf = state
        .csrf
        .issue(token.hash().as_bytes(), state.now())
        .ok()?;
    Some(FavouriteAction { csrf, is_favourite })
}

fn redirect_no_store(target: &str) -> Response {
    let mut response = Redirect::to(target).into_response();
    response
        .headers_mut()
        .insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    response
}

/// Why a page could not be read: the caller's fault, or the store's.
enum PageFailure {
    /// A query the catalog refuses, such as an oversized page.
    Refused(crate::data::catalog::CatalogError),
    /// The store could not answer.
    Unavailable(crate::error::Error),
}

async fn read_page(
    state: &AppState,
    query: &CatalogQuery,
) -> std::result::Result<CatalogPage, PageFailure> {
    if let Some(db) = state.db.as_ref() {
        match PgCatalog::new(db.pool().clone()).page(query).await {
            Ok(Ok(page)) => Ok(page),
            Ok(Err(error)) => Err(PageFailure::Refused(error)),
            Err(error) => Err(PageFailure::Unavailable(error)),
        }
    } else {
        state.catalog.page(query).map_err(PageFailure::Refused)
    }
}

/// Every kind a reader can narrow to, read from the assets they may see rather than from a fixed list.
async fn kinds_of(state: &AppState, viewer: Option<Uuid>) -> Vec<String> {
    let Some(db) = state.db.as_ref() else {
        return state.catalog.kinds(viewer);
    };
    match PgCatalog::new(db.pool().clone()).kinds(viewer).await {
        Ok(kinds) => kinds,
        Err(error) => {
            tracing::error!(error = %error, "catalog kinds could not be read");
            Vec::new()
        }
    }
}

async fn read_recent(
    state: &AppState,
    viewer: Option<Uuid>,
    limit: usize,
) -> std::result::Result<Vec<Asset>, PageFailure> {
    if let Some(db) = state.db.as_ref() {
        PgCatalog::new(db.pool().clone())
            .recent(viewer, limit)
            .await
            .map_err(PageFailure::Unavailable)
    } else {
        Ok(state.catalog.recent(viewer, limit))
    }
}

/// The kind registry contract, when a database has the row. A page still renders when the registry cannot answer.
async fn contract_of(state: &AppState, kind: &str) -> Option<crate::data::catalog::KindContract> {
    let db = state.db.as_ref()?;
    match PgCatalog::new(db.pool().clone()).kind_contract(kind).await {
        Ok(contract) => contract,
        Err(error) => {
            tracing::error!(error = %error, "asset kind contract could not be read");
            None
        }
    }
}

/// The dependency closure one level out, under the catalog's visibility rule.
async fn dependencies_of(
    state: &AppState,
    asset: Uuid,
    viewer: Option<Uuid>,
) -> Vec<AssetDependencyRow> {
    let Some(db) = state.db.as_ref() else {
        return Vec::new();
    };
    match PgCatalog::new(db.pool().clone())
        .dependencies(asset, viewer)
        .await
    {
        Ok(rows) => rows
            .into_iter()
            .map(|dependency| AssetDependencyRow {
                title: dependency.title,
                href: format!("/catalog/{}", dependency.depends_on),
                linked: dependency.mode == "linked",
                version_range: dependency.version_range,
            })
            .collect(),
        Err(error) => {
            tracing::error!(error = %error, "asset dependencies could not be read");
            Vec::new()
        }
    }
}

async fn read_asset(
    state: &AppState,
    id: Uuid,
    viewer: Option<Uuid>,
) -> crate::error::Result<Option<Asset>> {
    if let Some(db) = state.db.as_ref() {
        PgCatalog::new(db.pool().clone()).find(id, viewer).await
    } else {
        Ok(state
            .catalog
            .find_by_id(id)
            .filter(|asset| asset.visible_to(viewer))
            .cloned())
    }
}

/// The distinct owners of one page, in one query rather than one per card.
pub(crate) async fn owners_of(state: &AppState, items: &[Asset]) -> HashMap<Uuid, AccountRow> {
    let Some(db) = state.db.as_ref() else {
        return HashMap::new();
    };
    let mut ids: Vec<Uuid> = items.iter().map(|asset| asset.account_id).collect();
    ids.sort_unstable();
    ids.dedup();
    match Accounts::new(db.pool().clone()).find_by_ids(&ids).await {
        Ok(accounts) => accounts
            .into_iter()
            .map(|account| (account.id, account))
            .collect(),
        Err(error) => {
            tracing::error!(error = %error, "catalog owners could not be read");
            HashMap::new()
        }
    }
}

pub(crate) fn card(asset: &Asset, owners: &HashMap<Uuid, AccountRow>) -> CatalogCard {
    CatalogCard {
        href: format!("/catalog/{}", asset.id),
        title: asset.title.clone(),
        kind: asset.kind.clone(),
        owner: owners.get(&asset.account_id).map(owner_link),
        license: asset.license,
        version: asset.current_version,
        price: asset.price_debucks,
    }
}

fn owner_link(account: &AccountRow) -> CatalogOwner {
    let name = match account.preferred_name() {
        Some(name) => name.to_owned(),
        None => account
            .handle
            .as_deref()
            .map(|handle| format!("@{handle}"))
            .unwrap_or_default(),
    };
    CatalogOwner {
        name,
        href: account
            .handle
            .as_deref()
            .map(|handle| format!("/users/{}/{handle}", account.user_number)),
    }
}

fn next_href(kind: Option<&str>, query: Option<&str>, cursor: &CatalogCursor) -> String {
    let mut href = format!("/catalog?cursor={}", cursor.encode());
    if let Some(kind) = kind {
        href.push_str("&kind=");
        href.push_str(&encode(kind));
    }
    if let Some(query) = query {
        href.push_str("&q=");
        href.push_str(&encode(query));
    }
    href
}

/// Percent-encode a query value, so a search for `a&b` survives the next page link.
fn encode(value: &str) -> String {
    url::form_urlencoded::byte_serialize(value.as_bytes()).collect()
}

/// The catalog stores unix seconds; the page names a civil day.
fn day(seconds: i64) -> String {
    civil_date(u64::try_from(seconds).unwrap_or(0).saturating_mul(1_000))
}

fn respond(locale: crate::i18n::Locale, markup: maud::Markup, status: StatusCode) -> Response {
    let mut response = (status, Html(markup.into_string())).into_response();
    let headers = response.headers_mut();
    if let Ok(value) = HeaderValue::from_str(locale.tag()) {
        headers.insert(header::CONTENT_LANGUAGE, value);
    }
    headers.insert(header::VARY, HeaderValue::from_static("accept-language"));
    headers.insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    response
}

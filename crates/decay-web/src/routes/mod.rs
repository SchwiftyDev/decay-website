//! Routers and foundation handlers.
//!
//! The public router serves the home and listings shells, standalone Recommended
//! walls, placeholder profiles, the character editor, canonical placeholder
//! redirects, Recommended fragments, assets, probes and a real HTML 404. The admin router is bound
//! separately and serves probes plus the Prometheus exposition when enabled.
//! Full product pages are not mounted.
//!
//! @requirements F-02, F-03, F-16, F-17, F-19, F-24

pub mod accounts;
pub mod admin;
pub mod assets;
pub mod character;
pub mod creator;
pub mod device;
pub mod discord;
pub mod discover;
pub mod exchange;
pub mod follows;
pub mod friends;
pub mod games;
pub mod home;
pub mod market;
pub mod market_pages;
pub mod me;
pub mod not_found;
pub mod placeholders;
pub mod play;
pub mod presence;
pub mod profile;
pub mod publish;
pub mod search;
pub mod settings;
pub mod surfaces;
pub mod welcome;

use std::time::Duration;

use axum::Router;
use axum::extract::DefaultBodyLimit;
use axum::http::{StatusCode, header};
use axum::routing::{any, get, post, put};
use tower_http::catch_panic::CatchPanicLayer;
use tower_http::compression::CompressionLayer;
use tower_http::timeout::TimeoutLayer;

use crate::app::AppState;
use crate::http;
use crate::routes::surfaces::{AdminSurface, PublicSurface};

/// Public router.
pub fn router(state: AppState) -> Router {
    let max_body = state.settings.security.max_body_bytes;
    let timeout = Duration::from_secs(state.settings.security.request_timeout_secs);
    page_routes()
        .fallback(not_found::not_found)
        .layer(axum::middleware::from_fn(http::trim_trailing_slash))
        .layer(DefaultBodyLimit::max(max_body))
        .layer(TimeoutLayer::with_status_code(
            StatusCode::REQUEST_TIMEOUT,
            timeout,
        ))
        .layer(CompressionLayer::new())
        .layer(CatchPanicLayer::new())
        .layer(axum::middleware::from_fn_with_state(
            state.clone(),
            http::metrics::record,
        ))
        .layer(axum::middleware::from_fn_with_state(
            state.clone(),
            http::admission,
        ))
        .layer(axum::middleware::from_fn_with_state(
            state.clone(),
            http::edge::require,
        ))
        // Development only, and refused outright by a production configuration.
        .layer(axum::middleware::from_fn_with_state(
            state.clone(),
            http::fault::inject,
        ))
        .layer(axum::middleware::from_fn_with_state(
            state.clone(),
            http::guard,
        ))
        .layer(axum::middleware::from_fn(http::request_id::attach))
        .layer(axum::middleware::from_fn_with_state(
            state.clone(),
            http::security,
        ))
        .layer(axum::middleware::from_fn_with_state(
            state.clone(),
            http::viewer::attach,
        ))
        .with_state(state)
}

/// The pages and reads a visitor can reach without an account, plus the surface groups the router
/// composes on top of them. Split from [`router`] so neither function outgrows the line budget the
/// lint enforces; every path still comes from [`PublicSurface`].
fn page_routes() -> Router<AppState> {
    let router = Router::new()
        .route(PublicSurface::Root.path(), get(home::root))
        .route(PublicSurface::Home.path(), get(home::home))
        // The legacy listings and discovery walls painted an empty game surface. Their URLs are permanent
        // redirects to the market, which is the one real list of work.
        .route(PublicSurface::Listings.path(), get(discover::wall))
        // The topbar search form posts here. It used to be answered by the market's page read, which made
        // `/search` a synonym for `/market?q=` and left games and accounts unfindable; the search route
        // answers one list over every kind of thing instead.
        .route(
            PublicSurface::Search.path(),
            get(search::search_page_endpoint),
        )
        .route(PublicSurface::Recent.path(), get(discover::recent))
        .route(PublicSurface::Favourites.path(), get(discover::favourites))
        .route(PublicSurface::Popular.path(), get(discover::wall))
        .route(PublicSurface::Trending.path(), get(discover::wall))
        .route(PublicSurface::Promising.path(), get(discover::wall))
        .route(
            PublicSurface::DiscoverRecommended.path(),
            get(discover::wall),
        )
        .route(
            PublicSurface::DiscoverySection.path(),
            get(discover::section),
        )
        .route(PublicSurface::User.path(), get(profile::user))
        .route(PublicSurface::MyProfile.path(), get(profile::me))
        .route(PublicSurface::Profile.path(), get(profile::profile))
        .route(
            PublicSurface::Character.path(),
            get(character::character).post(character::character_save_endpoint),
        )
        .route(
            PublicSurface::CharacterRecord.path(),
            get(character::record_endpoint).post(character::save_endpoint),
        )
        .route(PublicSurface::Exchange.path(), get(exchange::exchange))
        .route(PublicSurface::Game.path(), get(placeholders::game))
        .route(
            PublicSurface::Market.path(),
            get(market::market_endpoint),
        )
        // The store's address before it was named the Market, kept as a permanent redirect for a link in the wild.
        .route("/catalog", get(market::legacy_root))
        .route("/catalog/{*rest}", get(market::legacy_endpoint))
        .route(
            PublicSurface::MarketPage.path(),
            get(market_pages::market_page_endpoint),
        )
        .route(
            PublicSurface::AssetPage.path(),
            get(market_pages::asset_page_endpoint),
        )
        .route(
            PublicSurface::Favourite.path(),
            post(market_pages::favourite_endpoint),
        )
        .route(
            PublicSurface::WearAsset.path(),
            post(market_pages::wear_endpoint),
        )
        .route(PublicSurface::Live.path(), get(http::health::live))
        .route(PublicSurface::Ready.path(), get(http::health::ready))
        .route(PublicSurface::Assets.path(), get(assets::asset))
        // The origin's own pages link this prefix: `/assets/` is the static site's, with its own hashes.
        .route("/static/{hash}/{*path}", get(assets::asset))
        // The name people type for their own page; the canonical profile carries the number and the handle.
        .route("/profile", get(discover::profile))
        .route(PublicSurface::Robots.path(), get(home::robots));
    look_routes(creator_routes(game_routes(friends_routes(account_routes(
        publish_routes(router),
    )))))
}

/// The creator's own pages and their forms (A5, A6, I7): the dashboard, and the two actions on it that change what a
/// player installs or where they find it. Split from [`account_routes`] because these three are one family with one
/// owner check each, and the account routes were already the longest function in this file.
fn creator_routes(router: Router<AppState>) -> Router<AppState> {
    router
        .route(
            PublicSurface::CreatorAnalytics.path(),
            get(creator::analytics_endpoint),
        )
        // A form post from the dashboard, owner-checked, with the expected head in the body so a stale tab cannot move a
        // head somebody else published over.
        .route(
            PublicSurface::CreatorRollback.path(),
            post(publish::rollback_endpoint),
        )
        // The public address only: the game number never moves, so a saved link keeps resolving.
        .route(
            PublicSurface::CreatorRename.path(),
            post(creator::rename_endpoint),
        )
}

/// The look forms: name the active look, wear one, delete one, restore an earlier one (D7).
fn look_routes(router: Router<AppState>) -> Router<AppState> {
    router
        .route(
            PublicSurface::CharacterPresetSave.path(),
            post(character::preset_save_endpoint),
        )
        .route(
            PublicSurface::CharacterPresetApply.path(),
            post(character::preset_apply_endpoint),
        )
        .route(
            PublicSurface::CharacterPresetDelete.path(),
            post(character::preset_delete_endpoint),
        )
        .route(
            PublicSurface::CharacterRevisionRestore.path(),
            post(character::revision_restore_endpoint),
        )
}

/// Account, device and settings routes. Split out only so the public router stays readable; every path still comes
/// from [`PublicSurface`].
fn account_routes(router: Router<AppState>) -> Router<AppState> {
    router
        // Discord is the only way in, so these pages answer GET only: a posted handle and password is
        // refused with 405 instead of reaching the retired password flow.
        .route(
            PublicSurface::Signup.path(),
            get(accounts::signup_page_endpoint),
        )
        .route(
            PublicSurface::Login.path(),
            get(accounts::login_page_endpoint),
        )
        .route(PublicSurface::Play.path(), post(play::play_endpoint))
        .route(
            PublicSurface::PlayExchange.path(),
            post(play::exchange_endpoint),
        )
        // One path, two audiences: the page reads, the launcher reports. Both are `no-store`, and neither
        // carries anything a code could be spent with.
        .route(
            PublicSurface::PlayStatus.path(),
            get(play::status_read_endpoint).post(play::status_report_endpoint),
        )
        .route(
            PublicSurface::Presence.path(),
            put(presence::put_endpoint).delete(presence::delete_endpoint),
        )
        .route(PublicSurface::MePresence.path(), get(presence::me_endpoint))
        .route(
            PublicSurface::DiscordStart.path(),
            get(discord::start_endpoint),
        )
        .route(
            PublicSurface::DiscordCallback.path(),
            get(discord::callback_endpoint),
        )
        .route(PublicSurface::Me.path(), get(me::me_endpoint))
        .route(
            PublicSurface::DeviceStart.path(),
            post(device::start_endpoint),
        )
        .route(
            PublicSurface::DeviceToken.path(),
            post(device::token_endpoint),
        )
        .route(
            PublicSurface::DeviceRefresh.path(),
            post(device::refresh_endpoint),
        )
        .route(
            PublicSurface::DeviceStatus.path(),
            post(device::status_endpoint),
        )
        .route(
            PublicSurface::DeviceRevoke.path(),
            post(device::revoke_endpoint),
        )
        .route(
            PublicSurface::DevicePlacementToken.path(),
            post(device::placement_token_endpoint),
        )
        .route(
            PublicSurface::DeviceApprove.path(),
            get(device::approval_page).post(device::approve_endpoint),
        )
        .route(
            PublicSurface::Settings.path(),
            get(settings::settings_endpoint),
        )
        .route(
            PublicSurface::SettingsExport.path(),
            get(settings::export_endpoint),
        )
        .route(
            PublicSurface::SettingsDelete.path(),
            post(settings::delete_account_endpoint),
        )
        .route(
            PublicSurface::Signout.path(),
            get(settings::signout_now_endpoint).post(settings::signout_endpoint),
        )
        .route(
            PublicSurface::Welcome.path(),
            get(welcome::welcome_page_endpoint).post(welcome::welcome_submit_endpoint),
        )
        .route(
            PublicSurface::SettingsSignoutAll.path(),
            post(settings::signout_all_endpoint),
        )
        .route(
            PublicSurface::SettingsDeviceRevoke.path(),
            post(settings::revoke_device_endpoint),
        )
        .route(
            PublicSurface::SettingsSecurity.path(),
            get(settings::security_page_endpoint).post(settings::change_password_endpoint),
        )
}

/// The publish path: a ticket, a reservation, the head that ticket authorises, and the public read of that head.
///
/// Split out because [`account_routes`] hit the length the lint allows, and because the four belong to one story: the
/// ticket is minted for one game, the reservation spends bytes against that game's ledger, `publish/manifest`
/// is the compare-and-swap that moves the name -> manifest hash mapping, and the read is what a launcher fetches without a
/// credential at all (`R-MANIFEST-PUBLISH`).
fn publish_routes(router: Router<AppState>) -> Router<AppState> {
    router
        .route(
            PublicSurface::PublishTicket.path(),
            post(publish::ticket_endpoint),
        )
        .route(
            PublicSurface::UploadReserve.path(),
            post(publish::reserve_endpoint),
        )
        .route(
            PublicSurface::PublishManifest.path(),
            post(publish::manifest_endpoint),
        )
        // The bytes. A ticket authorises the game, the reservation authorises the size, and the worker - which the
        // origin never shares a process with - is the only thing that writes them (D28).
        .route("/v1/publish/objects/{hash}", put(publish::upload_endpoint))
        .route(
            PublicSurface::GameManifest.path(),
            get(publish::head_endpoint),
        )
        // The two paths that were shipped under the old word. The editor and the launcher move their own spellings in
        // their own slice; until they do, an alias is a shipped client that keeps working rather than a break.
        .route("/v1/experiences", post(games::create_endpoint))
        .route("/v1/experiences/{handle}/manifest", get(publish::head_endpoint))
}

/// The friends page and its three writes. Split out for the same reason as [`account_routes`]: the public router stays
/// a list of mounts rather than a wall of them.
fn friends_routes(router: Router<AppState>) -> Router<AppState> {
    router
        .route(
            PublicSurface::Friends.path(),
            get(friends::friends_endpoint),
        )
        .route(
            PublicSurface::FriendRequests.path(),
            get(friends::requests_endpoint),
        )
        .route(
            PublicSurface::FriendRequest.path(),
            post(friends::request_endpoint),
        )
        .route(
            PublicSurface::FriendAccept.path(),
            post(friends::accept_endpoint),
        )
        .route(
            PublicSurface::FriendRemove.path(),
            post(friends::remove_endpoint),
        )
        .route(PublicSurface::Follow.path(), post(follows::follow_endpoint))
        .route(
            PublicSurface::Unfollow.path(),
            post(follows::unfollow_endpoint),
        )
}

/// The games list, one game's page and its launch post. Split out for the same reason as
/// [`account_routes`].
fn game_routes(router: Router<AppState>) -> Router<AppState> {
    router
        .route(
            PublicSurface::Games.path(),
            get(games::list_endpoint),
        )
        // The form's action: the list page renders it, and this is the one path that writes it. A path of its own
        // rather than a second verb on the list, because a public read and a session write sharing one address is
        // one row in the register trying to be two classes, and neither of them true.
        .route(
            PublicSurface::ClaimGame.path(),
            post(games::claim_endpoint),
        )
        // The claim, next to the list it feeds: `/games` is the page a player browses, `/v1/games` is the
        // name a creator claims over JSON.
        .route(
            PublicSurface::CreateGame.path(),
            post(games::create_endpoint),
        )
        .route(
            PublicSurface::GamePage.path(),
            get(games::detail_endpoint),
        )
        .route(
            PublicSurface::GamePlay.path(),
            // One path, two verbs: a POST mints a launch and shows the code, a GET says what became of one
            // that was already minted. A refresh of the GET must not mint a second code.
            post(games::play_endpoint).get(games::play_status_endpoint),
        )
        // The sign-in continuation. A page rather than an API, because the callers are browsers and the launcher
        // already holds the code: a `POST /v1/play/resume` would answer a browser with JSON it cannot render.
        .route(
            PublicSurface::GamePlayResume.path(),
            get(games::play_resume_endpoint),
        )
        // The address these pages had before games were numbered. A link in the wild, a bookmark and a cached page all
        // still name it, and a permanent redirect is cheaper than a second page: the number is the address now.
        .route(
            "/experiences/{*rest}",
            any(games::legacy_endpoint),
        )
        .route("/experiences", get(games::legacy_list_endpoint))
}

/// Admin router. It is bound to `admin_bind`, which production validation
/// requires distinct from the public listener.
pub fn admin_router(state: AppState) -> Router {
    Router::new()
        .route(AdminSurface::Index.path(), get(admin::index))
        .route(AdminSurface::Live.path(), get(http::health::live))
        .route(AdminSurface::Ready.path(), get(http::health::ready))
        .route(AdminSurface::Metrics.path(), get(admin::metrics))
        .fallback(not_found::not_found)
        .layer(axum::middleware::from_fn(http::trim_trailing_slash))
        .layer(CompressionLayer::new())
        .layer(CatchPanicLayer::new())
        .layer(axum::middleware::from_fn_with_state(
            state.clone(),
            http::metrics::record,
        ))
        .layer(axum::middleware::from_fn(http::request_id::attach))
        .layer(axum::middleware::from_fn_with_state(
            state.clone(),
            http::security,
        ))
        .with_state(state)
}

/// Cache policy for authenticated or state-dependent responses.
pub const NO_STORE: (header::HeaderName, &str) = (header::CACHE_CONTROL, "no-store");

//! Routers and foundation handlers.
//!
//! The public router serves the home and listings shells, standalone Recommended
//! walls, placeholder profiles, the character editor, canonical placeholder
//! redirects, Recommended fragments, assets, probes and a real HTML 404. The admin router is bound
//! separately and serves probes plus the Prometheus exposition when enabled.
//! Full product pages are not mounted.
//!
//! @requirements F-02, F-03, F-16, F-17, F-19, F-24

pub mod admin;
pub mod assets;
pub mod character;
pub mod discover;
pub mod exchange;
pub mod home;
pub mod not_found;
pub mod placeholders;
pub mod surfaces;

use std::time::Duration;

use axum::Router;
use axum::extract::DefaultBodyLimit;
use axum::http::{StatusCode, header};
use axum::routing::get;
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
    Router::new()
        .route(PublicSurface::Root.path(), get(home::root))
        .route(PublicSurface::Home.path(), get(home::home))
        .route(PublicSurface::Listings.path(), get(home::listings))
        .route(PublicSurface::Recent.path(), get(discover::recent))
        .route(PublicSurface::Favourites.path(), get(discover::favourites))
        .route(PublicSurface::Popular.path(), get(discover::popular))
        .route(PublicSurface::Trending.path(), get(discover::trending))
        .route(PublicSurface::Promising.path(), get(discover::promising))
        .route(
            PublicSurface::DiscoverRecommended.path(),
            get(discover::recommended),
        )
        .route(
            PublicSurface::DiscoverySection.path(),
            get(discover::section),
        )
        .route(PublicSurface::User.path(), get(placeholders::user))
        .route(PublicSurface::Profile.path(), get(placeholders::profile))
        .route(PublicSurface::Character.path(), get(character::character))
        .route(PublicSurface::Exchange.path(), get(exchange::exchange))
        .route(PublicSurface::Game.path(), get(placeholders::game))
        .route(
            PublicSurface::RecommendedFeed.path(),
            get(home::recommended_feed),
        )
        .route(PublicSurface::Live.path(), get(http::health::live))
        .route(PublicSurface::Ready.path(), get(http::health::ready))
        .route(PublicSurface::Assets.path(), get(assets::asset))
        .route(PublicSurface::Robots.path(), get(home::robots))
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
            http::guard,
        ))
        .layer(axum::middleware::from_fn(http::request_id::attach))
        .layer(axum::middleware::from_fn_with_state(
            state.clone(),
            http::security,
        ))
        .with_state(state)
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

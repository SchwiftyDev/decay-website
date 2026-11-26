//! Composition root.
//!
//! [`AppState::build`] loads assets and strings, opens the web database when
//! configured, selects production or in-memory stores, and constructs bounded
//! limiters. [`serve`] runs the public and admin listeners with one shutdown
//! signal.
//!
//! @requirements F-01, F-04, F-09, F-24

use std::net::SocketAddr;
use std::path::Path;
use std::sync::Arc;

use ipnet::IpNet;

use crate::assets::{AssetStore, AssetUrls};
use crate::auth::discord::DiscordOAuth;
use crate::auth::{
    CsrfService, DeviceFlow, DeviceStore, MemoryDeviceStore, MemorySessionStore, PgDeviceStore,
    PgSessionStore, SessionCache, SessionManager, SessionStore,
};
use crate::config::Settings;
use crate::content::{MemoryModeration, ModerationQueue};
use crate::crypto::LocalKey;
use crate::data::avatar::{AvatarStore, Avatars, PgAvatars};
use crate::data::catalog::Catalog;
use crate::data::presence::{MemoryPresence, PgPresence, PresenceStore};
use crate::data::publish::TicketSigner;
use crate::data::{Db, MemoryOutbox, OutboxStore, PgOutbox};
use crate::degradation::KillSwitches;
use crate::error::{Error, Result};
use crate::http::edge::EdgeSigner;
use crate::http::origin::HostPolicy;
use crate::http::shard::ShardSigner;
use crate::http::{Overload, RateLimiter};
use crate::i18n::I18n;
use crate::play::{LaunchCodeStore, MemoryLaunchCodeStore, PgLaunchCodeStore};
use crate::shutdown::Shutdown;
use crate::telemetry::{AuditStore, MemoryAudit, Metrics, PgAudit};
use crate::time::{SharedClock, system_clock};

/// Shared application state. Cheap to clone; all inner resources are shared.
#[derive(Clone)]
pub struct AppState {
    /// Validated configuration.
    pub settings: Arc<Settings>,
    /// Content-addressed static files.
    pub assets: Arc<AssetStore>,
    /// URLs every layout needs.
    pub asset_urls: Arc<AssetUrls>,
    /// The asset spine's read model. Empty until the cooker or Insert populates it; the route reads it when no
    /// database is configured, so a development run and a deployment answer the same shape.
    pub catalog: Arc<Catalog>,
    /// Saved looks: the account pointer, its five revisions and its presets. In-memory without a database, which is
    /// what the deletion drill and the store tests run against.
    pub avatars: Arc<dyn AvatarStore>,
    /// Externalized copy.
    pub i18n: Arc<I18n>,
    /// Session orchestration.
    pub sessions: Arc<SessionManager>,
    /// CSR- issuer and verifier.
    pub csrf: Arc<CsrfService>,
    /// Web database, absent only in local development and tests.
    pub db: Option<Db>,
    /// Append-only audit trail.
    pub audit: Arc<dyn AuditStore>,
    /// Moderation queue.
    pub moderation: Arc<dyn ModerationQueue>,
    /// Transactional outbox, when a database is present.
    pub outbox: Option<Arc<dyn OutboxStore>>,
    /// Metrics recorder, when enabled.
    pub metrics: Option<Metrics>,
    /// Source rate limiter.
    pub rate_limiter: Arc<RateLimiter>,
    /// Concurrency admission.
    pub overload: Arc<Overload>,
    /// Host and origin policy.
    pub hosts: HostPolicy,
    /// Edge signature verifier. Absent in development, required in production.
    pub edge: Option<Arc<EdgeSigner>>,
    /// Trusted proxy networks. Empty unless `behind_proxy` is true.
    pub trusted_proxies: Arc<Vec<IpNet>>,
    /// Shutdown fan-out.
    pub shutdown: Shutdown,
    /// Time source.
    pub clock: SharedClock,
    /// Time-bounded levers.
    pub kills: KillSwitches,
    /// Single-use game launch codes.
    pub launch_codes: Arc<dyn LaunchCodeStore>,
    /// How far each launch got, so the page that asked can say what happened (G5). In memory on purpose: it
    /// describes a sixty-second interaction, and a restart inside that window honestly reports `unknown`.
    pub launch_attempts: Arc<crate::play::AttemptRegistry>,
    /// Editor device authorizations and refresh chains.
    pub device_flow: Arc<DeviceFlow>,
    /// Private presence, written by signed shard batches.
    pub presence: Arc<dyn PresenceStore>,
    /// Shard signature verifier. Absent disables presence ingestion.
    pub shard: Option<Arc<ShardSigner>>,
    /// Publish ticket signer. Absent disables publish starts.
    pub tickets: Option<Arc<TicketSigner>>,
    /// Discord sign-in. Absent means the button is not offered and the routes refuse by name.
    pub discord: Option<Arc<DiscordOAuth>>,
}

impl AppState {
    /// Build state from validated settings.
    #[allow(clippy::too_many_lines)]
    pub async fn build(
        settings: Settings,
        metrics: Option<Metrics>,
        shutdown: Shutdown,
    ) -> Result<Self> {
        let clock = system_clock();
        let assets = Arc::new(AssetStore::load(Path::new(&settings.assets.static_dir))?);
        let asset_urls = Arc::new(AssetUrls::for_origin(&assets)?);
        let catalog = Arc::new(Catalog::new());
        let i18n = Arc::new(I18n::builtin(
            &settings.i18n.default_locale,
            settings.i18n.pseudo_locale,
        )?);
        let db = if settings.database.is_configured() {
            Some(Db::connect(&settings.database).await?)
        } else {
            None
        };
        let sessions = Arc::new(SessionManager::new(
            session_store(db.as_ref()),
            SessionCache::new(
                settings.security.session_cache_capacity,
                settings.security.session_cache_ttl_secs,
                clock.clone(),
            ),
            clock.clone(),
        ));
        let csrf_key = match settings.security.csrf_key()? {
            Some(key) => key,
            None if settings.server.environment.is_production() => {
                return Err(Error::Config("production requires a CSR- key".to_owned()));
            }
            None => LocalKey::generate()?,
        };
        // The same key drives refresh-chain MACs under a distinct label; domain separation keeps the two apart.
        let device_store: Arc<dyn DeviceStore> = match db.as_ref() {
            Some(database) => Arc::new(PgDeviceStore::new(database.pool().clone())),
            None => Arc::new(MemoryDeviceStore::new()),
        };
        let device_flow = Arc::new(DeviceFlow::new(device_store, csrf_key.clone()));
        let oauth_key = csrf_key.clone();
        let csrf = Arc::new(CsrfService::new(csrf_key, settings.security.csrf_ttl_secs));
        let audit = audit_store(db.as_ref());
        let outbox = db
            .as_ref()
            .map(|database| {
                Arc::new(PgOutbox::new(database.pool().clone())) as Arc<dyn OutboxStore>
            })
            .or_else(|| Some(Arc::new(MemoryOutbox::new()) as Arc<dyn OutboxStore>));
        let moderation: Arc<dyn ModerationQueue> = Arc::new(MemoryModeration::new());
        let rate_limiter = Arc::new(RateLimiter::new(
            settings.security.rate_limit_per_minute,
            settings.security.rate_limit_burst,
            settings.security.rate_limit_per_minute as usize * 64,
        )?);
        let overload = Arc::new(Overload::new(settings.security.concurrency_limit));
        let hosts = HostPolicy::from_base_url(
            &settings.server.base_url,
            !settings.server.environment.is_production(),
        )?;
        let trusted_proxies = if settings.server.behind_proxy {
            settings.trusted_proxy_networks()?
        } else {
            Vec::new()
        };
        let kills = KillSwitches::from_config(&settings.features.kill_switches, clock.unix_secs())?;
        let edge = settings
            .security
            .edge_key()?
            .map(|key| Arc::new(EdgeSigner::new(key)));
        let (presence_store, shard) = presence_state(db.as_ref(), &settings)?;
        let tickets = settings
            .security
            .publish_key()?
            .map(|key| Arc::new(TicketSigner::new(key)));
        let discord = settings
            .auth
            .as_ref()
            .and_then(|auth| auth.discord.clone())
            .map(|config| Arc::new(DiscordOAuth::new(config, oauth_key.clone())));
        let launch_store: Arc<dyn LaunchCodeStore> = match db.as_ref() {
            Some(database) => Arc::new(PgLaunchCodeStore::new(database.pool().clone())),
            None => Arc::new(MemoryLaunchCodeStore::new()),
        };
        let avatars: Arc<dyn AvatarStore> = match db.as_ref() {
            Some(database) => Arc::new(PgAvatars::new(database.pool().clone())),
            None => Arc::new(Avatars::new()),
        };
        Ok(Self {
            settings: Arc::new(settings),
            assets,
            asset_urls,
            catalog,
            avatars,
            i18n,
            sessions,
            csrf,
            db,
            audit,
            moderation,
            outbox,
            metrics,
            rate_limiter,
            overload,
            hosts,
            edge,
            trusted_proxies: Arc::new(trusted_proxies),
            shutdown,
            clock,
            kills,
            launch_codes: launch_store,
            launch_attempts: Arc::new(crate::play::AttemptRegistry::new()),
            device_flow,
            presence: presence_store,
            shard,
            tickets,
            discord,
        })
    }

    /// Current Unix time.
    #[must_use]
    pub fn now(&self) -> i64 {
        self.clock.unix_secs()
    }
}

type PresenceState = (Arc<dyn PresenceStore>, Option<Arc<ShardSigner>>);

fn presence_state(db: Option<&Db>, settings: &Settings) -> Result<PresenceState> {
    let store: Arc<dyn PresenceStore> = match db {
        Some(database) => Arc::new(PgPresence::new(database.pool().clone())),
        None => Arc::new(MemoryPresence::new()),
    };
    let shard = settings
        .security
        .presence_key()?
        .map(|key| Arc::new(ShardSigner::new(key)));
    Ok((store, shard))
}

fn session_store(db: Option<&Db>) -> Arc<dyn SessionStore> {
    match db {
        Some(database) => Arc::new(PgSessionStore::new(database.pool().clone())),
        None => Arc::new(MemorySessionStore::new()),
    }
}

fn audit_store(db: Option<&Db>) -> Arc<dyn AuditStore> {
    match db {
        Some(database) => Arc::new(PgAudit::new(database.pool().clone())),
        None => Arc::new(MemoryAudit::new()),
    }
}

/// Run both listeners until shutdown.
pub async fn serve(settings: Settings) -> Result<()> {
    let shutdown = Shutdown::new();
    let metrics = if settings.telemetry.metrics_enabled {
        Some(Metrics::install()?)
    } else {
        None
    };
    let state = AppState::build(settings.clone(), metrics, shutdown.clone()).await?;
    let public_addr: SocketAddr = settings
        .server
        .bind
        .parse()
        .map_err(|error| Error::Config(format!("invalid server.bind: {error}")))?;
    let admin_addr: SocketAddr = settings
        .server
        .admin_bind
        .parse()
        .map_err(|error| Error::Config(format!("invalid server.admin_bind: {error}")))?;
    if public_addr == admin_addr {
        return Err(Error::Config(
            "server.bind and server.admin_bind must differ".to_owned(),
        ));
    }
    let public = crate::routes::router(state.clone());
    let admin = crate::routes::admin_router(state.clone());
    let public_listener = tokio::net::TcpListener::bind(public_addr).await?;
    let admin_listener = tokio::net::TcpListener::bind(admin_addr).await?;
    let ctrl_c = {
        let shutdown = shutdown.clone();
        tokio::spawn(async move { shutdown.wait_for_ctrl_c().await })
    };
    // Retention runs beside the listeners rather than inside a request: the windows belong to the schema, and a pass
    // that only happened when somebody visited a page would be a pass that never happened.
    let sweeper = {
        let state = state.clone();
        let shutdown = shutdown.clone();
        tokio::spawn(async move { crate::maintenance::run(state, shutdown).await })
    };
    tracing::info!(
        address = %public_addr,
        admin = %admin_addr,
        environment = ?settings.server.environment,
        "decay-web listening"
    );
    let public_shutdown = shutdown.clone();
    let admin_shutdown = shutdown.clone();
    let public_server = axum::serve(
        public_listener,
        public.into_make_service_with_connect_info::<SocketAddr>(),
    )
    .with_graceful_shutdown(async move { public_shutdown.wait().await });
    let admin_server = axum::serve(
        admin_listener,
        admin.into_make_service_with_connect_info::<SocketAddr>(),
    )
    .with_graceful_shutdown(async move { admin_shutdown.wait().await });
    let result = tokio::try_join!(public_server, admin_server);
    sweeper.abort();
    ctrl_c.abort();
    if let Some(db) = &state.db {
        db.close().await;
    }
    result.map(|_| ()).map_err(Error::Io)
}

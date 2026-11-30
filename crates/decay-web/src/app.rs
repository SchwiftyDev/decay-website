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
use crate::config::{EdgePolicy, Settings};
use crate::content::{EgressClient, EgressPolicy, MemoryModeration, ModerationQueue};
use crate::crypto::LocalKey;
use crate::data::avatar::{AvatarStore, Avatars, PgAvatars};
use crate::data::market::Market;
use crate::data::presence::{MemoryPresence, PgPresence, PresenceStore};
use crate::data::publish::TicketSigner;
use crate::data::publish_worker::PublishWorker;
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
    pub market: Arc<Market>,
    /// The page's only outbound fetcher (`R-DIRECTORY-FETCH`): a published directory URL, public names only, one
    /// resolution pinned, no redirects, and a byte and wall-clock budget.
    pub egress: Arc<EgressClient>,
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
    /// Account-keyed launch quotas (`R-RATE-KEYED`).
    pub exchange_quota: Arc<crate::play::ExchangeQuota>,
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
    /// The loopback publish worker (D28), which is the only process holding an R2 token. Absent on a deployment
    /// that moves no bytes, which is every test and a laptop with no bucket configured.
    pub publish_worker: Option<Arc<PublishWorker>>,
    /// Discord sign-in. Absent means the button is not offered and the routes refuse by name.
    pub discord: Option<Arc<DiscordOAuth>>,
    /// Wakes the site publisher after a write that changes a public page (I6). A publish is rendered immediately
    /// rather than at the next minute's tick, which is what keeps the edge's visibility inside D25's sixty seconds.
    pub site_refresh: Arc<tokio::sync::Notify>,
}

impl AppState {
    /// Build state from validated settings.
    #[allow(clippy::too_many_lines)]
    pub async fn build(
        settings: Settings,
        metrics: Option<Metrics>,
        shutdown: Shutdown,
    ) -> Result<Self> {
        // The issuer seed is read once, here, so a mistyped one is a refusal at boot rather than a 500 in front of the
        // first player who presses Play. Absent is a supported state - a deployment that does not sign handshakes -
        // and the minting route says so in one sentence rather than minting something no shard would accept.
        if let Err(error) = crate::auth::placement_token::shared_issuer() {
            return Err(Error::Config(error.to_owned()));
        }
        let clock = system_clock();
        let assets = Arc::new(AssetStore::load(Path::new(&settings.assets.static_dir))?);
        let asset_urls = Arc::new(AssetUrls::for_origin(&assets)?);
        let market = Arc::new(Market::new());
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
        let exchange_quota = Arc::new(crate::play::ExchangeQuota::new()?);
        // The page's one fetcher (`R-DIRECTORY-FETCH`). Any public name is allowed because the URL is published per
        // game by its creator, so a suffix list could not be written before the first directory existed; what
        // still holds is every property that makes the fetcher safe - https on 443, no credentials, no address, no
        // local name, one resolution whose every answer must be public, a connection pinned to that answer, no
        // redirects, a byte cap and a three-second budget.
        let egress = Arc::new(EgressClient::new(EgressPolicy::any_public_host(), Some(3))?);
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
        // The posture, not the key: `off` means there is no edge in front of this origin even if a secret is
        // configured, and `required` without one has already failed to parse rather than silently serving.
        let edge = match settings.security.edge_policy()? {
            EdgePolicy::Off => None,
            EdgePolicy::Enforce(key) => Some(Arc::new(EdgeSigner::new(key))),
        };
        let (presence_store, shard) = presence_state(db.as_ref(), &settings)?;
        let tickets = settings
            .security
            .publish_key()?
            .map(|key| Arc::new(TicketSigner::new(key)));
        let publish_worker = settings
            .security
            .publish_worker_url
            .as_deref()
            .map(PublishWorker::new)
            .transpose()?
            .map(Arc::new);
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
            market,
            egress,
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
            exchange_quota,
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
            publish_worker,
            discord,
            site_refresh: Arc::new(tokio::sync::Notify::new()),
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
    serve_until(settings, Shutdown::new()).await
}

/// Serve until `shutdown` is triggered.
///
/// The console binary owns its own signal, and a Windows service cannot: the Service Control Manager's stop is not a
/// `CTRL_C`, so the host that owns the SCM conversation creates the signal and triggers it on `Stop`/`Shutdown`. Everything
/// else - the listeners, the sweeper, the close of the pool - is the same code, which is why this is the body of `serve`
/// rather than a second implementation.
pub async fn serve_until(settings: Settings, shutdown: Shutdown) -> Result<()> {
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
    // The worker that moves published bytes is the one process the origin can supervise, and it is supervised here
    // rather than by the SCM: a second service would need its own recovery policy, its own environment file and its own
    // reason to be up when the origin is down, and none of those is a thing this deployment wants.
    let supervisor = match settings
        .security
        .publish_worker_command
        .as_deref()
        .filter(|line| !line.trim().is_empty())
    {
        Some(line) => {
            let url = settings
                .security
                .publish_worker_url
                .as_deref()
                .ok_or_else(|| {
                    Error::Config(
                        "security.publish_worker_command needs security.publish_worker_url"
                            .to_owned(),
                    )
                })?;
            let supervisor =
                crate::publish_supervisor::Supervisor::new(line, url).map_err(Error::Config)?;
            tracing::info!(line = %crate::publish_supervisor::describe(&supervisor), "publish worker supervision");
            Some(tokio::spawn(Arc::clone(&supervisor).run(shutdown.clone())))
        }
        None => None,
    };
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
    // The site's pages are objects, so a publish is only visible once they are written. This loop re-renders the tree and
    // hands it to the publish worker; it is idle without a database or a worker, which is every test and a laptop.
    let site = {
        let state = state.clone();
        let shutdown = shutdown.clone();
        tokio::spawn(async move { crate::site_publish::run(state, shutdown).await })
    };
    // The edge posture is a boot fact, not a per-request log: an operator who cannot tell whether unsigned
    // requests are trusted has no way to know whether the Worker is in front of this origin, and `off` on a public
    // name is the difference between a deployment and a door.
    tracing::info!(
        mode = settings.security.edge_mode.as_str(),
        enforcing = state.edge.is_some(),
        "edge signature posture"
    );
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
    site.abort();
    ctrl_c.abort();
    if let Some(supervisor) = supervisor {
        shutdown.trigger();
        supervisor.abort();
    }
    if let Some(db) = &state.db {
        db.close().await;
    }
    result.map(|_| ()).map_err(Error::Io)
}

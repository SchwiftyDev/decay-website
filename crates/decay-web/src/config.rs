//! Strict configuration.
//!
//! Unknown TOML keys, unknown `DECAY_*` environment variables and platform key
//! material are hard errors. Production refuses to start without HTTPS,
//! Postgres and a CSRF key. There is no "permissive" mode.
//!
//! @requirements F-01, F-22

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::net::SocketAddr;
use std::path::Path;

use ipnet::IpNet;

use crate::time::Clock;
use secrecy::{ExposeSecret, SecretString};
use serde::Deserialize;

use crate::crypto::LocalKey;
use crate::error::{Error, Result};

/// Supported configuration schema version.
pub const SCHEMA_VERSION: u32 = 1;

/// Deployment environment.
#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq)]
#[serde(rename_all = "lowercase")]
pub enum Environment {
    /// Local development.
    Development,
    /// Automated tests.
    Test,
    /// Public production.
    Production,
}

impl Environment {
    /// True only for public production.
    #[must_use]
    pub const fn is_production(self) -> bool {
        matches!(self, Self::Production)
    }
}

/// Log rendering format.
#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq)]
#[serde(rename_all = "lowercase")]
pub enum LogFormat {
    /// Human-readable lines for a terminal.
    Pretty,
    /// Structured JSON lines for a collector.
    Json,
}

/// Kill-switch desired state.
#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq)]
#[serde(rename_all = "lowercase")]
pub enum SwitchState {
    /// The feature is enabled.
    On,
    /// The feature is disabled.
    Off,
}

/// A non-code lever with a mandatory expiry.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct KillSwitchConfig {
    /// Stable lever name.
    pub name: String,
    /// Desired state while the lever is active.
    pub state: SwitchState,
    /// Unix seconds after which the switch is invalid and the process refuses
    /// to start. This prevents permanent shadow configuration.
    pub expires_at_unix: i64,
}

/// Top-level configuration.
#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Settings {
    /// Schema version. Must equal [`SCHEMA_VERSION`].
    pub schema_version: u32,
    /// Listener and public URL.
    pub server: ServerConfig,
    /// Web-owned Postgres.
    pub database: DatabaseConfig,
    /// Sessions, CSRF, limits.
    pub security: SecurityConfig,
    /// Logging and metrics.
    pub telemetry: TelemetryConfig,
    /// Locale defaults.
    pub i18n: I18nConfig,
    /// Static asset source.
    pub assets: AssetsConfig,
    /// Product surface enablement and kill switches.
    pub features: FeaturesConfig,
    /// Cloudflare allowance table, when the origin is expected to meter.
    pub budget: Option<BudgetConfig>,
    /// Sign-in providers other than a password.
    #[serde(default)]
    pub auth: Option<AuthConfig>,
    /// Where a launcher asks for a seat, when this deployment places through a host authority.
    ///
    /// Absent means the origin names no authority and the launcher must know its own destination (a LAN game, a
    /// shard a person runs by hand). Present means the exchange hands every launch the endpoint to ask, which is the
    /// whole of "a creator hosts their world and the site only says where it is": the origin holds no seat, mints no
    /// ticket, and the creator's gateway does both.
    #[serde(default)]
    pub authority: Option<AuthorityConfig>,
    /// Development-only fault injection: exact request paths that answer 503. Empty in every
    /// deployment, and production refuses to load a configuration that sets it.
    #[serde(default)]
    pub fault_paths: Vec<String>,
}

/// The host authority a launcher is told to ask (`R-AUTHORITY`).
#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AuthorityConfig {
    /// What kind of authority it is. Only `gateway` can be named here: `local` is the game hosting itself, which the
    /// site cannot describe for a machine it has never seen, and `origin` is a deployment where the site itself places,
    /// which would put metered CPU in the trust path this whole design avoids.
    pub kind: AuthorityKind,
    /// `a.b.c.d:port`, the one spelling `protocol/join_file.h` accepts on the other side. No scheme, no path, no name:
    /// a name would be a second resolver, and the launcher has none.
    pub url: String,
}

/// The authority kinds a deployment may name today.
#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum AuthorityKind {
    /// A creator's gateway: it decides placement and mints the ticket.
    Gateway,
}

/// External sign-in providers.
#[derive(Clone, Debug, Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AuthConfig {
    /// Discord OAuth. Absent means the button is not offered.
    #[serde(default)]
    pub discord: Option<DiscordConfig>,
}

/// A Discord OAuth client.
#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DiscordConfig {
    /// OAuth client id.
    pub client_id: String,
    /// OAuth client secret.
    pub client_secret: SecretString,
    /// The redirect URI registered with Discord.
    pub redirect_uri: String,
    /// Authorization endpoint.
    #[serde(default = "default_discord_authorize")]
    pub authorize_url: String,
    /// Token endpoint.
    #[serde(default = "default_discord_token")]
    pub token_url: String,
    /// Userinfo endpoint.
    #[serde(default = "default_discord_userinfo")]
    pub userinfo_url: String,
}

fn default_discord_authorize() -> String {
    "https://discord.com/oauth2/authorize".to_owned()
}

fn default_discord_token() -> String {
    "https://discord.com/api/oauth2/token".to_owned()
}

fn default_discord_userinfo() -> String {
    "https://discord.com/api/users/@me".to_owned()
}

/// Listener and public URL configuration.
#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ServerConfig {
    /// Deployment environment.
    pub environment: Environment,
    /// Public listener address.
    pub bind: String,
    /// Admin listener address. It must not equal `bind`.
    pub admin_bind: String,
    /// Canonical public origin. HTTPS is mandatory in production.
    pub base_url: String,
    /// Whether a trusted reverse proxy is the immediate peer.
    pub behind_proxy: bool,
    /// CIDR ranges allowed to supply the forwarded client address.
    pub trusted_proxies: Vec<String>,
}

/// Postgres configuration.
#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DatabaseConfig {
    /// Connection URL. Empty means "not configured" outside production.
    pub url: Option<SecretString>,
    /// Pool size.
    pub max_connections: u32,
    /// Seconds to wait for a pooled connection.
    pub acquire_timeout_secs: u64,
    /// Statement timeout applied on every connection.
    pub statement_timeout_ms: u64,
}

impl DatabaseConfig {
    /// The non-empty database URL, if configured.
    #[must_use]
    pub fn url(&self) -> Option<&str> {
        self.url
            .as_ref()
            .map(ExposeSecret::expose_secret)
            .filter(|value| !value.trim().is_empty())
    }

    /// Whether Postgres is configured.
    #[must_use]
    pub fn is_configured(&self) -> bool {
        self.url().is_some()
    }
}

/// Whether this deployment sits behind the router Worker (`R-EDGE-SIGNATURE`).
///
/// The mode is the setting, not the presence of a key. A self-hosted origin has no Worker to sign with, and that
/// has to be said rather than inferred from an empty variable: otherwise one absence means "no edge yet" on a
/// laptop and "the door is open" on a server, and the operator of the second cannot tell which they got.
#[derive(Clone, Copy, Debug, Default, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum EdgeMode {
    /// Enforce when a key is configured; serve unsigned requests when none is, and say so at boot.
    #[default]
    Auto,
    /// An edge signs this origin's requests, so a missing key is a misconfiguration rather than a choice.
    Required,
    /// There is no edge in front of this origin; every request is trusted.
    Off,
}

impl EdgeMode {
    /// The spelling the environment and the boot line use.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Auto => "auto",
            Self::Required => "required",
            Self::Off => "off",
        }
    }
}

/// The resolved edge posture, after the mode and the key have been read together.
pub enum EdgePolicy {
    /// No edge in front of this origin; unsigned dynamic requests are served.
    Off,
    /// Every dynamic request must carry a signature made with this key.
    Enforce(LocalKey),
}

impl std::fmt::Debug for EdgePolicy {
    /// Names the posture without printing the key: the enum reaches logs and test failures, and a secret in a
    /// log line is a secret that has left the file `R-SECRETS-LOCAL` keeps it in.
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Off => formatter.write_str("Off"),
            Self::Enforce(_) => formatter.write_str("Enforce(<key>)"),
        }
    }
}

/// Sessions, CSRF and request limits.
#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SecurityConfig {
    /// Session lifetime in seconds.
    pub session_ttl_secs: i64,
    /// Session cache lifetime in seconds. Must be at most the session lifetime.
    pub session_cache_ttl_secs: i64,
    /// Maximum cached sessions per process.
    pub session_cache_capacity: usize,
    /// CSRF token lifetime.
    pub csrf_ttl_secs: i64,
    /// Web-local CSRF signing key. This is never a platform signing key.
    pub csrf_key: Option<SecretString>,
    /// Shared secret the router Worker signs dynamic requests with (P2).
    #[serde(default)]
    pub edge_hmac_key: Option<SecretString>,
    /// How this deployment relates to its edge. `auto` follows the key; `required` refuses to start without one;
    /// `off` says there is no edge even if a key is present. See [`EdgeMode`].
    #[serde(default)]
    pub edge_mode: EdgeMode,
    /// Shared secret a shard signs presence batches with (A5). Absent disables ingestion; writes answer 503 rather
    /// than accepting unauthenticated claims.
    #[serde(default)]
    pub presence_hmac_key: Option<SecretString>,
    /// Web-local key that signs publish tickets (A7). Absent disables publish starts; it is never a platform key and
    /// never an R2 token.
    #[serde(default)]
    pub publish_hmac_key: Option<SecretString>,
    /// The loopback address of the publish worker, which is the only process holding an R2 token (D28).
    ///
    /// Absent means this deployment cannot move bytes: a ticket still mints and a reservation still claims, and the
    /// upload route answers 503 rather than pretending it stored something. Present means the origin reaches the
    /// worker over the loopback interface and nowhere else.
    #[serde(default)]
    pub publish_worker_url: Option<String>,
    /// The worker's command line, when this origin is the thing that keeps it alive.
    ///
    /// Absent means an operator (or a drill) starts the worker; present means the origin starts it, polls its
    /// `/healthz` and restarts it after a failure, so a publish route does not stay down until somebody notices. The words
    /// are split by the supervisor's own parser, not by a shell: quotes group a path with spaces and nothing else is
    /// interpreted.
    #[serde(default)]
    pub publish_worker_command: Option<String>,
    /// The release public key (64 lowercase hex) a published manifest's signature is checked against.
    ///
    /// Public material, not a secret: it is the same key a release launcher compiles in. Absent means the site
    /// records a signature without checking it, and the launcher's own anchor stays the only verifier.
    #[serde(default)]
    pub release_anchor: Option<String>,
    /// Whole-request timeout.
    pub request_timeout_secs: u64,
    /// Maximum request body accepted by default.
    pub max_body_bytes: usize,
    /// Maximum concurrent in-flight requests before shedding.
    pub concurrency_limit: usize,
    /// Per-key sustained requests per minute.
    pub rate_limit_per_minute: u32,
    /// Per-key burst capacity.
    pub rate_limit_burst: u32,
    /// Header used by the trusted proxy for the client address.
    pub trusted_proxy_header: String,
}

impl SecurityConfig {
    /// Parse the web-local CSRF key.
    pub fn csrf_key(&self) -> Result<Option<LocalKey>> {
        self.csrf_key
            .as_ref()
            .map(|secret| LocalKey::parse_encoded(secret.expose_secret()))
            .transpose()
    }

    /// The resolved edge posture: the mode decides, and the key is only what it enforces with.
    ///
    /// `required` without a key is an error here rather than a surprise at the first request, because the mode is
    /// a statement that something signs this origin's traffic and an unenforced one is the state the ruling exists
    /// to end. `off` wins over a configured key, so "there is no edge here" cannot be overwritten by a leftover
    /// secret in the environment.
    pub fn edge_policy(&self) -> Result<EdgePolicy> {
        let key = self.edge_key()?;
        match (self.edge_mode, key) {
            // Both spellings of "no edge": `off` says it even when a key exists, and `auto` without one follows
            // the absence. `required` is the only mode that refuses (below), which is the whole point of it.
            (EdgeMode::Off, _) | (EdgeMode::Auto, None) => Ok(EdgePolicy::Off),
            (_, Some(key)) => Ok(EdgePolicy::Enforce(key)),
            (EdgeMode::Required, None) => Err(Error::Config(
                "security.edge_mode = required needs security.edge_hmac_key (or DECAY_EDGE_HMAC_KEY): the \
                 mode says an edge signs this origin's requests, so a missing key is a misconfiguration, not \
                 'there is no edge' (say security.edge_mode = \"off\" for that)"
                    .to_owned(),
            )),
        }
    }

    /// Parse the edge signature secret. Empty is absent, not a zero key.
    pub fn edge_key(&self) -> Result<Option<LocalKey>> {
        self.edge_hmac_key
            .as_ref()
            .map(|secret| secret.expose_secret().trim())
            .filter(|value| !value.is_empty())
            .map(LocalKey::parse_encoded)
            .transpose()
    }

    /// Parse the shard presence secret. Empty is absent, and absent disables ingestion.
    pub fn presence_key(&self) -> Result<Option<LocalKey>> {
        self.presence_hmac_key
            .as_ref()
            .map(|secret| secret.expose_secret().trim())
            .filter(|value| !value.is_empty())
            .map(LocalKey::parse_encoded)
            .transpose()
    }

    /// Parse the publish ticket secret. Empty is absent, and absent disables ticket minting.
    pub fn publish_key(&self) -> Result<Option<LocalKey>> {
        self.publish_hmac_key
            .as_ref()
            .map(|secret| secret.expose_secret().trim())
            .filter(|value| !value.is_empty())
            .map(LocalKey::parse_encoded)
            .transpose()
    }
}

/// Telemetry configuration.
#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TelemetryConfig {
    /// Log format.
    pub log_format: LogFormat,
    /// Whether the admin listener exposes Prometheus metrics.
    pub metrics_enabled: bool,
}

/// Internationalization configuration.
#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct I18nConfig {
    /// Default BCP-47 language tag.
    pub default_locale: String,
    /// Enable pseudo-localization for screenshots and CI.
    pub pseudo_locale: bool,
}

/// Static asset configuration.
#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AssetsConfig {
    /// Directory containing `tokens.css`, `site.css` and translations.
    pub static_dir: String,
}

/// Surface enablement and non-code levers.
#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FeaturesConfig {
    /// Product surfaces to mount. Names are validated by the route registry.
    pub surfaces: Vec<String>,
    /// Time-bounded kill switches.
    pub kill_switches: Vec<KillSwitchConfig>,
}

/// The budget gate's source of truth.
#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BudgetConfig {
    /// Path to the Cloudflare allowance table the deploy guard also reads.
    /// Absent means the gate is not configured, which refuses metered writes.
    pub cloudflare_toml: String,
}

impl Settings {
    /// Load, apply environment overrides and validate.
    pub fn load(path: &Path) -> Result<Self> {
        let text = fs::read_to_string(path)
            .map_err(|error| Error::Config(format!("cannot read {}: {error}", path.display())))?;
        let mut settings: Self = toml::from_str(&text)
            .map_err(|error| Error::Config(format!("invalid {}: {error}", path.display())))?;
        let env: BTreeMap<String, String> = std::env::vars().collect();
        settings.apply_env(&env)?;
        settings.validate_at(crate::time::SystemClock::new().unix_secs())?;
        Ok(settings)
    }

    /// Parse TOML and validate a fixed time. Used by tests and `check-config`.
    pub fn from_toml_at(text: &str, now_unix: i64) -> Result<Self> {
        let settings: Self = toml::from_str(text)
            .map_err(|error| Error::Config(format!("invalid TOML: {error}")))?;
        settings.validate_at(now_unix)?;
        Ok(settings)
    }

    /// Apply the explicit environment allowlist and reject everything else.
    ///
    // One row per allowed variable is the allowlist's point: a table read top to bottom is auditable in a way that a
    // clever dispatch is not.
    #[allow(clippy::too_many_lines)]
    pub fn apply_env(&mut self, env: &BTreeMap<String, String>) -> Result<()> {
        const ALLOWED: &[&str] = &[
            "DECAY_CONFIG",
            "DECAY_DATABASE_URL",
            "DECAY_CSRF_KEY",
            "DECAY_BASE_URL",
            "DECAY_SERVER_BIND",
            "DECAY_ADMIN_BIND",
            "DECAY_ENVIRONMENT",
            "DECAY_LOG_FORMAT",
            "DECAY_STATIC_DIR",
            "DECAY_EDGE_HMAC_KEY",
            "DECAY_EDGE_MODE",
            "DECAY_PRESENCE_KEY",
            "DECAY_PUBLISH_KEY",
            "DECAY_PUBLISH_WORKER_URL",
            "DECAY_PUBLISH_WORKER_COMMAND",
            "DECAY_RELEASE_ANCHOR",
            "DECAY_FAULT_PATHS",
        ];

        for key in env.keys().filter(|key| key.starts_with("DECAY_")) {
            if !ALLOWED.contains(&key.as_str()) {
                if looks_like_platform_key_material(key) {
                    return Err(Error::Config(format!(
                        "refusing to load {key}: the web role must never hold platform signing keys"
                    )));
                }
                return Err(Error::Config(format!(
                    "unknown environment variable {key}; add it to the allowlist with a spec change"
                )));
            }
        }

        if let Some(value) = non_empty(env, "DECAY_DATABASE_URL") {
            self.database.url = Some(SecretString::from(value.to_owned()));
        }
        if let Some(value) = non_empty(env, "DECAY_CSRF_KEY") {
            self.security.csrf_key = Some(SecretString::from(value.to_owned()));
        }
        if let Some(value) = non_empty(env, "DECAY_BASE_URL") {
            value.clone_into(&mut self.server.base_url);
        }
        if let Some(value) = non_empty(env, "DECAY_SERVER_BIND") {
            value.clone_into(&mut self.server.bind);
        }
        if let Some(value) = non_empty(env, "DECAY_ADMIN_BIND") {
            value.clone_into(&mut self.server.admin_bind);
        }
        if let Some(value) = non_empty(env, "DECAY_ENVIRONMENT") {
            self.server.environment = match value {
                "development" => Environment::Development,
                "test" => Environment::Test,
                "production" => Environment::Production,
                other => {
                    return Err(Error::Config(format!(
                        "DECAY_ENVIRONMENT must be development, test or production, got {other}"
                    )));
                }
            };
        }
        if let Some(value) = non_empty(env, "DECAY_LOG_FORMAT") {
            self.telemetry.log_format = match value {
                "pretty" => LogFormat::Pretty,
                "json" => LogFormat::Json,
                other => {
                    return Err(Error::Config(format!(
                        "DECAY_LOG_FORMAT must be pretty or json, got {other}"
                    )));
                }
            };
        }
        if let Some(value) = non_empty(env, "DECAY_STATIC_DIR") {
            value.clone_into(&mut self.assets.static_dir);
        }
        if let Some(value) = non_empty(env, "DECAY_EDGE_HMAC_KEY") {
            self.security.edge_hmac_key = Some(value.to_owned().into());
        }
        if let Some(value) = non_empty(env, "DECAY_EDGE_MODE") {
            self.security.edge_mode = match value {
                "auto" => EdgeMode::Auto,
                "required" => EdgeMode::Required,
                "off" => EdgeMode::Off,
                other => {
                    return Err(Error::Config(format!(
                        "DECAY_EDGE_MODE must be auto, required or off, got {other}"
                    )));
                }
            };
        }
        if let Some(value) = non_empty(env, "DECAY_PRESENCE_KEY") {
            self.security.presence_hmac_key = Some(value.to_owned().into());
        }
        if let Some(value) = non_empty(env, "DECAY_PUBLISH_KEY") {
            self.security.publish_hmac_key = Some(value.to_owned().into());
        }
        if let Some(value) = non_empty(env, "DECAY_PUBLISH_WORKER_URL") {
            self.security.publish_worker_url = Some(value.to_owned());
        }
        if let Some(value) = non_empty(env, "DECAY_PUBLISH_WORKER_COMMAND") {
            self.security.publish_worker_command = Some(value.to_owned());
        }
        if let Some(value) = non_empty(env, "DECAY_RELEASE_ANCHOR") {
            self.security.release_anchor = Some(value.to_owned());
        }
        if let Some(value) = non_empty(env, "DECAY_FAULT_PATHS") {
            self.fault_paths = value
                .split(',')
                .map(|path| path.trim().to_owned())
                .filter(|path| !path.is_empty())
                .collect();
        }
        Ok(())
    }

    /// Validate every invariant that does not need the network.
    pub fn validate_at(&self, now_unix: i64) -> Result<()> {
        if self.schema_version != SCHEMA_VERSION {
            return Err(Error::Config(format!(
                "schema_version must be {SCHEMA_VERSION}, got {}",
                self.schema_version
            )));
        }
        self.validate_server()?;
        self.validate_authority()?;
        self.validate_database()?;
        self.validate_security()?;
        self.validate_features(now_unix)?;
        if self.server.environment.is_production() {
            self.validate_production()?;
        }
        Ok(())
    }

    fn validate_server(&self) -> Result<()> {
        let bind: SocketAddr = self
            .server
            .bind
            .parse()
            .map_err(|error| Error::Config(format!("server.bind is invalid: {error}")))?;
        let admin: SocketAddr = self
            .server
            .admin_bind
            .parse()
            .map_err(|error| Error::Config(format!("server.admin_bind is invalid: {error}")))?;
        if bind == admin {
            return Err(Error::Config(
                "server.admin_bind must differ from server.bind".to_owned(),
            ));
        }
        let base = url::Url::parse(&self.server.base_url)
            .map_err(|error| Error::Config(format!("server.base_url is invalid: {error}")))?;
        if !matches!(base.scheme(), "http" | "https") {
            return Err(Error::Config(
                "server.base_url must use http or https".to_owned(),
            ));
        }
        if !base.username().is_empty() || base.password().is_some() {
            return Err(Error::Config(
                "server.base_url must not contain credentials".to_owned(),
            ));
        }
        if base.host_str().is_none() {
            return Err(Error::Config("server.base_url has no host".to_owned()));
        }
        if !base.path().is_empty() && base.path() != "/" {
            return Err(Error::Config(
                "server.base_url must be an origin, without a path".to_owned(),
            ));
        }
        if base.query().is_some() || base.fragment().is_some() {
            return Err(Error::Config(
                "server.base_url must not contain a query or fragment".to_owned(),
            ));
        }
        if self.server.behind_proxy && self.server.trusted_proxies.is_empty() {
            return Err(Error::Config(
                "server.trusted_proxies must be non-empty when behind_proxy is true".to_owned(),
            ));
        }
        if !self.server.behind_proxy && !self.server.trusted_proxies.is_empty() {
            return Err(Error::Config(
                "server.trusted_proxies is set but behind_proxy is false".to_owned(),
            ));
        }
        for network in &self.server.trusted_proxies {
            let network: IpNet = network.parse().map_err(|error| {
                Error::Config(format!("server.trusted_proxies entry is invalid: {error}"))
            })?;
            if network.prefix_len() == 0 {
                return Err(Error::Config(
                    "server.trusted_proxies must not contain 0.0.0.0/0 or ::/0".to_owned(),
                ));
            }
        }
        Ok(())
    }

    fn validate_authority(&self) -> Result<()> {
        let Some(authority) = self.authority.as_ref() else {
            return Ok(());
        };
        if !is_ipv4_endpoint(&authority.url) {
            return Err(Error::Config(format!(
                "authority.url must be an IPv4 literal with a port, got {}",
                authority.url
            )));
        }
        Ok(())
    }

    fn validate_database(&self) -> Result<()> {
        if !(1..=1024).contains(&self.database.max_connections) {
            return Err(Error::Config(
                "database.max_connections must be 1 to 1024".to_owned(),
            ));
        }
        if !(1..=60).contains(&self.database.acquire_timeout_secs) {
            return Err(Error::Config(
                "database.acquire_timeout_secs must be 1 to 60".to_owned(),
            ));
        }
        if !(100..=60_000).contains(&self.database.statement_timeout_ms) {
            return Err(Error::Config(
                "database.statement_timeout_ms must be 100 to 60000".to_owned(),
            ));
        }
        Ok(())
    }

    fn validate_security(&self) -> Result<()> {
        let security = &self.security;
        if !(300..=2_592_000).contains(&security.session_ttl_secs) {
            return Err(Error::Config(
                "security.session_ttl_secs must be 300 to 2592000".to_owned(),
            ));
        }
        if !(0..=300).contains(&security.session_cache_ttl_secs) {
            return Err(Error::Config(
                "security.session_cache_ttl_secs must be 0 to 300".to_owned(),
            ));
        }
        if security.session_cache_ttl_secs > security.session_ttl_secs {
            return Err(Error::Config(
                "security.session_cache_ttl_secs must not exceed the session lifetime".to_owned(),
            ));
        }
        if !(1..=1_000_000).contains(&security.session_cache_capacity) {
            return Err(Error::Config(
                "security.session_cache_capacity must be 1 to 1000000".to_owned(),
            ));
        }
        if !(60..=86_400).contains(&security.csrf_ttl_secs) {
            return Err(Error::Config(
                "security.csrf_ttl_secs must be 60 to 86400".to_owned(),
            ));
        }
        if !(1..=60).contains(&security.request_timeout_secs) {
            return Err(Error::Config(
                "security.request_timeout_secs must be 1 to 60".to_owned(),
            ));
        }
        if !(1024..=16_777_216).contains(&security.max_body_bytes) {
            return Err(Error::Config(
                "security.max_body_bytes must be 1024 to 16777216".to_owned(),
            ));
        }
        if !(1..=100_000).contains(&security.concurrency_limit) {
            return Err(Error::Config(
                "security.concurrency_limit must be 1 to 100000".to_owned(),
            ));
        }
        if !(1..=10_000).contains(&security.rate_limit_per_minute) {
            return Err(Error::Config(
                "security.rate_limit_per_minute must be 1 to 10000".to_owned(),
            ));
        }
        if !(1..=10_000).contains(&security.rate_limit_burst) {
            return Err(Error::Config(
                "security.rate_limit_burst must be 1 to 10000".to_owned(),
            ));
        }
        if security.trusted_proxy_header != "x-forwarded-for" {
            return Err(Error::Config(
                "security.trusted_proxy_header must be x-forwarded-for".to_owned(),
            ));
        }
        let _ = security.csrf_key()?;
        // The posture, not the key: `required` without a key is refused in every environment, and `off` with one
        // is the operator's answer rather than a parse failure.
        let _ = security.edge_policy()?;
        let _ = security.presence_key()?;
        let _ = security.publish_key()?;
        // The anchor is public material, but it is still a fixed shape: a typo that stored 63 characters would sit
        // in the tree looking configured while every manifest check refused for the wrong reason.
        if let Some(anchor) = security.release_anchor.as_deref().map(str::trim)
            && (anchor.len() != 64
                || !anchor
                    .bytes()
                    .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte)))
        {
            return Err(Error::Config(
                "security.release_anchor must be 64 lowercase hex characters".to_owned(),
            ));
        }
        // The worker's address is validated by the client that uses it, so there is one grammar rather than two.
        if let Some(base) = security.publish_worker_url.as_deref() {
            let _ = crate::data::publish_worker::PublishWorker::new(base)?;
        }
        // A command without an address is a worker nothing would talk to: it would be started, health-checked and
        // restarted beside an origin whose uploads still answer "no worker configured". Refused at boot rather than
        // discovered as a route that never works.
        if security
            .publish_worker_command
            .as_deref()
            .is_some_and(|line| !line.trim().is_empty())
            && security.publish_worker_url.is_none()
        {
            return Err(Error::Config(
                "security.publish_worker_command needs security.publish_worker_url: the origin supervises the worker \
                 it talks to, not one beside it"
                    .to_owned(),
            ));
        }
        Ok(())
    }

    fn validate_features(&self, now_unix: i64) -> Result<()> {
        let mut surfaces = BTreeSet::new();
        for surface in &self.features.surfaces {
            let normalized = surface.trim().to_ascii_lowercase();
            if normalized.is_empty() {
                return Err(Error::Config(
                    "features.surfaces must not contain an empty name".to_owned(),
                ));
            }
            if !surfaces.insert(normalized) {
                return Err(Error::Config(format!(
                    "features.surfaces contains a duplicate: {surface}"
                )));
            }
        }
        let mut switches = BTreeSet::new();
        for switch in &self.features.kill_switches {
            if switch.name.trim().is_empty() || switch.name.len() > 64 {
                return Err(Error::Config(
                    "each kill switch needs a name of 1 to 64 characters".to_owned(),
                ));
            }
            if !switches.insert(switch.name.clone()) {
                return Err(Error::Config(format!(
                    "duplicate kill switch: {}",
                    switch.name
                )));
            }
            if switch.expires_at_unix <= now_unix {
                return Err(Error::Config(format!(
                    "kill switch {} is expired; every switch must have a future expiry",
                    switch.name
                )));
            }
        }
        Ok(())
    }

    fn validate_production(&self) -> Result<()> {
        if !self.server.base_url.starts_with("https://") {
            return Err(Error::Config(
                "production requires an https server.base_url".to_owned(),
            ));
        }
        if !self.database.is_configured() {
            return Err(Error::Config(
                "production requires database.url (or DECAY_DATABASE_URL)".to_owned(),
            ));
        }
        if self.security.csrf_key()?.is_none() {
            return Err(Error::Config(
                "production requires security.csrf_key (or DECAY_CSRF_KEY)".to_owned(),
            ));
        }
        // A production origin behind the Worker enforces; a self-hosted one says so with `off` and is trusted by
        // construction. What production does not accept is leaving the question unanswered: `auto` with no key
        // means "not yet" on a laptop and would mean "trust everything" here.
        let edge = self.security.edge_policy()?;
        if matches!(edge, EdgePolicy::Off) && self.security.edge_mode != EdgeMode::Off {
            return Err(Error::Config(
                "production requires an edge posture: security.edge_hmac_key (or DECAY_EDGE_HMAC_KEY) so the \
                 origin refuses requests that did not come through the router Worker, or an explicit \
                 security.edge_mode = \"off\" saying this origin has no edge in front of it"
                    .to_owned(),
            ));
        }
        if !self.fault_paths.is_empty() {
            return Err(Error::Config(
                "production refuses fault_paths (or DECAY_FAULT_PATHS): fault injection is the development \
                 lane's switch and must never be armed in a deployment"
                    .to_owned(),
            ));
        }
        if self.telemetry.log_format != LogFormat::Json {
            return Err(Error::Config("production requires JSON logs".to_owned()));
        }
        if self.i18n.pseudo_locale {
            return Err(Error::Config(
                "production must not enable pseudo-localization".to_owned(),
            ));
        }
        let admin: SocketAddr = self
            .server
            .admin_bind
            .parse()
            .map_err(|error| Error::Config(format!("server.admin_bind is invalid: {error}")))?;
        if !admin.ip().is_loopback() {
            return Err(Error::Config(
                "production admin listener must bind to loopback; run the admin role separately"
                    .to_owned(),
            ));
        }
        Ok(())
    }

    /// Parse trusted proxy networks once at startup.
    pub fn trusted_proxy_networks(&self) -> Result<Vec<IpNet>> {
        self.server
            .trusted_proxies
            .iter()
            .map(|network| {
                network.parse().map_err(|error| {
                    Error::Config(format!("invalid trusted proxy network: {error}"))
                })
            })
            .collect()
    }
}

fn non_empty<'a>(env: &'a BTreeMap<String, String>, key: &str) -> Option<&'a str> {
    env.get(key)
        .map(String::as_str)
        .map(str::trim)
        .filter(|value| !value.is_empty())
}

/// `a.b.c.d:port`, the one spelling `protocol/join_file.h` accepts: a literal with a port, no scheme, no path, no name.
///
/// Written here rather than reusing the URL parser because a URL accepts `gateway.example:40841` and an empty port,
/// and a configuration this role boots with has to be one the launcher's own parser will take - a typo that starts the
/// site and is refused by every launcher is the failure mode that takes an afternoon to find.
fn is_ipv4_endpoint(text: &str) -> bool {
    let Some((host, port)) = text.rsplit_once(':') else {
        return false;
    };
    if port.is_empty() || port.len() > 5 || !port.bytes().all(|byte| byte.is_ascii_digit()) {
        return false;
    }
    let Ok(port) = port.parse::<u16>() else {
        return false;
    };
    port != 0 && host.parse::<std::net::Ipv4Addr>().is_ok()
}

fn looks_like_platform_key_material(key: &str) -> bool {
    let upper = key.to_ascii_uppercase();
    [
        "SIGNING",
        "PRIVATE",
        "SEED",
        "MNEMONIC",
        "NOTARY",
        "JOIN_TOKEN_KEY",
    ]
    .iter()
    .any(|needle| upper.contains(needle))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn development_toml() -> String {
        include_str!("../../../config/development.toml").to_owned()
    }

    fn production_toml() -> String {
        let mut settings = development_toml();
        settings = settings.replace(
            "environment = \"development\"",
            "environment = \"production\"",
        );
        settings = settings.replace(
            "base_url = \"http://127.0.0.1:8080\"",
            "base_url = \"https://decay.example\"",
        );
        settings = settings.replace("log_format = \"pretty\"", "log_format = \"json\"");
        settings
    }

    #[test]
    fn f01_rejects_unknown_config_keys() {
        let text = format!("{}\nunexpected_key = true\n", development_toml());
        let error = Settings::from_toml_at(&text, 1_700_000_000).unwrap_err();
        assert!(error.to_string().contains("unknown field"));
    }

    #[test]
    fn f01_production_requires_database() {
        let text = production_toml();
        let error = Settings::from_toml_at(&text, 1_700_000_000).unwrap_err();
        assert!(error.to_string().contains("database.url"));
    }

    #[test]
    fn f01_production_requires_https_and_csrf_key() {
        let text = production_toml()
            .replace("https://decay.example", "http://decay.example")
            .replace("url = \"\"", "url = \"postgres://example/db\"");
        let error = Settings::from_toml_at(&text, 1_700_000_000).unwrap_err();
        assert!(error.to_string().contains("https"));
    }

    #[test]
    fn f01_rejects_signing_key_material() {
        let mut settings: Settings =
            toml::from_str(&development_toml()).expect("development config parses");
        let mut env = BTreeMap::new();
        env.insert(
            "DECAY_PLATFORM_SIGNING_KEY".to_owned(),
            "not-allowed".to_owned(),
        );
        let error = settings.apply_env(&env).unwrap_err();
        assert!(error.to_string().contains("platform signing keys"));

        let text = format!("{}\nsigning_key = \"nope\"\n", development_toml());
        assert!(Settings::from_toml_at(&text, 1_700_000_000).is_err());
    }

    #[test]
    fn f22_web_has_no_private_key_config() {
        let mut settings: Settings =
            toml::from_str(&development_toml()).expect("development config parses");
        let mut env = BTreeMap::new();
        env.insert("DECAY_NOTARY_PRIVATE_KEY".to_owned(), "nope".to_owned());
        assert!(settings.apply_env(&env).is_err());
        let mut env = BTreeMap::new();
        env.insert("DECAY_TYPO".to_owned(), "nope".to_owned());
        assert!(settings.apply_env(&env).is_err());
    }

    #[test]
    fn f18_expired_kill_switch_is_rejected() {
        let mut settings: Settings =
            toml::from_str(&development_toml()).expect("development config parses");
        settings.features.kill_switches.push(KillSwitchConfig {
            name: "browse".to_owned(),
            state: SwitchState::Off,
            expires_at_unix: 1_000,
        });
        let error = settings.validate_at(2_000).unwrap_err();
        assert!(error.to_string().contains("expired"));
    }

    #[test]
    fn authority_is_a_literal_endpoint_or_absent() {
        let mut settings: Settings =
            toml::from_str(&development_toml()).expect("development config parses");
        settings
            .validate_at(1_700_000_000)
            .expect("a deployment with no authority is legal");
        assert!(settings.authority.is_none());

        settings.authority = Some(AuthorityConfig {
            kind: AuthorityKind::Gateway,
            url: "203.0.113.7:40841".to_owned(),
        });
        settings
            .validate_authority()
            .expect("an IPv4 literal with a port is the spelling the join file takes");

        for bad in [
            "gateway.example:40841",
            "203.0.113.7",
            "203.0.113.7:0",
            "203.0.113.7:70000",
            "http://203.0.113.7:40841",
            "203.0.113.7:4084a",
            "203.0.113.7:40841/v1",
        ] {
            settings.authority = Some(AuthorityConfig {
                kind: AuthorityKind::Gateway,
                url: bad.to_owned(),
            });
            let error = settings
                .validate_authority()
                .expect_err(&format!("accepted {bad}"))
                .to_string();
            assert!(
                error.contains("IPv4 literal with a port"),
                "unexpected: {error}"
            );
        }

        // The kinds are a closed set. `local` describes a game hosting itself, which this role cannot name for a
        // machine it has never seen, and `origin` would put metered CPU in the trust path the design avoids.
        for refused in ["local", "origin", "relay", "Gateway"] {
            let text = format!("kind = \"{refused}\"\nurl = \"203.0.113.7:40841\"\n");
            assert!(
                toml::from_str::<AuthorityConfig>(&text).is_err(),
                "the authority kind {refused} parsed"
            );
        }
        let parsed: AuthorityConfig =
            toml::from_str("kind = \"gateway\"\nurl = \"203.0.113.7:40841\"\n")
                .expect("gateway is the kind a deployment may name");
        assert_eq!(parsed.kind, AuthorityKind::Gateway);
    }

    #[test]
    fn environment_overrides_are_explicit() {
        let mut settings: Settings =
            toml::from_str(&development_toml()).expect("development config parses");
        let mut env = BTreeMap::new();
        env.insert(
            "DECAY_BASE_URL".to_owned(),
            "http://127.0.0.1:7777".to_owned(),
        );
        settings.apply_env(&env).unwrap();
        assert_eq!(settings.server.base_url, "http://127.0.0.1:7777");
    }

    #[test]
    fn edge_mode_decides_and_absence_is_not_a_mode() {
        // Default is `auto`: no key, no edge, and the origin serves unsigned requests.
        let mut settings: Settings =
            toml::from_str(&development_toml()).expect("development config parses");
        assert_eq!(settings.security.edge_mode, EdgeMode::Auto);
        assert!(matches!(
            settings.security.edge_policy().unwrap(),
            EdgePolicy::Off
        ));
        settings.validate_at(1_700_000_000).unwrap();

        // `required` says something signs this origin, so a missing key is an error in every environment,
        // including a laptop: otherwise the same absence means "not yet" here and "open door" on a server.
        settings.security.edge_mode = EdgeMode::Required;
        let error = settings.security.edge_policy().unwrap_err().to_string();
        assert!(error.contains("edge_hmac_key"), "unexpected: {error}");
        assert!(settings.validate_at(1_700_000_000).is_err());

        let key = LocalKey::generate().expect("key").encode();
        settings.security.edge_hmac_key = Some(key.clone().into());
        assert!(matches!(
            settings.security.edge_policy().unwrap(),
            EdgePolicy::Enforce(_)
        ));
        settings.validate_at(1_700_000_000).unwrap();

        // `auto` follows the key.
        settings.security.edge_mode = EdgeMode::Auto;
        assert!(matches!(
            settings.security.edge_policy().unwrap(),
            EdgePolicy::Enforce(_)
        ));

        // `off` wins over a leftover secret: the operator said there is no edge, and one cannot be inferred
        // back into existence by an environment variable nobody removed.
        settings.security.edge_mode = EdgeMode::Off;
        assert!(matches!(
            settings.security.edge_policy().unwrap(),
            EdgePolicy::Off
        ));
        settings.validate_at(1_700_000_000).unwrap();

        // The environment spelling is allowlisted (`apply_env` rejects every `DECAY_*` it does not know) and
        // the values are the three modes, not a boolean.
        let mut settings: Settings =
            toml::from_str(&development_toml()).expect("development config parses");
        let mut env = BTreeMap::new();
        env.insert("DECAY_EDGE_MODE".to_owned(), "required".to_owned());
        env.insert("DECAY_EDGE_HMAC_KEY".to_owned(), key);
        settings
            .apply_env(&env)
            .expect("DECAY_EDGE_MODE is allowlisted");
        assert_eq!(settings.security.edge_mode, EdgeMode::Required);
        env.insert("DECAY_EDGE_MODE".to_owned(), "sometimes".to_owned());
        let error = settings.apply_env(&env).unwrap_err().to_string();
        assert!(
            error.contains("auto, required or off"),
            "unexpected: {error}"
        );
    }

    #[test]
    fn self_hosted_production_is_an_explicit_choice() {
        let build = |mode: EdgeMode, key: Option<String>| {
            let mut settings: Settings = toml::from_str(
                &production_toml().replace("url = \"\"", "url = \"postgres://example/db\""),
            )
            .expect("production config parses");
            settings.security.csrf_key = Some(LocalKey::generate().expect("key").encode().into());
            settings.security.edge_mode = mode;
            settings.security.edge_hmac_key = key.map(Into::into);
            settings
        };

        // A self-hosted origin has no Worker to sign with; it deploys by saying so.
        build(EdgeMode::Off, None)
            .validate_at(1_700_000_000)
            .expect("production with an explicit off is a deployment");

        // Silence is what production refuses: neither a key nor a statement.
        let error = build(EdgeMode::Auto, None)
            .validate_at(1_700_000_000)
            .unwrap_err()
            .to_string();
        assert!(error.contains("edge_hmac_key"), "unexpected: {error}");
        assert!(error.contains("edge_mode"), "unexpected: {error}");

        let error = build(EdgeMode::Required, None)
            .validate_at(1_700_000_000)
            .unwrap_err()
            .to_string();
        assert!(error.contains("required"), "unexpected: {error}");

        // Behind the Worker, `auto` with a key is enforcement without needing a second setting.
        let key = LocalKey::generate().expect("key").encode();
        build(EdgeMode::Auto, Some(key.clone()))
            .validate_at(1_700_000_000)
            .expect("production with an edge key enforces");
        build(EdgeMode::Required, Some(key))
            .validate_at(1_700_000_000)
            .expect("production with a required edge key enforces");
    }

    #[test]
    fn development_config_is_valid() {
        let settings = Settings::from_toml_at(&development_toml(), 1_700_000_000).unwrap();
        assert!(!settings.database.is_configured());
        assert!(settings.security.csrf_key().unwrap().is_none());
        assert_eq!(settings.assets.static_dir, "static");
    }
}

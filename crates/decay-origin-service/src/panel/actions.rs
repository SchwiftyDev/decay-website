//! The live console: the page's real source, and the real hands.
//!
//! **The order is `data.bat`'s order.** Starting is database, tunnel, origin; stopping is the
//! reverse, because an origin whose cluster stops underneath it answers 500s to the requests it is
//! still accepting. A panel that started things in a different order than the script would be a
//! second, quietly disagreeing definition of "up", so both live here as one list.
//!
//! **A service action waits.** `sc start` returns as soon as the SCM accepted the request, and a
//! page that reported "started" at that point would be lying for the twenty seconds the origin takes
//! to bind. Each step therefore polls to the target state with a per-service budget and reports what
//! it measured.
//!
//! **The backup is not reimplemented.** It is `data.bat backup`, run and captured, because that
//! script owns the dump format, the encryption key, the retention count and the upload. A second
//! implementation in Rust would drift from it the first time either changed.

use std::path::PathBuf;
use std::process::Command;
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, Instant, SystemTime};

use async_trait::async_trait;
use decay_web::config::DatabaseConfig;
use decay_web::data::Db;
use windows_service::service::{Service, ServiceAccess, ServiceState};
use windows_service::service_manager::{ServiceManager, ServiceManagerAccess};

use crate::panel::snapshot::{
    SERVICES, Snapshot, backup_rows, describe_error, state_word, tail_lines,
};
use crate::panel::{Action, Console};

/// How long a probe may take before the page says so instead of waiting.
const PROBE_TIMEOUT: Duration = Duration::from_secs(4);

/// How many lines of `data.bat backup` output are kept.
const ACTION_LINES: usize = 40;

/// The state the console keeps between refreshes: what is running, and what ran last.
#[derive(Clone)]
struct Progress {
    running: Option<(Action, SystemTime)>,
    last: Option<(Action, bool, Vec<String>, SystemTime)>,
}

/// The real console, shared between the page, the actions and the refresh loop.
#[derive(Clone)]
pub struct LiveConsole {
    health_url: String,
    // The origin's host policy refuses a request whose `Host` is not the public name (`400` in 2 ms, measured), and a
    // loopback probe that does not say `d8.ie` is therefore a probe of the policy rather than of the server.
    health_host: String,
    status_url: String,
    database: Option<DatabaseConfig>,
    data_root: PathBuf,
    http: Option<reqwest::Client>,
    pool: Arc<Mutex<Option<Db>>>,
    progress: Arc<Mutex<Progress>>,
}

impl LiveConsole {
    /// Build the console for one machine.
    ///
    /// `health_url` is the origin's own loopback `/healthz`; `status_url` is the external monitor's
    /// JSON, because the panel must not be the only judge of whether the site is up - the page
    /// shows the outside view beside its own.
    #[must_use]
    pub fn new(
        health_url: String,
        health_host: String,
        status_url: String,
        database: Option<DatabaseConfig>,
        data_root: PathBuf,
    ) -> Self {
        Self {
            health_url,
            health_host,
            status_url,
            database,
            data_root,
            http: reqwest::Client::builder()
                .timeout(PROBE_TIMEOUT)
                .user_agent("decay-panel")
                .build()
                .ok(),
            pool: Arc::new(Mutex::new(None)),
            progress: Arc::new(Mutex::new(Progress {
                running: None,
                last: None,
            })),
        }
    }

    /// Start an action in the background and return to the page immediately.
    async fn begin_action(&self, action: Action) {
        {
            let mut progress = lock(&self.progress);
            if progress.running.is_some() {
                return;
            }
            progress.running = Some((action, SystemTime::now()));
        }
        let console = self.clone();
        tokio::spawn(async move {
            let (ok, lines) = match action {
                Action::Backup => console.backup().await,
                other => tokio::task::spawn_blocking(move || run_services(other))
                    .await
                    .unwrap_or_else(|error| {
                        (false, vec![format!("the worker did not finish: {error}")])
                    }),
            };
            let mut progress = lock(&console.progress);
            progress.running = None;
            progress.last = Some((action, ok, lines, SystemTime::now()));
        });
    }

    async fn origin_check(&self) -> crate::panel::snapshot::Check {
        use crate::panel::snapshot::Check;
        let Some(client) = &self.http else {
            return Check::unavailable("the HTTP client could not be built");
        };
        let started = Instant::now();
        match client
            .get(&self.health_url)
            .header("host", &self.health_host)
            .send()
            .await
        {
            Ok(response) => {
                let code = response.status();
                Check {
                    ok: Some(code.is_success()),
                    detail: format!(
                        "HTTP {} in {} ms",
                        code.as_u16(),
                        started.elapsed().as_millis()
                    ),
                }
            }
            Err(error) => Check {
                ok: Some(false),
                detail: short(&error.to_string()),
            },
        }
    }

    async fn public_check(&self) -> crate::panel::snapshot::PublicRow {
        use crate::panel::snapshot::PublicRow;
        let Some(client) = &self.http else {
            return PublicRow {
                error: Some("the HTTP client could not be built".to_owned()),
                ..PublicRow::default()
            };
        };
        let response = match client.get(&self.status_url).send().await {
            Ok(response) => response,
            Err(error) => {
                return PublicRow {
                    error: Some(short(&error.to_string())),
                    ..PublicRow::default()
                };
            }
        };
        if !response.status().is_success() {
            return PublicRow {
                error: Some(format!(
                    "HTTP {} from {}",
                    response.status().as_u16(),
                    self.status_url
                )),
                ..PublicRow::default()
            };
        }
        let text = match response.text().await {
            Ok(text) => text,
            Err(error) => {
                return PublicRow {
                    error: Some(short(&error.to_string())),
                    ..PublicRow::default()
                };
            }
        };
        let state: WatchState = match serde_json::from_str(&text) {
            Ok(state) => state,
            Err(error) => {
                return PublicRow {
                    error: Some(format!("not the monitor's JSON: {error}")),
                    ..PublicRow::default()
                };
            }
        };
        let origin = state.origin.map(|origin| {
            let mut parts = vec![if origin.ok == Some(true) {
                "up".to_owned()
            } else {
                "DOWN".to_owned()
            }];
            if let Some(status) = origin.status {
                parts.push(format!("HTTP {status}"));
            }
            if let Some(ms) = origin.ms {
                parts.push(format!("{ms} ms"));
            }
            if let Some(failures) = origin.failures {
                parts.push(format!("{failures} consecutive failure(s)"));
            }
            if let Some(error) = origin.error {
                parts.push(short(&error));
            }
            parts.join(", ")
        });
        let backup = state.backup.map(|backup| {
            let mut parts = vec![if backup.ok == Some(true) {
                "fresh".to_owned()
            } else {
                "STALE".to_owned()
            }];
            if let Some(key) = backup.key {
                parts.push(key);
            }
            if let Some(uploaded) = backup.uploaded {
                parts.push(format!("written {uploaded}"));
            }
            if let Some(age) = backup.age_hours {
                parts.push(format!("{age:.2} h old"));
            }
            if let Some(limit) = backup.limit_hours {
                parts.push(format!("limit {limit:.0} h"));
            }
            parts.join(", ")
        });
        PublicRow {
            ok: state.ok,
            checked_at: state.checked_at,
            origin,
            backup,
            error: None,
        }
    }

    async fn database_check(&self) -> crate::panel::snapshot::DatabaseRow {
        use crate::panel::snapshot::DatabaseRow;
        let Some(config) = &self.database else {
            return DatabaseRow {
                error: Some("no database configured".to_owned()),
                ..DatabaseRow::default()
            };
        };
        let database = match self.cached_pool(config).await {
            Ok(database) => database,
            Err(message) => {
                return DatabaseRow {
                    error: Some(message),
                    ..DatabaseRow::default()
                };
            }
        };
        let query = sqlx::query_as::<_, (i64, i64, i64)>(
            "SELECT (SELECT count(*) FROM account), \
                    (SELECT count(*) FROM web_session), \
                    (SELECT count(*) FROM experience)",
        )
        .fetch_one(database.pool());
        match tokio::time::timeout(PROBE_TIMEOUT, query).await {
            Ok(Ok((accounts, sessions, experiences))) => DatabaseRow {
                reachable: true,
                accounts: Some(accounts),
                sessions: Some(sessions),
                experiences: Some(experiences),
                error: None,
            },
            Ok(Err(error)) => {
                // A pool that has gone stale is dropped so the next refresh dials again; otherwise a
                // restart of Postgres would show as an error until the panel itself restarted.
                *lock(&self.pool) = None;
                DatabaseRow {
                    error: Some(short(&error.to_string())),
                    ..DatabaseRow::default()
                }
            }
            Err(_) => {
                *lock(&self.pool) = None;
                DatabaseRow {
                    error: Some(format!(
                        "the query did not finish within {} s",
                        PROBE_TIMEOUT.as_secs()
                    )),
                    ..DatabaseRow::default()
                }
            }
        }
    }

    async fn cached_pool(&self, config: &DatabaseConfig) -> Result<Db, String> {
        if let Some(database) = lock(&self.pool).clone() {
            return Ok(database);
        }
        let connected = tokio::time::timeout(PROBE_TIMEOUT * 2, Db::connect(config))
            .await
            .map_err(|_| "the connection attempt did not finish in time".to_owned())?
            .map_err(|error| short(&error.to_string()))?;
        *lock(&self.pool) = Some(connected.clone());
        Ok(connected)
    }

    async fn backup_check(&self) -> crate::panel::snapshot::BackupsRow {
        let dir = self.data_root.join("backups");
        tokio::task::spawn_blocking(move || backup_rows(&dir))
            .await
            .unwrap_or_default()
    }

    async fn backup(&self) -> (bool, Vec<String>) {
        let script = self.data_root.join("data.bat");
        if !script.is_file() {
            return (false, vec![format!("{}: not found", script.display())]);
        }
        let cwd = self
            .data_root
            .parent()
            .map_or_else(|| self.data_root.clone(), std::path::Path::to_path_buf);
        let output = tokio::task::spawn_blocking(move || {
            Command::new("cmd")
                .arg("/c")
                .arg(&script)
                .arg("backup")
                .current_dir(&cwd)
                .output()
        })
        .await;
        match output {
            Ok(Ok(output)) => {
                let mut text = String::from_utf8_lossy(&output.stdout).into_owned();
                text.push_str(&String::from_utf8_lossy(&output.stderr));
                let mut lines: Vec<String> = text
                    .lines()
                    .map(str::trim_end)
                    .filter(|line| !line.trim().is_empty())
                    .map(str::to_owned)
                    .collect();
                let excess = lines.len().saturating_sub(ACTION_LINES);
                lines.drain(..excess);
                (output.status.success(), lines)
            }
            Ok(Err(error)) => (false, vec![format!("data.bat could not run: {error}")]),
            Err(error) => (false, vec![format!("the worker did not finish: {error}")]),
        }
    }
}

#[async_trait]
impl Console for LiveConsole {
    async fn snapshot(&self) -> Snapshot {
        let (services, origin, public, database, backups, log) = tokio::join!(
            tokio::task::spawn_blocking(crate::panel::snapshot::service_rows),
            self.origin_check(),
            self.public_check(),
            self.database_check(),
            self.backup_check(),
            tokio::task::spawn_blocking({
                let path = self.data_root.join("logs").join("origin.log");
                move || tail_lines(&path, crate::panel::snapshot::LOG_LINES)
            }),
        );
        let services = services.unwrap_or_default();
        let elevated = services.iter().any(|row| row.controllable);
        let (running, last) = {
            let progress = lock(&self.progress);
            (progress.running, progress.last.clone())
        };
        Snapshot {
            elevated,
            services,
            origin,
            public,
            database,
            backups,
            log: log.unwrap_or_default(),
            running: running.map(|(action, at)| crate::panel::snapshot::RunningRow {
                action: action.label().to_owned(),
                for_secs: age(at),
            }),
            last: last.map(
                |(action, ok, lines, at)| crate::panel::snapshot::OutcomeRow {
                    action: action.label().to_owned(),
                    ok,
                    ago_secs: age(at),
                    lines,
                },
            ),
        }
    }

    async fn begin(&self, action: Action) {
        self.begin_action(action).await;
    }
}

fn age(at: SystemTime) -> u64 {
    SystemTime::now()
        .duration_since(at)
        .map(|age| age.as_secs())
        .unwrap_or(0)
}

/// A lock that survives a panicking holder.
///
/// The page must not go blank because a worker died while holding the progress record: the data in
/// it is a status line, and a stale status line is better than a 500 until the next restart.
fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    match mutex.lock() {
        Ok(guard) => guard,
        Err(poisoned) => poisoned.into_inner(),
    }
}

/// The monitor's record, as far as the panel reads it.
#[derive(serde::Deserialize)]
struct WatchState {
    #[serde(default)]
    checked_at: Option<String>,
    #[serde(default)]
    ok: Option<bool>,
    #[serde(default)]
    origin: Option<WatchOrigin>,
    #[serde(default)]
    backup: Option<WatchBackup>,
}

#[derive(serde::Deserialize)]
struct WatchOrigin {
    #[serde(default)]
    ok: Option<bool>,
    #[serde(default)]
    status: Option<u16>,
    #[serde(default)]
    ms: Option<u64>,
    #[serde(default)]
    failures: Option<u32>,
    #[serde(default)]
    error: Option<String>,
}

#[derive(serde::Deserialize)]
struct WatchBackup {
    #[serde(default)]
    ok: Option<bool>,
    #[serde(default)]
    key: Option<String>,
    #[serde(default)]
    uploaded: Option<String>,
    #[serde(default)]
    age_hours: Option<f64>,
    #[serde(default)]
    limit_hours: Option<f64>,
}

/// One error string, short enough for a table cell.
fn short(message: &str) -> String {
    let message = message.trim();
    if message.chars().count() <= 160 {
        return message.to_owned();
    }
    let mut cut: String = message.chars().take(157).collect();
    cut.push_str("...");
    cut
}

/// How long each service gets to reach its target state. The cluster is the slow one (recovery on
/// start), the tunnel is quick, and the origin binds after its migrations check.
fn budget(name: &str) -> Duration {
    match name {
        "decaypgtest" => Duration::from_secs(90),
        "Cloudflared" => Duration::from_secs(30),
        _ => Duration::from_secs(60),
    }
}

fn run_services(action: Action) -> (bool, Vec<String>) {
    let manager = match ServiceManager::local_computer(None::<&str>, ServiceManagerAccess::CONNECT)
    {
        Ok(manager) => manager,
        Err(error) => return (false, vec![describe_error(&error)]),
    };
    match action {
        Action::StartAll => start_all(&manager),
        Action::StopAll => stop_all(&manager),
        Action::RestartAll => {
            let (stopped, mut lines) = stop_all(&manager);
            if !stopped {
                lines.push("not starting again: the stop did not finish".to_owned());
                return (false, lines);
            }
            let (started, more) = start_all(&manager);
            lines.extend(more);
            (started, lines)
        }
        Action::RestartOrigin => {
            let (stopped, mut lines) = stop_one(&manager, "decayorigin");
            if !stopped {
                lines.push("not starting again: the stop did not finish".to_owned());
                return (false, lines);
            }
            let (started, more) = start_one(&manager, "decayorigin");
            lines.extend(more);
            (started, lines)
        }
        Action::Backup => (false, vec!["backup is not a service action".to_owned()]),
    }
}

fn start_all(manager: &ServiceManager) -> (bool, Vec<String>) {
    let mut ok = true;
    let mut lines = Vec::new();
    for name in SERVICES {
        let (started, more) = start_one(manager, name);
        ok &= started;
        lines.extend(more);
        if !started {
            lines.push("the rest of the chain was not started".to_owned());
            break;
        }
    }
    (ok, lines)
}

fn stop_all(manager: &ServiceManager) -> (bool, Vec<String>) {
    let mut ok = true;
    let mut lines = Vec::new();
    for name in SERVICES.iter().rev() {
        let (stopped, more) = stop_one(manager, name);
        ok &= stopped;
        lines.extend(more);
        if !stopped {
            lines.push("the rest of the chain was left running".to_owned());
            break;
        }
    }
    (ok, lines)
}

fn start_one(manager: &ServiceManager, name: &str) -> (bool, Vec<String>) {
    let service = match manager.open_service(
        name,
        ServiceAccess::START | ServiceAccess::STOP | ServiceAccess::QUERY_STATUS,
    ) {
        Ok(service) => service,
        Err(error) => return (false, vec![format!("{name}: {}", describe_error(&error))]),
    };
    let started = Instant::now();
    match service.start::<&str>(&[]) {
        Ok(()) => {}
        // 1056 is "already running": the action's intent is satisfied, so the wait below decides.
        Err(windows_service::Error::Winapi(error)) if error.raw_os_error() == Some(1056) => {}
        Err(error) => return (false, vec![format!("{name}: {}", describe_error(&error))]),
    }
    match wait_for(&service, ServiceState::Running, budget(name)) {
        Ok(()) => (
            true,
            vec![format!(
                "{name}: running after {:.1} s",
                started.elapsed().as_secs_f32()
            )],
        ),
        Err(message) => (false, vec![format!("{name}: {message}")]),
    }
}

fn stop_one(manager: &ServiceManager, name: &str) -> (bool, Vec<String>) {
    let service = match manager.open_service(
        name,
        ServiceAccess::START | ServiceAccess::STOP | ServiceAccess::QUERY_STATUS,
    ) {
        Ok(service) => service,
        Err(error) => return (false, vec![format!("{name}: {}", describe_error(&error))]),
    };
    match service.stop() {
        Ok(_) => {}
        // 1062 is "not active": already stopped, which is what was asked for.
        Err(windows_service::Error::Winapi(error)) if error.raw_os_error() == Some(1062) => {}
        Err(error) => return (false, vec![format!("{name}: {}", describe_error(&error))]),
    }
    match wait_for(&service, ServiceState::Stopped, budget(name)) {
        Ok(()) => (true, vec![format!("{name}: stopped")]),
        Err(message) => (false, vec![format!("{name}: {message}")]),
    }
}

/// Poll to `target` inside `limit`, and report the state that was actually reached.
fn wait_for(service: &Service, target: ServiceState, limit: Duration) -> Result<(), String> {
    let deadline = Instant::now() + limit;
    loop {
        let status = service
            .query_status()
            .map_err(|error| describe_error(&error))?;
        if status.current_state == target {
            return Ok(());
        }
        if Instant::now() >= deadline {
            return Err(format!(
                "still {} after {}",
                state_word(status.current_state),
                crate::panel::snapshot::format_age(limit.as_secs())
            ));
        }
        std::thread::sleep(Duration::from_millis(200));
    }
}

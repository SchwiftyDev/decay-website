//! The operator panel: one page, on loopback, that says what this machine is doing and starts,
//! stops or restarts the three services.
//!
//! **Why it is here and not a separate program.** The thing that must own "start the origin" cannot
//! be the origin: the request that stops it would be answered by the process it is stopping. This
//! crate is already the SCM's counterpart in the workspace - it installs, removes and hosts the
//! service - so it is the only place where a lifecycle verb and the site's own configuration are
//! both available. The page is therefore a third verb beside `install`, `status` and `serve`, and
//! `data.bat` remains the scripted equivalent of everything it does.
//!
//! **Why a page and not a window.** A tkinter or WinForms front end would be a second runtime and a
//! second copy of the SCM conversation, and there is nothing in this workshop it could use to test
//! a window. A loopback page is served by the binary that already exists, is exercised by
//! `cargo test` through the router, and is readable from the browser the operator already has open.
//!
//! **What it is not.** It does not replace `data.bat`: the dump format, the encryption key, the
//! retention count and the R2 upload stay in the script, and the panel's backup button runs it. It
//! has no login, because it is bound to `127.0.0.1` - but loopback alone is not enough on a machine
//! with a browser, so every request must address it by a loopback `Host` (a DNS-rebinding page
//! fails that) and every action must carry the token this process minted at start-up (a
//! cross-site form post cannot read it).
//!
//! @requirements F-24

#[cfg(test)]
mod tests;

pub mod actions;
mod providers;
pub mod snapshot;

use std::ffi::OsString;
use std::net::{Ipv4Addr, SocketAddr};
use std::path::PathBuf;
use std::process::Command;
use std::sync::Arc;

use async_trait::async_trait;
use axum::extract::{Form, Path, Query as QueryString, Request, State};
use axum::http::{HeaderMap, StatusCode, header};
use axum::middleware::{self, Next};
use axum::response::{Html, IntoResponse, Redirect, Response};
use axum::routing::{get, post};
use axum::{Json, Router};
use maud::{DOCTYPE, Markup, html};
use serde::Deserialize;

use crate::panel::actions::LiveConsole;
use crate::panel::snapshot::{Snapshot, format_age, format_bytes};

/// The port the panel binds when `--port` is absent.
pub const DEFAULT_PORT: u16 = 9002;

/// How often the page asks the browser to reload.
const REFRESH_SECONDS: u64 = 5;

/// The stylesheet, kept in a file rather than a `const str` so it can be read as CSS.
const STYLE: &str = include_str!("panel.css");

/// One thing the panel can do.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Action {
    /// The database, the tunnel and the origin, in that order.
    StartAll,
    /// The origin, the tunnel and the database, in that order.
    StopAll,
    /// Stop the chain, then start it.
    RestartAll,
    /// The origin alone.
    RestartOrigin,
    /// `data.bat backup`: dump, seal, prune, upload.
    Backup,
}

impl Action {
    /// Every action, in the order the page shows them.
    pub const ALL: [Self; 5] = [
        Self::StartAll,
        Self::StopAll,
        Self::RestartAll,
        Self::RestartOrigin,
        Self::Backup,
    ];

    /// The form path segment.
    #[must_use]
    pub fn slug(self) -> &'static str {
        match self {
            Self::StartAll => "start-all",
            Self::StopAll => "stop-all",
            Self::RestartAll => "restart-all",
            Self::RestartOrigin => "restart-origin",
            Self::Backup => "backup",
        }
    }

    /// The button label.
    #[must_use]
    pub fn label(self) -> &'static str {
        match self {
            Self::StartAll => "Start all",
            Self::StopAll => "Stop all",
            Self::RestartAll => "Restart all",
            Self::RestartOrigin => "Restart origin",
            Self::Backup => "Back up now",
        }
    }

    /// The path segment back to an action, or `None` for anything the page did not offer.
    #[must_use]
    pub fn from_slug(slug: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|action| action.slug() == slug)
    }
}

/// Everything the page needs from the machine. The trait exists so the router can be driven in a
/// test without an SCM, a database or a network.
#[async_trait]
pub trait Console: Send + Sync {
    /// What to draw.
    async fn snapshot(&self) -> Snapshot;
    /// Start an action; it returns when the action has started, not when it has finished.
    async fn begin(&self, action: Action);
}

/// The panel's own state: the source, the page token, and the address it answers on.
#[derive(Clone)]
struct PanelState {
    console: Arc<dyn Console>,
    token: Arc<str>,
    address: Arc<str>,
    // The provider desk: absent when the panel is driven by a test or has no data folder.
    desk: Option<Arc<providers::Desk>>,
}

/// A bound panel.
pub struct Panel {
    console: Arc<dyn Console>,
    token: Arc<str>,
    address: Arc<str>,
    desk: Option<Arc<providers::Desk>>,
}

impl Panel {
    /// Bind a panel and mint the token its forms carry.
    ///
    /// # Errors
    /// Returns a sentence when the machine cannot supply randomness, because a panel whose token is
    /// predictable is a panel a web page can drive.
    pub fn new(console: Arc<dyn Console>, address: impl Into<String>) -> Result<Self, String> {
        let mut bytes = [0_u8; 16];
        getrandom::getrandom(&mut bytes)
            .map_err(|error| format!("no randomness for the page token: {error}"))?;
        Ok(Self::with_token(console, address, hex::encode(bytes)))
    }

    /// Bind a panel with a known token. Tests use this; the binary does not.
    #[must_use]
    pub fn with_token(
        console: Arc<dyn Console>,
        address: impl Into<String>,
        token: String,
    ) -> Self {
        Self {
            console,
            token: Arc::from(token),
            address: Arc::from(address.into()),
            desk: None,
        }
    }

    /// Attach the provider desk.
    ///
    /// Without it the provider routes answer 500 with a sentence rather than pretending the machine
    /// has no providers, which is the honest answer for a panel started without a data folder.
    #[must_use]
    pub fn with_providers(mut self, desk: Arc<providers::Desk>) -> Self {
        self.desk = Some(desk);
        self
    }

    /// The router the server mounts.
    pub fn router(self) -> Router {
        let state = PanelState {
            console: self.console,
            token: self.token,
            address: self.address,
            desk: self.desk,
        };
        Router::new()
            .route("/", get(index))
            .route("/panel.css", get(styles))
            .route("/api/state", get(state_json))
            .route("/action/{action}", post(run_action))
            // The provider surface. `test/{kind}` is declared before `{kind}` so the router never
            // has to choose between them; both are POSTs with different path shapes.
            .route("/providers", get(providers::page))
            .route("/providers/test/{kind}", post(providers::test))
            .route("/providers/apply", post(providers::apply))
            .route("/providers/{kind}", post(providers::save))
            .layer(middleware::from_fn_with_state(state.clone(), guard))
            .with_state(state)
    }
}

/// The flags `decay-origin panel` understands.
#[derive(Debug)]
pub struct Options {
    /// The origin configuration the panel reads (database, listener, public URL).
    pub config: PathBuf,
    /// The environment file `data.bat` would have loaded.
    pub env_file: Option<PathBuf>,
    /// The loopback port.
    pub port: u16,
    /// The `data/` folder; derived from the configuration when absent.
    pub data_root: Option<PathBuf>,
    /// Whether to open the default browser once the page answers.
    pub open: bool,
}

impl Default for Options {
    fn default() -> Self {
        Self {
            config: PathBuf::new(),
            env_file: None,
            port: DEFAULT_PORT,
            data_root: None,
            open: true,
        }
    }
}

impl Options {
    /// Parse the verb's arguments.
    ///
    /// # Errors
    /// Returns the usage sentence for an unknown flag or a missing value.
    pub fn parse(arguments: &[OsString]) -> Result<Self, String> {
        let mut options = Self::default();
        let mut at = 0;
        while at < arguments.len() {
            let name = arguments[at].to_string_lossy().into_owned();
            match name.as_str() {
                "--no-open" => {
                    options.open = false;
                    at += 1;
                    continue;
                }
                "--config" | "--env" | "--data" | "--port" => {}
                other => return Err(format!("unknown argument '{other}'\n{}", usage())),
            }
            let value = arguments
                .get(at + 1)
                .ok_or_else(|| format!("{name} needs a value"))?;
            match name.as_str() {
                "--config" => options.config = PathBuf::from(value),
                "--env" => options.env_file = Some(PathBuf::from(value)),
                "--data" => options.data_root = Some(PathBuf::from(value)),
                _ => {
                    options.port = value
                        .to_string_lossy()
                        .parse()
                        .map_err(|_| "--port needs a number between 1024 and 65535".to_owned())?;
                }
            }
            at += 2;
        }
        if options.config.as_os_str().is_empty() {
            return Err(format!(
                "this action needs --config <production.toml>\n{}",
                usage()
            ));
        }
        Ok(options)
    }
}

fn usage() -> &'static str {
    "usage: decay-origin panel --config <file> [--env <file>] [--port 9002] [--data <dir>] [--no-open]"
}

/// Serve the panel until Ctrl+C.
///
/// # Errors
/// Returns a sentence when the configuration cannot be read or the port cannot be bound.
pub async fn serve(options: Options) -> Result<(), String> {
    let config = std::fs::canonicalize(&options.config)
        .map_err(|error| format!("{}: {error}", options.config.display()))?;
    let settings = decay_web::config::Settings::load(&config)
        .map_err(|error| format!("{}: {error}", config.display()))?;
    // The deployment keeps `data/config/production.toml`; everything else the panel shows sits two
    // levels up from the file (`data/logs`, `data/backups`, `data/data.bat`), so the folder is
    // derived rather than repeated on the command line.
    let data_root = match options.data_root {
        Some(root) => {
            std::path::absolute(&root).map_err(|error| format!("{}: {error}", root.display()))?
        }
        None => config
            .parent()
            .and_then(std::path::Path::parent)
            .ok_or_else(|| {
                format!(
                    "{}: cannot infer the data folder from this path",
                    config.display()
                )
            })?
            .to_path_buf(),
    };
    let database = settings
        .database
        .is_configured()
        .then(|| settings.database.clone());
    let health_host = public_host(&settings.server.base_url);
    let console = LiveConsole::new(
        loopback_url(&settings.server.bind, "/healthz"),
        health_host,
        format!(
            "{}/status.json",
            settings.server.base_url.trim_end_matches('/')
        ),
        database,
        data_root.clone(),
    );
    let listener =
        tokio::net::TcpListener::bind(SocketAddr::from((Ipv4Addr::LOCALHOST, options.port)))
            .await
            .map_err(|error| format!("127.0.0.1:{}: {error}", options.port))?;
    let address = listener
        .local_addr()
        .map_err(|error| format!("the listener has no address: {error}"))?;
    let desk = providers::Desk::new(
        decay_provision::derive::Layout::discover(&data_root)
            .map_err(|fault| format!("providers: {fault}"))?,
    );
    let panel = Panel::new(Arc::new(console), address.to_string())?.with_providers(Arc::new(desk));
    let url = format!("http://{address}/");
    println!("decay panel on {url}");
    println!("  config  {}", friendly(&config));
    println!("  data    {}", friendly(&data_root));
    println!("  stop    Ctrl+C");
    if options.open {
        open_browser(&url);
    }
    axum::serve(listener, panel.router())
        .with_graceful_shutdown(async {
            let _ = tokio::signal::ctrl_c().await;
        })
        .await
        .map_err(|error| format!("the panel stopped: {error}"))
}

/// The origin's probe address, from the address it binds.
///
/// A production configuration binds `127.0.0.1`, but `0.0.0.0` and `[::]` are legal too, and a
/// probe to `0.0.0.0` is not a connectable address on Windows. The wildcard becomes loopback.
fn loopback_url(bind: &str, path: &str) -> String {
    let (host, port) = bind
        .rsplit_once(':')
        .map_or(("127.0.0.1", "8080"), |(host, port)| (host, port));
    let host = match host {
        "0.0.0.0" | "::" | "[::]" | "" => "127.0.0.1",
        other => other.trim_matches(['[', ']']),
    };
    format!("http://{host}:{port}{path}")
}

/// The public name the origin expects in `Host`, from its base URL.
fn public_host(base_url: &str) -> String {
    base_url
        .split_once("://")
        .map_or(base_url, |(_, rest)| rest)
        .split('/')
        .next()
        .unwrap_or(base_url)
        .to_owned()
}

/// A path as a person writes it.
///
/// `std::fs::canonicalize` returns a `\\?\` verbatim path on Windows, which is correct for the
/// filesystem and noise in a terminal or a page.
fn friendly(path: &std::path::Path) -> String {
    let text = path.display().to_string();
    text.strip_prefix(r"\\?\").unwrap_or(&text).to_owned()
}

fn open_browser(url: &str) {
    // `start` is the shell's own association lookup; the empty argument is the window title, which
    // `start` would otherwise take the URL for.
    let _ = Command::new("cmd").args(["/c", "start", "", url]).spawn();
}

async fn index(
    State(state): State<PanelState>,
    QueryString(query): QueryString<Index>,
) -> Html<String> {
    let snapshot = state.console.snapshot().await;
    let refresh = query.still.is_none();
    Html(page(&snapshot, &state, refresh).into_string())
}

async fn styles() -> impl IntoResponse {
    (
        [
            (header::CONTENT_TYPE, "text/css; charset=utf-8"),
            (header::CACHE_CONTROL, "no-store"),
        ],
        STYLE,
    )
}

async fn state_json(State(state): State<PanelState>) -> Json<Snapshot> {
    Json(state.console.snapshot().await)
}

#[derive(Deserialize, Default)]
struct Index {
    still: Option<String>,
}

#[derive(Deserialize)]
struct ActionForm {
    token: String,
}

async fn run_action(
    State(state): State<PanelState>,
    Path(slug): Path<String>,
    Form(form): Form<ActionForm>,
) -> Response {
    let Some(action) = Action::from_slug(&slug) else {
        return (StatusCode::NOT_FOUND, "no such action").into_response();
    };
    // The token is the page's proof that the request came from a form this process rendered. It is
    // not a password: it is minted per run, never leaves loopback, and only has to be unguessable
    // to a page the operator happens to visit while the panel is open.
    if form.token != *state.token {
        return (
            StatusCode::FORBIDDEN,
            "this form is stale or did not come from the panel: reload http://127.0.0.1 and try again",
        )
            .into_response();
    }
    state.console.begin(action).await;
    Redirect::to("/").into_response()
}

/// Bind the panel to this machine or to the operator.
///
/// Two checks, because binding to loopback only stops other *hosts*:
/// - a page on `evil.example` whose DNS now answers `127.0.0.1` reaches this server with its own
///   `Host`, which is refused here (DNS rebinding);
/// - a form on that page can POST without ever reading the answer, so a request whose `Origin` is
///   present and is not the panel is refused as well as checked for the token.
async fn guard(
    State(state): State<PanelState>,
    headers: HeaderMap,
    request: Request,
    next: Next,
) -> Response {
    let host = headers
        .get(header::HOST)
        .and_then(|value| value.to_str().ok())
        .unwrap_or_default()
        .to_ascii_lowercase();
    let port = state
        .address
        .rsplit_once(':')
        .map(|(_, port)| port)
        .unwrap_or("9002");
    let allowed = [
        state.address.to_string(),
        format!("localhost:{port}"),
        format!("[::1]:{port}"),
    ];
    if !allowed
        .iter()
        .any(|candidate| candidate.eq_ignore_ascii_case(&host))
    {
        return (
            StatusCode::MISDIRECTED_REQUEST,
            "this panel only answers http://127.0.0.1/ - a name that resolves here is not the panel",
        )
            .into_response();
    }
    if request.method() == axum::http::Method::POST
        && let Some(origin) = headers
            .get(header::ORIGIN)
            .and_then(|value| value.to_str().ok())
    {
        let origin = origin.to_ascii_lowercase();
        let expected = [
            format!("http://127.0.0.1:{port}"),
            format!("http://localhost:{port}"),
            format!("http://[::1]:{port}"),
        ];
        if !expected.contains(&origin) {
            return (
                StatusCode::FORBIDDEN,
                "a cross-site form cannot drive this panel",
            )
                .into_response();
        }
    }
    next.run(request).await
}

fn page(snapshot: &Snapshot, panel: &PanelState, refresh: bool) -> Markup {
    let checks = check_rows(snapshot);
    html! {
        (DOCTYPE)
        html lang="en" {
            head {
                meta charset="utf-8";
                meta name="viewport" content="width=device-width, initial-scale=1";
                meta name="robots" content="noindex, nofollow";
                @if refresh {
                    meta http-equiv="refresh" content=(REFRESH_SECONDS);
                }
                title { "Decay machine" }
                link rel="stylesheet" href="/panel.css";
            }
            body {
                main {
                    header {
                        h1 { "Decay machine" }
                        p class="sub" {
                            (panel.address.as_ref()) " · refresh "
                            @if refresh {
                                (REFRESH_SECONDS) " s · " a href="/?still=1" { "pause" }
                            } @else {
                                "paused · " a href="/" { "resume" }
                            }
                            " · " a href="/providers" { "providers" }
                            " · " a href="https://d8.ie/status" { "outside view" }
                        }
                    }
                    @if !snapshot.elevated {
                        p class="banner" {
                            "This prompt cannot control services (access denied). Close it and run "
                            code { "data\\panel.bat" }
                            ", which asks Windows for elevation."
                        }
                    }
                    @if let Some(running) = &snapshot.running {
                        p class="banner" {
                            strong { (running.action) }
                            " is running (" (format_age(running.for_secs)) "). The result appears here when it finishes."
                        }
                    }
                    @if let Some(outcome) = &snapshot.last {
                        p class=(if outcome.ok { "banner ok" } else { "banner bad" }) {
                            strong { (outcome.action) }
                            (if outcome.ok { " succeeded " } else { " failed " })
                            (format_age(outcome.ago_secs)) " ago"
                        }
                        @if !outcome.lines.is_empty() {
                            pre class="outcome" {
                                @for line in &outcome.lines {
                                    (line) "\n"
                                }
                            }
                        }
                    }
                    section {
                        h2 { "Services" }
                        table {
                            thead {
                                tr {
                                    th { "service" }
                                    th { "state" }
                                    th { "start" }
                                    th { "pid" }
                                    th { "note" }
                                }
                            }
                            tbody {
                                @for row in &snapshot.services {
                                    tr {
                                        td { code { (row.name) } }
                                        td class=(if row.state == "running" { "ok" } else { "bad" }) { (row.state) }
                                        td { (row.start_type) }
                                        td {
                                            @if let Some(pid) = row.pid {
                                                (pid)
                                            } @else {
                                                "-"
                                            }
                                        }
                                        td {
                                            @if let Some(note) = &row.note {
                                                (note)
                                            }
                                        }
                                    }
                                }
                            }
                        }
                        div class="actions" {
                            @for action in Action::ALL {
                                form method="post" action=(format!("/action/{}", action.slug())) {
                                    input type="hidden" name="token" value=(panel.token.as_ref());
                                    button
                                        type="submit"
                                        class=(if action == Action::StopAll { "danger" } else { "" })
                                        disabled[snapshot.running.is_some()]
                                    {
                                        (action.label())
                                    }
                                }
                            }
                        }
                    }
                    section {
                        h2 { "Checks" }
                        table {
                            thead {
                                tr {
                                    th { "check" }
                                    th { "state" }
                                    th { "detail" }
                                }
                            }
                            tbody {
                                @for (name, good, detail) in checks {
                                    tr {
                                        td { (name) }
                                        td class=(verdict_class(good)) { (verdict_word(good)) }
                                        td { (detail) }
                                    }
                                }
                            }
                        }
                    }
                    section {
                        h2 { "Backups" }
                        @if let Some(error) = &snapshot.backups.error {
                            p class="banner bad" { (error) }
                        } @else {
                            p class="sub" {
                                (snapshot.backups.count) " sealed archive(s) in "
                                code { (snapshot.backups.dir) }
                            }
                            @if let Some(newest) = &snapshot.backups.newest {
                                table {
                                    thead {
                                        tr {
                                            th { "newest" }
                                            th { "size" }
                                            th { "written" }
                                        }
                                    }
                                    tbody {
                                        tr {
                                            td { code { (newest.name) } }
                                            td { (format_bytes(newest.bytes)) }
                                            td { (format_age(newest.age_secs)) " ago" }
                                        }
                                    }
                                }
                            } @else {
                                p { "No archive yet. Press " strong { "Back up now" } " to write the first." }
                            }
                        }
                    }
                    section {
                        h2 { "origin.log" }
                        pre class="log" {
                            @if snapshot.log.is_empty() {
                                "the log is empty"
                            }
                            @for line in &snapshot.log {
                                (line) "\n"
                            }
                        }
                    }
                    footer {
                        p {
                            "The scripted equivalent is "
                            code { "data\\data.bat status" }
                            "; the monitor that runs when this page is closed is "
                            a href="https://d8.ie/status" { "d8.ie/status" }
                            "."
                        }
                    }
                }
            }
        }
    }
}

fn count_of(count: Option<i64>, noun: &str) -> String {
    let count = count.unwrap_or_default();
    if count == 1 {
        format!("1 {noun}")
    } else {
        format!("{count} {noun}s")
    }
}

fn verdict_class(verdict: Option<bool>) -> &'static str {
    match verdict {
        Some(true) => "ok",
        Some(false) => "bad",
        None => "",
    }
}

fn verdict_word(verdict: Option<bool>) -> &'static str {
    match verdict {
        Some(true) => "ok",
        Some(false) => "failing",
        None => "unknown",
    }
}

/// The three checks, as (name, verdict, detail).
fn check_rows(snapshot: &Snapshot) -> Vec<(String, Option<bool>, String)> {
    let mut rows = vec![(
        "origin (loopback)".to_owned(),
        snapshot.origin.ok,
        snapshot.origin.detail.clone(),
    )];
    let public_detail = match (&snapshot.public.error, &snapshot.public.checked_at) {
        (Some(error), _) => error.clone(),
        (None, Some(checked_at)) => {
            let origin = snapshot
                .public
                .origin
                .as_deref()
                .unwrap_or("no origin record");
            let backup = snapshot
                .public
                .backup
                .as_deref()
                .unwrap_or("no backup record");
            format!("checked {checked_at} · {origin} · {backup}")
        }
        (None, None) => "the monitor has not written a check yet".to_owned(),
    };
    rows.push((
        "monitor (d8.ie/status)".to_owned(),
        snapshot.public.ok,
        public_detail,
    ));
    let database_detail = if snapshot.database.reachable {
        format!(
            "{} · {} · {}",
            count_of(snapshot.database.accounts, "account"),
            count_of(snapshot.database.sessions, "session"),
            count_of(snapshot.database.games, "game")
        )
    } else {
        snapshot
            .database
            .error
            .clone()
            .unwrap_or_else(|| "not configured".to_owned())
    };
    rows.push((
        "database".to_owned(),
        Some(snapshot.database.reachable),
        database_detail,
    ));
    rows
}

//! Route tests for the panel.
//!
//! The router is driven in-process, the way `decay-web`'s own route tests are: no socket, no SCM,
//! no database. What is checked here is the part that would be wrong silently - the host guard, the
//! page token, the escaping of a log line, and the fact that an unknown action changes nothing.

use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use axum::Router;
use axum::body::Body;
use axum::http::{Request, StatusCode, header};
use http_body_util::BodyExt;
use tower::ServiceExt;

use crate::panel::snapshot::{BackupsRow, Check, DatabaseRow, PublicRow, ServiceRow, Snapshot};
use crate::panel::{Action, Console, Panel};

const ADDRESS: &str = "127.0.0.1:9002";
const TOKEN: &str = "a-token-minted-for-this-run";

struct Fake {
    snapshot: Snapshot,
    actions: Mutex<Vec<Action>>,
}

impl Fake {
    fn new() -> Arc<Self> {
        Arc::new(Self {
            snapshot: Snapshot {
                elevated: true,
                services: vec![
                    ServiceRow {
                        name: "decaypgtest",
                        state: "running".to_owned(),
                        start_type: "auto".to_owned(),
                        pid: Some(21584),
                        controllable: true,
                        note: None,
                    },
                    ServiceRow {
                        name: "Cloudflared",
                        state: "running".to_owned(),
                        start_type: "auto".to_owned(),
                        pid: Some(8200),
                        controllable: true,
                        note: None,
                    },
                    ServiceRow {
                        name: "decayorigin",
                        state: "running".to_owned(),
                        start_type: "auto".to_owned(),
                        pid: Some(17912),
                        controllable: true,
                        note: None,
                    },
                ],
                origin: Check {
                    ok: Some(true),
                    detail: "HTTP 400 in 2 ms".to_owned(),
                },
                public: PublicRow {
                    ok: Some(true),
                    checked_at: Some("2026-11-30T01:30:00Z".to_owned()),
                    origin: Some("up, HTTP 200, 41 ms".to_owned()),
                    backup: Some("fresh, postgres/decay-x.dump.gpg, 0.04 h old".to_owned()),
                    error: None,
                },
                database: DatabaseRow {
                    reachable: true,
                    accounts: Some(6),
                    sessions: Some(0),
                    experiences: Some(1),
                    error: None,
                },
                backups: BackupsRow {
                    dir: "E:\\Projects\\idk\\data\\backups".to_owned(),
                    count: 1,
                    newest: None,
                    error: None,
                },
                log: vec![
                    "{\"message\":\"retention sweep armed\"}".to_owned(),
                    "<script>alert(1)</script>".to_owned(),
                ],
                running: None,
                last: None,
            },
            actions: Mutex::new(Vec::new()),
        })
    }

    fn actions(self: &Arc<Self>) -> Vec<Action> {
        self.actions
            .lock()
            .map(|actions| actions.clone())
            .unwrap_or_default()
    }
}

#[async_trait]
impl Console for Fake {
    async fn snapshot(&self) -> Snapshot {
        self.snapshot.clone()
    }

    async fn begin(&self, action: Action) {
        if let Ok(mut actions) = self.actions.lock() {
            actions.push(action);
        }
    }
}

fn app(console: Arc<Fake>) -> Router {
    Panel::with_token(console, ADDRESS, TOKEN.to_owned()).router()
}

fn get(uri: &str, host: &str) -> Request<Body> {
    Request::builder()
        .uri(uri)
        .header(header::HOST, host)
        .body(Body::empty())
        .expect("a request")
}

fn post(uri: &str, form: &str) -> Request<Body> {
    Request::builder()
        .method("POST")
        .uri(uri)
        .header(header::HOST, ADDRESS)
        .header(header::CONTENT_TYPE, "application/x-www-form-urlencoded")
        .body(Body::from(form.to_owned()))
        .expect("a request")
}

async fn body(response: axum::response::Response) -> String {
    let bytes = response
        .into_body()
        .collect()
        .await
        .expect("a body")
        .to_bytes();
    String::from_utf8_lossy(&bytes).into_owned()
}

#[tokio::test]
async fn the_page_names_the_three_services_and_their_states() {
    let console = Fake::new();
    let response = app(console)
        .oneshot(get("/", ADDRESS))
        .await
        .expect("router");
    assert_eq!(response.status(), StatusCode::OK);
    let page = body(response).await;
    for name in ["decaypgtest", "Cloudflared", "decayorigin"] {
        assert!(page.contains(name), "the page should name {name}");
    }
    assert!(page.contains("running"));
    assert!(page.contains("6 accounts"));
    assert!(page.contains("Start all"));
    assert!(
        page.contains(TOKEN),
        "the forms must carry this run's token"
    );
}

#[tokio::test]
async fn a_log_line_cannot_become_markup() {
    let console = Fake::new();
    let page = body(
        app(console)
            .oneshot(get("/", ADDRESS))
            .await
            .expect("router"),
    )
    .await;
    assert!(page.contains("&lt;script&gt;alert(1)&lt;/script&gt;"));
    assert!(!page.contains("<script>alert(1)</script>"));
}

#[tokio::test]
async fn an_action_without_the_token_changes_nothing() {
    let console = Fake::new();
    let response = app(console.clone())
        .oneshot(post("/action/stop-all", "token=guessed"))
        .await
        .expect("router");
    assert_eq!(response.status(), StatusCode::FORBIDDEN);
    assert!(console.actions().is_empty());
}

#[tokio::test]
async fn an_action_with_the_token_is_started() {
    let console = Fake::new();
    let response = app(console.clone())
        .oneshot(post("/action/restart-origin", &format!("token={TOKEN}")))
        .await
        .expect("router");
    assert_eq!(response.status(), StatusCode::SEE_OTHER);
    assert_eq!(console.actions(), vec![Action::RestartOrigin]);
}

#[tokio::test]
async fn an_action_the_page_never_offered_is_a_404() {
    let console = Fake::new();
    let response = app(console.clone())
        .oneshot(post("/action/drop-database", &format!("token={TOKEN}")))
        .await
        .expect("router");
    assert_eq!(response.status(), StatusCode::NOT_FOUND);
    assert!(console.actions().is_empty());
}

#[tokio::test]
async fn a_name_that_resolves_to_loopback_is_not_the_panel() {
    let console = Fake::new();
    let response = app(console)
        .oneshot(get("/", "rebind.example:9002"))
        .await
        .expect("router");
    assert_eq!(response.status(), StatusCode::MISDIRECTED_REQUEST);
}

#[tokio::test]
async fn a_cross_site_form_is_refused_even_with_the_token() {
    let console = Fake::new();
    let request = Request::builder()
        .method("POST")
        .uri("/action/backup")
        .header(header::HOST, ADDRESS)
        .header(header::ORIGIN, "https://evil.example")
        .header(header::CONTENT_TYPE, "application/x-www-form-urlencoded")
        .body(Body::from(format!("token={TOKEN}")))
        .expect("a request");
    let response = app(console.clone()).oneshot(request).await.expect("router");
    assert_eq!(response.status(), StatusCode::FORBIDDEN);
    assert!(console.actions().is_empty());
}

#[tokio::test]
async fn localhost_is_the_same_panel() {
    let console = Fake::new();
    let response = app(console)
        .oneshot(get("/", "localhost:9002"))
        .await
        .expect("router");
    assert_eq!(response.status(), StatusCode::OK);
}

#[tokio::test]
async fn the_state_endpoint_is_the_page_without_the_markup() {
    let console = Fake::new();
    let response = app(console)
        .oneshot(get("/api/state", ADDRESS))
        .await
        .expect("router");
    assert_eq!(response.status(), StatusCode::OK);
    let json = body(response).await;
    assert!(json.contains("\"decayorigin\""));
    assert!(json.contains("\"accounts\":6"));
}

#[tokio::test]
async fn the_page_refreshes_unless_it_was_paused() {
    let console = Fake::new();
    let live = body(
        app(console.clone())
            .oneshot(get("/", ADDRESS))
            .await
            .expect("router"),
    )
    .await;
    assert!(live.contains("http-equiv=\"refresh\""));
    let paused = body(
        app(console)
            .oneshot(get("/?still=1", ADDRESS))
            .await
            .expect("router"),
    )
    .await;
    assert!(!paused.contains("http-equiv=\"refresh\""));
    assert!(paused.contains("resume"));
}

#[test]
fn every_slug_round_trips_and_nothing_else_does() {
    for action in Action::ALL {
        assert_eq!(Action::from_slug(action.slug()), Some(action));
    }
    assert_eq!(Action::from_slug("install"), None);
    assert_eq!(Action::from_slug(""), None);
}

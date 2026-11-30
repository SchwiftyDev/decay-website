//! Route-level tests over the real router.
//!
//! The plan named `cargo test -p decay-web --test routes` as an acceptance command that did not exist. This is it:
//! `AppState::build` from a real configuration, `routes::router` over it, and requests through the same middleware a
//! browser or an editor reaches. No socket, because `tower::ServiceExt::oneshot` drives the router in-process - but no
//! handler called directly either, so a route that is not mounted fails here the way it fails in production.
//!
//! The cases are the publish path's (`R-MANIFEST-PUBLISH`): the ticket's two credentials, ownership, the compare-and-swap
//! over HTTP, the public read, and the bodies the route refuses before the database sees them.
//!
//! Skipped, with a printed reason, when `TEST_POSTGRES_URL` is unset - a skipped run is not a pass:
//!
//! ```text
//! bash scripts/local_postgres.sh
//! TEST_POSTGRES_URL=postgres://decay@127.0.0.1:55435/decay_test cargo test -p decay-web --test routes
//! ```
#![allow(clippy::expect_used, clippy::panic, clippy::unwrap_used)]

use std::time::{SystemTime, UNIX_EPOCH};

use axum::Router;
use axum::body::Body;
use axum::http::{Request, StatusCode, header};
use http_body_util::BodyExt;
use serde_json::{Value, json};
use sqlx::PgPool;
use sqlx::postgres::PgPoolOptions;
use tower::ServiceExt;
use uuid::Uuid;

use decay_web::app::AppState;
use decay_web::auth::device::{DeviceRequest, Poll};
use decay_web::auth::session::{AuthLevel, AuthMethod};
use decay_web::config::Settings;
use decay_web::crypto::hash_password;
use decay_web::data::accounts::{
    AccountRole, Accounts, CreateOutcome, NewAccount, RECOVERY_CODE_COUNT, RecoveryCodeHash,
};
use decay_web::ids::Pseudonym;
use decay_web::routes;
use decay_web::shutdown::Shutdown;

/// 43 base64url characters: the shape a `LocalKey` is written in.
const TEST_KEY: &str = "AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA";

struct Harness {
    app: Router,
    state: AppState,
    pool: PgPool,
}

fn settings_toml(dsn: &str) -> String {
    // Forward slashes: a TOML basic string reads a backslash as an escape, and TOML has no Windows path type.
    let static_dir = concat!(env!("CARGO_MANIFEST_DIR"), "/../../static").replace('\\', "/");
    include_str!("../../../config/development.toml")
        .replace("url = \"\"", &format!("url = \"{dsn}\""))
        .replace(
            "static_dir = \"static\"",
            &format!("static_dir = \"{static_dir}\""),
        )
        // A publish ticket exists only when a key does. The key is web-local and never a platform one, which is why a
        // test can use a constant and a deployment cannot.
        .replace(
            "[security]\n",
            &format!("[security]\nedge_mode = \"off\"\npublish_hmac_key = \"{TEST_KEY}\"\n"),
        )
}

/// A throwaway account and one experience of it.
async fn owned(pool: &PgPool) -> (Pseudonym, String) {
    let accounts = Accounts::new(pool.clone());
    let suffix = Uuid::new_v4().simple().to_string();
    let pseudonym = format!("acct_{}", &suffix[..24]);
    let hash = hash_password("correct horse battery staple").expect("hash");
    let recovery = (0..RECOVERY_CODE_COUNT)
        .map(|index| RecoveryCodeHash {
            id: format!("{index:08x}"),
            argon2id: hash.clone(),
        })
        .collect();
    let outcome = accounts
        .create(&NewAccount {
            pseudonym: pseudonym.clone(),
            handle: format!("u{}", &suffix[..10]),
            role: AccountRole::Player,
            password_hash: hash,
            recovery,
            created_at: 1_000,
        })
        .await
        .expect("create account");
    let CreateOutcome::Created(id) = outcome else {
        panic!("a fresh handle was taken");
    };
    // A complete profile, because the site sends an unfinished session to `/welcome` before any handler runs: a fixture
    // without one would test the viewer guard on every case rather than the route it means to drive.
    sqlx::query("UPDATE account SET display_name = $1, date_of_birth = $2 WHERE pseudonym = $3")
        .bind(format!("u{}", &suffix[..10]))
        .bind("2000-01-01")
        .bind(&pseudonym)
        .execute(pool)
        .await
        .expect("complete the profile");
    let handle = format!("e{}", &suffix[..10]);
    sqlx::query(
        "INSERT INTO experience (id, account_id, handle, created_at) VALUES ($1, $2, $3, $4)",
    )
    .bind(Uuid::new_v4())
    .bind(id)
    .bind(&handle)
    .bind(1_000_i64)
    .execute(pool)
    .await
    .expect("create experience");
    (Pseudonym::parse(&pseudonym).expect("pseudonym"), handle)
}

fn now() -> i64 {
    // Unix seconds since 1970 fit i64 by a margin of centuries, and the conversion says so rather than casting.
    i64::try_from(
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .expect("clock")
            .as_secs(),
    )
    .expect("unix seconds fit i64")
}

async fn harness() -> Option<Harness> {
    let dsn = std::env::var("TEST_POSTGRES_URL")
        .ok()
        .filter(|value| !value.trim().is_empty())?;
    let pool = PgPoolOptions::new()
        .max_connections(4)
        .connect(&dsn)
        .await
        .expect("connect to TEST_POSTGRES_URL");
    sqlx::migrate!("../../migrations")
        .run(&pool)
        .await
        .expect("apply migrations");
    let settings = Settings::from_toml_at(&settings_toml(&dsn), now()).expect("settings");
    let state = AppState::build(settings, None, Shutdown::new())
        .await
        .expect("app state");
    let app = routes::router(state.clone());
    Some(Harness { app, state, pool })
}

/// The editor's credential: an approved device chain, polled into a refresh token.
///
/// The flow is reached through the state rather than through `/v1/editor/device`, because approval is a *browser* acting
/// on a code a person typed, and a route that approved its own start would be the hole the flow exists to close.
async fn editor_refresh(state: &AppState, pseudonym: &Pseudonym) -> String {
    let at = now();
    let started = state
        .device_flow
        .start(
            DeviceRequest::parse("studio-pc", "windows").expect("device request"),
            at,
        )
        .await
        .expect("start device flow");
    state
        .device_flow
        .approve(&started.user_code, pseudonym, at + 1)
        .await
        .expect("approve");
    match state
        .device_flow
        .poll(&started.device_code, at + 2)
        .await
        .expect("poll")
    {
        Poll::Approved { refresh, .. } => refresh.expose().to_owned(),
        other => panic!("an approved device produced {other:?}"),
    }
}

/// The host and origin the development configuration names, which the host/origin guard checks before any handler. A test
/// that skipped them would be testing the guard and calling it a route.
const HOST: &str = "127.0.0.1:8080";
const ORIGIN: &str = "http://127.0.0.1:8080";

async fn post_json(app: &Router, path: &str, body: &Value) -> (StatusCode, Value) {
    let request = Request::builder()
        .method("POST")
        .uri(path)
        .header(header::HOST, HOST)
        .header(header::ORIGIN, ORIGIN)
        .header("sec-fetch-site", "same-origin")
        .header(header::CONTENT_TYPE, "application/json")
        .body(Body::from(body.to_string()))
        .expect("request");
    send(app, request).await
}

async fn get_json(app: &Router, path: &str) -> (StatusCode, Value) {
    let request = Request::builder()
        .method("GET")
        .uri(path)
        .header(header::HOST, HOST)
        .body(Body::empty())
        .expect("request");
    send(app, request).await
}

async fn send(app: &Router, request: Request<Body>) -> (StatusCode, Value) {
    let response = app.clone().oneshot(request).await.expect("router answered");
    let status = response.status();
    let bytes = response
        .into_body()
        .collect()
        .await
        .expect("body")
        .to_bytes();
    (
        status,
        serde_json::from_slice(&bytes).unwrap_or(Value::Null),
    )
}

/// The whole page, for the one assertion that is about what a person reads.
async fn get_page(app: &Router, path: &str) -> (StatusCode, String) {
    let request = Request::builder()
        .method("GET")
        .uri(path)
        .header(header::HOST, HOST)
        .body(Body::empty())
        .expect("request");
    let response = app.clone().oneshot(request).await.expect("router answered");
    let status = response.status();
    let bytes = response
        .into_body()
        .collect()
        .await
        .expect("body")
        .to_bytes();
    (status, String::from_utf8_lossy(&bytes).into_owned())
}

/// One publish, ticket first, so the cases below differ only in what the document states.
async fn publish_head(
    app: &Router,
    refresh: &str,
    handle: &str,
    manifest: Value,
) -> (StatusCode, Value) {
    let ticket = post_json(
        app,
        "/v1/publish/ticket",
        &json!({"experience": handle, "refresh_token": refresh}),
    )
    .await;
    let value = ticket.1["ticket"].as_str().expect("ticket").to_owned();
    post_json(
        app,
        "/v1/publish/manifest",
        &json!({"ticket": value, "manifest": manifest}),
    )
    .await
}

fn head(manifest: &str, previous: Option<&str>) -> Value {
    json!({
        "manifest": manifest,
        "document": "d".repeat(64),
        "previous": previous,
        "mirrors": ["https://mirror.example/bundles"],
        "signer": "e".repeat(64),
        "signature": "f".repeat(128),
    })
}

#[tokio::test]
async fn a_ticket_needs_a_credential_and_accepts_the_editors() {
    let Some(harness) = harness().await else {
        println!("SKIP routes: TEST_POSTGRES_URL is unset");
        return;
    };
    let (pseudonym, handle) = owned(&harness.pool).await;

    let anonymous = post_json(
        &harness.app,
        "/v1/publish/ticket",
        &json!({"experience": handle}),
    )
    .await;
    assert_eq!(
        anonymous.0,
        StatusCode::UNAUTHORIZED,
        "a ticket with no credential is a ticket nobody may have"
    );

    let refresh = editor_refresh(&harness.state, &pseudonym).await;
    let ticket = post_json(
        &harness.app,
        "/v1/publish/ticket",
        &json!({"experience": handle, "refresh_token": refresh}),
    )
    .await;
    assert_eq!(ticket.0, StatusCode::OK, "device ticket: {:?}", ticket.1);
    let ticket_value = ticket.1["ticket"].as_str().expect("ticket").to_owned();
    assert!(
        ticket_value.starts_with("v1."),
        "the ticket is the site's own MAC, not a bare token"
    );
    assert_eq!(ticket.1["experience"], json!(handle));
}

#[tokio::test]
async fn a_head_is_written_once_and_a_second_publisher_conflicts() {
    let Some(harness) = harness().await else {
        println!("SKIP routes: TEST_POSTGRES_URL is unset");
        return;
    };
    let (pseudonym, handle) = owned(&harness.pool).await;
    let refresh = editor_refresh(&harness.state, &pseudonym).await;
    let ticket = post_json(
        &harness.app,
        "/v1/publish/ticket",
        &json!({"experience": handle, "refresh_token": refresh}),
    )
    .await;
    let ticket_value = ticket.1["ticket"].as_str().expect("ticket").to_owned();

    let first = post_json(
        &harness.app,
        "/v1/publish/manifest",
        &json!({"ticket": ticket_value, "manifest": head(&"a".repeat(64), None)}),
    )
    .await;
    assert_eq!(first.0, StatusCode::OK, "first publish: {:?}", first.1);
    assert_eq!(first.1["manifest"], json!("a".repeat(64)));

    // The same `previous` again: somebody else has moved the head, and the answer names what it collided with.
    let stale = post_json(
        &harness.app,
        "/v1/publish/manifest",
        &json!({"ticket": ticket_value, "manifest": head(&"b".repeat(64), None)}),
    )
    .await;
    assert_eq!(stale.0, StatusCode::CONFLICT);
    assert_eq!(
        stale.1["head"],
        json!("a".repeat(64)),
        "a conflict says what the head is, so a rebase can name it"
    );

    let read = get_json(&harness.app, &format!("/v1/experiences/{handle}/manifest")).await;
    assert_eq!(read.0, StatusCode::OK, "head read: {:?}", read.1);
    assert_eq!(read.1["manifest"], json!("a".repeat(64)));
    assert_eq!(read.1["signer"], json!("e".repeat(64)));
}

#[tokio::test]
async fn another_account_cannot_ticket_an_experience_it_does_not_own() {
    let Some(harness) = harness().await else {
        println!("SKIP routes: TEST_POSTGRES_URL is unset");
        return;
    };
    let (_owner, handle) = owned(&harness.pool).await;
    let (stranger, _own) = owned(&harness.pool).await;
    let refresh = editor_refresh(&harness.state, &stranger).await;
    let ticket = post_json(
        &harness.app,
        "/v1/publish/ticket",
        &json!({"experience": handle, "refresh_token": refresh}),
    )
    .await;
    assert_eq!(
        ticket.0,
        StatusCode::NOT_FOUND,
        "ownership is the question, and the answer says nothing about an experience this account does not own"
    );
}

#[tokio::test]
async fn the_route_refuses_a_body_the_table_would_have_to_refuse() {
    let Some(harness) = harness().await else {
        println!("SKIP routes: TEST_POSTGRES_URL is unset");
        return;
    };
    let (pseudonym, handle) = owned(&harness.pool).await;
    let refresh = editor_refresh(&harness.state, &pseudonym).await;
    let ticket = post_json(
        &harness.app,
        "/v1/publish/ticket",
        &json!({"experience": handle, "refresh_token": refresh}),
    )
    .await;
    let ticket_value = ticket.1["ticket"].as_str().expect("ticket").to_owned();

    let mut unmirrored = head(&"a".repeat(64), None);
    unmirrored["mirrors"] = json!([]);
    let refused = post_json(
        &harness.app,
        "/v1/publish/manifest",
        &json!({"ticket": ticket_value, "manifest": unmirrored}),
    )
    .await;
    assert_eq!(
        refused.0,
        StatusCode::BAD_REQUEST,
        "a manifest nobody can fetch is refused before it is stored"
    );

    let forged = post_json(
        &harness.app,
        "/v1/publish/manifest",
        &json!({"ticket": "v1.forged", "manifest": head(&"a".repeat(64), None)}),
    )
    .await;
    assert_eq!(forged.0, StatusCode::UNAUTHORIZED);

    // Nothing above wrote a head, so the public read still says there is none.
    let read = get_json(&harness.app, &format!("/v1/experiences/{handle}/manifest")).await;
    assert_eq!(read.0, StatusCode::NOT_FOUND);
}

/// A browser session and the CSRF token bound to it, issued the way the site issues both.
///
/// The token is reached through the state rather than through a page: a page's form is the browser's door to the same
/// value, and a test that scraped one would be testing the template.
async fn browser(state: &AppState, pseudonym: &Pseudonym) -> (String, String) {
    let issued = state
        .sessions
        .create(
            pseudonym.clone(),
            AuthLevel::Authenticated,
            vec![AuthMethod::Password],
            3_600,
        )
        .await
        .expect("session");
    let csrf = state
        .csrf
        .issue(issued.token.hash().as_bytes(), now())
        .expect("csrf");
    (issued.token.expose().to_owned(), csrf)
}

/// A request as a signed-in browser: the session cookie, the CSRF header, and the guard's two headers.
async fn post_json_as(
    app: &Router,
    path: &str,
    body: &Value,
    cookie: &str,
    csrf: Option<&str>,
) -> (StatusCode, Value) {
    let mut request = Request::builder()
        .method("POST")
        .uri(path)
        .header(header::HOST, HOST)
        .header(header::ORIGIN, ORIGIN)
        .header("sec-fetch-site", "same-origin")
        .header(header::CONTENT_TYPE, "application/json")
        .header(
            header::COOKIE,
            format!("{}={cookie}", decay_web::auth::session::SESSION_COOKIE),
        );
    if let Some(token) = csrf {
        request = request.header("x-csrf-token", token);
    }
    let request = request.body(Body::from(body.to_string())).expect("request");
    send(app, request).await
}

/// The creator path, start to finish, through the router: sign in, claim a name, publish a head on it, read it back.
///
/// The claim is the step that did not exist - nothing in the site wrote an `experience` row, so a ticket always answered
/// 404 and the ticket flow's only callers were tests that seeded the row by hand. This case seeds nothing.
#[tokio::test]
async fn a_creator_claims_a_name_and_publishes_a_head_on_it() {
    let Some(harness) = harness().await else {
        println!("SKIP routes: TEST_POSTGRES_URL is unset");
        return;
    };
    let (pseudonym, _seeded) = owned(&harness.pool).await;
    let (cookie, csrf) = browser(&harness.state, &pseudonym).await;
    let handle = format!("c{}", &Uuid::new_v4().simple().to_string()[..10]);

    let anonymous = post_json(&harness.app, "/v1/experiences", &json!({"handle": handle})).await;
    assert_eq!(
        anonymous.0,
        StatusCode::UNAUTHORIZED,
        "a name is claimed by an account, and an anonymous caller has none"
    );

    let unbound = post_json_as(
        &harness.app,
        "/v1/experiences",
        &json!({"handle": handle}),
        &cookie,
        None,
    )
    .await;
    assert_eq!(
        unbound.0,
        StatusCode::FORBIDDEN,
        "a claim without its CSRF token is refused before the name is looked at"
    );

    let invalid = post_json_as(
        &harness.app,
        "/v1/experiences",
        &json!({"handle": "Not A Name"}),
        &cookie,
        Some(&csrf),
    )
    .await;
    assert_eq!(
        invalid.0,
        StatusCode::BAD_REQUEST,
        "the column's rules are answered as a rule, not as a database error: {:?}",
        invalid.1
    );

    let claimed = post_json_as(
        &harness.app,
        "/v1/experiences",
        &json!({"handle": handle}),
        &cookie,
        Some(&csrf),
    )
    .await;
    assert_eq!(claimed.0, StatusCode::CREATED, "claim: {:?}", claimed.1);
    assert_eq!(claimed.1["handle"], json!(handle));
    assert_eq!(
        claimed.1["url"],
        json!(format!("/experiences/{handle}")),
        "the answer names the page the name is now on"
    );

    let again = post_json_as(
        &harness.app,
        "/v1/experiences",
        &json!({"handle": handle}),
        &cookie,
        Some(&csrf),
    )
    .await;
    assert_eq!(
        again.0,
        StatusCode::CONFLICT,
        "a claimed name is not claimable twice"
    );

    // The rest of the path is the one the ticket tests already drive, with the experience this account just claimed
    // rather than one the test inserted. If the claim wrote a row a ticket cannot name, this fails here.
    let refresh = editor_refresh(&harness.state, &pseudonym).await;
    let ticket = post_json(
        &harness.app,
        "/v1/publish/ticket",
        &json!({"experience": handle, "refresh_token": refresh}),
    )
    .await;
    assert_eq!(ticket.0, StatusCode::OK, "ticket: {:?}", ticket.1);
    let ticket_value = ticket.1["ticket"].as_str().expect("ticket").to_owned();

    let manifest = "1".repeat(64);
    let published = post_json(
        &harness.app,
        "/v1/publish/manifest",
        &json!({"ticket": ticket_value, "manifest": head(&manifest, None)}),
    )
    .await;
    assert_eq!(published.0, StatusCode::OK, "publish: {:?}", published.1);

    let read_back = get_json(&harness.app, &format!("/v1/experiences/{handle}/manifest")).await;
    assert_eq!(read_back.0, StatusCode::OK);
    assert_eq!(
        read_back.1["manifest"],
        json!(manifest),
        "the name a creator claimed is the name a player installs"
    );
}

/// A form post as a browser makes it: the session cookie, the token in the body, and the guard's headers.
async fn post_form(
    app: &Router,
    path: &str,
    fields: &[(&str, &str)],
    cookie: Option<&str>,
) -> (StatusCode, Option<String>, String) {
    let body = url::form_urlencoded::Serializer::new(String::new())
        .extend_pairs(fields.iter().copied())
        .finish();
    let mut request = Request::builder()
        .method("POST")
        .uri(path)
        .header(header::HOST, HOST)
        .header(header::ORIGIN, ORIGIN)
        .header("sec-fetch-site", "same-origin")
        .header(header::CONTENT_TYPE, "application/x-www-form-urlencoded");
    if let Some(cookie) = cookie {
        request = request.header(
            header::COOKIE,
            format!("{}={cookie}", decay_web::auth::session::SESSION_COOKIE),
        );
    }
    let request = request.body(Body::from(body)).expect("request");
    let response = app.clone().oneshot(request).await.expect("router answered");
    let status = response.status();
    let location = response
        .headers()
        .get(header::LOCATION)
        .and_then(|value| value.to_str().ok())
        .map(str::to_owned);
    let bytes = response
        .into_body()
        .collect()
        .await
        .expect("body")
        .to_bytes();
    (
        status,
        location,
        String::from_utf8_lossy(&bytes).into_owned(),
    )
}

/// The claim a person makes: the form on `/experiences`, not the JSON route an editor calls.
///
/// The step existed as `/v1/experiences` and had no page, so a creator with a browser could sign up and still have
/// nothing to publish to. This drives the form the page actually renders: no session is a sign-in, no token is a
/// 403, and a refusal comes back as the page with the reason and the name still in the box.
#[tokio::test]
async fn a_creator_claims_a_name_from_the_page_form() {
    let Some(harness) = harness().await else {
        println!("SKIP routes: TEST_POSTGRES_URL is unset");
        return;
    };
    let (pseudonym, _seeded) = owned(&harness.pool).await;
    let (cookie, csrf) = browser(&harness.state, &pseudonym).await;
    let handle = format!("f{}", &Uuid::new_v4().simple().to_string()[..10]);

    let anonymous = post_form(
        &harness.app,
        "/claim",
        &[("csrf_token", &csrf), ("handle", &handle)],
        None,
    )
    .await;
    assert_eq!(
        anonymous.0,
        StatusCode::SEE_OTHER,
        "a form post with no session is a person who has to sign in first"
    );
    assert_eq!(
        anonymous.1.as_deref(),
        Some("/login?next=/experiences"),
        "and it comes back to the page it was pressed on"
    );

    let unbound = post_form(
        &harness.app,
        "/claim",
        &[("handle", &handle)],
        Some(&cookie),
    )
    .await;
    assert_eq!(
        unbound.0,
        StatusCode::FORBIDDEN,
        "the token is what makes a post this browser's"
    );

    let invalid = post_form(
        &harness.app,
        "/claim",
        &[("csrf_token", &csrf), ("handle", "Not A Name")],
        Some(&cookie),
    )
    .await;
    assert_eq!(invalid.0, StatusCode::BAD_REQUEST);
    assert!(
        invalid.2.contains("3 to 32 characters"),
        "a refusal is the page with the rule in it, not a bare status: {}",
        &invalid.2[..invalid.2.len().min(300)]
    );
    assert!(
        invalid.2.contains("Not A Name") || invalid.2.contains("not a name"),
        "the refused name is still in the box"
    );

    let claimed = post_form(
        &harness.app,
        "/claim",
        &[("csrf_token", &csrf), ("handle", &handle)],
        Some(&cookie),
    )
    .await;
    assert_eq!(
        claimed.0,
        StatusCode::SEE_OTHER,
        "a claim lands on the page the name now has"
    );
    let landing = format!("/experiences/{handle}");
    assert_eq!(claimed.1.as_deref(), Some(landing.as_str()));

    // The name now has a page of its own. The list is paged and ordered by handle, so a fresh name is not promised to
    // be on the first page of a database every other test has written to; its own page is where the redirect lands.
    let page = Request::builder()
        .method("GET")
        .uri(&landing)
        .header(header::HOST, HOST)
        .body(Body::empty())
        .expect("request");
    let response = harness.app.clone().oneshot(page).await.expect("router");
    assert_eq!(response.status(), StatusCode::OK);
    let bytes = response
        .into_body()
        .collect()
        .await
        .expect("body")
        .to_bytes();
    let html = String::from_utf8_lossy(&bytes);
    assert!(
        html.contains(&handle),
        "the name a creator claimed is the page the claim sent them to"
    );

    let again = post_form(
        &harness.app,
        "/claim",
        &[("csrf_token", &csrf), ("handle", &handle)],
        Some(&cookie),
    )
    .await;
    assert_eq!(again.0, StatusCode::CONFLICT);
    assert!(
        again.2.contains("already taken"),
        "the conflict says which name is taken and keeps it in the box"
    );
    assert!(again.2.contains(&handle));
}

/// `R-HOST-AXES`, `R-LISTING-SCOPE` and `R-DIRECTORY-OWNER` over HTTP: the page's four reachable states, decided by the
/// row the publish wrote rather than by a constant in the route.
///
/// The fifth state (`Rows`) needs a directory that answers, which is `servers::section`'s unit tests' job and a drill's
/// job with a real socket - an integration test that called the network would be slow, flaky and would not prove the
/// parse. What it proves here is the wiring: the document's facts reach the table, and the page honours them.
#[tokio::test]
async fn the_page_renders_the_documented_server_state() {
    let Some(harness) = harness().await else {
        println!("SKIP routes: TEST_POSTGRES_URL is unset");
        return;
    };
    let (pseudonym, handle) = owned(&harness.pool).await;
    let refresh = editor_refresh(&harness.state, &pseudonym).await;

    // A dedicated world with no directory: the page cannot ask, and says so instead of "no servers online".
    let mut first = head(&"a".repeat(64), None);
    first["host"] = json!("dedicated");
    let published = publish_head(&harness.app, &refresh, &handle, first).await;
    assert_eq!(published.0, StatusCode::OK, "publish: {:?}", published.1);
    let (status, page) = get_page(&harness.app, &format!("/experiences/{handle}")).await;
    assert_eq!(status, StatusCode::OK);
    assert!(
        page.contains("has not published a directory"),
        "a dedicated world with no URL says exactly that: {page}"
    );

    // The author's visibility is honoured before any fetch: an unlisted page shows nothing about servers.
    let mut hidden = head(&"b".repeat(64), Some(&"a".repeat(64)));
    hidden["host"] = json!("dedicated");
    hidden["listing"] = json!("unlisted");
    assert_eq!(
        publish_head(&harness.app, &refresh, &handle, hidden)
            .await
            .0,
        StatusCode::OK
    );
    let (_, page) = get_page(&harness.app, &format!("/experiences/{handle}")).await;
    assert!(
        page.contains("Servers are hidden for this experience."),
        "an unlisted experience hides the section: {page}"
    );

    // Back to the default: a client-hosted world has no server row, whatever the directory would hold.
    let client = head(&"c".repeat(64), Some(&"b".repeat(64)));
    assert_eq!(
        publish_head(&harness.app, &refresh, &handle, client.clone())
            .await
            .0,
        StatusCode::OK
    );
    let (_, page) = get_page(&harness.app, &format!("/experiences/{handle}")).await;
    assert!(
        page.contains("Play on this PC."),
        "a client-hosted world plays on this PC: {page}"
    );

    // A URL the page's fetcher could not use is refused at publish rather than stored and apologised for forever.
    let mut bad = head(&"d".repeat(64), Some(&"c".repeat(64)));
    bad["host"] = json!("dedicated");
    bad["directory"] = json!("http://directory.example/v1/directory");
    assert_eq!(
        publish_head(&harness.app, &refresh, &handle, bad).await.0,
        StatusCode::BAD_REQUEST
    );

    // The one the fetcher can ask is stored as the document stated it, and travels back in the answer.
    let mut good = head(&"e".repeat(64), Some(&"c".repeat(64)));
    good["host"] = json!("dedicated");
    good["directory"] = json!("https://directory.example/v1/directory");
    let stored = publish_head(&harness.app, &refresh, &handle, good).await;
    assert_eq!(stored.0, StatusCode::OK, "publish: {:?}", stored.1);
    assert_eq!(
        stored.1["directory"],
        json!("https://directory.example/v1/directory")
    );
    assert_eq!(stored.1["host"], json!("dedicated"));
}

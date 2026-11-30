//! The worker's HTTP surface: three routes, all loopback, all about bytes.
//!
//! `PUT /objects/{sha256}` is the upload, `POST /shutdown` is the off switch a supervisor asks for when it adopts a
//! worker left behind by a killed origin. `HEAD /objects/{sha256}` answers presence before an upload is attempted,
//! `GET /objects/{sha256}` reads one object back (the origin reads the manifest it was just given so it can check the
//! entry table), and `GET /healthz` is what the supervisor polls. There is no `GET /objects` returning an index: R2
//! serves no listing to the world and neither does this, because the prefix is not enumerable by design (D3).

use std::sync::Arc;

use axum::body::Bytes;
use axum::extract::{Path, State};
use axum::http::{HeaderMap, StatusCode, header};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, put};
use axum::{Json, Router};
use serde_json::json;

use crate::error::Refusal;
use crate::object_store::{ObjectOutcome, ObjectStore, object_key};
use crate::sigv4::sha256_hex;

/// The ceilings the worker enforces on its side of the wire.
#[derive(Debug, Clone, Copy)]
pub struct Caps {
    /// Most bytes one object may have. The origin enforces the reservation; this refuses anything above the platform
    /// cap even if the origin asks for more, so a compromised caller cannot turn the worker into an unbounded sink.
    pub max_bytes: u64,
}

impl Default for Caps {
    fn default() -> Self {
        // 4 MiB: D8's per-object cap.
        Self {
            max_bytes: 4 * 1024 * 1024,
        }
    }
}

struct State_ {
    store: Arc<dyn ObjectStore>,
    caps: Caps,
    /// Present when the server can be asked to stop. A worker started by hand has no one to ask.
    control: Option<Arc<Control>>,
}

/// The worker's off switch, for the process that supervises it.
///
/// **Why the worker has one.** A supervised child dies with its parent only while the parent is alive to reap it. A
/// parent killed outright - a crash, `taskkill /F`, the SCM timing out a hung stop - leaves the child holding the port,
/// and the next origin cannot start its own. The supervisor therefore *adopts* what it finds: it asks the worker on its
/// configured loopback port to stop, waits for the port to close, and starts its own child. That request is safe to
/// expose because the port is loopback and the process is the one the configuration already trusts with a bucket token.
#[derive(Debug, Default)]
pub struct Control {
    stop: tokio::sync::Notify,
}

impl Control {
    /// A control that no request has triggered yet.
    #[must_use]
    pub fn new() -> Arc<Self> {
        Arc::new(Self::default())
    }

    /// Ask the server to stop.
    pub fn trigger(&self) {
        self.stop.notify_waiters();
    }

    /// Resolve once a stop has been asked for.
    pub async fn wait(&self) {
        self.stop.notified().await;
    }
}

/// Build the router. `DefaultBodyLimit` is the cap plus one byte so an oversize body is rejected by the length check
/// rather than by axum's extractor, which would answer a status with no number in it.
pub fn worker(store: Arc<dyn ObjectStore>, caps: Caps) -> Router {
    assemble(store, caps, None)
}

/// The router with an off switch, for a process that supervises this one.
pub fn supervised_worker(store: Arc<dyn ObjectStore>, caps: Caps, control: Arc<Control>) -> Router {
    assemble(store, caps, Some(control))
}

fn assemble(store: Arc<dyn ObjectStore>, caps: Caps, control: Option<Arc<Control>>) -> Router {
    let state = Arc::new(State_ {
        store,
        caps,
        control,
    });
    Router::new()
        .route("/healthz", get(health))
        .route("/shutdown", axum::routing::post(shutdown))
        .route("/objects/{hash}", put(upload).head(present).get(fetch))
        .route("/objects/{hash}/", put(upload).head(present).get(fetch))
        // The site's pages: the renderer's content-addressed objects and the one mutable map. Same loopback hop, same
        // no-token-outside-this-process rule; the key names which object.
        .route("/site/{*key}", put(site_page))
        .layer(axum::extract::DefaultBodyLimit::max(
            usize::try_from(caps.max_bytes).unwrap_or(usize::MAX),
        ))
        .with_state(state)
}

async fn health() -> Response {
    (StatusCode::OK, "ok").into_response()
}

/// Stop the server. Answered before the stop takes effect, so the caller sees an accepted request rather than a
/// connection closed mid-reply; a worker started by hand answers 409 and keeps serving.
async fn shutdown(State(state): State<Arc<State_>>) -> Response {
    match &state.control {
        Some(control) => {
            control.trigger();
            (StatusCode::ACCEPTED, "stopping").into_response()
        }
        None => (
            StatusCode::CONFLICT,
            Json(json!({ "error": "not-supervised",
                         "sentence": "this worker was started by hand; stop the process instead" })),
        )
            .into_response(),
    }
}

fn json_refusal(refusal: &Refusal) -> Response {
    (
        StatusCode::from_u16(refusal.status).unwrap_or(StatusCode::BAD_REQUEST),
        Json(json!({ "error": refusal.code, "sentence": refusal.sentence })),
    )
        .into_response()
}

async fn present(State(state): State<Arc<State_>>, Path(hash): Path<String>) -> Response {
    let Ok(key) = object_key(&hash) else {
        return json_refusal(&Refusal::bad_hash(&hash));
    };
    match state.store.head(&key).await {
        Ok(Some(bytes)) => {
            let mut response = StatusCode::OK.into_response();
            let value = header::HeaderValue::from_str(&bytes.to_string())
                .unwrap_or_else(|_| header::HeaderValue::from_static("0"));
            response.headers_mut().insert("x-decay-bytes", value);
            response
        }
        Ok(None) => StatusCode::NOT_FOUND.into_response(),
        Err(error) => (StatusCode::from_u16(error.status()).unwrap_or(StatusCode::BAD_GATEWAY))
            .into_response(),
    }
}

/// One object, read back. The bytes are the object; a missing key is a bare 404, the same answer R2 gives.
async fn fetch(State(state): State<Arc<State_>>, Path(hash): Path<String>) -> Response {
    let Ok(key) = object_key(&hash) else {
        return json_refusal(&Refusal::bad_hash(&hash));
    };
    match state.store.get(&key).await {
        Ok(Some(bytes)) => {
            let mut response = (StatusCode::OK, bytes).into_response();
            response.headers_mut().insert(
                header::CONTENT_TYPE,
                header::HeaderValue::from_static("application/octet-stream"),
            );
            response
        }
        Ok(None) => StatusCode::NOT_FOUND.into_response(),
        Err(error) => (StatusCode::from_u16(error.status()).unwrap_or(StatusCode::BAD_GATEWAY))
            .into_response(),
    }
}

/// One upload: length, digest, then absence.
///
/// The declared length is checked before the body is read. The body is then read and hashed, and a body longer than the
/// allowance is refused with the number in the sentence. Only then does the store see a byte, and it sees them with
/// `If-None-Match: *`, so the object is either created by this request or already present.
async fn upload(
    State(state): State<Arc<State_>>,
    Path(hash): Path<String>,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    let Ok(key) = object_key(&hash) else {
        return json_refusal(&Refusal::bad_hash(&hash));
    };
    let allowed = headers
        .get("x-decay-allowed-bytes")
        .and_then(|value| value.to_str().ok())
        .and_then(|value| value.parse::<u64>().ok())
        .map_or(state.caps.max_bytes, |value| {
            value.min(state.caps.max_bytes)
        });
    // Declared length first: an honest client says how much it is sending, and a body that says 9 MiB is refused
    // without being read at all.
    if let Some(declared) = headers
        .get(header::CONTENT_LENGTH)
        .and_then(|value| value.to_str().ok())
        .and_then(|value| value.parse::<u64>().ok())
        && (declared > allowed || declared > state.caps.max_bytes)
    {
        return json_refusal(&Refusal::too_large(
            declared,
            allowed.min(state.caps.max_bytes),
        ));
    }
    let length = u64::try_from(body.len()).unwrap_or(u64::MAX);
    if length > allowed || length > state.caps.max_bytes {
        return json_refusal(&Refusal::too_large(
            length,
            allowed.min(state.caps.max_bytes),
        ));
    }
    let actual = sha256_hex(&body);
    if actual != hash {
        return json_refusal(&Refusal::hash_mismatch(&hash, &actual));
    }
    let content_type = headers
        .get(header::CONTENT_TYPE)
        .and_then(|value| value.to_str().ok())
        .unwrap_or("application/octet-stream");
    match state.store.put_if_absent(&key, &body, content_type).await {
        Ok(outcome) => (
            StatusCode::OK,
            Json(json!({
                "key": key,
                "hash": hash,
                "bytes": length,
                "stored": outcome == ObjectOutcome::Stored,
                "present": true,
            })),
        )
            .into_response(),
        Err(error) => (
            StatusCode::from_u16(error.status()).unwrap_or(StatusCode::BAD_GATEWAY),
            Json(json!({ "error": "store", "sentence": error.to_string() })),
        )
            .into_response(),
    }
}

/// A site key is `site/<segment>/…`: lowercase, no empty segment, no `.` or `..`.
///
/// The renderer writes `site/<slug>/<sha256>.html` and one mutable `site/manifest.json`. Anything else is refused
/// before the store sees it, so a caller cannot use this route to write outside the site prefix.
fn site_key_ok(key: &str) -> bool {
    key.len() <= 200
        && key.starts_with("site/")
        && key.split('/').all(|segment| {
            !segment.is_empty()
                && segment != "."
                && segment != ".."
                && segment.chars().all(|character| {
                    character.is_ascii_lowercase()
                        || character.is_ascii_digit()
                        || matches!(character, '-' | '.' | '_')
                })
        })
}

/// One page object, or the map.
///
/// A page is content-addressed: its name ends with the sha256 of its bytes and it is written only when absent, so a
/// re-render that changes nothing writes nothing. The map is the single mutable key in the bucket and is replaced;
/// it must parse as a version-1 manifest, because a page set nothing can read is worse than an old one.
async fn site_page(
    State(state): State<Arc<State_>>,
    Path(key): Path<String>,
    body: Bytes,
) -> Response {
    if !site_key_ok(&key) {
        return (
            StatusCode::BAD_REQUEST,
            Json(json!({ "error": "bad-key", "sentence": format!("{key} is not a site key") })),
        )
            .into_response();
    }
    let length = u64::try_from(body.len()).unwrap_or(u64::MAX);
    if key == "site/manifest.json" {
        let parsed: Result<serde_json::Value, _> = serde_json::from_slice(&body);
        if !parsed
            .is_ok_and(|value| value.get("version").and_then(serde_json::Value::as_u64) == Some(1))
        {
            return (
                StatusCode::UNPROCESSABLE_ENTITY,
                Json(json!({ "error": "bad-manifest", "sentence": "the map is not a version-1 manifest" })),
            )
                .into_response();
        }
        return match state.store.put(&key, &body, "application/json").await {
            Ok(()) => (
                StatusCode::OK,
                Json(json!({ "key": key, "bytes": length, "stored": true })),
            )
                .into_response(),
            Err(error) => (
                StatusCode::from_u16(error.status()).unwrap_or(StatusCode::BAD_GATEWAY),
                Json(json!({ "error": "store", "sentence": error.to_string() })),
            )
                .into_response(),
        };
    }
    let actual = sha256_hex(&body);
    if !key.ends_with(&format!("/{actual}.html")) {
        return json_refusal(&Refusal::hash_mismatch(&key, &actual));
    }
    match state
        .store
        .put_if_absent(&key, &body, "text/html; charset=utf-8")
        .await
    {
        Ok(outcome) => (
            StatusCode::OK,
            Json(json!({
                "key": key,
                "bytes": length,
                "stored": outcome == ObjectOutcome::Stored,
                "present": true,
            })),
        )
            .into_response(),
        Err(error) => (
            StatusCode::from_u16(error.status()).unwrap_or(StatusCode::BAD_GATEWAY),
            Json(json!({ "error": "store", "sentence": error.to_string() })),
        )
            .into_response(),
    }
}

#[cfg(test)]
mod tests {
    // Tests assert; `expect` is the test's vocabulary, as it is in the crate's own test modules.
    #![allow(clippy::expect_used, clippy::unwrap_used, clippy::panic)]

    use super::*;

    use crate::object_store::{ObjectOutcome, ObjectStore};
    use async_trait::async_trait;
    use axum::body::Body;
    use axum::http::Request;
    use std::collections::BTreeMap;
    use std::sync::Mutex;
    use tower::ServiceExt;

    #[derive(Debug, Default)]
    struct Memory {
        written: Mutex<BTreeMap<String, Vec<u8>>>,
    }

    #[async_trait]
    impl ObjectStore for Memory {
        async fn put_if_absent(
            &self,
            key: &str,
            bytes: &[u8],
            _content_type: &str,
        ) -> crate::Result<ObjectOutcome> {
            let mut written = self.written.lock().expect("lock");
            if written.contains_key(key) {
                return Ok(ObjectOutcome::Existed);
            }
            written.insert(key.to_owned(), bytes.to_vec());
            Ok(ObjectOutcome::Stored)
        }

        async fn put(&self, key: &str, bytes: &[u8], _content_type: &str) -> crate::Result<()> {
            self.written
                .lock()
                .expect("lock")
                .insert(key.to_owned(), bytes.to_vec());
            Ok(())
        }

        async fn head(&self, key: &str) -> crate::Result<Option<u64>> {
            Ok(self
                .written
                .lock()
                .expect("lock")
                .get(key)
                .map(|bytes| bytes.len() as u64))
        }

        async fn get(&self, key: &str) -> crate::Result<Option<Vec<u8>>> {
            Ok(self.written.lock().expect("lock").get(key).cloned())
        }

        async fn delete(&self, key: &str) -> crate::Result<()> {
            self.written.lock().expect("lock").remove(key);
            Ok(())
        }
    }

    fn build() -> (Router, Arc<Memory>) {
        let store = Arc::new(Memory::default());
        (worker(store.clone(), Caps::default()), store)
    }

    async fn send(router: Router, request: Request<Body>) -> (StatusCode, serde_json::Value) {
        let response = router.oneshot(request).await.expect("response");
        let status = response.status();
        let bytes = axum::body::to_bytes(response.into_body(), usize::MAX)
            .await
            .expect("body");
        let value = serde_json::from_slice(&bytes).unwrap_or(serde_json::Value::Null);
        (status, value)
    }

    #[tokio::test]
    async fn i2_an_upload_is_stored_under_its_own_hash_and_a_second_is_present() {
        let (router, store) = build();
        let body = b"a chunk of a bundle".to_vec();
        let hash = sha256_hex(&body);
        let request = Request::builder()
            .method("PUT")
            .uri(format!("/objects/{hash}"))
            .header("content-length", body.len().to_string())
            .body(Body::from(body.clone()))
            .expect("request");
        let (status, value) = send(router.clone(), request).await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(value["stored"], true);
        assert_eq!(value["bytes"], body.len());
        assert_eq!(
            store.written.lock().expect("lock").get(&format!(
                "objects/{}/{}",
                &hash[..4],
                &hash[4..]
            )),
            Some(&body)
        );

        // The same bytes again against the same store: content addressing makes this the same object, and the answer
        // says so rather than pretending a second write happened.
        let request = Request::builder()
            .method("PUT")
            .uri(format!("/objects/{hash}"))
            .header("content-length", body.len().to_string())
            .body(Body::from(body))
            .expect("request");
        let (status, value) = send(router, request).await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(value["stored"], false);
        assert_eq!(value["present"], true);
    }

    #[tokio::test]
    async fn i2_an_oversize_body_is_refused_before_the_store_sees_it() {
        let (router, store) = build();
        let body = vec![0_u8; 64];
        let hash = sha256_hex(&body);
        let request = Request::builder()
            .method("PUT")
            .uri(format!("/objects/{hash}"))
            .header("content-length", "64")
            .header("x-decay-allowed-bytes", "32")
            .body(Body::from(body))
            .expect("request");
        let (status, value) = send(router, request).await;
        assert_eq!(status, StatusCode::PAYLOAD_TOO_LARGE);
        assert_eq!(value["error"], "too-large");
        assert!(
            value["sentence"]
                .as_str()
                .unwrap_or_default()
                .contains("max-bytes=32"),
            "the refusal names the number: {value}"
        );
        assert!(
            store.written.lock().expect("lock").is_empty(),
            "nothing was written"
        );
    }

    #[tokio::test]
    async fn i2_a_body_that_is_not_its_name_is_refused_and_writes_nothing() {
        let (router, store) = build();
        let claimed = sha256_hex(b"the object the publisher promised");
        let request = Request::builder()
            .method("PUT")
            .uri(format!("/objects/{claimed}"))
            .header("content-length", "5")
            .body(Body::from("other".as_bytes().to_vec()))
            .expect("request");
        let (status, value) = send(router, request).await;
        assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY);
        assert_eq!(value["error"], "hash-mismatch");
        assert!(
            value["sentence"]
                .as_str()
                .unwrap_or_default()
                .contains(&claimed)
        );
        assert!(
            store.written.lock().expect("lock").is_empty(),
            "nothing was written"
        );
    }

    #[tokio::test]
    async fn i2_an_object_reads_back_and_an_absent_one_is_a_404() {
        let (router, _store) = build();
        let body = b"the bytes the origin must see again".to_vec();
        let hash = sha256_hex(&body);
        let request = Request::builder()
            .method("PUT")
            .uri(format!("/objects/{hash}"))
            .header("content-length", body.len().to_string())
            .body(Body::from(body.clone()))
            .expect("request");
        assert_eq!(
            router
                .clone()
                .oneshot(request)
                .await
                .expect("response")
                .status(),
            StatusCode::OK
        );

        let request = Request::builder()
            .method("GET")
            .uri(format!("/objects/{hash}"))
            .body(Body::empty())
            .expect("request");
        let response = router.clone().oneshot(request).await.expect("response");
        assert_eq!(response.status(), StatusCode::OK);
        let served = axum::body::to_bytes(response.into_body(), usize::MAX)
            .await
            .expect("body");
        assert_eq!(served.as_ref(), body.as_slice());

        let request = Request::builder()
            .method("GET")
            .uri(format!("/objects/{}", sha256_hex(b"never written")))
            .body(Body::empty())
            .expect("request");
        let response = router.oneshot(request).await.expect("response");
        assert_eq!(response.status(), StatusCode::NOT_FOUND);
    }

    #[tokio::test]
    async fn i2_presence_is_a_head_and_a_name_that_is_not_a_hash_is_a_bad_request() {
        let (router, _store) = build();
        let hash = sha256_hex(b"present");
        let request = Request::builder()
            .method("HEAD")
            .uri(format!("/objects/{hash}"))
            .body(Body::empty())
            .expect("request");
        let response = router.oneshot(request).await.expect("response");
        assert_eq!(response.status(), StatusCode::NOT_FOUND);

        // A name that is not a hash is refused by the handler, and a traversal never reaches it: axum's own path
        // matcher answers 404 before a handler exists, which is the outcome this asserts rather than assumes.
        let (router, _) = build();
        let request = Request::builder()
            .method("PUT")
            .uri(format!("/objects/{}", "z".repeat(64)))
            .body(Body::empty())
            .expect("request");
        let (status, value) = send(router, request).await;
        assert_eq!(status, StatusCode::BAD_REQUEST);
        assert_eq!(value["error"], "bad-hash");

        let (router, _) = build();
        let request = Request::builder()
            .method("PUT")
            .uri("/objects/../../etc/passwd")
            .body(Body::empty())
            .expect("request");
        let (status, _value) = send(router, request).await;
        assert_eq!(status, StatusCode::NOT_FOUND);
    }

    #[tokio::test]
    async fn i6_a_page_object_is_stored_under_its_hash_and_an_unchanged_one_is_not_rewritten() {
        let (router, store) = build();
        let html = b"<html>the market</html>".to_vec();
        let hash = sha256_hex(&html);
        let key = format!("site/market/{hash}.html");
        let request = Request::builder()
            .method("PUT")
            .uri(format!("/site/{key}"))
            .body(Body::from(html.clone()))
            .expect("request");
        let (status, value) = send(router.clone(), request).await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(value["stored"], true);
        assert_eq!(store.written.lock().expect("lock").get(&key), Some(&html));

        let request = Request::builder()
            .method("PUT")
            .uri(format!("/site/{key}"))
            .body(Body::from(html))
            .expect("request");
        let (status, value) = send(router, request).await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(value["stored"], false);
    }

    #[tokio::test]
    async fn i6_a_page_whose_bytes_are_not_its_name_is_refused() {
        let (router, store) = build();
        let key = format!(
            "site/market/{}.html",
            sha256_hex(b"what the renderer meant")
        );
        let request = Request::builder()
            .method("PUT")
            .uri(format!("/site/{key}"))
            .body(Body::from("something else".as_bytes().to_vec()))
            .expect("request");
        let (status, value) = send(router, request).await;
        assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY);
        assert_eq!(value["error"], "hash-mismatch");
        assert!(store.written.lock().expect("lock").is_empty());
    }

    #[tokio::test]
    async fn i6_the_map_is_replaced_and_a_map_that_is_not_one_is_refused() {
        let (router, store) = build();
        let first = br#"{"version":1,"pages":[]}"#.to_vec();
        let second = br#"{"version":1,"pages":[{"path":"/"}]}"#.to_vec();
        for body in [first, second.clone()] {
            let request = Request::builder()
                .method("PUT")
                .uri("/site/site/manifest.json")
                .body(Body::from(body))
                .expect("request");
            let (status, _value) = send(router.clone(), request).await;
            assert_eq!(status, StatusCode::OK);
        }
        assert_eq!(
            store
                .written
                .lock()
                .expect("lock")
                .get("site/manifest.json"),
            Some(&second),
            "the second write replaced the first"
        );

        let request = Request::builder()
            .method("PUT")
            .uri("/site/site/manifest.json")
            .body(Body::from("not json".as_bytes().to_vec()))
            .expect("request");
        let (status, value) = send(router, request).await;
        assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY);
        assert_eq!(value["error"], "bad-manifest");
    }

    #[tokio::test]
    async fn i6_a_key_outside_the_site_prefix_is_refused() {
        for key in [
            "objects/aa",
            "site/../secret",
            "site/Market/a.html",
            "site//a.html",
        ] {
            let (router, _store) = build();
            let request = Request::builder()
                .method("PUT")
                .uri(format!("/site/{key}"))
                .body(Body::from("x".as_bytes().to_vec()))
                .expect("request");
            let (status, _value) = send(router, request).await;
            assert!(status.is_client_error(), "{key} answered {status}");
        }
    }
}

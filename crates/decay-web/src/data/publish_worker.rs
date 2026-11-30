//! The client for the loopback publish worker (D28).
//!
//! The worker is the only process that holds an R2 token; the origin holds no credential and reaches the bytes
//! through this one address. Three operations are all the origin needs: store an object whose name is its hash, ask
//! whether such an object is present, and read one back so a manifest's entry table can be checked against it.
//!
//! The address is validated once, at construction: a listener on anything but `127.0.0.1` or `[::1]` is not the
//! worker, and a configuration mistake that pointed the origin at a remote host would move the token's isolation
//! from a process boundary to a network one. Refusing to start is the honest answer to that.
//!
//! @requirements F-09, F-23

use std::time::Duration;

use serde_json::Value;

use crate::error::{Error, Result};

/// What the worker did with one upload.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Stored {
    /// The object was written by this request.
    New,
    /// The object was already present under the same hash; nothing was written.
    Present,
}

/// Why the worker refused.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum WorkerError {
    /// The body's digest is not the name it was sent under. The sentence names both digests.
    HashMismatch(String),
    /// The body is longer than the allowance the origin stated. The sentence names the ceiling.
    TooLarge(String),
    /// The worker answered with a status and a sentence, which is what a store failure looks like.
    Refused {
        /// The status the worker answered.
        status: u16,
        /// The worker's own sentence.
        sentence: String,
    },
    /// The worker could not be reached at all.
    Unreachable(String),
}

impl std::fmt::Display for WorkerError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::HashMismatch(sentence) => write!(formatter, "hash-mismatch: {sentence}"),
            Self::TooLarge(sentence) => write!(formatter, "too-large: {sentence}"),
            Self::Refused { status, sentence } => {
                write!(formatter, "the worker answered {status}: {sentence}")
            }
            Self::Unreachable(detail) => {
                write!(formatter, "the publish worker is unreachable: {detail}")
            }
        }
    }
}

/// The loopback worker.
#[derive(Clone, Debug)]
pub struct PublishWorker {
    base: String,
    http: reqwest::Client,
}

impl PublishWorker {
    /// Bind the client to a loopback base URL.
    ///
    /// # Errors
    ///
    /// A URL that is not `http` on `127.0.0.1` or `[::1]`, or a client that cannot be built, is a configuration
    /// error and refuses startup rather than failing every publish later.
    pub fn new(base: &str) -> Result<Self> {
        let parsed = url::Url::parse(base.trim())
            .map_err(|error| Error::Config(format!("security.publish_worker_url: {error}")))?;
        let loopback = parsed.scheme() == "http"
            && match parsed.host() {
                Some(url::Host::Ipv4(address)) => address.is_loopback(),
                Some(url::Host::Ipv6(address)) => address.is_loopback(),
                _ => false,
            };
        if !loopback {
            return Err(Error::Config(format!(
                "security.publish_worker_url must be http on 127.0.0.1 or [::1], got {base:?}: the worker's \
                 isolation is the loopback interface, and an address off this machine would undo it"
            )));
        }
        let trimmed = base.trim().trim_end_matches('/').to_owned();
        let http = reqwest::Client::builder()
            .timeout(Duration::from_secs(120))
            .connect_timeout(Duration::from_secs(5))
            .redirect(reqwest::redirect::Policy::none())
            .build()
            .map_err(|error| Error::Config(format!("publish worker client: {error}")))?;
        Ok(Self {
            base: trimmed,
            http,
        })
    }

    /// The address this client talks to, for a boot line or a test.
    #[must_use]
    pub fn base(&self) -> &str {
        &self.base
    }

    /// Store `bytes` under `hash`.
    ///
    /// The allowance sent with the request is the body's own length, so the worker's ceiling is the object's size
    /// rather than the platform's: a body longer than the caller promised is refused by the worker's own length
    /// check before its store sees a byte.
    ///
    /// # Errors
    ///
    /// [`WorkerError`] names the refusal; the caller decides which status a person sees.
    pub async fn put(
        &self,
        hash: &str,
        bytes: &[u8],
        content_type: &str,
    ) -> std::result::Result<Stored, WorkerError> {
        let length = u64::try_from(bytes.len()).unwrap_or(u64::MAX);
        let response = self
            .http
            .put(format!("{}/objects/{hash}", self.base))
            .header(reqwest::header::CONTENT_TYPE, content_type)
            .header(reqwest::header::CONTENT_LENGTH, length)
            .header("x-decay-allowed-bytes", length)
            .body(bytes.to_vec())
            .send()
            .await
            .map_err(|error| WorkerError::Unreachable(error.to_string()))?;
        let status = response.status();
        let raw = response
            .bytes()
            .await
            .map_err(|error| WorkerError::Unreachable(error.to_string()))?;
        let body: Value = serde_json::from_slice(&raw).unwrap_or(Value::Null);
        if status.is_success() {
            return Ok(
                if body.get("stored").and_then(Value::as_bool) == Some(true) {
                    Stored::New
                } else {
                    Stored::Present
                },
            );
        }
        let sentence = body
            .get("sentence")
            .and_then(Value::as_str)
            .unwrap_or("the worker refused without a sentence")
            .to_owned();
        match body.get("error").and_then(Value::as_str) {
            Some("hash-mismatch") => Err(WorkerError::HashMismatch(sentence)),
            Some("too-large") => Err(WorkerError::TooLarge(sentence)),
            _ => Err(WorkerError::Refused {
                status: status.as_u16(),
                sentence,
            }),
        }
    }

    /// Store one rendered page, or the site map, under its capture key.
    ///
    /// The worker writes a page only when its name is absent and replaces `site/manifest.json`, which is the one
    /// mutable key in the bucket. The origin never sees a credential: the hop is the same loopback one game bytes use.
    ///
    /// # Errors
    ///
    /// [`WorkerError`] names the refusal; a page whose bytes are not its name is refused by the worker, not here.
    pub async fn put_site(
        &self,
        key: &str,
        bytes: &[u8],
    ) -> std::result::Result<Stored, WorkerError> {
        // A key's extension decides the type, and the bucket is case-sensitive, so `.JSON` is a page whose name says
        // JSON; comparing the extension rather than the suffix keeps a key like `site/x.json.html` a page.
        let content_type = if std::path::Path::new(key)
            .extension()
            .is_some_and(|extension| extension.eq_ignore_ascii_case("json"))
        {
            "application/json"
        } else {
            "text/html; charset=utf-8"
        };
        let response = self
            .http
            .put(format!("{}/site/{key}", self.base))
            .header(reqwest::header::CONTENT_TYPE, content_type)
            .body(bytes.to_vec())
            .send()
            .await
            .map_err(|error| WorkerError::Unreachable(error.to_string()))?;
        let status = response.status();
        let raw = response
            .bytes()
            .await
            .map_err(|error| WorkerError::Unreachable(error.to_string()))?;
        let body: Value = serde_json::from_slice(&raw).unwrap_or(Value::Null);
        if status.is_success() {
            return Ok(
                if body.get("stored").and_then(Value::as_bool) == Some(true) {
                    Stored::New
                } else {
                    Stored::Present
                },
            );
        }
        let sentence = body
            .get("sentence")
            .and_then(Value::as_str)
            .unwrap_or("the worker refused without a sentence")
            .to_owned();
        Err(WorkerError::Refused {
            status: status.as_u16(),
            sentence,
        })
    }

    /// Whether the object is present, and at what length.
    ///
    /// # Errors
    ///
    /// Only an unreachable worker or a store error is an error; absence is `Ok(None)`.
    pub async fn head(&self, hash: &str) -> std::result::Result<Option<u64>, WorkerError> {
        let response = self
            .http
            .head(format!("{}/objects/{hash}", self.base))
            .send()
            .await
            .map_err(|error| WorkerError::Unreachable(error.to_string()))?;
        let status = response.status();
        if status == reqwest::StatusCode::NOT_FOUND {
            return Ok(None);
        }
        if !status.is_success() {
            return Err(WorkerError::Refused {
                status: status.as_u16(),
                sentence: "presence could not be read".to_owned(),
            });
        }
        Ok(Some(
            response
                .headers()
                .get("x-decay-bytes")
                .and_then(|value| value.to_str().ok())
                .and_then(|value| value.parse().ok())
                .unwrap_or(0),
        ))
    }

    /// Read an object back.
    ///
    /// # Errors
    ///
    /// As [`Self::head`]; absence is `Ok(None)`.
    pub async fn get(&self, hash: &str) -> std::result::Result<Option<Vec<u8>>, WorkerError> {
        let response = self
            .http
            .get(format!("{}/objects/{hash}", self.base))
            .send()
            .await
            .map_err(|error| WorkerError::Unreachable(error.to_string()))?;
        let status = response.status();
        if status == reqwest::StatusCode::NOT_FOUND {
            return Ok(None);
        }
        if !status.is_success() {
            return Err(WorkerError::Refused {
                status: status.as_u16(),
                sentence: "the object could not be read".to_owned(),
            });
        }
        let bytes = response
            .bytes()
            .await
            .map_err(|error| WorkerError::Unreachable(error.to_string()))?;
        Ok(Some(bytes.to_vec()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_remote_worker_address_is_refused_at_construction() {
        assert!(PublishWorker::new("http://127.0.0.1:9003").is_ok());
        assert!(PublishWorker::new("http://[::1]:9003").is_ok());
        assert!(PublishWorker::new("http://localhost:9003").is_err());
        assert!(PublishWorker::new("https://127.0.0.1:9003").is_err());
        assert!(PublishWorker::new("http://10.0.0.7:9003").is_err());
        assert!(PublishWorker::new("http://example.com:9003").is_err());
        assert!(PublishWorker::new("not a url").is_err());
    }

    #[test]
    fn a_trailing_slash_does_not_double_the_separator() {
        let worker = PublishWorker::new("http://127.0.0.1:9003/").expect("loopback");
        assert_eq!(worker.base(), "http://127.0.0.1:9003");
    }
}

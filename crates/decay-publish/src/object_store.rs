//! The object store, behind a trait so the worker can be tested without a network.
//!
//! `R2` is the only production implementation and speaks S3 to `decay-public`. Tests use an in-memory one that records
//! what was written, which is what lets them assert the thing that matters: a refusal writes nothing.

use std::collections::BTreeMap;
use std::sync::Arc;
use std::time::{SystemTime, UNIX_EPOCH};

use async_trait::async_trait;
use reqwest::StatusCode;

use crate::error::{Error, Result};
use crate::sigv4::{self, Credentials};

/// Whether a write created the object or found it already there.
#[derive(Debug, Clone, Copy, Eq, PartialEq)]
pub enum ObjectOutcome {
    /// The bytes were written.
    Stored,
    /// The object already existed and was not rewritten. Content addressing makes this success.
    Existed,
}

/// Four operations on one bucket.
#[async_trait]
pub trait ObjectStore: Send + Sync + std::fmt::Debug {
    /// Write an object only if its name is absent. `If-None-Match: *` in the R2 implementation.
    async fn put_if_absent(
        &self,
        key: &str,
        bytes: &[u8],
        content_type: &str,
    ) -> Result<ObjectOutcome>;

    /// Write an object, replacing whatever is there.
    ///
    /// For the one mutable key in the bucket: `site/manifest.json`, the map the Worker reads. Every other object this
    /// process writes is content-addressed and goes through [`Self::put_if_absent`].
    async fn put(&self, key: &str, bytes: &[u8], content_type: &str) -> Result<()>;

    /// The object's length, or `None` when it does not exist.
    async fn head(&self, key: &str) -> Result<Option<u64>>;

    /// The object's bytes, or `None` when it does not exist.
    async fn get(&self, key: &str) -> Result<Option<Vec<u8>>>;

    /// Remove an object. Absent is success: a delete that insisted on presence would make a retry a failure.
    async fn delete(&self, key: &str) -> Result<()>;
}

/// The key an object is stored under: `objects/<first two bytes>/<remaining 30 bytes>`, from the hash itself.
///
/// **The same split the engine's own object store uses** (`asset::chunk_object_path`, two bytes of prefix), because an
/// object published here is fetched by a launcher that derives its URL from the hash with that function. Measured: the
/// first version split after one byte, so `decaylauncher install --game` asked for `objects/9dc5/…` where the bucket
/// held `objects/9d/c5…` and every install was a 404.
///
/// The name *is* the proof, so a key that is not a lowercase hex SHA-256 is refused rather than escaped: there is no
/// caller for whom a key that is not a hash is right, and a path built from an arbitrary string is how a traversal
/// arrives.
pub fn object_key(hash: &str) -> Result<String> {
    if hash.len() != 64
        || !hash
            .bytes()
            .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
    {
        return Err(Error::Request(format!(
            "{hash} is not a lowercase hex sha256"
        )));
    }
    Ok(format!("objects/{}/{}", &hash[..4], &hash[4..]))
}

/// UTC `YYYYMMDDTHHMMSSZ` without a date library.
///
/// `SigV4` needs one formatted instant and the standard library does not format it; a civil-date conversion is fifteen
/// lines and prevents a dependency whose only job would be this function. It is exact for every instant between 1970
/// and the year 9999, which is every instant a request can carry.
#[must_use]
pub fn amz_date(seconds: u64) -> String {
    let days = i64::try_from(seconds / 86_400).unwrap_or(0);
    let rest = seconds % 86_400;
    let (hour, minute, second) = (rest / 3600, (rest % 3600) / 60, rest % 60);
    // Howard Hinnant's days_from_civil, inverted: 1970-01-01 is day 719468 in the era starting 0000-03-01.
    let z = days + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = if m <= 2 { y + 1 } else { y };
    format!("{year:04}{m:02}{d:02}T{hour:02}{minute:02}{second:02}Z")
}

/// The R2 implementation: S3 over TLS with the endpoint's virtual-host-free path style.
#[derive(Debug)]
pub struct R2 {
    client: reqwest::Client,
    endpoint: String,
    host: String,
    bucket: String,
    credentials: Credentials,
}

impl R2 {
    /// Build a client. `endpoint` is `https://<account>.r2.cloudflarestorage.com`.
    pub fn new(endpoint: &str, bucket: &str, access_key: &str, secret_key: &str) -> Result<Self> {
        let endpoint = endpoint.trim_end_matches('/').to_owned();
        let host = endpoint
            .split_once("://")
            .map(|(_, rest)| rest.split('/').next().unwrap_or_default().to_owned())
            .filter(|host| !host.is_empty())
            .ok_or_else(|| Error::Config(format!("endpoint {endpoint} has no host")))?;
        let client = reqwest::Client::builder()
            .timeout(std::time::Duration::from_secs(120))
            .build()
            .map_err(|error| Error::Transport(error.to_string()))?;
        Ok(Self {
            client,
            endpoint,
            host,
            bucket: bucket.to_owned(),
            credentials: Credentials {
                access_key: access_key.to_owned(),
                secret_key: secret_key.to_owned(),
            },
        })
    }

    fn url_and_path(&self, key: &str) -> (String, String) {
        let path = format!("/{}/{}", self.bucket, key);
        (format!("{}{}", self.endpoint, path), path)
    }

    /// One signed request. `body` is empty for `HEAD`/`GET`/`DELETE`; the payload hash is of what is actually sent.
    async fn send(
        &self,
        method: &str,
        key: &str,
        body: Option<(Vec<u8>, &str)>,
        extra: BTreeMap<String, String>,
    ) -> Result<(StatusCode, Vec<u8>, Option<u64>)> {
        let (url, path) = self.url_and_path(key);
        let payload = body
            .as_ref()
            .map(|(bytes, _)| bytes.clone())
            .unwrap_or_default();
        let payload_hash = sigv4::sha256_hex(&payload);
        let date = amz_date(
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .map(|elapsed| elapsed.as_secs())
                .unwrap_or(0),
        );
        let mut headers = extra;
        if let Some((_, content_type)) = &body {
            headers.insert("content-type".to_owned(), (*content_type).to_owned());
        }
        let signed = sigv4::sign(
            method,
            &self.host,
            &path,
            "",
            &headers,
            &payload_hash,
            &self.credentials,
            &date,
        );
        let mut request = self
            .client
            .request(
                reqwest::Method::from_bytes(method.as_bytes())
                    .map_err(|error| Error::Request(error.to_string()))?,
                &url,
            )
            .header("authorization", signed.authorization)
            .header("x-amz-date", signed.date)
            .header("x-amz-content-sha256", signed.payload_hash);
        for (name, value) in &headers {
            request = request.header(name, value);
        }
        if let Some((bytes, _)) = body {
            // R2 answers `411 MissingContentLength` to a zero-length body sent without an explicit length, and a
            // cooked bundle names empty files (`font_blobs.bin` and friends), so the length is stated even when it is
            // zero. It is set after signing because the signed header list is the one SigV4 was given; an unsigned
            // `content-length` is not part of the canonical request.
            request = request
                .header(reqwest::header::CONTENT_LENGTH, bytes.len())
                .body(bytes);
        }
        let response = request
            .send()
            .await
            .map_err(|error| Error::Transport(error.to_string()))?;
        let status = response.status();
        // `HEAD` carries no body, so the length it answers is a header. It is read before the body consumes the response.
        let length = response
            .headers()
            .get(reqwest::header::CONTENT_LENGTH)
            .and_then(|value| value.to_str().ok())
            .and_then(|value| value.parse::<u64>().ok());
        let bytes = response
            .bytes()
            .await
            .map_err(|error| Error::Transport(error.to_string()))?
            .to_vec();
        Ok((status, bytes, length))
    }

    fn failure(method: &'static str, key: &str, status: StatusCode, body: &[u8]) -> Error {
        let detail = String::from_utf8_lossy(body);
        Error::Store {
            method,
            key: key.to_owned(),
            status: status.as_u16(),
            detail: Some(detail.chars().take(300).collect()),
        }
    }
}

#[async_trait]
impl ObjectStore for R2 {
    async fn put_if_absent(
        &self,
        key: &str,
        bytes: &[u8],
        content_type: &str,
    ) -> Result<ObjectOutcome> {
        let mut extra = BTreeMap::new();
        // `*` makes the write conditional on absence. R2 answers 412 when the name is taken, which is a success for a
        // content-addressed store: the bytes are already there, under the name that proves them.
        extra.insert("if-none-match".to_owned(), "*".to_owned());
        extra.insert(
            "cache-control".to_owned(),
            "public, max-age=31536000, immutable".to_owned(),
        );
        let (status, body, _length) = self
            .send("PUT", key, Some((bytes.to_vec(), content_type)), extra)
            .await?;
        match status {
            StatusCode::OK | StatusCode::CREATED | StatusCode::NO_CONTENT => {
                Ok(ObjectOutcome::Stored)
            }
            StatusCode::PRECONDITION_FAILED => Ok(ObjectOutcome::Existed),
            other => Err(Self::failure("PUT", key, other, &body)),
        }
    }

    async fn put(&self, key: &str, bytes: &[u8], content_type: &str) -> Result<()> {
        let mut extra = BTreeMap::new();
        // One minute, the Worker's own map TTL: the pointer is read through the bucket API, but a public read of the
        // same key should not be staler than the Worker's answer.
        extra.insert("cache-control".to_owned(), "public, max-age=60".to_owned());
        let (status, body, _length) = self
            .send("PUT", key, Some((bytes.to_vec(), content_type)), extra)
            .await?;
        match status {
            StatusCode::OK | StatusCode::CREATED | StatusCode::NO_CONTENT => Ok(()),
            other => Err(Self::failure("PUT", key, other, &body)),
        }
    }

    async fn head(&self, key: &str) -> Result<Option<u64>> {
        let (status, body, length) = self.send("HEAD", key, None, BTreeMap::new()).await?;
        match status {
            StatusCode::OK => Ok(Some(length.unwrap_or(0))),
            StatusCode::NOT_FOUND => Ok(None),
            other => Err(Self::failure("HEAD", key, other, &body)),
        }
    }

    async fn get(&self, key: &str) -> Result<Option<Vec<u8>>> {
        let (status, body, _length) = self.send("GET", key, None, BTreeMap::new()).await?;
        match status {
            StatusCode::OK => Ok(Some(body)),
            StatusCode::NOT_FOUND => Ok(None),
            other => Err(Self::failure("GET", key, other, &body)),
        }
    }

    async fn delete(&self, key: &str) -> Result<()> {
        let (status, body, _length) = self.send("DELETE", key, None, BTreeMap::new()).await?;
        match status {
            StatusCode::OK | StatusCode::NO_CONTENT | StatusCode::NOT_FOUND => Ok(()),
            other => Err(Self::failure("DELETE", key, other, &body)),
        }
    }
}

/// The store as a shared handle, which is what the router holds.
pub type Shared = Arc<dyn ObjectStore>;

#[cfg(test)]
mod tests {
    // Tests assert; `expect` is the test's vocabulary, as it is in the crate's own test modules.
    #![allow(clippy::expect_used, clippy::unwrap_used, clippy::panic)]

    use super::*;

    #[test]
    fn a_key_is_four_hex_then_the_rest_of_the_hash() {
        // Two *bytes* of prefix, which is four hex digits: `asset::chunk_object_path`'s split, so a launcher's fetch URL
        // and this key are the same string.
        let hash = "abcc".to_owned() + &"c".repeat(60);
        assert_eq!(
            object_key(&hash).expect("key"),
            format!("objects/abcc/{}", "c".repeat(60))
        );
        // Anything that is not a hash is refused, including a path that would escape the prefix.
        for bad in ["../etc/passwd", "AB", &"A".repeat(64), &"g".repeat(64)] {
            assert!(object_key(bad).is_err(), "{bad} is not a key");
        }
    }

    #[test]
    fn an_amz_date_is_utc_and_second_resolution() {
        assert_eq!(amz_date(0), "19700101T000000Z");
        assert_eq!(amz_date(1_369_353_600), "20130524T000000Z");
        // A leap day, because the civil-date arithmetic is where an off-by-one hides.
        assert_eq!(amz_date(1_582_934_400), "20200229T000000Z");
        assert_eq!(amz_date(1_582_934_401), "20200229T000001Z");
    }
}

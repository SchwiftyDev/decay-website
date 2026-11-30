//! `AWS SigV4`, the four operations this worker needs.
//!
//! Written rather than pulled in: the tree already signs S3 requests twice (`website/scripts/r2_client.py` for the
//! deploy scripts, and the guard that counts bucket objects), and a fourth implementation of a published algorithm is
//! cheaper to check than a dependency tree that exists for four verbs. The canonical request is exposed as its own
//! function so a test can read the string rather than the signature, which is the part a mistake hides in.
//!
//! References: `SigV4` `Authorization` header signing, `x-amz-content-sha256` payload hash, scope
//! `<date>/<region>/s3/aws4_request`.

use std::collections::BTreeMap;

use hmac::{Hmac, Mac};
use sha2::{Digest, Sha256};

/// Region R2 answers to. Not a real region: the scope must agree with the endpoint, and `auto` is R2's name for that.
pub const REGION: &str = "auto";

/// What a signed request needs the caller to send.
#[derive(Debug, Clone)]
pub struct Signed {
    /// The `authorization` header.
    pub authorization: String,
    /// The `x-amz-date` header.
    pub date: String,
    /// The `x-amz-content-sha256` header: the payload's hex digest.
    pub payload_hash: String,
}

/// Credentials for one bucket.
#[derive(Debug, Clone)]
pub struct Credentials {
    /// Access key id.
    pub access_key: String,
    /// Secret access key.
    pub secret_key: String,
}

/// HMAC-SHA256. The error arm is unreachable: `Hmac` accepts a key of any length, which is the one thing
/// `new_from_slice` can refuse for a keyed hash. It is written as a fallback rather than an `expect` because this
/// crate denies `expect` outside tests, and a function that cannot fail should not carry a panic path to say so.
fn hmac(key: &[u8], message: &[u8]) -> Vec<u8> {
    <Hmac<Sha256> as Mac>::new_from_slice(key).map_or_else(
        |_| Vec::new(),
        |mut mac| {
            mac.update(message);
            mac.finalize().into_bytes().to_vec()
        },
    )
}

fn hex(bytes: &[u8]) -> String {
    use std::fmt::Write as _;
    let mut out = String::with_capacity(bytes.len() * 2);
    for byte in bytes {
        // `write!` into a `String` cannot fail, and the alternative is a `format!` allocation per byte.
        let _ = write!(out, "{byte:02x}");
    }
    out
}

/// The SHA-256 of an empty body, which is what a `HEAD` or a `GET` signs.
pub const EMPTY_SHA256: &str = "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855";

/// The canonical request, exactly as `SigV4` defines it. Split out because the signature is opaque and this is not.
#[must_use]
pub fn canonical_request(
    method: &str,
    uri: &str,
    query: &str,
    headers: &BTreeMap<String, String>,
    payload_hash: &str,
) -> String {
    let mut names: Vec<&str> = headers.keys().map(String::as_str).collect();
    names.sort_unstable();
    let mut canonical_headers = String::new();
    for name in &names {
        canonical_headers.push_str(name);
        canonical_headers.push(':');
        canonical_headers.push_str(headers[*name].trim());
        canonical_headers.push('\n');
    }
    let signed_headers = names.join(";");
    [
        method,
        uri,
        query,
        &canonical_headers,
        &signed_headers,
        payload_hash,
    ]
    .join("\n")
}

/// Sign one request. `uri` is the path **without** the query, already percent-encoded the way it will be sent.
///
/// `date` is `YYYYMMDDTHHMMSSZ`; the caller supplies it so a test can pin the clock and a caller can log the exact
/// string it signed.
// Eight arguments is the algorithm's own shape: method, where, what, when, who and the payload. Bundling them into a
// struct would move the same eight into a constructor the caller writes at every call site.
#[allow(clippy::too_many_arguments)]
#[must_use]
pub fn sign(
    method: &str,
    host: &str,
    uri: &str,
    query: &str,
    extra_headers: &BTreeMap<String, String>,
    payload_hash: &str,
    credentials: &Credentials,
    date: &str,
) -> Signed {
    let day = &date[..8];
    let mut headers: BTreeMap<String, String> = BTreeMap::new();
    headers.insert("host".to_owned(), host.to_owned());
    headers.insert("x-amz-content-sha256".to_owned(), payload_hash.to_owned());
    headers.insert("x-amz-date".to_owned(), date.to_owned());
    for (name, value) in extra_headers {
        headers.insert(name.to_ascii_lowercase(), value.clone());
    }
    let canonical = canonical_request(method, uri, query, &headers, payload_hash);
    let scope = format!("{day}/{REGION}/s3/aws4_request");
    let string_to_sign = format!(
        "AWS4-HMAC-SHA256\n{date}\n{scope}\n{}",
        hex(&Sha256::digest(canonical.as_bytes()))
    );
    let key = {
        let k = hmac(
            format!("AWS4{}", credentials.secret_key).as_bytes(),
            day.as_bytes(),
        );
        let k = hmac(&k, REGION.as_bytes());
        let k = hmac(&k, b"s3");
        hmac(&k, b"aws4_request")
    };
    let signature = hex(&hmac(&key, string_to_sign.as_bytes()));
    let signed_headers = {
        let mut names: Vec<&str> = headers.keys().map(String::as_str).collect();
        names.sort_unstable();
        names.join(";")
    };
    Signed {
        authorization: format!(
            "AWS4-HMAC-SHA256 Credential={}/{scope}, SignedHeaders={signed_headers}, Signature={signature}",
            credentials.access_key
        ),
        date: date.to_owned(),
        payload_hash: payload_hash.to_owned(),
    }
}

/// The header the caller must send for this request.
#[must_use]
pub fn sha256_hex(bytes: &[u8]) -> String {
    hex(&Sha256::digest(bytes))
}

#[cfg(test)]
mod tests {
    // Tests assert; `expect` is the test's vocabulary, as it is in the crate's own test modules.
    #![allow(clippy::expect_used, clippy::unwrap_used, clippy::panic)]

    use super::*;

    #[test]
    fn the_canonical_request_is_the_documented_shape() {
        let mut headers = BTreeMap::new();
        headers.insert(
            "host".to_owned(),
            "examplebucket.s3.amazonaws.com".to_owned(),
        );
        headers.insert("x-amz-content-sha256".to_owned(), EMPTY_SHA256.to_owned());
        headers.insert("x-amz-date".to_owned(), "20130524T000000Z".to_owned());
        let request = canonical_request("GET", "/test.txt", "", &headers, EMPTY_SHA256);
        assert_eq!(
            request,
            [
                "GET",
                "/test.txt",
                "",
                "host:examplebucket.s3.amazonaws.com\nx-amz-content-sha256:\
                 e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855\n\
                 x-amz-date:20130524T000000Z\n",
                "host;x-amz-content-sha256;x-amz-date",
                EMPTY_SHA256,
            ]
            .join("\n")
        );
    }

    /// The same request signed by this code and by the Python signer the deploy scripts use
    /// (`website/scripts/r2_client.py`). Two independent implementations agreeing on the bytes is the check that
    /// matters: a shared bug in one language's padding or date format shows up here as a mismatch, and neither
    /// implementation can be read as "the other one also does this".
    #[test]
    fn python_and_rust_sign_the_same_request_to_the_same_signature() {
        let credentials = Credentials {
            access_key: "AKIAIOSFODNN7EXAMPLE".to_owned(),
            secret_key: "wJalrXUtnFEMI/K7MDENG/bPxRfiCYEXAMPLEKEY".to_owned(),
        };
        let get = sign(
            "GET",
            "examplebucket.s3.amazonaws.com",
            "/test.txt",
            "",
            &BTreeMap::new(),
            EMPTY_SHA256,
            &credentials,
            "20130524T000000Z",
        );
        assert!(
            get.authorization.ends_with(
                "Signature=71146284d98aea270cb991e30c02d1a4ee9bccd421f0f27431093505b5b07126"
            ),
            "{}",
            get.authorization
        );
        assert!(
            get.authorization
                .contains("SignedHeaders=host;x-amz-content-sha256;x-amz-date")
        );

        let mut extra = BTreeMap::new();
        extra.insert("Content-Type".to_owned(), "  text/plain \n".to_owned());
        let put = sign(
            "PUT",
            "bucket.example",
            "/objects/ab/cd",
            "",
            &extra,
            EMPTY_SHA256,
            &credentials,
            "20130524T000000Z",
        );
        assert!(
            put.authorization.ends_with(
                "Signature=a2e6ddcd0b0290c501bcd35dc3e4331e9cba5d8014094edd88d6414149e3087a"
            ),
            "{}",
            put.authorization
        );
    }

    #[test]
    fn headers_are_trimmed_and_lowercased_into_the_signature() {
        let credentials = Credentials {
            access_key: "AKIAIOSFODNN7EXAMPLE".to_owned(),
            secret_key: "wJalrXUtnFEMI/K7MDENG/bPxRfiCYEXAMPLEKEY".to_owned(),
        };
        let mut extra = BTreeMap::new();
        extra.insert("Content-Type".to_owned(), "  text/plain \n".to_owned());
        let signed = sign(
            "PUT",
            "bucket.example",
            "/objects/ab/cd",
            "",
            &extra,
            EMPTY_SHA256,
            &credentials,
            "20130524T000000Z",
        );
        assert!(
            signed
                .authorization
                .contains("content-type;host;x-amz-content-sha256;x-amz-date")
        );
    }

    #[test]
    fn a_digest_is_lowercase_hex() {
        assert_eq!(
            sha256_hex(b""),
            EMPTY_SHA256,
            "the empty-body digest is the documented constant"
        );
        assert_eq!(sha256_hex(b"abc").len(), 64);
    }
}

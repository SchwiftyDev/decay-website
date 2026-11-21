//! Shard authentication for presence batches (A5).
//!
//! A shard signs the method, path, body digest and timestamp with a shared secret. The digest binds the header to the
//! bytes, so a captured signature cannot carry a different batch inside the skew window. Unlike the edge signature this
//! key is only allowed to write presence; a compromised shard key cannot mint sessions or approve editors.
//!
//! When no key is configured, the presence write endpoints answer 503 rather than accepting unauthenticated claims; a
//! missing key disables ingestion, never the authentication.
//!
//! @requirements F-11

use crate::crypto::{LocalKey, ct_eq, decode_hex, hex_lower, sha256};

/// Header carrying the shard signature.
pub const SHARD_SIGNATURE_HEADER: &str = "x-decay-shard";
/// Header carrying the Unix seconds the signature was made for.
pub const SHARD_TIMESTAMP_HEADER: &str = "x-decay-shard-ts";
/// How far a shard's clock may differ from the origin's.
pub const MAX_SKEW_SECS: i64 = 60;

/// The body digest a shard signature binds: lowercase hex SHA-256.
#[must_use]
pub fn body_digest(bytes: &[u8]) -> String {
    hex_lower(&sha256(bytes))
}

/// Signs and verifies presence batches.
#[derive(Clone)]
pub struct ShardSigner {
    key: LocalKey,
}

impl ShardSigner {
    /// Bind a signer.
    #[must_use]
    pub fn new(key: LocalKey) -> Self {
        Self { key }
    }

    /// The signature for one batch: lowercase hex over a domain label, method, path, digest and timestamp.
    #[must_use]
    pub fn sign(&self, method: &str, path: &str, digest: &str, timestamp: i64) -> String {
        let stamp = timestamp.to_string();
        hex_lower(&self.key.keyed_hash(&[
            b"shard-presence",
            method.as_bytes(),
            path.as_bytes(),
            digest.as_bytes(),
            stamp.as_bytes(),
        ]))
    }

    /// Verify a presented signature and its clock.
    #[must_use]
    pub fn verify(
        &self,
        method: &str,
        path: &str,
        digest: &str,
        timestamp: &str,
        signature: &str,
        now: i64,
    ) -> bool {
        let Ok(stamp) = timestamp.parse::<i64>() else {
            return false;
        };
        if (now - stamp).abs() > MAX_SKEW_SECS {
            return false;
        }
        let Ok(given) = decode_hex::<32>(signature) else {
            return false;
        };
        let expected = self.key.keyed_hash(&[
            b"shard-presence",
            method.as_bytes(),
            path.as_bytes(),
            digest.as_bytes(),
            stamp.to_string().as_bytes(),
        ]);
        ct_eq(&given, &expected)
    }
}

impl std::fmt::Debug for ShardSigner {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str("ShardSigner(<redacted>)")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn signer() -> ShardSigner {
        ShardSigner::new(LocalKey::parse_encoded(&"A".repeat(43)).expect("key"))
    }

    #[test]
    fn f11_a_shard_signature_binds_the_body_the_path_and_the_clock() {
        let signer = signer();
        let digest = body_digest(b"{\"accounts\":[]}");
        let signature = signer.sign("PUT", "/v1/presence", &digest, 1_000);
        assert!(signer.verify("PUT", "/v1/presence", &digest, "1000", &signature, 1_010));
        assert!(!signer.verify("PUT", "/v1/presence", &digest, "1000", &signature, 1_100));
        assert!(!signer.verify(
            "PUT",
            "/v1/presence",
            &body_digest(b"other"),
            "1000",
            &signature,
            1_010
        ));
        assert!(!signer.verify("DELETE", "/v1/presence", &digest, "1000", &signature, 1_010));
        assert!(!signer.verify("PUT", "/v1/play", &digest, "1000", &signature, 1_010));
    }

    #[test]
    fn f11_the_shard_key_is_not_the_edge_key_space() {
        let signer = signer();
        let digest = body_digest(b"body");
        let shard = signer.sign("PUT", "/v1/presence", &digest, 1_000);
        let edge = LocalKey::parse_encoded(&"A".repeat(43))
            .expect("key")
            .keyed_hash(&[
                "PUT".as_bytes(),
                "/v1/presence".as_bytes(),
                digest.as_bytes(),
                b"1000",
            ]);
        assert_ne!(shard, hex_lower(&edge));
    }
}

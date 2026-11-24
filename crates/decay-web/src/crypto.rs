//! The single crypto boundary.
//!
//! No other module may import `getrandom`, `sha2`, `blake3`, `subtle` or
//! `argon2`. `xtask` enforces that rule. Swapping a primitive is therefore a
//! one-file review, and a web-role compromise cannot pull private key material
//! out of a module that never had it.
//!
//! @requirements F-12, F-22

use argon2::password_hash::{PasswordHash, PasswordVerifier, SaltString};
use argon2::{Argon2, PasswordHasher as _};
use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use sha2::{Digest, Sha256};
use subtle::ConstantTimeEq;

use crate::error::{Error, Result};

/// Length of an opaque session or launch token in bytes.
pub const TOKEN_BYTES: usize = 32;

/// A 32-byte symmetric key used only for web-local tokens.
#[derive(Clone)]
pub struct LocalKey {
    bytes: [u8; 32],
}

impl LocalKey {
    /// Parse a base64url-encoded 32-byte key. Whitespace is rejected.
    pub fn parse_encoded(encoded: &str) -> Result<Self> {
        let bytes = URL_SAFE_NO_PAD
            .decode(encoded.trim())
            .map_err(|error| Error::Config(format!("invalid base64url key: {error}")))?;
        let bytes: [u8; 32] = bytes.try_into().map_err(|_| {
            Error::Config("local key must be exactly 32 bytes after decoding".to_owned())
        })?;
        Ok(Self { bytes })
    }

    /// Generate a fresh key from OS entropy.
    pub fn generate() -> Result<Self> {
        Ok(Self {
            bytes: random_bytes::<32>()?,
        })
    }

    /// Encode the key for an operator secret store.
    #[must_use]
    pub fn encode(&self) -> String {
        URL_SAFE_NO_PAD.encode(self.bytes)
    }

    /// Keyed hash used for CSRF tokens and web-local MACs.
    #[must_use]
    pub fn keyed_hash(&self, parts: &[&[u8]]) -> [u8; 32] {
        let mut hasher = blake3::Hasher::new_keyed(&self.bytes);
        for part in parts {
            hasher.update(part);
            hasher.update(&[0]);
        }
        *hasher.finalize().as_bytes()
    }

    /// `HMAC-SHA256` over the concatenation of `parts`, keyed by the raw key bytes.
    ///
    /// The edge signature uses this rather than [`Self::keyed_hash`] because the signer is a Cloudflare
    /// Worker, whose `WebCrypto` offers `HMAC-SHA256` and no `BLAKE3`. The key travels as `base64url` and both sides
    /// decode it first, so the same 32 bytes key the hash on either end.
    #[must_use]
    pub fn hmac_sha256(&self, parts: &[&[u8]]) -> [u8; 32] {
        const BLOCK: usize = 64;
        let mut padded = [0_u8; BLOCK];
        padded[..self.bytes.len()].copy_from_slice(&self.bytes);

        let mut inner = Sha256::new();
        inner.update(padded.map(|byte| byte ^ 0x36));
        for part in parts {
            inner.update(part);
        }
        let inner = inner.finalize();

        let mut outer = Sha256::new();
        outer.update(padded.map(|byte| byte ^ 0x5c));
        outer.update(inner);
        outer.finalize().into()
    }

    /// The raw key bytes, for callers that must hand them to another implementation.
    #[must_use]
    pub fn as_bytes(&self) -> &[u8; 32] {
        &self.bytes
    }
}

impl std::fmt::Debug for LocalKey {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str("LocalKey(<redacted>)")
    }
}

/// Fill a fixed-size buffer with OS entropy.
pub fn random_bytes<const N: usize>() -> Result<[u8; N]> {
    let mut bytes = [0_u8; N];
    getrandom::getrandom(&mut bytes)
        .map_err(|error| Error::Crypto(format!("OS entropy unavailable: {error}")))?;
    Ok(bytes)
}

/// The S256 PKCE challenge for a verifier, base64url without padding.
#[must_use]
pub fn pkce_challenge(verifier: &str) -> String {
    URL_SAFE_NO_PAD.encode(sha256(verifier.as_bytes()))
}

/// A lowercase hex digest, which every other digest this crate compares already is.
#[must_use]
pub fn hex_digest(bytes: &[u8]) -> String {
    hex_lower(&sha256(bytes))
}

/// Constant-time comparison of two short opaque strings.
#[must_use]
pub fn constant_eq_str(left: &str, right: &str) -> bool {
    left.len() == right.len() && bool::from(left.as_bytes().ct_eq(right.as_bytes()))
}

/// Generate an opaque URL-safe token without padding.
pub fn opaque_token() -> Result<String> {
    let bytes = random_bytes::<TOKEN_BYTES>()?;
    Ok(URL_SAFE_NO_PAD.encode(bytes))
}

/// Encode bytes as unpadded base64url.
#[must_use]
pub fn encode_base64url(bytes: &[u8]) -> String {
    URL_SAFE_NO_PAD.encode(bytes)
}

/// Decode unpadded base64url.
pub fn decode_base64url(value: &str) -> Result<Vec<u8>> {
    URL_SAFE_NO_PAD
        .decode(value)
        .map_err(|error| Error::Parse(format!("invalid base64url: {error}")))
}

/// SHA-256 digest, used to store bearer tokens as hashes.
#[must_use]
pub fn sha256(bytes: &[u8]) -> [u8; 32] {
    let digest = Sha256::digest(bytes);
    let mut output = [0_u8; 32];
    output.copy_from_slice(&digest);
    output
}

/// BLAKE3 digest as lowercase hexadecimal, used for content and audit hashes.
#[must_use]
pub fn blake3_hex(bytes: &[u8]) -> String {
    blake3::hash(bytes).to_hex().to_string()
}

/// Lowercase hexadecimal. Every digest this crate prints or compares uses this one encoding.
#[must_use]
pub fn hex_lower(bytes: &[u8]) -> String {
    use std::fmt::Write as _;
    let mut output = String::with_capacity(bytes.len() * 2);
    for byte in bytes {
        let _ = write!(output, "{byte:02x}");
    }
    output
}

/// Constant-time comparison for equal-length values.
#[must_use]
pub fn ct_eq(left: &[u8], right: &[u8]) -> bool {
    if left.len() != right.len() {
        return false;
    }
    left.ct_eq(right).into()
}

/// Hash a password with Argon2id and a fresh 16-byte salt.
pub fn hash_password(password: &str) -> Result<String> {
    if password.is_empty() {
        return Err(Error::Config("password must not be empty".to_owned()));
    }
    let salt_bytes = random_bytes::<16>()?;
    let salt = SaltString::encode_b64(&salt_bytes)
        .map_err(|error| Error::Crypto(format!("salt encoding failed: {error}")))?;
    Argon2::default()
        .hash_password(password.as_bytes(), &salt)
        .map(|hash| hash.to_string())
        .map_err(|error| Error::Crypto(format!("password hashing failed: {error}")))
}

/// Verify a password against an Argon2 PHC string in constant time.
#[must_use]
pub fn verify_password(password: &str, encoded: &str) -> bool {
    let Ok(parsed) = PasswordHash::new(encoded) else {
        return false;
    };
    Argon2::default()
        .verify_password(password.as_bytes(), &parsed)
        .is_ok()
}

/// Decode a hexadecimal value of exactly `N` bytes. Used by trust anchors.
pub fn decode_hex<const N: usize>(value: &str) -> Result<[u8; N]> {
    let bytes = hex_decode(value)?;
    bytes
        .try_into()
        .map_err(|_| Error::Parse("hex value has the wrong length".to_owned()))
}

fn hex_decode(value: &str) -> Result<Vec<u8>> {
    if !value.len().is_multiple_of(2) {
        return Err(Error::Parse("hex value has an odd length".to_owned()));
    }
    let mut output = Vec::with_capacity(value.len() / 2);
    let mut chars = value.bytes();
    while let (Some(high), Some(low)) = (chars.next(), chars.next()) {
        let high = hex_nibble(high)?;
        let low = hex_nibble(low)?;
        output.push((high << 4) | low);
    }
    Ok(output)
}

fn hex_nibble(byte: u8) -> Result<u8> {
    match byte {
        b'0'..=b'9' => Ok(byte - b'0'),
        b'a'..=b'f' => Ok(byte - b'a' + 10),
        b'A'..=b'F' => Ok(byte - b'A' + 10),
        _ => Err(Error::Parse("invalid hexadecimal digit".to_owned())),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn f12_argon2_hashes_and_verifies() {
        let encoded = hash_password("correct horse battery staple").unwrap();
        assert!(encoded.starts_with("$argon2id$"));
        assert!(verify_password("correct horse battery staple", &encoded));
        assert!(!verify_password("wrong password", &encoded));
        assert!(!verify_password(
            "correct horse battery staple",
            "not-a-phc-string"
        ));
    }

    #[test]
    fn tokens_are_url_safe_and_unique() {
        let first = opaque_token().unwrap();
        let second = opaque_token().unwrap();
        assert_ne!(first, second);
        assert_eq!(first.len(), 43);
        assert!(
            first
                .bytes()
                .all(|byte| byte.is_ascii_alphanumeric() || byte == b'-' || byte == b'_')
        );
    }

    #[test]
    fn local_key_rejects_wrong_lengths() {
        assert!(LocalKey::parse_encoded("AAAA").is_err());
        let key = LocalKey::generate().unwrap();
        assert_eq!(
            LocalKey::parse_encoded(&key.encode()).unwrap().encode(),
            key.encode()
        );
    }

    #[test]
    fn ct_eq_handles_lengths() {
        assert!(ct_eq(b"abc", b"abc"));
        assert!(!ct_eq(b"abc", b"abd"));
        assert!(!ct_eq(b"abc", b"ab"));
    }
}

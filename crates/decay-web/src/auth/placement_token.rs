//! The device token the shard handshake carries (`R-DELEGATED-KEYS`).
//!
//! The origin holds one long-term Ed25519 key. Its public half is configured on every shard
//! (`DECAY_SERVER_AUTH_PUBKEY_HEX`); the private half lives here and nowhere else, and the only thing it is used for is
//! binding an account to a device's own key:
//!
//!   1. the game generates an Ed25519 keypair on first launch and keeps the seed on the machine,
//!   2. the editor presents its device chain and that public key here,
//!   3. this module mints `(userId, clientPubkey)`-bound bytes the shard recognises,
//!   4. the game answers the handshake challenge with its private key, which is what makes a copied token useless.
//!
//! The format is the shard's, byte for byte — 128 bytes, little-endian, signature over the first 64 — because a
//! mismatch here is a login that fails with no sentence anyone can act on. `placement_token_agrees_with_shard` in
//! `decay-nettest` verifies a token minted by this module against the shard's own verifier, so the two cannot drift
//! silently.
//!
//! Nothing in the token names the game. A token says "this device is this account"; placement decides what that
//! account may join, and a ticket is what names a shard.
//!
//! @requirements R-DELEGATED-KEYS

use ed25519_dalek::{Signer, SigningKey};

/// Size of a serialized token, and the size the shard parses.
pub const TOKEN_BYTES: usize = 128;

/// Bytes covered by the issuer's signature.
pub const SIGNED_PREFIX: usize = 64;

/// Format version. The shard rejects anything else before it looks at the rest.
pub const VERSION: u8 = 3;

/// How long a minted token is good for. A play session is minutes, not days; a leaked token that expires at lunchtime
/// cannot be someone's evening.
pub const LIFETIME_SECS: i64 = 12 * 60 * 60;

/// How far in the past `issuedUnixSec` is set. A shard rejects a token that claims to be from the future, and the
/// device's clock is not this machine's clock; a minute of backdating absorbs that without widening the window.
pub const BACKDATE_SECS: i64 = 60;

/// Name of the environment variable holding the issuer seed, 64 hex characters.
pub const SEED_ENV: &str = "DECAY_PLACEMENT_ISSUER_SEED_HEX";

/// The issuer's key id, exactly as the shard computes it: the first four bytes of BLAKE3 over the public key,
/// little-endian, with zero moved to one because zero is what a zero-initialised token holds.
pub fn issuer_key_id(pubkey: &[u8; 32]) -> u32 {
    let digest = blake3::hash(pubkey);
    let bytes = digest.as_bytes();
    let kid = u32::from_le_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]);
    if kid == 0 { 1 } else { kid }
}

/// The 64-bit identity a token carries for an account.
///
/// It is derived from the pseudonym rather than allocated, so it is stable across restarts and restores and needs no
/// column. It is a label for logs and quotas: **the identity in a handshake is the client key**, and nothing
/// authorises on this number.
pub fn user_id_for(account: &str) -> u64 {
    let mut hasher = blake3::Hasher::new();
    hasher.update(b"decay.placement.user.v1");
    hasher.update(account.as_bytes());
    let digest = hasher.finalize();
    let bytes = digest.as_bytes();
    let id = u64::from_le_bytes([
        bytes[0], bytes[1], bytes[2], bytes[3], bytes[4], bytes[5], bytes[6], bytes[7],
    ]);
    if id == 0 { 1 } else { id }
}

/// Decode a 32-byte public key from 64 hex characters, in either case.
pub fn pubkey_from_hex(text: &str) -> Option<[u8; 32]> {
    let text = text.trim();
    if text.len() != 64 || !text.is_ascii() {
        return None;
    }
    let mut out = [0u8; 32];
    let bytes = text.as_bytes();
    for index in 0..32 {
        let high = hex_digit(bytes[index * 2])?;
        let low = hex_digit(bytes[index * 2 + 1])?;
        out[index] = (high << 4) | low;
    }
    Some(out)
}

/// The token as the 256 hex characters a config file or a log line can hold.
pub fn token_hex(token: &[u8; TOKEN_BYTES]) -> String {
    const DIGITS: &[u8; 16] = b"0123456789abcdef";
    let mut out = String::with_capacity(TOKEN_BYTES * 2);
    for byte in token {
        out.push(DIGITS[(byte >> 4) as usize] as char);
        out.push(DIGITS[(byte & 0x0F) as usize] as char);
    }
    out
}

fn hex_digit(byte: u8) -> Option<u8> {
    match byte {
        b'0'..=b'9' => Some(byte - b'0'),
        b'a'..=b'f' => Some(byte - b'a' + 10),
        b'A'..=b'F' => Some(byte - b'A' + 10),
        _ => None,
    }
}

/// The origin's long-term signing key.
///
/// It is built once at startup and shared; a deployment without one answers `None` and the minting route says so
/// rather than handing out a token no shard would accept.
#[derive(Clone)]
pub struct IssuerKey {
    signing: SigningKey,
    kid: u32,
}

impl IssuerKey {
    /// Build from a 32-byte seed in hex. A malformed seed is an error with a sentence: a deployment that mistyped it
    /// should learn at startup, not from a player's failed login.
    pub fn from_seed_hex(seed: &str) -> Result<Self, String> {
        let seed = seed.trim();
        if seed.len() != 64 || !seed.is_ascii() {
            return Err(format!("{SEED_ENV} must be 64 hex characters"));
        }
        let mut bytes = [0u8; 32];
        let raw = seed.as_bytes();
        for index in 0..32 {
            let high = hex_digit(raw[index * 2])
                .ok_or_else(|| format!("{SEED_ENV} is not hexadecimal"))?;
            let low = hex_digit(raw[index * 2 + 1])
                .ok_or_else(|| format!("{SEED_ENV} is not hexadecimal"))?;
            bytes[index] = (high << 4) | low;
        }
        let signing = SigningKey::from_bytes(&bytes);
        let kid = issuer_key_id(signing.verifying_key().as_bytes());
        Ok(Self { signing, kid })
    }

    /// Read the seed from the environment. `Ok(None)` means the deployment has not configured an issuer, which is the
    /// state of every deployment that never asked for signed handshakes; an unreadable value is an error.
    pub fn from_env() -> Result<Option<Self>, String> {
        match std::env::var(SEED_ENV) {
            Ok(value) if !value.trim().is_empty() => Self::from_seed_hex(&value).map(Some),
            _ => Ok(None),
        }
    }

    /// The id the shard resolves this key by. It is inside the signed prefix, so naming a different issuer breaks the
    /// signature rather than redirecting the check.
    pub fn kid(&self) -> u32 {
        self.kid
    }

    /// The public half, which is what `DECAY_SERVER_AUTH_PUBKEY_HEX` should hold.
    pub fn public_hex(&self) -> String {
        token_hex(&{
            let mut buffer = [0u8; TOKEN_BYTES];
            buffer[..32].copy_from_slice(self.signing.verifying_key().as_bytes());
            buffer
        })[..64]
            .to_owned()
    }

    /// Mint a token for `client_pubkey`, backdated by [`BACKDATE_SECS`] and good for [`LIFETIME_SECS`].
    ///
    /// `client_pubkey` is the device's own key. The shard verifies this signature and then requires the device to answer
    /// its challenge with the matching private key, so the token alone is not a session.
    pub fn mint(
        &self,
        user_id: u64,
        client_pubkey: &[u8; 32],
        now_unix_sec: i64,
    ) -> [u8; TOKEN_BYTES] {
        // A cast would have to be justified to the sign-loss lint; the token's own clamp is the justification, so the
        // conversion asks for it directly and cannot silently reinterpret a negative.
        let issued = u64::try_from(now_unix_sec.saturating_sub(BACKDATE_SECS)).unwrap_or(0);
        let expiry = issued.saturating_add(LIFETIME_SECS as u64);
        let mut token = [0u8; TOKEN_BYTES];
        token[0] = VERSION;
        token[1..5].copy_from_slice(&self.kid.to_le_bytes());
        // bytes 5..8 stay zero: they are reserved on the wire, and v3 reads them only to reject them.
        token[8..16].copy_from_slice(&user_id.to_le_bytes());
        token[16..24].copy_from_slice(&expiry.to_le_bytes());
        token[24..32].copy_from_slice(&issued.to_le_bytes());
        token[32..64].copy_from_slice(client_pubkey);
        let signature = self.signing.sign(&token[..SIGNED_PREFIX]);
        token[SIGNED_PREFIX..].copy_from_slice(&signature.to_bytes());
        token
    }
}

static SHARED: std::sync::OnceLock<Result<Option<IssuerKey>, String>> = std::sync::OnceLock::new();

/// The deployment's issuer, read from the environment once.
///
/// `Ok(None)` is a deployment that never configured one: the minting route then says so, once, instead of handing out a
/// token no shard would accept. `Err` is a seed that is present and wrong, which a startup check should refuse.
pub fn shared_issuer() -> Result<Option<&'static IssuerKey>, &'static str> {
    match SHARED.get_or_init(IssuerKey::from_env) {
        Ok(Some(key)) => Ok(Some(key)),
        Ok(None) => Ok(None),
        Err(error) => Err(error.as_str()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ed25519_dalek::{Signature, Verifier, VerifyingKey};

    fn issuer() -> IssuerKey {
        IssuerKey::from_seed_hex(&"7a".repeat(32)).expect("a 32-byte seed")
    }

    #[test]
    fn a_minted_token_is_the_shards_layout() {
        let issuer = issuer();
        let device = SigningKey::from_bytes(&[9u8; 32]);
        let pubkey = device.verifying_key().to_bytes();
        let token = issuer.mint(4242, &pubkey, 1_800_000_000);
        assert_eq!(token.len(), TOKEN_BYTES);
        assert_eq!(token[0], VERSION);
        assert_eq!(
            u32::from_le_bytes(token[1..5].try_into().unwrap()),
            issuer.kid()
        );
        assert_eq!(&token[5..8], &[0, 0, 0]);
        assert_eq!(u64::from_le_bytes(token[8..16].try_into().unwrap()), 4242);
        assert_eq!(
            u64::from_le_bytes(token[24..32].try_into().unwrap()),
            1_800_000_000 - BACKDATE_SECS as u64
        );
        assert_eq!(
            u64::from_le_bytes(token[16..24].try_into().unwrap()),
            1_800_000_000 - BACKDATE_SECS as u64 + LIFETIME_SECS as u64
        );
        assert_eq!(&token[32..64], pubkey.as_slice());
    }

    #[test]
    fn the_signature_covers_the_account_and_the_device_key() {
        let issuer = issuer();
        let device = SigningKey::from_bytes(&[9u8; 32]);
        let token = issuer.mint(4242, &device.verifying_key().to_bytes(), 1_800_000_000);
        let verifying: VerifyingKey = issuer.signing.verifying_key();
        let signature = Signature::from_bytes(token[64..].try_into().unwrap());
        assert!(
            verifying
                .verify(&token[..SIGNED_PREFIX], &signature)
                .is_ok()
        );

        // A signature over everything but the device key would make a token replayable by anyone who read it.
        let mut other = token;
        other[40] ^= 0x01;
        let forged = Signature::from_bytes(other[64..].try_into().unwrap());
        assert!(verifying.verify(&other[..SIGNED_PREFIX], &forged).is_err());
    }

    #[test]
    fn the_key_id_matches_the_shard_rule() {
        let pubkey = SigningKey::from_bytes(&[3u8; 32])
            .verifying_key()
            .to_bytes();
        let digest = blake3::hash(&pubkey);
        let expected = u32::from_le_bytes(digest.as_bytes()[..4].try_into().unwrap());
        assert_eq!(
            issuer_key_id(&pubkey),
            if expected == 0 { 1 } else { expected }
        );
        assert_ne!(
            issuer_key_id(&pubkey),
            0,
            "zero is the no-id value on the wire"
        );
    }

    #[test]
    fn an_account_gets_one_stable_identity() {
        let first = user_id_for("u_7f3a9c");
        assert_eq!(first, user_id_for("u_7f3a9c"));
        assert_ne!(first, user_id_for("u_7f3a9d"));
        assert_ne!(first, 0);
    }

    /// Prints the vector `decay-nettest` verifies. A format that only this crate agrees with is not a format.
    #[test]
    fn shard_vector() {
        let issuer = IssuerKey::from_seed_hex(&"7a".repeat(32)).expect("a 32-byte seed");
        let device = SigningKey::from_bytes(&[9u8; 32]);
        let token = issuer.mint(4242, &device.verifying_key().to_bytes(), 1_800_000_000);
        println!("SHARD-VECTOR issuer={}", issuer.public_hex());
        println!("SHARD-VECTOR kid={}", issuer.kid());
        println!("SHARD-VECTOR token={}", token_hex(&token));
    }

    #[test]
    fn a_malformed_seed_is_a_sentence_not_a_panic() {
        assert!(IssuerKey::from_seed_hex("").is_err());
        assert!(IssuerKey::from_seed_hex("zz").is_err());
        assert!(IssuerKey::from_seed_hex(&"g".repeat(64)).is_err());
        assert!(IssuerKey::from_seed_hex(&"7a".repeat(33)).is_err());
    }

    #[test]
    fn a_public_key_arrives_as_hex_or_not_at_all() {
        let key = [0xABu8; 32];
        let hex = token_hex(&{
            let mut buffer = [0u8; TOKEN_BYTES];
            buffer[..32].copy_from_slice(&key);
            buffer
        });
        assert_eq!(pubkey_from_hex(&hex[..64]), Some(key));
        assert_eq!(pubkey_from_hex(&hex[..64].to_uppercase()), Some(key));
        assert_eq!(pubkey_from_hex(&hex[..62]), None);
        assert_eq!(pubkey_from_hex(&format!("{}zz", &hex[..62])), None);
    }
}

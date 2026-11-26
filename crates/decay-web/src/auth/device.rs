//! The editor's device-authorization flow (A2, `ACCOUNTS` §3).
//!
//! The editor never sees a password. It asks the site for a code, a person approves that code in a browser they are
//! already signed in to, and the editor exchanges it once for a refresh chain. The three properties the plan insists
//! on are all here:
//!
//! * **The user code is the phishing step**, so it is eight unambiguous characters, single use, and entry is limited;
//!   the device code is 256 bits and never shown to a person.
//! * **Polling is rate limited per code**, because a token endpoint that answers instantly is a brute-force oracle.
//! * **Refresh rotation is idempotent for 30 s** (D11): a lost response is a retry, not a reuse report. The successor
//!   is derived from a key and a counter, so no successor is ever stored, and re-presenting the previous token inside
//!   the window returns the same one.
//!
//! Storage is a seam ([`DeviceStore`]): Postgres in a deployment, memory in tests and local development. Neither
//! implementation can hand out a working credential from a read alone — the code is stored as a hash and the chain as
//! a counter.
//!
//! @requirements F-04, F-09, F-10

use std::collections::HashMap;
use std::fmt;
use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use secrecy::{ExposeSecret, SecretString};
use uuid::Uuid;

use crate::crypto::{LocalKey, ct_eq, hex_lower, opaque_token, random_bytes, sha256};
use crate::error::{Error, Result};
use crate::ids::Pseudonym;

/// How long a device code lives.
pub const DEVICE_CODE_TTL_SECS: i64 = 600;
/// The minimum gap between two polls for one code.
pub const POLL_INTERVAL_SECS: i64 = 5;
/// A refresh chain's absolute cap: after this a person approves again (D11).
pub const CHAIN_TTL_SECS: i64 = 90 * 86_400;
/// How long a re-presented previous token returns the live successor (D11).
pub const ROTATION_GRACE_SECS: i64 = 30;
/// Characters a user code is drawn from: no O/0, I/1/L, S/5, Z/2.
const USER_CODE_ALPHABET: &[u8] = b"ABCDEFGHJKMNPQRSTUVWXY346789";
/// How many characters a user code has.
pub const USER_CODE_CHARS: usize = 8;
/// How many times a start may retry when a generated user code is already live.
const START_ATTEMPTS: usize = 5;

/// The platform a request comes from, which the approval page shows.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Platform {
    /// Windows.
    Windows,
    /// Linux.
    Linux,
    /// macOS.
    Macos,
}

impl Platform {
    /// Wire representation.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Windows => "windows",
            Self::Linux => "linux",
            Self::Macos => "macos",
        }
    }

    /// Parse a platform, refusing an unknown one by name.
    pub fn parse(value: &str) -> Result<Self> {
        match value {
            "windows" => Ok(Self::Windows),
            "linux" => Ok(Self::Linux),
            "macos" => Ok(Self::Macos),
            other => Err(Error::Parse(format!(
                "platform must be windows, linux or macos, got {other:?}"
            ))),
        }
    }
}

/// What the requesting editor says about itself. It is a claim, shown to the person approving, never trusted as
/// identity.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct DeviceRequest {
    /// A short name, such as the machine's host name.
    pub name: String,
    /// The platform.
    pub platform: Platform,
}

impl DeviceRequest {
    /// Validate a request: a non-empty printable name of at most 64 characters.
    pub fn parse(name: &str, platform: &str) -> Result<Self> {
        let name = name.trim();
        if name.is_empty() || name.chars().count() > 64 {
            return Err(Error::Parse(
                "device name must be 1 to 64 characters".to_owned(),
            ));
        }
        if name.chars().any(char::is_control) {
            return Err(Error::Parse(
                "device name must not contain control characters".to_owned(),
            ));
        }
        Ok(Self {
            name: name.to_owned(),
            platform: Platform::parse(platform)?,
        })
    }
}

/// The secret half of a device authorization. 256 bits, never shown to a person.
#[derive(Clone)]
pub struct DeviceCode(SecretString);

impl DeviceCode {
    /// Generate a fresh code.
    pub fn generate() -> Result<Self> {
        Ok(Self(SecretString::from(opaque_token()?)))
    }

    /// Parse one from a request.
    pub fn parse(value: &str) -> Result<Self> {
        if value.len() != 43
            || !value
                .bytes()
                .all(|byte| byte.is_ascii_alphanumeric() || byte == b'-' || byte == b'_')
        {
            return Err(Error::Parse("invalid device code".to_owned()));
        }
        Ok(Self(SecretString::from(value.to_owned())))
    }

    /// Stored as a hash, compared by hash.
    #[must_use]
    pub fn hash(&self) -> [u8; 32] {
        sha256(self.0.expose_secret().as_bytes())
    }

    /// The value the editor holds.
    #[must_use]
    pub fn expose(&self) -> &str {
        self.0.expose_secret()
    }
}

impl fmt::Debug for DeviceCode {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("DeviceCode(<redacted>)")
    }
}

/// The eight characters a person types. Not secret in the same sense: it is shown to a browser session.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct UserCode(String);

impl UserCode {
    /// Generate one from OS entropy without modulo bias: the alphabet is 28 characters, so a byte below 28 is taken
    /// and anything else is dropped.
    pub fn generate() -> Result<Self> {
        let mut code = String::with_capacity(USER_CODE_CHARS);
        while code.len() < USER_CODE_CHARS {
            for byte in random_bytes::<32>()? {
                if usize::from(byte) < USER_CODE_ALPHABET.len() && code.len() < USER_CODE_CHARS {
                    code.push(char::from(USER_CODE_ALPHABET[usize::from(byte)]));
                }
            }
        }
        Ok(Self(code))
    }

    /// Normalize typed input: strip spaces and dashes, fold to upper case, refuse anything else.
    pub fn parse(value: &str) -> Result<Self> {
        let normalized: String = value
            .chars()
            .filter(|character| !character.is_whitespace() && *character != '-')
            .map(|character| character.to_ascii_uppercase())
            .collect();
        if normalized.chars().count() != USER_CODE_CHARS
            || !normalized
                .bytes()
                .all(|byte| USER_CODE_ALPHABET.contains(&byte))
        {
            return Err(Error::Parse(
                "a device code is eight characters from the unambiguous alphabet".to_owned(),
            ));
        }
        Ok(Self(normalized))
    }

    /// Display form, `ABCD-EFGH`.
    #[must_use]
    pub fn display(&self) -> String {
        format!("{}-{}", &self.0[..4], &self.0[4..])
    }

    /// Bare form for storage and comparison.
    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

/// A refresh chain's token: `"<chain uuid>.<hex mac>"`. The secret never leaves the server; the token is a MAC over
/// the chain id and its counter (D11).
#[derive(Clone, Eq, PartialEq)]
pub struct ChainToken(String);

impl fmt::Debug for ChainToken {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("ChainToken(<redacted>)")
    }
}

impl ChainToken {
    /// The chain id half.
    #[must_use]
    pub fn chain_id(&self) -> &str {
        self.0.split_once('.').map_or("", |(id, _)| id)
    }

    /// The whole token.
    #[must_use]
    pub fn expose(&self) -> &str {
        &self.0
    }

    fn parse(value: &str) -> Result<(Uuid, &str)> {
        let Some((id, mac)) = value.split_once('.') else {
            return Err(Error::Parse("invalid refresh token".to_owned()));
        };
        let Ok(id) = Uuid::parse_str(id) else {
            return Err(Error::Parse("invalid refresh token".to_owned()));
        };
        if mac.len() != 64 || !mac.bytes().all(|byte| byte.is_ascii_hexdigit()) {
            return Err(Error::Parse("invalid refresh token".to_owned()));
        }
        Ok((id, mac))
    }
}

/// What a start request produced.
#[derive(Clone, Debug)]
pub struct Started {
    /// Secret half, held by the editor.
    pub device_code: DeviceCode,
    /// Shown to the person.
    pub user_code: UserCode,
    /// Unix seconds after which the code is refused.
    pub expires_at: i64,
}

/// What the token endpoint answers.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum Poll {
    /// Approved and not yet consumed. The editor now holds a refresh chain.
    Approved {
        /// The account the person approved for.
        account: Pseudonym,
        /// The first refresh token.
        refresh: ChainToken,
        /// The chain's identifier, so a sign-out can revoke exactly it.
        chain: Uuid,
    },
    /// Not approved yet; poll again after the interval.
    Pending,
    /// Polled too soon; the answer is the same as pending, plus a longer wait.
    SlowDown,
    /// The code expired unused.
    Expired,
    /// No such code: consumed, or never issued.
    Unknown,
}

/// The store's half of a poll: an approved code yields an account and a new chain id, never a token.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum Polled {
    /// Not approved yet.
    Pending,
    /// Polled inside the interval.
    SlowDown,
    /// Approved; the chain row exists and the code is spent.
    Approved {
        /// The approving account.
        account: Pseudonym,
        /// The new chain.
        chain: Uuid,
    },
    /// Expired unused.
    Expired,
    /// Never issued, or spent.
    Unknown,
}

/// The outcome of approving a user code.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Approval {
    /// Approved; the editor can collect it once.
    Approved,
    /// An unknown code. Deliberately indistinguishable from a code that was never issued.
    Unknown,
    /// Already approved by someone; a second approval is refused rather than overwriting the first.
    AlreadyApproved,
    /// Expired before it was approved.
    Expired,
}

/// What the approval page shows about a waiting request.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct RequestView {
    /// The name the editor claimed.
    pub name: String,
    /// The platform it claimed.
    pub platform: Platform,
    /// Unix seconds when the code was issued.
    pub requested_at: i64,
}

/// A chain as the store knows it: no successor, only where the counter is.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ChainRecord {
    /// The account the chain belongs to.
    pub account: Pseudonym,
    /// The last spent counter.
    pub counter: u64,
    /// Unix seconds of the last rotation.
    pub last_rotation: i64,
    /// Unix seconds when the chain began.
    pub created_at: i64,
    /// True once reuse or sign-out killed it.
    pub revoked: bool,
}

impl ChainRecord {
    /// Whether this chain can still authenticate anything: not revoked, and inside its ninety-day cap.
    #[must_use]
    pub fn is_live(&self, now: i64) -> bool {
        !self.revoked && now < self.created_at.saturating_add(CHAIN_TTL_SECS)
    }
}

/// The outcome of a refresh.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum Refresh {
    /// A normal rotation: the presented token is spent and this is its derived successor.
    Rotated(ChainToken),
    /// A retry inside the grace window: the successor is the same one the lost response carried.
    Idempotent(ChainToken),
    /// The token is not this chain's current or previous value. The chain is revoked.
    Reuse,
    /// The chain is revoked, expired or unknown.
    Expired,
}

/// Persistence seam for the device flow.
#[async_trait]
pub trait DeviceStore: Send + Sync + fmt::Debug {
    /// Insert a pending code. Returns [`Error::Conflict`] when the user code is already live.
    async fn start(
        &self,
        code_hash: &[u8; 32],
        user_code: &str,
        request: &DeviceRequest,
        created_at: i64,
        expires_at: i64,
    ) -> Result<()>;

    /// What is being approved, while the code is waiting.
    async fn describe(&self, user_code: &str, now: i64) -> Result<Option<RequestView>>;

    /// Approve once.
    async fn approve(&self, user_code: &str, account: &Pseudonym, now: i64) -> Result<Approval>;

    /// Poll, with the interval enforced and the code spent when it is collected.
    async fn poll(&self, code_hash: &[u8; 32], now: i64) -> Result<Polled>;

    /// A chain's current state.
    async fn chain(&self, id: Uuid) -> Result<Option<ChainRecord>>;

    /// Record one rotation.
    async fn advance(&self, id: Uuid, counter: u64, now: i64) -> Result<()>;

    /// Revoke a chain. False when it did not exist.
    async fn revoke(&self, id: Uuid, now: i64) -> Result<bool>;

    /// Every chain an account has, oldest first, for the settings page.
    async fn chains_for(&self, account: &Pseudonym) -> Result<Vec<(Uuid, ChainRecord)>>;

    /// Start a chain for an account with no approval step, and answer its id.
    ///
    /// Only the launch handshake uses this, and it is an approval in a different costume: the launch code was minted in
    /// the account's own signed-in session, is bound to one origin, works once and lives a minute, so a caller holding
    /// one has already proved what the browser would have asked it to prove a second time.
    async fn bind(&self, account: &Pseudonym, now: i64) -> Result<Uuid>;

    /// Revoke every live chain an account has, and report how many ended.
    async fn revoke_all(&self, account: &Pseudonym, now: i64) -> Result<u64>;

    /// Spend every code this account approved but never collected. Without this, a poll after
    /// "sign out everywhere" would mint a fresh chain for an approval that should have died.
    async fn revoke_pending(&self, account: &Pseudonym, now: i64) -> Result<u64>;
}

#[derive(Clone, Debug)]
struct StoredCode {
    request: DeviceRequest,
    created_at: i64,
    expires_at: i64,
    last_poll: Option<i64>,
    approved: Option<Pseudonym>,
}

/// In-memory store for tests and local development. A restart loses pending codes and chains; a deployment uses
/// [`crate::auth::PgDeviceStore`].
#[derive(Clone, Debug, Default)]
pub struct MemoryDeviceStore {
    codes: Arc<Mutex<HashMap<[u8; 32], StoredCode>>>,
    users: Arc<Mutex<HashMap<String, [u8; 32]>>>,
    chains: Arc<Mutex<HashMap<Uuid, ChainRecord>>>,
}

impl MemoryDeviceStore {
    /// Empty store.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    fn lock<T>(lock: &Mutex<T>) -> Result<std::sync::MutexGuard<'_, T>> {
        lock.lock()
            .map_err(|_| Error::Crypto("device store lock poisoned".to_owned()))
    }
}

#[async_trait]
impl DeviceStore for MemoryDeviceStore {
    async fn start(
        &self,
        code_hash: &[u8; 32],
        user_code: &str,
        request: &DeviceRequest,
        created_at: i64,
        expires_at: i64,
    ) -> Result<()> {
        let mut codes = Self::lock(&self.codes)?;
        let mut users = Self::lock(&self.users)?;
        if users.contains_key(user_code) {
            return Err(Error::Conflict("user code already live".to_owned()));
        }
        codes.insert(
            *code_hash,
            StoredCode {
                request: request.clone(),
                created_at,
                expires_at,
                last_poll: None,
                approved: None,
            },
        );
        users.insert(user_code.to_owned(), *code_hash);
        Ok(())
    }

    async fn describe(&self, user_code: &str, now: i64) -> Result<Option<RequestView>> {
        let users = Self::lock(&self.users)?;
        let Some(hash) = users.get(user_code).copied() else {
            return Ok(None);
        };
        let codes = Self::lock(&self.codes)?;
        Ok(codes.get(&hash).and_then(|code| {
            (now < code.expires_at && code.approved.is_none()).then(|| RequestView {
                name: code.request.name.clone(),
                platform: code.request.platform,
                requested_at: code.created_at,
            })
        }))
    }

    async fn approve(&self, user_code: &str, account: &Pseudonym, now: i64) -> Result<Approval> {
        let hash = {
            let users = Self::lock(&self.users)?;
            let Some(hash) = users.get(user_code).copied() else {
                return Ok(Approval::Unknown);
            };
            hash
        };
        let mut codes = Self::lock(&self.codes)?;
        let Some(code) = codes.get_mut(&hash) else {
            return Ok(Approval::Unknown);
        };
        if now >= code.expires_at {
            // Left in place so a poll can tell `expired` from `unknown`; the poll removes it.
            return Ok(Approval::Expired);
        }
        if code.approved.is_some() {
            return Ok(Approval::AlreadyApproved);
        }
        code.approved = Some(account.clone());
        Self::lock(&self.users)?.remove(user_code);
        Ok(Approval::Approved)
    }

    async fn poll(&self, code_hash: &[u8; 32], now: i64) -> Result<Polled> {
        let mut codes = Self::lock(&self.codes)?;
        let Some(code) = codes.get_mut(code_hash) else {
            return Ok(Polled::Unknown);
        };
        if now >= code.expires_at {
            codes.remove(code_hash);
            return Ok(Polled::Expired);
        }
        if let Some(last) = code.last_poll
            && now.saturating_sub(last) < POLL_INTERVAL_SECS
        {
            return Ok(Polled::SlowDown);
        }
        code.last_poll = Some(now);
        let Some(account) = code.approved.clone() else {
            return Ok(Polled::Pending);
        };
        codes.remove(code_hash);
        let chain = Uuid::new_v4();
        Self::lock(&self.chains)?.insert(
            chain,
            ChainRecord {
                account: account.clone(),
                counter: 0,
                last_rotation: now,
                created_at: now,
                revoked: false,
            },
        );
        Ok(Polled::Approved { account, chain })
    }

    async fn bind(&self, account: &Pseudonym, now: i64) -> Result<Uuid> {
        let chain = Uuid::new_v4();
        Self::lock(&self.chains)?.insert(
            chain,
            ChainRecord {
                account: account.clone(),
                counter: 0,
                last_rotation: now,
                created_at: now,
                revoked: false,
            },
        );
        Ok(chain)
    }

    async fn chain(&self, id: Uuid) -> Result<Option<ChainRecord>> {
        Ok(Self::lock(&self.chains)?.get(&id).cloned())
    }

    async fn advance(&self, id: Uuid, counter: u64, now: i64) -> Result<()> {
        if let Some(chain) = Self::lock(&self.chains)?.get_mut(&id) {
            chain.counter = counter;
            chain.last_rotation = now;
        }
        Ok(())
    }

    async fn revoke(&self, id: Uuid, _now: i64) -> Result<bool> {
        let mut chains = Self::lock(&self.chains)?;
        match chains.get_mut(&id) {
            Some(chain) => {
                chain.revoked = true;
                Ok(true)
            }
            None => Ok(false),
        }
    }

    async fn chains_for(&self, account: &Pseudonym) -> Result<Vec<(Uuid, ChainRecord)>> {
        let chains = Self::lock(&self.chains)?;
        let mut rows: Vec<(Uuid, ChainRecord)> = chains
            .iter()
            .filter(|(_, chain)| &chain.account == account)
            .map(|(id, chain)| (*id, chain.clone()))
            .collect();
        rows.sort_by_key(|(_, chain)| chain.created_at);
        Ok(rows)
    }

    async fn revoke_all(&self, account: &Pseudonym, _now: i64) -> Result<u64> {
        let mut chains = Self::lock(&self.chains)?;
        let mut ended = 0_u64;
        for chain in chains.values_mut() {
            if &chain.account == account && !chain.revoked {
                chain.revoked = true;
                ended = ended.saturating_add(1);
            }
        }
        Ok(ended)
    }

    async fn revoke_pending(&self, account: &Pseudonym, _now: i64) -> Result<u64> {
        let mut codes = Self::lock(&self.codes)?;
        let before = codes.len();
        codes.retain(|_, code| code.approved.as_ref() != Some(account));
        Ok(u64::try_from(before.saturating_sub(codes.len())).unwrap_or(0))
    }
}

/// The flow, bound to one key and one store.
#[derive(Clone)]
pub struct DeviceFlow {
    key: LocalKey,
    store: Arc<dyn DeviceStore>,
}

impl fmt::Debug for DeviceFlow {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("DeviceFlow(<store>)")
    }
}

impl DeviceFlow {
    /// Build a flow. The key only ever derives and verifies refresh tokens.
    #[must_use]
    pub fn new(store: Arc<dyn DeviceStore>, key: LocalKey) -> Self {
        Self { key, store }
    }

    /// Start an authorization, retrying the vanishingly unlikely live user-code collision.
    pub async fn start(&self, request: DeviceRequest, now: i64) -> Result<Started> {
        let expires_at = now.saturating_add(DEVICE_CODE_TTL_SECS);
        for _ in 0..START_ATTEMPTS {
            let device_code = DeviceCode::generate()?;
            let user_code = UserCode::generate()?;
            match self
                .store
                .start(
                    &device_code.hash(),
                    user_code.as_str(),
                    &request,
                    now,
                    expires_at,
                )
                .await
            {
                Ok(()) => {
                    return Ok(Started {
                        device_code,
                        user_code,
                        expires_at,
                    });
                }
                Err(Error::Conflict(_)) => {}
                Err(error) => return Err(error),
            }
        }
        Err(Error::Conflict(
            "could not allocate an unused device code".to_owned(),
        ))
    }

    /// Approve a user code for an account. Approval is per code and happens once.
    pub async fn approve(
        &self,
        user_code: &UserCode,
        account: &Pseudonym,
        now: i64,
    ) -> Result<Approval> {
        self.store.approve(user_code.as_str(), account, now).await
    }

    /// Bind a device to an account without the browser half of the flow, for a caller that proved itself another way.
    /// Returns the first refresh token and the chain id, which is exactly what [`Self::poll`] hands a launcher.
    pub async fn bind(&self, account: &Pseudonym, now: i64) -> Result<(ChainToken, Uuid)> {
        let chain = self.store.bind(account, now).await?;
        Ok((ChainToken(self.token_for(chain, 0)), chain))
    }

    /// What a person is being asked to approve.
    pub async fn describe(&self, user_code: &UserCode, now: i64) -> Result<Option<RequestView>> {
        self.store.describe(user_code.as_str(), now).await
    }

    /// Collect an approved authorization. The device code is consumed here, once.
    pub async fn poll(&self, device_code: &DeviceCode, now: i64) -> Result<Poll> {
        match self.store.poll(&device_code.hash(), now).await? {
            Polled::Pending => Ok(Poll::Pending),
            Polled::SlowDown => Ok(Poll::SlowDown),
            Polled::Expired => Ok(Poll::Expired),
            Polled::Unknown => Ok(Poll::Unknown),
            Polled::Approved { account, chain } => Ok(Poll::Approved {
                account,
                refresh: ChainToken(self.token_for(chain, 0)),
                chain,
            }),
        }
    }

    /// Rotate a refresh token, with D11's grace window.
    pub async fn refresh(&self, presented: &str, now: i64) -> Result<Refresh> {
        let Ok((chain_id, mac)) = ChainToken::parse(presented) else {
            return Ok(Refresh::Reuse);
        };
        let Some(chain) = self.store.chain(chain_id).await? else {
            return Ok(Refresh::Expired);
        };
        if chain.revoked || now >= chain.created_at.saturating_add(CHAIN_TTL_SECS) {
            return Ok(Refresh::Expired);
        }

        let current = self.mac_for(chain_id, chain.counter);
        if ct_eq(mac.as_bytes(), current.as_bytes()) {
            let next = chain.counter.saturating_add(1);
            self.store.advance(chain_id, next, now).await?;
            return Ok(Refresh::Rotated(ChainToken(self.token_for(chain_id, next))));
        }

        if chain.counter > 0 && now.saturating_sub(chain.last_rotation) <= ROTATION_GRACE_SECS {
            let previous = self.mac_for(chain_id, chain.counter.saturating_sub(1));
            if ct_eq(mac.as_bytes(), previous.as_bytes()) {
                // The lost response's retry: the same successor, without advancing again.
                return Ok(Refresh::Idempotent(ChainToken(
                    self.token_for(chain_id, chain.counter),
                )));
            }
        }

        // Anything else is reuse of a spent token, and the whole chain dies.
        self.store.revoke(chain_id, now).await?;
        tracing::warn!(chain = %chain_id, "refresh token reuse: chain revoked");
        Ok(Refresh::Reuse)
    }

    /// The account behind a refresh token, without rotating it. Used by the handoff exchange, which authenticates the
    /// launcher and must not spend the launcher's rotation to do it.
    pub async fn account_for_token(&self, presented: &str, now: i64) -> Result<Option<Pseudonym>> {
        let Ok((chain_id, mac)) = ChainToken::parse(presented) else {
            return Ok(None);
        };
        let Some(chain) = self.store.chain(chain_id).await? else {
            return Ok(None);
        };
        if chain.revoked || now >= chain.created_at.saturating_add(CHAIN_TTL_SECS) {
            return Ok(None);
        }
        if ct_eq(
            mac.as_bytes(),
            self.mac_for(chain_id, chain.counter).as_bytes(),
        ) {
            return Ok(Some(chain.account));
        }
        if chain.counter > 0 && now.saturating_sub(chain.last_rotation) <= ROTATION_GRACE_SECS {
            let previous = self.mac_for(chain_id, chain.counter.saturating_sub(1));
            if ct_eq(mac.as_bytes(), previous.as_bytes()) {
                return Ok(Some(chain.account));
            }
        }
        Ok(None)
    }

    /// How many seconds this chain has left before its absolute ninety-day cap. The caller must already have
    /// authenticated the token; this answers the lifetime question without rotating it.
    pub async fn chain_expires_in(&self, presented: &str, now: i64) -> Result<Option<i64>> {
        let Ok((chain_id, _mac)) = ChainToken::parse(presented) else {
            return Ok(None);
        };
        let Some(chain) = self.store.chain(chain_id).await? else {
            return Ok(None);
        };
        let expires_at = chain.created_at.saturating_add(CHAIN_TTL_SECS);
        if chain.revoked || now >= expires_at {
            return Ok(None);
        }
        Ok(Some(expires_at.saturating_sub(now)))
    }

    /// Revoke a chain, used by sign-out-everywhere and by a device list.
    pub async fn revoke_chain(&self, chain: Uuid, now: i64) -> Result<bool> {
        self.store.revoke(chain, now).await
    }

    /// Revoke the chain a refresh token names, but only when that token still authenticates it. This is the editor's
    /// local "sign out" half: the token is checked like any other use of the chain, so a stale or replayed token cannot
    /// end somebody else's editor.
    pub async fn revoke_token(&self, presented: &str, now: i64) -> Result<bool> {
        if self.account_for_token(presented, now).await?.is_none() {
            return Ok(false);
        }
        let Ok((chain_id, _mac)) = ChainToken::parse(presented) else {
            return Ok(false);
        };
        self.revoke_chain(chain_id, now).await
    }

    /// Every chain an account has, for the settings page.
    pub async fn chains_for(&self, account: &Pseudonym) -> Result<Vec<(Uuid, ChainRecord)>> {
        self.store.chains_for(account).await
    }

    /// Revoke every editor an account has signed in, including one it approved but never collected. Used by
    /// sign-out-everywhere and a password change; erasure removes the rows by cascade instead.
    pub async fn revoke_all(&self, account: &Pseudonym, now: i64) -> Result<u64> {
        self.store.revoke_pending(account, now).await?;
        self.store.revoke_all(account, now).await
    }

    /// The account a live chain belongs to, for the account chip. A revoked or expired chain names nobody: the
    /// settings page must not offer a revoke action for a session that has already ended.
    pub async fn chain_account(&self, chain: Uuid, now: i64) -> Result<Option<Pseudonym>> {
        let Some(record) = self.store.chain(chain).await? else {
            return Ok(None);
        };
        Ok(record.is_live(now).then_some(record.account))
    }

    fn mac_for(&self, chain: Uuid, counter: u64) -> String {
        let id = chain.as_bytes();
        let mac = self
            .key
            .keyed_hash(&[b"device-chain", id, &counter.to_be_bytes()]);
        hex_lower(&mac)
    }

    fn token_for(&self, chain: Uuid, counter: u64) -> String {
        format!("{chain}.{}", self.mac_for(chain, counter))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn flow() -> DeviceFlow {
        DeviceFlow::new(
            Arc::new(MemoryDeviceStore::new()),
            LocalKey::parse_encoded("AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA").expect("key"),
        )
    }

    fn request() -> DeviceRequest {
        DeviceRequest::parse("studio-pc", "windows").expect("request")
    }

    fn account() -> Pseudonym {
        Pseudonym::parse("moon").expect("account")
    }

    #[test]
    fn f10_a_user_code_is_eight_unambiguous_characters() {
        let code = UserCode::generate().expect("code");
        assert_eq!(code.as_str().len(), USER_CODE_CHARS);
        assert!(
            code.as_str()
                .bytes()
                .all(|byte| { USER_CODE_ALPHABET.contains(&byte) })
        );
        assert_eq!(UserCode::parse(&code.display()).expect("parse"), code);
        assert_eq!(
            UserCode::parse(&format!("{} ", code.as_str().to_ascii_lowercase())).expect("parse"),
            code
        );
        for bad in ["", "ABC", "ABCD-EFGHI", "ABCD-EFG0", "ABCD EFGH!"] {
            assert!(UserCode::parse(bad).is_err(), "{bad:?} must be refused");
        }
    }

    #[tokio::test]
    async fn f10_the_user_code_cannot_be_guessed_from_the_device_code() {
        let flow = flow();
        let started = flow.start(request(), 1_000).await.expect("start");
        assert!(
            !started
                .user_code
                .as_str()
                .contains(&started.device_code.expose()[..4])
        );
        assert_eq!(started.expires_at, 1_600);
        assert!(!format!("{:?}", started.device_code).contains(started.device_code.expose()));
    }

    #[tokio::test]
    async fn f10_approval_is_once_and_the_device_code_is_collected_once() {
        let flow = flow();
        let started = flow.start(request(), 1_000).await.expect("start");
        assert_eq!(
            flow.poll(&started.device_code, 1_000).await.expect("poll"),
            Poll::Pending
        );
        assert_eq!(
            flow.approve(&started.user_code, &account(), 1_001)
                .await
                .expect("approve"),
            Approval::Approved
        );
        assert_eq!(
            flow.approve(&started.user_code, &account(), 1_002)
                .await
                .expect("approve"),
            Approval::Unknown,
            "the typed code is spent by the first approval"
        );
        let Poll::Approved {
            account: who,
            refresh,
            ..
        } = flow.poll(&started.device_code, 1_006).await.expect("poll")
        else {
            panic!("expected approval");
        };
        assert_eq!(who, account());
        assert_eq!(refresh.chain_id().len(), 36);
        assert_eq!(
            flow.poll(&started.device_code, 1_020).await.expect("poll"),
            Poll::Unknown,
            "the device code is consumed by collection"
        );
    }

    #[tokio::test]
    async fn f10_polling_too_soon_is_a_slow_down_not_a_brute_force_oracle() {
        let flow = flow();
        let started = flow.start(request(), 1_000).await.expect("start");
        assert_eq!(
            flow.poll(&started.device_code, 1_000).await.expect("poll"),
            Poll::Pending
        );
        assert_eq!(
            flow.poll(&started.device_code, 1_004).await.expect("poll"),
            Poll::SlowDown
        );
        assert_eq!(
            flow.poll(&started.device_code, 1_005).await.expect("poll"),
            Poll::Pending
        );
    }

    #[tokio::test]
    async fn f10_an_expired_code_is_refused_by_both_halves() {
        let flow = flow();
        let started = flow.start(request(), 1_000).await.expect("start");
        assert_eq!(
            flow.approve(&started.user_code, &account(), 1_600)
                .await
                .expect("approve"),
            Approval::Expired
        );
        assert_eq!(
            flow.poll(&started.device_code, 1_600).await.expect("poll"),
            Poll::Expired
        );
    }

    #[tokio::test]
    async fn f10_an_unknown_user_code_is_indistinguishable_from_a_wrong_one() {
        let flow = flow();
        let wrong = UserCode::generate().expect("code");
        assert_eq!(
            flow.approve(&wrong, &account(), 1_000)
                .await
                .expect("approve"),
            Approval::Unknown
        );
    }

    #[tokio::test]
    async fn f10_rotation_is_derived_and_a_retry_is_idempotent_for_thirty_seconds() {
        let flow = flow();
        let started = flow.start(request(), 1_000).await.expect("start");
        flow.approve(&started.user_code, &account(), 1_001)
            .await
            .expect("approve");
        let Poll::Approved {
            refresh: first,
            chain,
            ..
        } = flow.poll(&started.device_code, 1_006).await.expect("poll")
        else {
            panic!("expected approval");
        };
        assert_eq!(
            flow.chain_account(chain, 1_010)
                .await
                .expect("chain account"),
            Some(account())
        );

        let Refresh::Rotated(second) = flow.refresh(first.expose(), 1_100).await.expect("refresh")
        else {
            panic!("expected rotation");
        };
        assert_ne!(second, first);

        // A lost response: the client still has the previous token and retries inside the window.
        let retry = flow.refresh(first.expose(), 1_110).await.expect("refresh");
        assert_eq!(retry, Refresh::Idempotent(second.clone()));

        // Past the window the same token is reuse, and the chain dies.
        assert_eq!(
            flow.refresh(first.expose(), 1_131).await.expect("refresh"),
            Refresh::Reuse
        );
        assert_eq!(
            flow.chain_account(chain, 1_010)
                .await
                .expect("chain account"),
            None,
            "a revoked chain names nobody"
        );
        assert_eq!(
            flow.refresh(second.expose(), 1_140).await.expect("refresh"),
            Refresh::Expired,
            "a reused chain is refused from then on"
        );
    }

    #[tokio::test]
    async fn f10_a_refresh_reports_the_chain_time_that_is_left_not_a_fresh_ninety_days() {
        let flow = flow();
        let started = flow.start(request(), 1_000).await.expect("start");
        flow.approve(&started.user_code, &account(), 1_001)
            .await
            .expect("approve");
        let Poll::Approved { refresh, .. } =
            flow.poll(&started.device_code, 1_006).await.expect("poll")
        else {
            panic!("expected approval");
        };
        let first = flow
            .chain_expires_in(refresh.expose(), 1_100)
            .await
            .expect("expiry")
            .expect("a live chain");
        let later = flow
            .chain_expires_in(refresh.expose(), 1_200)
            .await
            .expect("expiry")
            .expect("a live chain");
        assert_eq!(first - later, 100, "the remaining life counts down");
        assert!(first < CHAIN_TTL_SECS, "a refresh does not restart the cap");
        assert_eq!(
            flow.chain_expires_in(refresh.expose(), 1_100 + first)
                .await
                .expect("expiry"),
            None,
            "the chain is gone at its absolute cap"
        );
    }

    #[tokio::test]
    async fn f10_a_chain_ends_at_ninety_days() {
        let flow = flow();
        let started = flow.start(request(), 1_000).await.expect("start");
        flow.approve(&started.user_code, &account(), 1_001)
            .await
            .expect("approve");
        let Poll::Approved { refresh, chain, .. } =
            flow.poll(&started.device_code, 1_006).await.expect("poll")
        else {
            panic!("expected approval");
        };
        assert_eq!(
            flow.refresh(refresh.expose(), 1_006 + CHAIN_TTL_SECS)
                .await
                .expect("refresh"),
            Refresh::Expired
        );
        assert_eq!(
            flow.chain_account(chain, 1_006 + CHAIN_TTL_SECS)
                .await
                .expect("chain account"),
            None,
            "an expired chain is not a live editor session"
        );
    }

    #[tokio::test]
    async fn f10_a_token_from_another_flow_is_not_accepted() {
        let one = flow();
        let other = flow();
        let started = one.start(request(), 1_000).await.expect("start");
        one.approve(&started.user_code, &account(), 1_001)
            .await
            .expect("approve");
        let Poll::Approved { refresh, .. } =
            one.poll(&started.device_code, 1_006).await.expect("poll")
        else {
            panic!("expected approval");
        };
        assert_eq!(
            other
                .refresh(refresh.expose(), 1_100)
                .await
                .expect("refresh"),
            Refresh::Expired,
            "the chain id is not a capability without its MAC"
        );
    }

    #[tokio::test]
    async fn f10_the_approval_page_learns_what_it_is_approving() {
        let flow = flow();
        let started = flow.start(request(), 1_000).await.expect("start");
        let view = flow
            .describe(&started.user_code, 1_010)
            .await
            .expect("describe")
            .expect("waiting");
        assert_eq!(view.name, "studio-pc");
        assert_eq!(view.platform, Platform::Windows);
        assert_eq!(view.requested_at, 1_000);
        assert!(
            flow.describe(&started.user_code, 1_700)
                .await
                .expect("describe")
                .is_none(),
            "an expired request is not described as waiting"
        );
        flow.approve(&started.user_code, &account(), 1_020)
            .await
            .expect("approve");
        assert!(
            flow.describe(&started.user_code, 1_030)
                .await
                .expect("describe")
                .is_none(),
            "an approved request is not offered for a second approval"
        );
    }

    #[tokio::test]
    async fn f10_sign_out_everywhere_ends_only_this_accounts_editors() {
        let flow = flow();
        let started = flow.start(request(), 1_000).await.expect("start");
        flow.approve(&started.user_code, &account(), 1_001)
            .await
            .expect("approve");
        let Poll::Approved { chain, .. } =
            flow.poll(&started.device_code, 1_006).await.expect("poll")
        else {
            panic!("expected approval");
        };
        let rows = flow.chains_for(&account()).await.expect("chains");
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].0, chain);
        assert_eq!(
            flow.chains_for(&Pseudonym::parse("mars").expect("other"))
                .await
                .expect("chains")
                .len(),
            0
        );
        assert_eq!(flow.revoke_all(&account(), 1_100).await.expect("revoke"), 1);
        assert_eq!(flow.revoke_all(&account(), 1_200).await.expect("revoke"), 0);
        assert_eq!(
            flow.chain_account(chain, 1_010)
                .await
                .expect("chain account"),
            None
        );
    }

    #[tokio::test]
    async fn f10_sign_out_everywhere_spends_an_approved_code_that_was_never_collected() {
        let flow = flow();
        let started = flow.start(request(), 1_000).await.expect("start");
        flow.approve(&started.user_code, &account(), 1_001)
            .await
            .expect("approve");
        assert_eq!(flow.revoke_all(&account(), 1_002).await.expect("revoke"), 0);
        assert_eq!(
            flow.poll(&started.device_code, 1_008).await.expect("poll"),
            Poll::Unknown,
            "an approval that was never collected dies with sign-out-everywhere"
        );
    }

    #[tokio::test]
    async fn f10_a_bound_device_names_its_account_without_a_browser_approval() {
        let flow = flow();
        let (refresh, chain) = flow.bind(&account(), 1_000).await.expect("bind");
        assert_eq!(
            flow.account_for_token(refresh.expose(), 1_010)
                .await
                .expect("lookup"),
            Some(account()),
            "a chain started by a launch code authenticates like any other"
        );
        // The same chain a browser approval would have produced, so every other rule still applies to it: it appears in
        // settings, it rotates, and signing out everywhere ends it.
        assert_eq!(flow.chains_for(&account()).await.expect("chains").len(), 1);
        assert!(flow.revoke_chain(chain, 1_010).await.expect("revoke"));
        assert_eq!(
            flow.account_for_token(refresh.expose(), 1_011)
                .await
                .expect("lookup"),
            None
        );
    }

    #[tokio::test]
    async fn f10_a_revoked_device_fails_the_next_call() {
        let flow = flow();
        let started = flow.start(request(), 1_000).await.expect("start");
        flow.approve(&started.user_code, &account(), 1_001)
            .await
            .expect("approve");
        let Poll::Approved { refresh, chain, .. } =
            flow.poll(&started.device_code, 1_006).await.expect("poll")
        else {
            panic!("expected approval");
        };
        assert_eq!(
            flow.account_for_token(refresh.expose(), 1_010)
                .await
                .expect("lookup"),
            Some(account())
        );
        assert!(flow.revoke_chain(chain, 1_010).await.expect("revoke"));
        assert_eq!(
            flow.account_for_token(refresh.expose(), 1_011)
                .await
                .expect("lookup"),
            None,
            "a revoked device fails the very next call"
        );
        assert_eq!(
            flow.chain_account(chain, 1_010)
                .await
                .expect("chain account"),
            None
        );
        assert!(
            flow.chains_for(&account()).await.expect("chains")[0]
                .1
                .revoked
        );
    }

    #[tokio::test]
    async fn f10_an_editor_can_revoke_the_chain_it_holds() {
        let flow = flow();
        let started = flow.start(request(), 1_000).await.expect("start");
        flow.approve(&started.user_code, &account(), 1_001)
            .await
            .expect("approve");
        let Poll::Approved { refresh, chain, .. } =
            flow.poll(&started.device_code, 1_006).await.expect("poll")
        else {
            panic!("expected approval");
        };

        assert!(
            flow.revoke_token(refresh.expose(), 1_010)
                .await
                .expect("revoke token")
        );
        assert_eq!(
            flow.chain_account(chain, 1_010)
                .await
                .expect("chain account"),
            None
        );
        assert!(
            !flow
                .revoke_token(refresh.expose(), 1_011)
                .await
                .expect("second revoke"),
            "a spent token cannot revoke the chain twice"
        );
    }

    #[tokio::test]
    async fn f10_a_refresh_token_names_its_account_without_rotating() {
        let flow = flow();
        let started = flow.start(request(), 1_000).await.expect("start");
        flow.approve(&started.user_code, &account(), 1_001)
            .await
            .expect("approve");
        let Poll::Approved { refresh, chain, .. } =
            flow.poll(&started.device_code, 1_006).await.expect("poll")
        else {
            panic!("expected approval");
        };
        assert_eq!(
            flow.account_for_token(refresh.expose(), 1_010)
                .await
                .expect("lookup"),
            Some(account())
        );
        assert_eq!(
            flow.account_for_token(refresh.expose(), 1_010)
                .await
                .expect("lookup"),
            Some(account())
        );
        assert_eq!(
            flow.refresh(refresh.expose(), 1_012)
                .await
                .expect("refresh"),
            Refresh::Rotated(ChainToken(flow.token_for(chain, 1))),
            "resolution did not spend the rotation"
        );
        assert_eq!(
            flow.account_for_token(refresh.expose(), 1_020)
                .await
                .expect("lookup"),
            Some(account()),
            "the previous token still names the account inside the grace window"
        );
        assert_eq!(
            flow.account_for_token(refresh.expose(), 1_100)
                .await
                .expect("lookup"),
            None,
            "outside the window it is reuse, not identity"
        );
    }

    #[test]
    fn f10_a_device_name_is_bounded_and_printable() {
        assert!(DeviceRequest::parse("studio-pc", "linux").is_ok());
        assert!(DeviceRequest::parse("", "linux").is_err());
        assert!(DeviceRequest::parse(&"x".repeat(65), "linux").is_err());
        assert!(DeviceRequest::parse("bad\nname", "linux").is_err());
        assert!(DeviceRequest::parse("studio", "amiga").is_err());
    }
}

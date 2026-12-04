//! Browser-to-client Play handoff (P4, extended by A4).
//!
//! The browser carries only a single-use, short-lived, origin-bound, account-bound code. The code maps to an
//! game, an account and nothing else. It is not a session, not a join token and not a long-lived credential. A
//! launcher exchanges it over TLS with its own device chain; the exchange compares the chain's account with the code's
//! account and refuses a mismatch by name without burning the code (`ACCOUNTS` §5).
//!
//! A minted ticket carries a `jti`. The consumed row keeps it, which is the fact presence is checked against
//! (`ACCOUNTS` §6): a player is present because a ticket with this `jti` was consumed, not because a client said so.
//!
//! @requirements F-08, F-17

use std::collections::HashMap;
use std::fmt;
use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use secrecy::{ExposeSecret, SecretString};
use uuid::Uuid;

use crate::crypto::{ct_eq, opaque_token, sha256};
use crate::error::{Error, Result};
use crate::http::rate_limit::RateLimiter;
use crate::ids::{GameId, Pseudonym};

/// How long a launch code lives, **measured from the page render that minted it** rather than from the click.
///
/// That distinction is the whole value of this constant. The Play button is an ordinary link carrying a code minted
/// while the page was built, so the clock starts when the page is served and the launcher only sees the code when
/// somebody presses the button - which may be a minute later, or ten, because the player was reading the page, or
/// switched tabs, or came back to it. A sixty-second window turned that ordinary behaviour into "that launch link
/// has expired" and a refresh the player had no reason to expect. Fifteen minutes is still far shorter than a
/// session, and the code is not a credential: it is single-use, account-bound, origin-bound, and refused without
/// being burned when a different device chain presents it.
pub const TICKET_TTL_SECS: i64 = 900;

/// Concurrent unspent codes one account may hold.
///
/// A page render mints a code, so this ceiling is also "how many game pages a player can look at". At three, browsing
/// four games made the Play button disappear from the page that was being read - the ceiling was meant for a loop and
/// it was reached by a person. Twelve is browsing; a script minting in a loop still hits it immediately, which is what
/// the ceiling is for (`R-RATE-KEYED`).
pub const MAX_LIVE_TICKETS: usize = 12;

/// Account-keyed exchange attempts per minute (`R-RATE-KEYED`).
pub const EXCHANGES_PER_MINUTE: u32 = 10;

/// Per-account exchange buckets.
///
/// The router-wide limiter is keyed by client address, so a school NAT is one bucket and a script with a thousand
/// accounts is a thousand requests inside one address's allowance (`R-RATE-KEYED`). This one is keyed by the account
/// the launcher's own chain names, which is the only identity that can tell the two cases apart. It refuses rather
/// than queues: a launcher waiting on a bucket is a player staring at a launcher.
#[derive(Clone, Debug)]
pub struct ExchangeQuota {
    limiter: RateLimiter,
}

impl ExchangeQuota {
    /// Ten a minute, bursting ten, across up to 65,536 accounts between sweeps. A bucket is a token count and a
    /// timestamp, so the ceiling is a few megabytes; the alternative is an unbounded map an abuser fills.
    pub fn new() -> Result<Self> {
        Ok(Self {
            limiter: RateLimiter::new(EXCHANGES_PER_MINUTE, EXCHANGES_PER_MINUTE, 65_536)?,
        })
    }

    /// Consume one exchange. `false` is a refusal the caller answers with 429.
    #[must_use]
    pub fn admit(&self, account: &Pseudonym, now: i64) -> bool {
        self.limiter.check(account.as_str(), now)
    }
}

/// A one-time launch code.
#[derive(Clone)]
pub struct LaunchCode(SecretString);

impl LaunchCode {
    /// Generate a fresh code.
    pub fn generate() -> Result<Self> {
        Ok(Self(SecretString::from(opaque_token()?)))
    }

    /// Parse a code from a link.
    pub fn parse(value: &str) -> Result<Self> {
        if value.len() != 43
            || !value
                .bytes()
                .all(|byte| byte.is_ascii_alphanumeric() || byte == b'-' || byte == b'_')
        {
            return Err(Error::Parse("invalid launch code".to_owned()));
        }
        Ok(Self(SecretString::from(value.to_owned())))
    }

    /// Hash stored server-side.
    #[must_use]
    pub fn hash(&self) -> [u8; 32] {
        sha256(self.0.expose_secret().as_bytes())
    }

    /// Code value for the link.
    #[must_use]
    pub fn expose(&self) -> &str {
        self.0.expose_secret()
    }
}

impl fmt::Debug for LaunchCode {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("LaunchCode(<redacted>)")
    }
}

/// The only allowed launch origin, parsed from configuration.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Origin(String);

impl Origin {
    /// Parse an http or https origin with no path, query, fragment or userinfo.
    pub fn parse(value: &str) -> Result<Self> {
        let url = url::Url::parse(value)
            .map_err(|error| Error::Parse(format!("invalid origin: {error}")))?;
        if !matches!(url.scheme(), "http" | "https") {
            return Err(Error::Parse("origin must use http or https".to_owned()));
        }
        if !url.username().is_empty() || url.password().is_some() {
            return Err(Error::Parse(
                "origin must not contain credentials".to_owned(),
            ));
        }
        if url.query().is_some() || url.fragment().is_some() {
            return Err(Error::Parse("origin must not contain a query".to_owned()));
        }
        if !url.path().is_empty() && url.path() != "/" {
            return Err(Error::Parse("origin must not contain a path".to_owned()));
        }
        Ok(Self(url.origin().ascii_serialization()))
    }

    /// Origin string.
    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

/// A minted launch: the code the page hands over, and the identity behind it.
#[derive(Clone, Debug)]
pub struct LaunchTicket {
    /// The single-use code.
    pub code: LaunchCode,
    /// Game to open.
    pub game: GameId,
    /// The only account that may redeem it.
    pub account: Pseudonym,
    /// Identity of this launch, kept by the consumed row.
    pub jti: Uuid,
    /// An opaque id the page keeps so it can ask what became of the click. It authorises nothing: it cannot
    /// redeem, read an account or name a destination.
    pub attempt: String,
    /// Unix seconds after which the code is refused.
    pub expires_at: i64,
}

impl LaunchTicket {
    /// The deep link a launcher handles: exactly `decay://join?code=<43 characters>` (D10, §3.10).
    ///
    /// Nothing else is put in the link. A URL that carries a game id, an account, a build or a token is a URL
    /// that leaks what it names wherever it is pasted.
    #[must_use]
    pub fn deep_link(&self) -> String {
        format!("decay://join?code={}", self.code.expose())
    }
}

/// How long an attempt is remembered: the code's minute plus ten, so a page polling a second too late reads
/// `expired` rather than `unknown`.
pub const ATTEMPT_TTL_SECS: i64 = TICKET_TTL_SECS + 600;

/// How a launch is going, as far as the origin can tell. This is the answer to the only question a page can
/// honestly ask: not "did the browser hand over a link" — it cannot know — but "did Decay take it".
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum LaunchStatus {
    /// Minted and handed to the page. Nothing has come back yet.
    Created,
    /// The launcher exchanged the code: Decay has it.
    Redeemed,
    /// The launcher is resolving and starting the game.
    Launching,
    /// The launcher saw the game process exist. Evidence, not optimism.
    Started,
    /// A named refusal the launcher reported. Terminal.
    Refused,
    /// The machine has no device chain. Terminal for this attempt; the page offers sign-in.
    NeedsSignIn,
    /// Past its minute with no redemption. Terminal.
    Expired,
    /// Nothing is known: never issued, already gone, or the origin restarted.
    Unknown,
}

impl LaunchStatus {
    /// The wire spelling the page and the launcher both read.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Created => "created",
            Self::Redeemed => "redeemed",
            Self::Launching => "launching",
            Self::Started => "started",
            Self::Refused => "refused",
            Self::NeedsSignIn => "needs-sign-in",
            Self::Expired => "expired",
            Self::Unknown => "unknown",
        }
    }

    /// Parse a reported status. Lowercase only: the vocabulary is closed and one spelling of each word.
    #[must_use]
    pub fn parse(text: &str) -> Option<Self> {
        Some(match text {
            "created" => Self::Created,
            "redeemed" => Self::Redeemed,
            "launching" => Self::Launching,
            "started" => Self::Started,
            "refused" => Self::Refused,
            "needs-sign-in" => Self::NeedsSignIn,
            "expired" => Self::Expired,
            "unknown" => Self::Unknown,
            _ => return None,
        })
    }

    const fn rank(self) -> u8 {
        match self {
            Self::Created => 0,
            Self::Redeemed => 1,
            Self::Launching => 2,
            Self::Started => 3,
            // Every terminal state shares the top rank on purpose: `rank` is what makes a transition forward-only,
            // and an attempt that ended - however it ended - must not be moved by a later report.
            Self::Refused | Self::NeedsSignIn | Self::Expired | Self::Unknown => 100,
        }
    }

    /// Whether a report may move an attempt from `self` to `to`.
    ///
    /// Two rules, and both are about not lying to the person watching the page:
    ///
    /// - **Forward only.** A confused or late reporter cannot walk an attempt back to "still opening" about a
    ///   launch that has already failed.
    /// - **A start is evidence.** `refused` and `needs-sign-in` may end a launch that never produced a running
    ///   process, and may not overwrite one that did: a game that started and then died is a crash, and a crash
    ///   is the game's own report, not a launch refusal that makes the page offer to install Decay again.
    #[must_use]
    pub const fn advances(self, to: Self) -> bool {
        if self.rank() >= 100 {
            return false;
        }
        if matches!(to, Self::Created | Self::Unknown) {
            return false;
        }
        if to.rank() >= 100 {
            return !matches!(self, Self::Started);
        }
        to.rank() > self.rank()
    }
}

#[derive(Debug)]
struct AttemptEntry {
    status: LaunchStatus,
    code_hash: [u8; 32],
    /// What this attempt is for, kept so signing in can *finish* a launch instead of starting it over. Only a
    /// route that already holds a browser session reads it; the attempt id alone still reveals nothing.
    game: GameId,
    /// The one account the launch belongs to. A resume from another account is refused by name.
    account: Pseudonym,
    expires_at: i64,
}

#[derive(Debug, Default)]
struct Attempts {
    by_attempt: HashMap<String, AttemptEntry>,
    /// Code hash → attempt, so the launcher can report by the only thing it holds. The link stays exactly
    /// `decay://join?code=…`: adding an attempt to it would put a second identity in a URL that is pasted
    /// into chats, and the server already knows which attempt a code belongs to.
    by_code: HashMap<[u8; 32], String>,
}

/// Launch progress, per attempt. In memory, and deliberately: it describes one handoff, so the honest lifetime is
/// that handoff's. An origin restart inside that window makes every attempt `unknown`,
/// which is what the page then says — a persisted record would let it claim a launch it can no longer explain.
#[derive(Clone, Debug, Default)]
pub struct AttemptRegistry {
    attempts: Arc<Mutex<Attempts>>,
}

impl AttemptRegistry {
    /// An empty registry.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Record a freshly minted attempt and the code that names it.
    pub fn issue(&self, ticket: &LaunchTicket, now: i64) -> Result<()> {
        let mut state = self.lock()?;
        expire(&mut state, now);
        let code_hash = ticket.code.hash();
        state.by_attempt.insert(
            ticket.attempt.clone(),
            AttemptEntry {
                status: LaunchStatus::Created,
                code_hash,
                game: ticket.game,
                account: ticket.account.clone(),
                expires_at: now.saturating_add(ATTEMPT_TTL_SECS),
            },
        );
        state.by_code.insert(code_hash, ticket.attempt.clone());
        Ok(())
    }

    /// Put a fresh code behind an existing attempt: the sign-in continuation.
    ///
    /// The attempt id is kept, because the page is already polling it and a continuation that minted a new id would
    /// leave that page watching a launch that no longer exists. The status goes back to `created`, which is what a
    /// new handoff is: nothing has been redeemed yet, and anything a previous code achieved stays true because the
    /// new code carries the same account and the same game.
    ///
    /// Returns the hash of the code this replaced. The replaced code is still inside its minute and still stored, so
    /// the caller must revoke it: otherwise the link the resume page stopped showing keeps admitting a launcher that
    /// kept it.
    pub fn reissue(
        &self,
        attempt: &str,
        code_hash: [u8; 32],
        now: i64,
    ) -> Result<Option<[u8; 32]>> {
        let mut state = self.lock()?;
        expire(&mut state, now);
        let Some(previous) = state.by_attempt.get(attempt).map(|entry| entry.code_hash) else {
            return Ok(None);
        };
        state.by_code.remove(&previous);
        if let Some(entry) = state.by_attempt.get_mut(attempt) {
            entry.code_hash = code_hash;
            entry.status = LaunchStatus::Created;
            entry.expires_at = now.saturating_add(ATTEMPT_TTL_SECS);
        }
        state.by_code.insert(code_hash, attempt.to_owned());
        Ok(Some(previous))
    }

    /// What this attempt is for and whose it is, for the one caller that must know both: the sign-in continuation,
    /// which is only reachable with a browser session and so cannot be used to enumerate anything.
    pub fn binding(&self, attempt: &str, now: i64) -> Result<Option<(GameId, Pseudonym)>> {
        let mut state = self.lock()?;
        expire(&mut state, now);
        Ok(state
            .by_attempt
            .get(attempt)
            .map(|entry| (entry.game, entry.account.clone())))
    }

    /// Report progress by attempt id. Returns the status the attempt holds afterwards, which may be further
    /// along than the report.
    pub fn report(&self, attempt: &str, to: LaunchStatus, now: i64) -> Result<LaunchStatus> {
        let mut state = self.lock()?;
        expire(&mut state, now);
        Ok(advance(&mut state, attempt, to))
    }

    /// Report progress by the code the launcher holds.
    pub fn report_by_code(
        &self,
        code: &LaunchCode,
        to: LaunchStatus,
        now: i64,
    ) -> Result<LaunchStatus> {
        let mut state = self.lock()?;
        expire(&mut state, now);
        let Some(attempt) = state.by_code.get(&code.hash()).cloned() else {
            return Ok(LaunchStatus::Unknown);
        };
        Ok(advance(&mut state, &attempt, to))
    }

    /// What the page is told. An expired or unknown attempt is `Unknown` rather than an error, because "nothing
    /// is known" is the useful answer and a 404 is not.
    pub fn read(&self, attempt: &str, now: i64) -> Result<LaunchStatus> {
        let mut state = self.lock()?;
        expire(&mut state, now);
        Ok(state
            .by_attempt
            .get(attempt)
            .map_or(LaunchStatus::Unknown, |entry| entry.status))
    }

    fn lock(&self) -> Result<std::sync::MutexGuard<'_, Attempts>> {
        self.attempts
            .lock()
            .map_err(|_| Error::Crypto("launch attempt registry lock poisoned".to_owned()))
    }
}

fn advance(state: &mut Attempts, attempt: &str, to: LaunchStatus) -> LaunchStatus {
    let Some(entry) = state.by_attempt.get_mut(attempt) else {
        return LaunchStatus::Unknown;
    };
    if entry.status.advances(to) {
        entry.status = to;
    }
    entry.status
}

fn expire(state: &mut Attempts, now: i64) {
    let dead: Vec<String> = state
        .by_attempt
        .iter()
        .filter(|(_, entry)| now >= entry.expires_at)
        .map(|(attempt, _)| attempt.clone())
        .collect();
    for attempt in dead {
        if let Some(entry) = state.by_attempt.remove(&attempt) {
            state.by_code.remove(&entry.code_hash);
        }
    }
}

/// Whether this account may start another launch: refused at [`MAX_LIVE_TICKETS`] unspent, unexpired codes.
///
/// The ceiling is on a loop, not a locked invariant. Two mints racing can each read two live codes and store a
/// third and a fourth. An extra code is not a capability — they belong to one account, work once each and die with
/// their window — so the race is documented rather than paid for with a transaction every normal mint would carry.
/// What the quota does reach is the script that mints in a loop, which is the abuse.
pub async fn admit_new_launch(
    store: &dyn LaunchCodeStore,
    account: &Pseudonym,
    now: i64,
) -> Result<bool> {
    Ok(store.live_for(account, now).await? < MAX_LIVE_TICKETS)
}

/// Mint a ticket and store its hash. The code itself is never stored.
pub async fn mint(
    store: &dyn LaunchCodeStore,
    game: GameId,
    account: Pseudonym,
    origin: &Origin,
    now: i64,
) -> Result<LaunchTicket> {
    let ticket = LaunchTicket {
        code: LaunchCode::generate()?,
        game,
        account,
        jti: Uuid::new_v4(),
        attempt: opaque_token()?,
        expires_at: now.saturating_add(TICKET_TTL_SECS),
    };
    store.issue(&ticket, origin).await?;
    Ok(ticket)
}

/// A consumed launch code. It carries a game, an account, a `jti` and no credential.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct LaunchIntent {
    /// Game to open.
    pub game: GameId,
    /// The account the code was minted for.
    pub account: Pseudonym,
    /// Identity of this launch, recorded by the exchange.
    pub jti: Uuid,
}

/// The answer to a consume attempt. `Mismatch` and `Expired` do not burn a code that is still valid for its owner.
///
/// **`Consumed` is idempotent for its own account.** A launcher that redeemed a code and then lost the response —
/// a dropped connection, a proxy timeout, a laptop that slept at the wrong moment — retries with the same code and
/// the same chain. Answering `Unknown` there strands a player whose launch already succeeded, which is the one
/// failure the status protocol exists to prevent. A *different* account or origin still gets `Mismatch`, so the
/// relaxation adds no capability: proving you hold the code and the chain already proved everything.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum Consume {
    /// Spent by its rightful account from the right origin.
    Consumed(LaunchIntent),
    /// Wrong origin or wrong account. The code is untouched.
    Mismatch,
    /// Past its minute. The row is done.
    Expired,
    /// Never issued, or already consumed.
    Unknown,
}

/// The answer when the code itself is the capability, which is how a launcher binds a PC by being asked to play.
///
/// Same rules as [`Consume`] minus the account comparison, because there is no account to compare: the caller proves
/// itself with a code that was minted in a signed-in browser session, is bound to one origin, and lives its window.
/// Holding it *is* the approval - a person who pressed Play on their own game page should not be handed a device code
/// to approve a second time.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum Take {
    /// Spent, or retried: the intent, for the code's own minute.
    Taken(LaunchIntent),
    /// Another origin minted it. The code is untouched.
    Mismatch,
    /// Past its minute. The row is done.
    Expired,
    /// Never issued, or already consumed and its minute is over.
    Unknown,
}

/// Single-use code storage.
#[async_trait]
pub trait LaunchCodeStore: Send + Sync + fmt::Debug {
    /// Store a ticket's hash until its expiry.
    async fn issue(&self, ticket: &LaunchTicket, origin: &Origin) -> Result<()>;

    /// How many codes this account holds that are unspent and inside their minute. Read from the store rather than
    /// kept in the process, because a code outlives a restart and a deployment keeps them in Postgres.
    async fn live_for(&self, account: &Pseudonym, now: i64) -> Result<usize>;

    /// Drop a replaced code. A resumed launch shows a new link, and the one it replaced must stop admitting the
    /// launcher that kept it.
    async fn revoke(&self, code_hash: &[u8; 32]) -> Result<()>;

    /// Consume a code for one origin and one account. The first call spends it, and every later call by the same
    /// account and origin gets the same intent back (a retry), which is what makes the exchange safe to repeat. A
    /// mismatched origin or account does not burn it.
    async fn consume(
        &self,
        code: &LaunchCode,
        origin: &Origin,
        account: &Pseudonym,
        now: i64,
    ) -> Result<Consume>;

    /// Spend a code for whoever holds it, which is what binding a device to a launch needs. Repeatable inside the
    /// code's minute for the same reason [`Self::consume`] is: a launcher whose response was lost retries, and the
    /// code it holds is the only thing it can prove.
    async fn take(&self, code: &LaunchCode, origin: &Origin, now: i64) -> Result<Take>;
}

#[derive(Clone, Debug)]
struct Pending {
    game: GameId,
    account: Pseudonym,
    jti: Uuid,
    origin: Origin,
    expires_at: i64,
    consumed: bool,
}

/// In-memory store for tests and the local foundation. A real deployment uses Postgres, so a restart between mint and
/// exchange does not lose the code (`ACCOUNTS` §5).
#[derive(Clone, Debug, Default)]
pub struct MemoryLaunchCodeStore {
    codes: Arc<Mutex<HashMap<[u8; 32], Pending>>>,
}

impl MemoryLaunchCodeStore {
    /// Empty store.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }
}

#[async_trait]
impl LaunchCodeStore for MemoryLaunchCodeStore {
    async fn live_for(&self, account: &Pseudonym, now: i64) -> Result<usize> {
        let codes = self
            .codes
            .lock()
            .map_err(|_| Error::Crypto("launch code store lock poisoned".to_owned()))?;
        Ok(codes
            .values()
            .filter(|pending| {
                !pending.consumed && now < pending.expires_at && &pending.account == account
            })
            .count())
    }

    async fn revoke(&self, code_hash: &[u8; 32]) -> Result<()> {
        let mut codes = self
            .codes
            .lock()
            .map_err(|_| Error::Crypto("launch code store lock poisoned".to_owned()))?;
        codes.remove(code_hash);
        Ok(())
    }

    async fn issue(&self, ticket: &LaunchTicket, origin: &Origin) -> Result<()> {
        let mut codes = self
            .codes
            .lock()
            .map_err(|_| Error::Crypto("launch code store lock poisoned".to_owned()))?;
        codes.insert(
            ticket.code.hash(),
            Pending {
                game: ticket.game,
                account: ticket.account.clone(),
                jti: ticket.jti,
                origin: origin.clone(),
                expires_at: ticket.expires_at,
                consumed: false,
            },
        );
        Ok(())
    }

    async fn consume(
        &self,
        code: &LaunchCode,
        origin: &Origin,
        account: &Pseudonym,
        now: i64,
    ) -> Result<Consume> {
        let mut codes = self
            .codes
            .lock()
            .map_err(|_| Error::Crypto("launch code store lock poisoned".to_owned()))?;
        let hash = code.hash();
        // One snapshot, copied out, so the borrow from `get` is over before anything mutates the map.
        let Some((consumed, expires_at, game, owner, jti, stored_origin)) =
            codes.get(&hash).map(|p| {
                (
                    p.consumed,
                    p.expires_at,
                    p.game,
                    p.account.clone(),
                    p.jti,
                    p.origin.clone(),
                )
            })
        else {
            return Ok(Consume::Unknown);
        };
        if now >= expires_at {
            // The minute is absolute. A spent row stays because presence checks the `jti` it recorded; an
            // unspent one has nothing left to protect.
            if !consumed {
                codes.remove(&hash);
            }
            return Ok(Consume::Expired);
        }
        // Checked before the consumed flag: a code spent by somebody else must read as `mismatch` rather than as
        // `unknown`, and a code retried by its owner must not read as either.
        if stored_origin != *origin || &owner != account {
            return Ok(Consume::Mismatch);
        }
        let intent = LaunchIntent {
            game,
            account: owner,
            jti,
        };
        if !consumed && let Some(entry) = codes.get_mut(&hash) {
            entry.consumed = true;
        }
        Ok(Consume::Consumed(intent))
    }

    async fn take(&self, code: &LaunchCode, origin: &Origin, now: i64) -> Result<Take> {
        let mut codes = self
            .codes
            .lock()
            .map_err(|_| Error::Crypto("launch code store lock poisoned".to_owned()))?;
        let hash = code.hash();
        let Some((consumed, expires_at, game, owner, jti, stored_origin)) =
            codes.get(&hash).map(|p| {
                (
                    p.consumed,
                    p.expires_at,
                    p.game,
                    p.account.clone(),
                    p.jti,
                    p.origin.clone(),
                )
            })
        else {
            return Ok(Take::Unknown);
        };
        if stored_origin != *origin {
            return Ok(Take::Mismatch);
        }
        if now >= expires_at {
            if !consumed {
                codes.remove(&hash);
            }
            return Ok(Take::Expired);
        }
        let intent = LaunchIntent {
            game,
            account: owner,
            jti,
        };
        if !consumed && let Some(entry) = codes.get_mut(&hash) {
            entry.consumed = true;
        }
        Ok(Take::Taken(intent))
    }
}

/// Constant-time check used by stores when comparing stored hashes.
#[must_use]
pub fn hash_matches(stored: &[u8; 32], code: &LaunchCode) -> bool {
    ct_eq(stored, &code.hash())
}

pub use crate::play_pg::PgLaunchCodeStore;

#[cfg(test)]
mod tests {
    use super::*;

    fn origin() -> Origin {
        Origin::parse("https://decay.example").expect("origin")
    }

    fn account() -> Pseudonym {
        Pseudonym::parse("moon").expect("account")
    }

    #[tokio::test]
    async fn f08_launch_code_is_single_use_origin_bound_and_account_bound() {
        let store = MemoryLaunchCodeStore::new();
        let other = Origin::parse("https://evil.example").expect("origin");
        let game = GameId::new(Uuid::new_v4());
        let ticket = mint(&store, game, account(), &origin(), 1_000)
            .await
            .expect("mint");

        assert_eq!(
            store
                .consume(&ticket.code, &other, &account(), 1_010)
                .await
                .expect("consume"),
            Consume::Mismatch,
            "a foreign origin does not burn the code"
        );
        let stranger = Pseudonym::parse("mars").expect("account");
        assert_eq!(
            store
                .consume(&ticket.code, &origin(), &stranger, 1_010)
                .await
                .expect("consume"),
            Consume::Mismatch,
            "another account does not burn it either"
        );
        let intent = store
            .consume(&ticket.code, &origin(), &account(), 1_010)
            .await
            .expect("consume");
        let Consume::Consumed(intent) = intent else {
            panic!("the rightful account consumes it");
        };
        assert_eq!(intent.game, game);
        assert_eq!(intent.account, account());
        assert_eq!(intent.jti, ticket.jti);
        // **Idempotent for its own account** (§17's open decision, settled this way in G5). A launcher that lost
        // the response retries with the same code and the same chain, and it must be told the launch it already
        // made rather than `unknown`. The test above proves the code is still nobody else's: same origin, same
        // account, same `jti`, no second launch.
        assert_eq!(
            store
                .consume(&ticket.code, &origin(), &account(), 1_011)
                .await
                .expect("consume"),
            Consume::Consumed(LaunchIntent {
                game,
                account: account(),
                jti: ticket.jti,
            }),
            "a retry by the rightful account gets the same intent, not a second launch and not a refusal"
        );
    }

    #[tokio::test]
    async fn f08_a_code_alone_binds_the_device_that_holds_it() {
        let store = MemoryLaunchCodeStore::new();
        let other = Origin::parse("https://evil.example").expect("origin");
        let game = GameId::new(Uuid::new_v4());
        let ticket = mint(&store, game, account(), &origin(), 1_000)
            .await
            .expect("mint");
        let intent = LaunchIntent {
            game,
            account: account(),
            jti: ticket.jti,
        };

        // The origin is still compared, and that is the whole of what a stolen link loses: a code minted for
        // `decay.example` binds nothing on another site's launcher.
        assert_eq!(
            store.take(&ticket.code, &other, 1_001).await.expect("take"),
            Take::Mismatch,
            "a foreign origin cannot bind, and the code is not burned by the attempt"
        );
        assert_eq!(
            store
                .take(&ticket.code, &origin(), 1_001)
                .await
                .expect("take"),
            Take::Taken(intent.clone()),
            "holding the code is the approval"
        );
        // Retried inside the code's window, which is the window a lost response needs. The caller cannot be told its
        // launch never happened when it did.
        assert_eq!(
            store
                .take(&ticket.code, &origin(), 1_030)
                .await
                .expect("take"),
            Take::Taken(intent),
            "a retry inside the window gets the same intent"
        );
        assert_eq!(
            store
                .take(&ticket.code, &origin(), 1_000 + TICKET_TTL_SECS)
                .await
                .expect("take"),
            Take::Expired,
            "past the window the code is over"
        );
    }

    #[tokio::test]
    async fn f08_a_retry_does_not_hand_the_code_to_another_account() {
        let store = MemoryLaunchCodeStore::new();
        let game = GameId::new(Uuid::new_v4());
        let ticket = mint(&store, game, account(), &origin(), 1_000)
            .await
            .expect("mint");
        assert!(matches!(
            store
                .consume(&ticket.code, &origin(), &account(), 1_001)
                .await
                .expect("consume"),
            Consume::Consumed(_)
        ));
        let stranger = Pseudonym::parse("mars").expect("account");
        assert_eq!(
            store
                .consume(&ticket.code, &origin(), &stranger, 1_002)
                .await
                .expect("consume"),
            Consume::Mismatch,
            "a spent code is a mismatch for anyone else, never a retry"
        );
    }

    #[tokio::test]
    async fn g05_a_resume_keeps_the_attempt_and_puts_a_fresh_code_behind_it() {
        let registry = AttemptRegistry::new();
        let store = MemoryLaunchCodeStore::new();
        let game = GameId::new(Uuid::new_v4());
        let ticket = mint(&store, game, account(), &origin(), 1_000)
            .await
            .expect("mint");
        registry.issue(&ticket, 1_000).expect("issue");

        // The machine had no chain, so the attempt reached `needs-sign-in` and the page offered the continuation.
        assert_eq!(
            registry
                .report(&ticket.attempt, LaunchStatus::NeedsSignIn, 1_010)
                .expect("report"),
            LaunchStatus::NeedsSignIn
        );
        assert_eq!(
            registry.binding(&ticket.attempt, 1_010).expect("binding"),
            Some((game, account())),
            "the attempt remembers what it was for and whose it was, which is what a resume needs"
        );

        let resumed = mint(&store, game, account(), &origin(), 1_020)
            .await
            .expect("mint");
        assert_eq!(
            registry
                .reissue(&ticket.attempt, resumed.code.hash(), 1_020)
                .expect("reissue"),
            Some(ticket.code.hash()),
            "the same attempt id takes the new code, and the route is handed the hash it replaced"
        );
        // The link the page no longer shows is still inside its window. Revoking it is what makes the resume a
        // replacement rather than a second working credential.
        store.revoke(&ticket.code.hash()).await.expect("revoke");
        assert_eq!(
            store
                .take(&ticket.code, &origin(), 1_021)
                .await
                .expect("take"),
            Take::Unknown,
            "a revoked code is gone, not merely hidden"
        );
        assert_eq!(
            registry.read(&ticket.attempt, 1_020).expect("read"),
            LaunchStatus::Created,
            "a fresh handoff is `created` again: nothing has been redeemed yet"
        );
        // The page keeps polling the id it always had, and the launcher that spends the new code reports against
        // the same attempt — which is the whole point of not minting a second id.
        assert_eq!(
            registry
                .report(&ticket.attempt, LaunchStatus::Redeemed, 1_021)
                .expect("report"),
            LaunchStatus::Redeemed
        );
        assert_eq!(
            registry
                .report_by_code(&resumed.code, LaunchStatus::Launching, 1_022)
                .expect("report"),
            LaunchStatus::Launching,
            "the launcher's code maps to the attempt the page is watching"
        );
        assert!(
            registry
                .reissue(
                    &ticket.attempt,
                    resumed.code.hash(),
                    1_020 + ATTEMPT_TTL_SECS
                )
                .expect("reissue")
                .is_none(),
            "an attempt past its window cannot be resumed"
        );
        assert_eq!(
            registry.binding(&ticket.attempt, 1_200).expect("binding"),
            None
        );
    }

    #[tokio::test]
    async fn f17_an_account_holds_the_live_ticket_ceiling_and_spent_or_dead_ones_do_not_count() {
        let store = MemoryLaunchCodeStore::new();
        let game = GameId::new(Uuid::new_v4());
        let mut tickets = Vec::new();
        for _ in 0..MAX_LIVE_TICKETS {
            assert!(
                admit_new_launch(&store, &account(), 1_000)
                    .await
                    .expect("admit"),
                "each one up to the ceiling is admitted"
            );
            tickets.push(
                mint(&store, game, account(), &origin(), 1_000)
                    .await
                    .expect("mint"),
            );
        }
        assert!(
            !admit_new_launch(&store, &account(), 1_000)
                .await
                .expect("admit"),
            "the ticket past the ceiling is the quota"
        );
        assert!(
            admit_new_launch(&store, &Pseudonym::parse("mars").expect("account"), 1_000)
                .await
                .expect("admit"),
            "the cap is the account's, so a second account is untouched"
        );
        // A redeemed code is no longer a promise, so it stops counting the moment it is spent.
        assert!(matches!(
            store
                .consume(&tickets[0].code, &origin(), &account(), 1_001)
                .await
                .expect("consume"),
            Consume::Consumed(_)
        ));
        assert!(
            admit_new_launch(&store, &account(), 1_002)
                .await
                .expect("admit"),
            "a spent ticket frees its slot"
        );
        assert!(
            admit_new_launch(&store, &account(), 1_000 + TICKET_TTL_SECS)
                .await
                .expect("admit"),
            "the lifetime is the whole lifetime: at the expiry second every bucket is empty"
        );
    }

    #[test]
    fn f17_exchange_quota_is_keyed_by_account_not_by_address() {
        let quota = ExchangeQuota::new().expect("quota");
        for _ in 0..EXCHANGES_PER_MINUTE {
            assert!(quota.admit(&account(), 1_000));
        }
        assert!(
            !quota.admit(&account(), 1_000),
            "the eleventh exchange in the minute is refused"
        );
        assert!(
            quota.admit(&Pseudonym::parse("mars").expect("account"), 1_000),
            "a hundred players behind one school NAT are a hundred buckets, not one"
        );
        assert!(
            quota.admit(&account(), 1_010),
            "ten a minute is one token every six seconds"
        );
    }

    #[tokio::test]
    async fn f08_a_ticket_lives_its_window_and_carries_a_fresh_jti() {
        let store = MemoryLaunchCodeStore::new();
        let game = GameId::new(Uuid::nil());
        let one = mint(&store, game, account(), &origin(), 1_000)
            .await
            .expect("mint");
        let two = mint(&store, game, account(), &origin(), 1_000)
            .await
            .expect("mint");
        assert_eq!(one.expires_at, 1_000 + TICKET_TTL_SECS);
        assert_ne!(one.jti, two.jti);
        assert_ne!(one.code.expose(), two.code.expose());
        assert_eq!(
            store
                .consume(&one.code, &origin(), &account(), 1_000 + TICKET_TTL_SECS)
                .await
                .expect("consume"),
            Consume::Expired,
            "the expiry second is already too late"
        );
        assert_eq!(
            store
                .consume(&two.code, &origin(), &account(), 1_059)
                .await
                .expect("consume")
                .clone(),
            Consume::Consumed(LaunchIntent {
                game,
                account: account(),
                jti: two.jti,
            })
        );
    }

    #[tokio::test]
    async fn f08_the_deep_link_names_the_action_and_the_code_only() {
        let store = MemoryLaunchCodeStore::new();
        let ticket = mint(
            &store,
            GameId::new(Uuid::nil()),
            account(),
            &origin(),
            1_000,
        )
        .await
        .expect("mint");
        let link = ticket.deep_link();
        assert_eq!(link, format!("decay://join?code={}", ticket.code.expose()));
        assert_eq!(link.matches('=').count(), 1);
        assert!(!link.contains('&'), "no second parameter rides along");
        assert!(!link.contains(&ticket.jti.to_string()));
        assert!(!link.contains(account().as_str()));
    }

    #[tokio::test]
    async fn f08_launch_intent_never_carries_a_session() {
        let store = MemoryLaunchCodeStore::new();
        let ticket = mint(
            &store,
            GameId::new(Uuid::nil()),
            account(),
            &origin(),
            1_000,
        )
        .await
        .expect("mint");
        let Consume::Consumed(intent) = store
            .consume(&ticket.code, &origin(), &account(), 1_001)
            .await
            .expect("consume")
        else {
            panic!("consumed");
        };
        let debug = format!("{intent:?}");
        assert!(debug.contains("LaunchIntent"));
        assert!(!debug.to_ascii_lowercase().contains("session"));
        assert!(!debug.to_ascii_lowercase().contains("token"));
        assert!(!format!("{:?}", ticket.code).contains(ticket.code.expose()));
        assert!(!format!("{ticket:?}").contains(ticket.code.expose()));
    }

    #[tokio::test]
    async fn g5_an_attempt_advances_and_never_goes_backwards() {
        let registry = AttemptRegistry::new();
        let store = MemoryLaunchCodeStore::new();
        let ticket = mint(
            &store,
            GameId::new(Uuid::nil()),
            account(),
            &origin(),
            1_000,
        )
        .await
        .expect("mint");
        registry.issue(&ticket, 1_000).expect("issue");
        assert_eq!(
            registry.read(&ticket.attempt, 1_000).expect("read"),
            LaunchStatus::Created
        );
        // The exchange knows only the code, and the registry still finds the attempt: the link carries one
        // parameter and always will.
        assert_eq!(
            registry
                .report_by_code(&ticket.code, LaunchStatus::Redeemed, 1_001)
                .expect("report"),
            LaunchStatus::Redeemed
        );
        assert_eq!(
            registry
                .report(&ticket.attempt, LaunchStatus::Started, 1_002)
                .expect("report"),
            LaunchStatus::Started
        );
        assert_eq!(
            registry
                .report(&ticket.attempt, LaunchStatus::Launching, 1_003)
                .expect("report"),
            LaunchStatus::Started,
            "a status never walks backwards, so a late report cannot un-start a launch"
        );
        assert_eq!(
            registry
                .report(&ticket.attempt, LaunchStatus::Refused, 1_004)
                .expect("report"),
            LaunchStatus::Started,
            "the game was seen running; a later refusal does not erase that"
        );
    }

    #[tokio::test]
    async fn g5_an_attempt_expires_to_unknown_and_an_unknown_id_is_unknown() {
        let registry = AttemptRegistry::new();
        let ticket = mint(
            &MemoryLaunchCodeStore::new(),
            GameId::new(Uuid::nil()),
            account(),
            &origin(),
            1_000,
        )
        .await
        .expect("mint");
        registry.issue(&ticket, 1_000).expect("issue");
        assert_eq!(
            registry
                .read(&ticket.attempt, 1_000 + ATTEMPT_TTL_SECS - 1)
                .expect("read"),
            LaunchStatus::Created
        );
        assert_eq!(
            registry
                .read(&ticket.attempt, 1_000 + ATTEMPT_TTL_SECS)
                .expect("read"),
            LaunchStatus::Unknown,
            "past its life it is unknown, not created"
        );
        assert_eq!(
            registry.read("never-issued-at-all", 1_001).expect("read"),
            LaunchStatus::Unknown
        );
        // An expired attempt's code no longer maps to it either, so a launcher reporting late is told
        // `unknown` rather than resurrecting the panel.
        assert_eq!(
            registry
                .report_by_code(
                    &ticket.code,
                    LaunchStatus::Started,
                    1_000 + ATTEMPT_TTL_SECS
                )
                .expect("report"),
            LaunchStatus::Unknown
        );
    }

    #[test]
    fn g5_the_status_vocabulary_is_closed() {
        for status in [
            LaunchStatus::Created,
            LaunchStatus::Redeemed,
            LaunchStatus::Launching,
            LaunchStatus::Started,
            LaunchStatus::Refused,
            LaunchStatus::NeedsSignIn,
            LaunchStatus::Expired,
            LaunchStatus::Unknown,
        ] {
            assert_eq!(LaunchStatus::parse(status.as_str()), Some(status));
        }
        assert!(LaunchStatus::parse("sideways").is_none());
        assert!(
            LaunchStatus::parse("Started").is_none(),
            "the wire is lowercase"
        );
        assert!(!LaunchStatus::Unknown.advances(LaunchStatus::Started));
        assert!(!LaunchStatus::Created.advances(LaunchStatus::Created));
    }

    #[test]
    fn origins_are_strict() {
        assert!(Origin::parse("https://decay.example").is_ok());
        assert!(Origin::parse("https://decay.example/path").is_err());
        assert!(Origin::parse("javascript:alert(1)").is_err());
        assert!(Origin::parse("https://user:pass@decay.example").is_err());
    }
}

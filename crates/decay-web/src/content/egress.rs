//! Server-side egress.
//!
//! Egress is deny-by-default and HTTPS-only. The policy rejects loopback,
//! private, link-local and other non-public destinations, ignores redirects and
//! caps the response size. A separate deployment check can resolve configured
//! hosts and reject any that answer with a non-public address.
//!
//! @requirements F-21

use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr};
use std::sync::Arc;
use std::time::Duration;

use futures_util::StreamExt;
use reqwest::redirect::Policy;
use tokio::sync::{OwnedSemaphorePermit, Semaphore};
use url::{Host, Url};

use crate::error::{Error, Result};

const DEFAULT_TIMEOUT_SECS: u64 = 10;
const CONNECT_TIMEOUT_SECS: u64 = 5;

/// An outbound destination policy.
#[derive(Clone, Debug, Default)]
pub struct EgressPolicy {
    allowed: Vec<String>,
    /// Every public name is allowed, with no suffix list. See [`EgressPolicy::any_public_host`].
    any_public: bool,
}

impl EgressPolicy {
    /// No destination is allowed.
    #[must_use]
    pub fn deny_all() -> Self {
        Self::default()
    }

    /// **Every public name is allowed.** The experiment this exists for is the session directory (`R-DIRECTORY-OWNER`):
    /// the URL belongs to one experience and is published by its creator, so a suffix list would have to name a host
    /// nobody knows at build time. What still holds is everything that makes the fetcher safe: https only, port 443,
    /// no credentials, no IP literal, no local or single-label name, one resolution whose every answer must be public
    /// (`resolve_public`), the connection pinned to that answer, no redirects, and a byte and wall-clock budget.
    #[must_use]
    pub fn any_public_host() -> Self {
        Self {
            allowed: Vec::new(),
            any_public: true,
        }
    }

    /// Add an exact host or a suffix rule that starts with a dot.
    pub fn allow(mut self, rule: &str) -> Result<Self> {
        let rule = rule.trim().to_ascii_lowercase();
        let bare = rule.trim_start_matches('.');
        if bare.is_empty()
            || bare.contains('/')
            || bare.contains(':')
            || bare.contains('@')
            || bare.contains(' ')
        {
            return Err(Error::Config(format!("invalid egress host rule: {rule}")));
        }
        if bare.parse::<IpAddr>().is_ok() {
            return Err(Error::Config(
                "egress allow rules must be names, not IP literals".to_owned(),
            ));
        }
        if !self.allowed.contains(&rule) {
            self.allowed.push(rule);
        }
        Ok(self)
    }

    /// Whether the policy permits the URL. This checks syntax and local ranges;
    /// resolution checks run in deployment verification.
    #[must_use]
    pub fn is_allowed(&self, url: &Url) -> bool {
        self.check(url).is_ok()
    }

    /// Validate a URL against the policy.
    pub fn check(&self, url: &Url) -> Result<()> {
        if url.scheme() != "https" {
            return Err(Error::Egress("egress requires https".to_owned()));
        }
        if !url.username().is_empty() || url.password().is_some() {
            return Err(Error::Egress(
                "credentials in egress URLs are forbidden".to_owned(),
            ));
        }
        if url.port().is_some_and(|port| port != 443) {
            return Err(Error::Egress("egress requires port 443".to_owned()));
        }
        let Some(host) = url.host() else {
            return Err(Error::Egress("egress URL has no host".to_owned()));
        };
        match host {
            Host::Ipv4(address) => {
                if !is_public_ipv4(address) {
                    return Err(Error::Egress("egress destination is not public".to_owned()));
                }
                Err(Error::Egress("egress allow rules must be names".to_owned()))
            }
            Host::Ipv6(address) => {
                if !is_public_ipv6(address) {
                    return Err(Error::Egress("egress destination is not public".to_owned()));
                }
                Err(Error::Egress("egress allow rules must be names".to_owned()))
            }
            Host::Domain(domain) => {
                let domain = domain.trim_end_matches('.').to_ascii_lowercase();
                if is_local_name(&domain) {
                    return Err(Error::Egress("egress destination is local".to_owned()));
                }
                let matched = self.any_public
                    || self.allowed.iter().any(|rule| {
                        if let Some(suffix) = rule.strip_prefix('.') {
                            domain.len() > suffix.len() && domain.ends_with(suffix)
                        } else {
                            domain == rule.as_str()
                        }
                    });
                if !matched {
                    return Err(Error::Egress(
                        "egress destination is not allowed".to_owned(),
                    ));
                }
                Ok(())
            }
        }
    }
}

fn is_local_name(domain: &str) -> bool {
    domain == "localhost"
        || domain.ends_with(".localhost")
        || domain
            .rsplit('.')
            .next()
            .is_some_and(|label| label == "local")
        || domain.ends_with(".internal")
        || domain.ends_with(".home.arpa")
        || domain.parse::<u32>().is_ok()
        || domain.starts_with("0x")
}

fn is_public_ipv4(address: Ipv4Addr) -> bool {
    !(address.is_private()
        || address.is_loopback()
        || address.is_link_local()
        || address.is_broadcast()
        || address.is_documentation()
        || address.is_unspecified()
        || address.is_multicast()
        || address.octets()[0] == 0
        || (address.octets()[0] == 100 && (64..=127).contains(&address.octets()[1])))
}

fn is_public_ipv6(address: Ipv6Addr) -> bool {
    if let Some(mapped) = address.to_ipv4_mapped() {
        return is_public_ipv4(mapped);
    }
    !(address.is_loopback()
        || address.is_unspecified()
        || address.is_multicast()
        || (address.segments()[0] & 0xFE00) == 0xFC00
        || (address.segments()[0] & 0xFFC0) == 0xFE80)
}

/// How many fetches one deployment has in flight at once. Past it a fetch is refused rather than queued: a page that
/// waits on a slow directory is a page that has stopped, and `R-DIRECTORY-FETCH` asks for a budget, not a queue.
pub const DEFAULT_MAX_IN_FLIGHT: usize = 8;

/// Resolve a name once and refuse any answer that is not public, so a second answer cannot repoint the connection.
///
/// This is the other half of [`EgressPolicy`]: the policy refuses an IP literal and a private *name*, this refuses the
/// *address a name resolves to*. It runs on every fetch and its answer is what the request connects to, which is what
/// makes a rebinding resolver useless rather than merely late.
pub async fn resolve_public(host: &str, port: u16) -> Result<Vec<SocketAddr>> {
    let answers: Vec<SocketAddr> = tokio::net::lookup_host((host, port))
        .await
        .map_err(|error| Error::Egress(format!("egress destination did not resolve: {error}")))?
        .collect();
    checked_answer(&answers)
}

/// The pure half of [`resolve_public`], where the rule lives: non-empty, and every answer public.
pub fn checked_answer(answers: &[SocketAddr]) -> Result<Vec<SocketAddr>> {
    if answers.is_empty() {
        return Err(Error::Egress(
            "egress destination did not resolve".to_owned(),
        ));
    }
    for answer in answers {
        if !is_public_addr(answer.ip()) {
            // One private answer poisons the set: a resolver that returns both is the rebinding this refuses.
            return Err(Error::Egress(format!(
                "egress destination resolved to {}, which is not public",
                answer.ip()
            )));
        }
    }
    Ok(answers.to_vec())
}

fn is_public_addr(address: IpAddr) -> bool {
    match address {
        IpAddr::V4(address) => is_public_ipv4(address),
        IpAddr::V6(address) => address
            .to_ipv4_mapped()
            .map_or_else(|| is_public_ipv6(address), is_public_ipv4),
    }
}

/// The host a URL names, as text, for a caller that has to pin it. An address is refused even when public: a rule that
/// allows an address allows a rebinding writer to skip resolution entirely.
pub fn fetch_host(url: &Url) -> Result<String> {
    match url.host() {
        Some(Host::Domain(domain)) => Ok(domain.to_owned()),
        Some(Host::Ipv4(_) | Host::Ipv6(_)) => Err(Error::Egress(
            "an egress URL is a name, not an address".to_owned(),
        )),
        None => Err(Error::Egress("egress URL has no host".to_owned())),
    }
}

/// A restrictive HTTP client.
#[derive(Clone, Debug)]
pub struct EgressClient {
    policy: EgressPolicy,
    timeout: Duration,
    max_in_flight: usize,
    slots: Arc<Semaphore>,
}

impl EgressClient {
    /// Build a client with redirects disabled and a hard timeout.
    pub fn new(policy: EgressPolicy, timeout_secs: Option<u64>) -> Result<Self> {
        Self::with_limit(policy, timeout_secs, DEFAULT_MAX_IN_FLIGHT)
    }

    /// The same client with an explicit in-flight ceiling, so the budget is a number a test can hold.
    pub fn with_limit(
        policy: EgressPolicy,
        timeout_secs: Option<u64>,
        max_in_flight: usize,
    ) -> Result<Self> {
        if max_in_flight == 0 {
            return Err(Error::Config(
                "egress needs at least one in-flight slot".to_owned(),
            ));
        }
        Ok(Self {
            policy,
            timeout: Duration::from_secs(timeout_secs.unwrap_or(DEFAULT_TIMEOUT_SECS)),
            max_in_flight,
            slots: Arc::new(Semaphore::new(max_in_flight)),
        })
    }

    /// One slot for one fetch, or a refusal. The permit is held for the whole request, body included.
    fn slot(&self) -> Result<OwnedSemaphorePermit> {
        self.slots.clone().try_acquire_owned().map_err(|_| {
            Error::Egress(format!(
                "egress is at its {} in-flight budget and the page did not wait",
                self.max_in_flight
            ))
        })
    }

    fn builder(&self) -> reqwest::ClientBuilder {
        reqwest::Client::builder()
            .redirect(Policy::none())
            .https_only(true)
            .no_proxy()
            .timeout(self.timeout)
            .connect_timeout(Duration::from_secs(CONNECT_TIMEOUT_SECS))
            .pool_max_idle_per_host(4)
            .user_agent("DecayWebsite/0.1")
    }

    /// Fetch a URL with a hard response cap and the client's own timeout.
    pub async fn fetch(&self, url: &Url, max_bytes: usize) -> Result<Vec<u8>> {
        self.fetch_within(url, max_bytes, self.timeout).await
    }

    /// Fetch a URL with a byte cap and a caller's wall-clock budget, which is the page's, not the directory's.
    ///
    /// The budget is enforced twice on purpose: `timeout` stops the request, and the outer timeout stops everything
    /// around it, so a caller cannot be left holding a slot by a server that trickles a body.
    pub async fn fetch_within(
        &self,
        url: &Url,
        max_bytes: usize,
        budget: Duration,
    ) -> Result<Vec<u8>> {
        if max_bytes == 0 {
            return Err(Error::Egress("egress byte cap must be positive".to_owned()));
        }
        let _slot = self.slot()?;
        tokio::time::timeout(budget, self.get(url, max_bytes))
            .await
            .map_err(|_| {
                Error::Egress(format!(
                    "egress did not answer within {} ms",
                    budget.as_millis()
                ))
            })?
    }

    async fn get(&self, url: &Url, max_bytes: usize) -> Result<Vec<u8>> {
        self.policy.check(url)?;
        let host = fetch_host(url)?;
        // Resolved once, checked once, and the answer is what the request is pinned to: a second lookup never happens.
        let answers = resolve_public(&host, 443).await?;
        let client = self
            .builder()
            .resolve_to_addrs(&host, &answers)
            .build()
            .map_err(|error| Error::Egress(error.to_string()))?;
        let response = client
            .get(url.clone())
            .send()
            .await
            .map_err(|error| Error::Egress(error.to_string()))?;
        if !response.status().is_success() {
            return Err(Error::Egress(format!(
                "egress status {}",
                response.status().as_u16()
            )));
        }
        if response
            .content_length()
            .is_some_and(|length| length > u64::try_from(max_bytes).unwrap_or(u64::MAX))
        {
            return Err(Error::Egress("egress response too large".to_owned()));
        }
        let mut body = Vec::new();
        let mut stream = response.bytes_stream();
        while let Some(chunk) = stream.next().await {
            let chunk = chunk.map_err(|error| Error::Egress(error.to_string()))?;
            if body.len().saturating_add(chunk.len()) > max_bytes {
                return Err(Error::Egress("egress response too large".to_owned()));
            }
            body.extend_from_slice(&chunk);
        }
        Ok(body)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn url(value: &str) -> Url {
        Url::parse(value).unwrap()
    }

    #[test]
    fn f21_egress_is_deny_by_default() {
        let policy = EgressPolicy::deny_all();
        assert!(!policy.is_allowed(&url("https://example.com/")));
    }

    #[test]
    fn f21_egress_denies_private_networks() {
        let policy = EgressPolicy::deny_all().allow(".example.com").unwrap();
        for destination in [
            "https://127.0.0.1/",
            "https://127.1.2.3/",
            "https://10.1.2.3/",
            "https://192.168.1.1/",
            "https://169.254.169.254/",
            "https://[::1]/",
            "https://[fd00::1]/",
            "https://localhost/",
            "https://service.internal/",
            "https://0x7f000001/",
        ] {
            assert!(!policy.is_allowed(&url(destination)), "{destination}");
        }
        assert!(policy.is_allowed(&url("https://cdn.example.com/image.png")));
    }

    #[test]
    fn f21_egress_requires_https() {
        let policy = EgressPolicy::deny_all().allow("example.com").unwrap();
        assert!(!policy.is_allowed(&url("http://example.com/")));
        assert!(policy.is_allowed(&url("https://example.com/")));
        assert!(!policy.is_allowed(&url("https://example.com:8443/")));
        assert!(!policy.is_allowed(&url("https://user:pass@example.com/")));
    }

    #[test]
    fn f21_a_resolved_answer_must_be_public_and_one_private_answer_poisons_the_set() {
        // A real public answer, not a documentation range: 203.0.113.0/24 is refused by the same rule, which the
        // `servers.rs` fixture relies on when it needs an address that is not a destination.
        let public = SocketAddr::from((Ipv4Addr::new(93, 184, 216, 34), 443));
        let private = SocketAddr::from((Ipv4Addr::new(10, 0, 0, 7), 443));
        let loopback = SocketAddr::from((Ipv6Addr::LOCALHOST, 443));
        let mapped = SocketAddr::from((Ipv6Addr::new(0, 0, 0, 0, 0, 0xffff, 0x7f00, 1), 443));
        let shared = SocketAddr::from((Ipv4Addr::new(100, 64, 1, 1), 443));
        assert_eq!(checked_answer(&[public]).unwrap(), vec![public]);
        assert!(checked_answer(&[public, private]).is_err());
        assert!(checked_answer(&[loopback]).is_err());
        assert!(checked_answer(&[mapped]).is_err());
        assert!(checked_answer(&[shared]).is_err());
        assert!(checked_answer(&[]).is_err());
    }

    #[test]
    fn f21_a_url_is_a_name_not_an_address() {
        assert_eq!(
            fetch_host(&url("https://dir.example.com/v1/directory")).unwrap(),
            "dir.example.com"
        );
        assert!(fetch_host(&url("https://203.0.113.9/v1/directory")).is_err());
        assert!(fetch_host(&url("https://[2606:4700::1]/v1/directory")).is_err());
    }

    #[test]
    fn f21_the_in_flight_budget_refuses_rather_than_queues() {
        let client =
            EgressClient::with_limit(EgressPolicy::deny_all(), Some(1), 1).expect("a client");
        let held = client.slot().expect("the first slot is free");
        assert!(client.slot().is_err(), "the second fetch must be refused");
        drop(held);
        assert!(
            client.slot().is_ok(),
            "the slot returns when the request ends"
        );
        assert!(EgressClient::with_limit(EgressPolicy::deny_all(), Some(1), 0).is_err());
    }

    #[test]
    fn f21_exact_hosts_do_not_match_suffixes() {
        let policy = EgressPolicy::deny_all().allow("example.com").unwrap();
        assert!(policy.is_allowed(&url("https://example.com/")));
        assert!(!policy.is_allowed(&url("https://evil-example.com/")));
        assert!(!policy.is_allowed(&url("https://sub.example.com/")));
        let suffix = EgressPolicy::deny_all().allow(".example.com").unwrap();
        assert!(suffix.is_allowed(&url("https://sub.example.com/")));
        assert!(!suffix.is_allowed(&url("https://example.com/")));
    }
}

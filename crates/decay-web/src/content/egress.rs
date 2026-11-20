//! Server-side egress.
//!
//! Egress is deny-by-default and HTTPS-only. The policy rejects loopback,
//! private, link-local and other non-public destinations, ignores redirects and
//! caps the response size. A separate deployment check can resolve configured
//! hosts and reject any that answer with a non-public address.
//!
//! @requirements F-21

use std::net::{IpAddr, Ipv4Addr, Ipv6Addr};
use std::time::Duration;

use futures_util::StreamExt;
use reqwest::redirect::Policy;
use url::{Host, Url};

use crate::error::{Error, Result};

const DEFAULT_TIMEOUT_SECS: u64 = 10;
const CONNECT_TIMEOUT_SECS: u64 = 5;

/// An outbound destination policy.
#[derive(Clone, Debug, Default)]
pub struct EgressPolicy {
    allowed: Vec<String>,
}

impl EgressPolicy {
    /// No destination is allowed.
    #[must_use]
    pub fn deny_all() -> Self {
        Self::default()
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
                let matched = self.allowed.iter().any(|rule| {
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

/// A restrictive HTTP client.
#[derive(Clone, Debug)]
pub struct EgressClient {
    client: reqwest::Client,
    policy: EgressPolicy,
}

impl EgressClient {
    /// Build a client with redirects disabled and a hard timeout.
    pub fn new(policy: EgressPolicy, timeout_secs: Option<u64>) -> Result<Self> {
        let client = reqwest::Client::builder()
            .redirect(Policy::none())
            .https_only(true)
            .no_proxy()
            .timeout(Duration::from_secs(
                timeout_secs.unwrap_or(DEFAULT_TIMEOUT_SECS),
            ))
            .connect_timeout(Duration::from_secs(CONNECT_TIMEOUT_SECS))
            .pool_max_idle_per_host(4)
            .user_agent("DecayWebsite/0.1")
            .build()
            .map_err(|error| Error::Egress(error.to_string()))?;
        Ok(Self { client, policy })
    }

    /// Fetch a URL with a hard response cap.
    pub async fn fetch(&self, url: &Url, max_bytes: usize) -> Result<Vec<u8>> {
        if max_bytes == 0 {
            return Err(Error::Egress("egress byte cap must be positive".to_owned()));
        }
        self.policy.check(url)?;
        let response = self
            .client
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

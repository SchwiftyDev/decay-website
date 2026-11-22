//! Host and origin checks.
//!
//! The listener accepts only the canonical host (plus local aliases in
//! development). A state-changing browser request whose `Origin` is present and
//! different is refused before a handler runs. These checks complement CSRF
//! tokens; they do not replace them.
//!
//! @requirements F-05, F-17

use axum::http::{HeaderMap, Method, header};
use url::Url;

use crate::error::{AppError, Error, Result};

/// Accepted host names.
#[derive(Clone, Debug)]
pub struct HostPolicy {
    allowed: Vec<String>,
    scheme: String,
    port: Option<u16>,
}

impl HostPolicy {
    /// Build from the canonical base URL.
    pub fn from_base_url(base_url: &str, development: bool) -> Result<Self> {
        let url = Url::parse(base_url)
            .map_err(|error| Error::Config(format!("invalid base_url: {error}")))?;
        let host = url
            .host_str()
            .ok_or_else(|| Error::Config("base_url has no host".to_owned()))?
            .to_ascii_lowercase();
        let mut allowed = vec![host];
        if development {
            for alias in ["localhost", "127.0.0.1", "[::1]", "::1"] {
                let alias = alias.to_owned();
                if !allowed.contains(&alias) {
                    allowed.push(alias);
                }
            }
        }
        let port = url.port_or_known_default();
        Ok(Self {
            allowed,
            scheme: url.scheme().to_owned(),
            port,
        })
    }

    /// Whether a `Host` header value is accepted. The port is ignored.
    #[must_use]
    pub fn allows(&self, header_value: &str) -> bool {
        let Some(host) = host_without_port(header_value) else {
            return false;
        };
        let host = host.trim_end_matches('.').to_ascii_lowercase();
        self.allowed.contains(&host)
    }

    /// Check the request headers and method.
    pub fn check(&self, method: &Method, headers: &HeaderMap) -> Result<()> {
        let host = headers
            .get(header::HOST)
            .and_then(|value| value.to_str().ok())
            .unwrap_or_default();
        if !self.allows(host) {
            return Err(Error::Parse("host header is not allowed".to_owned()));
        }
        if !is_safe(method) {
            if let Some(origin) = headers
                .get(header::ORIGIN)
                .and_then(|value| value.to_str().ok())
                && !is_null_origin(origin)
                && !self.allows_origin(origin)
            {
                return Err(Error::Parse("cross-origin write refused".to_owned()));
            }
            if let Some(site) = headers
                .get("sec-fetch-site")
                .and_then(|value| value.to_str().ok())
                && site.eq_ignore_ascii_case("cross-site")
            {
                return Err(Error::Parse("cross-site write refused".to_owned()));
            }
        }
        Ok(())
    }

    /// Compare an `Origin` value to the canonical host.
    #[must_use]
    pub fn allows_origin(&self, origin: &str) -> bool {
        let Ok(url) = Url::parse(origin) else {
            return false;
        };
        if !url.username().is_empty() || url.password().is_some() {
            return false;
        }
        if url.scheme() != self.scheme {
            return false;
        }
        if url.port_or_known_default() != self.port {
            return false;
        }
        url.host_str().is_some_and(|host| self.allows(host))
    }
}

fn host_without_port(value: &str) -> Option<&str> {
    let value = value.trim();
    if value.is_empty() || value.contains('/') || value.contains('@') {
        return None;
    }
    if let Some(rest) = value.strip_prefix('[') {
        let (host, remainder) = rest.split_once(']')?;
        if !remainder.is_empty() && !remainder.starts_with(':') {
            return None;
        }
        return Some(host);
    }
    if value.matches(':').count() > 1 {
        return Some(value);
    }
    Some(value.split_once(':').map_or(value, |(host, _)| host))
}

/// Whether an `Origin` value names no origin at all.
///
/// A sandboxed document, a `data:` or `blob:` page and an extension's own page all send `null`. That is the absence
/// of an origin rather than a different one, so the write falls through to the `Sec-Fetch-Site` check - which refuses
/// a cross-site submission - and to the CSRF token, which is the control that actually authorises the request.
#[must_use]
fn is_null_origin(origin: &str) -> bool {
    origin.trim().eq_ignore_ascii_case("null")
}

/// Whether the method is safe and therefore exempt from origin checks.
#[must_use]
pub fn is_safe(method: &Method) -> bool {
    matches!(*method, Method::GET | Method::HEAD | Method::OPTIONS)
}

/// Convert an origin failure to a safe response.
#[must_use]
pub fn refused() -> AppError {
    AppError::Forbidden
}

#[cfg(test)]
mod tests {
    use super::*;

    fn policy() -> HostPolicy {
        HostPolicy::from_base_url("https://decay.example", false).unwrap()
    }

    #[test]
    fn f17_host_header_must_match() {
        let policy = policy();
        assert!(policy.allows("decay.example"));
        assert!(policy.allows("decay.example:443"));
        assert!(!policy.allows("evil.example"));
        assert!(!policy.allows("decay.example.evil.example"));
        assert!(!policy.allows("decay.example@evil.example"));
    }

    #[test]
    fn f05_origin_mismatch_is_refused() {
        let policy = policy();
        assert!(policy.allows_origin("https://decay.example"));
        assert!(policy.allows_origin("https://decay.example:443"));
        assert!(!policy.allows_origin("https://evil.example"));
        assert!(!policy.allows_origin("null"));
        assert!(!policy.allows_origin("http://decay.example"));
    }

    #[test]
    fn f05_a_null_origin_is_absence_not_a_foreign_origin() {
        let policy = policy();
        let mut headers = HeaderMap::new();
        headers.insert(header::HOST, "decay.example".parse().unwrap());
        headers.insert(header::ORIGIN, "null".parse().unwrap());
        assert!(policy.check(&Method::POST, &headers).is_ok());

        headers.insert("sec-fetch-site", "cross-site".parse().unwrap());
        assert!(policy.check(&Method::POST, &headers).is_err());
    }

    #[test]
    fn f05_a_foreign_origin_is_still_refused() {
        let policy = policy();
        let mut headers = HeaderMap::new();
        headers.insert(header::HOST, "decay.example".parse().unwrap());
        headers.insert(header::ORIGIN, "https://evil.example".parse().unwrap());
        assert!(policy.check(&Method::POST, &headers).is_err());
    }

    #[test]
    fn development_accepts_local_aliases() {
        let policy = HostPolicy::from_base_url("http://127.0.0.1:8080", true).unwrap();
        assert!(policy.allows("127.0.0.1:8080"));
        assert!(policy.allows("localhost:8080"));
        assert!(policy.allows("[::1]:8080"));
    }
}

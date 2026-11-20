//! Client address derivation.
//!
//! Forwarded headers are honored only when the immediate peer is a configured
//! trusted proxy. Otherwise the peer address wins and a spoofed header is
//! ignored. The leftmost forwarded entry is the original client.
//!
//! @requirements F-17

use std::net::{IpAddr, SocketAddr};
use std::str::FromStr;

use ipnet::IpNet;

/// The derived client address.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct ClientIp(pub IpAddr);

/// Derive the client address.
#[must_use]
pub fn client_ip(peer: SocketAddr, forwarded_for: Option<&str>, trusted: &[IpNet]) -> ClientIp {
    if trusted.iter().any(|network| network.contains(&peer.ip()))
        && let Some(value) = forwarded_for
    {
        for candidate in value
            .split(',')
            .map(str::trim)
            .filter(|part| !part.is_empty())
        {
            if let Some(address) = parse_address(candidate) {
                return ClientIp(address);
            }
        }
    }
    ClientIp(peer.ip())
}

fn parse_address(value: &str) -> Option<IpAddr> {
    if let Ok(address) = IpAddr::from_str(value) {
        return Some(address);
    }
    if let Ok(address) = SocketAddr::from_str(value) {
        return Some(address.ip());
    }
    if let Some(inner) = value.strip_prefix('[')
        && let Some((host, _)) = inner.split_once(']')
        && let Ok(address) = IpAddr::from_str(host)
    {
        return Some(address);
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    fn peer(value: &str) -> SocketAddr {
        SocketAddr::from_str(value).unwrap()
    }

    fn trusted() -> Vec<IpNet> {
        vec!["10.0.0.0/8".parse().unwrap()]
    }

    #[test]
    fn f17_forwarded_header_ignored_outside_trusted_proxy() {
        let result = client_ip(peer("203.0.113.9:443"), Some("198.51.100.4"), &trusted());
        assert_eq!(result.0, IpAddr::from_str("203.0.113.9").unwrap());
    }

    #[test]
    fn f17_forwarded_header_used_behind_trusted_proxy() {
        let result = client_ip(
            peer("10.1.2.3:443"),
            Some("198.51.100.4, 10.1.2.3"),
            &trusted(),
        );
        assert_eq!(result.0, IpAddr::from_str("198.51.100.4").unwrap());
        let result = client_ip(peer("10.1.2.3:443"), Some("garbage"), &trusted());
        assert_eq!(result.0, IpAddr::from_str("10.1.2.3").unwrap());
    }
}

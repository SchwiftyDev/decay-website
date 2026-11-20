//! Response security headers.
//!
//! The policy is deny-by-default: no framing, no referrer, no third-party
//! origins, no inline script or style, no plugin content. HSTS is sent only for
//! production because local development uses plain HTTP.
//!
//! @requirements F-03

use axum::http::{HeaderMap, HeaderName, HeaderValue, header};

use crate::config::Environment;

/// Headers applied to every response.
#[must_use]
pub fn headers(environment: Environment) -> HeaderMap {
    let mut headers = HeaderMap::new();
    let csp = if environment.is_production() {
        "default-src 'none'; base-uri 'none'; form-action 'self'; frame-ancestors 'none'; \
         img-src 'self' data:; style-src 'self'; font-src 'self'; script-src 'self'; \
         connect-src 'self'; manifest-src 'self'; media-src 'self'; worker-src 'none'; \
         object-src 'none'; upgrade-insecure-requests"
    } else {
        "default-src 'none'; base-uri 'none'; form-action 'self'; frame-ancestors 'none'; \
         img-src 'self' data:; style-src 'self'; font-src 'self'; script-src 'self'; \
         connect-src 'self'; manifest-src 'self'; media-src 'self'; worker-src 'none'; \
         object-src 'none'"
    };
    insert(&mut headers, header::CONTENT_SECURITY_POLICY, csp);
    insert(&mut headers, header::X_CONTENT_TYPE_OPTIONS, "nosniff");
    insert(&mut headers, header::X_FRAME_OPTIONS, "DENY");
    insert(&mut headers, header::REFERRER_POLICY, "no-referrer");
    insert(
        &mut headers,
        HeaderName::from_static("permissions-policy"),
        "accelerometer=(), camera=(), geolocation=(), gyroscope=(), magnetometer=(), \
         microphone=(), payment=(), usb=()",
    );
    insert(
        &mut headers,
        HeaderName::from_static("cross-origin-opener-policy"),
        "same-origin",
    );
    insert(
        &mut headers,
        HeaderName::from_static("cross-origin-embedder-policy"),
        "require-corp",
    );
    insert(
        &mut headers,
        HeaderName::from_static("cross-origin-resource-policy"),
        "same-origin",
    );
    insert(
        &mut headers,
        HeaderName::from_static("x-permitted-cross-domain-policies"),
        "none",
    );
    insert(
        &mut headers,
        HeaderName::from_static("x-dns-prefetch-control"),
        "off",
    );
    if environment.is_production() {
        insert(
            &mut headers,
            header::STRICT_TRANSPORT_SECURITY,
            "max-age=63072000; includeSubDomains",
        );
    }
    headers
}

fn insert(headers: &mut HeaderMap, name: HeaderName, value: &'static str) {
    if let Ok(value) = value.parse::<HeaderValue>() {
        headers.insert(name, value);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn f03_clickjacking_headers_are_denied() {
        let headers = headers(Environment::Development);
        assert_eq!(headers[header::X_FRAME_OPTIONS], "DENY");
        let csp = headers[header::CONTENT_SECURITY_POLICY].to_str().unwrap();
        assert!(csp.contains("frame-ancestors 'none'"));
        assert!(!csp.contains("unsafe-inline"));
        assert!(!csp.contains("http://"));
        assert!(!csp.contains("https://"));
    }

    #[test]
    fn f03_hsts_only_in_production() {
        assert!(!headers(Environment::Development).contains_key(header::STRICT_TRANSPORT_SECURITY));
        let production = headers(Environment::Production);
        assert_eq!(
            production[header::STRICT_TRANSPORT_SECURITY],
            "max-age=63072000; includeSubDomains"
        );
        let csp = production[header::CONTENT_SECURITY_POLICY]
            .to_str()
            .unwrap();
        assert!(csp.contains("upgrade-insecure-requests"));
    }

    #[test]
    fn f03_referrer_and_sniffing_are_locked_down() {
        let headers = headers(Environment::Development);
        assert_eq!(headers[header::REFERRER_POLICY], "no-referrer");
        assert_eq!(headers[header::X_CONTENT_TYPE_OPTIONS], "nosniff");
        assert_eq!(headers[header::X_FRAME_OPTIONS], "DENY");
    }
}

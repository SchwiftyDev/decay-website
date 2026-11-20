//! CSRF enforcement at the HTTP boundary.
//!
//! The token may arrive in the `x-csrf-token` header or the `csrf_token` form
//! field. It must verify against the current session hash. A missing, malformed
//! or mismatched token is a forbidden response.
//!
//! @requirements F-05

use axum::http::{HeaderMap, HeaderName};

use crate::auth::{CSRF_HEADER, CsrfService};
use crate::error::AppError;

/// Require a valid CSRF token for a state-changing request.
pub fn require(
    csrf: &CsrfService,
    headers: &HeaderMap,
    binding: &[u8],
    form_token: Option<&str>,
    now: i64,
) -> Result<(), AppError> {
    let header = HeaderName::from_static(CSRF_HEADER);
    let token = headers
        .get(&header)
        .and_then(|value| value.to_str().ok())
        .or(form_token)
        .map(str::trim)
        .filter(|token| !token.is_empty())
        .ok_or(AppError::Forbidden)?;
    if token.len() > 512 {
        return Err(AppError::Forbidden);
    }
    if csrf.verify(token, binding, now) {
        Ok(())
    } else {
        Err(AppError::Forbidden)
    }
}

#[cfg(test)]
mod tests {
    use axum::http::HeaderValue;

    use super::*;
    use crate::crypto::LocalKey;

    fn service() -> CsrfService {
        CsrfService::new(LocalKey::generate().unwrap(), 600)
    }

    #[test]
    fn f05_csrf_accepts_header_and_form() {
        let csrf = service();
        let binding = b"session-hash";
        let token = csrf.issue(binding, 1_000).unwrap();
        let mut headers = HeaderMap::new();
        headers.insert(
            HeaderName::from_static(CSRF_HEADER),
            HeaderValue::from_str(&token).unwrap(),
        );
        assert!(require(&csrf, &headers, binding, None, 1_001).is_ok());
        assert!(require(&csrf, &HeaderMap::new(), binding, Some(&token), 1_001).is_ok());
    }

    #[test]
    fn f05_csrf_rejects_missing_or_wrong_binding() {
        let csrf = service();
        let token = csrf.issue(b"session-a", 1_000).unwrap();
        assert!(require(&csrf, &HeaderMap::new(), b"session-a", None, 1_001).is_err());
        assert!(require(&csrf, &HeaderMap::new(), b"session-b", Some(&token), 1_001).is_err());
        assert!(
            require(
                &csrf,
                &HeaderMap::new(),
                b"session-a",
                Some("forged"),
                1_001
            )
            .is_err()
        );
        assert!(require(&csrf, &HeaderMap::new(), b"session-a", Some(&token), 9_999).is_err());
    }
}

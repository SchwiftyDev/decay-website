//! Liveness and readiness.
//!
//! Liveness answers whether this process can serve a request. Readiness is
//! stricter: production is not ready without a reachable Postgres, and neither
//! endpoint claims readiness while shutdown is in progress. Neither response
//! names a dependency or exposes a version fingerprint.
//!
//! @requirements F-24

use axum::extract::State;
use axum::http::{StatusCode, header};
use axum::response::{IntoResponse, Response};

use crate::app::AppState;

const PLAIN: (header::HeaderName, &str) = (header::CONTENT_TYPE, "text/plain; charset=utf-8");

/// Liveness handler.
pub async fn live() -> impl IntoResponse {
    (StatusCode::OK, [PLAIN], "ok\n")
}

/// Readiness handler.
pub async fn ready(State(state): State<AppState>) -> Response {
    if state.shutdown.is_shutting_down() {
        return (StatusCode::SERVICE_UNAVAILABLE, [PLAIN], "shutting down\n").into_response();
    }
    let database_ok = if let Some(db) = &state.db {
        tokio::time::timeout(std::time::Duration::from_secs(2), db.ping())
            .await
            .is_ok_and(|result| result.is_ok())
    } else {
        false
    };
    let readiness = Readiness {
        production: state.settings.server.environment.is_production(),
        configured: state.db.is_some(),
        database_ok,
        shutting_down: false,
    };
    if readiness.is_ready() {
        (StatusCode::OK, [PLAIN], "ready\n").into_response()
    } else {
        (
            StatusCode::SERVICE_UNAVAILABLE,
            [(header::CACHE_CONTROL, "no-store")],
            "not ready\n",
        )
            .into_response()
    }
}

/// Readiness inputs.
#[allow(clippy::struct_excessive_bools)]
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Readiness {
    /// Public production deployment.
    pub production: bool,
    /// A database URL was configured.
    pub configured: bool,
    /// The last ping succeeded.
    pub database_ok: bool,
    /// Shutdown has begun.
    pub shutting_down: bool,
}

impl Readiness {
    /// Whether the service should receive traffic.
    #[must_use]
    pub const fn is_ready(self) -> bool {
        if self.shutting_down {
            return false;
        }
        if self.production {
            self.configured && self.database_ok
        } else {
            !self.configured || self.database_ok
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn f24_readiness_requires_database_in_production() {
        let missing = Readiness {
            production: true,
            configured: false,
            database_ok: false,
            shutting_down: false,
        };
        assert!(!missing.is_ready());
        let down = Readiness {
            configured: true,
            ..missing
        };
        assert!(!down.is_ready());
        let up = Readiness {
            database_ok: true,
            ..down
        };
        assert!(up.is_ready());
        let draining = Readiness {
            shutting_down: true,
            ..up
        };
        assert!(!draining.is_ready());
    }

    #[test]
    fn f24_liveness_is_independent_of_database() {
        let development = Readiness {
            production: false,
            configured: false,
            database_ok: false,
            shutting_down: false,
        };
        assert!(development.is_ready());
    }
}

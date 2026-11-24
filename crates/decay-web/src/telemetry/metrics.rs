//! Bounded metrics.
//!
//! Metric names are fixed and label values are enums or status classes. No
//! account id, pseudonym, path, query, email or token is ever a label. The
//! Prometheus endpoint is served on the admin listener, never the public one.
//!
//! @requirements F-16

use std::time::Duration;

use axum::http::{Method, StatusCode};
use metrics_exporter_prometheus::{PrometheusBuilder, PrometheusHandle};

use crate::error::{Error, Result};

/// Fixed metric names.
pub mod names {
    /// Request counter.
    pub const HTTP_REQUESTS: &str = "decay_http_requests_total";
    /// Request latency histogram.
    pub const HTTP_LATENCY: &str = "decay_http_request_duration_seconds";
    /// In-flight requests.
    pub const HTTP_IN_FLIGHT: &str = "decay_http_requests_in_flight";
    /// Database pool members.
    pub const DB_POOL: &str = "decay_db_pool_connections";
    /// Outbox depth.
    pub const OUTBOX_PENDING: &str = "decay_outbox_pending";
    /// Current degradation level.
    pub const DEGRADATION_LEVEL: &str = "decay_degradation_level";
    /// Rate-limit denials.
    pub const RATE_LIMITED: &str = "decay_rate_limited_total";
    /// Authentication failures.
    pub const AUTH_FAILURES: &str = "decay_auth_failures_total";
    /// Content moderation outcomes.
    pub const MODERATION: &str = "decay_moderation_total";
    /// Rows removed by the retention sweep.
    pub const RETENTION_SWEPT: &str = "decay_retention_swept_total";
    /// Build info, value 1.
    pub const BUILD_INFO: &str = "decay_build_info";
}

/// All label keys used anywhere.
pub const LABEL_KEYS: &[&str] = &["method", "status", "level", "outcome", "state"];

fn method_label(method: &Method) -> &'static str {
    match *method {
        Method::GET => "GET",
        Method::HEAD => "HEAD",
        Method::POST => "POST",
        Method::PUT => "PUT",
        Method::DELETE => "DELETE",
        Method::OPTIONS => "OPTIONS",
        _ => "OTHER",
    }
}

fn status_label(status: StatusCode) -> &'static str {
    match status.as_u16() {
        100..=199 => "1xx",
        200..=299 => "2xx",
        300..=399 => "3xx",
        400..=499 => "4xx",
        500..=599 => "5xx",
        _ => "other",
    }
}

/// Process-wide recorder.
#[derive(Clone, Debug)]
pub struct Metrics {
    handle: PrometheusHandle,
}

impl Metrics {
    /// Install the global recorder. Call exactly once per process.
    pub fn install() -> Result<Self> {
        let recorder = PrometheusBuilder::new().build_recorder();
        let handle = recorder.handle();
        metrics::set_global_recorder(recorder)
            .map_err(|error| Error::Internal(format!("metrics recorder: {error}")))?;
        describe();
        Ok(Self { handle })
    }

    /// Render the Prometheus text format.
    #[must_use]
    pub fn render(&self) -> String {
        self.handle.render()
    }

    /// Record one completed request.
    pub fn observe_request(&self, method: &Method, status: StatusCode, elapsed: Duration) {
        let method = method_label(method);
        let status = status_label(status);
        metrics::counter!(names::HTTP_REQUESTS, "method" => method, "status" => status)
            .increment(1);
        metrics::histogram!(names::HTTP_LATENCY, "method" => method, "status" => status)
            .record(elapsed);
    }

    /// Track in-flight work.
    pub fn in_flight(&self, delta: f64) {
        metrics::gauge!(names::HTTP_IN_FLIGHT).increment(delta);
    }

    /// Observe pool occupancy.
    pub fn pool(&self, size: u32, idle: u32) {
        metrics::gauge!(names::DB_POOL, "state" => "size").set(f64::from(size));
        metrics::gauge!(names::DB_POOL, "state" => "idle").set(f64::from(idle));
    }

    /// Observe outbox depth.
    pub fn outbox_pending(&self, pending: u64) {
        #[allow(clippy::cast_precision_loss)]
        metrics::gauge!(names::OUTBOX_PENDING).set(pending as f64);
    }

    /// Observe degradation level.
    pub fn degradation(&self, level: u8) {
        metrics::gauge!(names::DEGRADATION_LEVEL).set(f64::from(level));
    }

    /// Count a rate-limit denial.
    pub fn rate_limited(&self) {
        metrics::counter!(names::RATE_LIMITED).increment(1);
    }

    /// Count an authentication failure.
    pub fn auth_failure(&self) {
        metrics::counter!(names::AUTH_FAILURES).increment(1);
    }

    /// Count rows removed by the retention sweep.
    pub fn retention_swept(&self, rows: u64) {
        metrics::counter!(names::RETENTION_SWEPT).increment(rows);
    }
}

fn describe() {
    metrics::describe_counter!(
        names::HTTP_REQUESTS,
        "Completed HTTP requests, bounded by method and status class."
    );
    metrics::describe_histogram!(
        names::HTTP_LATENCY,
        "HTTP request latency in seconds, bounded by method and status class."
    );
    metrics::describe_gauge!(names::HTTP_IN_FLIGHT, "Requests currently being served.");
    metrics::describe_gauge!(names::DB_POOL, "Database pool members by state.");
    metrics::describe_gauge!(names::OUTBOX_PENDING, "Outbox rows awaiting delivery.");
    metrics::describe_gauge!(
        names::DEGRADATION_LEVEL,
        "Current degradation level (0 normal, 5 static-only)."
    );
    metrics::describe_counter!(names::RATE_LIMITED, "Requests denied by a rate limiter.");
    metrics::describe_counter!(
        names::AUTH_FAILURES,
        "Authentication failures, no identifiers attached."
    );
    metrics::describe_counter!(names::MODERATION, "Content moderation outcomes.");
    metrics::describe_counter!(
        names::RETENTION_SWEPT,
        "Rows removed by the retention sweep."
    );
    metrics::describe_gauge!(
        names::BUILD_INFO,
        "Build information; the value is always 1."
    );
}

#[cfg(test)]
mod tests {
    use metrics::with_local_recorder;
    use metrics_exporter_prometheus::PrometheusBuilder;

    use super::*;

    #[test]
    fn f16_metric_names_are_bounded() {
        let all = [
            names::HTTP_REQUESTS,
            names::HTTP_LATENCY,
            names::HTTP_IN_FLIGHT,
            names::DB_POOL,
            names::OUTBOX_PENDING,
            names::DEGRADATION_LEVEL,
            names::RATE_LIMITED,
            names::AUTH_FAILURES,
            names::MODERATION,
            names::RETENTION_SWEPT,
            names::BUILD_INFO,
        ];
        assert!(all.iter().all(|name| name.starts_with("decay_")));
        for key in LABEL_KEYS {
            assert!(!key.contains("path"));
            assert!(!key.contains("user"));
            assert!(!key.contains("account"));
        }
    }

    #[test]
    fn f16_metrics_render_without_user_data() {
        let recorder = PrometheusBuilder::new().build_recorder();
        let handle = recorder.handle();
        with_local_recorder(&recorder, || {
            let metrics = Metrics {
                handle: handle.clone(),
            };
            metrics.observe_request(&Method::GET, StatusCode::OK, Duration::from_millis(5));
            metrics.observe_request(
                &Method::POST,
                StatusCode::INTERNAL_SERVER_ERROR,
                Duration::from_millis(9),
            );
        });
        let rendered = handle.render();
        assert!(rendered.contains(names::HTTP_REQUESTS));
        assert!(rendered.contains("status=\"2xx\""));
        assert!(rendered.contains("status=\"5xx\""));
        assert!(!rendered.contains("127.0.0.1"));
        assert!(!rendered.contains("session"));
    }
}

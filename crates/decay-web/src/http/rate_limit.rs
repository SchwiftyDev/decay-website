//! Per-client token buckets.
//!
//! Buckets are keyed by a trusted client address and a coarse request class,
//! never by a path, email or token. The map is bounded; when it is full and no
//! bucket is stale, new keys are denied rather than allowing memory growth.
//!
//! @requirements F-17

use std::collections::HashMap;
use std::sync::{Arc, Mutex};

use crate::error::{Error, Result};

const STALE_AFTER_SECS: i64 = 600;

#[derive(Clone, Copy, Debug)]
struct Bucket {
    tokens: f64,
    updated_at: i64,
}

/// A bounded token-bucket limiter.
#[derive(Clone, Debug)]
pub struct RateLimiter {
    per_minute: f64,
    burst: f64,
    capacity: usize,
    buckets: Arc<Mutex<HashMap<String, Bucket>>>,
}

impl RateLimiter {
    /// Build a limiter.
    pub fn new(per_minute: u32, burst: u32, capacity: usize) -> Result<Self> {
        if per_minute == 0 || burst == 0 || capacity == 0 {
            return Err(Error::Config(
                "rate limit values must be positive".to_owned(),
            ));
        }
        Ok(Self {
            per_minute: f64::from(per_minute),
            burst: f64::from(burst.max(1)),
            capacity,
            buckets: Arc::new(Mutex::new(HashMap::new())),
        })
    }

    /// Consume one token. Returns false when the caller should be limited.
    pub fn check(&self, key: &str, now: i64) -> bool {
        let Ok(mut buckets) = self.buckets.lock() else {
            return false;
        };
        if !buckets.contains_key(key) && buckets.len() >= self.capacity {
            buckets.retain(|_, bucket| now.saturating_sub(bucket.updated_at) < STALE_AFTER_SECS);
            if buckets.len() >= self.capacity {
                return false;
            }
        }
        let rate = self.per_minute / 60.0;
        let bucket = buckets.entry(key.to_owned()).or_insert(Bucket {
            tokens: self.burst,
            updated_at: now,
        });
        let elapsed = now.saturating_sub(bucket.updated_at).max(0);
        #[allow(clippy::cast_precision_loss)]
        let refill = elapsed as f64 * rate;
        bucket.tokens = (bucket.tokens + refill).min(self.burst);
        bucket.updated_at = now;
        if bucket.tokens >= 1.0 {
            bucket.tokens -= 1.0;
            true
        } else {
            false
        }
    }

    /// Number of live buckets, for tests and diagnostics.
    #[must_use]
    pub fn len(&self) -> usize {
        self.buckets.lock().map_or(0, |buckets| buckets.len())
    }

    /// Whether no bucket is tracked.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }
}

/// Coarse classes prevent path cardinality from becoming a limiter key.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum RequestClass {
    /// GET, HEAD, OPTIONS.
    Read,
    /// Any state-changing method.
    Write,
}

impl RequestClass {
    /// Stable suffix.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Read => "read",
            Self::Write => "write",
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn f17_burst_is_allowed_then_limited() {
        let limiter = RateLimiter::new(60, 3, 100).unwrap();
        for _ in 0..3 {
            assert!(limiter.check("127.0.0.1:read", 1_000));
        }
        assert!(!limiter.check("127.0.0.1:read", 1_000));
        assert!(limiter.check("127.0.0.2:read", 1_000));
    }

    #[test]
    fn f17_buckets_refill_over_time() {
        let limiter = RateLimiter::new(1, 1, 100).unwrap();
        assert!(limiter.check("client:write", 1_000));
        assert!(!limiter.check("client:write", 1_001));
        assert!(limiter.check("client:write", 1_060));
    }

    #[test]
    fn f17_limiter_memory_is_bounded() {
        let limiter = RateLimiter::new(60, 1, 2).unwrap();
        assert!(limiter.check("a", 1_000));
        assert!(limiter.check("b", 1_000));
        assert!(!limiter.check("c", 1_000));
        assert_eq!(limiter.len(), 2);
    }
}

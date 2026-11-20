//! Injectable time.
//!
//! Tests must be able to expire a session, a launch code, a kill switch or a
//! rate-limit bucket without sleeping. All TTL logic takes [`Clock`].

use std::sync::Arc;
use std::sync::atomic::{AtomicI64, AtomicU64, Ordering};
use std::time::{Instant, SystemTime, UNIX_EPOCH};

/// A monotonic-enough clock for TTL decisions.
pub trait Clock: Send + Sync + std::fmt::Debug {
    /// Seconds since the Unix epoch. Wall-clock time for stored timestamps.
    fn unix_secs(&self) -> i64;

    /// Monotonic milliseconds since an arbitrary process-local origin.
    fn monotonic_millis(&self) -> u64;
}

/// Production clock.
#[derive(Debug)]
pub struct SystemClock {
    origin: Instant,
}

impl SystemClock {
    /// Create a clock anchored at process start.
    #[must_use]
    pub fn new() -> Self {
        Self {
            origin: Instant::now(),
        }
    }
}

impl Default for SystemClock {
    fn default() -> Self {
        Self::new()
    }
}

impl Clock for SystemClock {
    fn unix_secs(&self) -> i64 {
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |duration| {
                i64::try_from(duration.as_secs()).unwrap_or(i64::MAX)
            })
    }

    fn monotonic_millis(&self) -> u64 {
        u64::try_from(self.origin.elapsed().as_millis()).unwrap_or(u64::MAX)
    }
}

/// Deterministic clock for tests.
#[derive(Debug)]
pub struct TestClock {
    unix_secs: AtomicI64,
    monotonic_millis: AtomicU64,
}

impl TestClock {
    /// Start at a fixed time, in seconds since the Unix epoch.
    #[must_use]
    pub fn at(unix_secs: i64) -> Self {
        Self {
            unix_secs: AtomicI64::new(unix_secs),
            monotonic_millis: AtomicU64::new(0),
        }
    }

    /// Advance both wall and monotonic time.
    pub fn advance(&self, seconds: i64) {
        self.unix_secs.fetch_add(seconds, Ordering::SeqCst);
        let millis = u64::try_from(seconds.max(0))
            .unwrap_or(0)
            .saturating_mul(1000);
        self.monotonic_millis.fetch_add(millis, Ordering::SeqCst);
    }
}

impl Clock for TestClock {
    fn unix_secs(&self) -> i64 {
        self.unix_secs.load(Ordering::SeqCst)
    }

    fn monotonic_millis(&self) -> u64 {
        self.monotonic_millis.load(Ordering::SeqCst)
    }
}

/// Shared clock handle.
pub type SharedClock = Arc<dyn Clock>;

/// Construct the production clock.
#[must_use]
pub fn system_clock() -> SharedClock {
    Arc::new(SystemClock::new())
}

//! Admission control.
//!
//! The server sheds load instead of queueing without bound. A request that
//! cannot acquire a permit immediately receives a retryable response; it never
//! waits behind an unlimited queue.
//!
//! @requirements F-17

use std::sync::Arc;

use tokio::sync::{OwnedSemaphorePermit, Semaphore};

/// A fixed concurrency boundary.
#[derive(Clone, Debug)]
pub struct Overload {
    semaphore: Arc<Semaphore>,
}

impl Overload {
    /// Build a limiter with `permits` concurrent slots.
    ///
    /// # Panics
    /// Panics only when `permits` is zero, which configuration validation
    /// rejects before construction.
    #[must_use]
    pub fn new(permits: usize) -> Self {
        assert!(permits > 0, "concurrency limit must be positive");
        Self {
            semaphore: Arc::new(Semaphore::new(permits)),
        }
    }

    /// Try to enter immediately. `None` means shed the request.
    #[must_use]
    pub fn try_enter(&self) -> Option<OwnedSemaphorePermit> {
        self.semaphore.clone().try_acquire_owned().ok()
    }

    /// Available permits, for diagnostics and tests.
    #[must_use]
    pub fn available(&self) -> usize {
        self.semaphore.available_permits()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn f17_overload_sheds_instead_of_queueing() {
        let overload = Overload::new(2);
        let first = overload.try_enter().expect("first permit");
        let second = overload.try_enter().expect("second permit");
        assert!(overload.try_enter().is_none());
        drop(first);
        assert_eq!(overload.available(), 1);
        assert!(overload.try_enter().is_some());
        drop(second);
    }
}

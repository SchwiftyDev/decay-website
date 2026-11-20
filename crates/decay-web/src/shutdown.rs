//! Cooperative shutdown.
//!
//! One signal fans out to the HTTP servers, background workers and readiness
//! checks. Readiness flips before listeners close so a load balancer stops
//! sending traffic while in-flight requests finish.
//!
//! @requirements F-24

use tokio::sync::watch;

/// A cloneable shutdown signal.
#[derive(Clone, Debug)]
pub struct Shutdown {
    sender: watch::Sender<bool>,
}

impl Shutdown {
    /// Create a running signal.
    #[must_use]
    pub fn new() -> Self {
        let (sender, _receiver) = watch::channel(false);
        Self { sender }
    }

    /// Begin shutdown. Idempotent.
    pub fn trigger(&self) {
        self.sender.send_replace(true);
    }

    /// Whether shutdown has begun.
    #[must_use]
    pub fn is_shutting_down(&self) -> bool {
        *self.sender.borrow()
    }

    /// Wait until shutdown begins.
    pub async fn wait(&self) {
        let mut receiver = self.sender.subscribe();
        if *receiver.borrow() {
            return;
        }
        while receiver.changed().await.is_ok() {
            if *receiver.borrow() {
                return;
            }
        }
    }

    /// Wait for Ctrl+C and then trigger shutdown.
    pub async fn wait_for_ctrl_c(&self) {
        if tokio::signal::ctrl_c().await.is_ok() {
            tracing::info!("shutdown signal received");
        }
        self.trigger();
    }
}

impl Default for Shutdown {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn f24_shutdown_is_idempotent_and_wakes_waiters() {
        let shutdown = Shutdown::new();
        assert!(!shutdown.is_shutting_down());
        let waiter = shutdown.clone();
        let handle = tokio::spawn(async move { waiter.wait().await });
        shutdown.trigger();
        shutdown.trigger();
        assert!(shutdown.is_shutting_down());
        handle.await.unwrap();
    }
}

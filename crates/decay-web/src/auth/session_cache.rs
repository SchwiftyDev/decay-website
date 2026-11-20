//! Bounded session cache.
//!
//! This is the one up-front cache exception in the design (W10). It is bounded
//! in entries and TTL, and every revocation path clears the relevant entry
//! before touching the store. On another process, revocation propagates within
//! the configured TTL, which the operations runbook states explicitly.
//!
//! @requirements F-04

use std::collections::HashMap;
use std::sync::{Arc, Mutex};

use crate::ids::Pseudonym;
use crate::time::SharedClock;

use super::session::{Session, SessionHash};

#[derive(Clone, Debug)]
struct Entry {
    session: Session,
    cached_at: i64,
}

/// A bounded, TTL-limited cache of live sessions.
#[derive(Debug)]
pub struct SessionCache {
    capacity: usize,
    ttl_secs: i64,
    clock: SharedClock,
    entries: Arc<Mutex<HashMap<SessionHash, Entry>>>,
}

impl SessionCache {
    /// Build a cache. A zero TTL disables caching.
    #[must_use]
    pub fn new(capacity: usize, ttl_secs: i64, clock: SharedClock) -> Self {
        Self {
            capacity,
            ttl_secs,
            clock,
            entries: Arc::new(Mutex::new(HashMap::new())),
        }
    }

    /// Read a live, unexpired entry.
    #[must_use]
    pub fn get(&self, hash: &SessionHash, now: i64) -> Option<Session> {
        if self.ttl_secs <= 0 {
            return None;
        }
        let mut entries = self.entries.lock().ok()?;
        let entry = entries.get(hash)?;
        let fresh = now.saturating_sub(entry.cached_at) < self.ttl_secs;
        if !fresh || !entry.session.is_valid_at(now) {
            entries.remove(hash);
            return None;
        }
        Some(entry.session.clone())
    }

    /// Insert an entry, evicting one oldest entry when the cache is full.
    pub fn insert(&self, hash: SessionHash, session: Session, now: i64) {
        if self.ttl_secs <= 0 || self.capacity == 0 {
            return;
        }
        let Ok(mut entries) = self.entries.lock() else {
            return;
        };
        if entries.len() >= self.capacity
            && !entries.contains_key(&hash)
            && let Some(oldest) = entries
                .iter()
                .min_by_key(|(_, entry)| entry.cached_at)
                .map(|(key, _)| *key)
        {
            entries.remove(&oldest);
        }
        entries.insert(
            hash,
            Entry {
                session,
                cached_at: now,
            },
        );
    }

    /// Remove one entry. Called before the store mutation.
    pub fn remove(&self, hash: &SessionHash) {
        if let Ok(mut entries) = self.entries.lock() {
            entries.remove(hash);
        }
    }

    /// Remove every entry for a subject.
    pub fn remove_subject(&self, subject: &Pseudonym) {
        if let Ok(mut entries) = self.entries.lock() {
            entries.retain(|_, entry| &entry.session.subject != subject);
        }
    }

    /// Remove expired entries.
    pub fn purge(&self) {
        let now = self.clock.unix_secs();
        if let Ok(mut entries) = self.entries.lock() {
            entries.retain(|_, entry| {
                now.saturating_sub(entry.cached_at) < self.ttl_secs
                    && entry.session.is_valid_at(now)
            });
        }
    }

    /// Clear every entry.
    pub fn clear(&self) {
        if let Ok(mut entries) = self.entries.lock() {
            entries.clear();
        }
    }

    /// Current cache size.
    #[must_use]
    pub fn len(&self) -> usize {
        self.entries.lock().map_or(0, |entries| entries.len())
    }

    /// Whether the cache has no live entries.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.purge();
        self.len() == 0
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::auth::session::AuthLevel;
    use crate::time::{Clock, TestClock};

    fn session(subject: &str, expires_at: i64) -> Session {
        Session {
            subject: Pseudonym::parse(subject).unwrap(),
            auth_level: AuthLevel::Authenticated,
            amr: Vec::new(),
            issued_at: 0,
            expires_at,
            revoked_at: None,
        }
    }

    #[test]
    fn ttl_and_capacity_are_bounded() {
        let clock = Arc::new(TestClock::at(1_000));
        let cache = SessionCache::new(2, 10, clock.clone());
        let first = SessionHash::from_bytes([1; 32]);
        let second = SessionHash::from_bytes([2; 32]);
        let third = SessionHash::from_bytes([3; 32]);
        cache.insert(first, session("first", 2_000), 1_000);
        cache.insert(second, session("second", 2_000), 1_001);
        assert_eq!(cache.len(), 2);
        cache.insert(third, session("third", 2_000), 1_002);
        assert_eq!(cache.len(), 2);
        assert!(cache.get(&first, 1_002).is_none());
        clock.advance(12);
        assert!(cache.get(&second, clock.unix_secs()).is_none());
        assert!(cache.is_empty());
    }

    #[test]
    fn removal_by_subject_is_immediate() {
        let clock = Arc::new(TestClock::at(1_000));
        let cache = SessionCache::new(4, 30, clock.clone());
        let hash = SessionHash::from_bytes([7; 32]);
        cache.insert(hash, session("subject", 2_000), 1_000);
        cache.remove_subject(&Pseudonym::parse("subject").unwrap());
        assert!(cache.get(&hash, 1_000).is_none());
    }
}

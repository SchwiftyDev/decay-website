//! Moderation queue.
//!
//! Submitted content starts pending. Only an explicit staff approval can make
//! it public. Rejection, quarantine and withdrawal are terminal for publication
//! until a new submission is made. The queue stores metadata, not creative
//! works; the bytes live in object storage.
//!
//! @requirements F-13

use std::collections::BTreeMap;
use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use uuid::Uuid;

use crate::error::{Error, Result};

/// What kind of surface the item belongs to.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ContentKind {
    /// Profile avatar.
    Avatar,
    /// Game icon or thumbnail.
    GameImage,
    /// Creator biography or description.
    Description,
    /// Anything not classified.
    Other,
}

/// Publication state.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ModerationState {
    /// Awaiting review. Not public.
    Pending,
    /// Explicitly approved. Public.
    Approved,
    /// Rejected. Never public.
    Rejected,
    /// Held for deeper review. Never public.
    Quarantined,
    /// Withdrawn by staff or creator. Never public.
    Withdrawn,
}

impl ModerationState {
    /// Whether this state may be shown publicly.
    #[must_use]
    pub const fn is_public(self) -> bool {
        matches!(self, Self::Approved)
    }
}

/// Bounded reason codes. Free-form reasons are never stored.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ReasonCode {
    /// Meets policy.
    None,
    /// Breaks content policy.
    Policy,
    /// Rights or attribution problem.
    Rights,
    /// Malware or unsafe file.
    Unsafe,
    /// Impersonation.
    Impersonation,
    /// Legal request.
    Legal,
    /// Other reviewed reason.
    Other,
}

impl ReasonCode {
    /// Stable code for logs and audit payloads.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::None => "none",
            Self::Policy => "policy",
            Self::Rights => "rights",
            Self::Unsafe => "unsafe",
            Self::Impersonation => "impersonation",
            Self::Legal => "legal",
            Self::Other => "other",
        }
    }
}

/// A submission.
#[derive(Clone, Debug)]
pub struct Submission {
    /// Queue identity.
    pub id: Uuid,
    /// Content address of the stored bytes.
    pub content_hash: String,
    /// Surface kind.
    pub kind: ContentKind,
    /// Pseudonymous submitter.
    pub submitter: String,
    /// Current state.
    pub state: ModerationState,
    /// Unix seconds.
    pub created_at: i64,
    /// Unix seconds when a decision was made.
    pub decided_at: Option<i64>,
    /// Decision reason.
    pub reason: Option<ReasonCode>,
}

/// A decision.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Decision {
    /// Next state.
    pub state: ModerationState,
    /// Reason code.
    pub reason: ReasonCode,
}

impl Decision {
    /// Approve.
    #[must_use]
    pub const fn approve() -> Self {
        Self {
            state: ModerationState::Approved,
            reason: ReasonCode::None,
        }
    }

    /// Reject.
    #[must_use]
    pub const fn reject(reason: ReasonCode) -> Self {
        Self {
            state: ModerationState::Rejected,
            reason,
        }
    }

    /// Quarantine.
    #[must_use]
    pub const fn quarantine(reason: ReasonCode) -> Self {
        Self {
            state: ModerationState::Quarantined,
            reason,
        }
    }

    /// Withdraw.
    #[must_use]
    pub const fn withdraw(reason: ReasonCode) -> Self {
        Self {
            state: ModerationState::Withdrawn,
            reason,
        }
    }
}

/// Moderation persistence.
#[async_trait]
pub trait ModerationQueue: Send + Sync + std::fmt::Debug {
    /// Add a pending submission.
    async fn submit(
        &self,
        content_hash: String,
        kind: ContentKind,
        submitter: String,
        now: i64,
    ) -> Result<Submission>;
    /// Record a decision for a pending submission.
    async fn decide(&self, id: Uuid, decision: Decision, now: i64) -> Result<Submission>;
    /// Fetch one submission.
    async fn get(&self, id: Uuid) -> Result<Option<Submission>>;
    /// Public items only.
    async fn public(&self) -> Result<Vec<Submission>>;
}

fn validate_submission(content_hash: &str, submitter: &str) -> Result<()> {
    if content_hash.len() < 32
        || content_hash.len() > 128
        || !content_hash
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b':' | b'_' | b'-'))
    {
        return Err(Error::Parse("invalid content hash".to_owned()));
    }
    if submitter.is_empty() || submitter.len() > 64 {
        return Err(Error::Parse("invalid submitter".to_owned()));
    }
    Ok(())
}

/// In-memory queue.
#[derive(Clone, Debug, Default)]
pub struct MemoryModeration {
    items: Arc<Mutex<BTreeMap<Uuid, Submission>>>,
}

impl MemoryModeration {
    /// Empty queue.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    fn lock(&self) -> Result<std::sync::MutexGuard<'_, BTreeMap<Uuid, Submission>>> {
        self.items
            .lock()
            .map_err(|_| Error::Crypto("moderation lock poisoned".to_owned()))
    }
}

#[async_trait]
impl ModerationQueue for MemoryModeration {
    async fn submit(
        &self,
        content_hash: String,
        kind: ContentKind,
        submitter: String,
        now: i64,
    ) -> Result<Submission> {
        validate_submission(&content_hash, &submitter)?;
        let item = Submission {
            id: Uuid::new_v4(),
            content_hash,
            kind,
            submitter,
            state: ModerationState::Pending,
            created_at: now,
            decided_at: None,
            reason: None,
        };
        self.lock()?.insert(item.id, item.clone());
        Ok(item)
    }

    async fn decide(&self, id: Uuid, decision: Decision, now: i64) -> Result<Submission> {
        let mut items = self.lock()?;
        let item = items
            .get_mut(&id)
            .ok_or_else(|| Error::Parse("unknown submission".to_owned()))?;
        if item.state != ModerationState::Pending {
            return Err(Error::Conflict("submission already decided".to_owned()));
        }
        item.state = decision.state;
        item.reason = Some(decision.reason);
        item.decided_at = Some(now);
        Ok(item.clone())
    }

    async fn get(&self, id: Uuid) -> Result<Option<Submission>> {
        Ok(self.lock()?.get(&id).cloned())
    }

    async fn public(&self) -> Result<Vec<Submission>> {
        Ok(self
            .lock()?
            .values()
            .filter(|item| item.state.is_public())
            .cloned()
            .collect())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    async fn pending() -> (MemoryModeration, Submission) {
        let queue = MemoryModeration::new();
        let item = queue
            .submit(
                "blake3:aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa"
                    .to_owned(),
                ContentKind::Avatar,
                "creator_01JABCDEF".to_owned(),
                1_000,
            )
            .await
            .unwrap();
        (queue, item)
    }

    #[tokio::test]
    async fn f13_new_content_is_pending() {
        let (queue, item) = pending().await;
        assert_eq!(item.state, ModerationState::Pending);
        assert!(!item.state.is_public());
        assert!(queue.public().await.unwrap().is_empty());
    }

    #[tokio::test]
    async fn f13_rejected_content_is_never_public() {
        let (queue, item) = pending().await;
        let decided = queue
            .decide(item.id, Decision::reject(ReasonCode::Policy), 1_001)
            .await
            .unwrap();
        assert_eq!(decided.state, ModerationState::Rejected);
        assert!(!decided.state.is_public());
        assert!(queue.public().await.unwrap().is_empty());
        assert!(
            queue
                .decide(item.id, Decision::approve(), 1_002)
                .await
                .is_err()
        );
    }

    #[tokio::test]
    async fn f13_approval_is_explicit_and_public() {
        let (queue, item) = pending().await;
        queue
            .decide(item.id, Decision::approve(), 1_001)
            .await
            .unwrap();
        let public = queue.public().await.unwrap();
        assert_eq!(public.len(), 1);
        assert_eq!(public[0].id, item.id);
    }

    #[tokio::test]
    async fn f13_quarantine_is_private() {
        let (queue, item) = pending().await;
        let decided = queue
            .decide(item.id, Decision::quarantine(ReasonCode::Unsafe), 1_001)
            .await
            .unwrap();
        assert!(!decided.state.is_public());
        assert!(queue.public().await.unwrap().is_empty());
    }
}

//! Account recovery state machine.
//!
//! Recovery can never be weaker than the strongest factor on the account. An
//! email link cannot take over a passkey account. Valuable accounts enter a
//! time lock and notify every channel. Support can begin a flow but cannot set
//! credentials. Completion revokes every session and starts a cooldown on email
//! changes and payouts.
//!
//! Model checking and a support red-team are pre-launch gates; this module is
//! the pure transition core those artifacts target.
//!
//! @requirements F-07

use std::fmt;

use thiserror::Error;

use crate::time::Clock;

/// Factors in ascending strength.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Ord, PartialOrd)]
pub enum Factor {
    /// An email link, on its own.
    Email,
    /// Password plus whatever second factor policy requires.
    Password,
    /// `WebAuthn` passkey.
    Passkey,
    /// Linked parent or guardian channel.
    ParentChannel,
}

/// Account facts that recovery must respect.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct RecoveryContext {
    /// Strongest factor registered on the account.
    pub strongest: Factor,
    /// High-value accounts get a time lock and multi-channel notice.
    pub valuable: bool,
    /// Minors' recovery involves the parent channel.
    pub minor: bool,
    /// Whether a parent channel is linked.
    pub parent_linked: bool,
    /// Seconds a valuable account stays locked after satisfying the factor.
    pub value_lock_secs: i64,
}

/// Observable recovery state.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum RecoveryState {
    /// No recovery in progress.
    Idle,
    /// A flow was requested by a factor.
    Requested {
        /// Request time.
        requested_at: i64,
        /// Factor used to request.
        requested_with: Factor,
    },
    /// The strongest factor was satisfied.
    Verified {
        /// Verification time.
        verified_at: i64,
        /// Factor used.
        verified_with: Factor,
    },
    /// A valuable account is in its time lock.
    CoolingDown {
        /// Time when completion becomes possible.
        until: i64,
        /// Time the factor was verified.
        verified_at: i64,
    },
    /// Recovery completed.
    Completed {
        /// Completion time.
        completed_at: i64,
        /// End of the email-change and payout cooldown.
        cooldown_until: i64,
    },
    /// Recovery was cancelled or revoked.
    Cancelled,
}

/// Events accepted by the machine.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum RecoveryEvent {
    /// Begin a flow with a factor.
    Request(Factor),
    /// Prove a factor.
    Verify(Factor),
    /// Try to finish.
    Complete,
    /// Cancel for any reason.
    Cancel,
}

/// Why a transition was refused.
#[derive(Debug, Eq, Error, PartialEq)]
pub enum RecoveryError {
    /// Event is not valid from the current state.
    #[error("recovery event is not valid in the current state")]
    InvalidState,
    /// The factor is weaker than the account's strongest factor.
    #[error("recovery requires the strongest factor, not {provided:?}")]
    WeakerFactor {
        /// Offered factor.
        provided: Factor,
    },
    /// A minor must use the linked parent channel.
    #[error("minor recovery requires the parent channel")]
    ParentChannelRequired,
    /// No parent channel is linked.
    #[error("no parent channel is linked")]
    ParentChannelMissing,
    /// The time lock has not elapsed.
    #[error("recovery time lock has not elapsed")]
    TimeLockActive,
}

/// Side effects a completed recovery must apply.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct RecoveryOutcome {
    /// Revoke every session on every device.
    pub revoke_all_sessions: bool,
    /// Block email changes and payouts until this Unix time.
    pub cooldown_until: i64,
    /// Notify every registered channel.
    pub notify_all_channels: bool,
}

/// The recovery machine.
#[derive(Clone, Debug)]
pub struct Recovery {
    context: RecoveryContext,
    state: RecoveryState,
    outcome: Option<RecoveryOutcome>,
}

impl Recovery {
    /// Start from idle with account facts.
    #[must_use]
    pub fn new(context: RecoveryContext) -> Self {
        Self {
            context,
            state: RecoveryState::Idle,
            outcome: None,
        }
    }

    /// Current state.
    #[must_use]
    pub const fn state(&self) -> &RecoveryState {
        &self.state
    }

    /// Side effects produced by completion.
    #[must_use]
    pub const fn outcome(&self) -> Option<RecoveryOutcome> {
        self.outcome
    }

    /// Apply an event at a given time.
    pub fn apply(&mut self, event: RecoveryEvent, clock: &dyn Clock) -> Result<(), RecoveryError> {
        let now = clock.unix_secs();
        match (event, &self.state) {
            (RecoveryEvent::Cancel, _) => {
                self.state = RecoveryState::Cancelled;
                Ok(())
            }
            (RecoveryEvent::Request(factor), RecoveryState::Idle) => {
                if self.context.minor && !self.context.parent_linked {
                    return Err(RecoveryError::ParentChannelMissing);
                }
                self.state = RecoveryState::Requested {
                    requested_at: now,
                    requested_with: factor,
                };
                Ok(())
            }
            (
                RecoveryEvent::Verify(factor),
                RecoveryState::Requested { .. } | RecoveryState::Verified { .. },
            ) => self.verify(factor, now),
            (RecoveryEvent::Complete, RecoveryState::Verified { verified_at, .. }) => {
                self.complete(*verified_at, now);
                Ok(())
            }
            (RecoveryEvent::Complete, RecoveryState::CoolingDown { until, verified_at }) => {
                if now < *until {
                    return Err(RecoveryError::TimeLockActive);
                }
                self.complete(*verified_at, now);
                Ok(())
            }
            _ => Err(RecoveryError::InvalidState),
        }
    }

    fn verify(&mut self, factor: Factor, now: i64) -> Result<(), RecoveryError> {
        if self.context.minor && !self.context.parent_linked {
            return Err(RecoveryError::ParentChannelMissing);
        }
        let required = if self.context.minor {
            Factor::ParentChannel
        } else {
            self.context.strongest
        };
        if factor < required {
            return Err(RecoveryError::WeakerFactor { provided: factor });
        }
        if self.context.valuable {
            let until = now.saturating_add(self.context.value_lock_secs.max(0));
            self.state = RecoveryState::CoolingDown {
                until,
                verified_at: now,
            };
        } else {
            self.state = RecoveryState::Verified {
                verified_at: now,
                verified_with: factor,
            };
        }
        Ok(())
    }

    fn complete(&mut self, _verified_at: i64, now: i64) {
        let cooldown_until = now.saturating_add(self.context.value_lock_secs.max(0));
        self.state = RecoveryState::Completed {
            completed_at: now,
            cooldown_until,
        };
        self.outcome = Some(RecoveryOutcome {
            revoke_all_sessions: true,
            cooldown_until,
            notify_all_channels: true,
        });
    }
}

impl fmt::Display for Factor {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(match self {
            Self::Email => "email",
            Self::Password => "password",
            Self::Passkey => "passkey",
            Self::ParentChannel => "parent channel",
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::time::TestClock;

    fn context(strongest: Factor) -> RecoveryContext {
        RecoveryContext {
            strongest,
            valuable: false,
            minor: false,
            parent_linked: false,
            value_lock_secs: 86_400,
        }
    }

    #[test]
    fn f07_email_alone_cannot_take_over_passkey_account() {
        let clock = TestClock::at(1_000);
        let mut recovery = Recovery::new(context(Factor::Passkey));
        recovery
            .apply(RecoveryEvent::Request(Factor::Email), &clock)
            .unwrap();
        assert_eq!(
            recovery.apply(RecoveryEvent::Verify(Factor::Email), &clock),
            Err(RecoveryError::WeakerFactor {
                provided: Factor::Email
            })
        );
        recovery
            .apply(RecoveryEvent::Verify(Factor::Passkey), &clock)
            .unwrap();
        recovery.apply(RecoveryEvent::Complete, &clock).unwrap();
        assert!(recovery.outcome().unwrap().revoke_all_sessions);
    }

    #[test]
    fn f07_recovery_revokes_everything() {
        let clock = TestClock::at(1_000);
        let mut facts = context(Factor::Passkey);
        facts.valuable = true;
        let mut recovery = Recovery::new(facts);
        recovery
            .apply(RecoveryEvent::Request(Factor::Passkey), &clock)
            .unwrap();
        recovery
            .apply(RecoveryEvent::Verify(Factor::Passkey), &clock)
            .unwrap();
        assert_eq!(
            recovery.apply(RecoveryEvent::Complete, &clock),
            Err(RecoveryError::TimeLockActive)
        );
        clock.advance(86_400);
        recovery.apply(RecoveryEvent::Complete, &clock).unwrap();
        let outcome = recovery.outcome().unwrap();
        assert!(outcome.revoke_all_sessions);
        assert!(outcome.notify_all_channels);
        assert_eq!(outcome.cooldown_until, 173_800);
    }

    #[test]
    fn minors_require_the_parent_channel() {
        let clock = TestClock::at(1_000);
        let mut facts = context(Factor::Passkey);
        facts.minor = true;
        let mut recovery = Recovery::new(facts);
        assert_eq!(
            recovery.apply(RecoveryEvent::Request(Factor::Passkey), &clock),
            Err(RecoveryError::ParentChannelMissing)
        );
        facts.parent_linked = true;
        let mut recovery = Recovery::new(facts);
        recovery
            .apply(RecoveryEvent::Request(Factor::Passkey), &clock)
            .unwrap();
        assert_eq!(
            recovery.apply(RecoveryEvent::Verify(Factor::Passkey), &clock),
            Err(RecoveryError::WeakerFactor {
                provided: Factor::Passkey
            })
        );
        recovery
            .apply(RecoveryEvent::Verify(Factor::ParentChannel), &clock)
            .unwrap();
    }
}

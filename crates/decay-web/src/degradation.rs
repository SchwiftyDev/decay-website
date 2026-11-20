//! Degradation ladder and expiring kill switches.
//!
//! The site is never in a running game's path. When dependencies fail, rungs
//! are removed in this order: live counts, browse, dashboards become read-only,
//! then a static page with download, docs and status. Security and money paths
//! fail closed at every rung.
//!
//! @requirements F-18

use std::collections::BTreeMap;

use crate::config::{KillSwitchConfig, SwitchState};
use crate::error::{AppError, Error, Result};
use crate::time::Clock;

/// The current degradation rung.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Mode {
    /// Every implemented surface is available.
    Normal,
    /// Live counts are stale or hidden.
    NoLiveCounts,
    /// Directory browsing is disabled.
    BrowseDisabled,
    /// Dashboards and forms are read-only.
    ReadOnly,
    /// Only static download, docs and status remain.
    StaticOnly,
}

impl Mode {
    /// Whether state-changing requests are accepted.
    #[must_use]
    pub const fn writes_allowed(self) -> bool {
        matches!(self, Self::Normal | Self::NoLiveCounts)
    }

    /// Whether public browse pages are served.
    #[must_use]
    pub const fn browse_allowed(self) -> bool {
        !matches!(
            self,
            Self::BrowseDisabled | Self::ReadOnly | Self::StaticOnly
        )
    }

    /// Fail closed if writes are refused.
    pub fn require_writes(self) -> std::result::Result<(), AppError> {
        if self.writes_allowed() {
            Ok(())
        } else {
            Err(AppError::Unavailable)
        }
    }
}

/// A validated set of time-bounded levers.
#[derive(Clone, Debug)]
pub struct KillSwitches {
    switches: BTreeMap<String, KillSwitch>,
}

#[derive(Clone, Debug)]
struct KillSwitch {
    state: SwitchState,
    expires_at_unix: i64,
}

impl KillSwitches {
    /// Build from configuration. Expired switches are rejected by config.
    pub fn from_config(configs: &[KillSwitchConfig], now_unix: i64) -> Result<Self> {
        let mut switches = BTreeMap::new();
        for config in configs {
            if config.expires_at_unix <= now_unix {
                return Err(Error::Config(format!(
                    "kill switch {} is expired",
                    config.name
                )));
            }
            switches.insert(
                config.name.clone(),
                KillSwitch {
                    state: config.state,
                    expires_at_unix: config.expires_at_unix,
                },
            );
        }
        Ok(Self { switches })
    }

    /// Whether a named lever is on. Expired levers are ignored, not extended.
    #[must_use]
    pub fn is_on(&self, name: &str, now_unix: i64) -> bool {
        self.switches.get(name).is_some_and(|switch| {
            switch.state == SwitchState::On && now_unix < switch.expires_at_unix
        })
    }

    /// Whether a named lever is off. Expired levers are ignored.
    #[must_use]
    pub fn is_off(&self, name: &str, now_unix: i64) -> bool {
        self.switches.get(name).is_some_and(|switch| {
            switch.state == SwitchState::Off && now_unix < switch.expires_at_unix
        })
    }

    /// Current rung implied by the levers.
    #[must_use]
    pub fn mode(&self, clock: &dyn Clock) -> Mode {
        let now = clock.unix_secs();
        if self.is_off("static_only", now) {
            Mode::StaticOnly
        } else if self.is_off("read_only", now) {
            Mode::ReadOnly
        } else if self.is_off("browse", now) {
            Mode::BrowseDisabled
        } else if self.is_off("live_counts", now) {
            Mode::NoLiveCounts
        } else {
            Mode::Normal
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::time::TestClock;

    fn switches() -> KillSwitches {
        KillSwitches::from_config(
            &[
                KillSwitchConfig {
                    name: "read_only".to_owned(),
                    state: SwitchState::Off,
                    expires_at_unix: 2_000,
                },
                KillSwitchConfig {
                    name: "static_only".to_owned(),
                    state: SwitchState::Off,
                    expires_at_unix: 1_500,
                },
            ],
            1_000,
        )
        .unwrap()
    }

    #[test]
    fn f18_static_only_refuses_writes() {
        let clock = TestClock::at(1_200);
        assert_eq!(switches().mode(&clock), Mode::StaticOnly);
        assert!(!Mode::StaticOnly.writes_allowed());
        assert!(!Mode::StaticOnly.browse_allowed());
        assert!(Mode::StaticOnly.require_writes().is_err());
        assert!(Mode::Normal.require_writes().is_ok());
    }

    #[test]
    fn f18_expired_lever_is_ignored() {
        let clock = TestClock::at(1_600);
        assert_eq!(switches().mode(&clock), Mode::ReadOnly);
        clock.advance(1_000);
        assert_eq!(switches().mode(&clock), Mode::Normal);
        assert!(!switches().is_off("static_only", clock.unix_secs()));
    }
}

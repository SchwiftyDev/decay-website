//! Shard-day analytics: the bundle the shard uploads, the rollup it becomes, and the quota that bounds it (A6).
//!
//! A shard emits segments during the day and consolidates them to **one bundle per shard-day at finalize**, so the
//! object count is `shards × retention days` rather than hours × shards × days. The rollup is computed here from the
//! raw events, not from a count the client asserts: playtime is tick time divided by the declared tick rate, a session
//! with a start and no end is a crash, and the median is taken over ended sessions.
//!
//! Nothing here reads R2 or a clock. The transport and the scheduler are separate concerns, which is what lets the
//! arithmetic be tested against a deliberately awkward day.
//!
//! @requirements F-12

use std::collections::BTreeMap;
use std::fmt;

use serde::Deserialize;

use crate::data::analytics::Daily;
use crate::error::{Error, Result};

/// Largest segment a shard may present, before consolidation.
pub const MAX_SEGMENT_BYTES: usize = 4 * 1_048_576;
/// Largest number of events one bundle may hold.
pub const MAX_EVENTS: usize = 1_000_000;
/// Fastest tick rate a shard may declare, matching the catalogue.
pub const MAX_TICK_HZ: u32 = 240;

/// One raw analytics event, as the shard writes it.
#[derive(Clone, Debug, Eq, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Event {
    /// What happened.
    pub kind: EventKind,
    /// Per-experience `player_id`, never an account id or a pseudonym.
    pub player: String,
    /// Shard-observed time in milliseconds.
    pub at_ms: i64,
    /// Ticks the session ran, on an end event.
    #[serde(default)]
    pub ticks: i64,
    /// Tick rate the ticks were counted at.
    #[serde(default)]
    pub tick_hz: u32,
}

/// The closed event vocabulary.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum EventKind {
    /// A session began.
    SessionStart,
    /// A session ended normally.
    SessionEnd,
    /// A join was refused.
    Refusal,
}

/// One uploaded segment.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Segment {
    /// Upload order within the shard-day.
    pub seq: u32,
    /// The JSONL bytes.
    pub bytes: Vec<u8>,
}

/// Parse one JSONL segment, refusing a malformed line instead of skipping it.
pub fn parse_segment(bytes: &[u8]) -> Result<Vec<Event>> {
    if bytes.is_empty() {
        return Err(Error::Parse("analytics segment is empty".to_owned()));
    }
    if bytes.len() > MAX_SEGMENT_BYTES {
        return Err(Error::Parse(format!(
            "analytics segment is {} bytes; the ceiling is {MAX_SEGMENT_BYTES}",
            bytes.len()
        )));
    }
    let text = std::str::from_utf8(bytes)
        .map_err(|_| Error::Parse("analytics segment is not UTF-8".to_owned()))?;
    let mut events = Vec::new();
    for (number, line) in text.lines().enumerate() {
        if line.trim().is_empty() {
            continue;
        }
        let event: Event = serde_json::from_str(line).map_err(|error| {
            Error::Parse(format!(
                "analytics line {} is not an event: {error}",
                number + 1
            ))
        })?;
        validate(&event)?;
        events.push(event);
        if events.len() > MAX_EVENTS {
            return Err(Error::Parse(format!(
                "analytics segment holds more than {MAX_EVENTS} events"
            )));
        }
    }
    if events.is_empty() {
        return Err(Error::Parse("analytics segment holds no events".to_owned()));
    }
    Ok(events)
}

fn validate(event: &Event) -> Result<()> {
    if event.player.is_empty() || event.player.chars().count() > 64 {
        return Err(Error::Parse(
            "analytics player id must be 1 to 64 characters".to_owned(),
        ));
    }
    if event.at_ms < 0 {
        return Err(Error::Parse(
            "analytics time must not be negative".to_owned(),
        ));
    }
    if event.kind == EventKind::SessionEnd {
        if event.ticks < 0 {
            return Err(Error::Parse(
                "analytics ticks must not be negative".to_owned(),
            ));
        }
        if event.tick_hz == 0 || event.tick_hz > MAX_TICK_HZ {
            return Err(Error::Parse(format!(
                "analytics tick rate must be 1 to {MAX_TICK_HZ}"
            )));
        }
    }
    Ok(())
}

/// Consolidate a shard-day's segments, in upload order, refusing a duplicate sequence.
pub fn consolidate(segments: &[Segment]) -> Result<Vec<Event>> {
    let mut ordered = segments.to_vec();
    ordered.sort_by_key(|segment| segment.seq);
    for pair in ordered.windows(2) {
        if pair[0].seq == pair[1].seq {
            return Err(Error::Parse(format!(
                "analytics segment {} was uploaded twice",
                pair[0].seq
            )));
        }
    }
    let mut events = Vec::new();
    for segment in &ordered {
        events.extend(parse_segment(&segment.bytes)?);
        if events.len() > MAX_EVENTS {
            return Err(Error::Parse(format!(
                "analytics bundle holds more than {MAX_EVENTS} events"
            )));
        }
    }
    Ok(events)
}

/// Roll one day's events into the row a dashboard reads.
///
/// `day` is days since the Unix epoch; the shard's clock only orders events inside the day, it never moves the row.
#[must_use]
pub fn rollup(day: i64, events: &[Event]) -> Daily {
    let mut order: Vec<&Event> = events.iter().collect();
    order.sort_by_key(|event| {
        let rank = match event.kind {
            EventKind::SessionEnd => 0,
            EventKind::SessionStart => 1,
            EventKind::Refusal => 2,
        };
        (event.at_ms, rank)
    });

    let mut daily = Daily {
        day,
        ..Daily::default()
    };
    let mut players = std::collections::BTreeSet::new();
    let mut open: BTreeMap<&str, i64> = BTreeMap::new();
    let mut durations: Vec<i64> = Vec::new();
    let mut live = 0_i64;

    for event in order {
        match event.kind {
            EventKind::SessionStart => {
                daily.sessions = daily.sessions.saturating_add(1);
                players.insert(event.player.as_str());
                live = live.saturating_add(1);
                daily.peak = daily.peak.max(live);
                open.insert(event.player.as_str(), event.at_ms);
            }
            EventKind::SessionEnd => {
                if let Some(started) = open.remove(event.player.as_str()) {
                    live = live.saturating_sub(1);
                    // A session that ended before it started is malformed data, not negative playtime.
                    if event.at_ms >= started {
                        durations.push(event.at_ms.saturating_sub(started));
                    }
                }
                let elapsed = event
                    .ticks
                    .saturating_mul(1_000)
                    .div_euclid(i64::from(event.tick_hz));
                daily.playtime_ms = daily.playtime_ms.saturating_add(elapsed);
            }
            EventKind::Refusal => {
                daily.refusals = daily.refusals.saturating_add(1);
            }
        }
    }

    // A start with no end by the bundle's cutoff is a crash: a shard that dies cannot report its own death.
    daily.crashes = i64::try_from(open.len()).unwrap_or(i64::MAX);
    daily.players = i64::try_from(players.len()).unwrap_or(i64::MAX);
    durations.sort_unstable();
    if let Some(middle) = durations.get(durations.len() / 2) {
        daily.median_ms = *middle;
    }
    daily
}

/// The ingest ceiling for one metric.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Quota {
    /// Bytes one shard may hold.
    pub shard_bytes: i64,
    /// Bytes one owner's shards may hold.
    pub owner_bytes: i64,
    /// Bytes one experience may hold.
    pub experience_bytes: i64,
    /// Bytes every experience may hold together.
    pub global_bytes: i64,
}

/// What is already held, in the same four units.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct QuotaUsage {
    /// Current shard bytes.
    pub shard: i64,
    /// Current owner bytes.
    pub owner: i64,
    /// Current experience bytes.
    pub experience: i64,
    /// Current global bytes.
    pub global: i64,
}

/// Which ceiling a batch would cross, with the numbers its sentence states.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum QuotaRefusal {
    /// The shard's own ceiling.
    Shard {
        /// Held, including this batch.
        used: i64,
        /// The ceiling.
        limit: i64,
    },
    /// The owner's ceiling.
    Owner {
        /// Held, including this batch.
        used: i64,
        /// The ceiling.
        limit: i64,
    },
    /// The experience's ceiling.
    Experience {
        /// Held, including this batch.
        used: i64,
        /// The ceiling.
        limit: i64,
    },
    /// The platform's ceiling.
    Global {
        /// Held, including this batch.
        used: i64,
        /// The ceiling.
        limit: i64,
    },
}

impl fmt::Display for QuotaRefusal {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        let (name, used, limit) = match *self {
            Self::Shard { used, limit } => ("shard analytics", used, limit),
            Self::Owner { used, limit } => ("owner analytics", used, limit),
            Self::Experience { used, limit } => ("experience analytics", used, limit),
            Self::Global { used, limit } => ("global analytics", used, limit),
        };
        write!(
            formatter,
            "{name} would reach {used} bytes of {limit}; the batch is dropped rather than buffered"
        )
    }
}

/// Admit a bundle of `bytes`, checking every ceiling before accepting any of it.
pub fn admit_quota(
    quota: &Quota,
    usage: &QuotaUsage,
    bytes: i64,
) -> std::result::Result<(), QuotaRefusal> {
    if bytes < 0 {
        return Err(QuotaRefusal::Global {
            used: usage.global,
            limit: quota.global_bytes,
        });
    }
    let checks = [
        (
            usage.shard.saturating_add(bytes),
            quota.shard_bytes,
            QuotaRefusal::Shard {
                used: usage.shard.saturating_add(bytes),
                limit: quota.shard_bytes,
            },
        ),
        (
            usage.owner.saturating_add(bytes),
            quota.owner_bytes,
            QuotaRefusal::Owner {
                used: usage.owner.saturating_add(bytes),
                limit: quota.owner_bytes,
            },
        ),
        (
            usage.experience.saturating_add(bytes),
            quota.experience_bytes,
            QuotaRefusal::Experience {
                used: usage.experience.saturating_add(bytes),
                limit: quota.experience_bytes,
            },
        ),
        (
            usage.global.saturating_add(bytes),
            quota.global_bytes,
            QuotaRefusal::Global {
                used: usage.global.saturating_add(bytes),
                limit: quota.global_bytes,
            },
        ),
    ];
    for (used, limit, refusal) in checks {
        if used > limit {
            return Err(refusal);
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn start(player: &str, at_ms: i64) -> Event {
        Event {
            kind: EventKind::SessionStart,
            player: player.to_owned(),
            at_ms,
            ticks: 0,
            tick_hz: 0,
        }
    }

    fn end(player: &str, at_ms: i64, seconds: i64) -> Event {
        Event {
            kind: EventKind::SessionEnd,
            player: player.to_owned(),
            at_ms,
            ticks: seconds.saturating_mul(60),
            tick_hz: 60,
        }
    }

    fn line(event: &Event) -> String {
        match event.kind {
            EventKind::SessionStart => format!(
                "{{\"kind\":\"session_start\",\"player\":\"{}\",\"at_ms\":{}}}",
                event.player, event.at_ms
            ),
            EventKind::SessionEnd => format!(
                "{{\"kind\":\"session_end\",\"player\":\"{}\",\"at_ms\":{},\"ticks\":{},\"tick_hz\":{}}}",
                event.player, event.at_ms, event.ticks, event.tick_hz
            ),
            EventKind::Refusal => format!(
                "{{\"kind\":\"refusal\",\"player\":\"{}\",\"at_ms\":{}}}",
                event.player, event.at_ms
            ),
        }
    }

    #[test]
    fn f12_a_rollup_counts_ticks_players_crashes_and_the_median() {
        let events = vec![
            start("a", 0),
            start("b", 100),
            end("a", 3_000, 2),
            Event {
                kind: EventKind::Refusal,
                player: "c".to_owned(),
                at_ms: 4_000,
                ticks: 0,
                tick_hz: 0,
            },
        ];
        let daily = rollup(7, &events);
        assert_eq!(daily.day, 7);
        assert_eq!(daily.sessions, 2);
        assert_eq!(daily.players, 2);
        assert_eq!(daily.refusals, 1);
        assert_eq!(daily.crashes, 1, "b has no end in this bundle");
        assert_eq!(daily.playtime_ms, 2_000, "120 ticks at 60 Hz");
        assert_eq!(daily.median_ms, 3_000);
        assert_eq!(daily.peak, 2);
    }

    #[test]
    fn f12_segments_consolidate_in_upload_order_and_a_duplicate_is_refused() {
        let first = Segment {
            seq: 1,
            bytes: format!("{}\n", line(&start("a", 0))).into_bytes(),
        };
        let second = Segment {
            seq: 2,
            bytes: format!("{}\n", line(&end("a", 1_000, 1))).into_bytes(),
        };
        let events = consolidate(&[second.clone(), first.clone()]).expect("bundle");
        assert_eq!(events.len(), 2);
        assert_eq!(events[0], start("a", 0));

        let duplicate = Segment { seq: 1, ..second };
        assert!(consolidate(&[first, duplicate]).is_err());
    }

    #[test]
    fn f12_a_malformed_or_empty_batch_is_refused_rather_than_partly_read() {
        assert!(parse_segment(b"").is_err());
        assert!(parse_segment(b"{\"kind\":\"session_start\"}\n").is_err());
        assert!(
            parse_segment(
                b"{\"kind\":\"session_start\",\"player\":\"a\",\"at_ms\":0,\"extra\":1}\n"
            )
            .is_err(),
            "an unknown field is refused"
        );
        assert!(
            parse_segment(b"{\"kind\":\"session_end\",\"player\":\"a\",\"at_ms\":1,\"ticks\":1,\"tick_hz\":0}\n")
                .is_err()
        );
    }

    #[test]
    fn f12_the_rollup_reproduces_from_raw_bytes_whatever_the_segment_order() {
        let day = [
            start("a", 0),
            start("b", 10),
            end("a", 5_000, 3),
            end("b", 7_000, 4),
        ];
        let forward = day
            .iter()
            .enumerate()
            .map(|(index, event)| Segment {
                seq: u32::try_from(index).unwrap_or(0),
                bytes: format!("{}\n", line(event)).into_bytes(),
            })
            .collect::<Vec<_>>();
        let mut backward = forward.clone();
        backward.reverse();
        assert_eq!(
            rollup(1, &consolidate(&forward).expect("forward")),
            rollup(1, &consolidate(&backward).expect("backward"))
        );
    }

    #[test]
    fn f12_every_quota_metric_is_checked_before_the_batch_is_accepted() {
        let quota = Quota {
            shard_bytes: 1_000,
            owner_bytes: 5_000,
            experience_bytes: 8_000,
            global_bytes: 100_000,
        };
        let usage = QuotaUsage {
            shard: 900,
            owner: 0,
            experience: 0,
            global: 0,
        };
        assert!(matches!(
            admit_quota(&quota, &usage, 101),
            Err(QuotaRefusal::Shard { .. })
        ));
        assert!(admit_quota(&quota, &usage, 100).is_ok());
        let usage = QuotaUsage {
            shard: 0,
            owner: 4_950,
            experience: 0,
            global: 0,
        };
        assert!(matches!(
            admit_quota(&quota, &usage, 51),
            Err(QuotaRefusal::Owner { .. })
        ));
    }
}

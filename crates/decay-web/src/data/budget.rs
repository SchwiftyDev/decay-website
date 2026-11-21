//! The budget gate: one counter per Cloudflare free-tier line (D44).
//!
//! The allowance table is `spec/cloudflare.toml`, the same file
//! `scripts/cloudflare_guard.py` validates, so lifting a limit is one number and
//! never a code change. Admission is a single `SELECT budget_admit(...)`, which
//! claims against the row under a lock: two requests cannot both see room for the
//! last unit, and a refusal keeps the window blocked until it resets.
//!
//! The gate is not a degradation rung. [`crate::degradation::Mode`] refuses every
//! write at once; a metric at its `restrict` tier must still serve reads and let
//! an unchanged republish through, so callers ask this gate per capability and
//! carry the returned sentence.
//!
//! @requirements F-09, F-18

use std::collections::BTreeMap;
use std::path::Path;
use std::sync::Arc;

use sqlx::PgPool;

use crate::error::{Error, Result};

/// Every line the gate meters, in the order the monthly report prints them.
pub const REQUIRED_METRICS: [&str; 10] = [
    "r2_storage_bytes",
    "r2_class_a_operations",
    "r2_class_b_operations",
    "worker_requests_per_day",
    "kv_reads_per_day",
    "kv_writes_per_day",
    "d1_reads_per_day",
    "d1_writes_per_day",
    "d1_storage_bytes",
    "pages_builds_per_month",
];

/// The three tier names, in ascending order.
const TIER_KEYS: [&str; 3] = ["warn", "restrict", "block"];

/// One line's absolute tiers, already multiplied out.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Line {
    /// The free allowance itself.
    pub limit: i64,
    /// Alert only.
    pub warn: i64,
    /// Growth stops; reads keep being served.
    pub restrict: i64,
    /// Every write on this metric is refused until the window resets.
    pub block: i64,
}

/// The allowance table, resolved once at startup.
#[derive(Clone, Debug)]
pub struct BudgetTable {
    lines: BTreeMap<String, Line>,
}

impl BudgetTable {
    /// Read and validate the table. A malformed table is a refusal to start.
    pub fn load(path: &Path) -> Result<Self> {
        let text = std::fs::read_to_string(path).map_err(|error| {
            Error::Config(format!(
                "cannot read budget table {}: {error}",
                path.display()
            ))
        })?;
        Self::parse(&text).map_err(|error| match error {
            Error::Config(detail) => Error::Config(format!("{}: {detail}", path.display())),
            other => other,
        })
    }

    /// Validate the table text. Fractions must ascend and stay below 1.0, and a
    /// line the gate meters must be present, so a typo cannot put the account
    /// over a free line.
    #[allow(
        clippy::cast_precision_loss,
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss
    )]
    pub fn parse(text: &str) -> Result<Self> {
        let document: toml::Value = toml::from_str(text)
            .map_err(|error| Error::Config(format!("invalid budget TOML: {error}")))?;
        let free = document
            .get("free_tier")
            .and_then(toml::Value::as_table)
            .ok_or_else(|| Error::Config("[free_tier] is missing".to_owned()))?;
        let tiers = document.get("tiers").and_then(toml::Value::as_table);

        let mut defaults = [0.0_f64; 3];
        for (index, key) in TIER_KEYS.iter().enumerate() {
            let value = tiers
                .and_then(|table| table.get(*key))
                .and_then(toml::Value::as_float)
                .ok_or_else(|| Error::Config(format!("[tiers] needs {key}")))?;
            defaults[index] = value;
        }
        check_fractions(&defaults, "tiers")?;

        let mut lines = BTreeMap::new();
        for metric in REQUIRED_METRICS {
            let limit = free
                .get(metric)
                .and_then(toml::Value::as_integer)
                .ok_or_else(|| Error::Config(format!("free_tier.{metric} is missing")))?;
            if limit <= 0 {
                return Err(Error::Config(format!(
                    "free_tier.{metric} is {limit}; a line must be positive"
                )));
            }

            let mut fractions = defaults;
            if let Some(override_table) = tiers
                .and_then(|table| table.get(metric))
                .and_then(toml::Value::as_table)
            {
                for (index, key) in TIER_KEYS.iter().enumerate() {
                    if let Some(value) = override_table.get(*key).and_then(toml::Value::as_float) {
                        fractions[index] = value;
                    }
                }
                check_fractions(&fractions, metric)?;
            }

            let scale = limit as f64;
            lines.insert(
                metric.to_owned(),
                Line {
                    limit,
                    warn: (scale * fractions[0]) as i64,
                    restrict: (scale * fractions[1]) as i64,
                    block: (scale * fractions[2]) as i64,
                },
            );
        }

        Ok(Self { lines })
    }

    /// One metric's tiers, if the table states it.
    #[must_use]
    pub fn line(&self, metric: &str) -> Option<Line> {
        self.lines.get(metric).copied()
    }

    /// Every line, in report order.
    #[must_use]
    pub fn lines(&self) -> &BTreeMap<String, Line> {
        &self.lines
    }

    /// The cap a write on this metric is admitted against.
    pub fn block_cap(&self, metric: &str) -> Result<i64> {
        self.line(metric)
            .map(|line| line.block)
            .ok_or_else(|| Error::Config(format!("no budget line for metric {metric}")))
    }
}

fn check_fractions(fractions: &[f64; 3], what: &str) -> Result<()> {
    let ascending = fractions[0] > 0.0
        && fractions[0] < fractions[1]
        && fractions[1] < fractions[2]
        && fractions[2] < 1.0;
    if ascending {
        Ok(())
    } else {
        Err(Error::Config(format!(
            "{what} tiers are {fractions:?}; they must ascend and stay below 1.0"
        )))
    }
}

/// The answer a write path carries.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum Verdict {
    /// The units were claimed; settle or release them when the work ends.
    Admitted,
    /// The window is at its cap. The sentence names the metric and the cap.
    Blocked {
        /// The metric that refused.
        metric: String,
        /// Its `block` cap in the metric's own units.
        cap: i64,
        /// When the window that refused starts, in unix seconds.
        window_start: i64,
    },
}

impl Verdict {
    /// Whether the write may proceed.
    #[must_use]
    pub const fn admitted(&self) -> bool {
        matches!(self, Self::Admitted)
    }

    /// The refusal sentence, in the metric's own units (D44).
    #[must_use]
    pub fn sentence(&self) -> Option<String> {
        match self {
            Self::Admitted => None,
            Self::Blocked {
                metric,
                cap,
                window_start,
            } => Some(format!(
                "{metric} is at {cap} for the window starting {window_start}; this write needs \
                 units it cannot have until the window resets"
            )),
        }
    }
}

/// The gate bound to a pool and one table.
#[derive(Clone, Debug)]
pub struct Budget {
    pool: PgPool,
    table: Arc<BudgetTable>,
}

impl Budget {
    /// Bind the gate.
    #[must_use]
    pub fn new(pool: PgPool, table: Arc<BudgetTable>) -> Self {
        Self { pool, table }
    }

    /// The table in force.
    #[must_use]
    pub fn table(&self) -> &BudgetTable {
        &self.table
    }

    /// Claim `units` against `metric` for the window containing `now_unix`.
    pub async fn admit(&self, metric: &str, units: i64, now_unix: i64) -> Result<Verdict> {
        self.admit_in_window(metric, units, window_for(metric, now_unix), now_unix)
            .await
    }

    /// Claim against an explicit window, for a caller retrying inside one.
    pub async fn admit_in_window(
        &self,
        metric: &str,
        units: i64,
        window_start: i64,
        now_unix: i64,
    ) -> Result<Verdict> {
        let cap = self.table.block_cap(metric)?;
        let verdict: String = sqlx::query_scalar("SELECT budget_admit($1, $2, $3, $4, $5)")
            .bind(metric)
            .bind(units)
            .bind(cap)
            .bind(window_start)
            .bind(now_unix)
            .fetch_one(&self.pool)
            .await?;
        if verdict == "admitted" {
            Ok(Verdict::Admitted)
        } else {
            Ok(Verdict::Blocked {
                metric: metric.to_owned(),
                cap,
                window_start,
            })
        }
    }

    /// Move a claim into `used`.
    pub async fn settle(&self, metric: &str, units: i64, window_start: i64) -> Result<()> {
        sqlx::query("SELECT budget_settle($1, $2, $3)")
            .bind(metric)
            .bind(units)
            .bind(window_start)
            .execute(&self.pool)
            .await?;
        Ok(())
    }

    /// Return an unspent tail.
    pub async fn release(&self, metric: &str, units: i64, window_start: i64) -> Result<()> {
        sqlx::query("SELECT budget_release($1, $2, $3)")
            .bind(metric)
            .bind(units)
            .bind(window_start)
            .execute(&self.pool)
            .await?;
        Ok(())
    }
}

/// The window a metric resets on: days for `*_per_day`, calendar months otherwise.
#[must_use]
pub fn window_for(metric: &str, now_unix: i64) -> i64 {
    if metric.ends_with("_per_day") {
        day_window(now_unix)
    } else {
        month_window(now_unix)
    }
}

fn day_window(now_unix: i64) -> i64 {
    now_unix.div_euclid(86_400) * 86_400
}

fn month_window(now_unix: i64) -> i64 {
    let days = now_unix.div_euclid(86_400);
    let (year, month, _) = civil_from_days(days);
    days_from_civil(year, month, 1) * 86_400
}

// Howard Hinnant's civil-date algorithms: no dependency, and identical results
// to a date library for every instant a unix timestamp can name.
fn civil_from_days(days: i64) -> (i64, i64, i64) {
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1_460 + doe / 36_524 - doe / 146_096) / 365;
    let year = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = if month <= 2 { year + 1 } else { year };
    (year, month, day)
}

fn days_from_civil(year: i64, month: i64, day: i64) -> i64 {
    let year = if month <= 2 { year - 1 } else { year };
    let era = year.div_euclid(400);
    let yoe = year - era * 400;
    let mp = if month > 2 { month - 3 } else { month + 9 };
    let doy = (153 * mp + 2) / 5 + day - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe - 719_468
}

#[cfg(test)]
mod tests {
    use super::*;

    const SPEC: &str = r"
[free_tier]
r2_storage_bytes = 10_000_000_000
r2_class_a_operations = 1_000_000
r2_class_b_operations = 10_000_000
worker_requests_per_day = 100_000
kv_reads_per_day = 100_000
kv_writes_per_day = 1_000
d1_reads_per_day = 5_000_000
d1_writes_per_day = 100_000
d1_storage_bytes = 5_000_000_000
pages_builds_per_month = 500

[tiers]
warn = 0.50
restrict = 0.70
block = 0.80
";

    #[test]
    fn f09_tiers_multiply_out_like_the_guard() {
        let table = BudgetTable::parse(SPEC).unwrap();
        assert_eq!(
            table.line("r2_storage_bytes"),
            Some(Line {
                limit: 10_000_000_000,
                warn: 5_000_000_000,
                restrict: 7_000_000_000,
                block: 8_000_000_000,
            })
        );
        assert_eq!(table.block_cap("worker_requests_per_day").unwrap(), 80_000);
        assert_eq!(table.block_cap("kv_writes_per_day").unwrap(), 800);
        assert_eq!(table.block_cap("pages_builds_per_month").unwrap(), 400);
        assert_eq!(table.lines().len(), REQUIRED_METRICS.len());
    }

    #[test]
    fn f09_an_ascending_table_is_refused() {
        let broken = SPEC.replace("block = 0.80", "block = 0.60");
        let error = BudgetTable::parse(&broken).unwrap_err();
        assert!(format!("{error}").contains("must ascend"));
    }

    #[test]
    fn f09_a_missing_line_is_refused() {
        let broken = SPEC.replace("pages_builds_per_month = 500", "");
        let error = BudgetTable::parse(&broken).unwrap_err();
        assert!(format!("{error}").contains("pages_builds_per_month"));
    }

    #[test]
    fn f09_a_metric_override_wins() {
        let overridden = format!(
            "{SPEC}\n[tiers.r2_class_b_operations]\nwarn = 0.50\nrestrict = 0.60\nblock = 0.70\n"
        );
        let table = BudgetTable::parse(&overridden).unwrap();
        assert_eq!(table.block_cap("r2_class_b_operations").unwrap(), 7_000_000);
        assert_eq!(table.block_cap("r2_class_a_operations").unwrap(), 800_000);
    }

    #[test]
    fn f09_day_and_month_windows_are_calendar_cuts() {
        // 2026-11-21T12:00:00Z
        let noon = 1_795_262_400;
        assert_eq!(window_for("worker_requests_per_day", noon), 1_795_219_200);
        // 2026-11-01T00:00:00Z
        assert_eq!(window_for("r2_storage_bytes", noon), 1_793_491_200);
        assert_eq!(civil_from_days(0), (1970, 1, 1));
        assert_eq!(days_from_civil(1970, 1, 1), 0);
    }

    #[test]
    fn f09_a_blocked_verdict_names_the_metric_and_cap() {
        let verdict = Verdict::Blocked {
            metric: "r2_storage_bytes".to_owned(),
            cap: 8_000_000_000,
            window_start: 1_793_491_200,
        };
        assert!(!verdict.admitted());
        let sentence = verdict.sentence().unwrap();
        assert!(sentence.contains("r2_storage_bytes"));
        assert!(sentence.contains("8000000000"));
    }
}

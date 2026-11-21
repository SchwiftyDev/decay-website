//! The storage ledger: reservation before bytes (A7, D8).
//!
//! Two layers, one set of numbers. [`plan`] is the arithmetic and lives here so a lane can test every ceiling
//! without a database; `storage_reserve` in `0003_storage.sql` re-checks the same numbers under the account's
//! row lock, because a snapshot of usage is a race and the reservation must be taken atomically. The SQL takes
//! the limits as arguments rather than holding its own copy, so D8's ceilings have exactly one source.
//!
//! What is stored is a document and a cover, never a creator asset: an asset is a reference the creator hosts
//! (D39), which is why the per-object ceiling is 4 MiB and the account ceiling is 64 MiB rather than gigabytes.
//!
//! @requirements F-09, F-23

use sqlx::PgPool;
use uuid::Uuid;

use crate::error::Result;

/// One mebibyte, in bytes. The ceilings are stated in MiB everywhere a person reads them.
pub const MIB: i64 = 1_048_576;

/// The ceiling for an account that has left the ramp.
pub const ACCOUNT_LIMIT_LIFTED: i64 = 64 * MIB;
/// The ceiling for a new account: two retained document versions and room to work.
pub const ACCOUNT_LIMIT_RAMPED: i64 = 16 * MIB;
/// One experience's ceiling: two retained documents, the manifest and a cover.
pub const EXPERIENCE_LIMIT: i64 = 8 * MIB;
/// One object's ceiling. A document is text; anything larger is a bug or an asset that should be a reference.
pub const OBJECT_LIMIT: i64 = 4 * MIB;
/// Object count per experience, which bounds the catalogue's Class A operations as much as its bytes.
pub const MAX_OBJECTS_PER_EXPERIENCE: i64 = 2_000;
/// Experiences per account. Twenty is a working catalogue, not a warehouse.
pub const MAX_EXPERIENCES_PER_ACCOUNT: i64 = 20;
/// How long a new account stays on the 16 MiB ramp with no publish.
pub const RAMP_SECONDS: i64 = 7 * 86_400;
/// How long retired bytes stay reclaimable, so a mistaken delete is recoverable.
pub const RECLAIM_SECONDS: i64 = 7 * 86_400;

/// The ceilings in force for one account.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Limits {
    /// Account total.
    pub account: i64,
    /// One experience's total.
    pub experience: i64,
    /// One object.
    pub object: i64,
    /// Objects per experience.
    pub max_objects: i64,
    /// Experiences per account.
    pub max_experiences: i64,
}

impl Limits {
    /// The ceilings for an account that is, or is not, still on the ramp.
    #[must_use]
    pub const fn for_account(on_ramp: bool) -> Self {
        Self {
            account: if on_ramp {
                ACCOUNT_LIMIT_RAMPED
            } else {
                ACCOUNT_LIMIT_LIFTED
            },
            experience: EXPERIENCE_LIMIT,
            object: OBJECT_LIMIT,
            max_objects: MAX_OBJECTS_PER_EXPERIENCE,
            max_experiences: MAX_EXPERIENCES_PER_ACCOUNT,
        }
    }
}

/// Whether an account is still on the 16 MiB ramp.
///
/// Two ways off it, both D8's: a moderated publish (the account has shown it is a creator, not a script), or
/// seven days of existence (the account is not a burst of fresh aliases).
#[must_use]
pub const fn on_ramp(created_at: i64, first_publish_at: Option<i64>, now: i64) -> bool {
    first_publish_at.is_none() && now < created_at.saturating_add(RAMP_SECONDS)
}

/// What the ledger already holds, for one account and one experience.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct Usage {
    /// Committed bytes across every experience of the account.
    pub account_committed: i64,
    /// Live reservations across the account.
    pub account_reserved: i64,
    /// Committed bytes for this experience.
    pub experience_committed: i64,
    /// Live reservations for this experience.
    pub experience_reserved: i64,
    /// Objects this experience already stores.
    pub experience_objects: i64,
    /// Experiences this account already has.
    pub account_experiences: i64,
    /// Whether this experience already stores this hash, which makes the upload free.
    pub object_present: bool,
}

/// One object a publisher wants to store.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Claim<'a> {
    /// The experience's handle, which is what a refusal names because it is what a creator recognises.
    pub experience: &'a str,
    /// The object's content hash.
    pub hash: &'a str,
    /// Its size in bytes.
    pub bytes: i64,
}

/// Why a claim was refused. Each variant carries the numbers its sentence states.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum Refusal {
    /// The object is larger than one object may be.
    ObjectTooLarge {
        /// The size asked for.
        bytes: i64,
        /// The ceiling.
        limit: i64,
    },
    /// The experience already stores the maximum number of objects.
    TooManyObjects {
        /// The experience's handle.
        experience: String,
        /// The ceiling.
        limit: i64,
    },
    /// The account already has the maximum number of experiences.
    TooManyExperiences {
        /// The ceiling.
        limit: i64,
    },
    /// The experience has no room left.
    ExperienceFull {
        /// The experience's handle.
        experience: String,
        /// Committed bytes.
        committed: i64,
        /// Live reservations.
        reserved: i64,
        /// The experience's ceiling.
        limit: i64,
        /// The size asked for.
        bytes: i64,
    },
    /// The account has no room left.
    AccountFull {
        /// Committed bytes.
        committed: i64,
        /// Live reservations.
        reserved: i64,
        /// The account's ceiling.
        limit: i64,
        /// The size asked for.
        bytes: i64,
    },
    /// The platform's own storage line is at its block tier (D44).
    PlatformFull {
        /// The metric that refused.
        metric: String,
        /// Its cap in the metric's own units.
        cap: i64,
        /// The window that refused starts here.
        window_start: i64,
    },
}

impl Refusal {
    /// The sentence a creator reads: the numbers in their own units, never a code.
    #[must_use]
    pub fn sentence(&self) -> String {
        match self {
            Self::ObjectTooLarge { bytes, limit } => {
                let size = human(*bytes);
                let ceiling = human(*limit);
                format!("this object is {size}; the per-object limit is {ceiling}")
            }
            Self::TooManyObjects { experience, limit } => {
                format!("experience {experience} already holds its {limit} objects")
            }
            Self::TooManyExperiences { limit } => {
                format!("an account may hold {limit} experiences")
            }
            Self::ExperienceFull {
                experience,
                committed,
                reserved,
                limit,
                bytes,
            } => {
                let used = human(committed.saturating_add(*reserved));
                let ceiling = human(*limit);
                let size = human(*bytes);
                format!(
                    "experience {experience}: {used} of {ceiling} used; this upload needs {size}"
                )
            }
            Self::AccountFull {
                committed,
                reserved,
                limit,
                bytes,
            } => {
                let used = human(committed.saturating_add(*reserved));
                let ceiling = human(*limit);
                let size = human(*bytes);
                format!("{used} of {ceiling} used; this upload needs {size}")
            }
            Self::PlatformFull {
                metric,
                cap,
                window_start,
            } => format!(
                "{metric} is at {cap} for the window starting {window_start}; no upload can be \
                 reserved until it resets"
            ),
        }
    }
}

/// The answer to a claim, before any bytes move.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum Decision {
    /// The store already holds this hash for that experience, so the upload costs zero bytes.
    Present,
    /// The bytes are claimed; commit or release the reservation.
    Reserved,
    /// Nothing was claimed, and nothing will be stored.
    Refused(Refusal),
}

/// Decide a claim from a usage snapshot.
///
/// The order matters: size and dedupe come first because they are facts about this object alone, then the count
/// ceilings, then bytes from the smallest ceiling up. A refusal names the ceiling that stopped it, which is the
/// difference between "over quota" and a sentence a creator can act on.
#[must_use]
pub fn plan(limits: &Limits, usage: &Usage, claim: &Claim<'_>) -> Decision {
    if claim.bytes <= 0 || claim.bytes > limits.object {
        return Decision::Refused(Refusal::ObjectTooLarge {
            bytes: claim.bytes,
            limit: limits.object,
        });
    }

    // Dedupe before any ceiling: a republish that adds no byte must not be refused by a full account, because
    // that is the one publish the platform wants to allow when it is under pressure.
    if usage.object_present {
        return Decision::Present;
    }

    if usage.account_experiences >= limits.max_experiences {
        return Decision::Refused(Refusal::TooManyExperiences {
            limit: limits.max_experiences,
        });
    }

    if usage.experience_objects >= limits.max_objects {
        return Decision::Refused(Refusal::TooManyObjects {
            experience: claim.experience.to_owned(),
            limit: limits.max_objects,
        });
    }

    if usage
        .experience_committed
        .saturating_add(usage.experience_reserved)
        .saturating_add(claim.bytes)
        > limits.experience
    {
        return Decision::Refused(Refusal::ExperienceFull {
            experience: claim.experience.to_owned(),
            committed: usage.experience_committed,
            reserved: usage.experience_reserved,
            limit: limits.experience,
            bytes: claim.bytes,
        });
    }

    if usage
        .account_committed
        .saturating_add(usage.account_reserved)
        .saturating_add(claim.bytes)
        > limits.account
    {
        return Decision::Refused(Refusal::AccountFull {
            committed: usage.account_committed,
            reserved: usage.account_reserved,
            limit: limits.account,
            bytes: claim.bytes,
        });
    }

    Decision::Reserved
}

/// The outcome of taking a reservation against the database.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum Reservation {
    /// The hash was already stored; nothing was claimed and nothing is owed.
    Present,
    /// The bytes are claimed under this reservation id.
    Reserved(Uuid),
    /// The database refused with one of the planner's sentences.
    Refused(Refusal),
}

/// The outcome of committing (or releasing) a reservation.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum CommitOutcome {
    /// The bytes are stored and the claim is spent.
    Committed,
    /// A concurrent commit already stored them; the reservation is spent either way.
    AlreadyCommitted,
    /// The reservation had been released, so there is nothing to commit.
    Released,
    /// The hash exists at a different size, which is a caller bug rather than a quota answer.
    SizeMismatch,
    /// No such reservation.
    Unknown,
}

impl CommitOutcome {
    fn parse(value: &str) -> Self {
        match value {
            "committed" => Self::Committed,
            "already-committed" => Self::AlreadyCommitted,
            "released" => Self::Released,
            "size-mismatch" => Self::SizeMismatch,
            _ => Self::Unknown,
        }
    }
}

/// The ledger, bound to a pool.
#[derive(Clone, Debug)]
pub struct Storage {
    pool: PgPool,
}

impl Storage {
    /// Bind the ledger.
    #[must_use]
    pub fn new(pool: PgPool) -> Self {
        Self { pool }
    }

    /// The usage snapshot the planner needs. One round trip, so a refusal costs the same as an admission.
    pub async fn usage(&self, account: Uuid, experience: Uuid, hash: &str) -> Result<Usage> {
        let row: (i64, i64, i64, i64, i64, i64, bool) = sqlx::query_as(
            "SELECT \
               COALESCE((SELECT SUM(o.bytes) FROM storage_object o \
                           JOIN experience e ON e.id = o.experience_id \
                          WHERE e.account_id = $1), 0)::BIGINT, \
               COALESCE((SELECT SUM(r.bytes) FROM storage_reservation r \
                          WHERE r.account_id = $1 AND r.committed_at IS NULL AND r.released_at IS NULL), 0)::BIGINT, \
               COALESCE((SELECT SUM(bytes) FROM storage_object WHERE experience_id = $2), 0)::BIGINT, \
               COALESCE((SELECT SUM(bytes) FROM storage_reservation \
                          WHERE experience_id = $2 AND committed_at IS NULL AND released_at IS NULL), 0)::BIGINT, \
               (SELECT COUNT(*) FROM storage_object WHERE experience_id = $2)::BIGINT, \
               (SELECT COUNT(*) FROM experience WHERE account_id = $1)::BIGINT, \
               EXISTS (SELECT 1 FROM storage_object \
                        WHERE experience_id = $2 AND hash = $3 AND refcount > 0)",
        )
        .bind(account)
        .bind(experience)
        .bind(hash)
        .fetch_one(&self.pool)
        .await?;

        Ok(Usage {
            account_committed: row.0,
            account_reserved: row.1,
            experience_committed: row.2,
            experience_reserved: row.3,
            experience_objects: row.4,
            account_experiences: row.5,
            object_present: row.6,
        })
    }

    /// What the account holds, without naming one experience: the snapshot the settings page shows.
    pub async fn account_usage(&self, account: Uuid) -> Result<Usage> {
        let row: (i64, i64, i64, i64) = sqlx::query_as(
            "SELECT \
               COALESCE((SELECT SUM(o.bytes) FROM storage_object o \
                           JOIN experience e ON e.id = o.experience_id \
                          WHERE e.account_id = $1), 0)::BIGINT, \
               COALESCE((SELECT SUM(r.bytes) FROM storage_reservation r \
                          WHERE r.account_id = $1 AND r.committed_at IS NULL AND r.released_at IS NULL), 0)::BIGINT, \
               (SELECT COUNT(*) FROM experience WHERE account_id = $1)::BIGINT, \
               (SELECT COUNT(*) FROM storage_object o \
                  JOIN experience e ON e.id = o.experience_id \
                 WHERE e.account_id = $1)::BIGINT",
        )
        .bind(account)
        .fetch_one(&self.pool)
        .await?;
        Ok(Usage {
            account_committed: row.0,
            account_reserved: row.1,
            account_experiences: row.2,
            experience_objects: row.3,
            ..Usage::default()
        })
    }

    /// Take the reservation. `cap` is the storage line's block tier from the budget table, and `window_start`
    /// the window it was resolved in, so the gate and this ledger cannot disagree about either.
    #[allow(clippy::too_many_arguments)]
    pub async fn reserve(
        &self,
        account: Uuid,
        experience: Uuid,
        claim: &Claim<'_>,
        limits: &Limits,
        cap: i64,
        window_start: i64,
        now: i64,
    ) -> Result<Reservation> {
        let row: (String, Option<Uuid>) = sqlx::query_as(
            "SELECT status, reservation FROM storage_reserve($1, $2, $3, $4, $5, $6, $7, $8, $9, $10)",
        )
        .bind(account)
        .bind(experience)
        .bind(claim.hash)
        .bind(claim.bytes)
        .bind(limits.object)
        .bind(limits.experience)
        .bind(limits.max_objects)
        .bind(cap)
        .bind(window_start)
        .bind(now)
        .fetch_one(&self.pool)
        .await?;

        Ok(match row.0.as_str() {
            "present" => Reservation::Present,
            "reserved" => Reservation::Reserved(row.1.unwrap_or_default()),
            "object-too-large" => Reservation::Refused(Refusal::ObjectTooLarge {
                bytes: claim.bytes,
                limit: limits.object,
            }),
            "too-many-objects" => Reservation::Refused(Refusal::TooManyObjects {
                experience: claim.experience.to_owned(),
                limit: limits.max_objects,
            }),
            // The two byte refusals re-read the snapshot so the sentence carries the numbers the lock saw,
            // rather than the pre-lock numbers the caller could have raced.
            "experience-full" | "account-full" => {
                let seen = self.usage(account, experience, claim.hash).await?;
                if row.0 == "experience-full" {
                    Reservation::Refused(Refusal::ExperienceFull {
                        experience: claim.experience.to_owned(),
                        committed: seen.experience_committed,
                        reserved: seen.experience_reserved,
                        limit: limits.experience,
                        bytes: claim.bytes,
                    })
                } else {
                    Reservation::Refused(Refusal::AccountFull {
                        committed: seen.account_committed,
                        reserved: seen.account_reserved,
                        limit: limits.account,
                        bytes: claim.bytes,
                    })
                }
            }
            "platform-full" => Reservation::Refused(Refusal::PlatformFull {
                metric: "r2_storage_bytes".to_owned(),
                cap,
                window_start,
            }),
            other => {
                return Err(crate::error::Error::Internal(format!(
                    "storage_reserve answered {other:?}"
                )));
            }
        })
    }

    /// Turn a reservation into stored bytes.
    pub async fn commit(&self, reservation: Uuid, now: i64) -> Result<CommitOutcome> {
        let status: String = sqlx::query_scalar("SELECT storage_commit($1, $2)")
            .bind(reservation)
            .bind(now)
            .fetch_one(&self.pool)
            .await?;
        Ok(CommitOutcome::parse(&status))
    }

    /// Abandon a reservation, returning its bytes to the ceilings.
    pub async fn release(&self, reservation: Uuid, now: i64) -> Result<CommitOutcome> {
        let status: String = sqlx::query_scalar("SELECT storage_release($1, $2)")
            .bind(reservation)
            .bind(now)
            .fetch_one(&self.pool)
            .await?;
        Ok(CommitOutcome::parse(&status))
    }

    /// Unpublish an experience: one reference off each object, with a reclaimable window.
    pub async fn retire(&self, experience: Uuid, now: i64) -> Result<i64> {
        let count: i64 = sqlx::query_scalar("SELECT storage_retire($1, $2)")
            .bind(experience)
            .bind(now)
            .fetch_one(&self.pool)
            .await?;
        Ok(count)
    }

    /// Collect objects that reached zero references and outlived their window.
    pub async fn sweep(&self, now: i64) -> Result<i64> {
        let count: i64 = sqlx::query_scalar("SELECT storage_sweep($1)")
            .bind(now)
            .fetch_one(&self.pool)
            .await?;
        Ok(count)
    }
}

/// Bytes in the unit a person reads: whole MiB where it divides, bytes where it does not.
#[must_use]
fn human(bytes: i64) -> String {
    if bytes.rem_euclid(MIB) == 0 {
        let whole = bytes.div_euclid(MIB);
        return format!("{whole} MiB");
    }
    format!("{bytes} bytes")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn claim(bytes: i64) -> Claim<'static> {
        Claim {
            experience: "moon",
            hash: "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef",
            bytes,
        }
    }

    #[test]
    fn f09_an_account_starts_on_the_ramp_and_leaves_it_two_ways() {
        let created = 1_795_219_200;
        assert!(on_ramp(created, None, created));
        assert!(on_ramp(created, None, created + RAMP_SECONDS - 1));
        assert!(!on_ramp(created, None, created + RAMP_SECONDS));

        // A moderated publish lifts it immediately, which is the point: the ramp bounds aliases, not creators.
        assert!(!on_ramp(created, Some(created + 60), created + 61));
        // Published at the epoch is still published: any recorded publish leaves the ramp.
        assert!(!on_ramp(created, Some(0), created + 1));
    }

    #[test]
    fn f08_the_ceilings_are_the_plans_numbers() {
        let ramped = Limits::for_account(true);
        let lifted = Limits::for_account(false);
        assert_eq!(ramped.account, 16 * MIB);
        assert_eq!(lifted.account, 64 * MIB);
        assert_eq!(lifted.experience, 8 * MIB);
        assert_eq!(lifted.object, 4 * MIB);
        assert_eq!(lifted.max_objects, 2_000);
        assert_eq!(lifted.max_experiences, 20);
    }

    #[test]
    fn f08_a_first_object_on_an_empty_account_is_reserved() {
        let limits = Limits::for_account(true);
        assert_eq!(
            plan(&limits, &Usage::default(), &claim(MIB)),
            Decision::Reserved
        );
    }

    #[test]
    fn f08_a_republish_of_stored_bytes_costs_nothing_even_when_full() {
        let limits = Limits::for_account(true);
        let full = Usage {
            account_committed: limits.account,
            experience_committed: limits.experience,
            experience_objects: 12,
            account_experiences: 3,
            object_present: true,
            ..Usage::default()
        };
        assert_eq!(plan(&limits, &full, &claim(MIB)), Decision::Present);
    }

    #[test]
    fn f08_the_account_sentence_names_used_limit_and_size() {
        let limits = Limits::for_account(true);
        let used = Usage {
            account_committed: 12 * MIB,
            account_reserved: 2 * MIB,
            ..Usage::default()
        };
        let decision = plan(&limits, &used, &claim(4 * MIB));
        let Decision::Refused(refusal) = decision else {
            panic!("expected a refusal");
        };
        // Used is committed plus reserved: the reservation is already counted, so the sentence must not
        // double-count it as free room.
        assert_eq!(
            refusal.sentence(),
            "14 MiB of 16 MiB used; this upload needs 4 MiB"
        );
    }

    #[test]
    fn f08_the_experience_sentence_names_the_experience_and_its_ceiling() {
        let limits = Limits::for_account(false);
        let used = Usage {
            experience_committed: 7 * MIB,
            account_committed: 7 * MIB,
            ..Usage::default()
        };
        let decision = plan(&limits, &used, &claim(2 * MIB));
        let Decision::Refused(refusal) = decision else {
            panic!("expected a refusal");
        };
        let sentence = refusal.sentence();
        assert!(sentence.contains("moon"), "{sentence}");
        assert!(sentence.contains("8 MiB"), "{sentence}");
        assert!(sentence.contains("needs 2 MiB"), "{sentence}");
    }

    #[test]
    fn f08_an_object_over_the_per_object_limit_is_refused_before_any_ceiling() {
        let limits = Limits::for_account(false);
        let decision = plan(&limits, &Usage::default(), &claim(5 * MIB));
        let Decision::Refused(refusal) = decision else {
            panic!("expected a refusal");
        };
        assert!(refusal.sentence().contains("per-object limit is 4 MiB"));
    }

    #[test]
    fn f08_counts_are_ceilings_too() {
        let limits = Limits::for_account(false);
        let objects = Usage {
            experience_objects: 2_000,
            ..Usage::default()
        };
        assert!(matches!(
            plan(&limits, &objects, &claim(1_000)),
            Decision::Refused(Refusal::TooManyObjects { .. })
        ));

        let experiences = Usage {
            account_experiences: 20,
            ..Usage::default()
        };
        assert!(matches!(
            plan(&limits, &experiences, &claim(1_000)),
            Decision::Refused(Refusal::TooManyExperiences { .. })
        ));
    }

    #[test]
    fn f09_the_platform_refusal_names_the_metric_line_and_window() {
        let refusal = Refusal::PlatformFull {
            metric: "r2_storage_bytes".to_owned(),
            cap: 8_000_000_000,
            window_start: 1_793_491_200,
        };
        let sentence = refusal.sentence();
        assert!(sentence.contains("r2_storage_bytes"));
        assert!(sentence.contains("8000000000"));
        assert!(sentence.contains("1793491200"));
    }

    #[test]
    fn f08_zero_and_negative_objects_are_refused_rather_than_charged() {
        let limits = Limits::for_account(false);
        assert!(matches!(
            plan(&limits, &Usage::default(), &claim(0)),
            Decision::Refused(Refusal::ObjectTooLarge { .. })
        ));
    }
}

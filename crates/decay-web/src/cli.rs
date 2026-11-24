//! Command line entry points.
//!
//! `serve` runs both listeners, `check` validates configuration without
//! touching the network, and `migrate` applies embedded migrations with a
//! separate credential.
//!
//! @requirements F-01, F-02, F-09

use std::path::{Path, PathBuf};

use clap::{Parser, Subcommand};
use sqlx::PgPool;
use tracing_subscriber::EnvFilter;
use uuid::Uuid;

use crate::config::{LogFormat, Settings};
use crate::error::{Error, Result};
use crate::i18n::{I18n, Locale};

/// Decay website process.
#[derive(Debug, Parser)]
#[command(name = "decay-web", version, about = "The Decay website foundation.")]
pub struct Cli {
    /// Path to the deployment configuration.
    #[arg(long, default_value = "config/development.toml")]
    pub config: PathBuf,
    /// Action to perform.
    #[command(subcommand)]
    pub command: Option<Command>,
}

/// Supported actions.
#[derive(Debug, Subcommand)]
pub enum Command {
    /// Run the public and admin listeners.
    Serve,
    /// Validate configuration and exit.
    Check,
    /// Apply embedded database migrations.
    Migrate,
    /// Show the account rows this database holds, and where the database lives.
    Account {
        /// One handle to look up. Without it, the twenty newest accounts.
        #[arg(long)]
        handle: Option<String>,
    },
    /// Create the platform account, drop disposable pre-launch accounts and grant number 1 (D0/D2).
    SchemaFlush {
        /// Print the report and write nothing.
        #[arg(long)]
        dry_run: bool,
        /// Perform every change in one transaction.
        #[arg(long)]
        apply: bool,
    },
    /// Render a capture of the public shell into a directory (P2).
    Render {
        /// Which capture: `empty` is the fallback shell. The product capture needs P3's catalogue reader.
        #[arg(long, default_value = "empty")]
        catalogue: String,
        /// Directory the capture is written to; created when missing.
        #[arg(long)]
        out: PathBuf,
        /// Built static tree the shell links to. Defaults to `assets.static_dir`.
        #[arg(long)]
        static_dir: Option<PathBuf>,
    },
}

/// Parse arguments and run.
pub async fn run() -> Result<()> {
    let cli = Cli::parse();
    let settings = Settings::load(&cli.config)?;
    init_logging(&settings)?;
    match cli.command.unwrap_or(Command::Serve) {
        Command::Serve => {
            println!(
                "decay-web listening on http://{} (admin http://{})",
                settings.server.bind, settings.server.admin_bind
            );
            crate::app::serve(settings).await
        }
        Command::Check => {
            println!("configuration ok: {}", cli.config.display());
            Ok(())
        }
        Command::Migrate => migrate(&settings).await,
        Command::SchemaFlush { dry_run, apply } => {
            if dry_run == apply {
                return Err(Error::Config(
                    "choose exactly one of --dry-run or --apply".to_owned(),
                ));
            }
            schema_flush(&settings, apply).await
        }
        Command::Account { handle } => account(&settings, handle.as_deref()).await,
        Command::Render {
            catalogue,
            out,
            static_dir,
        } => render(&settings, &catalogue, &out, static_dir.as_deref()),
    }
}

/// Render a capture and check it against itself.
///
/// `--catalogue=empty` is the fallback shell. Any other value is a path to the contract's directory file, read by
/// [`crate::data::catalogue`]; a file that fails a rule refuses the render rather than dropping a game quietly.
fn render(
    settings: &Settings,
    catalogue: &str,
    out: &Path,
    static_dir: Option<&Path>,
) -> Result<()> {
    let i18n = I18n::builtin(&settings.i18n.default_locale, settings.i18n.pseudo_locale)?;
    let static_dir = static_dir.unwrap_or_else(|| Path::new(&settings.assets.static_dir));
    let (_, assets) = crate::render::assets_from(static_dir)?;
    let manifest = if catalogue == "empty" {
        crate::render::write_fallback(out, Locale::En, &i18n, &assets)?
    } else {
        let text = std::fs::read_to_string(catalogue)
            .map_err(|error| Error::Config(format!("catalogue {catalogue}: {error}")))?;
        let parsed = crate::data::catalogue::Catalogue::parse(&text)
            .map_err(|error| Error::Parse(format!("catalogue {catalogue}: {error}")))?;
        crate::render::write_product(out, &parsed, Locale::En, &i18n, &assets)?
    };
    crate::render::verify(out)?;
    println!(
        "rendered {} pages and the fallback shell into {} ({} objects, {} capture)",
        manifest.pages.len(),
        out.display(),
        manifest.pages.len() + 1,
        manifest.capture
    );
    Ok(())
}

fn init_logging(settings: &Settings) -> Result<()> {
    let filter = EnvFilter::try_from_default_env()
        .unwrap_or_else(|_| EnvFilter::new("info,decay_web=debug,tower_http=info"));
    let result = match settings.telemetry.log_format {
        LogFormat::Pretty => tracing_subscriber::fmt().with_env_filter(filter).try_init(),
        LogFormat::Json => tracing_subscriber::fmt()
            .with_env_filter(filter)
            .json()
            .try_init(),
    };
    result.map_err(|error| Error::Config(format!("cannot initialize logging: {error}")))
}

/// Print where the account table lives and the rows in it.
///
/// Accounts are not in a bucket and not in `D1`: they are rows in `PostgreSQL`. The command exists because "where is my
/// account" deserves an answer with the row in it, and because the database's own data directory is the thing an
/// operator actually needs when a backup or a restore is the question.
async fn account(settings: &Settings, handle: Option<&str>) -> Result<()> {
    let url = settings
        .database
        .url()
        .ok_or(Error::NotConfigured("database.url"))?;
    let pool = sqlx::postgres::PgPoolOptions::new()
        .max_connections(1)
        .connect(url)
        .await?;
    let database: String = sqlx::query_scalar("SELECT current_database()")
        .fetch_one(&pool)
        .await?;
    let data_directory: String = sqlx::query_scalar("SHOW data_directory")
        .fetch_one(&pool)
        .await?;
    let rows = sqlx::query(
        "SELECT a.handle, a.display_name, a.date_of_birth, a.state, \
                to_char(to_timestamp(a.created_at), 'YYYY-MM-DD HH24:MI') AS created, \
                coalesce(i.provider, '-') AS provider, \
                coalesce(left(i.subject, 8) || '…', '-') AS subject \
         FROM account a LEFT JOIN account_identity i ON i.account_id = a.id \
         WHERE $1::text IS NULL OR a.handle = $1 \
         ORDER BY a.created_at DESC LIMIT 20",
    )
    .bind(handle)
    .fetch_all(&pool)
    .await?;
    let counts: (i64, i64, i64) = sqlx::query_as(
        "SELECT (SELECT count(*) FROM account), (SELECT count(*) FROM account_identity), \
                (SELECT count(*) FROM web_session WHERE revoked_at IS NULL)",
    )
    .fetch_one(&pool)
    .await?;
    pool.close().await;

    println!("database {database}, data directory {data_directory}");
    if rows.is_empty() {
        println!("no account row matches");
        return Ok(());
    }
    for row in &rows {
        use sqlx::Row as _;
        let handle: Option<String> = row.try_get("handle")?;
        let display_name: Option<String> = row.try_get("display_name")?;
        let birth: Option<String> = row.try_get("date_of_birth")?;
        let state: String = row.try_get("state")?;
        let created: String = row.try_get("created")?;
        let provider: String = row.try_get("provider")?;
        let subject: String = row.try_get("subject")?;
        println!(
            "{} | {} | born {} | {} | {} {} | created {}",
            handle.as_deref().unwrap_or("(no handle yet)"),
            display_name.as_deref().unwrap_or("(no display name)"),
            birth.as_deref().unwrap_or("(none)"),
            state,
            provider,
            subject,
            created
        );
    }
    println!(
        "{} account rows, {} identity links, {} live sessions",
        counts.0, counts.1, counts.2
    );
    Ok(())
}

/// The two first-party bodies. The ids are `UUIDv5` of `decay.body.a` and `decay.body.b` under the DNS namespace, so the
/// engine's `assets/catalog/bodies.txt` and this table name the same pair without either side generating anything.
struct FirstPartyBody {
    id: Uuid,
    slug: &'static str,
    title: &'static str,
    path: &'static str,
    rig: &'static str,
    hash: &'static str,
    bytes: i64,
}

/// The bodies a look may wear, for the character form: id and display title.
#[must_use]
pub fn first_party_bodies() -> Vec<(Uuid, &'static str)> {
    FIRST_PARTY_BODIES
        .iter()
        .map(|body| (body.id, body.title))
        .collect()
}

const FIRST_PARTY_BODIES: [FirstPartyBody; 2] = [
    FirstPartyBody {
        id: Uuid::from_u128(0xa490_f43d_da33_5de0_b034_77db_16c7_8a71),
        slug: "body-a",
        title: "Body A",
        path: "assets/models/player/body_a.glb",
        rig: "decay.humanoid.v2",
        hash: "06766791a9a958e863dcabb0e4d1e88b1c5ef3b2b0b3cf51cb5f8b94bf88e910",
        bytes: 529_704,
    },
    FirstPartyBody {
        id: Uuid::from_u128(0x5daf_bb55_5f2f_51be_a6b5_bde3_1b85_3685),
        slug: "body-b",
        title: "Body B",
        path: "assets/models/player/body_b.glb",
        rig: "decay.humanoid.v2",
        hash: "10ed0b025920faf2499698e245541dba73878d2d81cd132e7fe74cc7bc25f99f",
        bytes: 529_700,
    },
];

/// The chosen, not generated, platform identity. Every environment agrees on this row.
const PLATFORM_ID: Uuid = Uuid::from_u128(1);

/// What the flush found. A dry run and an apply compute the same report.
struct FlushReport {
    total: i64,
    live: i64,
    published: i64,
    platform: i64,
    disposable: Vec<Uuid>,
    number_one: Option<i64>,
    handle_taken: Option<String>,
}

impl FlushReport {
    fn print(&self) {
        println!(
            "accounts: {} total, {} open, {} own published work, {} disposable, {} platform",
            self.total,
            self.live,
            self.published,
            self.disposable.len(),
            self.platform
        );
        match self.number_one {
            Some(number) => println!("number 1: held (row with number {number})"),
            None => println!("number 1: free"),
        }
        if let Some(state) = &self.handle_taken {
            println!("handle `decay`: held by a {state} row");
        }
    }
}

/// Count what the flush would touch, without writing anything.
async fn flush_report(pool: &PgPool) -> Result<FlushReport> {
    // The asset and entitlement tables arrive in D1; the flush works before and after them.
    let has_asset: bool = sqlx::query_scalar("SELECT to_regclass('public.asset') IS NOT NULL")
        .fetch_one(pool)
        .await?;
    let has_entitlement: bool =
        sqlx::query_scalar("SELECT to_regclass('public.entitlement') IS NOT NULL")
            .fetch_one(pool)
            .await?;
    let extra = format!(
        "{}{}",
        if has_asset {
            " AND NOT EXISTS (SELECT 1 FROM asset s WHERE s.account_id = a.id)"
        } else {
            ""
        },
        if has_entitlement {
            " AND NOT EXISTS (SELECT 1 FROM entitlement t WHERE t.account_id = a.id)"
        } else {
            ""
        }
    );
    let disposable_sql = format!(
        "SELECT a.id FROM account a \
         WHERE a.role <> 'system' AND a.state <> 'deleted' \
           AND NOT EXISTS (SELECT 1 FROM experience e WHERE e.account_id = a.id){extra}"
    );
    let disposable: Vec<Uuid> = sqlx::query_scalar(&disposable_sql).fetch_all(pool).await?;

    let total: i64 = sqlx::query_scalar("SELECT count(*) FROM account")
        .fetch_one(pool)
        .await?;
    let live: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM account WHERE state <> 'deleted' AND role <> 'system'",
    )
    .fetch_one(pool)
    .await?;
    let published: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM account a WHERE a.role <> 'system' \
           AND EXISTS (SELECT 1 FROM experience e WHERE e.account_id = a.id)",
    )
    .fetch_one(pool)
    .await?;
    let platform: i64 = sqlx::query_scalar("SELECT count(*) FROM account WHERE role = 'system'")
        .fetch_one(pool)
        .await?;
    let number_one: Option<i64> =
        sqlx::query_scalar("SELECT user_number FROM account WHERE user_number = 1 LIMIT 1")
            .fetch_optional(pool)
            .await?;
    // The platform row holds `decay` by design; a second flush must see its own handle as the expected state, not as
    // a collision with a person. Without this exclusion `--apply` is only ever runnable once.
    let handle_taken: Option<String> = sqlx::query_scalar(
        "SELECT state FROM account WHERE handle = 'decay' AND role <> 'system' LIMIT 1",
    )
    .fetch_optional(pool)
    .await?;

    Ok(FlushReport {
        total,
        live,
        published,
        platform,
        disposable,
        number_one,
        handle_taken,
    })
}

/// Remove disposable accounts, close the rest without moving ownership, and grant number 1.
async fn flush_apply(pool: &PgPool, report: &FlushReport) -> Result<(u64, u64, bool)> {
    let mut transaction = pool.begin().await?;
    sqlx::query("LOCK TABLE account IN SHARE ROW EXCLUSIVE MODE")
        .execute(&mut *transaction)
        .await?;

    let removed = if report.disposable.is_empty() {
        0
    } else {
        sqlx::query("DELETE FROM account WHERE id = ANY($1)")
            .bind(&report.disposable)
            .execute(&mut *transaction)
            .await?
            .rows_affected()
    };

    let closed = sqlx::query(
        "UPDATE account a SET state = 'deleted', deleted_at = (EXTRACT(EPOCH FROM now()) * 1000)::bigint \
         WHERE a.role <> 'system' AND a.state <> 'deleted' \
           AND EXISTS (SELECT 1 FROM experience e WHERE e.account_id = a.id)",
    )
    .execute(&mut *transaction)
    .await?
    .rows_affected();

    // A live holder of 1 is moved only when it still exists after the sweep; a closed row keeps
    // its number, because repointing a number at a second person is the one thing this forbids.
    let mover: Option<(Uuid, Option<String>, i64)> = sqlx::query_as(
        "SELECT id, handle, user_number FROM account \
         WHERE user_number = 1 AND role <> 'system' AND state <> 'deleted' LIMIT 1",
    )
    .fetch_optional(&mut *transaction)
    .await?;
    if let Some((id, handle, old_number)) = mover {
        let next: i64 = sqlx::query_scalar("SELECT COALESCE(MAX(user_number), 0) + 1 FROM account")
            .fetch_one(&mut *transaction)
            .await?;
        sqlx::query("UPDATE account SET user_number = $1 WHERE id = $2")
            .bind(next)
            .bind(id)
            .execute(&mut *transaction)
            .await?;
        sqlx::query(
            "INSERT INTO user_number_redirect (old_number, old_handle, new_number, account_id, moved_at) \
             VALUES ($1, $2, $3, $4, (EXTRACT(EPOCH FROM now()) * 1000)::bigint)",
        )
        .bind(old_number)
        .bind(handle.unwrap_or_default())
        .bind(next)
        .bind(id)
        .execute(&mut *transaction)
        .await?;
    }

    let platform_exists: bool =
        sqlx::query_scalar("SELECT EXISTS (SELECT 1 FROM account WHERE id = $1)")
            .bind(PLATFORM_ID)
            .fetch_one(&mut *transaction)
            .await?;
    let created = if platform_exists {
        false
    } else {
        let free_one: bool =
            sqlx::query_scalar("SELECT NOT EXISTS (SELECT 1 FROM account WHERE user_number = 1)")
                .fetch_one(&mut *transaction)
                .await?;
        let number: i64 = if free_one {
            1
        } else {
            sqlx::query_scalar("SELECT COALESCE(MAX(user_number), 0) + 1 FROM account")
                .fetch_one(&mut *transaction)
                .await?
        };
        sqlx::query(
            "INSERT INTO account \
               (id, pseudonym, handle, role, state, created_at, user_number, account_key, display_name) \
             VALUES ($1, 'system:decay:platform', 'decay', 'system', 'active', \
                     (EXTRACT(EPOCH FROM now()) * 1000)::bigint, $2, 0, 'Decay')",
        )
        .bind(PLATFORM_ID)
        .bind(number)
        .execute(&mut *transaction)
        .await?;
        true
    };

    sqlx::query(
        "SELECT setval('account_user_number_seq', \
         GREATEST((SELECT COALESCE(MAX(user_number), 1) FROM account), 1), true)",
    )
    .execute(&mut *transaction)
    .await?;

    // The platform account owns the first-party bodies, so the catalogue is written here, in the same transaction,
    // rather than in a migration that runs before the account exists.
    let now_ms: i64 = sqlx::query_scalar("SELECT (EXTRACT(EPOCH FROM now()) * 1000)::bigint")
        .fetch_one(&mut *transaction)
        .await?;
    seed_first_party_bodies(&mut transaction, now_ms).await?;

    transaction.commit().await?;
    Ok((removed, closed, created))
}

/// The two bodies the platform owns, written with the account that owns them.
///
/// Idempotent by construction: each row is an `ON CONFLICT DO NOTHING`, so a second apply finds the catalogue it made
/// and writes nothing, and a dry run never reaches here. The manifest is the same tuple the engine's catalog file pins,
/// so a body whose bytes change needs a new version rather than an edited row.
async fn seed_first_party_bodies(
    transaction: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    now_ms: i64,
) -> Result<()> {
    sqlx::query(
        "INSERT INTO asset_kind (kind, capabilities, manifest_schema, validation_profile, runtime_policy, created_at) \
         VALUES ('body', ARRAY['skin', 'fit-surface'], 'decay.body.v1', 'rig.v2', 'resident', $1) \
         ON CONFLICT (kind) DO NOTHING",
    )
    .bind(now_ms)
    .execute(&mut **transaction)
    .await?;

    for body in &FIRST_PARTY_BODIES {
        sqlx::query(
            "INSERT INTO content_object (hash, bytes, refcount, committed_at) \
             VALUES ($1, $2, 1, $3) ON CONFLICT (hash) DO NOTHING",
        )
        .bind(body.hash)
        .bind(body.bytes)
        .bind(now_ms)
        .execute(&mut **transaction)
        .await?;

        sqlx::query(
            "INSERT INTO asset \
               (id, account_id, slug, title, kind, moderation, custody, license, current_version, \
                created_at, updated_at) \
             VALUES ($1, $2, $3, $4, 'body', 'visible', 'platform', 'personal', 1, $5, $5) \
             ON CONFLICT (id) DO NOTHING",
        )
        .bind(body.id)
        .bind(PLATFORM_ID)
        .bind(body.slug)
        .bind(body.title)
        .bind(now_ms)
        .execute(&mut **transaction)
        .await?;

        let manifest = format!(
            "{{\"path\":\"{}\",\"rig\":\"{}\",\"sha256\":\"{}\",\"bytes\":{}}}",
            body.path, body.rig, body.hash, body.bytes
        );
        sqlx::query(
            "INSERT INTO asset_version (asset_id, version, content_hash, bytes, manifest, created_at) \
             VALUES ($1, 1, $2, $3, $4::jsonb, $5) ON CONFLICT (asset_id, version) DO NOTHING",
        )
        .bind(body.id)
        .bind(body.hash)
        .bind(body.bytes)
        .bind(manifest)
        .bind(now_ms)
        .execute(&mut **transaction)
        .await?;
    }
    Ok(())
}

/// The one-shot maintenance command behind "flush the user ids".
///
/// `--dry-run` computes the same report as `--apply` and writes nothing. `--apply` runs in one
/// transaction: disposable accounts are removed, accounts that still own published work are closed
/// without losing ownership, number 1 is granted when no row holds it, and the sequence advances
/// past every issued number. A number is never repointed at a different person.
async fn schema_flush(settings: &Settings, apply: bool) -> Result<()> {
    let url = settings
        .database
        .url()
        .ok_or(Error::NotConfigured("database.url"))?;
    let pool = sqlx::postgres::PgPoolOptions::new()
        .max_connections(1)
        .connect(url)
        .await?;
    let report = flush_report(&pool).await?;
    report.print();

    if !apply {
        println!("dry run: nothing written");
        pool.close().await;
        return Ok(());
    }
    if report.handle_taken.is_some() {
        return Err(Error::Config(
            "the handle `decay` is already held; free it before granting the platform account"
                .to_owned(),
        ));
    }

    let (removed, closed, created) = flush_apply(&pool, &report).await?;
    pool.close().await;
    println!(
        "applied: {removed} disposable rows removed, {closed} accounts closed, platform {}",
        if created {
            "created"
        } else {
            "already present"
        }
    );
    Ok(())
}

async fn migrate(settings: &Settings) -> Result<()> {
    let url = settings
        .database
        .url()
        .ok_or(Error::NotConfigured("database.url"))?;
    let pool = sqlx::postgres::PgPoolOptions::new()
        .max_connections(1)
        .connect(url)
        .await?;
    // Report the state, not only that the command finished. "migrations applied" was also true when the build
    // embedded no new migration at all - a stale binary and a current database printed the same sentence - which is
    // exactly the pair an operator needs to tell apart after a deploy goes wrong.
    let migrator = sqlx::migrate!("../../migrations");
    migrator.run(&pool).await?;
    let recorded: i64 = sqlx::query_scalar("SELECT count(*) FROM _sqlx_migrations")
        .fetch_one(&pool)
        .await?;
    let profile_columns: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM information_schema.columns \
         WHERE table_schema = current_schema() AND table_name = 'account' \
           AND column_name IN ('display_name', 'date_of_birth')",
    )
    .fetch_one(&pool)
    .await?;
    pool.close().await;
    println!(
        "migrations applied: {recorded} recorded, {} embedded in this build",
        migrator.migrations.len()
    );
    println!("account profile columns present: {profile_columns}/2");
    Ok(())
}

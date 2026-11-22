//! Command line entry points.
//!
//! `serve` runs both listeners, `check` validates configuration without
//! touching the network, and `migrate` applies embedded migrations with a
//! separate credential.
//!
//! @requirements F-01, F-02, F-09

use std::path::{Path, PathBuf};

use clap::{Parser, Subcommand};
use tracing_subscriber::EnvFilter;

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
/// Accounts are not in a bucket and not in D1: they are rows in PostgreSQL. The command exists because "where is my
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

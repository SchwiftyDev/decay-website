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

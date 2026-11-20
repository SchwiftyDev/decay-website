//! Command line entry points.
//!
//! `serve` runs both listeners, `check` validates configuration without
//! touching the network, and `migrate` applies embedded migrations with a
//! separate credential.
//!
//! @requirements F-01, F-02, F-09

use std::path::PathBuf;

use clap::{Parser, Subcommand};
use tracing_subscriber::EnvFilter;

use crate::config::{LogFormat, Settings};
use crate::error::{Error, Result};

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
    }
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
    sqlx::migrate!("../../migrations").run(&pool).await?;
    pool.close().await;
    println!("migrations applied");
    Ok(())
}

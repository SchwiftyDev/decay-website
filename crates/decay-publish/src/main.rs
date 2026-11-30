//! `decay-publish-worker`: the loopback process that holds the R2 token.
//!
//! Started by `decay-origin-service`, never exposed. It reads its own env file (`data/env/r2-publish.env`, derived from
//! `data/config/providers.toml`) so the token is not in the origin's environment, its unit file or its crash dump: D28's
//! property is that the internet-facing process holds no credential, and a separate process with a separate file is how
//! that is true rather than intended.

use std::net::SocketAddr;
use std::path::PathBuf;

use clap::Parser;
use decay_publish::{Caps, R2};

/// The publish worker.
#[derive(Debug, Parser)]
#[command(
    name = "decay-publish-worker",
    version,
    about = "The only process that holds an R2 token."
)]
struct Arguments {
    /// Loopback port to listen on.
    #[arg(long, default_value_t = 9003)]
    port: u16,
    /// The env file holding `R2_ENDPOINT`, `R2_ACCESS_KEY_ID`, `R2_SECRET_ACCESS_KEY` and `R2_BUCKET`.
    #[arg(long, default_value = "../data/env/r2-publish.env")]
    env: PathBuf,
    /// Report what the configuration names and exit, without binding or logging a secret.
    #[arg(long)]
    check: bool,
}

/// Reads `KEY=value` rows, skipping comments and blanks. Deliberately not a dotenv parser: this file is written by
/// `decay-provision` and contains nothing but those rows, so a parser that accepts `export`, quoting or interpolation
/// would be accepting inputs nobody writes.
fn env_file(path: &std::path::Path) -> std::io::Result<Vec<(String, String)>> {
    let text = std::fs::read_to_string(path)?;
    let mut rows = Vec::new();
    for line in text.lines() {
        let line = line.trim();
        if line.is_empty() || line.starts_with('#') || !line.contains('=') {
            continue;
        }
        let (name, value) = line.split_once('=').unwrap_or((line, ""));
        rows.push((name.trim().to_owned(), value.trim().to_owned()));
    }
    Ok(rows)
}

fn required(
    rows: &[(String, String)],
    name: &str,
    path: &std::path::Path,
) -> Result<String, String> {
    rows.iter()
        .find(|(key, _)| key == name)
        .map(|(_, value)| value.clone())
        .filter(|value| !value.is_empty())
        .ok_or_else(|| format!("{name} is missing or empty in {}", path.display()))
}

#[tokio::main]
async fn main() -> std::process::ExitCode {
    let arguments = Arguments::parse();
    // Logs go to stderr; the supervisor captures them, and nothing below ever names a secret value.
    tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env()
                .unwrap_or_else(|_| tracing_subscriber::EnvFilter::new("info")),
        )
        .with_writer(std::io::stderr)
        .init();

    let rows = match env_file(&arguments.env) {
        Ok(rows) => rows,
        Err(error) => {
            eprintln!(
                "decay-publish-worker: cannot read {}: {error}",
                arguments.env.display()
            );
            return std::process::ExitCode::FAILURE;
        }
    };
    let endpoint = required(&rows, "R2_ENDPOINT", &arguments.env);
    let access_key = required(&rows, "R2_ACCESS_KEY_ID", &arguments.env);
    let secret_key = required(&rows, "R2_SECRET_ACCESS_KEY", &arguments.env);
    let bucket = required(&rows, "R2_BUCKET", &arguments.env);
    let (endpoint, access_key, secret_key, bucket) =
        match (endpoint, access_key, secret_key, bucket) {
            (Ok(endpoint), Ok(access_key), Ok(secret_key), Ok(bucket)) => {
                (endpoint, access_key, secret_key, bucket)
            }
            (endpoint, access_key, secret_key, bucket) => {
                for missing in [endpoint, access_key, secret_key, bucket]
                    .into_iter()
                    .filter_map(Result::err)
                {
                    eprintln!("decay-publish-worker: {missing}");
                }
                return std::process::ExitCode::FAILURE;
            }
        };

    if arguments.check {
        // The shape, not the value: an operator asking "is this process configured" needs the names and the endpoint
        // host, and printing the key id would turn a health check into a credential leak.
        let host = endpoint
            .split_once("://")
            .map(|(_, rest)| rest.split('/').next().unwrap_or_default())
            .unwrap_or_default();
        println!("endpoint {host}");
        println!("bucket {bucket}");
        println!("access-key present ({} characters)", access_key.len());
        println!("secret-key present ({} characters)", secret_key.len());
        return std::process::ExitCode::SUCCESS;
    }

    let store = match R2::new(&endpoint, &bucket, &access_key, &secret_key) {
        Ok(store) => std::sync::Arc::new(store) as std::sync::Arc<dyn decay_publish::ObjectStore>,
        Err(error) => {
            eprintln!("decay-publish-worker: {error}");
            return std::process::ExitCode::FAILURE;
        }
    };
    let caps = Caps::default();
    let address = SocketAddr::from(([127, 0, 0, 1], arguments.port));
    let listener = match tokio::net::TcpListener::bind(address).await {
        Ok(listener) => listener,
        Err(error) => {
            eprintln!("decay-publish-worker: cannot bind {address}: {error}");
            return std::process::ExitCode::FAILURE;
        }
    };
    println!(
        "decay-publish-worker listening on http://{address} (bucket {bucket}, {}-byte objects)",
        caps.max_bytes
    );
    // A supervised worker stops when its supervisor asks, so an origin that restarts after a hard kill can reclaim the
    // port rather than finding its own previous child in the way.
    let control = decay_publish::Control::new();
    let router = decay_publish::supervised_worker(store, caps, std::sync::Arc::clone(&control));
    let stop = async move { control.wait().await };
    if let Err(error) = axum::serve(listener, router)
        .with_graceful_shutdown(stop)
        .await
    {
        eprintln!("decay-publish-worker: serve failed: {error}");
        return std::process::ExitCode::FAILURE;
    }
    std::process::ExitCode::SUCCESS
}

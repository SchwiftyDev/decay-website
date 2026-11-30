//! `decay-provision`: validate the provider document, derive its files, and reconcile Cloudflare.
//!
//! ```text
//! decay-provision check    [--data <dir>] [--topology <file>]
//! decay-provision derive   [--data <dir>]
//! decay-provision plan     [--data <dir>] [--topology <file>] [--prune]
//! decay-provision apply    [--data <dir>] [--topology <file>] [--prune]
//! decay-provision verify   [--data <dir>]
//! ```
//!
//! Exit codes: `0` the account agrees, `1` a usage or file fault, `2` drift or a refused apply. The
//! panel calls the same library, so a terminal and the page cannot disagree about what is wrong.
//!
//! @requirements F-24

#![forbid(unsafe_code)]

use std::path::{Path, PathBuf};
use std::process::ExitCode;

use decay_provision::cloudflare::Client;
use decay_provision::derive::{self, Layout};
use decay_provision::providers::{Fault, Kind, Providers};
use decay_provision::reconcile;
use decay_provision::topology::Topology;

fn main() -> ExitCode {
    match run() {
        Ok(code) => code,
        Err(fault) => {
            eprintln!("decay-provision: {fault}");
            ExitCode::from(1)
        }
    }
}

#[tokio::main]
async fn run() -> Result<ExitCode, Fault> {
    let options = Options::parse()?;
    let layout = discover_data(options.data.as_deref())?;
    let document = Providers::load(&layout.providers())?;
    let topology_path = options.topology_path(&layout);
    match options.verb.as_str() {
        "check" => check(&document, &layout, &topology_path),
        "derive" => run_derive(&document, &layout),
        "plan" => run_reconcile(&document, &layout, &topology_path, options.prune, false).await,
        "apply" => run_reconcile(&document, &layout, &topology_path, options.prune, true).await,
        "verify" => run_verify(&document).await,
        other => Err(Fault::Document(format!(
            "unknown verb '{other}'\n{}",
            usage()
        ))),
    }
}

struct Options {
    verb: String,
    data: Option<PathBuf>,
    topology: Option<PathBuf>,
    prune: bool,
}

impl Options {
    fn parse() -> Result<Self, Fault> {
        let mut arguments = std::env::args().skip(1);
        let Some(verb) = arguments.next() else {
            return Err(Fault::Document(usage()));
        };
        if verb == "--help" || verb == "-h" {
            println!("{}", usage());
            std::process::exit(0);
        }
        let mut options = Self {
            verb,
            data: None,
            topology: None,
            prune: false,
        };
        while let Some(argument) = arguments.next() {
            match argument.as_str() {
                "--data" => {
                    options.data =
                        Some(PathBuf::from(arguments.next().ok_or_else(|| {
                            Fault::Document(String::from("--data needs a folder"))
                        })?));
                }
                "--topology" => {
                    options.topology = Some(PathBuf::from(arguments.next().ok_or_else(|| {
                        Fault::Document(String::from("--topology needs a file"))
                    })?));
                }
                "--prune" => options.prune = true,
                "--help" | "-h" => {
                    println!("{}", usage());
                    std::process::exit(0);
                }
                other => {
                    return Err(Fault::Document(format!(
                        "unknown argument '{other}'\n{}",
                        usage()
                    )));
                }
            }
        }
        Ok(options)
    }

    fn topology_path(&self, layout: &Layout) -> PathBuf {
        self.topology.clone().unwrap_or_else(|| {
            layout
                .site
                .join("deploy")
                .join("cloudflare")
                .join("topology.toml")
        })
    }
}

fn run_derive(document: &Providers, layout: &Layout) -> Result<ExitCode, Fault> {
    let outcome = derive::apply(document, layout)?;
    for path in &outcome.written {
        println!("wrote     {}", path.display());
    }
    for path in &outcome.unchanged {
        println!("unchanged {}", path.display());
    }
    for note in &outcome.notes {
        println!("note      {note}");
    }
    Ok(ExitCode::SUCCESS)
}

async fn run_reconcile(
    document: &Providers,
    layout: &Layout,
    topology_path: &Path,
    prune: bool,
    apply: bool,
) -> Result<ExitCode, Fault> {
    let topology = Topology::load(topology_path)?;
    let Some(cloudflare) = document.cloudflare.as_ref() else {
        return Err(Fault::Document(String::from(
            "cloudflare is absent from the provider document",
        )));
    };
    let client = Client::new(cloudflare)?;
    println!("zone      {}", client.verify().await?);
    for kind in Kind::ALL {
        println!(
            "{:<9} {}",
            kind.slug(),
            if document.fields(kind).is_empty() {
                "not configured"
            } else {
                "configured"
            }
        );
    }
    let plan = reconcile::plan(&client, &topology, prune).await?;
    for note in &plan.notes {
        println!("note      {note}");
    }
    for change in &plan.changes {
        println!("{}", change.line());
    }
    if plan.agrees() {
        println!(
            "plan      the account matches {} ({} write-only secret(s))",
            topology_path.display(),
            plan.writes()
        );
    } else {
        println!(
            "plan      {} change(s), {} write-only secret(s)",
            plan.changes.len() - plan.writes(),
            plan.writes()
        );
    }
    if !apply {
        return Ok(if plan.agrees() {
            ExitCode::SUCCESS
        } else {
            ExitCode::from(2)
        });
    }
    let env =
        std::fs::read_to_string(layout.data.join("env").join("decay.env")).unwrap_or_default();
    let secrets = |name: &str| decay_provision::env_value(&env, name);
    let report = reconcile::apply(&client, &topology, &plan, &secrets).await?;
    for line in &report.done {
        println!("done      {line}");
    }
    for line in &report.failed {
        println!("FAILED    {line}");
    }
    Ok(if report.ok() {
        ExitCode::SUCCESS
    } else {
        ExitCode::from(2)
    })
}

async fn run_verify(document: &Providers) -> Result<ExitCode, Fault> {
    let Some(cloudflare) = document.cloudflare.as_ref() else {
        return Err(Fault::Document(String::from(
            "cloudflare is absent from the provider document",
        )));
    };
    let client = Client::new(cloudflare)?;
    println!("zone      {}", client.verify().await?);
    println!("zone name {}", client.zone_name());
    println!("dns       {} record(s)", client.dns_records().await?.len());
    println!("routes    {} route(s)", client.routes().await?.len());
    println!("buckets   {} bucket(s)", client.buckets().await?.len());
    Ok(ExitCode::SUCCESS)
}

fn check(document: &Providers, layout: &Layout, topology_path: &Path) -> Result<ExitCode, Fault> {
    let mut code = ExitCode::SUCCESS;
    for kind in Kind::ALL {
        let fields = document.fields(kind);
        println!(
            "{:<9} {}",
            kind.slug(),
            if fields.is_empty() {
                String::from("not configured")
            } else {
                fields
                    .iter()
                    .map(|field| format!("{}={}", field.name, field.shown))
                    .collect::<Vec<_>>()
                    .join(" ")
            }
        );
    }
    if !document.complete() {
        println!(
            "note      the document does not fill every section; derive will say which were skipped"
        );
    }
    let stale = derive::drift(document, layout)?;
    if stale.is_empty() {
        println!("derived   every file matches the provider document");
    } else {
        for path in &stale {
            println!("stale     {}", path.display());
        }
        code = ExitCode::from(2);
    }
    let topology = Topology::load(topology_path)?;
    println!(
        "topology  {} · {} dns · {} route · {} bucket · {} secret",
        topology_path.display(),
        topology.dns.len(),
        topology.route.len(),
        topology.bucket.len(),
        topology.secret.len()
    );
    Ok(code)
}

fn discover_data(named: Option<&Path>) -> Result<Layout, Fault> {
    if let Some(named) = named {
        return Layout::discover(named);
    }
    for candidate in ["data", "../data"] {
        let path = PathBuf::from(candidate);
        if path.join("data.bat").is_file() {
            return Layout::discover(&path);
        }
    }
    Err(Fault::Document(format!(
        "no data folder here; pass --data <dir>\n{}",
        usage()
    )))
}

fn usage() -> String {
    String::from(
        "usage: decay-provision <check|derive|plan|apply|verify> [--data <dir>] [--topology <file>] [--prune]\n\
         \n\
         check    validate the document, report stale derived files, validate the topology\n\
         derive   write .env.cloudflare, r2-publish.env, tunnel.token and the origin's Discord block\n\
         plan     compare the Cloudflare account with the topology and print the difference\n\
         apply    perform that plan (secrets are written from data/env/decay.env)\n\
         verify   zone, record, route and bucket counts",
    )
}

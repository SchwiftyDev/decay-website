//! Spec traceability, budgets and schema-inventory gates.
//!
//! This binary is the gate every plan cites. It measures the tree instead of trusting a document:
//! a budget row that cannot be measured is printed as `unmeasured` rather than as a pass, and a
//! migration file that is not in the compiled inventory is a failure.
//!
//! @requirements F-20

#![cfg_attr(test, allow(clippy::unwrap_used, clippy::expect_used, clippy::panic))]

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::process::ExitCode;

use clap::{Parser, Subcommand};

/// Gate runner.
#[derive(Debug, Parser)]
#[command(name = "xtask", version, about = "Decay website gates.")]
struct Cli {
    /// Repository root (the directory containing `Cargo.toml` and `migrations/`).
    #[arg(long, default_value = ".")]
    root: PathBuf,
    /// The gate to run.
    #[command(subcommand)]
    command: Command,
}

/// Available gates.
#[derive(Debug, Subcommand)]
enum Command {
    /// Measure every declared budget and fail on a measured violation.
    Budget,
    /// Compare the compiled migration inventory to `migrations/`.
    SchemaInventory,
    /// Check that every requirement names a module and a test that exists.
    Traceability,
    /// Verify an Ed25519 signature over a deploy manifest; an unsigned manifest is refused.
    ManifestVerify {
        /// The manifest bytes that were signed.
        manifest: PathBuf,
        /// A file holding the signature as lower-case hex.
        signature: PathBuf,
        /// The signing key's public half, 32 bytes as lower-case hex.
        #[arg(long)]
        key: String,
    },
}

fn main() -> ExitCode {
    match run() {
        Ok(code) => code,
        Err(message) => {
            eprintln!("xtask: {message}");
            ExitCode::FAILURE
        }
    }
}

fn run() -> Result<ExitCode, String> {
    let cli = Cli::parse();
    let root = cli.root.as_path();
    match cli.command {
        Command::Budget => budget(root),
        Command::SchemaInventory => schema_inventory(root),
        Command::Traceability => traceability(root),
        Command::ManifestVerify {
            manifest,
            signature,
            key,
        } => manifest_verify(&manifest, &signature, &key),
    }
}

fn read(path: &Path) -> Result<String, String> {
    std::fs::read_to_string(path).map_err(|error| format!("{}: {error}", path.display()))
}

// ---------------------------------------------------------------- budget

fn budget(root: &Path) -> Result<ExitCode, String> {
    let spec: toml::Value = toml::from_str(&read(&root.join("spec/budgets.toml"))?)
        .map_err(|error| format!("spec/budgets.toml: {error}"))?;
    let (static_total, single_asset) = tree_bytes(&root.join("static"))?;
    let (javascript_total, javascript_file) = extension_bytes(&root.join("static"), "js")?;
    let dependencies = direct_dependencies(&root.join("Cargo.toml"))?;
    // The product only: xtask's own source contains the search token, and a gate that counts
    // itself is measuring the wrong tree.
    let unsafe_blocks = count_unsafe_blocks(&root.join("crates/decay-web/src"))?;
    let surfaces = mounted_surfaces(&root.join("crates/decay-web/src/routes/surfaces.rs"))?;
    let external = external_requests(&root.join("static"))?;

    let mut failed = false;
    let mut report = Vec::new();
    let mut check = |line: &str, measured: i64, limit: Option<i64>, note: &str| {
        let state = match limit {
            Some(limit) if measured > limit => {
                failed = true;
                "OVER"
            }
            Some(_) => "ok",
            None => "unmeasured",
        };
        report.push(format!(
            "{line:<28} {measured:>10} {:<10} {note}",
            limit.map_or_else(|| "-".to_owned(), |value| value.to_string())
        ));
        if state == "OVER" {
            report.push(format!("  {line} is over its declared limit"));
        }
    };

    check(
        "static_total_bytes",
        static_total,
        number(&spec, "assets", "static_total_bytes"),
        "",
    );
    check(
        "single_asset_bytes",
        single_asset,
        number(&spec, "assets", "single_asset_bytes"),
        "",
    );
    check(
        "javascript_bytes",
        javascript_file,
        number(&spec, "web", "javascript_bytes"),
        "largest single script",
    );
    check(
        "javascript_total_bytes",
        javascript_total,
        number(&spec, "web", "javascript_total_bytes"),
        "all shipped scripts",
    );
    check(
        "mounted_surfaces",
        surfaces,
        number(&spec, "code", "mounted_surfaces"),
        "declared in routes/surfaces.rs",
    );
    check(
        "direct_dependencies",
        dependencies,
        number(&spec, "code", "direct_dependencies"),
        "workspace.dependencies",
    );
    check(
        "unsafe_blocks",
        unsafe_blocks,
        number(&spec, "code", "unsafe_blocks"),
        "forbidden entirely",
    );
    check(
        "third_party_requests",
        external,
        number(&spec, "web", "third_party_requests"),
        "absolute URLs in static assets",
    );
    report.push(format!(
        "{:<28} {:>10} {:<10} needs a render; not claimed as a pass",
        "html_uncompressed_bytes", "-", "-"
    ));

    println!("{:<28} {:>10} {:<10}", "budget", "measured", "declared");
    for line in report {
        println!("{line}");
    }
    Ok(if failed {
        ExitCode::FAILURE
    } else {
        ExitCode::SUCCESS
    })
}

fn number(spec: &toml::Value, table: &str, key: &str) -> Option<i64> {
    spec.get(table)
        .and_then(|value| value.get(key))
        .and_then(toml::Value::as_integer)
}

fn tree_bytes(root: &Path) -> Result<(i64, i64), String> {
    let mut total = 0_i64;
    let mut largest = 0_i64;
    for entry in walkdir::WalkDir::new(root)
        .into_iter()
        .filter_map(Result::ok)
    {
        if !entry.file_type().is_file() {
            continue;
        }
        let size = i64::try_from(
            entry
                .metadata()
                .map_err(|error| format!("{}: {error}", entry.path().display()))?
                .len(),
        )
        .unwrap_or(i64::MAX);
        total += size;
        largest = largest.max(size);
    }
    Ok((total, largest))
}
/// `(total, largest)` over files with one extension.
fn extension_bytes(root: &Path, extension: &str) -> Result<(i64, i64), String> {
    let mut total = 0_i64;
    let mut largest = 0_i64;
    for entry in walkdir::WalkDir::new(root)
        .into_iter()
        .filter_map(Result::ok)
    {
        if !entry.file_type().is_file() {
            continue;
        }
        if entry
            .path()
            .extension()
            .is_some_and(|value| value == extension)
        {
            let size = i64::try_from(
                entry
                    .metadata()
                    .map_err(|error| format!("{}: {error}", entry.path().display()))?
                    .len(),
            )
            .unwrap_or(i64::MAX);
            total += size;
            largest = largest.max(size);
        }
    }
    Ok((total, largest))
}

fn count_unsafe_blocks(root: &Path) -> Result<i64, String> {
    let mut count = 0_i64;
    for entry in walkdir::WalkDir::new(root)
        .into_iter()
        .filter_map(Result::ok)
    {
        if !entry.file_type().is_file()
            || entry.path().extension().is_none_or(|value| value != "rs")
            || entry.path().to_string_lossy().contains("\\target\\")
        {
            continue;
        }
        let text = read(entry.path())?;
        count += i64::try_from(text.matches("unsafe {").count()).unwrap_or(i64::MAX);
    }
    Ok(count)
}

fn external_requests(root: &Path) -> Result<i64, String> {
    let mut count = 0_i64;
    for entry in walkdir::WalkDir::new(root)
        .into_iter()
        .filter_map(Result::ok)
    {
        if !entry.file_type().is_file() {
            continue;
        }
        let extension = entry.path().extension().and_then(|value| value.to_str());
        if !matches!(extension, Some("html" | "css" | "js" | "svg")) {
            continue;
        }
        let text = read(entry.path())?;
        // A namespace declaration is not a request: `xmlns="http://www.w3.org/2000/svg"` is the
        // SVG spec's fixed string, and counting it would make every icon a third-party fetch.
        for line in text.lines() {
            for url in line.split(['"', '\'', '(', ')', ' ', '<', '>']) {
                let Some(rest) = url
                    .strip_prefix("https://")
                    .or_else(|| url.strip_prefix("http://"))
                else {
                    continue;
                };
                if rest.starts_with("www.w3.org/") || rest.starts_with("schema.org/") {
                    continue;
                }
                if rest.contains('.') {
                    count += 1;
                }
            }
        }
    }
    Ok(count)
}

fn direct_dependencies(manifest: &Path) -> Result<i64, String> {
    let parsed: toml::Value = toml::from_str(&read(manifest)?)
        .map_err(|error| format!("{}: {error}", manifest.display()))?;
    let count = parsed
        .get("workspace")
        .and_then(|workspace| workspace.get("dependencies"))
        .and_then(toml::Value::as_table)
        .map_or(0, toml::Table::len);
    Ok(i64::try_from(count).unwrap_or(i64::MAX))
}

/// Count the variants in `PublicSurface::ALL`, which is the one place the mounted surface count lives.
fn mounted_surfaces(path: &Path) -> Result<i64, String> {
    let text = read(path)?;
    let start = text
        .find("pub const ALL: [Self;")
        .ok_or("routes/surfaces.rs has no PublicSurface::ALL")?;
    let rest = &text[start..];
    let end = rest.find("];").ok_or("PublicSurface::ALL is not closed")?;
    Ok(i64::try_from(rest[..end].matches("Self::").count()).unwrap_or(i64::MAX))
}

// ---------------------------------------------------------- schema inventory

fn schema_inventory(root: &Path) -> Result<ExitCode, String> {
    let directory = root.join("migrations");
    let mut files: Vec<String> = std::fs::read_dir(&directory)
        .map_err(|error| format!("{}: {error}", directory.display()))?
        .filter_map(|entry| {
            let path = entry.ok()?.path();
            if path.extension()? != "sql" {
                return None;
            }
            Some(path.file_name()?.to_string_lossy().into_owned())
        })
        .collect();
    files.sort();

    let schema = read(&root.join("crates/decay-web/src/data/schema.rs"))?;
    let listed: Vec<String> = schema
        .lines()
        .filter_map(|line| {
            let line = line.trim();
            if line.starts_with('"') && line.ends_with("\",") && line.contains(".sql") {
                line.split('"').nth(1).map(str::to_owned)
            } else {
                None
            }
        })
        .collect();

    let mut failed = false;
    for file in &files {
        if !listed.contains(file) {
            println!("missing from schema.rs: {file}");
            failed = true;
        }
    }
    for name in &listed {
        if !files.contains(name) {
            println!("listed but not on disk: {name}");
            failed = true;
        }
    }
    if listed != files {
        println!("order or content differs between schema.rs and migrations/");
        failed = true;
    }
    println!(
        "{} migration files, {} compiled entries",
        files.len(),
        listed.len()
    );
    Ok(if failed {
        ExitCode::FAILURE
    } else {
        ExitCode::SUCCESS
    })
}

// ------------------------------------------------------------- traceability

fn traceability(root: &Path) -> Result<ExitCode, String> {
    let spec: toml::Value = toml::from_str(&read(&root.join("spec/requirements.toml"))?)
        .map_err(|error| format!("spec/requirements.toml: {error}"))?;
    let declared =
        validate_requirements(&spec).map_err(|error| format!("spec/requirements.toml: {error}"))?;
    let requirements = spec
        .get("requirement")
        .and_then(toml::Value::as_array)
        .ok_or("spec/requirements.toml has no [[requirement]]")?;
    let (functions, annotated) = scan_sources(&root.join("crates"))?;
    let known: BTreeSet<String> = requirements
        .iter()
        .filter_map(|entry| entry.get("id")?.as_str().map(str::to_owned))
        .collect();

    let mut failed = false;
    let mut checked = 0_usize;
    for requirement in requirements {
        let id = requirement
            .get("id")
            .and_then(toml::Value::as_str)
            .ok_or("a requirement has no id")?;
        checked += 1;
        for module in requirement
            .get("modules")
            .and_then(toml::Value::as_array)
            .into_iter()
            .flatten()
            .filter_map(toml::Value::as_str)
        {
            let path = root.join("crates/decay-web/src").join(module);
            if !path.exists() && !module.contains("xtask") {
                println!("{id}: module {module} does not exist");
                failed = true;
            }
        }
        for test in requirement
            .get("tests")
            .and_then(toml::Value::as_array)
            .into_iter()
            .flatten()
            .filter_map(toml::Value::as_str)
        {
            if !functions.contains(test) {
                println!("{id}: test {test} does not exist");
                failed = true;
            }
        }
    }

    for (id, files) in &annotated {
        if !known.contains(id) {
            println!("unknown @requirements id {id} in {files:?}");
            failed = true;
        }
    }

    debug_assert_eq!(checked, declared);
    println!(
        "{checked} requirements, {} annotated source ids, {} functions",
        annotated.len(),
        functions.len()
    );
    Ok(if failed {
        ExitCode::FAILURE
    } else {
        ExitCode::SUCCESS
    })
}

type Sources = (BTreeSet<String>, BTreeMap<String, BTreeSet<String>>);

/// Every function name and every `@requirements` annotation under `crates/`.
fn scan_sources(root: &Path) -> Result<Sources, String> {
    let mut functions = BTreeSet::new();
    let mut annotated: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
    for entry in walkdir::WalkDir::new(root)
        .into_iter()
        .filter_map(Result::ok)
    {
        if !entry.file_type().is_file()
            || entry.path().extension().is_none_or(|value| value != "rs")
            || entry.path().to_string_lossy().contains("\\target\\")
        {
            continue;
        }
        let text = read(entry.path())?;
        for line in text.lines() {
            let trimmed = line.trim();
            if let Some(rest) = trimmed
                .strip_prefix("fn ")
                .or_else(|| trimmed.strip_prefix("async fn "))
                && let Some(name) = rest.split(['(', '<', ' ']).next()
            {
                functions.insert(name.to_owned());
            }
            if let Some(rest) = trimmed.strip_prefix("//! @requirements ") {
                let file = entry
                    .path()
                    .strip_prefix(root)
                    .unwrap_or(entry.path())
                    .to_string_lossy()
                    .into_owned();
                for id in rest.split([',', ' ']).filter(|part| !part.is_empty()) {
                    annotated
                        .entry(id.trim().to_owned())
                        .or_default()
                        .insert(file.clone());
                }
            }
        }
    }
    Ok((functions, annotated))
}

// ------------------------------------------------------------ manifest gate

/// Verify a detached Ed25519 signature over the manifest bytes.
///
/// An empty or malformed signature is an error, not a pass: the deploy gate fails closed, which is
/// the whole point of W36.
fn verify_signature(bytes: &[u8], signature_hex: &str, key_hex: &str) -> Result<bool, String> {
    let signature = hex::decode(signature_hex.trim())
        .map_err(|error| format!("signature is not hex: {error}"))?;
    let key = hex::decode(key_hex.trim()).map_err(|error| format!("key is not hex: {error}"))?;
    let key: [u8; 32] = key
        .try_into()
        .map_err(|_| "the public key must be exactly 32 bytes".to_owned())?;
    let signature: [u8; 64] = signature
        .try_into()
        .map_err(|_| "the signature must be exactly 64 bytes".to_owned())?;
    let key = ed25519_dalek::VerifyingKey::from_bytes(&key)
        .map_err(|error| format!("invalid public key: {error}"))?;
    Ok(key
        .verify_strict(bytes, &ed25519_dalek::Signature::from_bytes(&signature))
        .is_ok())
}

fn manifest_verify(manifest: &Path, signature: &Path, key: &str) -> Result<ExitCode, String> {
    let bytes =
        std::fs::read(manifest).map_err(|error| format!("{}: {error}", manifest.display()))?;
    let signature = read(signature)?;
    if verify_signature(&bytes, &signature, key)? {
        println!("manifest verified: {} bytes", bytes.len());
        Ok(ExitCode::SUCCESS)
    } else {
        println!("manifest signature does not verify");
        Ok(ExitCode::FAILURE)
    }
}

/// Structural completeness of the requirement registry itself.
fn validate_requirements(spec: &toml::Value) -> Result<usize, String> {
    let requirements = spec
        .get("requirement")
        .and_then(toml::Value::as_array)
        .ok_or("no [[requirement]] entries")?;
    let mut seen = BTreeSet::new();
    for requirement in requirements {
        let id = requirement
            .get("id")
            .and_then(toml::Value::as_str)
            .ok_or("a requirement has no id")?;
        if !seen.insert(id.to_owned()) {
            return Err(format!("duplicate requirement id {id}"));
        }
        for field in ["title", "tier", "target_tier"] {
            let value = requirement
                .get(field)
                .and_then(toml::Value::as_str)
                .ok_or_else(|| format!("{id} has no {field}"))?;
            if value.trim().is_empty() {
                return Err(format!("{id} has an empty {field}"));
            }
        }
        for field in ["modules", "tests"] {
            let values = requirement
                .get(field)
                .and_then(toml::Value::as_array)
                .ok_or_else(|| format!("{id} has no {field}"))?;
            if values.is_empty() {
                return Err(format!("{id} names no {field}"));
            }
        }
    }
    Ok(requirements.len())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn f20_surface_count_reads_the_enum() {
        let sample = "    pub const ALL: [Self; 3] = [\n        Self::A,\n        Self::B,\n        Self::C,\n    ];";
        let directory = std::env::temp_dir().join("decay-xtask-surfaces.rs");
        std::fs::write(&directory, sample).unwrap();
        assert_eq!(mounted_surfaces(&directory).unwrap(), 3);
    }

    #[test]
    fn f20_number_reads_only_integers() {
        let spec: toml::Value =
            toml::from_str("[code]\nmounted_surfaces = 46\nname = \"x\"\n").unwrap();
        assert_eq!(number(&spec, "code", "mounted_surfaces"), Some(46));
        assert_eq!(number(&spec, "code", "name"), None);
        assert_eq!(number(&spec, "missing", "mounted_surfaces"), None);
    }

    #[test]
    fn f20_unsigned_manifest_is_rejected() {
        let key = "11".repeat(32);
        assert!(verify_signature(b"{}", "", &key).is_err());
        assert!(verify_signature(b"{}", "00", &key).is_err());
        let signing = ed25519_dalek::SigningKey::from_bytes(&[7_u8; 32]);
        let signature = ed25519_dalek::Signer::sign(&signing, b"{}");
        let good = hex::encode(signature.to_bytes());
        let public = hex::encode(signing.verifying_key().to_bytes());
        assert_eq!(verify_signature(b"{}", &good, &public), Ok(true));
        assert_eq!(
            verify_signature(b"{}", &good, &key).map_err(|_| ()),
            Ok(false)
        );
    }

    #[test]
    fn f20_requirement_registry_is_complete() {
        let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../spec/requirements.toml");
        let parsed: toml::Value = toml::from_str(&read(&path).unwrap()).unwrap();
        assert!(validate_requirements(&parsed).unwrap() >= 20);

        let mut broken = parsed.clone();
        if let Some(entries) = broken
            .get_mut("requirement")
            .and_then(toml::Value::as_array_mut)
            && let Some(first) = entries.first_mut()
        {
            first["tests"] = toml::Value::Array(Vec::new());
        }
        assert!(validate_requirements(&broken).is_err());
    }

    #[test]
    fn f20_manifest_listing_ignores_include_paths() {
        let sample = "    (\n        \"0001_foundation.sql\",\n        include_str!(concat!(\n            env!(\"CARGO_MANIFEST_DIR\"),\n            \"/../../migrations/0001_foundation.sql\"\n        )),\n    ),";
        let listed: Vec<&str> = sample
            .lines()
            .filter_map(|line| {
                let line = line.trim();
                if line.starts_with('"') && line.ends_with("\",") && line.contains(".sql") {
                    line.split('"').nth(1)
                } else {
                    None
                }
            })
            .collect();
        assert_eq!(listed, vec!["0001_foundation.sql"]);
    }
}

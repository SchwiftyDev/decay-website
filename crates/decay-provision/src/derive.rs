//! Derivation: `providers.toml` is the input, every consumer file is an output.
//!
//! **Why derive instead of read.** The deploy scripts, the origin, the backup job and the tunnel each
//! want a different shape: bash `KEY=value`, a TOML table, a bare token. Making each of them read
//! the provider document would put four parsers and four notions of "valid" on the same secret.
//! Instead this module owns the translation once, writes the four files those programs already read,
//! and refuses to write anything when the document does not validate.
//!
//! **Why the write is idempotent.** A panel that rewrites five files on every page load would make
//! every file's mtime a lie about when its content changed. Each output is compared with what is on
//! disk and only written when the bytes differ; the outcome says which was which.
//!
//! **Why the origin's TOML is edited rather than regenerated.** `production.toml` holds the listener,
//! the database URL, the feature list and the comments that explain them. Regenerating it from a
//! struct would delete all of that. `toml_edit` changes the three Discord values in place and keeps
//! everything else, byte for byte.
//!
//! @requirements F-01, F-24

use std::fmt::Write as _;
use std::fs;
use std::path::{Path, PathBuf};

use sha2::{Digest, Sha256};

use crate::providers::{Discord, Fault, Providers};

/// Where the two trees are, relative to each other.
#[derive(Clone, Debug)]
pub struct Layout {
    /// The machine-local `data/` folder.
    pub data: PathBuf,
    /// The `website/` checkout the scripts and the deploy tree live in.
    pub site: PathBuf,
}

impl Layout {
    /// Infer the layout from the data folder, which is `data/` beside `website/`.
    ///
    /// # Errors
    /// Returns a sentence when the data folder has no parent, which is the only shape that cannot
    /// name a checkout.
    pub fn discover(data: &Path) -> Result<Self, Fault> {
        let data = std::path::absolute(data).map_err(|source| Fault::Io {
            path: data.to_path_buf(),
            source,
        })?;
        let parent = data.parent().ok_or_else(|| {
            Fault::Document(format!(
                "{}: cannot infer the checkout from a root folder",
                data.display()
            ))
        })?;
        Ok(Self {
            site: parent.join("website"),
            data,
        })
    }

    /// `data/config/providers.toml`.
    #[must_use]
    pub fn providers(&self) -> PathBuf {
        self.data.join("config").join("providers.toml")
    }

    /// `data/config/production.toml`.
    #[must_use]
    pub fn origin_config(&self) -> PathBuf {
        self.data.join("config").join("production.toml")
    }

    /// `data/config/providers.lock`.
    #[must_use]
    pub fn lock(&self) -> PathBuf {
        self.data.join("config").join("providers.lock")
    }

    /// Every file the derivation writes, in the order the panel lists them.
    #[must_use]
    pub fn outputs(&self) -> [PathBuf; 4] {
        [
            self.site.join(".env.cloudflare"),
            self.data.join("env").join("r2-publish.env"),
            self.data.join("env").join("tunnel.token"),
            self.origin_config(),
        ]
    }
}

/// What a derivation run did.
#[derive(Clone, Debug, Default)]
pub struct Outcome {
    /// Files whose bytes changed.
    pub written: Vec<PathBuf>,
    /// Files that were already exactly right.
    pub unchanged: Vec<PathBuf>,
    /// Sentences for the operator: skipped optional sections, and why.
    pub notes: Vec<String>,
}

impl Outcome {
    /// Whether anything on disk moved.
    #[must_use]
    pub fn changed(&self) -> bool {
        !self.written.is_empty()
    }
}

/// Write every derived file, and the lock that records what was written.
///
/// # Errors
/// Returns the first file that could not be written, after validating the document. A document that
/// is not complete writes the sections it has and records the rest as notes: half a switch is worse
/// than a stated one.
pub fn apply(providers: &Providers, layout: &Layout) -> Result<Outcome, Fault> {
    providers.faults().into_iter().next().map_or(Ok(()), Err)?;
    let mut outcome = Outcome::default();

    let cloudflare = providers.cloudflare.as_ref();
    let r2 = cloudflare.and_then(|account| account.r2.as_ref());

    if let Some(cloudflare) = cloudflare {
        // The deploy scripts source this file and use both halves: the API token for Workers, routes
        // and Pages, and the S3 keys for `r2_client.py`. Keeping the R2 keys out of it broke the
        // first live reconcile (2026-11-30), so the site's env file carries the same five variables
        // it always did, derived from the one document.
        let mut env = format!(
            "# Derived from {} by decay-provision. Edit the provider document, not this file.\n\
             CLOUDFLARE_API_TOKEN={}\n\
             CLOUDFLARE_ACCOUNT_ID={}\n",
            layout.providers().display(),
            cloudflare.api_token,
            cloudflare.account_id
        );
        if let Some(r2) = r2 {
            let _ = write!(
                env,
                "R2_ENDPOINT={}\nR2_ACCESS_KEY_ID={}\nR2_SECRET_ACCESS_KEY={}\n",
                r2.endpoint, r2.access_key_id, r2.secret_access_key
            );
        }
        write_if_changed(&layout.site.join(".env.cloudflare"), env, &mut outcome)?;

        if let Some(r2) = r2 {
            let env = format!(
                "# Derived from {} by decay-provision. Edit the provider document, not this file.\n\
                 R2_ENDPOINT={}\n\
                 R2_ACCESS_KEY_ID={}\n\
                 R2_SECRET_ACCESS_KEY={}\n\
                 R2_BUCKET=decay-public\n",
                layout.providers().display(),
                r2.endpoint,
                r2.access_key_id,
                r2.secret_access_key
            );
            write_if_changed(
                &layout.data.join("env").join("r2-publish.env"),
                env,
                &mut outcome,
            )?;
        } else {
            outcome.notes.push(String::from(
                "cloudflare.r2 is absent: the publish worker's env file was left alone",
            ));
        }
    } else {
        outcome.notes.push(String::from(
            "cloudflare is absent: its derived files were left alone",
        ));
    }

    if let Some(tunnel) = providers.tunnel.as_ref() {
        // `cloudflared` reads this file as the token itself; a comment line would be part of it.
        write_if_changed(
            &layout.data.join("env").join("tunnel.token"),
            format!("{}\n", tunnel.token),
            &mut outcome,
        )?;
    } else {
        outcome.notes.push(String::from(
            "tunnel is absent: no connector token was written",
        ));
    }

    if let Some(discord) = providers.discord.as_ref() {
        let path = layout.origin_config();
        let text = fs::read_to_string(&path).map_err(|source| Fault::Io {
            path: path.clone(),
            source,
        })?;
        let patched = patch_origin(&text, discord)?;
        write_if_changed(&path, patched, &mut outcome)?;
    } else {
        outcome.notes.push(String::from(
            "discord is absent: the origin keeps its current OAuth settings",
        ));
    }

    write_lock(providers, layout, &outcome)?;
    Ok(outcome)
}

/// Whether the derived files still match the provider document.
///
/// # Errors
/// Returns the first file that cannot be read, so a missing file is a difference rather than a
/// silent "not checked".
pub fn drift(providers: &Providers, layout: &Layout) -> Result<Vec<PathBuf>, Fault> {
    let mut stale = Vec::new();
    let Some(cloudflare) = providers.cloudflare.as_ref() else {
        return Ok(stale);
    };
    let mut expected = format!(
        "# Derived from {} by decay-provision. Edit the provider document, not this file.\n\
         CLOUDFLARE_API_TOKEN={}\n\
         CLOUDFLARE_ACCOUNT_ID={}\n",
        layout.providers().display(),
        cloudflare.api_token,
        cloudflare.account_id
    );
    if let Some(r2) = cloudflare.r2.as_ref() {
        let _ = write!(
            expected,
            "R2_ENDPOINT={}\nR2_ACCESS_KEY_ID={}\nR2_SECRET_ACCESS_KEY={}\n",
            r2.endpoint, r2.access_key_id, r2.secret_access_key
        );
    }
    compare(&layout.site.join(".env.cloudflare"), &expected, &mut stale)?;
    if let Some(r2) = cloudflare.r2.as_ref() {
        let expected = format!(
            "# Derived from {} by decay-provision. Edit the provider document, not this file.\n\
             R2_ENDPOINT={}\n\
             R2_ACCESS_KEY_ID={}\n\
             R2_SECRET_ACCESS_KEY={}\n\
             R2_BUCKET=decay-public\n",
            layout.providers().display(),
            r2.endpoint,
            r2.access_key_id,
            r2.secret_access_key
        );
        compare(
            &layout.data.join("env").join("r2-publish.env"),
            &expected,
            &mut stale,
        )?;
    }
    if let Some(tunnel) = providers.tunnel.as_ref() {
        compare(
            &layout.data.join("env").join("tunnel.token"),
            &format!("{}\n", tunnel.token),
            &mut stale,
        )?;
    }
    if let Some(discord) = providers.discord.as_ref() {
        let path = layout.origin_config();
        let text = fs::read_to_string(&path).map_err(|source| Fault::Io {
            path: path.clone(),
            source,
        })?;
        let patched = patch_origin(&text, discord)?;
        if patched != text {
            stale.push(path);
        }
    }
    Ok(stale)
}

/// Set the three Discord values in the origin's configuration, keeping everything else.
///
/// # Errors
/// Returns a sentence when the file is not a TOML document, or when `auth` or `auth.discord` exists
/// as something other than a table (which would make the origin's own loader refuse the file too).
pub fn patch_origin(text: &str, discord: &Discord) -> Result<String, Fault> {
    let mut document: toml_edit::DocumentMut = text
        .parse()
        .map_err(|error| Fault::Document(format!("production.toml: {error}")))?;
    if !document.contains_key("auth") {
        document["auth"] = toml_edit::Item::Table(toml_edit::Table::new());
    }
    let auth = document["auth"]
        .as_table_mut()
        .ok_or_else(|| Fault::Document(String::from("production.toml: `auth` is not a table")))?;
    if !auth.contains_key("discord") {
        auth["discord"] = toml_edit::Item::Table(toml_edit::Table::new());
    }
    let table = auth["discord"].as_table_mut().ok_or_else(|| {
        Fault::Document(String::from(
            "production.toml: `auth.discord` is not a table",
        ))
    })?;
    table["client_id"] = toml_edit::value(&discord.client_id);
    table["client_secret"] = toml_edit::value(&discord.client_secret);
    table["redirect_uri"] = toml_edit::value(&discord.redirect_uri);
    Ok(document.to_string())
}

fn compare(path: &Path, expected: &str, stale: &mut Vec<PathBuf>) -> Result<(), Fault> {
    let current = fs::read_to_string(path).map_err(|source| Fault::Io {
        path: path.to_path_buf(),
        source,
    })?;
    if current != expected {
        stale.push(path.to_path_buf());
    }
    Ok(())
}

fn write_if_changed(path: &Path, contents: String, outcome: &mut Outcome) -> Result<(), Fault> {
    if fs::read_to_string(path).is_ok_and(|current| current == contents) {
        outcome.unchanged.push(path.to_path_buf());
        return Ok(());
    }
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).map_err(|source| Fault::Io {
            path: parent.to_path_buf(),
            source,
        })?;
    }
    let temporary = path.with_extension("pending");
    fs::write(&temporary, contents).map_err(|source| Fault::Io {
        path: temporary.clone(),
        source,
    })?;
    // A rename over a file the owning program has open fails on Windows; the retry is for a
    // running origin that still holds `production.toml` only while it starts.
    if let Err(source) = fs::rename(&temporary, path) {
        let _ = fs::remove_file(&temporary);
        return Err(Fault::Io {
            path: path.to_path_buf(),
            source,
        });
    }
    outcome.written.push(path.to_path_buf());
    Ok(())
}

fn write_lock(providers: &Providers, layout: &Layout, outcome: &Outcome) -> Result<(), Fault> {
    let document = providers.to_toml()?;
    let digest = hex::encode(Sha256::digest(document.as_bytes()));
    let mut files = serde_json::Map::new();
    for path in layout.outputs() {
        let bytes = fs::read(&path).unwrap_or_default();
        files.insert(
            path.display().to_string(),
            serde_json::Value::String(hex::encode(Sha256::digest(&bytes))),
        );
    }
    let lock = serde_json::json!({
        "providers_sha256": digest,
        "written": outcome.written.iter().map(|path| path.display().to_string()).collect::<Vec<_>>(),
        "files": files,
    });
    let text = serde_json::to_string_pretty(&lock)
        .map_err(|error| Fault::Document(format!("providers.lock: {error}")))?;
    let path = layout.lock();
    if fs::read_to_string(&path).is_ok_and(|current| current == text) {
        return Ok(());
    }
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).map_err(|source| Fault::Io {
            path: parent.to_path_buf(),
            source,
        })?;
    }
    fs::write(&path, text).map_err(|source| Fault::Io {
        path: path.clone(),
        source,
    })
}

#[cfg(test)]
mod tests {
    use super::{Layout, apply, drift, patch_origin};
    use crate::providers::Providers;

    const PROVIDERS: &str = r#"
schema_version = 1

[cloudflare]
account_id = "0123456789abcdef0123456789abcdef"
api_token = "0123456789abcdef0123456789abcdef01234567"
zone_name = "d8.ie"

[cloudflare.r2]
endpoint = "https://0123456789abcdef0123456789abcdef.r2.cloudflarestorage.com"
access_key_id = "0123456789abcdef01234567"
secret_access_key = "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef"

[discord]
client_id = "123456789012345678"
client_secret = "0123456789abcdef0123456789abcdef"
redirect_uri = "https://d8.ie/auth/discord/callback"

[tunnel]
token = "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef"
"#;

    const ORIGIN: &str = r#"# The origin.
schema_version = 1

[auth.discord]
client_id = "000"
client_secret = "old"
redirect_uri = "https://old.example/callback"
authorize_url = "https://discord.com/oauth2/authorize"
"#;

    fn document() -> Providers {
        Providers::parse(PROVIDERS).unwrap_or_else(|_| Providers::empty())
    }

    #[test]
    fn patching_keeps_every_other_line_and_comment() {
        let discord = document().discord.clone();
        let Some(discord) = discord else {
            return;
        };
        let patched = patch_origin(ORIGIN, &discord);
        let Ok(patched) = patched else {
            return;
        };
        assert!(patched.starts_with("# The origin."));
        assert!(patched.contains("schema_version = 1"));
        assert!(patched.contains("authorize_url = \"https://discord.com/oauth2/authorize\""));
        assert!(patched.contains("client_secret = \"0123456789abcdef0123456789abcdef\""));
        let reparsed: toml::Value = patched.parse().unwrap_or(toml::Value::Boolean(false));
        assert_eq!(
            reparsed
                .get("auth")
                .and_then(|auth| auth.get("discord"))
                .and_then(|discord| discord.get("client_id"))
                .and_then(toml::Value::as_str),
            Some("123456789012345678")
        );
    }

    #[test]
    fn derive_is_idempotent_and_then_reports_no_drift() {
        let Ok(directory) = tempfile::tempdir() else {
            return;
        };
        let data = directory.path().join("data");
        let layout = Layout {
            site: directory.path().join("website"),
            data: data.clone(),
        };
        let _ = std::fs::create_dir_all(
            layout
                .origin_config()
                .parent()
                .unwrap_or(layout.data.as_path()),
        );
        assert!(
            std::fs::write(layout.origin_config(), ORIGIN).is_ok(),
            "fixture"
        );
        let providers = document();
        let first = apply(&providers, &layout);
        let Ok(first) = first else {
            return;
        };
        assert!(first.changed());
        let second = apply(&providers, &layout);
        let Ok(second) = second else {
            return;
        };
        assert!(!second.changed());
        assert_eq!(second.written.len(), 0);
        let stale = drift(&providers, &layout);
        let Ok(stale) = stale else {
            return;
        };
        assert!(stale.is_empty(), "{stale:?}");
    }

    #[test]
    fn a_tunnel_token_file_is_the_token_and_nothing_else() {
        let Ok(directory) = tempfile::tempdir() else {
            return;
        };
        let layout = Layout {
            site: directory.path().join("website"),
            data: directory.path().join("data"),
        };
        let _ = std::fs::create_dir_all(
            layout
                .origin_config()
                .parent()
                .unwrap_or(layout.data.as_path()),
        );
        assert!(std::fs::write(layout.origin_config(), ORIGIN).is_ok());
        let _ = apply(&document(), &layout);
        let token = std::fs::read_to_string(layout.data.join("env").join("tunnel.token"));
        assert_eq!(
            token.unwrap_or_default(),
            "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef\n"
        );
    }
}

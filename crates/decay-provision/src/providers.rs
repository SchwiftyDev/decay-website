//! `providers.toml`: the one file that says which third-party accounts this machine uses.
//!
//! **Why one file and not six environment variables.** Cloudflare, R2, Discord and the tunnel were
//! each configured where their first consumer happened to live: the deploy scripts read
//! `website/.env.cloudflare`, the origin read `data/config/production.toml`, the backup job read its
//! own env file, and the tunnel token sat in a fifth place. Switching an account meant knowing all
//! five and editing them in the right order. This module makes the set a document: one schema, one
//! validation pass, one atomic write, and `derive` regenerates every consumer from it.
//!
//! **Why the secrets live in the file.** They have to live somewhere, and the alternative - a
//! keyring per consumer - multiplies the places a rotation can be half-applied. The file is under
//! `data/`, which is outside every checkout, and the writer keeps a single `.bak` so a mistyped
//! token is recoverable without a ceremony. `masked` is the only view the panel renders, and the
//! `Debug` implementation is deliberately absent: a struct that prints its own secret is one
//! `{:?}` away from a log line.
//!
//! @requirements F-01, F-24

use std::fmt;
use std::fs;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

/// The schema version this build writes and reads.
pub const SCHEMA_VERSION: u32 = 1;

/// Everything that can be wrong with a provider document.
#[derive(Debug, thiserror::Error)]
pub enum Fault {
    /// A file could not be read or written.
    #[error("{path}: {source}")]
    Io {
        /// The path the operation named.
        path: PathBuf,
        /// The operating system's reason.
        #[source]
        source: std::io::Error,
    },
    /// The document is not TOML, or not this schema.
    #[error("{0}")]
    Document(String),
    /// One field is present but unusable.
    #[error("{provider}.{field}: {problem}")]
    Field {
        /// The provider section, e.g. `cloudflare`.
        provider: &'static str,
        /// The field name as the file spells it.
        field: &'static str,
        /// What is wrong with it, in a sentence a person can act on.
        problem: String,
    },
    /// The API answered with an error envelope.
    #[error("cloudflare {status}: {message} (code {code})")]
    Api {
        /// The HTTP status.
        status: u16,
        /// Cloudflare's numeric error code, or 0 when the answer carried none.
        code: i64,
        /// The first message in the envelope.
        message: String,
    },
    /// The request could not be made or the answer was not JSON.
    #[error("{0}")]
    Transport(String),
}

impl Fault {
    /// A field fault, for the validators below.
    fn field(provider: &'static str, field: &'static str, problem: impl Into<String>) -> Self {
        Self::Field {
            provider,
            field,
            problem: problem.into(),
        }
    }
}

/// The provider sections a document can hold.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Kind {
    /// The Cloudflare account: API token, zone, and the R2 S3 keys.
    Cloudflare,
    /// The Discord OAuth application.
    Discord,
    /// The Cloudflare Tunnel connector's token.
    Tunnel,
}

impl Kind {
    /// Every kind, in the order the panel lists them.
    pub const ALL: [Self; 3] = [Self::Cloudflare, Self::Discord, Self::Tunnel];

    /// The section name in the file, and the path segment in the panel.
    #[must_use]
    pub const fn slug(self) -> &'static str {
        match self {
            Self::Cloudflare => "cloudflare",
            Self::Discord => "discord",
            Self::Tunnel => "tunnel",
        }
    }

    /// The name a person reads.
    #[must_use]
    pub const fn title(self) -> &'static str {
        match self {
            Self::Cloudflare => "Cloudflare",
            Self::Discord => "Discord",
            Self::Tunnel => "Tunnel",
        }
    }

    /// The kind a path segment names, or `None` for anything the page did not offer.
    #[must_use]
    pub fn from_slug(slug: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|kind| kind.slug() == slug)
    }
}

/// The document.
#[derive(Clone, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Providers {
    /// Must equal [`SCHEMA_VERSION`].
    pub schema_version: u32,
    /// The Cloudflare account and its R2 keys.
    #[serde(default)]
    pub cloudflare: Option<Cloudflare>,
    /// The Discord OAuth application.
    #[serde(default)]
    pub discord: Option<Discord>,
    /// The tunnel connector.
    #[serde(default)]
    pub tunnel: Option<Tunnel>,
}

/// The Cloudflare account.
#[derive(Clone, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Cloudflare {
    /// The 32-hex account id.
    pub account_id: String,
    /// A token with Workers Routes, R2 and DNS edit rights on the zone.
    pub api_token: String,
    /// The zone's apex, e.g. `d8.ie`.
    pub zone_name: String,
    /// The zone id, when it is already known. Resolved from `zone_name` when absent.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub zone_id: Option<String>,
    /// The S3 credentials the publish worker uses.
    #[serde(default)]
    pub r2: Option<R2Keys>,
}

/// The S3 half of the Cloudflare account.
#[derive(Clone, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct R2Keys {
    /// The account's S3 endpoint.
    pub endpoint: String,
    /// The access key id.
    pub access_key_id: String,
    /// The secret access key.
    pub secret_access_key: String,
}

/// The Discord OAuth application.
#[derive(Clone, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Discord {
    /// The application's client id.
    pub client_id: String,
    /// The application's client secret.
    pub client_secret: String,
    /// The redirect URI registered with Discord.
    pub redirect_uri: String,
}

/// The tunnel connector.
#[derive(Clone, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Tunnel {
    /// The connector token `cloudflared` runs with.
    pub token: String,
}

/// One field as the panel shows it.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Field {
    /// The file's field name.
    pub name: &'static str,
    /// The value, masked when it is a secret.
    pub shown: String,
    /// Whether the field holds a secret.
    pub secret: bool,
    /// Whether the field has a value at all.
    pub present: bool,
}

impl Providers {
    /// An empty document at the current schema.
    #[must_use]
    pub fn empty() -> Self {
        Self {
            schema_version: SCHEMA_VERSION,
            cloudflare: None,
            discord: None,
            tunnel: None,
        }
    }

    /// Read and validate a document.
    ///
    /// # Errors
    /// Returns the first fault: an unreadable file, TOML this schema refuses, or a field that
    /// cannot work (see [`Self::validate`]).
    pub fn load(path: &Path) -> Result<Self, Fault> {
        let text = fs::read_to_string(path).map_err(|source| Fault::Io {
            path: path.to_path_buf(),
            source,
        })?;
        let document: Self = toml::from_str(&text)
            .map_err(|error| Fault::Document(format!("{}: {error}", path.display())))?;
        let faults = document.faults();
        match faults.into_iter().next() {
            Some(fault) => Err(fault),
            None => Ok(document),
        }
    }

    /// Parse a document without touching the filesystem.
    ///
    /// # Errors
    /// Returns the TOML error, then the first field fault.
    pub fn parse(text: &str) -> Result<Self, Fault> {
        let document: Self =
            toml::from_str(text).map_err(|error| Fault::Document(error.to_string()))?;
        match document.faults().into_iter().next() {
            Some(fault) => Err(fault),
            None => Ok(document),
        }
    }

    /// Serialise the document the way the file stores it.
    ///
    /// # Errors
    /// Returns a sentence when TOML serialisation fails, which a well-formed struct cannot do.
    pub fn to_toml(&self) -> Result<String, Fault> {
        toml::to_string_pretty(self).map_err(|error| Fault::Document(error.to_string()))
    }

    /// Write the document atomically, keeping the previous copy as `providers.toml.bak`.
    ///
    /// # Errors
    /// Returns the failing path when the directory, the temporary file, the rename or the backup
    /// cannot be written. The old file is untouched until the rename succeeds.
    pub fn save(&self, path: &Path) -> Result<(), Fault> {
        self.faults().into_iter().next().map_or(Ok(()), Err)?;
        let text = self.to_toml()?;
        let parent = path.parent().unwrap_or_else(|| Path::new("."));
        fs::create_dir_all(parent).map_err(|source| Fault::Io {
            path: parent.to_path_buf(),
            source,
        })?;
        if path.exists() {
            let backup = path.with_extension("toml.bak");
            fs::copy(path, &backup).map_err(|source| Fault::Io {
                path: backup,
                source,
            })?;
        }
        let temporary = path.with_extension("toml.pending");
        fs::write(&temporary, text).map_err(|source| Fault::Io {
            path: temporary.clone(),
            source,
        })?;
        fs::rename(&temporary, path).map_err(|source| Fault::Io {
            path: path.to_path_buf(),
            source,
        })
    }

    /// Every field fault, collected rather than short-circuited so the panel can show them all.
    #[must_use]
    pub fn faults(&self) -> Vec<Fault> {
        let mut faults = Vec::new();
        if self.schema_version != SCHEMA_VERSION {
            faults.push(Fault::Document(format!(
                "schema_version is {}; this build reads {SCHEMA_VERSION}",
                self.schema_version
            )));
        }
        if let Some(cloudflare) = &self.cloudflare {
            check_hex(
                &mut faults,
                "cloudflare",
                "account_id",
                &cloudflare.account_id,
                32,
            );
            check_secret(
                &mut faults,
                "cloudflare",
                "api_token",
                &cloudflare.api_token,
                40,
            );
            check_name(
                &mut faults,
                "cloudflare",
                "zone_name",
                &cloudflare.zone_name,
            );
            if let Some(zone_id) = cloudflare.zone_id.as_deref() {
                check_hex(&mut faults, "cloudflare", "zone_id", zone_id, 32);
            }
            if let Some(r2) = &cloudflare.r2 {
                check_https(&mut faults, "cloudflare.r2", "endpoint", &r2.endpoint);
                check_secret(
                    &mut faults,
                    "cloudflare.r2",
                    "access_key_id",
                    &r2.access_key_id,
                    20,
                );
                check_secret(
                    &mut faults,
                    "cloudflare.r2",
                    "secret_access_key",
                    &r2.secret_access_key,
                    32,
                );
            }
        }
        if let Some(discord) = &self.discord {
            check_digits(&mut faults, "discord", "client_id", &discord.client_id);
            check_secret(
                &mut faults,
                "discord",
                "client_secret",
                &discord.client_secret,
                32,
            );
            check_https(
                &mut faults,
                "discord",
                "redirect_uri",
                &discord.redirect_uri,
            );
        }
        if let Some(tunnel) = &self.tunnel {
            check_secret(&mut faults, "tunnel", "token", &tunnel.token, 40);
        }
        faults
    }

    /// Whether the document can drive every consumer this build derives.
    #[must_use]
    pub fn complete(&self) -> bool {
        self.cloudflare
            .as_ref()
            .is_some_and(|cloudflare| cloudflare.r2.is_some())
            && self.discord.is_some()
            && self.tunnel.is_some()
    }

    /// The fields of one provider, masked, for the panel.
    #[must_use]
    pub fn fields(&self, kind: Kind) -> Vec<Field> {
        match kind {
            Kind::Cloudflare => {
                let Some(cloudflare) = &self.cloudflare else {
                    return Vec::new();
                };
                let mut fields = vec![
                    field("account_id", &cloudflare.account_id, false),
                    field("api_token", &cloudflare.api_token, true),
                    field("zone_name", &cloudflare.zone_name, false),
                    field(
                        "zone_id",
                        cloudflare.zone_id.as_deref().unwrap_or(""),
                        false,
                    ),
                ];
                if let Some(r2) = &cloudflare.r2 {
                    fields.push(field("r2.endpoint", &r2.endpoint, false));
                    fields.push(field("r2.access_key_id", &r2.access_key_id, true));
                    fields.push(field("r2.secret_access_key", &r2.secret_access_key, true));
                }
                fields
            }
            Kind::Discord => self.discord.as_ref().map_or_else(Vec::new, |discord| {
                vec![
                    field("client_id", &discord.client_id, false),
                    field("client_secret", &discord.client_secret, true),
                    field("redirect_uri", &discord.redirect_uri, false),
                ]
            }),
            Kind::Tunnel => self
                .tunnel
                .as_ref()
                .map_or_else(Vec::new, |tunnel| vec![field("token", &tunnel.token, true)]),
        }
    }
}

fn field(name: &'static str, value: &str, secret: bool) -> Field {
    Field {
        name,
        shown: if secret {
            mask(value)
        } else {
            value.to_owned()
        },
        secret,
        present: !value.is_empty(),
    }
}

/// The first four and last four characters of a secret, with the middle replaced.
///
/// Four is enough to tell two keys apart in a list and not enough to use one. A value shorter than
/// twelve characters is fully masked, because showing most of a short secret is showing a secret.
#[must_use]
pub fn mask(value: &str) -> String {
    let characters: Vec<char> = value.chars().collect();
    if characters.is_empty() {
        return String::from("(unset)");
    }
    if characters.len() < 12 {
        return "•".repeat(characters.len());
    }
    let start: String = characters[..4].iter().collect();
    let end: String = characters[characters.len() - 4..].iter().collect();
    format!("{start}…{end}")
}

fn check_name(faults: &mut Vec<Fault>, provider: &'static str, name: &'static str, value: &str) {
    if value.is_empty() || !value.contains('.') || value != value.to_lowercase() {
        faults.push(Fault::field(
            provider,
            name,
            "a zone name is a lowercase dotted name such as d8.ie",
        ));
    }
}

fn check_hex(
    faults: &mut Vec<Fault>,
    provider: &'static str,
    name: &'static str,
    value: &str,
    length: usize,
) {
    if value.len() != length || !value.bytes().all(|byte| byte.is_ascii_hexdigit()) {
        faults.push(Fault::field(
            provider,
            name,
            format!("expected {length} hexadecimal characters"),
        ));
    }
}

fn check_digits(faults: &mut Vec<Fault>, provider: &'static str, name: &'static str, value: &str) {
    if value.len() < 15 || !value.bytes().all(|byte| byte.is_ascii_digit()) {
        faults.push(Fault::field(
            provider,
            name,
            "a Discord client id is a long decimal number",
        ));
    }
}

fn check_https(faults: &mut Vec<Fault>, provider: &'static str, name: &'static str, value: &str) {
    if !value.starts_with("https://") {
        faults.push(Fault::field(provider, name, "must be an https:// URL"));
    }
}

fn check_secret(
    faults: &mut Vec<Fault>,
    provider: &'static str,
    name: &'static str,
    value: &str,
    minimum: usize,
) {
    if value.len() < minimum {
        faults.push(Fault::field(
            provider,
            name,
            format!("shorter than {minimum} characters, which no real key is"),
        ));
    } else if value.chars().any(char::is_whitespace) {
        faults.push(Fault::field(
            provider,
            name,
            "contains whitespace: a wrapped paste is not a key",
        ));
    }
}

impl fmt::Debug for Providers {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("Providers")
            .field("schema_version", &self.schema_version)
            .field(
                "cloudflare",
                &self.cloudflare.as_ref().map(|_| "configured"),
            )
            .field("discord", &self.discord.as_ref().map(|_| "configured"))
            .field("tunnel", &self.tunnel.as_ref().map(|_| "configured"))
            .finish()
    }
}

#[cfg(test)]
mod tests {
    use super::{Fault, Kind, Providers, SCHEMA_VERSION, mask};

    const GOOD: &str = r#"
schema_version = 1

[cloudflare]
account_id = "fedcba9876543210fedcba9876543210"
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

    #[test]
    fn a_complete_document_has_no_faults() {
        let parsed = Providers::parse(GOOD);
        assert!(parsed.is_ok(), "{parsed:?}");
        let document = parsed.unwrap_or_else(|_| Providers::empty());
        assert!(document.faults().is_empty());
        assert!(document.complete());
        assert_eq!(document.schema_version, SCHEMA_VERSION);
    }

    #[test]
    fn a_wrapped_token_is_refused_by_name() {
        let text = GOOD.replace("api_token = \"0123", "api_token = \" 0123");
        let parsed = Providers::parse(&text);
        let error = parsed.err().unwrap_or(Fault::Document(String::new()));
        let message = error.to_string();
        assert!(message.contains("cloudflare.api_token"), "{message}");
        assert!(message.contains("whitespace"), "{message}");
    }

    #[test]
    fn a_schema_from_the_future_is_refused() {
        let text = GOOD.replace("schema_version = 1", "schema_version = 2");
        let error = Providers::parse(&text).err();
        assert!(matches!(error, Some(Fault::Document(_))));
    }

    #[test]
    fn an_unknown_key_is_refused_rather_than_ignored() {
        let text = format!("{GOOD}\n[cloudflare.extra]\nthing = 1\n");
        assert!(Providers::parse(&text).is_err());
    }

    #[test]
    fn masking_keeps_four_characters_and_hides_the_rest() {
        assert_eq!(mask(""), "(unset)");
        assert_eq!(mask("short"), "•••••");
        assert_eq!(mask("0123456789abcdef"), "0123…cdef");
        assert!(!mask("0123456789abcdef").contains("456789"));
    }

    #[test]
    fn the_panel_view_never_carries_a_secret() {
        let document = Providers::parse(GOOD).unwrap_or_else(|_| Providers::empty());
        for field in document.fields(Kind::Cloudflare) {
            if !field.secret {
                continue;
            }
            assert!(
                !field
                    .shown
                    .contains("0123456789abcdef0123456789abcdef01234567")
                    && !field.shown.contains(
                        "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef"
                    ),
                "{} leaked",
                field.name
            );
        }
    }

    #[test]
    fn debug_does_not_print_a_secret() {
        let document = Providers::parse(GOOD).unwrap_or_else(|_| Providers::empty());
        let printed = format!("{document:?}");
        assert!(!printed.contains("0123456789abcdef"), "{printed}");
    }
}

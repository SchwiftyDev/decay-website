//! The desired Cloudflare state, as a document.
//!
//! **Why a document and not code.** The set of buckets, DNS names, Worker routes and secret bindings is
//! a fact about the deployment, not an algorithm. Keeping it in `deploy/cloudflare/topology.toml` means
//! a change is a diff a person can review, the reconcile compares two documents rather than two code
//! paths, and the same file is the answer to "what should exist?" without running anything.
//!
//! **What it deliberately does not own.** The MX, SPF, DKIM and DMARC records belong to Cloudflare
//! Email Routing; recreating them from a static file would fight the product that manages them. The
//! topology names the web rail (apex, `www`, `origin`) and the prune list that bounds deletion, and
//! `prune.dns_names` is the only set a delete may ever touch.
//!
//! @requirements F-24

use std::fs;
use std::path::Path;

use serde::{Deserialize, Serialize};

use crate::cloudflare::Lifecycle;
use crate::providers::Fault;

/// The schema version this build reads.
pub const VERSION: u32 = 1;

/// The desired state.
#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Topology {
    /// Must equal [`VERSION`].
    pub version: u32,
    /// The zone's apex.
    pub zone: String,
    /// DNS records the web rail needs.
    #[serde(default)]
    pub dns: Vec<Dns>,
    /// Worker routes.
    #[serde(default)]
    pub route: Vec<RouteSpec>,
    /// R2 buckets.
    #[serde(default)]
    pub bucket: Vec<BucketSpec>,
    /// Worker secrets, which are write-only.
    #[serde(default)]
    pub secret: Vec<SecretSpec>,
    /// The bounds on deletion.
    #[serde(default)]
    pub prune: Prune,
}

/// One DNS record.
#[derive(Clone, Debug, Deserialize, Serialize, Eq, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct Dns {
    /// `CNAME`, `A`, …
    #[serde(rename = "type")]
    pub kind: String,
    /// The fully qualified name.
    pub name: String,
    /// The target.
    pub content: String,
    /// Whether Cloudflare proxies it.
    #[serde(default)]
    pub proxied: bool,
}

/// One Worker route.
#[derive(Clone, Debug, Deserialize, Serialize, Eq, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct RouteSpec {
    /// The script the pattern names.
    pub script: String,
    /// The pattern, `d8.ie/v1/*`.
    pub pattern: String,
}

/// One R2 bucket and what hangs off it.
#[derive(Clone, Debug, Deserialize, Serialize, Eq, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct BucketSpec {
    /// The bucket name.
    pub name: String,
    /// Hostnames served from this bucket.
    #[serde(default)]
    pub custom_domain: Vec<String>,
    /// Lifecycle rules. The whole set is replaced on apply.
    #[serde(default)]
    pub lifecycle: Vec<Lifecycle>,
}

/// One Worker secret.
#[derive(Clone, Debug, Deserialize, Serialize, Eq, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct SecretSpec {
    /// The script that holds it.
    pub script: String,
    /// The binding name.
    pub name: String,
    /// The environment variable, in the derived env files, whose value it is.
    pub from_env: String,
}

/// What a prune may delete.
#[derive(Clone, Debug, Deserialize, Serialize, Eq, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct Prune {
    /// DNS names this topology owns. A record with one of these names and no matching entry is a
    /// leftover; a record with any other name is somebody else's and is never touched.
    #[serde(default)]
    pub dns_names: Vec<String>,
    /// Record kinds this topology owns within those names. Email Routing writes `MX` and `TXT` at
    /// the apex; without this list an apex CNAME in the topology would make those records look like
    /// leftovers, and a prune would take the mail rail with it.
    #[serde(default = "default_dns_kinds")]
    pub dns_kinds: Vec<String>,
    /// Worker scripts this topology owns. A route for one of these scripts and no matching entry is
    /// a leftover.
    #[serde(default)]
    pub worker_scripts: Vec<String>,
}

fn default_dns_kinds() -> Vec<String> {
    vec![String::from("CNAME"), String::from("A")]
}

impl Default for Prune {
    fn default() -> Self {
        Self {
            dns_names: Vec::new(),
            dns_kinds: default_dns_kinds(),
            worker_scripts: Vec::new(),
        }
    }
}

impl Topology {
    /// Read and validate a topology.
    ///
    /// # Errors
    /// Returns the first problem: an unreadable file, a schema this build refuses, or a document that
    /// would delete something it does not own.
    pub fn load(path: &Path) -> Result<Self, Fault> {
        let text = fs::read_to_string(path).map_err(|source| Fault::Io {
            path: path.to_path_buf(),
            source,
        })?;
        let topology: Self = toml::from_str(&text)
            .map_err(|error| Fault::Document(format!("{}: {error}", path.display())))?;
        topology.validate()?;
        Ok(topology)
    }

    /// Parse without touching the filesystem.
    ///
    /// # Errors
    /// Returns the TOML error, then the first validation problem.
    pub fn parse(text: &str) -> Result<Self, Fault> {
        let topology: Self =
            toml::from_str(text).map_err(|error| Fault::Document(error.to_string()))?;
        topology.validate()?;
        Ok(topology)
    }

    /// Check the invariants that make a prune safe.
    ///
    /// # Errors
    /// Returns a sentence naming the entry that breaks one.
    pub fn validate(&self) -> Result<(), Fault> {
        if self.version != VERSION {
            return Err(Fault::Document(format!(
                "topology version is {}; this build reads {VERSION}",
                self.version
            )));
        }
        if !self.zone.contains('.') {
            return Err(Fault::Document(String::from(
                "zone must be a dotted name such as d8.ie",
            )));
        }
        for route in &self.route {
            // A pattern is `<host><path>`; the host may be a subdomain of the zone (`www.d8.ie/*`),
            // because the router also owns the www redirect.
            let host = route.pattern.split('/').next().unwrap_or_default();
            let in_zone = host == self.zone || host.ends_with(&format!(".{}", self.zone));
            if !in_zone {
                return Err(Fault::Document(format!(
                    "route {} is not on zone {}",
                    route.pattern, self.zone
                )));
            }
        }
        for record in &self.dns {
            let in_zone =
                record.name == self.zone || record.name.ends_with(&format!(".{}", self.zone));
            if !in_zone {
                return Err(Fault::Document(format!(
                    "dns name {} is not on zone {}",
                    record.name, self.zone
                )));
            }
            if !self.prune.dns_names.contains(&record.name) {
                return Err(Fault::Document(format!(
                    "dns name {} is not listed in prune.dns_names, so it could never be removed",
                    record.name
                )));
            }
        }
        for domain in self.bucket.iter().flat_map(|bucket| &bucket.custom_domain) {
            if !domain.ends_with(&self.zone) {
                return Err(Fault::Document(format!(
                    "custom domain {domain} is not on zone {}",
                    self.zone
                )));
            }
        }
        let mut seen = std::collections::BTreeSet::new();
        for route in &self.route {
            if !seen.insert(route.pattern.clone()) {
                return Err(Fault::Document(format!(
                    "route {} is declared twice",
                    route.pattern
                )));
            }
        }
        Ok(())
    }

    /// The patterns the router Worker must own for a set of dynamic prefixes.
    ///
    /// Kept here rather than in the batch file so the topology and the check share one spelling:
    /// a trailing slash is a directory, and a page prefix owns only itself and its children, so
    /// both become `<zone><prefix-without-slash>*`, and `/` becomes the exact root.
    #[must_use]
    pub fn router_patterns(zone: &str, prefixes: &[&str]) -> Vec<String> {
        let mut patterns: Vec<String> = prefixes
            .iter()
            .map(|prefix| {
                let trimmed = prefix.trim_end_matches('/');
                if trimmed.is_empty() {
                    format!("{zone}/")
                } else {
                    format!("{zone}{trimmed}*")
                }
            })
            .collect();
        patterns.sort();
        patterns.dedup();
        patterns
    }
}

#[cfg(test)]
mod tests {
    use super::Topology;

    #[test]
    fn the_root_is_an_exact_pattern_and_not_every_path() {
        let patterns = Topology::router_patterns("d8.ie", &["/", "/v1/"]);
        assert_eq!(patterns, vec!["d8.ie/", "d8.ie/v1*"]);
    }

    #[test]
    fn a_dns_name_outside_the_prune_bound_is_refused() {
        let text = r#"
version = 1
zone = "d8.ie"

[[dns]]
type = "CNAME"
name = "www.d8.ie"
content = "decay-website.pages.dev"

[prune]
dns_names = []
"#;
        let error = Topology::parse(text).err();
        assert!(error.is_some());
        assert!(
            error
                .map(|error| error.to_string())
                .unwrap_or_default()
                .contains("prune.dns_names")
        );
    }
}

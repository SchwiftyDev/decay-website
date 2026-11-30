//! One owner for the third-party accounts Decay depends on.
//!
//! The provider document (`data/config/providers.toml`) is the only place an account, token or zone is
//! entered. [`derive`] writes the four files the programs already read; [`reconcile`] makes the
//! Cloudflare account match [`topology`]; [`providers`] validates, masks and stores the document.
//! The panel and `data/data.bat providers` are two surfaces over these three functions, not two
//! implementations.
//!
//! @requirements F-01, F-24

#![forbid(unsafe_code)]

pub mod cloudflare;
pub mod derive;
pub mod providers;
pub mod reconcile;
pub mod topology;

use std::path::Path;

/// One value from a `KEY=value` env file, without exposing the rest of the file.
///
/// The parser is deliberately small: comments, blank lines, an optional `export`, optional single or
/// double quotes, and the first `=` splitting the key. It is the same grammar `data.bat`'s `loadenv`
/// implements, so a value read here is the value the services see.
#[must_use]
pub fn env_value(text: &str, key: &str) -> Option<String> {
    for line in text.lines() {
        let line = line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let line = line.strip_prefix("export ").unwrap_or(line);
        let Some((name, value)) = line.split_once('=') else {
            continue;
        };
        if name.trim() != key {
            continue;
        }
        let value = value.trim();
        let value = value
            .strip_prefix('"')
            .and_then(|value| value.strip_suffix('"'))
            .or_else(|| {
                value
                    .strip_prefix('\'')
                    .and_then(|value| value.strip_suffix('\''))
            })
            .unwrap_or(value);
        return Some(value.to_owned());
    }
    None
}

/// Read one value from an env file, treating a missing file as "not set".
#[must_use]
pub fn env_file_value(path: &Path, key: &str) -> Option<String> {
    std::fs::read_to_string(path)
        .ok()
        .and_then(|text| env_value(&text, key))
}

#[cfg(test)]
mod tests {
    use super::env_value;

    #[test]
    fn a_quoted_value_is_unquoted_once() {
        assert_eq!(
            env_value("DECAY_EDGE_HMAC_KEY=\"abc\"\n", "DECAY_EDGE_HMAC_KEY").as_deref(),
            Some("abc")
        );
        assert_eq!(
            env_value("export DECAY_EDGE_HMAC_KEY='abc'\n", "DECAY_EDGE_HMAC_KEY").as_deref(),
            Some("abc")
        );
    }

    #[test]
    fn comments_and_other_keys_do_not_match() {
        assert_eq!(
            env_value("# DECAY_EDGE_HMAC_KEY=x\n", "DECAY_EDGE_HMAC_KEY"),
            None
        );
        assert_eq!(env_value("OTHER=1\n", "DECAY_EDGE_HMAC_KEY"), None);
    }
}

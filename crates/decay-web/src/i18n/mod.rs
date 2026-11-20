//! Externalized strings, locale negotiation and pseudo-localization.
//!
//! User-visible copy never lives in Rust or HTML. Catalogs are compiled into
//! the binary, so a missing file is a build error rather than a 500. Pseudo
//! locale expansion is generated in-process for CI screenshots and overflow
//! checks; it is never enabled in production.
//!
//! @requirements F-14

use std::borrow::Cow;
use std::collections::BTreeMap;

use serde::Deserialize;

use crate::error::{Error, Result};

/// A supported locale.
#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Hash, Ord, PartialOrd)]
#[serde(rename_all = "lowercase")]
pub enum Locale {
    /// English.
    En,
    /// Pseudo-localized English for CI only.
    Pseudo,
}

/// Writing direction.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Direction {
    /// Left to right.
    Ltr,
    /// Right to left.
    Rtl,
}

impl Locale {
    /// BCP-47 tag appropriate for the `lang` attribute.
    #[must_use]
    pub const fn tag(self) -> &'static str {
        match self {
            Self::En => "en",
            Self::Pseudo => "en-x-pseudo",
        }
    }

    /// Writing direction. New RTL locales must implement this explicitly.
    #[must_use]
    pub const fn direction(self) -> Direction {
        match self {
            Self::En | Self::Pseudo => Direction::Ltr,
        }
    }

    /// Parse a tag such as `en-US`, `en`, or `qps`.
    #[must_use]
    pub fn from_tag(tag: &str) -> Option<Self> {
        let primary = tag
            .trim()
            .split(['-', '_'])
            .next()
            .unwrap_or_default()
            .to_ascii_lowercase();
        match primary.as_str() {
            "en" => Some(Self::En),
            "qps" | "pseudo" => Some(Self::Pseudo),
            _ => None,
        }
    }
}

impl Direction {
    /// Value for the HTML `dir` attribute.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Ltr => "ltr",
            Self::Rtl => "rtl",
        }
    }
}

#[derive(Deserialize)]
struct CatalogFile {
    messages: BTreeMap<String, String>,
}

/// Loaded message catalogs.
#[derive(Debug)]
pub struct I18n {
    default: Locale,
    pseudo_enabled: bool,
    catalogs: BTreeMap<Locale, BTreeMap<String, String>>,
}

impl I18n {
    /// Build from compiled-in catalogs.
    pub fn builtin(default_tag: &str, pseudo_enabled: bool) -> Result<Self> {
        let default = Locale::from_tag(default_tag)
            .ok_or_else(|| Error::Config(format!("unsupported default locale: {default_tag}")))?;
        if default == Locale::Pseudo && !pseudo_enabled {
            return Err(Error::Config(
                "pseudo locale cannot be the production default".to_owned(),
            ));
        }
        let english: CatalogFile = toml::from_str(include_str!("../../i18n/en.toml"))
            .map_err(|error| Error::Config(format!("invalid en catalog: {error}")))?;
        let pseudo: BTreeMap<String, String> = english
            .messages
            .iter()
            .map(|(key, value)| (key.clone(), pseudoize(value)))
            .collect();
        let mut catalogs = BTreeMap::new();
        catalogs.insert(Locale::En, english.messages);
        catalogs.insert(Locale::Pseudo, pseudo);
        Ok(Self {
            default,
            pseudo_enabled,
            catalogs,
        })
    }

    /// Default locale.
    #[must_use]
    pub const fn default_locale(&self) -> Locale {
        self.default
    }

    /// Whether pseudo-localization is selectable.
    #[must_use]
    pub const fn pseudo_enabled(&self) -> bool {
        self.pseudo_enabled
    }

    /// Negotiate a locale from an `Accept-Language` header.
    #[must_use]
    pub fn negotiate(&self, header: Option<&str>) -> Locale {
        let Some(header) = header else {
            return self.default;
        };
        let mut candidates: Vec<(f32, usize, Locale)> = header
            .split(',')
            .enumerate()
            .filter_map(|(index, part)| {
                let mut pieces = part.split(';');
                let tag = pieces.next()?.trim();
                let mut quality = 1.0_f32;
                for parameter in pieces {
                    if let Some(value) = parameter.trim().strip_prefix("q=") {
                        quality = value.trim().parse().ok()?;
                    }
                }
                if !quality.is_finite() || quality <= 0.0 {
                    return None;
                }
                let locale = Locale::from_tag(tag)?;
                if locale == Locale::Pseudo && !self.pseudo_enabled {
                    return None;
                }
                Some((quality.clamp(0.0, 1.0), index, locale))
            })
            .collect();
        candidates.sort_by(|left, right| {
            right
                .0
                .total_cmp(&left.0)
                .then_with(|| left.1.cmp(&right.1))
        });
        candidates
            .first()
            .map_or(self.default, |(_, _, locale)| *locale)
    }

    /// Look up a message. Missing keys are visible in development and logged.
    #[must_use]
    pub fn t<'a>(&'a self, locale: Locale, key: &str) -> Cow<'a, str> {
        let catalog = self
            .catalogs
            .get(&locale)
            .or_else(|| self.catalogs.get(&self.default));
        if let Some(message) = catalog.and_then(|messages| messages.get(key)) {
            Cow::Borrowed(message)
        } else {
            tracing::warn!(locale = locale.tag(), key, "missing translation");
            Cow::Owned(format!("[{key}]"))
        }
    }

    /// Format a message with named placeholders such as `{build}`.
    #[must_use]
    pub fn format(&self, locale: Locale, key: &str, values: &[(&str, &str)]) -> String {
        let mut message = self.t(locale, key).into_owned();
        for (name, value) in values {
            if !name
                .bytes()
                .all(|byte| byte.is_ascii_alphanumeric() || byte == b'_')
            {
                continue;
            }
            message = message.replace(&format!("{{{name}}}"), value);
        }
        message
    }

    /// All message keys in a catalog. Used by translation and traceability CI.
    #[must_use]
    pub fn keys(&self, locale: Locale) -> Vec<&str> {
        self.catalogs
            .get(&locale)
            .map(|messages| messages.keys().map(String::as_str).collect())
            .unwrap_or_default()
    }
}

/// Expand and accent text while preserving `{placeholders}`.
#[must_use]
pub fn pseudoize(text: &str) -> String {
    let original_len = text.chars().count();
    let mut output = String::with_capacity(original_len * 2);
    output.push_str("[!! ");
    let mut in_placeholder = false;
    for character in text.chars() {
        match character {
            '{' => {
                in_placeholder = true;
                output.push(character);
            }
            '}' => {
                in_placeholder = false;
                output.push(character);
            }
            _ if in_placeholder => output.push(character),
            'a'..='z' => output.push(accent(character)),
            'A'..='Z' => output.push(accent(character.to_ascii_lowercase())),
            _ => output.push(character),
        }
    }
    output.push_str(" !!]");
    let target = (original_len * 14).div_ceil(10);
    while output.chars().count() < target {
        output.push_str(" \u{00b7}");
    }
    output
}

fn accent(character: char) -> char {
    match character {
        'a' => '\u{00e1}',
        'b' => '\u{0180}',
        'c' => '\u{0107}',
        'd' => '\u{010f}',
        'e' => '\u{00e9}',
        'f' => '\u{0192}',
        'g' => '\u{01f5}',
        'h' => '\u{0125}',
        'i' => '\u{00ed}',
        'j' => '\u{0135}',
        'k' => '\u{0137}',
        'l' => '\u{013a}',
        'm' => '\u{1e3f}',
        'n' => '\u{0144}',
        'o' => '\u{00f3}',
        'p' => '\u{1e55}',
        'q' => 'q',
        'r' => '\u{0155}',
        's' => '\u{015b}',
        't' => '\u{0165}',
        'u' => '\u{00fa}',
        'v' => '\u{1e7d}',
        'w' => '\u{0175}',
        'x' => '\u{1e8b}',
        'y' => '\u{00fd}',
        'z' => '\u{017a}',
        _ => character,
    }
}
#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn f14_locale_negotiation_and_pseudo_catalog() {
        let i18n = I18n::builtin("en", false).unwrap();
        assert_eq!(
            i18n.negotiate(Some("fr-FR,fr;q=0.9,en-US;q=0.5")),
            Locale::En
        );
        assert_eq!(i18n.negotiate(Some("en;q=0")), Locale::En);
        assert_eq!(i18n.negotiate(Some("qps")), Locale::En);
        assert_eq!(i18n.negotiate(None), Locale::En);

        let pseudo = I18n::builtin("en", true).unwrap();
        assert_eq!(pseudo.negotiate(Some("qps,en;q=0.1")), Locale::Pseudo);
        let rendered = pseudo.t(Locale::Pseudo, "shell.home.title");
        assert!(rendered.starts_with("[!!"));
    }

    #[test]
    fn f14_all_messages_have_pseudo_variants() {
        let i18n = I18n::builtin("en", true).unwrap();
        let english = i18n.keys(Locale::En);
        let pseudo = i18n.keys(Locale::Pseudo);
        assert_eq!(english, pseudo);
        for key in english {
            let source = i18n.t(Locale::En, key);
            let expanded = i18n.t(Locale::Pseudo, key);
            assert!(
                expanded.chars().count() >= source.chars().count() * 14 / 10,
                "pseudo expansion too short for {key}"
            );
        }
    }

    #[test]
    fn placeholders_survive_pseudo_localization() {
        let pseudo = pseudoize("Build {build} is ready");
        assert!(pseudo.contains("{build}"));
        assert!(pseudo.chars().count() >= 27);
    }

    #[test]
    fn formatting_replaces_named_values() {
        let i18n = I18n::builtin("en", false).unwrap();
        let message = i18n.format(Locale::En, "nav.balance_amount", &[("balance", "0")]);
        assert_eq!(message, "0 Debucks");
        assert_eq!(i18n.format(Locale::En, "site.name", &[("x", "y")]), "Decay");
    }
}

//! The offline renderer: a capture of the public shell as content-addressed objects (P2).
//!
//! One renderer, two captures (PLAY §3.1). This module owns the **fallback** capture: the skeleton pages the
//! Worker serves when the slug map names nothing, rendered by the same maud templates the origin serves, so
//! there is no second template language and no page that exists only inside a deploy directory. The product
//! capture lands with P3's catalogue reader, when there is a real experience to render a page for.
//!
//! Every object is named by the hash of its bytes, so a re-render that changes nothing writes nothing. The
//! manifest is the only mutable pointer, and it is written last: that is the commit protocol §3.1 names, and it
//! is why a render killed halfway leaves the previous map intact rather than pointing at bytes that do not exist.
//!
//! @requirements F-19, F-24

use std::collections::BTreeMap;
use std::fs;
use std::path::Path;

use crate::assets::{AssetStore, AssetUrls};
use crate::crypto::{hex_lower, sha256};
use crate::data::catalogue::{Catalogue, Moderation};
use crate::error::{Error, Result};
use crate::i18n::{I18n, Locale};
use crate::templates::{
    CharacterBody, CharacterView, ExchangeCategory, GameFacts, HomeView, character_editor_page,
    error_page, exchange_page, experience_page, home_page, listings_page, recommended_page,
};
use serde::{Deserialize, Serialize};

/// Version of the manifest the Worker reads. A Worker refuses a version it does not know by name.
pub const MANIFEST_VERSION: u32 = 1;
/// Where the manifest lives under the capture root.
pub const MANIFEST_KEY: &str = "site/manifest.json";
/// Cache policy of a rendered page, matching the origin's.
pub const PAGE_CACHE: &str = "public, max-age=60, must-revalidate";
/// The fallback is never cached: it answers a path that may exist a minute later.
pub const FALLBACK_CACHE: &str = "no-store";

/// One route in the manifest: a path, the object that holds its bytes, and how it is served.
#[derive(Clone, Debug, Eq, PartialEq, Deserialize, Serialize)]
pub struct PageEntry {
    /// Request path, with the trailing slash the Worker serves.
    pub path: String,
    /// Capture-relative object key, content-addressed.
    pub object: String,
    /// HTTP status.
    pub status: u16,
    /// `Cache-Control` the Worker sends.
    pub cache: String,
}

/// The whole capture: what to serve, and what to serve when nothing matches.
#[derive(Clone, Debug, Eq, PartialEq, Deserialize, Serialize)]
pub struct Manifest {
    /// [`MANIFEST_VERSION`].
    pub version: u32,
    /// Which capture this is, so a fallback manifest cannot be mistaken for a product one.
    pub capture: String,
    /// The shell served for a path the map does not name.
    pub fallback: PageEntry,
    /// Every known page, ordered by path so two renders are byte-identical.
    pub pages: Vec<PageEntry>,
}

/// Render the fallback capture and write it under `out`.
///
/// Returns the manifest it wrote. Writing twice produces identical bytes, which is what makes the capture
/// reproducible rather than merely repeatable.
pub fn write_fallback(
    out: &Path,
    locale: Locale,
    i18n: &I18n,
    assets: &AssetUrls,
) -> Result<Manifest> {
    write_capture(out, "fallback", fallback_pages(locale, i18n, assets))
}

/// Render the product capture: the fallback shell plus one page per offerable catalogue entry.
pub fn write_product(
    out: &Path,
    catalogue: &Catalogue,
    locale: Locale,
    i18n: &I18n,
    assets: &AssetUrls,
) -> Result<Manifest> {
    write_capture(
        out,
        "product",
        product_pages(catalogue, locale, i18n, assets),
    )
}

/// The pages of the product capture.
///
/// A `removed` entry gets no page at all, which is D20's "served only through the current map": the bytes may
/// exist, but nothing points at them. A `hidden` entry keeps its page, because a link to it should not 404, and
/// the page says the game is not being offered.
#[must_use]
pub fn product_pages(
    catalogue: &Catalogue,
    locale: Locale,
    i18n: &I18n,
    assets: &AssetUrls,
) -> Vec<(String, u16, String)> {
    let mut pages = fallback_pages(locale, i18n, assets);
    for entry in catalogue.offerable() {
        let path = format!("/games/{}/", entry.name);
        let published = civil_date(entry.published_ms);
        let facts = GameFacts {
            name: &entry.name,
            host: &entry.host,
            tick_hz: entry.tick_hz,
            document_hex: &entry.document,
            published: &published,
            offered: entry.moderation == Moderation::Visible,
        };
        pages.push((
            path,
            200,
            experience_page(locale, i18n, assets, &facts).into_string(),
        ));
    }
    pages
}

fn write_capture(
    out: &Path,
    capture: &str,
    page_list: Vec<(String, u16, String)>,
) -> Result<Manifest> {
    let mut objects: BTreeMap<String, String> = BTreeMap::new();
    let mut pages = Vec::new();
    let mut fallback = None;

    for (path, status, html) in page_list {
        let object = object_key(&path, &html);
        objects.insert(object.clone(), html);
        let entry = PageEntry {
            path: path.clone(),
            object,
            status,
            cache: if status == 404 {
                FALLBACK_CACHE.to_owned()
            } else {
                PAGE_CACHE.to_owned()
            },
        };
        if path == "/*" {
            fallback = Some(entry);
        } else {
            pages.push(entry);
        }
    }

    let fallback = fallback
        .ok_or_else(|| Error::Internal("the fallback capture has no 404 page".to_owned()))?;
    pages.sort_by(|left, right| left.path.cmp(&right.path));
    let manifest = Manifest {
        version: MANIFEST_VERSION,
        capture: capture.to_owned(),
        fallback,
        pages,
    };

    write_objects(out, &objects)?;
    let bytes = serde_json::to_vec_pretty(&manifest)
        .map_err(|error| Error::Internal(format!("manifest serialization failed: {error}")))?;
    let mut bytes = bytes;
    bytes.push(b'\n');
    write_object(out, MANIFEST_KEY, &bytes)?;
    Ok(manifest)
}

/// The date a millisecond timestamp lands on, in UTC: `YYYY-MM-DD`.
///
/// The page shows the first publish because it is the one date a launcher and the site agree on. Civil-from-days
/// is computed here rather than by a time-zone database: a catalogue page has no business owning one.
#[must_use]
pub(crate) fn civil_date(ms: u64) -> String {
    let days = i64::try_from(ms / 86_400_000).unwrap_or(i64::MAX);
    let shifted = days + 719_468;
    let era = shifted.div_euclid(146_097);
    let day_of_era = shifted.rem_euclid(146_097);
    let year_of_era =
        (day_of_era - day_of_era / 1_460 + day_of_era / 36_524 - day_of_era / 146_096) / 365;
    let mut year = year_of_era + era * 400;
    let day_of_year = day_of_era - (365 * year_of_era + year_of_era / 4 - year_of_era / 100);
    let month_part = (5 * day_of_year + 2) / 153;
    let day = day_of_year - (153 * month_part + 2) / 5 + 1;
    let month = if month_part < 10 {
        month_part + 3
    } else {
        month_part - 9
    };
    if month <= 2 {
        year += 1;
    }
    format!("{year:04}-{month:02}-{day:02}")
}

/// Read a capture back and check it against itself: every named object exists and holds the bytes its name
/// claims. This is the check that makes "the site is reproducible from the capture" a test rather than a claim.
pub fn verify(out: &Path) -> Result<Manifest> {
    let raw = fs::read(out.join(MANIFEST_KEY))
        .map_err(|error| Error::Config(format!("{}: {error}", out.join(MANIFEST_KEY).display())))?;
    let manifest: Manifest = serde_json::from_slice(&raw)
        .map_err(|error| Error::Config(format!("invalid site manifest: {error}")))?;
    if manifest.version != MANIFEST_VERSION {
        return Err(Error::Config(format!(
            "site manifest version {} is not {MANIFEST_VERSION}",
            manifest.version
        )));
    }
    let entries = manifest
        .pages
        .iter()
        .chain(std::iter::once(&manifest.fallback));
    for entry in entries {
        let bytes = fs::read(out.join(&entry.object))
            .map_err(|error| Error::Config(format!("manifest names {}: {error}", entry.object)))?;
        let expected = format!("{}.html", hex_lower(&sha256(&bytes)));
        if !entry.object.ends_with(&expected) {
            return Err(Error::Config(format!(
                "{} does not hash to its name",
                entry.object
            )));
        }
    }
    Ok(manifest)
}

/// The fallback pages: `(path, status, html)`, before content addressing. `/*` is the 404 shell.
#[must_use]
pub fn fallback_pages(
    locale: Locale,
    i18n: &I18n,
    assets: &AssetUrls,
) -> Vec<(String, u16, String)> {
    let mut pages = vec![
        (
            "/home/".to_owned(),
            200,
            home_page(locale, i18n, assets, &HomeView::default()).into_string(),
        ),
        (
            "/listings/".to_owned(),
            200,
            listings_page(locale, i18n, assets).into_string(),
        ),
    ];
    pages.extend(discovery_walls(locale, i18n, assets));
    pages.extend(catalog_pages(locale, i18n, assets));
    pages.push((
        "/*".to_owned(),
        404,
        error_page(
            locale,
            i18n,
            assets,
            None,
            "error.not_found.title",
            "error.not_found.body",
        )
        .into_string(),
    ));
    pages
}

/// The Recommended walls: the five discovery pages, Recent, and the eight listing rails.
fn discovery_walls(locale: Locale, i18n: &I18n, assets: &AssetUrls) -> Vec<(String, u16, String)> {
    let mut pages = Vec::new();
    for (path, title_key, heading_id) in [
        (
            "/discover/recommended/",
            "discover.recommended.title",
            "discover-recommended-heading",
        ),
        (
            "/discover/favourites/",
            "home.favourites.heading",
            "favourites-heading",
        ),
        (
            "/discover/popular/",
            "discover.popular.title",
            "popular-heading",
        ),
        (
            "/discover/trending/",
            "discover.trending.title",
            "trending-heading",
        ),
        (
            "/discover/promising/",
            "discover.promising.title",
            "promising-heading",
        ),
        ("/recent/", "home.recent.heading", "recent-heading"),
    ] {
        pages.push((
            path.to_owned(),
            200,
            recommended_page(locale, i18n, assets, title_key, heading_id, path).into_string(),
        ));
    }

    for (slug, title_key) in [
        ("featured", "listings.featured.heading"),
        ("popular", "listings.popular.heading"),
        ("trending", "listings.trending.heading"),
        ("promising", "listings.promising.heading"),
        ("play-with-friends", "listings.play_with_friends.heading"),
        ("most-returned-to", "listings.most_returned_to.heading"),
        ("most-earning", "listings.most_earning.heading"),
        ("most-rated", "listings.most_rated.heading"),
    ] {
        let path = format!("/discovery/{slug}/");
        let heading_id = format!("{slug}-heading");
        pages.push((
            path.clone(),
            200,
            recommended_page(locale, i18n, assets, title_key, &heading_id, &path).into_string(),
        ));
    }
    pages
}

/// The character editor, the exchange categories and the two placeholder profiles.
fn catalog_pages(locale: Locale, i18n: &I18n, assets: &AssetUrls) -> Vec<(String, u16, String)> {
    // The static capture has no session, so it is the signed-out form: the first body and the neutral proportions.
    let (body_value, body_label) = crate::cli::first_party_bodies().first().map_or_else(
        || (String::new(), String::new()),
        |(id, title)| (format!("{id}@1"), (*title).to_owned()),
    );
    let character_view = CharacterView {
        csrf: None,
        body: body_value.clone(),
        bodies: vec![CharacterBody {
            value: body_value,
            label: body_label,
        }],
        fit: crate::data::avatar::FIT_CHANNELS
            .iter()
            .map(|channel| ((*channel).to_owned(), 1_000))
            .collect(),
        tint: crate::data::avatar::TINT_CHANNELS
            .iter()
            .map(|channel| ((*channel).to_owned(), String::new()))
            .collect(),
        revision: 0,
        message: None,
        saved: false,
    };
    let mut pages = vec![(
        "/character/".to_owned(),
        200,
        character_editor_page(locale, i18n, assets, &character_view).into_string(),
    )];

    for category in ExchangeCategory::ALL {
        let path = match category {
            ExchangeCategory::Assets => "/exchange/".to_owned(),
            ExchangeCategory::Items => "/exchange/items/".to_owned(),
            ExchangeCategory::Character => "/exchange/character/".to_owned(),
            ExchangeCategory::Plugins => "/exchange/plugins/".to_owned(),
            ExchangeCategory::Games => "/exchange/games/".to_owned(),
            ExchangeCategory::Jobs => "/exchange/jobs/".to_owned(),
        };
        pages.push((
            path,
            200,
            exchange_page(locale, i18n, assets, category).into_string(),
        ));
    }
    // Profiles are rendered from real account rows, so there is no static copy to snapshot.
    pages
}

/// The object key for a page: `site/<slug>/<sha256>.html`.
///
/// The slug stays in the key so a single-URL purge can name a page, and the hash makes the bytes immutable.
#[must_use]
pub fn object_key(path: &str, html: &str) -> String {
    format!(
        "site/{}/{}.html",
        slug_of(path),
        hex_lower(&sha256(html.as_bytes()))
    )
}

/// A path as an object-key slug: lowercase alphanumerics and dashes only, so a key is portable to every
/// filesystem and never becomes a glob. The 404 shell is `fallback`, which is what it is rather than where it
/// came from.
fn slug_of(path: &str) -> String {
    if path == "/*" {
        return "fallback".to_owned();
    }
    let mapped: String = path
        .trim_matches('/')
        .chars()
        .map(|character| {
            if character.is_ascii_alphanumeric() {
                character.to_ascii_lowercase()
            } else {
                '-'
            }
        })
        .collect();
    let trimmed = mapped.trim_matches('-');
    if trimmed.is_empty() {
        "index".to_owned()
    } else {
        trimmed.to_owned()
    }
}

fn write_objects(out: &Path, objects: &BTreeMap<String, String>) -> Result<()> {
    for (key, html) in objects {
        write_object(out, key, html.as_bytes())?;
    }
    Ok(())
}

/// Write one object, skipping a write when the bytes are already there. Idempotence is what keeps a re-render
/// from changing mtimes and from pretending it produced new content.
fn write_object(out: &Path, key: &str, bytes: &[u8]) -> Result<()> {
    let path = out.join(key);
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    if fs::read(&path).is_ok_and(|existing| existing == bytes) {
        return Ok(());
    }
    fs::write(&path, bytes)?;
    Ok(())
}

/// Load the static tree the page shell links to, for callers that only have a directory.
pub fn assets_from(static_dir: &Path) -> Result<(AssetStore, AssetUrls)> {
    let store = AssetStore::load(static_dir)?;
    let urls = AssetUrls::from_store(&store)?;
    Ok((store, urls))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A minimal static tree: the required assets and nothing else, so the fixture never depends on the built
    /// site or on a font's size. The shell only needs URLs, and those are hashes of whatever bytes are here.
    fn fixture() -> (I18n, AssetUrls) {
        let i18n = I18n::builtin("en", false).expect("catalog");
        let dir = tempfile::tempdir().expect("temp");
        for name in [
            "tokens.css",
            "site.css",
            "roboto.css",
            "builder-sans.css",
            "focused.css",
            "product-theme.css",
            "favicon.svg",
        ] {
            fs::write(dir.path().join(name), b"/* fixture */").expect("asset");
        }
        fs::write(dir.path().join("carousel.js"), b"void 0;").expect("asset");
        fs::write(dir.path().join("date-entry.js"), b"void 0;").expect("asset");
        fs::create_dir_all(dir.path().join("fonts")).expect("fonts");
        for font in [
            "inter-latin-wght.woff2",
            "ibm-plex-sans-latin-wght.woff2",
            "space-grotesk-latin-wght.woff2",
            "source-serif-4-latin-wght.woff2",
            "lora-latin-wght.woff2",
            "atkinson-hyperlegible-latin-400.woff2",
            "atkinson-hyperlegible-latin-700.woff2",
            "jetbrains-mono-latin-wght.woff2",
        ] {
            fs::write(dir.path().join("fonts").join(font), b"font").expect("font");
        }
        let (_, urls) = assets_from(dir.path()).expect("static tree");
        (i18n, urls)
    }

    #[test]
    fn f24_the_fallback_capture_is_reproducible() {
        let (i18n, assets) = fixture();
        let first = tempfile::tempdir().expect("temp");
        let second = tempfile::tempdir().expect("temp");
        let one = write_fallback(first.path(), Locale::En, &i18n, &assets).expect("render");
        let two = write_fallback(second.path(), Locale::En, &i18n, &assets).expect("render");
        assert_eq!(one, two, "two renders produced different manifests");
        assert_eq!(one.capture, "fallback");
        assert!(!one.pages.is_empty());
        assert_eq!(one.fallback.status, 404);

        let pages = fs::read(first.path().join("site/manifest.json")).expect("manifest");
        let again = fs::read(second.path().join("site/manifest.json")).expect("manifest");
        assert_eq!(pages, again, "the manifest is not byte-identical");
    }

    #[test]
    fn f24_every_manifest_object_exists_and_hashes_to_its_name() {
        let (i18n, assets) = fixture();
        let dir = tempfile::tempdir().expect("temp");
        let manifest = write_fallback(dir.path(), Locale::En, &i18n, &assets).expect("render");
        let checked = verify(dir.path()).expect("verify");
        assert_eq!(checked, manifest);
        assert!(manifest.pages.iter().all(|page| page.path.ends_with('/')));
        assert!(manifest.pages.iter().any(|page| page.path == "/home/"));
        assert!(
            manifest
                .pages
                .iter()
                .all(|page| page.object.starts_with("site/"))
        );
    }

    #[test]
    fn f24_a_tampered_object_is_caught_rather_than_served() {
        let (i18n, assets) = fixture();
        let dir = tempfile::tempdir().expect("temp");
        let manifest = write_fallback(dir.path(), Locale::En, &i18n, &assets).expect("render");
        let target = dir.path().join(&manifest.pages[0].object);
        fs::write(&target, b"not the page that was rendered").expect("tamper");
        let error = verify(dir.path()).expect_err("tampered object");
        assert!(error.to_string().contains("hash"), "{error}");
    }

    #[test]
    fn f24_the_object_key_carries_the_hash_and_the_slug() {
        let key = object_key("/discovery/featured/", "<html></html>");
        assert!(key.starts_with("site/discovery-featured/"));
        assert!(
            std::path::Path::new(&key)
                .extension()
                .is_some_and(|ext| ext.eq_ignore_ascii_case("html"))
        );
        let again = object_key("/discovery/featured/", "<html></html>");
        assert_eq!(key, again);
        assert_ne!(
            key,
            object_key("/discovery/featured/", "<html>other</html>")
        );
        assert!(object_key("/", "x").starts_with("site/index/"));
    }

    fn product_catalogue() -> Catalogue {
        let hash = |digit: char| std::iter::repeat_n(digit, 64).collect::<String>();
        let entry = |name: &str, moderation: Moderation| crate::data::catalogue::Entry {
            name: name.to_owned(),
            document: hash('a'),
            manifest: hash('b'),
            host: "dedicated.d8.ie".to_owned(),
            tick_hz: 60,
            updated_ms: 1_000,
            owner: hash('0'),
            moderation,
            published_ms: 1_668_000_000_000,
        };
        Catalogue::new(vec![
            entry("moon", Moderation::Visible),
            entry("hidden", Moderation::Hidden),
            entry("removed", Moderation::Removed),
        ])
        .expect("catalogue")
    }

    #[test]
    fn f24_the_product_capture_renders_only_facts_the_catalogue_has() {
        let (i18n, assets) = fixture();
        let catalogue = product_catalogue();
        let dir = tempfile::tempdir().expect("temp");
        let manifest =
            write_product(dir.path(), &catalogue, Locale::En, &i18n, &assets).expect("render");
        assert_eq!(manifest.capture, "product");
        let html = |path: &str| -> String {
            let page = manifest
                .pages
                .iter()
                .find(|page| page.path == path)
                .expect("page");
            fs::read_to_string(dir.path().join(&page.object)).expect("object")
        };

        let moon = html("/games/moon/");
        assert!(moon.contains("dedicated.d8.ie"), "host is on the page");
        assert!(moon.contains("60 Hz"), "tick rate is on the page");
        assert!(
            moon.contains(&"a".repeat(64)),
            "the document hash is on the page"
        );
        assert!(moon.contains("2022-11-09"), "first publish is on the page");
        assert!(!moon.contains("not being offered"));

        let hidden = html("/games/hidden/");
        assert!(hidden.contains("not being offered"));
        assert!(
            !manifest
                .pages
                .iter()
                .any(|page| page.path == "/games/removed/"),
            "a removed entry has no page to point at"
        );
        verify(dir.path()).expect("verify");
    }

    #[test]
    fn f24_the_first_publish_date_is_utc_and_stable() {
        assert_eq!(civil_date(0), "1970-01-01");
        assert_eq!(civil_date(1_668_000_000_000), "2022-11-09");
        assert_eq!(civil_date(1_795_219_200_000), "2026-11-21");
    }
}

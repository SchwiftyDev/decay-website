//! Content-addressed static assets.
//!
//! Every asset is served from an immutable URL containing its BLAKE3 hash.
//!
//! The hash names a generation, not the file: a page rendered before a restart still asks for the hash that was
//! current then, so the store also resolves by path and lets the handler serve that request once with `no-cache`.
//! Without it an open tab loses its stylesheet at the exact moment a deploy lands.
//! Only known, first-party formats are accepted. JavaScript is limited to
//! small, explicitly budgeted first-party islands. The store is built at startup,
//! so a missing or oversized asset is a deploy failure rather than a runtime
//! surprise.
//!
//! @requirements F-15, F-19

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::{Path, PathBuf};

use bytes::Bytes;

use crate::crypto::blake3_hex;
use crate::error::{Error, Result};

/// Maximum size of one static asset.
pub const MAX_SINGLE_ASSET_BYTES: u64 = 262_144;
/// Maximum size of the whole static tree.
///
/// Eight MiB, not a half: the real tree is eight web fonts plus the shell (640 KiB today), and a budget that the
/// repository's own tree cannot meet is a startup failure rather than a bound. The deploy guard's per-file and
/// total caps (`spec/cloudflare.toml`) remain the outer limit for what may be served.
pub const MAX_TOTAL_ASSET_BYTES: u64 = 8_388_608;
/// Maximum size of the first-party JavaScript island.
pub const MAX_JAVASCRIPT_BYTES: u64 = 17_408;

const REQUIRED_ASSETS: &[&str] = &[
    "tokens.css",
    "site.css",
    "roboto.css",
    "builder-sans.css",
    "bio-fonts.css",
    "favicon.svg",
    "carousel.js",
];

const BIO_FONTS: &[(&str, &str, &str)] = &[
    ("Inter", "fonts/inter-latin-wght.woff2", "400 700"),
    (
        "IBM Plex Sans",
        "fonts/ibm-plex-sans-latin-wght.woff2",
        "400 700",
    ),
    (
        "Space Grotesk",
        "fonts/space-grotesk-latin-wght.woff2",
        "400 700",
    ),
    (
        "Source Serif 4",
        "fonts/source-serif-4-latin-wght.woff2",
        "400 700",
    ),
    ("Lora", "fonts/lora-latin-wght.woff2", "400 700"),
    (
        "Atkinson Hyperlegible",
        "fonts/atkinson-hyperlegible-latin-400.woff2",
        "400",
    ),
    (
        "Atkinson Hyperlegible",
        "fonts/atkinson-hyperlegible-latin-700.woff2",
        "700",
    ),
    (
        "JetBrains Mono",
        "fonts/jetbrains-mono-latin-wght.woff2",
        "400 700",
    ),
];

/// One immutable asset.
#[derive(Clone, Debug)]
pub struct Asset {
    hash: String,
    content_type: &'static str,
    bytes: Bytes,
}

impl Asset {
    /// Content hash used in the public URL.
    #[must_use]
    pub fn hash(&self) -> &str {
        &self.hash
    }

    /// MIME type. Chosen from the extension allowlist, never sniffed.
    #[must_use]
    pub const fn content_type(&self) -> &'static str {
        self.content_type
    }

    /// Bytes to serve.
    #[must_use]
    pub fn bytes(&self) -> &Bytes {
        &self.bytes
    }
}

/// URLs for the small set of assets every page needs.
#[derive(Clone, Debug)]
pub struct AssetUrls {
    /// Immutable URL for `tokens.css`.
    pub tokens_css: String,
    /// Immutable URL for `site.css`.
    pub site_css: String,
    /// Immutable URL for `focused.css`.
    pub focused_css: String,
    /// Immutable URL for `product-theme.css`.
    pub product_theme_css: String,
    /// Immutable URL for the generated Roboto font face.
    pub roboto_css: String,
    /// Immutable URL for the generated Builder Sans font face.
    pub builder_sans_css: String,
    /// Immutable URL for the generated bio font faces.
    pub bio_fonts_css: String,
    /// Immutable URL for `favicon.svg`.
    pub favicon: String,
    /// Immutable URL for the page enhancement script.
    pub carousel_js: String,
    /// Immutable URL for the date entry helper.
    pub date_entry_js: String,
    /// Immutable URL for the `/character` body viewer, when this deployment has one.
    pub avatar_js: Option<String>,
    /// Immutable URL for the Body A preview bundle.
    pub body_a_glb: Option<String>,
    /// Immutable URL for the Body B preview bundle.
    pub body_b_glb: Option<String>,
    /// Immutable URLs for the wardrobe preview bundles, keyed `<slug>_<a|b>`.
    pub wardrobe_previews: BTreeMap<String, String>,
}

impl AssetUrls {
    /// Resolve required URLs, failing startup when one is absent.
    pub fn from_store(store: &AssetStore) -> Result<Self> {
        Self::with_prefix(store, "/assets")
    }

    /// Resolve required URLs under the origin's own prefix.
    ///
    /// `/assets/` and `/static/` are two names for this one store - the edge router forwards `/static/` here - so a
    /// page may use either without the files behind them diverging. There is no second copy of the site to fall out of
    /// step with this one.
    pub fn for_origin(store: &AssetStore) -> Result<Self> {
        Self::with_prefix(store, "/static")
    }

    fn with_prefix(store: &AssetStore, prefix: &str) -> Result<Self> {
        let resolve = |path: &str| {
            store
                .url_with_prefix(prefix, path)
                .ok_or_else(|| Error::Config(format!("required asset is missing: {path}")))
        };
        Ok(Self {
            tokens_css: resolve("tokens.css")?,
            site_css: resolve("site.css")?,
            focused_css: resolve("focused.css")?,
            product_theme_css: resolve("product-theme.css")?,
            roboto_css: resolve("roboto.css")?,
            builder_sans_css: resolve("builder-sans.css")?,
            bio_fonts_css: resolve("bio-fonts.css")?,
            favicon: resolve("favicon.svg")?,
            carousel_js: resolve("carousel.js")?,
            date_entry_js: resolve("date-entry.js")?,
            avatar_js: store.url_with_prefix(prefix, "avatar.js"),
            body_a_glb: store.url_with_prefix(prefix, "models/body_a.glb"),
            body_b_glb: store.url_with_prefix(prefix, "models/body_b.glb"),
            // A preview the deployment does not carry is simply absent, which is what the island checks before it
            // asks for one; the shipped pieces are the same table the form offers.
            wardrobe_previews: crate::cli::first_party_garments()
                .iter()
                .flat_map(|garment| {
                    ["a", "b"].into_iter().filter_map(move |side| {
                        store
                            .url_with_prefix(
                                prefix,
                                &format!("models/wardrobe/{}_{side}.glb", garment.slug),
                            )
                            .map(|url| (format!("{}_{side}", garment.slug), url))
                    })
                })
                .collect(),
        })
    }
}

/// All assets, keyed by their relative path.
#[derive(Clone, Debug)]
pub struct AssetStore {
    assets: BTreeMap<String, Asset>,
}

impl AssetStore {
    /// Load a static directory with strict limits.
    pub fn load(root: &Path) -> Result<Self> {
        let mut assets = BTreeMap::new();
        let mut total = 0_u64;
        let mut stack: Vec<PathBuf> = vec![root.to_path_buf()];
        while let Some(directory) = stack.pop() {
            let entries = fs::read_dir(&directory).map_err(|error| {
                Error::Config(format!(
                    "cannot read static dir {}: {error}",
                    directory.display()
                ))
            })?;
            for entry in entries {
                let entry = entry
                    .map_err(|error| Error::Config(format!("cannot read static entry: {error}")))?;
                let file_type = entry.file_type().map_err(|error| {
                    Error::Config(format!("cannot inspect static entry: {error}"))
                })?;
                if file_type.is_symlink() {
                    return Err(Error::Config(format!(
                        "static assets must not be symlinks: {}",
                        entry.path().display()
                    )));
                }
                if file_type.is_dir() {
                    stack.push(entry.path());
                    continue;
                }
                if !file_type.is_file() {
                    continue;
                }
                let path = entry.path();
                let relative = path
                    .strip_prefix(root)
                    .map_err(|error| Error::Config(format!("asset escaped static dir: {error}")))?;
                let relative = relative
                    .components()
                    .map(|component| {
                        component
                            .as_os_str()
                            .to_str()
                            .map(str::to_owned)
                            .ok_or_else(|| {
                                Error::Config("asset path is not valid UTF-8".to_owned())
                            })
                    })
                    .collect::<Result<Vec<_>>>()?
                    .join("/");
                if relative
                    .split('/')
                    .any(|part| part.is_empty() || part.starts_with('.'))
                {
                    return Err(Error::Config(format!(
                        "static asset has an unsafe path: {relative}"
                    )));
                }
                let extension = path
                    .extension()
                    .and_then(|value| value.to_str())
                    .map(str::to_ascii_lowercase)
                    .unwrap_or_default();
                // Markdown beside an asset is a note for whoever replaces the art, never a served file. It is
                // skipped by name rather than by a wildcard, so a typo in an asset's extension is still a
                // startup failure instead of a silently missing file.
                if extension == "md" {
                    continue;
                }
                let content_type = mime_for(&extension).ok_or_else(|| {
                    Error::Config(format!(
                        "unsupported static asset type .{extension}: {relative}"
                    ))
                })?;
                let bytes = fs::read(&path).map_err(|error| {
                    Error::Config(format!("cannot read asset {relative}: {error}"))
                })?;
                let size = u64::try_from(bytes.len()).unwrap_or(u64::MAX);
                validate_asset_budget(&relative, &extension, size)?;
                total = total.saturating_add(size);
                if total > MAX_TOTAL_ASSET_BYTES {
                    return Err(Error::Config(
                        "static asset tree exceeds the total byte budget".to_owned(),
                    ));
                }
                let hash = blake3_hex(&bytes);
                assets.insert(
                    relative,
                    Asset {
                        hash,
                        content_type,
                        bytes: Bytes::from(bytes),
                    },
                );
            }
        }
        if assets.is_empty() {
            return Err(Error::Config("static asset tree is empty".to_owned()));
        }
        insert_font_csses(&mut assets);
        let store = Self { assets };
        store.require(REQUIRED_ASSETS)?;
        Ok(store)
    }

    /// Fail if a required asset is absent.
    pub fn require(&self, paths: &[&str]) -> Result<()> {
        for path in paths {
            if !self.assets.contains_key(*path) {
                return Err(Error::Config(format!("required asset is missing: {path}")));
            }
        }
        Ok(())
    }

    /// Public immutable URL for an asset path.
    #[must_use]
    pub fn url(&self, path: &str) -> Option<String> {
        self.url_with_prefix("/assets", path)
    }

    /// Immutable URL for an asset path under an explicit prefix.
    #[must_use]
    pub fn url_with_prefix(&self, prefix: &str, path: &str) -> Option<String> {
        self.assets
            .get(path)
            .map(|asset| format!("{prefix}/{}/{}", asset.hash, path))
    }

    /// Look up an asset only when both path and hash match.
    #[must_use]
    pub fn lookup(&self, hash: &str, path: &str) -> Option<&Asset> {
        if !is_safe_relative(path) {
            return None;
        }
        self.assets.get(path).filter(|asset| asset.hash == hash)
    }

    /// Look up an asset by its path, whatever hash the caller named.
    ///
    /// The hash in a URL is a cache key. A page rendered by the previous process gets its stylesheet from this
    /// lookup instead of a 404, and the handler marks that answer `no-cache` so the next navigation asks for the
    /// hash that is current now.
    #[must_use]
    pub fn lookup_any(&self, path: &str) -> Option<&Asset> {
        if !is_safe_relative(path) {
            return None;
        }
        self.assets.get(path)
    }

    /// Number of assets.
    #[must_use]
    pub fn len(&self) -> usize {
        self.assets.len()
    }

    /// Whether the store is empty.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.assets.is_empty()
    }

    /// Write the store into a Pages tree at `/assets/<hash>/<path>`, and remove generations it no longer has.
    ///
    /// A static page names a hashed URL, so that URL has to exist in the tree the page is served from. Exporting the
    /// whole store is what keeps the page and the tree in step; a hand-copied subset drifts, and that is how a font
    /// stylesheet came to be a generation behind the document naming it. Pruning is the other half: a generation the
    /// current store does not have can never be requested again, so keeping it only bloats the deploy.
    ///
    /// Returns the number of files written.
    pub fn export(&self, out: &Path) -> Result<usize> {
        let root = out.join("assets");
        let mut written = 0_usize;
        let mut generations = BTreeSet::new();
        for (path, asset) in &self.assets {
            generations.insert(asset.hash.as_str());
            let mut target = root.join(&asset.hash);
            for part in path.split('/') {
                target.push(part);
            }
            if fs::read(&target).is_ok_and(|existing| existing == asset.bytes.as_ref()) {
                continue;
            }
            if let Some(parent) = target.parent() {
                fs::create_dir_all(parent)
                    .map_err(|error| Error::Config(format!("{}: {error}", parent.display())))?;
            }
            fs::write(&target, &asset.bytes)
                .map_err(|error| Error::Config(format!("{}: {error}", target.display())))?;
            written += 1;
        }
        let entries = match fs::read_dir(&root) {
            Ok(entries) => entries,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(written),
            Err(error) => return Err(Error::Config(format!("{}: {error}", root.display()))),
        };
        for entry in entries {
            let entry = entry
                .map_err(|error| Error::Config(format!("cannot read asset entry: {error}")))?;
            let name = entry.file_name();
            let Some(name) = name.to_str() else { continue };
            let is_generation = name.len() == 64 && name.chars().all(|c| c.is_ascii_hexdigit());
            if !is_generation || generations.contains(name) {
                continue;
            }
            fs::remove_dir_all(entry.path()).map_err(|error| {
                Error::Config(format!("cannot prune {}: {error}", entry.path().display()))
            })?;
        }
        Ok(written)
    }
}

/// Reject traversal and ambiguous paths before touching the map.
#[must_use]
pub fn is_safe_relative(path: &str) -> bool {
    !path.is_empty()
        && !path.starts_with('/')
        && !path.contains('\\')
        && !path.contains('\0')
        && !path
            .split('/')
            .any(|part| part.is_empty() || part == "." || part == "..")
}

fn insert_font_csses(assets: &mut BTreeMap<String, Asset>) {
    insert_roboto_css(assets);
    insert_builder_sans_css(assets);
    insert_bio_fonts_css(assets);
}

fn insert_roboto_css(assets: &mut BTreeMap<String, Asset>) {
    // Relative: one level up into the font's own hashed directory. That keeps the same stylesheet working under
    // `/assets/` and under the origin's `/static/`, without the CSS having to know which prefix served it.
    let font_url = assets
        .get("fonts/roboto-latin.woff2")
        .map(|font| format!("../{}/fonts/roboto-latin.woff2", font.hash));
    let font_face = font_url.map_or_else(String::new, |url| {
        format!(
            "@font-face{{font-family:\"Roboto\";font-style:normal;font-weight:400 700;font-display:swap;src:url(\"{url}\") format(\"woff2\");}}"
        )
    });
    let bytes = Bytes::from(font_face.into_bytes());
    let hash = blake3_hex(&bytes);
    assets.insert(
        "roboto.css".to_owned(),
        Asset {
            hash,
            content_type: "text/css; charset=utf-8",
            bytes,
        },
    );
}

fn insert_builder_sans_css(assets: &mut BTreeMap<String, Asset>) {
    let font_url = assets
        .get("fonts/builder-sans-regular.otf")
        .map(|font| format!("../{}/fonts/builder-sans-regular.otf", font.hash));
    let font_face = font_url.map_or_else(String::new, |url| {
        format!(
            "@font-face{{font-family:\"Builder Sans\";font-style:normal;font-weight:400;font-display:swap;src:url(\"{url}\") format(\"opentype\");}}"
        )
    });
    let bytes = Bytes::from(font_face.into_bytes());
    let hash = blake3_hex(&bytes);
    assets.insert(
        "builder-sans.css".to_owned(),
        Asset {
            hash,
            content_type: "text/css; charset=utf-8",
            bytes,
        },
    );
}

fn insert_bio_fonts_css(assets: &mut BTreeMap<String, Asset>) {
    let css = BIO_FONTS
        .iter()
        .filter_map(|(family, path, weight)| {
            let font = assets.get(*path)?;
            Some(format!(
                "@font-face{{font-family:\"{family}\";font-style:normal;font-weight:{weight};font-display:swap;src:url(\"../{}/{path}\") format(\"woff2\");}}",
                font.hash
            ))
        })
        .collect::<String>();
    let bytes = Bytes::from(css.into_bytes());
    let hash = blake3_hex(&bytes);
    assets.insert(
        "bio-fonts.css".to_owned(),
        Asset {
            hash,
            content_type: "text/css; charset=utf-8",
            bytes,
        },
    );
}

fn validate_asset_budget(relative: &str, extension: &str, size: u64) -> Result<()> {
    if size > MAX_SINGLE_ASSET_BYTES {
        return Err(Error::Config(format!(
            "asset {relative} is {size} bytes, over the per-asset budget"
        )));
    }
    if extension == "js" && size > MAX_JAVASCRIPT_BYTES {
        return Err(Error::Config(format!(
            "asset {relative} is {size} bytes, over the JavaScript budget"
        )));
    }
    Ok(())
}

fn mime_for(extension: &str) -> Option<&'static str> {
    match extension {
        "css" => Some("text/css; charset=utf-8"),
        "js" => Some("text/javascript; charset=utf-8"),
        "svg" => Some("image/svg+xml"),
        "png" => Some("image/png"),
        "jpg" | "jpeg" => Some("image/jpeg"),
        "webp" => Some("image/webp"),
        "avif" => Some("image/avif"),
        "woff2" => Some("font/woff2"),
        "otf" => Some("font/otf"),
        "ico" => Some("image/x-icon"),
        "glb" => Some("model/gltf-binary"),
        "txt" => Some("text/plain; charset=utf-8"),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use std::fs;

    use tempfile::tempdir;

    use super::*;

    fn store() -> (tempfile::TempDir, AssetStore) {
        let directory = tempdir().unwrap();
        fs::write(directory.path().join("tokens.css"), ":root{}").unwrap();
        fs::write(directory.path().join("site.css"), "body{margin:0}").unwrap();
        fs::write(
            directory.path().join("favicon.svg"),
            "<svg xmlns=\"http://www.w3.org/2000/svg\"></svg>",
        )
        .unwrap();
        fs::write(directory.path().join("carousel.js"), "void 0;").unwrap();
        let store = AssetStore::load(directory.path()).unwrap();
        (directory, store)
    }

    #[test]
    fn f15_asset_urls_are_content_hashed() {
        let (_directory, store) = store();
        let url = store.url("site.css").unwrap();
        assert!(url.starts_with("/assets/"));
        assert!(url.ends_with("/site.css"));
        let hash = url
            .strip_prefix("/assets/")
            .and_then(|rest| rest.split_once('/'))
            .map(|(hash, _)| hash)
            .unwrap();
        assert_eq!(hash.len(), 64);
        assert!(store.lookup(hash, "site.css").is_some());
        assert!(store.lookup(hash, "tokens.css").is_none());
        assert!(store.lookup("0", "site.css").is_none());
    }

    #[test]
    fn f15_a_stale_hash_is_still_resolved_by_path() {
        let (_directory, store) = store();
        let hash = store.lookup_hash_for_test("site.css");
        assert!(store.lookup(&hash, "site.css").is_some());
        // A page from the previous generation names a hash this process no longer knows. The path still identifies
        // the file, which is what keeps an open tab styled across a deploy.
        assert!(store.lookup("0".repeat(64).as_str(), "site.css").is_none());
        assert_eq!(
            store.lookup_any("site.css").map(Asset::hash),
            Some(hash.as_str())
        );
        assert!(store.lookup_any("missing.css").is_none());
        assert!(store.lookup_any("../site.css").is_none());
    }

    #[test]
    fn f15_traversal_is_rejected() {
        let (_directory, store) = store();
        let hash = store.lookup_hash_for_test("site.css");
        assert!(store.lookup(&hash, "../site.css").is_none());
        assert!(store.lookup(&hash, "a/../../site.css").is_none());
        assert!(store.lookup(&hash, "..\\site.css").is_none());
        assert!(store.lookup(&hash, "/site.css").is_none());
    }

    #[test]
    fn f19_roboto_css_uses_the_content_hashed_font() {
        let directory = tempdir().unwrap();
        fs::write(directory.path().join("tokens.css"), ":root{}").unwrap();
        fs::write(directory.path().join("site.css"), "body{margin:0}").unwrap();
        fs::write(directory.path().join("favicon.svg"), "<svg></svg>").unwrap();
        fs::create_dir(directory.path().join("fonts")).unwrap();
        fs::write(directory.path().join("fonts/roboto-latin.woff2"), b"font").unwrap();
        fs::write(directory.path().join("carousel.js"), "void 0;").unwrap();
        let store = AssetStore::load(directory.path()).unwrap();
        let css = store.assets.get("roboto.css").unwrap();
        let css = String::from_utf8(css.bytes().to_vec()).unwrap();
        assert!(css.contains("font-family:\"Roboto\""));
        // Relative, one level up into the font's own hash: it resolves under `/assets/` and under `/static/`.
        let hash = store.lookup_hash_for_test("fonts/roboto-latin.woff2");
        assert!(css.contains(&format!("../{hash}/fonts/roboto-latin.woff2")));
    }

    #[test]
    fn f19_builder_sans_css_uses_the_content_hashed_font() {
        let directory = tempdir().unwrap();
        fs::write(directory.path().join("tokens.css"), ":root{}").unwrap();
        fs::write(directory.path().join("site.css"), "body{margin:0}").unwrap();
        fs::write(directory.path().join("favicon.svg"), "<svg></svg>").unwrap();
        fs::create_dir(directory.path().join("fonts")).unwrap();
        fs::write(
            directory.path().join("fonts/builder-sans-regular.otf"),
            b"font",
        )
        .unwrap();
        fs::write(directory.path().join("carousel.js"), "void 0;").unwrap();
        let store = AssetStore::load(directory.path()).unwrap();
        let css = store.assets.get("builder-sans.css").unwrap();
        let css = String::from_utf8(css.bytes().to_vec()).unwrap();
        assert!(css.contains("font-family:\"Builder Sans\""));
        assert!(css.contains("font-weight:400"));
        let hash = store.lookup_hash_for_test("fonts/builder-sans-regular.otf");
        assert!(css.contains(&format!("../{hash}/fonts/builder-sans-regular.otf")));
    }

    #[test]
    fn f19_bio_fonts_css_uses_content_hashed_fonts() {
        let directory = tempdir().unwrap();
        fs::write(directory.path().join("tokens.css"), ":root{}").unwrap();
        fs::write(directory.path().join("site.css"), "body{margin:0}").unwrap();
        fs::write(directory.path().join("favicon.svg"), "<svg></svg>").unwrap();
        fs::create_dir(directory.path().join("fonts")).unwrap();
        fs::write(
            directory.path().join("fonts/inter-latin-wght.woff2"),
            b"inter",
        )
        .unwrap();
        fs::write(
            directory.path().join("fonts/lora-latin-wght.woff2"),
            b"lora",
        )
        .unwrap();
        fs::write(directory.path().join("carousel.js"), "void 0;").unwrap();
        let store = AssetStore::load(directory.path()).unwrap();
        let inter_path = "fonts/inter-latin-wght.woff2";
        let lora_path = "fonts/lora-latin-wght.woff2";
        let inter_hash = store.lookup_hash_for_test(inter_path);
        let lora_hash = store.lookup_hash_for_test(lora_path);
        let css = store.assets.get("bio-fonts.css").unwrap();
        let css = String::from_utf8(css.bytes().to_vec()).unwrap();
        assert!(css.contains("font-family:\"Inter\""));
        assert!(css.contains("font-family:\"Lora\""));
        assert!(css.contains(&format!("../{inter_hash}/{inter_path}")));
        assert!(css.contains(&format!("../{lora_hash}/{lora_path}")));
    }

    #[test]
    fn f19_javascript_is_allowlisted_and_served() {
        let directory = tempdir().unwrap();
        fs::write(directory.path().join("tokens.css"), ":root{}").unwrap();
        fs::write(directory.path().join("site.css"), "body{margin:0}").unwrap();
        fs::write(directory.path().join("favicon.svg"), "<svg></svg>").unwrap();
        fs::write(directory.path().join("carousel.js"), "void 0;").unwrap();
        let store = AssetStore::load(directory.path()).unwrap();
        let hash = store.lookup_hash_for_test("carousel.js");
        let asset = store.lookup(&hash, "carousel.js").unwrap();
        assert_eq!(asset.content_type(), "text/javascript; charset=utf-8");
        assert!(!asset.bytes().is_empty());
    }

    #[test]
    fn f19_glb_is_allowlisted_as_a_model() {
        let directory = tempdir().unwrap();
        fs::write(directory.path().join("tokens.css"), ":root{}").unwrap();
        fs::write(directory.path().join("site.css"), "body{margin:0}").unwrap();
        fs::write(directory.path().join("favicon.svg"), "<svg></svg>").unwrap();
        fs::write(directory.path().join("carousel.js"), "void 0;").unwrap();
        fs::create_dir(directory.path().join("models")).unwrap();
        fs::write(directory.path().join("models/body_a.glb"), b"glTF").unwrap();
        let store = AssetStore::load(directory.path()).unwrap();
        let hash = store.lookup_hash_for_test("models/body_a.glb");
        let asset = store.lookup(&hash, "models/body_a.glb").unwrap();
        assert_eq!(asset.content_type(), "model/gltf-binary");
    }

    #[test]
    fn f19_the_production_tree_ships_the_character_viewer() {
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../static");
        let store = AssetStore::load(&root).unwrap();
        let urls = AssetUrls::for_origin(&store).unwrap();
        assert!(
            urls.avatar_js
                .as_deref()
                .is_some_and(|url| url.ends_with("/avatar.js"))
        );
        assert!(
            urls.body_a_glb
                .as_deref()
                .is_some_and(|url| url.ends_with("/models/body_a.glb"))
        );
        assert!(
            urls.body_b_glb
                .as_deref()
                .is_some_and(|url| url.ends_with("/models/body_b.glb"))
        );
    }

    #[test]
    fn f19_javascript_over_budget_is_rejected() {
        let directory = tempdir().unwrap();
        fs::write(directory.path().join("tokens.css"), ":root{}").unwrap();
        fs::write(directory.path().join("site.css"), "body{margin:0}").unwrap();
        fs::write(directory.path().join("favicon.svg"), "<svg></svg>").unwrap();
        let oversized = vec![b'x'; usize::try_from(MAX_JAVASCRIPT_BYTES).unwrap() + 1];
        fs::write(directory.path().join("carousel.js"), oversized).unwrap();
        let error = AssetStore::load(directory.path()).unwrap_err();
        assert!(error.to_string().contains("over the JavaScript budget"));
    }

    #[test]
    fn f19_unknown_asset_types_are_rejected() {
        let directory = tempdir().unwrap();
        fs::write(directory.path().join("tokens.css"), ":root{}").unwrap();
        fs::write(directory.path().join("site.css"), "body{margin:0}").unwrap();
        fs::write(directory.path().join("favicon.svg"), "<svg></svg>").unwrap();
        fs::write(directory.path().join("carousel.js"), "void 0;").unwrap();
        fs::write(directory.path().join("module.wasm"), b"wasm").unwrap();
        let error = AssetStore::load(directory.path()).unwrap_err();
        assert!(error.to_string().contains("unsupported static asset type"));
    }

    impl AssetStore {
        fn lookup_hash_for_test(&self, path: &str) -> String {
            self.assets.get(path).unwrap().hash.clone()
        }
    }
}

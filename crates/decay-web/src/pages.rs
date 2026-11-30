//! The static face: the Pages tree, rendered from the same chrome the origin serves.
//!
//! The tree is generated, not authored. Each page contributes only its own prose (`pages/<slug>.html`); the
//! document around it — head, top bar, rail, mobile footer — comes from [`crate::templates::document`], which is
//! built from the same functions the origin's pages use. Two consequences follow, and both are the point:
//!
//! - A change to the chrome in Rust reaches all eleven static pages in the same deploy. It used to reach none.
//! - The stylesheets are named by path (`/tokens.css`), not by a content hash, because the file Pages serves is at
//!   that name. A page cached for a minute can never name a stylesheet the next deploy deleted.
//!
//! `--check` renders into memory and compares instead of writing, so a stale checked-in tree is a failing gate
//! rather than a page that quietly disagrees with the app.
//!
//! @requirements F-15, F-19

use std::fs;
use std::path::{Path, PathBuf};

use crate::assets::{AssetStore, AssetUrls};
use crate::crypto::{hex_lower, sha256};
use crate::error::{Error, Result};
use crate::i18n::{I18n, Locale};
use crate::templates::{HomeView, PageLinks, document, home_body};

/// Where one page's content comes from.
pub enum Body {
    /// Prose checked into `pages/<slug>.html`, wrapped in the app's chrome.
    Prose(&'static str),
    /// The app's own home content, rendered with nothing published: the same markup the origin serves a reader who is
    /// not signed in. It is not a fragment because a hand-kept copy of a page that reads the database drifts from it.
    Home,
}

/// One published page: its source, its output path, and the rail entry it marks current.
pub struct Page {
    /// Where the page's content comes from.
    pub body: Body,
    /// Output path under the tree root, `/`-separated.
    pub path: &'static str,
    /// The page's own title, without the site name.
    pub title: &'static str,
    /// Which rail entry this page is, so `aria-current` is right on the page itself.
    pub current: Option<&'static str>,
}

/// Every page the static half publishes.
pub const PAGES: &[Page] = &[
    Page {
        body: Body::Home,
        path: "home/index.html",
        title: "Home",
        current: Some("/home"),
    },
    Page {
        body: Body::Prose("about"),
        path: "about/index.html",
        title: "About Decay",
        current: None,
    },
    Page {
        body: Body::Prose("news"),
        path: "news/index.html",
        title: "News",
        current: None,
    },
    Page {
        body: Body::Prose("help"),
        path: "help/index.html",
        title: "Help",
        current: None,
    },
    Page {
        body: Body::Prose("privacy"),
        path: "privacy/index.html",
        title: "Privacy",
        current: None,
    },
    Page {
        body: Body::Prose("terms"),
        path: "terms/index.html",
        title: "Terms",
        current: None,
    },
    Page {
        body: Body::Prose("cookies"),
        path: "cookies/index.html",
        title: "Cookies",
        current: None,
    },
    Page {
        body: Body::Prose("donate-thanks"),
        path: "donate/thanks/index.html",
        title: "Thank you",
        current: None,
    },
    Page {
        body: Body::Prose("donate-cancelled"),
        path: "donate/cancelled/index.html",
        title: "Funding cancelled",
        current: None,
    },
    // I9's documentation: the three commands an agent needs and the grant it must hold. A static page because it
    // describes a surface that runs on the reader's machine; the origin has nothing to add to it.
    Page {
        body: Body::Prose("agent"),
        path: "docs/agent/index.html",
        title: "Drive the editor from an agent",
        current: None,
    },
    Page {
        body: Body::Prose("not-found"),
        path: "404.html",
        title: "Page not found",
        current: None,
    },
];

/// Render every page and write it under `out`, or compare when `check` is set.
///
/// Returns the number of pages that differed; in check mode that number is the failure count, and in write mode it
/// is the number of pages whose bytes actually changed. A tree that is already current writes nothing.
pub fn write(out: &Path, pages_dir: &Path, static_dir: &Path, check: bool) -> Result<usize> {
    let store = AssetStore::load(static_dir)?;
    let assets = AssetUrls::from_store(&store)?;
    if !check {
        store.export(out)?;
    }
    let mut changed = 0_usize;
    // The named stylesheets are part of the tree, not a copy made beside it: `/site.css` is what every page links,
    // and a tree whose copy is older than the page is the failure this replaced.
    for name in NAMED_STYLESHEETS {
        let source = static_dir.join(name);
        let bytes = fs::read(&source)
            .map_err(|error| Error::Config(format!("{}: {error}", source.display())))?;
        let target = out.join(name);
        if fs::read(&target).unwrap_or_default() == bytes {
            continue;
        }
        changed += 1;
        if check {
            println!("STALE {}", target.display());
            continue;
        }
        fs::write(&target, &bytes)
            .map_err(|error| Error::Config(format!("{}: {error}", target.display())))?;
    }
    let links = links(out, static_dir, &assets)?;
    let i18n = I18n::builtin(Locale::En.tag(), false)?;
    let mut rendered: Vec<(PathBuf, String)> = Vec::with_capacity(PAGES.len() + 1);
    for page in PAGES {
        let body = match page.body {
            Body::Prose(slug) => {
                let source = pages_dir.join(format!("{slug}.html"));
                fs::read_to_string(&source)
                    .map_err(|error| Error::Config(format!("{}: {error}", source.display())))?
            }
            Body::Home => home_body(Locale::En, &i18n, &HomeView::default()).into_string(),
        };
        // A drag rail is content, not chrome: only the page that carries one loads the script that drives it.
        let drag = body.contains("data-drag=");
        let markup = document(
            Locale::En,
            &i18n,
            &links,
            page.title,
            page.current,
            &body,
            drag,
        )
        .into_string();
        rendered.push((out.join(page.path), markup));
    }
    // `/` is the home document, not a copy of it: a redirect there would cost a round trip on the one URL people
    // type, and `check_pages.py` asserts the two are the same bytes.
    let home = rendered
        .iter()
        .find(|(path, _)| path.ends_with("home/index.html"))
        .map(|(_, markup)| markup.clone())
        .ok_or_else(|| Error::Internal("the static tree has no home page".to_owned()))?;
    rendered.push((out.join("index.html"), home));

    for (path, markup) in rendered {
        let current = fs::read_to_string(&path).unwrap_or_default();
        if current == markup {
            continue;
        }
        changed += 1;
        if check {
            println!("STALE {}", path.display());
            continue;
        }
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent)
                .map_err(|error| Error::Config(format!("{}: {error}", parent.display())))?;
        }
        fs::write(&path, markup.as_bytes())
            .map_err(|error| Error::Config(format!("{}: {error}", path.display())))?;
    }
    Ok(changed)
}

/// Resolve the URLs a static page links to.
///
/// Stylesheets are named by path with a version suffix; the fonts and the carousel come from the store, which is
/// the same store the origin serves. The viewer scripts and the `.ico` are files beside the pages, so they are
/// hashed from the output tree itself and cannot name a version that is not there.
fn links(out: &Path, static_dir: &Path, assets: &AssetUrls) -> Result<PageLinks> {
    let named = |name: &str| -> Result<String> {
        let path = static_dir.join(name);
        let bytes = fs::read(&path)
            .map_err(|error| Error::Config(format!("{}: {error}", path.display())))?;
        Ok(format!("/{name}?v={}", version(&bytes)))
    };
    let beside = |name: &str| -> Result<String> {
        let path = out.join(name);
        let bytes = fs::read(&path)
            .map_err(|error| Error::Config(format!("{}: {error}", path.display())))?;
        Ok(format!("/{name}?v={}", version(&bytes)))
    };
    Ok(PageLinks {
        tokens_css: named("tokens.css")?,
        site_css: named("site.css")?,
        focused_css: named("focused.css")?,
        product_theme_css: named("product-theme.css")?,
        roboto_css: assets.roboto_css.clone(),
        builder_sans_css: assets.builder_sans_css.clone(),
        bio_fonts_css: assets.bio_fonts_css.clone(),
        favicon: assets.favicon.clone(),
        carousel_js: assets.carousel_js.clone(),
        favicon_ico: beside("favicon.ico")?,
        viewer_hint_js: beside("viewer-hint.js")?,
        viewer_js: beside("viewer.js")?,
        drag_js: beside("drag.js")?,
    })
}

/// The stylesheets a page names by path, so the tree it is served from holds them at that name.
const NAMED_STYLESHEETS: [&str; 4] = ["tokens.css", "site.css", "focused.css", "product-theme.css"];

/// The first eight hex digits of the content hash: a version that changes exactly when the bytes do.
fn version(bytes: &[u8]) -> String {
    hex_lower(&sha256(bytes))[..8].to_owned()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The published tree is every page in [`PAGES`] plus `/`, and each output path is unique.
    #[test]
    fn f15_every_page_has_one_output_path() {
        let mut seen = std::collections::BTreeSet::new();
        for page in PAGES {
            assert!(seen.insert(page.path), "duplicate path {}", page.path);
            assert!(
                Path::new(page.path)
                    .extension()
                    .is_some_and(|extension| extension.eq_ignore_ascii_case("html")),
                "{} is not a document",
                page.path
            );
        }
        assert!(PAGES.iter().any(|page| matches!(page.body, Body::Home)));
    }

    /// The version suffix is eight hex digits, so a page link cannot be mistaken for a hashed asset path.
    #[test]
    fn f15_a_version_is_eight_hex_digits() {
        let first = version(b"body{color:#fff}");
        assert_eq!(first.len(), 8);
        assert!(first.chars().all(|digit| digit.is_ascii_hexdigit()));
        assert_ne!(first, version(b"body{color:#000}"));
    }
}

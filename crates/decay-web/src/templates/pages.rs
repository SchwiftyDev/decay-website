//! The static face's document shell.
//!
//! The pages published to Pages are prose, but their chrome is not theirs: the top bar, the rail and the mobile
//! footer come from the same functions the origin serves. That is the whole point of this module. Before it, the
//! static tree carried eleven hand-kept copies of the shell, and a change to the rail in Rust reached the app and
//! none of the static pages, which is exactly how the two halves grew different top bars and different control
//! styling while every gate still passed.
//!
//! What differs from [`super::layout`] is only what a static page genuinely needs: stylesheets by name rather than
//! by content hash, because Pages serves the file at that name, and the two viewer scripts that decide the account
//! chip's state in the browser.
//!
//! @requirements F-15, F-19

use maud::{DOCTYPE, Markup, PreEscaped, html};

use crate::i18n::{I18n, Locale};

use super::{mobile_footer, rail, topbar};

/// Every URL one static page links to.
///
/// The stylesheets are named by path with a version suffix rather than by content hash: a page cached for even a
/// minute must never name a file the next deploy has deleted. The scripts are first-party and served beside the
/// pages, so their versions are taken from the same directory the document is written into.
#[derive(Clone, Debug)]
pub struct PageLinks {
    /// `/tokens.css?v=…` — the design tokens the rest of the stylesheets read.
    pub tokens_css: String,
    /// `/site.css?v=…`.
    pub site_css: String,
    /// `/focused.css?v=…`.
    pub focused_css: String,
    /// `/product-theme.css?v=…`.
    pub product_theme_css: String,
    /// `/assets/<hash>/roboto.css`.
    pub roboto_css: String,
    /// `/assets/<hash>/builder-sans.css`.
    pub builder_sans_css: String,
    /// `/assets/<hash>/bio-fonts.css`.
    pub bio_fonts_css: String,
    /// `/assets/<hash>/favicon.svg`.
    pub favicon: String,
    /// `/assets/<hash>/carousel.js`.
    pub carousel_js: String,
    /// `/favicon.ico`.
    pub favicon_ico: String,
    /// `/viewer-hint.js?v=…`, loaded before paint so the account chip does not flash.
    pub viewer_hint_js: String,
    /// `/viewer.js?v=…`, deferred.
    pub viewer_js: String,
    /// `/drag.js?v=…`, emitted only by the page whose content carries a drag rail.
    pub drag_js: String,
}

/// Render one static page.
///
/// `title` is the page's own title, without the site name, and `body` is the page's content inside Home's
/// `.main__inner`. The body is first-party markup checked into this repository, so it is inserted unescaped: it is
/// authored HTML, not a value. Every interpolated value in this module is still escaped by maud.
#[must_use]
pub fn document(
    locale: Locale,
    i18n: &I18n,
    links: &PageLinks,
    title: &str,
    current_path: Option<&str>,
    body: &str,
    drag: bool,
) -> Markup {
    let site_name = i18n.t(locale, "site.name");
    let skip_label = i18n.t(locale, "skip.link");
    let direction = locale.direction();
    html! {
        (DOCTYPE)
        html lang=(locale.tag()) dir=(direction.as_str()) {
            head {
                meta charset="utf-8";
                meta name="viewport" content="width=device-width, initial-scale=1";
                meta name="color-scheme" content="dark";
                meta name="theme-color" content="#0a0b0c";
                meta name="referrer" content="no-referrer";
                meta name="robots" content="noindex, nofollow";
                title { (title) " \u{00b7} " (site_name) }
                link rel="icon" href=(links.favicon) type="image/svg+xml";
                link rel="icon" href=(links.favicon_ico) sizes="any";
                link rel="stylesheet" href=(links.roboto_css);
                link rel="stylesheet" href=(links.builder_sans_css);
                link rel="stylesheet" href=(links.bio_fonts_css);
                link rel="stylesheet" href=(links.tokens_css);
                link rel="stylesheet" href=(links.site_css);
                link rel="stylesheet" href=(links.product_theme_css);
                link rel="stylesheet" href=(links.focused_css);
                script src=(links.carousel_js) defer="";
                @if drag {
                    script src=(links.drag_js) defer="";
                }
                script src=(links.viewer_hint_js) {}
                script src=(links.viewer_js) defer="";
            }
            body {
                a class="skip-link" href="#main" { (skip_label) }
                (topbar(locale, i18n))
                div class="workspace" {
                    (rail(locale, i18n, current_path))
                    main id="main" class="main" tabindex="-1" {
                        div class="main__inner" {
                            (PreEscaped(body))
                        }
                    }
                }
                (mobile_footer(locale, i18n))
            }
        }
    }
}

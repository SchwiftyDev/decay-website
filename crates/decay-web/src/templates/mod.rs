//! Compiled, context-aware HTML.
//!
//! Templates are Rust, so there is no runtime template parser and no raw sink
//! in a template file. Maud escapes every interpolation by default. The shell
//! emits one content-hashed, first-party script and no inline style or
//! third-party URL.
//!
//! @requirements F-15, F-19

mod brand;
mod icons;
mod pages;

pub use pages::{PageLinks, document};

use maud::{DOCTYPE, Markup, PreEscaped, html};

use crate::assets::AssetUrls;
use crate::http::viewer::current;
use crate::i18n::{Direction, I18n, Locale};
use crate::servers::{Section, State};

use self::icons::{IconName, icon};

/// Document shell shared by every HTML response.
#[allow(clippy::needless_pass_by_value)]
#[must_use]
pub fn layout(
    locale: Locale,
    i18n: &I18n,
    assets: &AssetUrls,
    title_key: &str,
    current_path: Option<&str>,
    content: Markup,
) -> Markup {
    titled(
        locale,
        i18n,
        assets,
        &i18n.t(locale, title_key),
        current_path,
        content,
    )
}

/// A prose page: a checked-in fragment wrapped in the same chrome every other page uses.
///
/// The edge serves the copy pages from objects, so their markup has to be the origin's own shell rather than the
/// Pages project's: a page that named `/tokens.css` would ask the Worker for a path the capture does not hold.
#[must_use]
pub fn prose_page(
    locale: Locale,
    i18n: &I18n,
    assets: &AssetUrls,
    title: &str,
    current_path: Option<&str>,
    body: &str,
) -> Markup {
    titled(
        locale,
        i18n,
        assets,
        title,
        current_path,
        PreEscaped(body.to_owned()),
    )
}

/// [`layout`] with the title already resolved.
///
/// `content` is owned because `maud`'s interpolation consumes it; clippy reads the expansion as an unused value, which
/// is the same reason [`layout`] carries the allow.
#[allow(clippy::needless_pass_by_value)]
fn titled(
    locale: Locale,
    i18n: &I18n,
    assets: &AssetUrls,
    page_title: &str,
    current_path: Option<&str>,
    content: Markup,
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
                meta name="referrer" content="no-referrer";
                meta name="robots" content="noindex, nofollow";
                title { (page_title) " \u{00b7} " (site_name) }
                link rel="icon" href=(assets.favicon) type="image/svg+xml";
                link rel="stylesheet" href=(assets.roboto_css);
                link rel="stylesheet" href=(assets.builder_sans_css);
                link rel="stylesheet" href=(assets.bio_fonts_css);
                link rel="stylesheet" href=(assets.tokens_css);
                link rel="stylesheet" href=(assets.site_css);
                link rel="stylesheet" href=(assets.focused_css);
                link rel="stylesheet" href=(assets.product_theme_css);
                script src=(assets.carousel_js) defer="" {}
            }
            body {
                a class="skip-link" href="#main" { (skip_label) }
                (topbar(locale, i18n))
                div class="workspace" {
                    (rail(locale, i18n, current_path))
                    main id="main" class="main" tabindex="-1" {
                        div class="main__inner" {
                            (content)
                        }
                    }
                }
                (mobile_footer(locale, i18n))
            }
        }
    }
}

pub(super) fn topbar(locale: Locale, i18n: &I18n) -> Markup {
    let brand_label = i18n.t(locale, "nav.home");
    let primary_label = i18n.t(locale, "nav.primary_label");
    let market = i18n.t(locale, "nav.market");
    let search_label = i18n.t(locale, "nav.search_label");
    let search_placeholder = i18n.t(locale, "nav.search_placeholder");
    let clear_search = i18n.t(locale, "nav.search_clear");
    html! {
        header class="topbar" {
            div class="topbar__inner" {
                div class="topbar__lead" {
                    a class="brand" href="/home" aria-label=(brand_label) {
                        (PreEscaped(brand::MARK))
                        (PreEscaped(brand::WORDMARK))
                    }
                    nav class="primary" aria-label=(primary_label) {
                        a class="primary__link" href="/market" { (market) }
                    }
                }
                form class="search" role="search" action="/search" method="get" data-search="" {
                    label class="visually-hidden" for="site-search" { (&search_label) }
                    button class="search__submit" type="submit" aria-label=(&search_label) {
                        (icon(IconName::Search, "search__icon"))
                    }
                    input
                        class="search__input"
                        id="site-search"
                        type="search"
                        name="q"
                        placeholder=(search_placeholder)
                        autocomplete="off"
                        spellcheck="false";
                    button class="search__clear" type="button" aria-label=(&clear_search) data-search-clear="" {
                        (icon(IconName::X, "search__clear-icon"))
                    }
                }
                // The static site ends its topbar with the account links. The Exchange chip and the Debucks
                // balance belonged to a version of the product the site no longer shows.
                div class="topbar__actions" {
                    (account_chip(locale, i18n))
                }
            }
        }
    }
}

pub(super) fn rail(locale: Locale, i18n: &I18n, current_path: Option<&str>) -> Markup {
    let label = i18n.t(locale, "rail.label");
    let toggle_label = i18n.t(locale, "rail.browse_toggle");
    html! {
        aside class="rail" aria-label=(label) {
            // The rail is a column on a desktop and a disclosure on a phone, so the document ships it open: a closed
            // <details> hides its own content, and the sidebar was rendering as an empty bordered strip.
            details class="rail__details" open="" {
                summary class="rail__toggle" {
                    span { (toggle_label) }
                    (icon(IconName::CaretRight, "rail__toggle-icon"))
                }
                div class="rail__body" {
                    nav class="rail__nav" aria-label=(label) {
                        (rail_primary(locale, i18n, current_path))
                        (rail_recent(locale, i18n))
                        (rail_yours(locale, i18n, current_path))
                        (rail_explore(locale, i18n, current_path))
                    }
                    footer class="rail__footer" {
                        (legal_nav(locale, i18n))
                        p class="rail__copyright" {
                            (i18n.t(locale, "footer.copyright"))
                        }
                    }
                }
            }
        }
    }
}

fn rail_primary(locale: Locale, i18n: &I18n, current_path: Option<&str>) -> Markup {
    html! {
        ul class="rail__list" {
            (rail_link(
                &i18n.t(locale, "rail.home"),
                "/home",
                IconName::House,
                current_path == Some("/home"),
            ))
            (rail_link(
                &i18n.t(locale, "nav.market"),
                "/market",
                IconName::ListBullets,
                current_path.is_some_and(|path| path.starts_with("/market")),
            ))
            (rail_link(
                &i18n.t(locale, "rail.games"),
                "/games",
                IconName::GameController,
                current_path.is_some_and(|path| path.starts_with("/games")),
            ))
            (rail_link(
                &i18n.t(locale, "rail.profile"),
                "/users/me",
                IconName::User,
                current_path.is_some_and(|path| path.starts_with("/users/")),
            ))
        }
    }
}

fn rail_recent(locale: Locale, i18n: &I18n) -> Markup {
    html! {
        section class="rail__section" aria-labelledby="rail-recent-heading" {
            h2 class="rail__heading rail__heading--action" id="rail-recent-heading" {
                a class="rail__heading-link" href="/recent" {
                    span { (i18n.t(locale, "rail.recent_heading")) }
                    (icon(IconName::ArrowRight, "rail__heading-icon"))
                }
            }
            div class="recent" {
                span class="recent__art" aria-hidden="true" {
                    (icon(IconName::GameController, "recent__icon"))
                }
                span class="recent__copy" {
                    span class="recent__title" { (i18n.t(locale, "rail.recent_title")) }
                    span class="recent__body" { (i18n.t(locale, "rail.recent_body")) }
                }
            }
        }
    }
}

fn rail_yours(locale: Locale, i18n: &I18n, current_path: Option<&str>) -> Markup {
    html! {
        section class="rail__section" aria-labelledby="rail-yours-heading" {
            h2 class="rail__heading" id="rail-yours-heading" {
                span { (i18n.t(locale, "rail.you_heading")) }
            }
            ul class="rail__list" {
                (rail_link(
                    &i18n.t(locale, "rail.your_character"),
                    "/character",
                    IconName::PaintBrush,
                    current_path == Some("/character"),
                ))
                (rail_link(
                    &i18n.t(locale, "rail.your_games"),
                    "/games",
                    IconName::Code,
                    current_path.is_some_and(|path| path.starts_with("/games")),
                ))
                // Friends replaced the old Connections page; the static rail lists it last under You.
                (rail_link(
                    &i18n.t(locale, "rail.friends"),
                    "/friends/",
                    IconName::UsersThree,
                    current_path == Some("/friends/"),
                ))
            }
        }
    }
}

fn rail_explore(locale: Locale, i18n: &I18n, current_path: Option<&str>) -> Markup {
    html! {
        section class="rail__section" aria-labelledby="rail-explore-heading" {
            h2 class="rail__heading" id="rail-explore-heading" {
                span { (i18n.t(locale, "rail.explore_heading")) }
            }
            ul class="rail__list" {
                (rail_link(
                    &i18n.t(locale, "home.favourites.heading"),
                    "/discover/favourites",
                    IconName::Heart,
                    current_path == Some("/discover/favourites"),
                ))
            }
        }
    }
}

fn rail_link(label: &str, href: &str, icon_name: IconName, current: bool) -> Markup {
    html! {
        li {
            a
                class="rail__link"
                href=(href)
                aria-current=(if current { "page" } else { "false" })
            {
                (icon(icon_name, "rail__link-icon"))
                span class="rail__link-label" { (label) }
            }
        }
    }
}

fn legal_nav(locale: Locale, i18n: &I18n) -> Markup {
    let label = i18n.t(locale, "rail.legal_label");
    html! {
        nav class="legal" aria-label=(label) {
            ul class="legal__list" {
                @for (key, href) in [
                    ("footer.about", "/about"),
                    ("footer.news", "/news"),
                    ("footer.help", "/help"),
                    ("footer.privacy", "/privacy"),
                    ("footer.terms", "/terms"),
                    ("footer.cookies", "/cookies"),
                ] {
                    li {
                        a href=(href) { (i18n.t(locale, key)) }
                    }
                }
            }
        }
    }
}

pub(super) fn mobile_footer(locale: Locale, i18n: &I18n) -> Markup {
    html! {
        footer class="mobile-footer" {
            div class="mobile-footer__inner" {
                (legal_nav(locale, i18n))
                p class="mobile-footer__copy" {
                    (i18n.t(locale, "footer.copyright"))
                }
            }
        }
    }
}

/// Most friends the home rail shows before the list belongs on `/friends`.
pub const HOME_FRIEND_LIMIT: usize = 14;
const PROFILE_BIO_LIMIT: usize = 300;
const PROFILE_BIO_FONTS: [(&str, &str); 8] = [
    ("roboto", "Roboto"),
    ("inter", "Inter"),
    ("plex", "IBM Plex Sans"),
    ("grotesk", "Space Grotesk"),
    ("source-serif", "Source Serif 4"),
    ("lora", "Lora"),
    ("atkinson", "Atkinson Hyperlegible"),
    ("mono", "JetBrains Mono"),
];
/// A rail is a list of what exists, never a fixed-length shape. While nothing is published the rail is one sentence,
/// so a reader is never shown a card that goes nowhere.
pub const HOME_RAIL_LIMIT: usize = 12;

fn section_heading(id: &str, href: &str, label: &str) -> Markup {
    html! {
        h2 class="section-heading" id=(id) {
            a class="section-heading__link" href=(href) {
                span { (label) }
                (icon(IconName::ArrowRight, "section-heading__icon"))
            }
        }
    }
}

/// Everything the home page renders. An empty vector is the honest answer while nothing is published.
#[derive(Clone, Debug, Default)]
pub struct HomeView {
    /// Assets the signed-in person saved; empty when nobody is signed in.
    pub favourites: Vec<MarketCard>,
    /// The signed-in person's friends, already capped.
    pub friends: Vec<FriendRow>,
    /// Whether there is a session, which decides between "no friends yet" and "sign in".
    pub signed_in: bool,
    /// Whether a request is waiting, which the friends header shows as a link.
    pub has_requests: bool,
    /// The newest published assets, which the Recent rail shows.
    pub assets: Vec<MarketCard>,
    /// The published games. This is the first thing the page shows, because a platform whose
    /// product is games should not open with its support card and its market.
    pub games: Vec<GameCardView>,
}

// The rail's identity is these values; a struct would be a second name for the four that already have names.
#[allow(clippy::too_many_arguments)]
fn asset_rail(
    slug: &str,
    heading_key: &str,
    previous_key: &str,
    next_key: &str,
    href: &str,
    empty_key: &str,
    cards: &[MarketCard],
    locale: Locale,
    i18n: &I18n,
) -> Markup {
    let heading = i18n.t(locale, heading_key);
    let heading_id = format!("{slug}-heading");
    let rail_id = format!("{slug}-rail");
    html! {
        section class="carousel" data-carousel="" aria-labelledby=(&heading_id) {
            div class="section-header" {
                (section_heading(&heading_id, href, &heading))
                @if !cards.is_empty() {
                    div class="carousel__controls" {
                        button
                            class="carousel__arrow"
                            type="button"
                            data-carousel-previous=""
                            aria-controls=(&rail_id)
                            aria-label=(i18n.t(locale, previous_key))
                            disabled="" {
                            (icon(IconName::ArrowRight, "carousel__arrow-icon carousel__arrow-icon--back"))
                        }
                        button
                            class="carousel__arrow"
                            type="button"
                            data-carousel-next=""
                            aria-controls=(&rail_id)
                            aria-label=(i18n.t(locale, next_key)) {
                            (icon(IconName::ArrowRight, "carousel__arrow-icon"))
                        }
                    }
                }
            }
            @if cards.is_empty() {
                p class="rail__empty" { (i18n.t(locale, empty_key)) }
            } @else {
                ul class="carousel__rail" id=(&rail_id) data-carousel-rail="" tabindex="0" aria-labelledby=(&heading_id) {
                    @for card in cards.iter().take(HOME_RAIL_LIMIT) {
                        li class="carousel__item" {
                            div class="market__card" {
                                (market_card_body(card, locale, i18n))
                            }
                        }
                    }
                }
            }
        }
    }
}

fn friends_section(locale: Locale, i18n: &I18n, view: &HomeView) -> Markup {
    let heading = i18n.t(locale, "home.friends.heading");
    let empty_key = if view.signed_in {
        "home.empty.friends"
    } else {
        "home.empty.friends_signed_out"
    };
    // A drag rail is only promised when there is one: an empty column that claims `data-drag` is a script looking for
    // a rail that does not exist.
    let rail = !view.friends.is_empty() || view.has_requests;
    html! {
        section class="friends" aria-labelledby="friends-heading" data-drag=[rail.then_some("y")] {
            div class="section-header" {
                (section_heading("friends-heading", "/friends", &heading))
                @if rail {
                    div class="carousel__controls friends__controls" {
                        button
                            class="carousel__arrow"
                            type="button"
                            data-drag-previous=""
                            aria-controls="friends-rail"
                            aria-label=(i18n.t(locale, "home.friends.previous")) {
                            (icon(IconName::ArrowRight, "carousel__arrow-icon carousel__arrow-icon--back"))
                        }
                        button
                            class="carousel__arrow"
                            type="button"
                            data-drag-next=""
                            aria-controls="friends-rail"
                            aria-label=(i18n.t(locale, "home.friends.next")) {
                            (icon(IconName::ArrowRight, "carousel__arrow-icon"))
                        }
                    }
                }
            }
            @if view.friends.is_empty() {
                p class="friends__empty" { (i18n.t(locale, empty_key)) }
            }
            @if rail {
                div class="friends__rail" {
                    ul
                        class="friends__list"
                        id="friends-rail"
                        data-friends-list=""
                        data-drag-rail=""
                        tabindex="0"
                        aria-label=(&heading) {
                        @for friend in view.friends.iter().take(HOME_FRIEND_LIMIT) {
                            li class="friends__item" {
                                a
                                    class="friend"
                                    href=(format!("/users/{}/{handle}", friend.user_number, handle = friend.handle))
                                    draggable="false" {
                                    span class="friend__avatar" aria-hidden="true" {
                                        (icon(IconName::User, "friend__avatar-icon"))
                                    }
                                    span class="friend__name" { (&friend.display_name) }
                                }
                            }
                        }
                        @if view.has_requests {
                            li class="friends__item" data-friends-request="" {
                                a class="friend" href="/friends/requests" draggable="false" {
                                    span class="friend__avatar" aria-hidden="true" {
                                        (icon(IconName::UsersThree, "friend__avatar-icon"))
                                    }
                                    span class="friend__name" {
                                        (i18n.t(locale, "home.friends.requests"))
                                    }
                                }
                            }
                        }
                    }
                }
            }
        }
    }
}

/// The support card above the home rails.
///
/// It is a normal section inside the Home column, so the friends carousel and the listing rails keep their own scroll
/// and their own space. The two ways to help reuse the brand marks and destinations already used by sign-in; the hearts
/// and the illustration are decoration, hidden from assistive technology and still when the reader asks for less motion.
fn support_section(locale: Locale, i18n: &I18n) -> Markup {
    let new_tab = i18n.t(locale, "home.welcome.new_tab");
    html! {
        section class="support-card" aria-labelledby="welcome-heading" {
            div class="support-card__copy" {
                span class="support-card__badge" {
                    svg class="support-card__badge-icon" viewBox="0 0 24 24" aria-hidden="true" focusable="false" {
                        path d=(HEART_MARK) {}
                    }
                    (i18n.t(locale, "home.welcome.badge"))
                }
                h2 class="support-card__title" id="welcome-heading" { (i18n.t(locale, "home.welcome.heading")) }
                p class="support-card__lede" { (i18n.t(locale, "home.welcome.body")) }
                div class="support-card__actions" {
                    div class="support-card__action" {
                        a
                            class="support-card__cta support-card__cta--discord"
                            href=(DISCORD_INVITE)
                            target="_blank"
                            rel="noopener noreferrer"
                        {
                            svg class="support-card__cta-logo" viewBox="0 0 24 24" aria-hidden="true" focusable="false" {
                                path fill="currentColor" fill-rule="evenodd" d=(DISCORD_MARK) {}
                            }
                            span class="support-card__cta-label" {
                                b { (i18n.t(locale, "home.welcome.discord")) }
                                span { (i18n.t(locale, "home.welcome.discord_body")) }
                            }
                            span class="visually-hidden" { (new_tab) }
                        }
                    }
                    div class="support-card__action support-card__action--donate" {
                        a
                            class="support-card__cta support-card__cta--paypal"
                            href=(PAYPAL_DONATE)
                            target="_blank"
                            rel="noopener noreferrer"
                        {
                            svg class="support-card__cta-logo" viewBox="0 0 24 24" aria-hidden="true" focusable="false" {
                                path fill="#ffffff" fill-opacity="0.55" d=(PAYPAL_MARK_BACK) {}
                                path fill="#ffffff" d=(PAYPAL_MARK) {}
                            }
                            span class="support-card__cta-label" {
                                b { (i18n.t(locale, "home.welcome.donate")) }
                                span { (i18n.t(locale, "home.welcome.donate_body")) }
                            }
                            span class="visually-hidden" { (new_tab) }
                        }
                        span class="support-card__hearts" aria-hidden="true" {
                            svg class="support-card__heart support-card__heart--a" viewBox="0 0 24 24" focusable="false" {
                                path d=(HEART_MARK) {}
                            }
                            svg class="support-card__heart support-card__heart--b" viewBox="0 0 24 24" focusable="false" {
                                path d=(HEART_MARK) {}
                            }
                            svg class="support-card__heart support-card__heart--c" viewBox="0 0 24 24" focusable="false" {
                                path d=(HEART_MARK) {}
                            }
                        }
                    }
                }
            }
            svg class="support-card__art" viewBox="0 0 260 220" fill="none" aria-hidden="true" focusable="false" {
                defs {
                    linearGradient id="support-heart-gradient" x1="0" y1="0" x2="1" y2="1" {
                        stop offset="0" stop-color="#ff7a93" {}
                        stop offset="1" stop-color="#e8365d" {}
                    }
                }
                g transform="rotate(-8 120 135)" {
                    g class="support-card__art-discord" {
                        g transform="translate(35 55) scale(7.0833)" {
                            path fill="#4b4e5c" fill-rule="evenodd" d=(DISCORD_MARK) {}
                        }
                    }
                }
                g stroke="#5a5e70" stroke-width="9" stroke-linecap="round" {
                    path d="M50 62l-20-14" {}
                    path d="M90 44l-7-22" {}
                }
                g transform="translate(176 22) rotate(12 28 28)" {
                    g class="support-card__art-heart" {
                        g transform="scale(2.3333)" {
                            path fill="url(#support-heart-gradient)" d=(HEART_MARK) {}
                        }
                    }
                }
            }
        }
    }
}

/// The home page's content without the document around it: the support card and the rails of what really exists.
///
/// It is public because the static tree renders this exact markup. `/home` is generated from the app instead of being
/// written beside it, so the snapshot the edge falls back to and the page the origin serves cannot describe different
/// products.
#[must_use]
fn games_section(locale: Locale, i18n: &I18n, cards: &[GameCardView]) -> Markup {
    let heading = i18n.t(locale, "home.games.heading");
    html! {
        section class="market home-games" aria-labelledby="games-heading" {
            (section_heading("games-heading", "/games", &heading))
            @if cards.is_empty() {
                p class="market__empty" { (i18n.t(locale, "home.games.empty")) }
            } @else {
                ul class="market__grid" {
                    @for card in cards {
                        li class="market__card" {
                            a class="market__link" href=(&card.href) { (&card.handle) }
                            p class="market__meta" {
                                @if let Some(owner) = &card.owner {
                                    @if let Some(href) = &owner.href {
                                        a href=(href) { (&owner.name) }
                                    } @else {
                                        (&owner.name)
                                    }
                                } @else {
                                    (i18n.t(locale, "market.owner_unknown"))
                                }
                            }
                            p class="market__meta" {
                                (i18n.format(locale, "games.documents_value", &[
                                    ("count", &card.documents.to_string()),
                                    ("bytes", &card.bytes),
                                ]))
                            }
                        }
                    }
                }
            }
        }
    }
}

/// The home page's content: games first, then the support card and the personal rails.
#[must_use]
pub fn home_body(locale: Locale, i18n: &I18n, view: &HomeView) -> Markup {
    html! {
        h1 class="visually-hidden" { (i18n.t(locale, "shell.home.heading")) }
        div class="home-sections" {
            (games_section(locale, i18n, &view.games))
            (support_section(locale, i18n))
            (asset_rail(
                "favourites",
                "home.favourites.heading",
                "home.favourites.previous",
                "home.favourites.next",
                "/discover/favourites",
                "home.empty.favourites",
                &view.favourites,
                locale,
                i18n,
            ))
            (friends_section(locale, i18n, view))
            (asset_rail(
                "recent",
                "home.recent.heading",
                "home.recent.previous",
                "home.recent.next",
                "/market?sort=recent",
                "home.empty.assets",
                &view.assets,
                locale,
                i18n,
            ))
        }
    }
}

/// Shell home.
#[must_use]
pub fn home_page(locale: Locale, i18n: &I18n, assets: &AssetUrls, view: &HomeView) -> Markup {
    layout(
        locale,
        i18n,
        assets,
        "shell.home.title",
        Some("/home"),
        home_body(locale, i18n, view),
    )
}

/// One person in the friends page.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct FriendRow {
    /// The account id, which the accept and remove forms carry.
    pub account: String,
    /// Their handle, which is also their profile path.
    pub handle: String,
    /// What to call them.
    pub display_name: String,
    /// Their number, for a profile link that survives a rename.
    pub user_number: String,
}

/// Everything the friends page renders.
#[derive(Clone, Debug)]
pub struct FriendsView {
    /// Session-bound CSRF token.
    pub csrf: String,
    /// Accepted friends.
    pub friends: Vec<FriendRow>,
    /// Requests waiting on this account.
    pub incoming: Vec<FriendRow>,
    /// What the last write did, or why it did nothing.
    pub message: Option<String>,
}

/// The friends page: the list, the waiting requests and the form that adds one.
#[must_use]
pub fn friends_page(locale: Locale, i18n: &I18n, assets: &AssetUrls, view: &FriendsView) -> Markup {
    let heading = i18n.t(locale, "friends.heading");
    let lede = i18n.t(locale, "friends.lede");
    let add_label = i18n.t(locale, "friends.add_label");
    let add_placeholder = i18n.t(locale, "friends.add_placeholder");
    let add_submit = i18n.t(locale, "friends.add_submit");
    let list_heading = i18n.t(locale, "friends.list_heading");
    let requests_heading = i18n.t(locale, "friends.requests_heading");
    let remove_label = i18n.t(locale, "friends.remove");
    let accept_label = i18n.t(locale, "friends.accept");
    let content = html! {
        header class="page-head" {
            div {
                h1 class="page-title" { (&heading) }
                p class="page-lede" { (&lede) }
            }
        }
        @if let Some(message) = &view.message {
            p class="form-message" role="status" { (message) }
        }
        form class="friends__add" method="post" action="/friends/request" {
            input type="hidden" name="csrf_token" value=(&view.csrf);
            label for="friend-handle" { (&add_label) }
            input
                id="friend-handle"
                type="text"
                name="handle"
                placeholder=(&add_placeholder)
                autocomplete="off"
                required="";
            button class="button" type="submit" { (&add_submit) }
        }
        section class="friends" aria-labelledby="friends-heading" {
            h2 class="section-heading" id="friends-heading" { (&list_heading) }
            @if view.friends.is_empty() {
                p class="friends__empty" { (i18n.t(locale, "friends.empty")) }
            } @else {
                ul class="friends__list" {
                    @for friend in &view.friends {
                        li class="friends__item" {
                            a
                                class="friend"
                                href=(format!("/users/{}/{}", friend.user_number, friend.handle)) {
                                span class="friend__avatar" aria-hidden="true" {}
                                span class="friend__name" { (&friend.display_name) }
                            }
                            form method="post" action="/friends/remove" {
                                input type="hidden" name="csrf_token" value=(&view.csrf);
                                input type="hidden" name="account" value=(&friend.account);
                                button class="button friend__action" type="submit" { (&remove_label) }
                            }
                        }
                    }
                }
            }
        }
        section class="friends" aria-labelledby="requests-heading" {
            h2 class="section-heading" id="requests-heading" { (&requests_heading) }
            @if view.incoming.is_empty() {
                p class="friends__empty" { (i18n.t(locale, "friends.requests_empty")) }
            } @else {
                ul class="friends__list" {
                    @for request in &view.incoming {
                        li class="friends__item" {
                            a
                                class="friend"
                                href=(format!("/users/{}/{}", request.user_number, request.handle)) {
                                span class="friend__avatar" aria-hidden="true" {}
                                span class="friend__name" { (&request.display_name) }
                            }
                            form method="post" action="/friends/accept" {
                                input type="hidden" name="csrf_token" value=(&view.csrf);
                                input type="hidden" name="account" value=(&request.account);
                                button class="button friend__action" type="submit" { (&accept_label) }
                            }
                            form method="post" action="/friends/remove" {
                                input type="hidden" name="csrf_token" value=(&view.csrf);
                                input type="hidden" name="account" value=(&request.account);
                                button class="button friend__action" type="submit" { (&remove_label) }
                            }
                        }
                    }
                }
            }
        }
    };
    layout(
        locale,
        i18n,
        assets,
        "friends.title",
        Some("/friends"),
        content,
    )
}

/// One body a look can wear, as the form offers it.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct CharacterBody {
    /// The `uuid@version` value the record stores.
    pub value: String,
    /// What the person sees.
    pub label: String,
}

/// Everything the character editor renders.
#[derive(Clone, Debug)]
pub struct CharacterView {
    /// Session-bound CSRF token. Absent when nobody is signed in, and then the page offers sign-in instead of a form.
    pub csrf: Option<String>,
    /// The body the record wears, as `uuid@version`.
    pub body: String,
    /// Every body the form offers; the worn one is always among them.
    pub bodies: Vec<CharacterBody>,
    /// Each declared fit channel and its current per-mille value.
    pub fit: Vec<(String, u32)>,
    /// Each tint channel and its current `#rrggbb`, empty when it has none.
    pub tint: Vec<(String, String)>,
    /// Each wear channel that ships an item, with the options and the one worn now.
    pub wardrobe: Vec<CharacterSlot>,
    /// The account's named looks, by name.
    pub presets: Vec<CharacterPreset>,
    /// The earlier looks, newest first, that the page offers to restore.
    pub revisions: Vec<CharacterRevision>,
    /// The revision this form was rendered from; the save carries it back.
    pub revision: u32,
    /// A refusal or a conflict, shown above the form that produced it.
    pub message: Option<String>,
    /// Set after a successful save and redirect.
    pub saved: bool,
}

/// One named look on the editor page.
#[derive(Clone, Debug)]
pub struct CharacterPreset {
    /// Stable identity, so wearing or deleting it does not need the name.
    pub id: String,
    /// The name inside the account's ten.
    pub name: String,
}

/// One earlier look the editor offers to restore.
#[derive(Clone, Debug)]
pub struct CharacterRevision {
    /// The revision to restore, which the restore saves as a new revision.
    pub revision: u32,
}

/// One wardrobe row: a wear channel, the items that fill it, and the pin worn now.
#[derive(Clone, Debug)]
pub struct CharacterSlot {
    /// The channel name as the record spells it.
    pub channel: String,
    /// Every shipped item for this channel.
    pub options: Vec<CharacterBody>,
    /// The pin worn now, empty when the channel is empty.
    pub worn: String,
    /// The worn piece's adjustment as `tx,ty,tz,rx,ry,rz,scale`; empty when it sits as made.
    pub adjust: String,
    /// Which side of a pair the piece is on: `both`, `l` or `r`.
    pub side: String,
}

/// The named looks: wear one, delete one, or name what is on the body now.
///
/// Each action is its own form with its own token, because a form inside a form is invalid HTML and the editor's save
/// form must stay one form.
fn preset_panel(csrf: &str, view: &CharacterView, locale: Locale, i18n: &I18n) -> Markup {
    html! {
        section class="character__presets" aria-labelledby="character-presets-heading" {
            h2 class="section-heading" id="character-presets-heading" {
                (i18n.t(locale, "character.presets.heading"))
            }
            @if view.presets.is_empty() {
                p class="rail__empty" { (i18n.t(locale, "character.presets.empty")) }
            } @else {
                ul class="character__presets-list" {
                    @for preset in &view.presets {
                        li {
                            form method="post" action=(format!("/character/presets/{}/apply", preset.id)) {
                                (csrf_field(csrf))
                                input type="hidden" name="expected_revision" value=(view.revision);
                                button type="submit" class="button" { (preset.name) }
                            }
                            form method="post" action=(format!("/character/presets/{}/delete", preset.id)) {
                                (csrf_field(csrf))
                                button type="submit" class="button button--danger" {
                                    (i18n.t(locale, "character.presets.delete"))
                                }
                            }
                        }
                    }
                }
            }
            form method="post" action="/character/presets" class="character__preset-form" {
                (csrf_field(csrf))
                label for="preset-name" { (i18n.t(locale, "character.presets.name")) }
                input id="preset-name" name="name" type="text" maxlength="32" required autocomplete="off";
                button type="submit" class="button" { (i18n.t(locale, "character.presets.save")) }
            }
        }
    }
}

/// The earlier looks, each one a form that restores it. The newest first, and the active revision is not among them,
/// because restoring what is already worn would only add a revision of the same bytes.
fn revision_panel(csrf: &str, view: &CharacterView, locale: Locale, i18n: &I18n) -> Markup {
    html! {
        section class="character__presets character__history" aria-labelledby="character-history-heading" {
            h2 class="section-heading" id="character-history-heading" {
                (i18n.t(locale, "character.revisions.heading"))
            }
            @if view.revisions.is_empty() {
                p class="rail__empty" { (i18n.t(locale, "character.revisions.empty")) }
            } @else {
                ul class="character__presets-list" {
                    @for entry in &view.revisions {
                        li {
                            form method="post" action=(format!("/character/revisions/{}/restore", entry.revision)) {
                                (csrf_field(csrf))
                                input type="hidden" name="expected_revision" value=(view.revision);
                                button type="submit" class="button" {
                                    (i18n.format(
                                        locale,
                                        "character.revisions.restore",
                                        &[("revision", &entry.revision.to_string())],
                                    ))
                                }
                            }
                        }
                    }
                }
            }
        }
    }
}

/// The worn pieces' preview URLs for one body, space separated: what the island draws over the body.
///
/// A pin with no preview bundle is left out rather than guessed at, so a deployment that lacks the previews draws the
/// body alone instead of failing the whole island.
fn garment_urls(view: &CharacterView, assets: &AssetUrls, side: &str) -> String {
    let mut urls: Vec<&str> = Vec::new();
    for slot in &view.wardrobe {
        if slot.worn.is_empty() {
            continue;
        }
        let Some(garment) = crate::cli::first_party_garments()
            .iter()
            .find(|garment| format!("{}@1", garment.id) == slot.worn)
        else {
            continue;
        };
        if let Some(url) = assets
            .wardrobe_previews
            .get(&format!("{}_{side}", garment.slug))
        {
            urls.push(url.as_str());
        }
    }
    urls.join(" ")
}

/// Everything the viewer island needs to draw one look, on whichever page shows it.
#[derive(Clone, Debug)]
pub struct AvatarStage {
    /// The body `uuid@version` the look wears.
    pub body: String,
    /// Every body the island can switch between.
    pub bodies: Vec<CharacterBody>,
    /// The worn garment previews for body A, space separated.
    pub garments_a: String,
    /// The worn garment previews for body B, space separated.
    pub garments_b: String,
    /// One adjustment per drawn garment, `-` when it sits as made, space separated and in the same order.
    pub adjusts: String,
}

/// The stage one saved look asks for. Bodies come from the same first-party list the editor offers.
#[must_use]
pub fn avatar_stage_for(look: &crate::data::avatar::Look, assets: &AssetUrls) -> AvatarStage {
    AvatarStage {
        body: format!("{}@{}", look.body.asset, look.body.version),
        bodies: crate::cli::first_party_bodies()
            .iter()
            .map(|(id, title)| CharacterBody {
                value: format!("{id}@1"),
                label: title.to_string(),
            })
            .collect(),
        garments_a: look_garment_urls(look, assets, "a"),
        garments_b: look_garment_urls(look, assets, "b"),
        adjusts: look_garment_adjusts(look),
    }
}

/// One adjustment per garment the island draws, in the order the URLs are given: `-` means the piece sits as made.
fn look_garment_adjusts(look: &crate::data::avatar::Look) -> String {
    let mut out: Vec<String> = Vec::new();
    for piece in look.slots.values().flatten() {
        if !crate::cli::first_party_garments()
            .iter()
            .any(|garment| garment.id == piece.pin.asset)
        {
            continue;
        }
        out.push(piece.adjust.as_ref().map_or_else(
            || "-".to_owned(),
            |adjust| {
                format!(
                    "{},{},{},{},{},{},{}",
                    adjust.t_mm[0],
                    adjust.t_mm[1],
                    adjust.t_mm[2],
                    adjust.r_mdeg[0],
                    adjust.r_mdeg[1],
                    adjust.r_mdeg[2],
                    adjust.s_permille
                )
            },
        ));
    }
    out.join(" ")
}

/// One adjustment per garment the editor's rows name, in the order their previews are given.
fn garment_adjusts(view: &CharacterView) -> String {
    view.wardrobe
        .iter()
        .map(|slot| {
            if slot.worn.is_empty() || slot.adjust.is_empty() {
                "-".to_owned()
            } else {
                slot.adjust.clone()
            }
        })
        .collect::<Vec<String>>()
        .join(" ")
}

/// The preview URLs for the pieces one saved look wears, space separated: what the island draws over the body.
fn look_garment_urls(look: &crate::data::avatar::Look, assets: &AssetUrls, side: &str) -> String {
    let mut urls: Vec<&str> = Vec::new();
    for piece in look.slots.values().flatten() {
        let Some(garment) = crate::cli::first_party_garments()
            .iter()
            .find(|garment| garment.id == piece.pin.asset)
        else {
            continue;
        };
        if let Some(url) = assets
            .wardrobe_previews
            .get(&format!("{}_{side}", garment.slug))
        {
            urls.push(url.as_str());
        }
    }
    urls.join(" ")
}

/// The island itself, or nothing when an asset it needs is missing: a page without the preview is still a page.
fn avatar_stage(locale: Locale, i18n: &I18n, assets: &AssetUrls, stage: &AvatarStage) -> Markup {
    let (Some(script), Some(model_a), Some(model_b)) = (
        assets.avatar_js.as_deref(),
        assets.body_a_glb.as_deref(),
        assets.body_b_glb.as_deref(),
    ) else {
        return Markup::default();
    };
    let Some(body_a) = stage.bodies.first() else {
        return Markup::default();
    };
    let body_b = stage.bodies.get(1).unwrap_or(body_a);
    html! {
        section class="character__viewer" aria-labelledby="character-preview-heading" {
            h2 class="section-heading" id="character-preview-heading" {
                (i18n.t(locale, "character.preview.heading"))
            }
            canvas
                id="character-preview"
                class="character__viewer-canvas"
                width="480"
                height="640"
                tabindex="0"
                aria-label=(i18n.t(locale, "character.preview.label"))
                data-body=(&stage.body)
                data-body-a=(&body_a.value)
                data-body-b=(&body_b.value)
                data-model-a=(model_a)
                data-model-b=(model_b)
                data-garments-a=(&stage.garments_a)
                data-garments-b=(&stage.garments_b)
                data-adjusts=(&stage.adjusts)
                data-loading=(i18n.t(locale, "character.preview.loading"))
                data-unavailable=(i18n.t(locale, "character.preview.unavailable"))
            {
                (i18n.t(locale, "character.preview.unavailable"))
            }
            p id="character-preview-status" class="character__viewer-status" role="status" aria-live="polite" {}
            // Hidden until the island has drawn once: a poster button that cannot make a poster is a broken promise.
            button type="button" class="button character__poster" data-poster hidden {
                (i18n.t(locale, "character.poster.save"))
            }
            script type="module" src=(script) {}
        }
    }
}

/// The nine proportion channels, each an integer the server bounds at 900 to 1100 per-mille.
fn fit_fieldset(locale: Locale, i18n: &I18n, fit: &[(String, u32)]) -> Markup {
    html! {
        fieldset class="character__fit" {
            legend { (i18n.t(locale, "character.editor.fit")) }
            @for (channel, value) in fit {
                label for=(format!("fit-{channel}")) {
                    (i18n.format(locale, "character.fit.label", &[("channel", channel.as_str())]))
                }
                input
                    id=(format!("fit-{channel}"))
                    name=(format!("fit.{channel}"))
                    type="number"
                    min="900"
                    max="1100"
                    step="1"
                    value=(value);
            }
        }
    }
}

/// The wardrobe rows: one labelled select per channel that ships an item, empty when nothing ships.
fn wardrobe_fieldset(locale: Locale, i18n: &I18n, slots: &[CharacterSlot]) -> Markup {
    html! {
        @if !slots.is_empty() {
            fieldset class="character__wardrobe" {
                legend { (i18n.t(locale, "character.editor.wardrobe")) }
                @for slot in slots {
                    // One channel is one instrument row: the piece names itself, and a worn piece carries its two
                    // numbers underneath. An empty channel shows only the select, because a control with nothing to
                    // change is noise (docs/design/product-surface.md).
                    div class="character__piece" {
                        label class="character__piece-name" for=(format!("slot-{}", slot.channel)) {
                            (i18n.t(locale, &format!("character.slot.{}", slot.channel)))
                        }
                        select id=(format!("slot-{}", slot.channel)) name=(format!("slot.{}", slot.channel)) {
                            option value="" selected[slot.worn.is_empty()] { (i18n.t(locale, "character.slot.none")) }
                            @for option in &slot.options {
                                option value=(&option.value) selected[option.value == slot.worn] { (&option.label) }
                            }
                        }
                        @if !slot.worn.is_empty() {
                            div class="character__piece-controls" {
                                div class="character__piece-field" {
                                    label class="character__adjust" for=(format!("adjust-{}", slot.channel)) {
                                        (i18n.t(locale, "character.adjust.label"))
                                    }
                                    input
                                        id=(format!("adjust-{}", slot.channel))
                                        class="character__adjust"
                                        name=(format!("adjust.{}", slot.channel))
                                        type="text"
                                        maxlength="64"
                                        placeholder=(i18n.t(locale, "character.adjust.hint"))
                                        value=(&slot.adjust);
                                }
                                // Moving a piece across the body mirrors its placement; the server does that, so
                                // this is a plain choice of three, which is a segmented group and not a menu.
                                div class="character__piece-field" {
                                    span
                                        class="character__piece-label"
                                        id=(format!("side-label-{}", slot.channel))
                                    {
                                        (i18n.t(locale, "character.side.label"))
                                    }
                                    div
                                        class="segmented"
                                        role="radiogroup"
                                        aria-labelledby=(format!("side-label-{}", slot.channel))
                                    {
                                        @for (value, key) in [
                                            ("both", "character.side.both"),
                                            ("l", "character.side.left"),
                                            ("r", "character.side.right"),
                                        ] {
                                            label class="segmented__option" {
                                                input
                                                    type="radio"
                                                    name=(format!("side.{}", slot.channel))
                                                    value=(value)
                                                    checked[slot.side == value];
                                                span { (i18n.t(locale, key)) }
                                            }
                                        }
                                    }
                                }
                            }
                        }
                    }
                }
            }
        }
    }
}

/// The character editor: a form the server validates and the browser submits without JavaScript.
#[must_use]
pub fn character_editor_page(
    locale: Locale,
    i18n: &I18n,
    assets: &AssetUrls,
    view: &CharacterView,
) -> Markup {
    let stage = AvatarStage {
        body: view.body.clone(),
        bodies: view.bodies.clone(),
        garments_a: garment_urls(view, assets, "a"),
        garments_b: garment_urls(view, assets, "b"),
        adjusts: garment_adjusts(view),
    };
    let content = html! {
        header class="page-head" {
            div { h1 class="page-title" { (i18n.t(locale, "shell.character.heading")) } }
        }
        p class="lede" { (i18n.t(locale, "character.editor.lede")) }
        @if let Some(text) = &view.message {
            p class="settings-message" role="alert" { (text) }
        }
        @if view.saved {
            p class="settings-message" role="status" { (i18n.t(locale, "character.editor.saved")) }
        }
        @if let Some(csrf) = view.csrf.as_deref() {
            // The studio: the stage on one side, the record's controls on the other, collapsing to one column. The
            // stage is the only image on the page; everything beside it is a field the server reads.
            div class="character__studio" {
            (avatar_stage(locale, i18n, assets, &stage))
            form method="post" action="/character" class="settings-form character__form" {
                (csrf_field(csrf))
                input type="hidden" name="expected_revision" value=(view.revision);
                label for="character-body" { (i18n.t(locale, "character.editor.body")) }
                select id="character-body" name="body" {
                    @for body in &view.bodies {
                        option value=(&body.value) selected[body.value == view.body] { (&body.label) }
                    }
                }
                (fit_fieldset(locale, i18n, &view.fit))
                fieldset class="character__tint" {
                    legend { (i18n.t(locale, "character.editor.tint")) }
                    @for (channel, colour) in &view.tint {
                        label for=(format!("tint-{channel}")) {
                            (i18n.format(locale, "character.tint.label", &[("channel", channel.as_str())]))
                        }
                        input
                            id=(format!("tint-{channel}"))
                            name=(format!("tint.{channel}"))
                            type="text"
                            maxlength="7"
                            pattern="#[0-9a-f]{6}"
                            value=(colour);
                    }
                }
                (wardrobe_fieldset(locale, i18n, &view.wardrobe))
                // The dock is where a save lives: the record's revision on the left, the one action on the right.
                div class="character__dock" {
                    p class="character__dock-note" {
                        (i18n.format(
                            locale,
                            "character.editor.revision",
                            &[("revision", &view.revision.to_string())],
                        ))
                    }
                    button type="submit" class="button button--primary" {
                        (i18n.t(locale, "character.editor.save"))
                    }
                }
            }
            }
            (preset_panel(csrf, view, locale, i18n))
            (revision_panel(csrf, view, locale, i18n))
        } @else {
            p { a href="/login" { (i18n.t(locale, "character.editor.signed_out")) } }
        }
    };
    layout(
        locale,
        i18n,
        assets,
        "shell.character.title",
        Some("/character"),
        content,
    )
}

/// The selected profile tab.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ProfileTab {
    /// The default profile overview.
    About,
    /// The profile's design tab.
    Design,
}

impl ProfileTab {
    /// Parse the optional `tab` query value, defaulting to About.
    #[must_use]
    pub fn from_query(value: Option<&str>) -> Self {
        if value == Some("design") {
            Self::Design
        } else {
            Self::About
        }
    }
}

/// The viewer's standing with a profile's owner. One value rather than four independent flags, because the four
/// cases are exclusive and a page that took them separately could be told it is both a stranger and a friend.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum ProfileRelationship {
    /// The viewer owns this profile.
    SelfProfile,
    /// Nobody is signed in.
    #[default]
    SignedOut,
    /// The viewer and the owner are friends.
    Friend,
    /// The viewer's request is waiting.
    RequestPending,
    /// Signed in, not friends, no request waiting.
    Stranger,
}

/// What the viewer may do on a profile. Every form carries the session's CSRF token, so a page rendered without a
/// session offers a way in rather than a button that cannot work.
#[derive(Clone, Debug, Default)]
pub struct ProfileActions {
    /// How the viewer stands with the owner.
    pub relationship: ProfileRelationship,
    /// The viewer follows the owner.
    pub is_following: bool,
    /// The token the friend and follow forms carry.
    pub csrf: Option<String>,
}

/// One published asset on a profile's design tab.
#[derive(Clone, Debug)]
pub struct ProfileAsset {
    /// The public name.
    pub title: String,
    /// The asset's market page.
    pub href: String,
    /// The kind registry entry.
    pub kind: String,
    /// The current version pointer.
    pub version: u32,
    /// Price in Debucks, when it is for sale.
    pub price: Option<i64>,
}

/// What a profile's design tab lists.
#[derive(Clone, Debug, Default)]
pub struct ProfileDesign {
    /// The owner's published assets, in slug order.
    pub assets: Vec<ProfileAsset>,
    /// The owner's visible games, in handle order.
    pub games: Vec<ProfileGame>,
}

/// One of the owner's games, as their profile lists it.
#[derive(Clone, Debug)]
pub struct ProfileGame {
    /// The public name.
    pub handle: String,
    /// The page's address.
    pub href: String,
    /// First publish, `YYYY-MM-DD`, when it has one.
    pub published: Option<String>,
    /// Live stored documents.
    pub documents: i64,
}

fn profile_actions(
    locale: Locale,
    i18n: &I18n,
    number: i64,
    handle: &str,
    actions: &ProfileActions,
) -> Markup {
    let edit = i18n.t(locale, "profile.edit");
    let confirm = i18n.t(locale, "profile.confirm");
    if actions.relationship == ProfileRelationship::SelfProfile {
        return html! {
            div class="profile__actions" {
                button
                    class="profile__primary-action"
                    type="button"
                    data-profile-edit
                    data-edit-label=(edit)
                    data-confirm-label=(confirm)
                    aria-controls="profile-bio-editor" {
                    (edit)
                }
            }
        };
    }
    let Some(csrf) = actions.csrf.as_deref() else {
        return html! {
            div class="profile__actions" {
                a class="profile__primary-action" href="/login" {
                    (i18n.t(locale, "profile.sign_in_action"))
                }
            }
        };
    };
    let (friend_label, friend_is_badge) = match actions.relationship {
        ProfileRelationship::Friend => (i18n.t(locale, "profile.friends_already"), true),
        ProfileRelationship::RequestPending => (i18n.t(locale, "profile.request_pending"), true),
        _ => (i18n.t(locale, "profile.friend"), false),
    };
    let follow_label = if actions.is_following {
        i18n.t(locale, "profile.unfollow")
    } else {
        i18n.t(locale, "profile.follow")
    };
    let follow_action = if actions.is_following {
        "/users/unfollow"
    } else {
        "/users/follow"
    };
    html! {
        div class="profile__actions" {
            @if friend_is_badge {
                span class="profile__badge" { (friend_label) }
            } @else {
                form method="post" action="/friends/request" {
                    input type="hidden" name="csrf_token" value=(csrf);
                    input type="hidden" name="handle" value=(handle);
                    button class="profile__primary-action" type="submit" { (friend_label) }
                }
            }
            form method="post" action=(follow_action) {
                input type="hidden" name="csrf_token" value=(csrf);
                input type="hidden" name="number" value=(number);
                button class="profile__secondary-action" type="submit" { (follow_label) }
            }
        }
    }
}

/// Whether the owner is in a game or the editor right now, read from the presence ledger rather than guessed.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum ProfilePresence {
    /// No live presence row.
    #[default]
    Offline,
    /// At least one live row from a play session.
    Playing,
    /// At least one live row from an editor session.
    Editing,
}

impl ProfilePresence {
    const fn key(self) -> &'static str {
        match self {
            Self::Offline => "profile.presence.offline",
            Self::Playing => "profile.presence.playing",
            Self::Editing => "profile.presence.editing",
        }
    }
}

/// The numbers a profile can honestly show. `mutual` is `None` on your own profile and for a signed-out visitor.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct ProfileStats {
    /// Accepted friends of the profile's owner.
    pub friends: i64,
    /// Friends the viewer and the owner share.
    pub mutual: Option<i64>,
    /// Accounts that follow the owner.
    pub followers: i64,
    /// Accounts the owner follows.
    pub following: i64,
    /// What the owner is doing right now, when the presence ledger knows.
    pub presence: ProfilePresence,
}

fn profile_stats(locale: Locale, i18n: &I18n, stats: &ProfileStats) -> Markup {
    let friends = i18n.format(
        locale,
        "profile.friends",
        &[("count", &stats.friends.to_string())],
    );
    let followers = i18n.format(
        locale,
        "profile.followers",
        &[("count", &stats.followers.to_string())],
    );
    let following = i18n.format(
        locale,
        "profile.following",
        &[("count", &stats.following.to_string())],
    );
    html! {
        ul class="profile__stats" {
            @if let Some(mutual) = stats.mutual {
                li {
                    button
                        class="profile__stat"
                        type="button"
                        data-profile-stat="mutual-friends" {
                        (i18n.format(
                            locale,
                            "profile.mutual_friends",
                            &[("count", &mutual.to_string())],
                        ))
                    }
                }
            }
            li {
                button
                    class="profile__stat"
                    type="button"
                    data-profile-stat="friends" {
                    (friends)
                }
            }
            li {
                button
                    class="profile__stat"
                    type="button"
                    data-profile-stat="followers" {
                    (followers)
                }
            }
            li {
                button
                    class="profile__stat"
                    type="button"
                    data-profile-stat="following" {
                    (following)
                }
            }
        }
    }
}

fn profile_tabs(tabs_label: &str, about: &str, design: &str, tab: ProfileTab) -> Markup {
    let about_active = tab == ProfileTab::About;
    let design_active = tab == ProfileTab::Design;
    let about_class = if about_active {
        "profile__tab profile__tab--active"
    } else {
        "profile__tab"
    };
    let design_class = if design_active {
        "profile__tab profile__tab--active"
    } else {
        "profile__tab"
    };
    html! {
        nav class="profile__tabs" aria-label=(tabs_label) {
            a
                class=(about_class)
                href="?tab=about"
                aria-current=(if about_active { "page" } else { "false" }) {
                (about)
            }
            a
                class=(design_class)
                href="?tab=design"
                aria-current=(if design_active { "page" } else { "false" }) {
                (design)
            }
        }
    }
}

fn profile_bio_font_picker(locale: Locale, i18n: &I18n) -> Markup {
    html! {
        details class="profile__bio-font" data-bio-font-picker {
            summary class="profile__bio-font-toggle" {
                span class="visually-hidden" {
                    (i18n.t(locale, "profile.bio_font"))
                }
                span
                    class="profile__bio-font-value"
                    data-bio-font-label
                    data-bio-font="roboto" {
                    "Roboto"
                }
                (icon(IconName::CaretDown, "profile__bio-font-caret"))
            }
            div class="profile__bio-font-menu" {
                @for (key, name) in PROFILE_BIO_FONTS {
                    button
                        class="profile__bio-font-option"
                        type="button"
                        data-bio-font-key=(key)
                        aria-pressed=(if key == "roboto" { "true" } else { "false" }) {
                        span class=(format!("profile__bio-font-name profile__bio-font-name--{key}")) {
                            (name)
                        }
                    }
                }
            }
        }
    }
}

fn profile_bio_controls(locale: Locale, i18n: &I18n) -> Markup {
    let bio_limit = PROFILE_BIO_LIMIT.to_string();
    let bio_count = i18n.format(
        locale,
        "profile.bio_count",
        &[("count", "0"), ("max", &bio_limit)],
    );
    html! {
        div
            class="profile__bio-group"
            role="group"
            aria-label=(i18n.t(locale, "profile.bio_text_style")) {
            @for (command, label, icon_name) in [
                ("bold", "profile.bold", IconName::TextB),
                ("italic", "profile.italic", IconName::TextItalic),
                ("underline", "profile.underline", IconName::TextUnderline),
                ("strikeThrough", "profile.strikethrough", IconName::TextStrikethrough),
            ] {
                button
                    class="profile__bio-format"
                    type="button"
                    data-bio-command=(command)
                    aria-label=(i18n.t(locale, label))
                    aria-pressed="false" {
                    (icon(icon_name, "profile__bio-format-icon"))
                }
            }
        }
        div
            class="profile__bio-group"
            role="group"
            aria-label=(i18n.t(locale, "profile.bio_lists")) {
            @for (command, label, icon_name) in [
                ("insertUnorderedList", "profile.bulleted_list", IconName::ListBullets),
                ("insertOrderedList", "profile.numbered_list", IconName::ListNumbers),
            ] {
                button
                    class="profile__bio-format"
                    type="button"
                    data-bio-command=(command)
                    aria-label=(i18n.t(locale, label))
                    aria-pressed="false" {
                    (icon(icon_name, "profile__bio-format-icon"))
                }
            }
        }
        div
            class="profile__bio-group"
            role="group"
            aria-label=(i18n.t(locale, "profile.bio_alignment")) {
            @for (value, label, icon_name) in [
                ("left", "profile.align_left", IconName::TextAlignLeft),
                ("center", "profile.align_center", IconName::TextAlignCenter),
                ("right", "profile.align_right", IconName::TextAlignRight),
            ] {
                button
                    class="profile__bio-format"
                    type="button"
                    data-bio-align=(value)
                    aria-label=(i18n.t(locale, label))
                    aria-pressed=(if value == "left" { "true" } else { "false" }) {
                    (icon(icon_name, "profile__bio-format-icon"))
                }
            }
        }
        span
            class="profile__bio-count"
            data-bio-count
            data-bio-count-template=(i18n.t(locale, "profile.bio_count")) {
            (bio_count)
        }
    }
}

fn profile_bio(locale: Locale, i18n: &I18n) -> Markup {
    let bio = i18n.t(locale, "profile.bio");
    html! {
        div class="profile__bio-editor" data-profile-bio {
            div class="profile__bio-toolbar" data-bio-toolbar hidden {
                (profile_bio_font_picker(locale, i18n))
                (profile_bio_controls(locale, i18n))
            }
            section class="profile__bio" aria-label=(bio) {
                div
                    class="profile__bio-text"
                    id="profile-bio-editor"
                    data-bio-text
                    data-bio-limit=(PROFILE_BIO_LIMIT)
                    data-bio-empty=(i18n.t(locale, "profile.bio_empty"))
                    data-bio-font="roboto"
                    data-bio-align="left"
                    data-placeholder=(i18n.t(locale, "profile.bio_empty"))
                    contenteditable="false"
                    role="textbox"
                    aria-multiline="true"
                    aria-label=(bio)
                    spellcheck="true" {}
            }
        }
    }
}

fn profile_prompt_actions(locale: Locale, i18n: &I18n, prompt_id: &str) -> Markup {
    html! {
        div class="profile__prompt-actions" {
            button
                class="profile__prompt-button profile__prompt-button--ghost"
                type="button"
                popovertarget=(prompt_id)
                popovertargetaction="hide" {
                (i18n.t(locale, "profile.cancel"))
            }
            button
                class="profile__prompt-button"
                type="button"
                popovertarget=(prompt_id)
                popovertargetaction="hide" {
                (i18n.t(locale, "profile.confirm"))
            }
        }
    }
}

fn profile_field_prompt(locale: Locale, i18n: &I18n, field: &str, value: &str) -> Markup {
    let slug = field.replace('_', "-");
    let prompt_id = format!("profile-{slug}-prompt");
    let title_id = format!("profile-{slug}-prompt-title");
    let input_id = format!("profile-{slug}-input");
    let title_key = format!("profile.change_{field}");
    let hint_key = format!("profile.{field}_hint");
    html! {
        div
            class="profile__prompt"
            id=(&prompt_id)
            popover=""
            role="dialog"
            aria-labelledby=(&title_id) {
            h2 class="profile__prompt-title" id=(&title_id) {
                (i18n.t(locale, &title_key))
            }
            p class="profile__prompt-hint" {
                (i18n.t(locale, &hint_key))
            }
            input
                class="profile__prompt-input"
                id=(&input_id)
                aria-labelledby=(&title_id)
                type="text"
                value=(value)
                autocomplete="off"
                spellcheck="false";
            (profile_prompt_actions(locale, i18n, &prompt_id))
        }
    }
}

/// A user profile rendered from the account row; the self profile swaps the friend
/// actions for an edit button.
/// The design tab: the owner's games, then their assets, or the sentence explaining that there are none.
fn profile_design_panel(
    locale: Locale,
    i18n: &I18n,
    tab: ProfileTab,
    design: &ProfileDesign,
) -> Markup {
    if tab != ProfileTab::Design {
        return html! { div class="profile__panel" {} };
    }
    html! {
        div class="profile__panel" {
            @if !design.games.is_empty() {
                section aria-labelledby="profile-games-heading" {
                    h2 class="section-heading" id="profile-games-heading" {
                        (i18n.t(locale, "profile.games"))
                    }
                    ul class="market__grid" {
                        @for game in &design.games {
                            li class="market__card" {
                                a class="market__link" href=(&game.href) {
                                    (&game.handle)
                                }
                                p class="market__meta" {
                                    @if let Some(day) = &game.published {
                                        (i18n.format(locale, "games.published_on", &[("day", day)]))
                                    } @else {
                                        (i18n.t(locale, "games.unpublished"))
                                    }
                                }
                                p class="market__meta" {
                                    (i18n.format(locale, "profile.game_documents", &[("count", &game.documents.to_string())]))
                                }
                            }
                        }
                    }
                }
            }
            @if design.assets.is_empty() && design.games.is_empty() {
                p class="market__empty" { (i18n.t(locale, "profile.design_empty")) }
            } @else if !design.assets.is_empty() {
                ul class="market__grid" {
                    @for asset in &design.assets {
                        li class="market__card" {
                            a class="market__link" href=(&asset.href) {
                                span class="market__title" { (&asset.title) }
                                span class="market__kind" { (&asset.kind) }
                            }
                            p class="market__meta" {
                                span {
                                    (i18n.format(locale, "market.version", &[("version", &asset.version.to_string())]))
                                }
                                @if let Some(price) = asset.price {
                                    span {
                                        (i18n.format(locale, "market.price", &[("price", &price.to_string())]))
                                    }
                                }
                            }
                        }
                    }
                }
            }
        }
    }
}

/// A user profile rendered from the account row; the self profile swaps the friend actions for an edit button.
// The page is identified by these values; a struct would be a second name for the five that already have names.
#[allow(clippy::too_many_arguments)]
#[must_use]
pub fn profile_page(
    locale: Locale,
    i18n: &I18n,
    assets: &AssetUrls,
    id: i64,
    display_name: &str,
    handle: &str,
    is_self: bool,
    stats: &ProfileStats,
    actions: &ProfileActions,
    design: &ProfileDesign,
    stage: Option<&AvatarStage>,
    tab: ProfileTab,
) -> Markup {
    let current_path = format!("/users/{id}/{handle}");
    let content = html! {
        section class="profile" aria-labelledby="profile-name" {
            div class="profile__header" {
                div class="profile__banner" aria-hidden="true" {}
                div class="profile__details" {
                    div class="profile__identity" {
                        div class="profile__avatar" aria-hidden="true" {}
                        div class="profile__name-row" {
                            div class="profile__field" {
                                h1 class="profile__name" id="profile-name" { (display_name) }
                                @if is_self {
                                    button
                                        class="profile__edit"
                                        type="button"
                                        popovertarget="profile-display-name-prompt"
                                        aria-label=(i18n.t(locale, "profile.edit_display_name")) {
                                        (icon(IconName::PencilSimple, "profile__edit-icon"))
                                    }
                                }
                            }
                        }
                        div class="profile__handle-row" {
                            div class="profile__field" {
                                p class="profile__handle" { "@" (handle) }
                                @if is_self {
                                    button
                                        class="profile__edit"
                                        type="button"
                                        popovertarget="profile-username-prompt"
                                        aria-label=(i18n.t(locale, "profile.edit_username")) {
                                        (icon(IconName::PencilSimple, "profile__edit-icon"))
                                    }
                                }
                            }
                        }
                    }
                    @if stats.presence != ProfilePresence::Offline {
                        p class="profile__presence" {
                            (i18n.t(locale, stats.presence.key()))
                        }
                    }
                    (profile_stats(locale, i18n, stats))
                    (profile_actions(locale, i18n, id, handle, actions))
                }
            }
            @if let Some(stage) = stage {
                (avatar_stage(locale, i18n, assets, stage))
            }
            (profile_bio(locale, i18n))
            (profile_tabs(
                &i18n.t(locale, "profile.tabs_label"),
                &i18n.t(locale, "profile.about"),
                &i18n.t(locale, "profile.design"),
                tab,
            ))
            (profile_design_panel(locale, i18n, tab, design))
            @if is_self {
                (profile_field_prompt(locale, i18n, "display_name", display_name))
                (profile_field_prompt(locale, i18n, "username", handle))
            }
        }
    };
    layout(
        locale,
        i18n,
        assets,
        "profile.title",
        Some(&current_path),
        content,
    )
}

/// Error page that keeps the same shell and accessibility guarantees.
#[must_use]
pub fn error_page(
    locale: Locale,
    i18n: &I18n,
    assets: &AssetUrls,
    current_path: Option<&str>,
    title_key: &str,
    body_key: &str,
) -> Markup {
    let content = html! {
        div class="not-found" {
            div {
                h1 class="page-title" { (i18n.t(locale, title_key)) }
                p { (i18n.t(locale, body_key)) }
                a class="button" href="/home" { "Back to Decay" }
            }
            div class="not-found__art" aria-hidden="true" {
                (PreEscaped(brand::NOT_FOUND_ART))
            }
        }
    };
    layout(locale, i18n, assets, title_key, current_path, content)
}

/// The facts one market entry gives a page. Nothing else is shown, so no number here is invented.
#[derive(Clone, Copy, Debug)]
pub struct GameFacts<'a> {
    /// The URL key, also the page's heading.
    pub name: &'a str,
    /// The host the publisher declared.
    pub host: &'a str,
    /// Tick rate the document declares.
    pub tick_hz: u32,
    /// The document hash, shown in full so a player can compare it with their own copy.
    pub document_hex: &'a str,
    /// First publish, `YYYY-MM-DD`.
    pub published: &'a str,
    /// False when the listing is hidden: the page exists so a link does not 404, and says it is not offered.
    pub offered: bool,
}

/// One game's page, built only from market facts: no counts, no ratings, no player numbers.
#[must_use]
pub fn game_page(locale: Locale, i18n: &I18n, assets: &AssetUrls, game: &GameFacts<'_>) -> Markup {
    let path = format!("/games/{}", game.name);
    let tick = i18n.format(
        locale,
        "game.tick_value",
        &[("hz", &game.tick_hz.to_string())],
    );
    let content = html! {
        header class="page-head" {
            div { h1 class="page-title" { (game.name) } }
        }
        @if !game.offered {
            p class="game-notice" { (i18n.t(locale, "game.not_offered")) }
        }
        dl class="game-facts" {
            div class="game-fact" {
                dt { (i18n.t(locale, "game.host")) }
                dd { (game.host) }
            }
            div class="game-fact" {
                dt { (i18n.t(locale, "game.tick")) }
                dd { (tick) }
            }
            div class="game-fact" {
                dt { (i18n.t(locale, "game.document")) }
                dd class="game-fact__hash" { (game.document_hex) }
            }
            div class="game-fact" {
                dt { (i18n.t(locale, "game.first_published")) }
                dd { (game.published) }
            }
        }
    };
    layout(locale, i18n, assets, "game.title", Some(&path), content)
}

/// What the approval page shows about a waiting editor request. It is a claim by the editor, shown so a person can
/// recognise their own machine, and it names no location because none is recorded.
#[derive(Clone, Copy, Debug)]
pub struct DeviceView<'a> {
    /// The name the editor gave.
    pub name: &'a str,
    /// `windows`, `linux` or `macos`.
    pub platform: &'a str,
    /// How long ago the request was made, in seconds.
    pub age_secs: i64,
}

/// Where one active session lives.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum SettingsSessionKind {
    /// A browser cookie.
    Web,
    /// A desktop refresh chain. The editor and the player's launcher share one chain per machine.
    Device,
}

/// One active session in the settings list.
#[derive(Clone, Debug)]
pub struct SettingsSession {
    /// Browser or desktop.
    pub kind: SettingsSessionKind,
    /// The day it began, `YYYY-MM-DD`.
    pub created: String,
    /// True for the browser rendering this page.
    pub current: bool,
    /// The chain id, which the revoke form carries; absent for browser sessions.
    pub id: Option<String>,
}

/// What the account currently holds, as settings shows it. Every number is read from a store; none is a guess.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct SettingsUsage {
    /// Published assets.
    pub assets: i64,
    /// Bytes their current versions hold.
    pub asset_bytes: i64,
    /// Games the account owns.
    pub games: i64,
    /// Stored documents across them.
    pub objects: i64,
    /// Committed bytes.
    pub committed: i64,
    /// Bytes reserved and not yet committed.
    pub reserved: i64,
}

/// Everything the settings page renders.
#[derive(Clone, Debug)]
pub struct SettingsView {
    /// The creator-visible handle, when one is set.
    pub handle: Option<String>,
    /// Everything signed in to the account right now.
    pub sessions: Vec<SettingsSession>,
    /// Whether this account has a password credential. A Discord-only account has none, and a password form it
    /// cannot use is worse than saying so once.
    pub has_password: bool,
    /// Session-bound CSRF token for every form on the page.
    pub csrf: String,
    /// A refused erase confirmation, shown beside the form that produced it.
    pub delete_message: Option<String>,
    /// What the account holds right now.
    pub usage: SettingsUsage,
}

/// One day on the analytics table.
#[derive(Clone, Debug)]
pub struct AnalyticsDay {
    /// The civil date.
    pub day: String,
    /// Sessions started.
    pub sessions: i64,
    /// Unique players.
    pub players: i64,
    /// Playtime in whole minutes.
    pub playtime_minutes: i64,
    /// Highest concurrent players.
    pub peak: i64,
    /// Crashes.
    pub crashes: i64,
    /// Refused joins.
    pub refusals: i64,
    /// Median session in whole minutes.
    pub median_minutes: i64,
}

/// Everything the owner's dashboard renders.
#[derive(Clone, Debug)]
pub struct AnalyticsView {
    /// The game handle.
    pub handle: String,
    /// Players in play sessions right now.
    pub players_now: i64,
    /// Editors in test sessions right now.
    pub editors_now: i64,
    /// Completed days, newest first.
    pub days: Vec<AnalyticsDay>,
    /// The published head's manifest hash, when the game has one.
    pub head: Option<String>,
    /// What that head replaced, when it replaced anything: the record a rollback would restore.
    pub previous: Option<String>,
    /// The form token, minted with this session.
    pub csrf: String,
}

/// The owner's dashboard: live presence and daily rollups.
#[must_use]
pub fn analytics_page(
    locale: Locale,
    i18n: &I18n,
    assets: &AssetUrls,
    view: &AnalyticsView,
) -> Markup {
    let live = i18n.format(
        locale,
        "analytics.live_value",
        &[
            ("players", &view.players_now.to_string()),
            ("editors", &view.editors_now.to_string()),
        ],
    );
    let lede = i18n.format(locale, "analytics.lede", &[("handle", &view.handle)]);
    // Twelve hex characters: enough to tell two builds apart on a page, short enough to compare at a glance. The form
    // carries the full hash.
    let short = |hash: &str| hash.chars().take(12).collect::<String>();
    let content = html! {
        header class="page-head" {
            div { h1 class="page-title" { (i18n.t(locale, "analytics.heading")) } }
        }
        p class="lede" { (lede) }
        section class="settings-section" aria-labelledby="analytics-live" {
            h2 id="analytics-live" { (i18n.t(locale, "analytics.live")) }
            p { (live) }
        }
        section class="settings-section" aria-labelledby="analytics-days" {
            h2 id="analytics-days" { (i18n.t(locale, "analytics.days")) }
            @if view.days.is_empty() {
                p { (i18n.t(locale, "analytics.empty")) }
            } @else {
                table class="settings-devices" {
                    thead {
                        tr {
                            th scope="col" { (i18n.t(locale, "analytics.day")) }
                            th scope="col" { (i18n.t(locale, "analytics.sessions")) }
                            th scope="col" { (i18n.t(locale, "analytics.players")) }
                            th scope="col" { (i18n.t(locale, "analytics.playtime")) }
                            th scope="col" { (i18n.t(locale, "analytics.peak")) }
                            th scope="col" { (i18n.t(locale, "analytics.crashes")) }
                            th scope="col" { (i18n.t(locale, "analytics.refusals")) }
                            th scope="col" { (i18n.t(locale, "analytics.median")) }
                        }
                    }
                    tbody {
                        @for day in &view.days {
                            tr {
                                td { (day.day) }
                                td { (day.sessions) }
                                td { (day.players) }
                                td { (day.playtime_minutes) }
                                td { (day.peak) }
                                td { (day.crashes) }
                                td { (day.refusals) }
                                td { (day.median_minutes) }
                            }
                        }
                    }
                }
            }
        }
        // The game's public address. The number never moves, so this changes the name and nothing else.
        section class="settings-section" aria-labelledby="analytics-rename" {
            h2 id="analytics-rename" { (i18n.t(locale, "analytics.rename")) }
            p { (i18n.t(locale, "analytics.rename_lede")) }
            form method="post" action=(format!("/creators/{}/rename", view.handle)) {
                input type="hidden" name="csrf_token" value=(view.csrf);
                label for="rename-handle" { (i18n.t(locale, "analytics.rename_label")) }
                input id="rename-handle" name="handle" value=(view.handle) required
                      pattern="[a-z0-9][a-z0-9_-]{2,31}" autocomplete="off";
                button type="submit" class="button" { (i18n.t(locale, "analytics.rename_button")) }
            }
        }
        // The creator's undo. A rollback is a pointer write, so the page only has to show which two builds are involved
        // and carry the head the tab believed was current: a stale tab is refused rather than silently moving the name.
        section class="settings-section" aria-labelledby="analytics-rollback" {
            h2 id="analytics-rollback" { (i18n.t(locale, "analytics.rollback")) }
            @if let (Some(head), Some(previous)) = (view.head.as_deref(), view.previous.as_deref()) {
                p {
                    (i18n.format(locale, "analytics.rollback_lede", &[("current", &short(head)), ("previous", &short(previous))]))
                }
                form method="post" action=(format!("/creators/{}/rollback", view.handle)) {
                    input type="hidden" name="csrf_token" value=(view.csrf);
                    input type="hidden" name="expected" value=(head);
                    button type="submit" class="button" { (i18n.t(locale, "analytics.rollback_button")) }
                }
            } @else {
                p { (i18n.t(locale, "analytics.rollback_none")) }
            }
        }
    };
    layout(locale, i18n, assets, "analytics.title", None, content)
}

/// The security page: one password change, with the cost of it stated.
#[must_use]
pub fn security_page(
    locale: Locale,
    i18n: &I18n,
    assets: &AssetUrls,
    csrf: &str,
    message: Option<&str>,
) -> Markup {
    let content = html! {
        header class="page-head" {
            div { h1 class="page-title" { (i18n.t(locale, "security.heading")) } }
        }
        p class="lede" { (i18n.t(locale, "security.lede")) }
        @if let Some(text) = message {
            p class="settings-message" role="alert" { (text) }
        }
        form method="post" action="/settings/security" class="settings-form" {
            (csrf_field(csrf))
            label for="current-password" { (i18n.t(locale, "security.current")) }
            input
                id="current-password"
                name="current_password"
                type="password"
                autocomplete="current-password"
                required="";
            label for="new-password" { (i18n.t(locale, "security.new")) }
            input
                id="new-password"
                name="new_password"
                type="password"
                autocomplete="new-password"
                minlength="12"
                required="";
            label for="confirm-password" { (i18n.t(locale, "security.confirm")) }
            input
                id="confirm-password"
                name="confirm_password"
                type="password"
                autocomplete="new-password"
                minlength="12"
                required="";
            button type="submit" class="button button--primary" { (i18n.t(locale, "security.submit")) }
        }
        p class="settings-note" { (i18n.t(locale, "security.cost")) }
    };
    layout(
        locale,
        i18n,
        assets,
        "security.title",
        Some("/settings/security"),
        content,
    )
}

/// The account's own facts. Rendered inside the settings page's Account tab; the facts are rows, not a page.
fn account_section(locale: Locale, i18n: &I18n, view: &SettingsView) -> Markup {
    html! {
        @if let Some(handle) = &view.handle {
            dl class="game-facts settings-facts" {
                div class="game-fact" {
                    dt { (i18n.t(locale, "settings.handle")) }
                    dd { (handle) }
                }
            }
            p class="settings-export" {
                a class="button" href="/settings/export" download="" {
                    (i18n.t(locale, "settings.export"))
                }
            }
            p class="settings-hint" { (i18n.t(locale, "settings.export_hint")) }
        }
    }
}

/// The settings page. One page with the sections as tabs, because every tab describes the same account: a second page
/// that repeated any of them would be a second place to keep the same fact true. Every number is read from a store;
/// nothing is inferred from a filename.
// Four panels of one page: the length is the four tabs, not four responsibilities.
#[allow(clippy::too_many_lines)]
#[must_use]
fn settings_usage(locale: Locale, i18n: &I18n, view: &SettingsView) -> Markup {
    html! {
        section class="settings-usage" aria-labelledby="settings-usage-heading" {
            h3 class="settings-subheading" id="settings-usage-heading" {
                (i18n.t(locale, "settings.usage"))
            }
            dl class="settings-usage__facts" {
                dt { (i18n.t(locale, "settings.usage_assets")) }
                dd {
                    (i18n.format(
                        locale,
                        "settings.usage_assets_value",
                        &[
                            ("count", &view.usage.assets.to_string()),
                            ("bytes", &view.usage.asset_bytes.to_string()),
                        ],
                    ))
                }
                dt { (i18n.t(locale, "settings.usage_games")) }
                dd { (view.usage.games) }
                dt { (i18n.t(locale, "settings.usage_objects")) }
                dd { (view.usage.objects) }
                dt { (i18n.t(locale, "settings.usage_reserved")) }
                dd {
                    (i18n.format(
                        locale,
                        "settings.usage_reserved_value",
                        &[("bytes", &view.usage.reserved.to_string())],
                    ))
                }
            }
        }
    }
}
/// The settings page: the account, everything signed in, what it holds, and erasure.
#[must_use]
#[allow(clippy::too_many_lines)]
pub fn settings_page(
    locale: Locale,
    i18n: &I18n,
    assets: &AssetUrls,
    view: &SettingsView,
) -> Markup {
    let initial = view
        .handle
        .as_deref()
        .and_then(|handle| handle.chars().next())
        .map(|first| first.to_ascii_uppercase().to_string());
    let signed_in = view
        .handle
        .as_deref()
        .map(|handle| i18n.format(locale, "settings.signed_in_as", &[("handle", handle)]));
    let content = html! {
        header class="page-head settings-head" {
            div { h1 class="page-title" { (i18n.t(locale, "settings.heading")) } }
        }
        p class="lede settings-lede" { (i18n.t(locale, "settings.lede")) }
        fieldset class="settings-switch" {
            legend class="settings-legend" { (i18n.t(locale, "settings.sections")) }
            nav class="settings-nav" aria-label=(i18n.t(locale, "settings.sections")) {
                p class="settings-nav__label" { (i18n.t(locale, "settings.sections")) }
                label class="settings-option" {
                    input class="settings-radio" type="radio" name="settings-section" id="settings-account" checked[view.delete_message.is_none()];
                    span { (i18n.t(locale, "settings.account")) }
                }
                label class="settings-option" {
                    input class="settings-radio" type="radio" name="settings-section" id="settings-security";
                    span { (i18n.t(locale, "settings.security")) }
                }
                label class="settings-option" {
                    input class="settings-radio" type="radio" name="settings-section" id="settings-danger" checked[view.delete_message.is_some()];
                    span { (i18n.t(locale, "settings.danger")) }
                }
            }
            div class="settings-panels" {
                section class="settings-section" id="settings-panel-account" {
                    h2 { (i18n.t(locale, "settings.account")) }
                    @if let Some(handle) = &view.handle {
                        div class="settings-identity" {
                            span class="settings-identity__avatar" aria-hidden="true" {
                                (initial.as_deref().unwrap_or("?"))
                            }
                            div class="settings-identity__copy" {
                                span class="settings-identity__label" {
                                    (signed_in.as_deref().unwrap_or_default())
                                }
                                b { "@" (handle) }
                            }
                        }
                    }
                    (account_section(locale, i18n, view))
                    (settings_usage(locale, i18n, view))
                }
                section class="settings-section" id="settings-panel-security" {
                    h2 { (i18n.t(locale, "settings.security")) }
                    @if view.has_password {
                        p { (i18n.t(locale, "settings.security_hint")) }
                        p { a class="button" href="/settings/security" { (i18n.t(locale, "settings.security_link")) } }
                    } @else {
                        p { (i18n.t(locale, "settings.security_discord")) }
                    }
                    h3 class="settings-subheading" { (i18n.t(locale, "settings.sessions")) }
                    @if view.sessions.is_empty() {
                        p { (i18n.t(locale, "settings.sessions_empty")) }
                    } @else {
                        table class="settings-devices settings-sessions" {
                            thead {
                                tr {
                                    th scope="col" { (i18n.t(locale, "settings.session_kind")) }
                                    th scope="col" { (i18n.t(locale, "settings.session_started")) }
                                    th scope="col" { (i18n.t(locale, "settings.session_action")) }
                                }
                            }
                            tbody {
                                @for session in &view.sessions {
                                    tr {
                                        td {
                                            span class="settings-session__kind" {
                                                @match session.kind {
                                                    SettingsSessionKind::Web => (i18n.t(locale, "settings.session_web")),
                                                    SettingsSessionKind::Device => (i18n.t(locale, "settings.session_device")),
                                                }
                                            }
                                            @if session.current {
                                                span class="settings-session__current" {
                                                    (i18n.t(locale, "settings.session_current"))
                                                }
                                            }
                                        }
                                        td { (session.created) }
                                        td {
                                            @if let Some(id) = &session.id {
                                                form method="post" action="/settings/devices/revoke" {
                                                    (csrf_field(&view.csrf))
                                                    input type="hidden" name="chain" value=(id);
                                                    button type="submit" class="button" {
                                                        (i18n.t(locale, "settings.device_revoke"))
                                                    }
                                                }
                                            } @else {
                                                span class="settings-session__none" {
                                                    (i18n.t(locale, "settings.session_none"))
                                                }
                                            }
                                        }
                                    }
                                }
                            }
                        }
                    }
                    p class="settings-note" { (i18n.t(locale, "settings.signout_hint")) }
                    form method="post" action="/settings/signout-all" {
                        (csrf_field(&view.csrf))
                        button type="submit" class="button" { (i18n.t(locale, "settings.signout_all")) }
                    }
                }
                section class="settings-section" id="settings-panel-danger" {
                    h2 { (i18n.t(locale, "settings.danger")) }
                    p class="settings-danger__lede" { (i18n.t(locale, "settings.delete_lede")) }
                    @if let Some(account) = &signed_in {
                        p class="settings-danger__account" { (account) }
                    }
                    @if let Some(message) = &view.delete_message {
                        p class="settings-message" role="alert" { (message) }
                    }
                    div class="settings-danger__box" {
                        h3 { (i18n.t(locale, "settings.delete_what")) }
                        ul class="settings-danger__list" {
                            li { (i18n.t(locale, "settings.delete_what_profile")) }
                            li { (i18n.t(locale, "settings.delete_what_sessions")) }
                            li { (i18n.t(locale, "settings.delete_what_data")) }
                            li { (i18n.t(locale, "settings.delete_what_identity")) }
                        }
                        p { (i18n.t(locale, "settings.delete_what_keeps")) }
                    }
                    form method="post" action="/settings/delete" class="settings-form settings-danger__form" {
                        (csrf_field(&view.csrf))
                        label for="delete-confirm" { (i18n.t(locale, "settings.delete_confirm_label")) }
                        div class="settings-danger__confirm" {
                            input class="textfield" id="delete-confirm" type="text" name="confirm" required autocomplete="off" autocapitalize="none" spellcheck="false";
                            button type="submit" class="button button--danger" { (i18n.t(locale, "settings.delete_submit")) }
                        }
                    }
                }
            }
        }
    };
    layout(
        locale,
        i18n,
        assets,
        "settings.title",
        Some("/settings"),
        content,
    )
}

/// Everything one rendering of the approval page needs. A struct, so the page keeps one shape as it gains states.
#[derive(Clone, Copy, Debug)]
pub struct DevicePage<'a> {
    /// True after a successful approval: no form, just the closing line.
    pub done: bool,
    /// Session-bound CSRF token, absent when the person is not signed in.
    pub csrf: Option<&'a str>,
    /// The request being approved, when the code is known.
    pub view: Option<DeviceView<'a>>,
    /// An already-localized message.
    pub message: Option<&'a str>,
    /// The code to keep in the form.
    pub code: &'a str,
}

/// The device-approval page (`/auth/device`).
///
/// With no `csrf` the person is not signed in and the page offers sign-in instead of a form. With a `view` the page
/// asks "is this you?" about one named request; without one it asks for the eight-character code. Approval is a form
/// post carrying the session-bound CSRF token, never a link.
#[must_use]
pub fn device_page(
    locale: Locale,
    i18n: &I18n,
    assets: &AssetUrls,
    parts: DevicePage<'_>,
) -> Markup {
    let content = html! {
        header class="page-head" {
            div { h1 class="page-title" { (i18n.t(locale, "device.heading")) } }
        }
        p class="lede" { (i18n.t(locale, "device.lede")) }
        @if let Some(text) = parts.message {
            p class="device-message" role="alert" { (text) }
        }
        @if parts.done {
            p { (i18n.t(locale, "device.approved_body")) }
        } @else if let Some(token) = parts.csrf {
            @if let Some(details) = parts.view {
                p class="device-ask" { (i18n.t(locale, "device.ask")) }
                dl class="game-facts" {
                    div class="game-fact" {
                        dt { (i18n.t(locale, "device.name")) }
                        dd { (details.name) }
                    }
                    div class="game-fact" {
                        dt { (i18n.t(locale, "device.platform")) }
                        dd { (details.platform) }
                    }
                    div class="game-fact" {
                        dt { (i18n.t(locale, "device.requested")) }
                        dd {
                            (i18n.format(
                                locale,
                                "device.requested_value",
                                &[("seconds", &details.age_secs.to_string())],
                            ))
                        }
                    }
                }
                p class="device-note" { (i18n.t(locale, "device.region_note")) }
                form method="post" action="/auth/device" class="device-form" {
                    (csrf_field(token))
                    input type="hidden" name="user_code" value=(parts.code);
                    button type="submit" class="button button--primary" { (i18n.t(locale, "device.approve")) }
                }
            } @else {
                form method="post" action="/auth/device" class="device-form" {
                    (csrf_field(token))
                    label for="device-code" { (i18n.t(locale, "device.code_label")) }
                    input
                        class="textfield"
                        id="device-code"
                        name="user_code"
                        type="text"
                        value=(parts.code)
                        autocomplete="off"
                        autocapitalize="characters"
                        spellcheck="false"
                        maxlength="9"
                        required="";
                    button type="submit" class="button button--primary" { (i18n.t(locale, "device.submit")) }
                }
            }
        } @else {
            p { a href="/login" { (i18n.t(locale, "device.signin")) } }
        }
    };
    layout(
        locale,
        i18n,
        assets,
        "device.title",
        Some("/auth/device"),
        content,
    )
}

/// Hidden CSRF field for a server-rendered form.
#[must_use]
pub fn csrf_field(token: &str) -> Markup {
    html! {
        input type="hidden" name="csrf_token" value=(token);
    }
}

/// A trusted, compile-time fragment. There is intentionally no public wrapper
/// around `PreEscaped`; only this module may use it.
#[must_use]
pub fn trusted_fragment(markup: Markup) -> Markup {
    markup
}

/// Direction value for consumers that need it outside HTML.
#[must_use]
pub const fn direction_attribute(direction: Direction) -> &'static str {
    direction.as_str()
}

/// The gear, drawn once. The menu it opens is in the account chip below.
const GEAR_MARK: &str = "M18.34 10.18L20.47 10.51L20.47 13.49L18.34 13.82L16.75 16.58L17.53 18.59L14.94 20.08L13.60 18.40L10.40 18.40L9.06 20.08L6.47 18.59L7.25 16.58L5.66 13.82L3.53 13.49L3.53 10.51L5.66 10.18L7.25 7.42L6.47 5.41L9.06 3.92L10.40 5.60L13.60 5.60L14.94 3.92L17.53 5.41L16.75 7.42z";

/// The shell's account state: who is signed in, or the two ways in.
///
/// Signed in, the bar carries navigation and a gear - never the person's name. A name is not a destination, and the
/// one place it belongs is the menu, beside the account links it labels. The menu is a native popover, so it opens
/// and dismisses with no script; signing out is the last row and is one click, because a page asking "are you sure"
/// would make the cheapest action on the site the slowest.
fn account_chip(locale: Locale, i18n: &I18n) -> Markup {
    let viewer = current();
    html! {
        div class="topbar__account" {
            @if viewer.signed_in() {
                a class="topbar__link" href="/market" { (i18n.t(locale, "nav.market")) }
                div class="settings-menu" {
                    button
                        class="icon-button"
                        type="button"
                        popovertarget="settings-menu"
                        aria-label=(i18n.t(locale, "nav.settings"))
                    {
                        svg
                            class="icon-button__icon"
                            viewBox="0 0 24 24"
                            fill="none"
                            stroke="currentColor"
                            stroke-width="1.6"
                            stroke-linecap="round"
                            stroke-linejoin="round"
                            aria-hidden="true"
                            focusable="false"
                        {
                            path d=(GEAR_MARK) {}
                            circle cx="12" cy="12" r="2.8" {}
                        }
                    }
                    div id="settings-menu" class="settings-menu__panel" popover="" {
                        @if let Some(label) = viewer.label() {
                            p class="settings-menu__name" { (label) }
                        }
                        a class="settings-menu__item" href="/transactions" {
                            span class="settings-menu__amount" { (i18n.t(locale, "nav.debucks")) }
                        }
                        a class="settings-menu__item" href="/store" { (i18n.t(locale, "nav.buy_debucks")) }
                        a class="settings-menu__item" href="/settings" { (i18n.t(locale, "nav.settings")) }
                        a class="settings-menu__item settings-menu__item--signout" href="/signout" {
                            (i18n.t(locale, "nav.signout"))
                        }
                    }
                }
            } @else {
                a class="topbar__link" href="/login" { (i18n.t(locale, "nav.signin")) }
                a class="button button--primary" href="/signup" { (i18n.t(locale, "nav.signup")) }
            }
        }
    }
}

/// Percent-encodes one query value. The only values passed are paths this server built, and an encoded one keeps the
/// `?` and `=` of a device code from splitting into two parameters.
fn query_value(value: &str) -> String {
    let mut out = String::with_capacity(value.len() + 8);
    for byte in value.bytes() {
        if byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b'.' | b'~') {
            out.push(char::from(byte));
        } else {
            use std::fmt::Write as _;
            let _ = write!(&mut out, "%{byte:02X}");
        }
    }
    out
}

/// Where the Discord button points, with the return path folded into the query string.
fn discord_start_href(next: Option<&str>) -> String {
    match next {
        Some(path) => format!("/auth/discord/start?next={}", query_value(path)),
        None => "/auth/discord/start".to_owned(),
    }
}

/// The Discord mark, from the provider's own artwork. One path, drawn at whatever size the caller asks for, so the
/// button and the connected chip cannot drift into two different logos.
const DISCORD_MARK: &str = "M20.317 4.3698a19.7913 19.7913 0 00-4.8851-1.5152.0741.0741 0 00-.0785.0371c-.211.3753-.4447.8648-.6083 1.2495-1.8447-.2762-3.68-.2762-5.4868 0-.1636-.3933-.4058-.8742-.6177-1.2495a.077.077 0 00-.0785-.037 19.7363 19.7363 0 00-4.8852 1.515.0699.0699 0 00-.0321.0277C.5334 9.0458-.319 13.5799.0992 18.0578a.0824.0824 0 00.0312.0561c2.0528 1.5076 4.0413 2.4228 5.9929 3.0294a.0777.0777 0 00.0842-.0276c.4616-.6304.8731-1.2952 1.226-1.9942a.076.076 0 00-.0416-.1057c-.6528-.2476-1.2743-.5495-1.8722-.8923a.077.077 0 01-.0076-.1277c.1258-.0943.2517-.1923.3718-.2914a.0743.0743 0 01.0776-.0105c3.9278 1.7933 8.18 1.7933 12.0614 0a.0739.0739 0 01.0785.0095c.1202.099.246.1981.3728.2924a.077.077 0 01-.0066.1276 12.2986 12.2986 0 01-1.873.8914.0766.0766 0 00-.0407.1067c.3604.698.7719 1.3628 1.225 1.9932a.076.076 0 00.0842.0286c1.961-.6067 3.9495-1.5219 6.0023-3.0294a.077.077 0 00.0313-.0552c.5004-5.177-.8382-9.6739-3.5485-13.6604a.061.061 0 00-.0312-.0286zM8.02 15.3312c-1.1825 0-2.1569-1.0857-2.1569-2.419 0-1.3332.9555-2.4189 2.157-2.4189 1.2108 0 2.1757 1.0952 2.1568 2.419 0 1.3332-.9555 2.4189-2.1569 2.4189zm7.9748 0c-1.1825 0-2.1569-1.0857-2.1569-2.419 0-1.3332.9554-2.4189 2.1569-2.4189 1.2108 0 2.1757 1.0952 2.1568 2.419 0 1.3332-.946 2.4189-2.1568 2.4189Z";

/// The shell the three account pages share: the top bar, one centred card, and no rail.
///
/// Signing in is not a place to browse from, and every link in the rail would be a way past an account that has not
/// been finished. The card is centred rather than stacked under a page head for the same reason a door is one door:
/// there is exactly one thing to do on this page.
#[must_use]
pub fn auth_layout(
    locale: Locale,
    i18n: &I18n,
    assets: &AssetUrls,
    title_key: &str,
    content: &Markup,
) -> Markup {
    let site_name = i18n.t(locale, "site.name");
    let page_title = i18n.t(locale, title_key);
    let skip_label = i18n.t(locale, "skip.link");
    let direction = locale.direction();
    html! {
        (DOCTYPE)
        html lang=(locale.tag()) dir=(direction.as_str()) {
            head {
                meta charset="utf-8";
                meta name="viewport" content="width=device-width, initial-scale=1";
                meta name="color-scheme" content="dark";
                meta name="referrer" content="no-referrer";
                meta name="robots" content="noindex, nofollow";
                title { (page_title) " \u{00b7} " (site_name) }
                link rel="icon" href=(assets.favicon) type="image/svg+xml";
                link rel="stylesheet" href=(assets.roboto_css);
                link rel="stylesheet" href=(assets.builder_sans_css);
                link rel="stylesheet" href=(assets.bio_fonts_css);
                link rel="stylesheet" href=(assets.tokens_css);
                link rel="stylesheet" href=(assets.site_css);
                link rel="stylesheet" href=(assets.focused_css);
                link rel="stylesheet" href=(assets.product_theme_css);
                script src=(assets.date_entry_js) defer="" {}
            }
            body class="auth-body" {
                a class="skip-link" href="#main" { (skip_label) }
                (topbar(locale, i18n))
                main id="main" class="auth-stage" tabindex="-1" {
                    div class="auth-wrap" {
                        div class="auth-brand" aria-hidden="true" {
                            svg class="auth-brand__mark" viewBox="0 0 439 125" focusable="false" {
                                (PreEscaped(brand::WORDMARK))
                            }
                        }
                        section class="auth-card" {
                            (content)
                        }
                    }
                }
            }
        }
    }
}

/// Where the two ways to help point. Both leave the site, so every link carries `rel="noopener noreferrer"`.
const DISCORD_INVITE: &str = "https://discord.gg/UF79bfXVN";
const PAYPAL_DONATE: &str = "https://www.paypal.com/donate/?hosted_button_id=QK29CCSAUN82A";

/// `PayPal`'s mark, in its two tones.
const PAYPAL_MARK: &str = "M7.076 21.337H2.47a.641.641 0 0 1-.633-.74L4.944.901C5.026.382 5.474 0 5.998 0h7.46c2.57 0 4.578.543 5.69 1.81 1.01 1.15 1.304 2.42 1.012 4.287-.023.143-.047.288-.077.437-.983 5.05-4.349 6.797-8.647 6.797h-2.19c-.524 0-.968.382-1.05.9l-1.12 7.106z";
const PAYPAL_MARK_BACK: &str = "M21.222 6.917a3.35 3.35 0 0 0-.607-.541c-.013.076-.026.175-.041.254-.93 4.778-4.005 7.201-9.138 7.201h-2.19a.563.563 0 0 0-.556.479l-1.187 7.527h-.506l-.24 1.516a.56.56 0 0 0 .554.647h3.882c.46 0 .85-.334.922-.788.06-.26.76-4.852.816-5.09a.932.932 0 0 1 .923-.788h.58c3.76 0 6.705-1.528 7.565-5.946.36-1.847.174-3.388-.777-4.471z";

/// The heart above the donation button.
const HEART_MARK: &str =
    "M12 20s-7.5-4.6-7.5-10.2A4.3 4.3 0 0 1 12 7.4a4.3 4.3 0 0 1 7.5 2.4C19.5 15.4 12 20 12 20z";

/// The provider button. Its look is the reference's: the mark on the provider's own gradient, with a ghost of the mark
/// bleeding off the top-right. The drawing lives in CSS so the mark and the colour have one definition.
fn discord_button(locale: Locale, i18n: &I18n, label_key: &str, href: &str) -> Markup {
    let label = i18n.t(locale, label_key);
    html! {
        a class="dc-btn" href=(href) {
            svg class="dc-btn__ghost" viewBox="0 0 24 24" aria-hidden="true" focusable="false" {
                path fill="currentColor" fill-rule="evenodd" d=(DISCORD_MARK) {}
            }
            svg class="dc-btn__logo" viewBox="0 0 24 24" aria-hidden="true" focusable="false" {
                path fill="currentColor" fill-rule="evenodd" d=(DISCORD_MARK) {}
            }
            span class="dc-btn__label" { (label) }
        }
    }
}

/// The sign-in page: Discord when it is configured, and nothing to type.
#[must_use]
pub fn signin_page(
    locale: Locale,
    i18n: &I18n,
    assets: &AssetUrls,
    message: Option<&str>,
    next: Option<&str>,
    discord: bool,
) -> Markup {
    let content = html! {
        h1 class="auth-title" { (i18n.t(locale, "auth.signin.heading")) }
        @if let Some(text) = message {
            p class="auth-alert" role="alert" { (text) }
        }
        @if discord {
            (discord_button(locale, i18n, "auth.discord", &discord_start_href(next)))
        } @else {
            p class="auth-alert" { (i18n.t(locale, "auth.discord.unavailable")) }
        }
        p class="auth-foot" { a href="/signup" { (i18n.t(locale, "auth.to_signup")) } }
    };
    auth_layout(locale, i18n, assets, "auth.signin.title", &content)
}

/// The sign-up page. One provider, so there is nothing to choose, and the details come after the provider has answered.
#[must_use]
pub fn signup_page(
    locale: Locale,
    i18n: &I18n,
    assets: &AssetUrls,
    message: Option<&str>,
    discord: bool,
) -> Markup {
    let content = html! {
        h1 class="auth-title" { (i18n.t(locale, "auth.signup.heading")) }
        @if let Some(text) = message {
            p class="auth-alert" role="alert" { (text) }
        }
        @if discord {
            (discord_button(locale, i18n, "auth.discord.connect", "/auth/discord/start"))
            p class="auth-note" { (i18n.t(locale, "auth.signup.note")) }
        } @else {
            p class="auth-alert" { (i18n.t(locale, "auth.discord.unavailable")) }
        }
        p class="auth-foot" { a href="/login" { (i18n.t(locale, "auth.to_signin")) } }
    };
    auth_layout(locale, i18n, assets, "auth.signup.title", &content)
}

/// What the profile step needs to render. A struct, so the page keeps one shape as it gains fields.
#[derive(Clone, Copy, Debug)]
pub struct WelcomePage<'a> {
    /// Session-bound CSRF token.
    pub csrf: &'a str,
    /// What the person has typed so far, so a refusal does not lose it.
    pub handle: &'a str,
    /// What the person has typed so far.
    pub display_name: &'a str,
    /// The typed month, 1-12.
    pub birth_month: &'a str,
    /// The typed day of the month.
    pub birth_day: &'a str,
    /// The typed four-digit year.
    pub birth_year: &'a str,
    /// A sentence for the card: which field to change.
    pub message: Option<&'a str>,
    /// The `name` of the input the message is about, so only that field is marked wrong.
    pub field: Option<&'a str>,
}

/// The profile step (`/welcome`): the second half of signing up, and the only page a half-made account can reach.
// One card of three fields and their refusals; the length is the form, not a second responsibility.
#[allow(clippy::too_many_lines)]
#[must_use]
pub fn welcome_page(
    locale: Locale,
    i18n: &I18n,
    assets: &AssetUrls,
    parts: WelcomePage<'_>,
) -> Markup {
    // A refusal is about one value. Marking all three fields red says "every answer here is wrong", which sends a
    // person back over fields that were already accepted.
    let field_class = |name: &str| {
        if parts.field == Some(name) {
            "field field--invalid"
        } else {
            "field"
        }
    };
    let handle_class = field_class("handle");
    let display_class = field_class("display_name");
    let dob_class = field_class("date_of_birth");
    let content = html! {
        p class="auth-step" { (i18n.t(locale, "welcome.step")) }
        h1 class="auth-title" { (i18n.t(locale, "welcome.heading")) }
        p class="auth-sub" { (i18n.t(locale, "welcome.lede")) }
        div class="auth-connected" {
            span class="auth-connected__avatar" aria-hidden="true" {
                svg viewBox="0 0 24 24" focusable="false" {
                    path fill="currentColor" fill-rule="evenodd" d=(DISCORD_MARK) {}
                }
            }
            span class="auth-connected__who" {
                small { (i18n.t(locale, "welcome.connected")) }
                b { (i18n.t(locale, "welcome.connected_detail")) }
            }
        }
        @if let Some(text) = parts.message {
            p class="auth-alert" role="alert" { (text) }
        }
        form method="post" action="/welcome" class="auth-form" novalidate="" {
            (csrf_field(parts.csrf))
            div class=(handle_class) {
                label class="field__label" for="welcome-handle" { (i18n.t(locale, "welcome.handle")) }
                div class="field__control" {
                    input
                        class="textfield"
                        id="welcome-handle"
                        name="handle"
                        type="text"
                        value=(parts.handle)
                        placeholder=(i18n.t(locale, "welcome.handle_placeholder"))
                        autocomplete="username"
                        spellcheck="false"
                        maxlength="32"
                        required="";
                }
                div class="field__meta" {
                    span class="field__msg" { (i18n.t(locale, "welcome.handle_help")) }
                }
            }
            div class=(display_class) {
                label class="field__label" for="welcome-display" { (i18n.t(locale, "welcome.display")) }
                div class="field__control" {
                    input
                        class="textfield"
                        id="welcome-display"
                        name="display_name"
                        type="text"
                        value=(parts.display_name)
                        placeholder=(i18n.t(locale, "welcome.display_placeholder"))
                        autocomplete="nickname"
                        maxlength="32"
                        required="";
                }
                div class="field__meta" {
                    span class="field__msg" { (i18n.t(locale, "welcome.display_help")) }
                }
            }
            div class=(dob_class) {
                label class="field__label" id="welcome-dob-label" { (i18n.t(locale, "welcome.dob")) }
                div class="field__control" {
                    div class="datefield" role="group" aria-labelledby="welcome-dob-label" {
                        input
                            class="datefield__part"
                            id="welcome-dob-month"
                            name="birth_month"
                            type="text"
                            inputmode="numeric"
                            pattern="[0-9]*"
                            maxlength="2"
                            value=(parts.birth_month)
                            placeholder="MM"
                            aria-label=(i18n.t(locale, "welcome.dob_month"))
                            autocomplete="bday-month"
                            required="";
                        span class="datefield__sep" aria-hidden="true" { "/" }
                        input
                            class="datefield__part"
                            id="welcome-dob-day"
                            name="birth_day"
                            type="text"
                            inputmode="numeric"
                            pattern="[0-9]*"
                            maxlength="2"
                            value=(parts.birth_day)
                            placeholder="DD"
                            aria-label=(i18n.t(locale, "welcome.dob_day"))
                            autocomplete="bday-day"
                            required="";
                        span class="datefield__sep" aria-hidden="true" { "/" }
                        input
                            class="datefield__part datefield__part--year"
                            id="welcome-dob-year"
                            name="birth_year"
                            type="text"
                            inputmode="numeric"
                            pattern="[0-9]*"
                            maxlength="4"
                            value=(parts.birth_year)
                            placeholder="YYYY"
                            aria-label=(i18n.t(locale, "welcome.dob_year"))
                            autocomplete="bday-year"
                            required="";
                    }
                }
                div class="field__meta" {
                    span class="field__msg" { (i18n.t(locale, "welcome.dob_help")) }
                }
            }
            button class="auth-submit" type="submit" { (i18n.t(locale, "welcome.submit")) }
        }
        p class="auth-foot" {
            span { (i18n.t(locale, "welcome.not_you")) " " }
            a href="/signout" { (i18n.t(locale, "welcome.signout")) }
        }
    };
    auth_layout(locale, i18n, assets, "welcome.title", &content)
}

/// The recovery codes, shown once, as a page rather than plain text.
#[must_use]
pub fn codes_page(
    locale: Locale,
    i18n: &I18n,
    assets: &AssetUrls,
    handle: &str,
    codes: &[String],
) -> Markup {
    let content = html! {
        header class="page-head" {
            div { h1 class="page-title" { (i18n.t(locale, "auth.codes.heading")) } }
        }
        p class="lede" { (i18n.t(locale, "auth.codes.lede")) }
        p { (i18n.t(locale, "auth.codes.handle")) " " (handle) }
        ul class="settings-links" {
            @for code in codes {
                li { code { (code) } }
            }
        }
        p class="settings-note" { a href="/login" { (i18n.t(locale, "auth.to_signin")) } }
    };
    layout(locale, i18n, assets, "auth.codes.title", None, content)
}

/// A page that says one thing and offers the way back.
#[must_use]
pub fn notice_page(
    locale: Locale,
    i18n: &I18n,
    assets: &AssetUrls,
    title_key: &str,
    body_key: &str,
) -> Markup {
    let content = html! {
        header class="page-head" {
            div { h1 class="page-title" { (i18n.t(locale, title_key)) } }
        }
        p class="lede" { (i18n.t(locale, body_key)) }
        p class="settings-note" { a href="/login" { (i18n.t(locale, "auth.to_signin")) } }
    };
    layout(locale, i18n, assets, title_key, None, content)
}

use crate::data::market::{Custody, License, Moderation};

/// A link to an account, when the account still exists.
#[derive(Clone, Debug)]
pub struct MarketOwner {
    /// What the person sees.
    pub name: String,
    /// The profile, when the account still has a handle to reach it by.
    pub href: Option<String>,
}

/// One asset as the market list shows it.
#[derive(Clone, Debug)]
pub struct MarketCard {
    /// The asset's page.
    pub href: String,
    /// The public name.
    pub title: String,
    /// The kind registry entry.
    pub kind: String,
    /// Who made it, when they still exist.
    pub owner: Option<MarketOwner>,
    /// What a buyer may do with it.
    pub license: License,
    /// The current version pointer.
    pub version: u32,
    /// Price in Debucks, when it is for sale.
    pub price: Option<i64>,
}

/// Everything the market list renders.
#[derive(Clone, Debug, Default)]
pub struct MarketPageView {
    /// The one kind being shown, when the reader narrowed the list.
    pub kind: Option<String>,
    /// The search the reader typed, when the list is a search result.
    pub query: Option<String>,
    /// The kinds that have a visible asset, so the filter is built from data.
    pub kinds: Vec<String>,
    /// One page of assets.
    pub cards: Vec<MarketCard>,
    /// The next page's address, when there is one.
    pub next: Option<String>,
    /// True when the list is newest-first rather than in slug order.
    pub recent: bool,
}

/// One retained version, already formatted as the page shows it.
#[derive(Clone, Debug)]
pub struct AssetVersionRow {
    /// Starts at one.
    pub version: u32,
    /// The content object's hash.
    pub hash: String,
    /// Its size, as digits.
    pub bytes: String,
    /// The civil day it was published.
    pub published: String,
}

/// The kind registry contract an asset inherits, as its page shows it.
#[derive(Clone, Debug)]
pub struct AssetKindContractView {
    /// What the kind can take part in, such as `fit-surface`.
    pub capabilities: Vec<String>,
    /// The schema its manifest is validated against.
    pub manifest_schema: String,
    /// The validation profile the cooker or Insert applies.
    pub validation_profile: String,
    /// Where the runtime may keep it.
    pub runtime_policy: String,
}

/// One asset this item requires.
#[derive(Clone, Debug)]
pub struct AssetDependencyRow {
    /// The required asset's public name.
    pub title: String,
    /// Its page.
    pub href: String,
    /// Whether it follows new versions rather than pinning the bytes.
    pub linked: bool,
    /// The version range the kind allows.
    pub version_range: String,
}

/// The save form an asset page offers a signed-in reader.
#[derive(Clone, Debug)]
pub struct FavouriteAction {
    /// Session-bound CSRF token.
    pub csrf: String,
    /// Whether this account has already saved the asset.
    pub is_favourite: bool,
}

/// Everything an asset's page renders.
#[derive(Clone, Debug)]
pub struct AssetView {
    /// The public name.
    pub title: String,
    /// The kind registry entry.
    pub kind: String,
    /// The owner-scoped address.
    pub slug: String,
    /// The asset's identity, which the favourite form carries.
    pub id: String,
    /// Who made it, when they still exist.
    pub owner: Option<MarketOwner>,
    /// What a buyer may do with it.
    pub license: License,
    /// Who holds it when the creator is gone.
    pub custody: Custody,
    /// Whether the page is shown to everyone.
    pub moderation: Moderation,
    /// Price in Debucks, when it is for sale.
    pub price: Option<i64>,
    /// The civil day the row was created.
    pub created: String,
    /// The civil day the row last changed.
    pub updated: String,
    /// Every retained version, oldest first.
    pub versions: Vec<AssetVersionRow>,
    /// The save form, when the reader is signed in and a store can answer.
    pub favourite: Option<FavouriteAction>,
    /// The wear form's token, when the asset is one of the platform's garments and the reader is signed in.
    pub wear: Option<String>,
    /// The piece itself, when this asset is one the viewer island can draw.
    pub preview: Option<AvatarStage>,
    /// The channel a shipped garment is worn in; absent for anything else.
    pub channel: Option<String>,
    /// This piece on the reader's own saved look, when it is worn there.
    pub worn_by_viewer: Option<AssetWear>,
    /// The kind's registry contract, when a store has one.
    pub contract: Option<AssetKindContractView>,
    /// The body fit channels a fit-surface kind supports.
    pub fit: Vec<String>,
    /// Every asset this item requires.
    pub dependencies: Vec<AssetDependencyRow>,
}

/// A shipped garment on the reader's own saved look.
#[derive(Clone, Debug)]
pub struct AssetWear {
    /// The channel it is worn in.
    pub channel: String,
    /// The placement was changed from as-made.
    pub adjusted: bool,
}

fn kind_href(kind: &str) -> String {
    format!(
        "/market?kind={}",
        url::form_urlencoded::byte_serialize(kind.as_bytes()).collect::<String>()
    )
}

fn market_card(card: &MarketCard, locale: Locale, i18n: &I18n) -> Markup {
    html! {
        li class="market__card" {
            (market_card_body(card, locale, i18n))
        }
    }
}

fn market_card_body(card: &MarketCard, locale: Locale, i18n: &I18n) -> Markup {
    html! {
        {
            a class="market__link" href=(&card.href) {
                span class="market__title" { (&card.title) }
                span class="market__kind" { (&card.kind) }
            }
            p class="market__meta" {
                @if let Some(owner) = &card.owner {
                    @if let Some(href) = &owner.href {
                        a class="market__owner" href=(href) { (&owner.name) }
                    } @else {
                        span class="market__owner" { (&owner.name) }
                    }
                }
                span { (i18n.t(locale, license_key(card.license))) }
                span { (i18n.format(locale, "market.version", &[("version", &card.version.to_string())])) }
                @if let Some(price) = card.price {
                    span { (i18n.format(locale, "market.price", &[("price", &price.to_string())])) }
                }
            }
        }
    }
}

fn license_key(license: License) -> &'static str {
    match license {
        License::Personal => "market.license.personal",
        License::Commercial => "market.license.commercial",
        License::CreativeCommons => "market.license.creative_commons",
    }
}

fn custodian_key(custody: Custody) -> &'static str {
    match custody {
        Custody::Creator => "market.custody.creator",
        Custody::Platform => "market.custody.platform",
    }
}

fn moderation_key(moderation: Moderation) -> &'static str {
    match moderation {
        Moderation::Visible => "market.moderation.visible",
        Moderation::Hidden => "market.moderation.hidden",
        Moderation::Removed => "market.moderation.removed",
    }
}

/// The market: every visible asset, one page at a time.
#[must_use]
pub fn market_page(
    locale: Locale,
    i18n: &I18n,
    assets: &AssetUrls,
    view: &MarketPageView,
) -> Markup {
    let heading = i18n.t(locale, "market.heading");
    let lede = i18n.t(locale, "market.lede");
    let content = html! {
        header class="page-head" {
            div {
                h1 class="page-title" { (&heading) }
                p class="page-lede" { (&lede) }
            }
            form class="search" role="search" action="/market" method="get" {
                label class="visually-hidden" for="market-search" {
                    (i18n.t(locale, "market.search_label"))
                }
                input
                    class="search__input"
                    id="market-search"
                    type="search"
                    name="q"
                    value=(view.query.as_deref().unwrap_or_default())
                    placeholder=(i18n.t(locale, "nav.search_placeholder"))
                    autocomplete="off"
                    spellcheck="false";
                button class="search__submit" type="submit" {
                    (i18n.t(locale, "market.search_submit"))
                }
            }
        }
        @if !view.kinds.is_empty() {
            nav class="market__kinds" aria-label=(i18n.t(locale, "market.kinds_label")) {
                a class="market__kind-link" href="/market" {
                    (i18n.t(locale, "market.all_kinds"))
                }
                @for kind in &view.kinds {
                    a
                        class="market__kind-link"
                        href=(kind_href(kind))
                        aria-current=(if view.kind.as_deref() == Some(kind.as_str()) { "page" } else { "false" }) {
                        (kind)
                    }
                }
            }
        }
        @if let Some(query) = &view.query {
            p class="market__filter" {
                (i18n.format(locale, "market.search_results", &[("query", query)]))
                " "
                a href="/market" { (i18n.t(locale, "market.search_clear")) }
            }
        }
        @if view.recent {
            p class="market__filter" {
                (i18n.t(locale, "market.sort_recent"))
                " "
                a href="/market" { (i18n.t(locale, "market.sort_all")) }
            }
        }
        @if let Some(kind) = &view.kind {
            p class="market__filter" {
                (i18n.format(locale, "market.kind_filter", &[("kind", kind)]))
                " "
                a href="/market" { (i18n.t(locale, "market.show_all")) }
            }
        }
        @if view.cards.is_empty() {
            p class="market__empty" { (i18n.t(locale, "market.empty")) }
        } @else {
            ul class="market__grid" {
                @for card in &view.cards {
                    (market_card(card, locale, i18n))
                }
            }
        }
        @if let Some(next) = &view.next {
            nav class="pagination" aria-label=(i18n.t(locale, "market.pages")) {
                a class="pagination__next" href=(next) { (i18n.t(locale, "market.next")) }
            }
        }
    };
    layout(
        locale,
        i18n,
        assets,
        "market.title",
        Some("/market"),
        content,
    )
}

/// The two facts a store page states about a shipped garment from the record: the channel it is worn in, and
/// whether the reader already has it on. Both are computed rather than stored, so neither can drift from the
/// editor that would show the same look.
fn asset_wear_lines(
    locale: Locale,
    i18n: &I18n,
    view: &AssetView,
) -> (Option<String>, Option<String>) {
    // A garment names the channel it is worn in, and says when the reader already has it on. Both are the record's
    // own facts, so neither can drift from what the editor would show.
    let channel_line = view.channel.as_ref().map(|channel| {
        i18n.format(
            locale,
            "market.channel",
            &[(
                "channel",
                i18n.t(locale, &format!("character.slot.{channel}"))
                    .as_ref(),
            )],
        )
    });
    let worn_line = view.worn_by_viewer.as_ref().map(|worn| {
        let mut line = i18n.format(
            locale,
            "market.worn_already",
            &[(
                "channel",
                i18n.t(locale, &format!("character.slot.{}", worn.channel))
                    .as_ref(),
            )],
        );
        if worn.adjusted {
            line.push(' ');
            line.push_str(&i18n.t(locale, "market.worn_adjusted"));
        }
        line
    });
    (channel_line, worn_line)
}

/// One asset: its facts, its licence, and every version it has published.
#[must_use]
pub fn asset_page(locale: Locale, i18n: &I18n, assets: &AssetUrls, view: &AssetView) -> Markup {
    let versions_label = i18n.t(locale, "market.versions");
    let (channel_line, worn_line) = asset_wear_lines(locale, i18n, view);
    let content = html! {
        header class="page-head" {
            div {
                h1 class="page-title" { (&view.title) }
                p class="page-lede" {
                    span class="market__kind" { (&view.kind) }
                    " "
                    code class="market__slug" { (&view.slug) }
                }
            }
        }
        @if let Some(line) = &channel_line {
            p class="page-lede" { (line) }
        }
        @if let Some(stage) = &view.preview {
            div class="asset__preview" {
                (avatar_stage(locale, i18n, assets, stage))
            }
        }
        @if let Some(favourite) = &view.favourite {
            form class="asset__favourite" method="post" action="/market/favourite" {
                input type="hidden" name="csrf_token" value=(&favourite.csrf);
                input type="hidden" name="asset" value=(&view.id);
                button class="button" type="submit" {
                    @if favourite.is_favourite {
                        (i18n.t(locale, "market.unfavourite"))
                    } @else {
                        (i18n.t(locale, "market.favourite"))
                    }
                }
            }
        }
        @if let Some(wear) = &view.wear {
            form class="asset__wear" method="post" action=(format!("/market/{}/wear", view.id)) {
                input type="hidden" name="csrf_token" value=(wear);
                button class="button button--primary" type="submit" {
                    (i18n.t(locale, "market.wear"))
                }
            }
        }
        @if let Some(line) = &worn_line {
            p class="page-lede asset__worn" role="status" { (line) }
        }
        @if view.moderation != Moderation::Visible {
            p class="form-message" role="status" {
                (i18n.t(locale, moderation_key(view.moderation)))
                ": "
                (i18n.t(locale, "market.hidden_note"))
            }
        }
        @if view.custody == Custody::Platform {
            p class="page-lede" { (i18n.t(locale, "market.platform_note")) }
        }
        (asset_facts(locale, i18n, view))
        section class="asset__versions" aria-labelledby="asset-versions-heading" {
            h2 class="section-heading" id="asset-versions-heading" { (&versions_label) }
            @if view.versions.is_empty() {
                p class="market__empty" { (i18n.t(locale, "market.versions_empty")) }
            } @else {
                table class="table" {
                    thead {
                        tr {
                            th scope="col" { (i18n.t(locale, "market.version_number")) }
                            th scope="col" { (i18n.t(locale, "market.hash")) }
                            th scope="col" { (i18n.t(locale, "market.bytes_label")) }
                            th scope="col" { (i18n.t(locale, "market.published")) }
                        }
                    }
                    tbody {
                        @for row in &view.versions {
                            tr {
                                td { (format!("v{}", row.version)) }
                                td { code class="asset__hash" { (&row.hash) } }
                                td {
                                    (i18n.format(locale, "market.bytes", &[("bytes", &row.bytes)]))
                                }
                                td { (&row.published) }
                            }
                        }
                    }
                }
            }
        }
        @if let Some(contract) = &view.contract {
            (asset_contract_section(locale, i18n, contract))
        }
        @if !view.fit.is_empty() {
            (asset_fit_section(locale, i18n, &view.fit))
        }
        @if !view.dependencies.is_empty() {
            (asset_dependencies_section(locale, i18n, &view.dependencies))
        }
    };
    layout(locale, i18n, assets, "market.asset.title", None, content)
}

fn asset_facts(locale: Locale, i18n: &I18n, view: &AssetView) -> Markup {
    let facts_label = i18n.t(locale, "market.facts_label");
    html! {
        dl class="asset__facts" aria-label=(&facts_label) {
            dt { (i18n.t(locale, "market.owner")) }
            dd {
                @if let Some(owner) = &view.owner {
                    @if let Some(href) = &owner.href {
                        a href=(href) { (&owner.name) }
                    } @else {
                        (&owner.name)
                    }
                } @else {
                    (i18n.t(locale, "market.owner_unknown"))
                }
            }
            dt { (i18n.t(locale, "market.license")) }
            dd { (i18n.t(locale, license_key(view.license))) }
            dt { (i18n.t(locale, "market.price_label")) }
            dd {
                @if let Some(price) = view.price {
                    (i18n.format(locale, "market.price", &[("price", &price.to_string())]))
                } @else {
                    (i18n.t(locale, "market.free"))
                }
            }
            dt { (i18n.t(locale, "market.custody.creator")) }
            dd { (i18n.t(locale, custodian_key(view.custody))) }
            dt { (i18n.t(locale, "market.created")) }
            dd { (&view.created) }
            dt { (i18n.t(locale, "market.updated")) }
            dd { (&view.updated) }
        }
    }
}

fn asset_contract_section(locale: Locale, i18n: &I18n, contract: &AssetKindContractView) -> Markup {
    html! {
        section class="asset__contract" aria-labelledby="asset-contract-heading" {
            h2 class="section-heading" id="asset-contract-heading" {
                (i18n.t(locale, "market.contract"))
            }
            dl class="asset__facts" {
                dt { (i18n.t(locale, "market.manifest_schema")) }
                dd { code { (&contract.manifest_schema) } }
                dt { (i18n.t(locale, "market.validation_profile")) }
                dd { code { (&contract.validation_profile) } }
                dt { (i18n.t(locale, "market.runtime_policy")) }
                dd { code { (&contract.runtime_policy) } }
                @if !contract.capabilities.is_empty() {
                    dt { (i18n.t(locale, "market.capabilities")) }
                    dd {
                        ul class="asset__tags" {
                            @for capability in &contract.capabilities {
                                li { (capability) }
                            }
                        }
                    }
                }
            }
        }
    }
}

fn asset_fit_section(locale: Locale, i18n: &I18n, fit: &[String]) -> Markup {
    html! {
        section class="asset__fit" aria-labelledby="asset-fit-heading" {
            h2 class="section-heading" id="asset-fit-heading" {
                (i18n.t(locale, "market.fit_channels"))
            }
            ul class="asset__tags" {
                @for channel in fit {
                    li { (channel) }
                }
            }
        }
    }
}

fn asset_dependencies_section(
    locale: Locale,
    i18n: &I18n,
    dependencies: &[AssetDependencyRow],
) -> Markup {
    html! {
        section class="asset__dependencies" aria-labelledby="asset-dependencies-heading" {
            h2 class="section-heading" id="asset-dependencies-heading" {
                (i18n.t(locale, "market.dependencies"))
            }
            ul class="market__grid" {
                @for dependency in dependencies {
                    li class="market__card" {
                        a class="market__link" href=(&dependency.href) {
                            (&dependency.title)
                        }
                        p class="market__meta" {
                            @if dependency.linked {
                                (i18n.t(locale, "market.dependency_linked"))
                            } @else {
                                (i18n.t(locale, "market.dependency_fork"))
                            }
                            span { (&dependency.version_range) }
                        }
                    }
                }
            }
        }
    }
}

/// Everything the favourites page renders.
#[derive(Clone, Debug, Default)]
pub struct FavouritesView {
    /// Whether a session exists.
    pub signed_in: bool,
    /// The saved assets, newest save first.
    pub cards: Vec<MarketCard>,
}

/// The account's saved assets, or the sentence explaining why there are none.
#[must_use]
pub fn favourites_page(
    locale: Locale,
    i18n: &I18n,
    assets: &AssetUrls,
    view: &FavouritesView,
) -> Markup {
    let heading = i18n.t(locale, "home.favourites.heading");
    let lede = i18n.t(locale, "favourites.lede");
    let content = html! {
        header class="page-head" {
            div {
                h1 class="page-title" { (&heading) }
                p class="page-lede" { (&lede) }
            }
        }
        @if !view.signed_in {
            p class="market__empty" {
                (i18n.t(locale, "favourites.signed_out"))
                " "
                a href="/login" { (i18n.t(locale, "profile.sign_in_action")) }
            }
        } @else if view.cards.is_empty() {
            p class="market__empty" { (i18n.t(locale, "favourites.empty")) }
        } @else {
            ul class="market__grid" {
                @for card in &view.cards {
                    (market_card(card, locale, i18n))
                }
            }
        }
    };
    layout(
        locale,
        i18n,
        assets,
        "favourites.title",
        Some("/discover/favourites"),
        content,
    )
}

/// One result on the search page.
#[derive(Clone, Debug)]
pub struct SearchHit {
    /// The i18n key for the word that says what kind of thing this is.
    pub label: String,
    /// The page that owns it.
    pub href: String,
    /// The name it is found under.
    pub title: String,
    /// A second line: a handle, a kind, an address.
    pub meta: String,
}

/// Everything `/search` renders.
#[derive(Clone, Debug, Default)]
pub struct SearchView {
    /// What was typed, when anything was.
    pub query: Option<String>,
    /// The results, in one ranked list.
    pub hits: Vec<SearchHit>,
}

/// One search over everything the site holds, and its answer.
#[must_use]
pub fn search_page(locale: Locale, i18n: &I18n, assets: &AssetUrls, view: &SearchView) -> Markup {
    let heading = i18n.t(locale, "search.heading");
    let lede = i18n.t(locale, "search.lede");
    let label = i18n.t(locale, "search.label");
    let placeholder = i18n.t(locale, "search.placeholder");
    let submit = i18n.t(locale, "search.submit");
    let content = html! {
        header class="page-head" {
            div {
                h1 class="page-title" { (&heading) }
                p class="page-lede" { (&lede) }
            }
        }
        form class="search" role="search" action="/search" method="get" data-search="" {
            label class="visually-hidden" for="search-page-q" { (&label) }
            input
                id="search-page-q"
                class="search__input"
                type="search"
                name="q"
                value=(view.query.as_deref().unwrap_or(""))
                placeholder=(&placeholder)
                autocomplete="off";
            button class="button search__submit" type="submit" { (&submit) }
        }
        @if let Some(query) = &view.query {
            @if view.hits.is_empty() {
                p class="market__empty" {
                    (i18n.format(locale, "search.empty", &[("query", query)]))
                }
            } @else {
                p class="market__meta" {
                    (i18n.format(locale, "search.count", &[
                        ("count", &view.hits.len().to_string()),
                        ("query", query),
                    ]))
                }
                ul class="market__grid" {
                    @for hit in &view.hits {
                        li class="market__card" {
                            a class="market__link" href=(&hit.href) { (&hit.title) }
                            p class="market__meta" { (i18n.t(locale, &hit.label)) }
                            p class="market__meta" { (&hit.meta) }
                        }
                    }
                }
            }
        }
    };
    layout(
        locale,
        i18n,
        assets,
        "search.title",
        Some("/search"),
        content,
    )
}

/// One visible game as the list shows it.
#[derive(Clone, Debug)]
pub struct GameCardView {
    /// The page's address.
    pub href: String,
    /// The public name.
    pub handle: String,
    /// The creator, when the row has one.
    pub owner: Option<MarketOwner>,
    /// First publish, `YYYY-MM-DD`, when it has one.
    pub published: Option<String>,
    /// Live stored documents.
    pub documents: i64,
    /// The bytes they hold, already formatted.
    pub bytes: String,
}

/// The claim form on the games list: a creator's first step, rendered where the names are.
#[derive(Clone, Debug)]
pub struct ClaimView {
    /// Session-bound CSRF token.
    pub csrf: String,
    /// The name as it was typed, kept so a refusal does not empty the box.
    pub handle: String,
    /// The refusal, as an i18n key, when the last attempt did not claim the name.
    pub refusal: Option<&'static str>,
}

/// Everything `/games` renders.
#[derive(Clone, Debug, Default)]
pub struct GamesView {
    /// The page's games, in handle order.
    pub cards: Vec<GameCardView>,
    /// The next page, when there is one.
    pub next: Option<String>,
    /// The claim form, when the visitor is a signed-in account that can claim a name.
    pub claim: Option<ClaimView>,
}

/// One stored document, as a game's page lists it.
#[derive(Clone, Debug)]
pub struct GameDocumentRow {
    /// The content hash.
    pub hash: String,
    /// Its size, already formatted.
    pub bytes: String,
    /// The day it was stored.
    pub committed: String,
}

/// Everything one game's page renders.
#[derive(Clone, Debug)]
pub struct GameDetailView {
    /// The game's public number, which its links are indexed by.
    pub number: i64,
    /// The public name, which is cosmetic.
    pub handle: String,
    /// The creator.
    pub owner: Option<MarketOwner>,
    /// True when this is a hidden game its creator is looking at.
    pub hidden: bool,
    /// First publish, when it has one.
    pub published: Option<String>,
    /// The day the row was created.
    pub created: String,
    /// Bytes every live document holds, already formatted.
    pub bytes: String,
    /// The newest documents.
    pub documents: Vec<GameDocumentRow>,
    /// Whether the launcher may be offered this game.
    pub playable: bool,
    /// `decay://join?code=…`, minted with the page. The button is a link to it, so pressing Play opens the launcher
    /// directly: no form, no second page, and no code for the player to read or copy.
    pub launch: Option<String>,
    /// The Servers section: five states, decided by [`crate::servers::section`] rather than here.
    pub servers: Section,
    /// What a row's Join button does, or where a visitor who is not signed in is sent instead.
    pub join: JoinView,
}

/// The Join column's two shapes: a form for a signed-in player, and the sign-in door for a visitor.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct JoinView {
    /// Where the row's form posts. `None` when there is no session to mint a launch code for.
    pub action: Option<String>,
    /// The session-bound CSRF token the form carries.
    pub csrf: String,
    /// Where a visitor is sent to sign in, returning to the page they were on.
    pub signin: String,
    /// `decay://join?code=…` when the page minted one. A `client` world's own row is a link to this: its world runs
    /// inside the player's own game, so there is nothing to post a token to and everything to open.
    pub play: Option<String>,
}

/// Every visible game, one page at a time.
#[must_use]
pub fn games_page(locale: Locale, i18n: &I18n, assets: &AssetUrls, view: &GamesView) -> Markup {
    let content = html! {
        header class="page-head" {
            div {
                h1 class="page-title" { (i18n.t(locale, "games.heading")) }
                p class="page-lede" { (i18n.t(locale, "games.lede")) }
            }
        }
        @if let Some(claim) = &view.claim {
            // The creator path's first step, on the page that lists what the step produces. A form rather than a
            // button that opens something: the site has no JavaScript, and the act is one field and one press.
            section class="market__claim" aria-labelledby="claim-heading" {
                h2 class="section-heading" id="claim-heading" { (i18n.t(locale, "games.claim_heading")) }
                p class="market__filter" { (i18n.t(locale, "games.claim_lede")) }
                @if let Some(refusal) = claim.refusal {
                    p class="form-message" role="alert" { (i18n.t(locale, refusal)) }
                }
                form class="market__claim-form" method="post" action="/claim" {
                    input type="hidden" name="csrf_token" value=(&claim.csrf);
                    label for="claim-handle" { (i18n.t(locale, "games.claim_label")) }
                    input
                        id="claim-handle"
                        type="text"
                        name="handle"
                        value=(&claim.handle)
                        autocomplete="off"
                        spellcheck="false"
                        required=""
                        minlength="3"
                        maxlength="32"
                        pattern="[a-z0-9][a-z0-9_-]{2,31}";
                    button class="button" type="submit" { (i18n.t(locale, "games.claim_action")) }
                }
            }
        }
        @if view.cards.is_empty() {
            p class="market__empty" { (i18n.t(locale, "games.empty")) }
        } @else {
            ul class="market__grid" {
                @for card in &view.cards {
                    li class="market__card" {
                        a class="market__link" href=(&card.href) { (&card.handle) }
                        p class="market__meta" {
                            @if let Some(owner) = &card.owner {
                                @if let Some(href) = &owner.href {
                                    a href=(href) { (&owner.name) }
                                } @else {
                                    (&owner.name)
                                }
                            } @else {
                                (i18n.t(locale, "market.owner_unknown"))
                            }
                        }
                        p class="market__meta" {
                            @if let Some(day) = &card.published {
                                (i18n.format(locale, "games.published_on", &[("day", day)]))
                            } @else {
                                (i18n.t(locale, "games.unpublished"))
                            }
                        }
                        p class="market__meta" {
                            (i18n.format(locale, "games.documents_value", &[
                                ("count", &card.documents.to_string()),
                                ("bytes", &card.bytes),
                            ]))
                        }
                    }
                }
            }
        }
        @if let Some(next) = &view.next {
            nav class="pagination" aria-label=(i18n.t(locale, "games.pages")) {
                a class="pagination__next" href=(next) { (i18n.t(locale, "market.next")) }
            }
        }
    };
    layout(locale, i18n, assets, "games.title", Some("/games"), content)
}

/// One game: its facts, its documents, and the way into the launcher.
#[must_use]
pub fn game_detail_page(
    locale: Locale,
    i18n: &I18n,
    assets: &AssetUrls,
    view: &GameDetailView,
) -> Markup {
    let content = html! {
        header class="page-head" {
            div {
                h1 class="page-title" { (&view.handle) }
                p class="page-lede" {
                    @if let Some(owner) = &view.owner {
                        @if let Some(href) = &owner.href {
                            a href=(href) { (&owner.name) }
                        } @else {
                            (&owner.name)
                        }
                    } @else {
                        (i18n.t(locale, "market.owner_unknown"))
                    }
                }
            }
        }
        @if view.hidden {
            p class="form-message" role="status" { (i18n.t(locale, "games.hidden_note")) }
        }
        dl class="asset__facts" aria-label=(i18n.t(locale, "games.facts_label")) {
            dt { (i18n.t(locale, "games.owner")) }
            dd {
                @if let Some(owner) = &view.owner {
                    @if let Some(href) = &owner.href {
                        a href=(href) { (&owner.name) }
                    } @else {
                        (&owner.name)
                    }
                } @else {
                    (i18n.t(locale, "market.owner_unknown"))
                }
            }
            dt { (i18n.t(locale, "games.created")) }
            dd { (&view.created) }
            dt { (i18n.t(locale, "games.published")) }
            dd {
                @if let Some(day) = &view.published {
                    (&day)
                } @else {
                    (i18n.t(locale, "games.unpublished"))
                }
            }
            dt { (i18n.t(locale, "games.documents")) }
            dd {
                (i18n.format(locale, "games.documents_value", &[
                    ("count", &view.documents.len().to_string()),
                    ("bytes", &view.bytes),
                ]))
            }
        }
        @if view.playable {
            @if let Some(launch) = &view.launch {
                // One click. The link is the whole interaction: the browser hands `decay://join?code=…` to the
                // installed launcher, and this page stays where it is.
                p class="asset__play" {
                    a class="button" href=(launch) { (i18n.t(locale, "games.play")) }
                }
            } @else {
                p class="market__empty" {
                    (i18n.t(locale, "games.play_signed_out"))
                }
            }
        }
        (servers_section(locale, i18n, &view.servers, &view.join))
        (documents_section(locale, i18n, view))
    };
    layout(locale, i18n, assets, "games.page_title", None, content)
}

/// The stored documents, newest first as the query returned them.
#[must_use]
pub fn documents_section(locale: Locale, i18n: &I18n, view: &GameDetailView) -> Markup {
    html! {
        section class="asset__versions" aria-labelledby="game-documents-heading" {
            h2 class="section-heading" id="game-documents-heading" {
                (i18n.t(locale, "games.documents"))
            }
            @if view.documents.is_empty() {
                p class="market__empty" { (i18n.t(locale, "games.documents_empty")) }
            } @else {
                table class="table" {
                    thead {
                        tr {
                            th scope="col" { (i18n.t(locale, "market.hash")) }
                            th scope="col" { (i18n.t(locale, "market.bytes_label")) }
                            th scope="col" { (i18n.t(locale, "games.document_committed")) }
                        }
                    }
                    tbody {
                        @for row in &view.documents {
                            tr {
                                td { code class="asset__hash" { (&row.hash) } }
                                td {
                                    (i18n.format(locale, "market.bytes", &[("bytes", &row.bytes)]))
                                }
                                td { (&row.committed) }
                            }
                        }
                    }
                }
            }
        }
    }
}

/// The Servers section. Four of the five states are one sentence; the fifth is the table.
///
/// What it never renders is the point: no address, no shard id, no other player's name. The row carries region,
/// occupancy and age because those are the three a player can act on, and `R-LISTED` says the list shows exactly
/// that and nothing that would let one player find another's machine.
#[must_use]
pub fn servers_section(locale: Locale, i18n: &I18n, section: &Section, join: &JoinView) -> Markup {
    html! {
        section class="asset__versions" aria-labelledby="game-servers-heading" {
            h2 class="section-heading" id="game-servers-heading" { (i18n.t(locale, "servers.heading")) }
            @if section.state == State::Rows {
                table class="table" {
                    (servers_head(locale, i18n))
                    tbody {
                        @for row in &section.rows {
                            tr {
                                td { (&row.region) }
                                td {
                                    // A seat count only exists where the source states one; a presence row knows the
                                    // people and not the seats, and "10 of 0" is worse than "10 playing".
                                    @if row.capacity > 0 {
                                        (i18n.format(locale, "servers.players_value", &[
                                            ("occupied", &row.occupied.to_string()),
                                            ("capacity", &row.capacity.to_string()),
                                        ]))
                                    } @else {
                                        (i18n.format(locale, "servers.playing", &[
                                            ("players", &row.occupied.to_string()),
                                        ]))
                                    }
                                }
                                td {
                                    @if row.age_ms > 0 {
                                        (i18n.format(locale, "servers.reported_ago", &[
                                            ("seconds", &(row.age_ms / 1000).to_string()),
                                        ]))
                                    } @else {
                                        (i18n.t(locale, "servers.live"))
                                    }
                                }
                                td {
                                    // **Every row carries the button, a full one included.** A page that hides the
                                    // door once a server says it is full is a page that decides how many people fit
                                    // from a number the host reports about itself; pressing it is how a player finds
                                    // out, and the refused join is the answer.
                                    @match &join.action {
                                        Some(action) => {
                                            form method="post" action=(action) class="table__form" {
                                                input type="hidden" name="csrf_token" value=(join.csrf);
                                                input type="hidden" name="server" value=(row.token);
                                                button type="submit" class="button button--small" {
                                                    @if row.capacity > 0 && row.occupied >= row.capacity {
                                                        (i18n.t(locale, "servers.join_full"))
                                                    } @else {
                                                        (i18n.t(locale, "servers.join"))
                                                    }
                                                }
                                            }
                                        }
                                        None => {
                                            a class="button button--small" href=(&join.signin) {
                                                (i18n.t(locale, "servers.join_signin"))
                                            }
                                        }
                                    }
                                }
                            }
                        }
                    }
                }
            } @else if section.state == State::PlayOnThisPc {
                // **The world itself is a row, not a sentence.** A client-hosted game has one place to play - the
                // player's own machine - and it has a size (who is in it) like any other. The sentence still explains
                // what the row is, under the table, rather than standing in for it.
                table class="table" {
                    (servers_head(locale, i18n))
                    tbody {
                        tr {
                            td { (i18n.t(locale, "servers.this_pc")) }
                            td { (i18n.format(locale, "servers.playing", &[("players", "0")])) }
                            td { (i18n.t(locale, "servers.live")) }
                            td {
                                @match &join.play {
                                    Some(link) => {
                                        a class="button button--small" href=(link) { (i18n.t(locale, "servers.play_here")) }
                                    }
                                    None => {
                                        a class="button button--small" href=(&join.signin) {
                                            (i18n.t(locale, "servers.join_signin"))
                                        }
                                    }
                                }
                            }
                        }
                    }
                }
                p class="market__meta" { (i18n.t(locale, section.sentence_key())) }
            } @else {
                // `did-not-answer` and `none-online` are different sentences, and the machine word in the attribute is
                // there so a drill can tell which one it got without matching prose.
                p class="market__empty" role="status" data-reason=(section.reason.unwrap_or("")) {
                    (i18n.t(locale, section.sentence_key()))
                }
            }
            @if section.state == State::Rows {
                p class="market__meta" { (i18n.t(locale, "servers.online_note")) }
            }
        }
    }
}

/// The four columns every Servers table has, so the list and the client world's one row cannot disagree about what a
/// row states.
fn servers_head(locale: Locale, i18n: &I18n) -> Markup {
    html! {
        thead {
            tr {
                th scope="col" { (i18n.t(locale, "servers.region")) }
                th scope="col" { (i18n.t(locale, "servers.players")) }
                th scope="col" { (i18n.t(locale, "servers.reported")) }
                th scope="col" { (i18n.t(locale, "servers.action")) }
            }
        }
    }
}

/// The page a click lands on to find out what became of it. A plain GET, so it can be pressed again: every
/// read is a sentence, and the sentence is the whole point of the page.
#[cfg(test)]
mod tests {
    use super::*;
    use crate::assets::AssetStore;
    use crate::servers::{Answer, Hosting, Page, Row, Visibility, section};
    use std::fs;

    fn fixture() -> (tempfile::TempDir, AssetStore) {
        let directory = tempfile::tempdir().unwrap();
        fs::write(directory.path().join("tokens.css"), ":root{}").unwrap();
        fs::write(directory.path().join("site.css"), "body{margin:0}").unwrap();
        fs::write(directory.path().join("favicon.svg"), "<svg></svg>").unwrap();
        fs::write(directory.path().join("carousel.js"), "void 0;").unwrap();
        fs::write(directory.path().join("date-entry.js"), "void 0;").unwrap();
        fs::write(directory.path().join("focused.css"), "body{}").unwrap();
        fs::write(directory.path().join("product-theme.css"), "body{}").unwrap();
        let store = AssetStore::load(directory.path()).unwrap();
        (directory, store)
    }

    fn assert_account_links(page: &str) {
        // The account links are the whole action area, matching the static site's topbar.
        assert!(page.contains("<div class=\"topbar__account\""));
        assert!(!page.contains("settings-menu"));
        assert!(!page.contains("Debucks"));
        assert!(!page.contains("href=\"/exchange\""));
        // Signed out, the topbar offers the way in.
        assert!(page.contains("class=\"topbar__link\" href=\"/login\""));
        assert!(page.contains("href=\"/signup\""));
    }

    #[test]
    fn the_dashboard_offers_a_rollback_only_when_the_head_replaced_something() {
        let (_directory, store) = fixture();
        let assets = AssetUrls::from_store(&store).unwrap();
        let i18n = I18n::builtin("en", false).unwrap();
        let view = |head: Option<String>, previous: Option<String>| AnalyticsView {
            handle: "falling-cube".to_owned(),
            players_now: 0,
            editors_now: 0,
            days: Vec::new(),
            head,
            previous,
            csrf: "token".to_owned(),
        };
        let head = "a".repeat(64);
        let previous = "b".repeat(64);
        let page = analytics_page(
            Locale::En,
            &i18n,
            &assets,
            &view(Some(head.clone()), Some(previous.clone())),
        )
        .into_string();
        assert!(page.contains("action=\"/creators/falling-cube/rollback\""));
        assert!(page.contains("name=\"csrf_token\" value=\"token\""));
        assert!(
            page.contains(&format!("name=\"expected\" value=\"{head}\"")),
            "the form carries the full head, not the short one the page shows"
        );

        let nothing_to_undo =
            analytics_page(Locale::En, &i18n, &assets, &view(Some(head), None)).into_string();
        assert!(
            !nothing_to_undo.contains("action=\"/creators/falling-cube/rollback\""),
            "a first head has nothing to roll back to, so the page offers no form"
        );
        assert!(nothing_to_undo.contains("replaced nothing"));
    }

    fn detail(servers: Section) -> GameDetailView {
        GameDetailView {
            number: 1,
            handle: "falling-cube".to_owned(),
            owner: None,
            hidden: false,
            published: None,
            created: "2026-11-01".to_owned(),
            bytes: "0".to_owned(),
            documents: Vec::new(),
            playable: false,
            launch: None,
            servers,
            join: JoinView::default(),
        }
    }

    #[test]
    fn the_game_page_renders_one_honest_sentence_per_servers_state() {
        let (_directory, store) = fixture();
        let assets = AssetUrls::from_store(&store).unwrap();
        let i18n = I18n::builtin("en", false).unwrap();
        let page_for = |servers: Section| {
            game_detail_page(Locale::En, &i18n, &assets, &detail(servers)).into_string()
        };

        let client = page_for(section(
            Hosting::Client,
            Visibility::Listed,
            Answer::NoDirectory,
        ));
        assert!(client.contains("Play on this PC"));
        assert!(!client.contains("No servers online"));

        let none = page_for(section(
            Hosting::Dedicated,
            Visibility::Listed,
            Answer::Page(Page::default()),
        ));
        assert!(none.contains("No servers online"));

        // The fifth state is the one this whole module exists for: a fetch that did not answer must not read as an
        // empty world, and the machine word in the attribute is what a drill asserts instead of prose.
        let silent = page_for(section(
            Hosting::Dedicated,
            Visibility::Listed,
            Answer::Unanswered("timeout"),
        ));
        assert!(silent.contains("did not answer"));
        assert!(!silent.contains("No servers online"));
        assert!(silent.contains("data-reason=\"timeout\""));
        assert_ne!(silent, none);

        let unpublished = page_for(section(
            Hosting::Dedicated,
            Visibility::Listed,
            Answer::NoDirectory,
        ));
        assert!(unpublished.contains("has not published a directory"));
        assert!(!unpublished.contains("did not answer"));

        let hidden = page_for(section(
            Hosting::Client,
            Visibility::Unlisted,
            Answer::NoDirectory,
        ));
        assert!(hidden.contains("Servers are hidden"));
        assert!(!hidden.contains("Play on this PC"));

        let rows = page_for(section(
            Hosting::Dedicated,
            Visibility::Listed,
            Answer::Page(Page {
                rows: vec![Row {
                    region: "eu".to_owned(),
                    occupied: 2,
                    capacity: 8,
                    age_ms: 3_000,
                    token: "d:7".to_owned(),
                }],
                live: 1,
                next_cursor: None,
            }),
        ));
        assert!(rows.contains("<td>eu</td>"));
        assert!(rows.contains("2 of 8"));
        assert!(rows.contains("3 s ago"));
        assert!(rows.contains("reported by the host"));
    }

    #[test]
    fn welcome_date_entry_is_wired_to_the_space_helper() {
        let (_directory, store) = fixture();
        let assets = AssetUrls::from_store(&store).unwrap();
        let i18n = I18n::builtin("en", false).unwrap();
        let page = welcome_page(
            Locale::En,
            &i18n,
            &assets,
            WelcomePage {
                csrf: "csrf",
                handle: "buffy",
                display_name: "Buffy",
                birth_month: "03",
                birth_day: "27",
                birth_year: "2004",
                message: None,
                field: None,
            },
        )
        .into_string();
        let month = page.find("id=\"welcome-dob-month\"").unwrap();
        let day = page.find("id=\"welcome-dob-day\"").unwrap();
        let year = page.find("id=\"welcome-dob-year\"").unwrap();
        assert!(month < day && day < year, "date segments are out of order");
        assert!(page.contains("date-entry.js"), "date helper is not loaded");
    }

    #[test]
    // One page, one list of what it must contain.
    #[allow(clippy::too_many_lines)]
    fn f19_home_page_stays_within_budget() {
        let (_directory, store) = fixture();
        let assets = AssetUrls::from_store(&store).unwrap();
        let i18n = I18n::builtin("en", false).unwrap();
        let view = HomeView {
            friends: vec![FriendRow {
                account: "0b5f2b7e-0000-0000-0000-000000000000".to_owned(),
                handle: "moon".to_owned(),
                display_name: "Moon".to_owned(),
                user_number: "7".to_owned(),
            }],
            signed_in: true,
            ..HomeView::default()
        };
        let page = home_page(Locale::En, &i18n, &assets, &view).into_string();
        assert!(page.len() < 100_000);
        assert!(page.starts_with("<!DOCTYPE html>"));
        assert!(page.contains("lang=\"en\""));
        assert!(page.contains("dir=\"ltr\""));
        assert!(page.contains("<header class=\"topbar\""));
        assert!(page.contains("<aside class=\"rail\""));
        assert!(page.contains("<main id=\"main\""));
        assert!(page.contains("<div class=\"main__inner\">"));
        assert!(page.contains("aria-current=\"page\""));
        assert!(page.contains("class=\"primary__link\" href=\"/market\""));
        assert!(page.contains("class=\"brand\" href=\"/home\""));
        assert!(page.contains("class=\"rail__link\" href=\"/home\" aria-current=\"page\""));
        assert_account_links(&page);
        assert!(page.contains("id=\"welcome-heading\""));
        assert!(
            page.find("id=\"welcome-heading\"").unwrap()
                < page.find("id=\"favourites-heading\"").unwrap()
        );
        assert_eq!(page.matches("class=\"support-card__heart ").count(), 3);
        assert!(page.contains(
            "https://discord.gg/UF79bfXVN\" target=\"_blank\" rel=\"noopener noreferrer\""
        ));
        assert!(page.contains("hosted_button_id=QK29CCSAUN82A"));
        assert!(page.contains("Help us grow!"));
        assert!(page.contains("Support on PayPal"));
        assert!(page.contains("class=\"support-card__art\""));
        assert!(page.contains("\u{00a9} 2026 Decay. All rights reserved."));
        assert!(!page.contains("href=\"#\""));
        assert!(page.contains("<script src=\"/assets/"));
        assert!(page.contains("/carousel.js\""));
        assert!(page.contains(" id=\"favourites-heading\""));
        assert!(page.contains("class=\"section-heading__link\" href=\"/discover/favourites\""));
        assert!(!page.contains("Previous favourite games"));
        assert!(
            page.find("id=\"favourites-heading\"").unwrap()
                < page.find("id=\"friends-heading\"").unwrap()
        );
        assert!(page.contains(" id=\"friends-heading\""));
        assert!(page.contains("class=\"section-heading__link\" href=\"/friends\""));
        assert_eq!(page.matches("class=\"friend\"").count(), 1);
        assert!(page.contains("href=\"/users/7/moon\""));
        assert!(page.contains("class=\"friend__name\">Moon</span>"));
        assert!(!page.contains("Display Name"));
        assert!(!page.contains("href=\"/friends/requests\""));
        assert!(
            page.find("id=\"friends-heading\"").unwrap()
                < page.find("id=\"recent-heading\"").unwrap()
        );
        assert!(page.contains(" id=\"recent-heading\""));
        assert!(page.contains("class=\"section-heading__link\" href=\"/market?sort=recent\""));
        assert!(!page.contains("recommended-heading"));
        assert!(!page.contains("class=\"game-card\""));
        assert!(!page.contains("class=\"carousel__rail\""));
        assert!(page.contains("No favourites yet."));
        assert!(!page.contains("placeholder-game-name"));
        assert!(!page.contains("<script>"));
        assert!(!page.contains("onclick="));
        assert!(!page.contains("http://"));
        // Home links out only to the two support destinations; every other URL stays on this origin.
        let internal = page.replace(DISCORD_INVITE, "").replace(PAYPAL_DONATE, "");
        assert!(!internal.contains("https://"));
        assert!(!page.contains("[nav."));
        assert!(!page.contains("[rail."));
        assert!(!page.contains("[footer."));
    }

    #[test]
    fn g5_a_game_page_plays_from_the_button_with_nothing_in_between() {
        let (_directory, store) = fixture();
        let assets = AssetUrls::from_store(&store).unwrap();
        let i18n = I18n::builtin("en", false).unwrap();
        let view = GameDetailView {
            number: 1,
            handle: "moon".to_owned(),
            owner: None,
            hidden: false,
            published: None,
            created: "2026-12-01".to_owned(),
            bytes: "0".to_owned(),
            documents: Vec::new(),
            playable: true,
            launch: Some(
                "decay://join?code=abcdefghijklmnopqrstuvwxyz0123456789ABCDEFG".to_owned(),
            ),
            servers: section(Hosting::Client, Visibility::Listed, Answer::NoDirectory),
            join: JoinView::default(),
        };
        let page = game_detail_page(Locale::En, &i18n, &assets, &view).into_string();
        // The button is the link. A form here would send the click to another address, which is the page a player
        // had to read before the launcher opened.
        assert!(page.contains("class=\"button\" href=\"decay://join?code="));
        assert!(page.contains(">Play<"));
        assert!(!page.contains("/play"), "there is no play route to post to");
        assert!(!page.contains("Launch code"));
        assert!(!page.contains("[games."), "every key resolved");

        // Signed out there is no link to offer, because a code belongs to an account.
        let signed_out = GameDetailView {
            launch: None,
            ..view
        };
        let page = game_detail_page(Locale::En, &i18n, &assets, &signed_out).into_string();
        assert!(page.contains("Sign in to open this in the launcher"));
        assert!(!page.contains("decay://"));
    }

    #[test]
    fn f19_the_character_editor_is_a_server_rendered_form() {
        let (_directory, store) = fixture();
        let assets = AssetUrls::from_store(&store).unwrap();
        let i18n = I18n::builtin("en", false).unwrap();
        let view = CharacterView {
            csrf: Some("token".to_owned()),
            body: "a490f43d-da33-5de0-b034-77db16c78a71@1".to_owned(),
            bodies: vec![CharacterBody {
                value: "a490f43d-da33-5de0-b034-77db16c78a71@1".to_owned(),
                label: "Body A".to_owned(),
            }],
            fit: vec![("height".to_owned(), 1_020)],
            tint: vec![("skin".to_owned(), "#e0b090".to_owned())],
            wardrobe: vec![CharacterSlot {
                channel: "shirt".to_owned(),
                options: vec![CharacterBody {
                    value: "706a3366-26a6-58ac-9dd7-b823c28b5a15@1".to_owned(),
                    label: "Plain Tee".to_owned(),
                }],
                worn: String::new(),
                adjust: String::new(),
                side: "both".to_owned(),
            }],
            presets: vec![CharacterPreset {
                id: "6f1d2a54-0000-4000-8000-000000000001".to_owned(),
                name: "Weekend".to_owned(),
            }],
            revisions: vec![CharacterRevision { revision: 2 }],
            revision: 3,
            message: None,
            saved: false,
        };
        let page = character_editor_page(Locale::En, &i18n, &assets, &view).into_string();
        assert!(page.contains("method=\"post\" action=\"/character\""));
        assert!(page.contains("name=\"csrf_token\""));
        assert!(page.contains("name=\"expected_revision\" value=\"3\""));
        assert!(page.contains("name=\"fit.height\""));
        assert!(page.contains("value=\"1020\""));
        assert!(page.contains("name=\"tint.skin\""));
        assert!(page.contains("value=\"#e0b090\""));
        assert!(page.contains("name=\"slot.shirt\""));
        assert!(page.contains("Plain Tee"));
        assert!(
            page.contains(
                "action=\"/character/presets/6f1d2a54-0000-4000-8000-000000000001/apply\""
            )
        );
        assert!(
            page.contains(
                "action=\"/character/presets/6f1d2a54-0000-4000-8000-000000000001/delete\""
            )
        );
        assert!(page.contains("action=\"/character/revisions/2/restore\""));
        assert!(page.contains("name=\"name\""));
        assert!(page.contains("selected"));
        assert!(!page.contains("<script>"));
        assert!(!page.contains("onclick="));
    }

    #[test]
    fn f19_the_character_viewer_is_one_module_on_the_signed_in_page() {
        let (_directory, store) = fixture();
        let mut assets = AssetUrls::from_store(&store).unwrap();
        assets.avatar_js = Some("/static/avatar/avatar.js".to_owned());
        assets.body_a_glb = Some("/static/a/models/body_a.glb".to_owned());
        assets.body_b_glb = Some("/static/b/models/body_b.glb".to_owned());
        let i18n = I18n::builtin("en", false).unwrap();
        let view = CharacterView {
            csrf: Some("token".to_owned()),
            body: "a490f43d-da33-5de0-b034-77db16c78a71@1".to_owned(),
            bodies: vec![
                CharacterBody {
                    value: "a490f43d-da33-5de0-b034-77db16c78a71@1".to_owned(),
                    label: "Body A".to_owned(),
                },
                CharacterBody {
                    value: "b490f43d-da33-5de0-b034-77db16c78a71@1".to_owned(),
                    label: "Body B".to_owned(),
                },
            ],
            fit: Vec::new(),
            tint: Vec::new(),
            wardrobe: Vec::new(),
            presets: Vec::new(),
            revisions: Vec::new(),
            revision: 1,
            message: None,
            saved: false,
        };
        let page = character_editor_page(Locale::En, &i18n, &assets, &view).into_string();
        assert!(page.contains("class=\"character__viewer\""));
        assert!(page.contains("id=\"character-preview\""));
        assert!(page.contains("type=\"module\" src=\"/static/avatar/avatar.js\""));
        assert!(page.contains("data-model-a=\"/static/a/models/body_a.glb\""));
        assert!(page.contains("data-model-b=\"/static/b/models/body_b.glb\""));
        // The island is told which pieces to draw; a deployment without preview bundles emits the attributes empty,
        // which the island reads as "draw the body alone" rather than as a failure.
        assert!(page.contains("data-garments-a="));
        assert!(page.contains("data-garments-b="));
        assert!(!page.contains("<script>alert"));
        assert_eq!(page.matches("id=\"character-preview\"").count(), 1);

        let signed_out = CharacterView {
            csrf: None,
            bodies: view.bodies.clone(),
            ..view
        };
        let page = character_editor_page(Locale::En, &i18n, &assets, &signed_out).into_string();
        assert!(!page.contains("character__viewer"));
        assert!(!page.contains("avatar.js"));
    }

    #[test]
    fn f19_home_friends_are_real_rows_or_a_sentence() {
        let i18n = I18n::builtin("en", false).unwrap();
        let row = FriendRow {
            account: "0b5f2b7e-0000-0000-0000-000000000000".to_owned(),
            handle: "moon".to_owned(),
            display_name: "Moon".to_owned(),
            user_number: "7".to_owned(),
        };
        let signed_in = HomeView {
            friends: vec![row],
            signed_in: true,
            ..HomeView::default()
        };
        let markup = friends_section(Locale::En, &i18n, &signed_in).into_string();
        assert_eq!(markup.matches("class=\"friend\"").count(), 1);
        assert!(markup.contains("href=\"/users/7/moon\""));
        assert!(markup.contains(">Moon</span>"));
        assert!(!markup.contains("Display Name"));
        assert!(!markup.contains("href=\"/friends/requests\""));

        let signed_out = friends_section(Locale::En, &i18n, &HomeView::default()).into_string();
        assert!(!signed_out.contains("class=\"friend\""));
        assert!(signed_out.contains("Sign in to see the people you have added."));

        let requesting = HomeView {
            signed_in: true,
            has_requests: true,
            ..HomeView::default()
        };
        let markup = friends_section(Locale::En, &i18n, &requesting).into_string();
        assert!(markup.contains("href=\"/friends/requests\""));
        assert!(markup.contains("No friends yet."));
        // A waiting request is a row of its own, marked so the enhancer can reserve the last slot for it, even when
        // there is no friend to sit beside it.
        assert!(markup.contains("data-friends-request"));
        assert_eq!(markup.matches("class=\"friends__item\"").count(), 1);
    }

    fn profile_pages() -> (String, String) {
        let (_directory, store) = fixture();
        let assets = AssetUrls::from_store(&store).unwrap();
        let i18n = I18n::builtin("en", false).unwrap();
        let own = profile_page(
            Locale::En,
            &i18n,
            &assets,
            1,
            "Moon",
            "moon",
            true,
            &ProfileStats {
                friends: 3,
                mutual: None,
                followers: 2,
                following: 1,
                presence: ProfilePresence::default(),
            },
            &ProfileActions {
                relationship: ProfileRelationship::SelfProfile,
                ..ProfileActions::default()
            },
            &ProfileDesign::default(),
            None,
            ProfileTab::About,
        )
        .into_string();
        let other = profile_page(
            Locale::En,
            &i18n,
            &assets,
            2,
            "Moon",
            "moon",
            false,
            &ProfileStats {
                friends: 5,
                mutual: Some(2),
                followers: 7,
                following: 3,
                presence: ProfilePresence::Playing,
            },
            &ProfileActions {
                relationship: ProfileRelationship::Stranger,
                csrf: Some("token".to_owned()),
                ..ProfileActions::default()
            },
            &ProfileDesign::default(),
            None,
            ProfileTab::About,
        )
        .into_string();
        (own, other)
    }

    #[test]
    fn profile_page_shares_the_shell() {
        let (own, other) = profile_pages();
        for page in [&own, &other] {
            assert!(page.contains("class=\"profile\""));
            assert!(page.contains("class=\"profile__banner\""));
            assert!(page.contains("class=\"profile__name\" id=\"profile-name\">Moon</h1>"));
            assert!(page.contains("class=\"profile__handle\">@moon</p>"));
            assert!(page.contains("href=\"?tab=about\" aria-current=\"page\""));
            assert!(page.contains("href=\"?tab=design\""));
            assert!(page.contains("class=\"profile__stats\""));
            assert!(page.contains("class=\"profile__stat\""));
            assert!(page.contains(" Friends</button>"));
            assert!(!page.contains("Mutual Followers"));
            assert!(page.contains("class=\"profile__bio\" aria-label=\"Bio\""));
            assert!(page.find("profile__bio").unwrap() < page.find("profile__tabs").unwrap());
            assert!(page.contains("data-bio-toolbar"));
            assert!(page.contains("data-bio-text"));
            assert!(page.contains("data-bio-command=\"bold\""));
            assert!(page.contains("data-bio-command=\"italic\""));
            assert!(page.contains("data-bio-command=\"underline\""));
            assert!(page.contains("data-bio-command=\"strikeThrough\""));
            assert!(page.contains("data-bio-command=\"insertUnorderedList\""));
            assert!(page.contains("data-bio-command=\"insertOrderedList\""));
            assert!(page.contains("data-bio-align=\"center\""));
            assert!(page.contains("data-bio-font-picker"));
            assert!(page.contains("data-bio-font=\"roboto\""));
            assert!(page.contains(">JetBrains Mono<"));
            assert!(page.contains(">Atkinson Hyperlegible<"));
            assert_eq!(page.matches("data-bio-font-key=").count(), 8);
            assert!(!page.contains("profile__bio-font-note"));
            assert!(!page.contains(">Default<"));
            assert!(page.contains("contenteditable=\"false\""));
            assert!(page.contains("data-placeholder=\"No bio yet.\""));
            assert!(page.contains("0 / 300"));
            assert!(!page.contains("This is your profile."));
            assert!(!page.contains("This is another user's profile."));
        }
    }

    #[test]
    fn profile_page_varies_the_actions() {
        let (own, other) = profile_pages();
        assert!(own.contains(">Edit<"));
        assert!(own.contains("data-profile-edit"));
        assert!(own.contains("data-confirm-label=\"Confirm\""));
        assert!(own.contains("aria-controls=\"profile-bio-editor\""));
        // The bio editor is a contenteditable textbox. Without the role, axe reports
        // `aria-prohibited-attr` on the `aria-label` that names it (F15 row 11, browser lane).
        assert!(own.contains("role=\"textbox\""));
        assert!(own.contains("aria-multiline=\"true\""));
        assert!(!other.contains("data-profile-edit"));
        assert!(!other.contains("data-confirm-label"));
        assert!(!own.contains("popovertarget=\"profile-actions\""));
        assert!(!own.contains("data-profile-action"));
        assert_eq!(own.matches("class=\"profile__edit\"").count(), 2);
        assert!(own.contains("popovertarget=\"profile-display-name-prompt\""));
        assert!(own.contains("popovertarget=\"profile-username-prompt\""));
        assert!(own.contains("role=\"dialog\""));
        assert_eq!(own.matches("popovertargetaction=\"hide\"").count(), 4);
        assert!(!own.contains("profile-country"));
        assert!(!own.contains("profile-age-band"));
        assert!(!own.contains("United States"));
        assert!(!own.contains("18+"));
        assert!(!other.contains("profile-display-name-prompt"));
        assert!(!other.contains("profile-username-prompt"));
        assert!(other.contains("method=\"post\" action=\"/friends/request\""));
        assert!(other.contains("method=\"post\" action=\"/users/follow\""));
        assert!(other.contains(">Friend</button>"));
        assert!(other.contains(">Follow</button>"));
        assert!(other.contains("name=\"csrf_token\" value=\"token\""));
        assert!(!other.contains(">Message<"));
        assert!(own.contains("href=\"/users/me\" aria-current=\"page\""));
        assert!(other.contains("href=\"/users/me\" aria-current=\"page\""));
    }

    #[test]
    fn profile_tab_selects_the_requested_panel() {
        assert_eq!(ProfileTab::from_query(None), ProfileTab::About);
        assert_eq!(ProfileTab::from_query(Some("about")), ProfileTab::About);
        assert_eq!(ProfileTab::from_query(Some("design")), ProfileTab::Design);
        assert_eq!(ProfileTab::from_query(Some("unknown")), ProfileTab::About);

        let (_directory, store) = fixture();
        let assets = AssetUrls::from_store(&store).unwrap();
        let i18n = I18n::builtin("en", false).unwrap();
        let page = profile_page(
            Locale::En,
            &i18n,
            &assets,
            1,
            "Moon",
            "moon",
            true,
            &ProfileStats::default(),
            &ProfileActions {
                relationship: ProfileRelationship::SelfProfile,
                ..ProfileActions::default()
            },
            &ProfileDesign::default(),
            None,
            ProfileTab::Design,
        )
        .into_string();
        assert!(page.contains("href=\"?tab=design\" aria-current=\"page\""));
        assert!(!page.contains("href=\"?tab=about\" aria-current=\"page\""));
        assert!(
            page.contains("No published assets yet."),
            "an empty design tab says so rather than leaving a blank panel"
        );
    }

    #[test]
    fn profile_page_shows_the_accounts_chosen_names() {
        let (_directory, store) = fixture();
        let assets = AssetUrls::from_store(&store).unwrap();
        let i18n = I18n::builtin("en", false).unwrap();
        let page = profile_page(
            Locale::En,
            &i18n,
            &assets,
            1,
            "Different Name",
            "different-name",
            true,
            &ProfileStats::default(),
            &ProfileActions {
                relationship: ProfileRelationship::SelfProfile,
                ..ProfileActions::default()
            },
            &ProfileDesign::default(),
            None,
            ProfileTab::About,
        )
        .into_string();
        assert!(page.contains("class=\"profile__handle\">@different-name</p>"));
        assert!(page.contains("class=\"profile__name\" id=\"profile-name\">Different Name</h1>"));
    }

    #[test]
    fn an_adjusted_piece_shows_its_numbers() {
        let i18n = I18n::builtin("en", false).unwrap();
        let page = wardrobe_fieldset(
            Locale::En,
            &i18n,
            &[CharacterSlot {
                channel: "hat".to_owned(),
                options: Vec::new(),
                worn: "a490f43d-da33-5de0-b034-77db16c78a71@1".to_owned(),
                adjust: "0,20,0,0,45,0,1100".to_owned(),
                side: "l".to_owned(),
            }],
        )
        .into_string();
        assert!(page.contains("name=\"adjust.hat\""));
        assert!(page.contains("name=\"side.hat\""));
        assert!(
            page.contains("name=\"side.hat\" value=\"l\" checked"),
            "the stored side is the one checked"
        );
        assert!(page.contains("value=\"0,20,0,0,45,0,1100\""));
    }

    #[test]
    fn profile_draws_the_look_it_is_given() {
        let (_directory, store) = fixture();
        let mut assets = AssetUrls::from_store(&store).unwrap();
        assets.avatar_js = Some("/static/avatar/avatar.js".to_owned());
        assets.body_a_glb = Some("models/body_a.glb".to_owned());
        assets.body_b_glb = Some("models/body_b.glb".to_owned());
        let i18n = I18n::builtin("en", false).unwrap();
        let stage = AvatarStage {
            body: "a490f43d-da33-5de0-b034-77db16c78a71@1".to_owned(),
            bodies: vec![
                CharacterBody {
                    value: "a490f43d-da33-5de0-b034-77db16c78a71@1".to_owned(),
                    label: "Body A".to_owned(),
                },
                CharacterBody {
                    value: "706a3366-26a6-58ac-9dd7-b823c28b5a15@1".to_owned(),
                    label: "Body B".to_owned(),
                },
            ],
            garments_a: "models/wardrobe/tee_a.glb".to_owned(),
            garments_b: "models/wardrobe/tee_b.glb".to_owned(),
            adjusts: "0,10,0,0,30,0,1050".to_owned(),
        };
        let page = profile_page(
            Locale::En,
            &i18n,
            &assets,
            1,
            "Moon",
            "moon",
            false,
            &ProfileStats::default(),
            &ProfileActions::default(),
            &ProfileDesign::default(),
            Some(&stage),
            ProfileTab::About,
        )
        .into_string();
        assert!(page.contains("id=\"character-preview\""));
        assert!(page.contains("data-garments-a=\"models/wardrobe/tee_a.glb\""));
        assert!(page.contains("data-adjusts=\"0,10,0,0,30,0,1050\""));
        assert!(page.contains("src=\"/static/avatar/avatar.js\""));

        let bare = profile_page(
            Locale::En,
            &i18n,
            &assets,
            1,
            "Moon",
            "moon",
            false,
            &ProfileStats::default(),
            &ProfileActions::default(),
            &ProfileDesign::default(),
            None,
            ProfileTab::About,
        )
        .into_string();
        assert!(
            !bare.contains("character-preview"),
            "an account with no look gets no empty stage"
        );
    }

    #[test]
    fn profile_stats_show_only_real_numbers() {
        let (_directory, store) = fixture();
        let assets = AssetUrls::from_store(&store).unwrap();
        let i18n = I18n::builtin("en", false).unwrap();
        let page = profile_page(
            Locale::En,
            &i18n,
            &assets,
            1,
            "Moon",
            "moon",
            false,
            &ProfileStats {
                friends: 12,
                mutual: Some(4),
                followers: 30,
                following: 2,
                presence: ProfilePresence::default(),
            },
            &ProfileActions::default(),
            &ProfileDesign::default(),
            None,
            ProfileTab::About,
        )
        .into_string();
        assert!(page.contains(">12 Friends</button>"));
        assert!(page.contains(">4 Mutual Friends</button>"));
        assert!(page.contains(">30 Followers</button>"));
        assert!(page.contains(">2 Following</button>"));

        let playing = profile_page(
            Locale::En,
            &i18n,
            &assets,
            2,
            "Moon",
            "moon",
            false,
            &ProfileStats {
                friends: 0,
                mutual: None,
                followers: 0,
                following: 0,
                presence: ProfilePresence::Playing,
            },
            &ProfileActions::default(),
            &ProfileDesign::default(),
            None,
            ProfileTab::About,
        )
        .into_string();
        assert!(
            playing.contains("Playing right now"),
            "a profile with a live play session says so"
        );

        let own = profile_page(
            Locale::En,
            &i18n,
            &assets,
            1,
            "Moon",
            "moon",
            true,
            &ProfileStats::default(),
            &ProfileActions {
                relationship: ProfileRelationship::SelfProfile,
                ..ProfileActions::default()
            },
            &ProfileDesign::default(),
            None,
            ProfileTab::About,
        )
        .into_string();
        assert!(!own.contains("Mutual Friends"));
        assert!(own.contains(">0 Friends</button>"));
    }

    #[test]
    fn error_page_keeps_current_navigation_for_requested_path() {
        let (_directory, store) = fixture();
        let assets = AssetUrls::from_store(&store).unwrap();
        let i18n = I18n::builtin("en", false).unwrap();
        let page = error_page(
            Locale::En,
            &i18n,
            &assets,
            Some("/users/1/moon"),
            "error.not_found.title",
            "error.not_found.body",
        )
        .into_string();
        assert!(page.contains("href=\"/users/me\" aria-current=\"page\""));
        assert!(page.contains("Uhm, this is awkward"));
        assert!(page.contains("We can't find the page you're looking for."));
        assert!(page.contains("not-found__art"));
        assert!(!page.contains("HTTP 404"));
    }

    #[test]
    fn error_page_has_no_current_navigation_for_unknown_path() {
        let (_directory, store) = fixture();
        let assets = AssetUrls::from_store(&store).unwrap();
        let i18n = I18n::builtin("en", false).unwrap();
        let page = error_page(
            Locale::En,
            &i18n,
            &assets,
            None,
            "error.not_found.title",
            "error.not_found.body",
        )
        .into_string();
        assert!(!page.contains("aria-current=\"page\""));
        assert!(page.contains("Uhm, this is awkward"));
        assert!(page.contains("We can't find the page you're looking for."));
        assert!(page.contains("not-found__art"));
        assert!(!page.contains("HTTP 404"));
    }

    #[test]
    fn settings_page_lists_sessions_and_never_shows_the_account_id() {
        let (_directory, store) = fixture();
        let assets = AssetUrls::from_store(&store).unwrap();
        let i18n = I18n::builtin("en", false).unwrap();
        let view = SettingsView {
            handle: Some("<script>".to_owned()),
            sessions: vec![
                SettingsSession {
                    kind: SettingsSessionKind::Web,
                    created: "2026-11-22".to_owned(),
                    current: true,
                    id: None,
                },
                SettingsSession {
                    kind: SettingsSessionKind::Device,
                    created: "2026-11-21".to_owned(),
                    current: false,
                    id: Some("00000000-0000-0000-0000-000000000000".to_owned()),
                },
            ],
            has_password: true,
            csrf: "token".to_owned(),
            delete_message: None,
            usage: SettingsUsage {
                assets: 4,
                asset_bytes: 8_192,
                games: 2,
                objects: 17,
                committed: 40_960,
                reserved: 1_024,
            },
        };
        let page = settings_page(Locale::En, &i18n, &assets, &view).into_string();
        assert!(page.contains("id=\"settings-panel-account\""));
        assert!(page.contains("id=\"settings-panel-security\""));
        assert!(page.contains("id=\"settings-panel-danger\""));
        assert!(!page.contains("settings-panel-storage"));
        assert!(!page.contains("settings-panel-sessions"));
        assert!(page.contains("Active sessions"));
        assert!(page.contains("Editor / player"));
        assert!(page.contains("Published assets"));
        assert!(
            page.contains("4 assets, 8192 bytes"),
            "settings names the assets the account actually published"
        );
        assert!(page.contains("Stored documents"));
        assert!(page.contains("1024 bytes"));
        assert!(page.contains("This browser"));
        assert!(page.contains("method=\"post\" action=\"/settings/delete\""));
        assert!(page.contains("name=\"confirm\""));
        assert!(page.contains("Type delete to confirm"));
        assert!(page.contains("type=\"radio\" name=\"settings-section\""));
        assert!(page.contains("name=\"csrf_token\" value=\"token\""));
        assert!(page.contains("/settings/devices/revoke"));
        assert!(page.contains("href=\"/settings/export\""));
        assert!(page.contains("Download your data"));
        assert!(page.contains("/settings/signout-all"));
        assert!(
            page.contains("href=\"/settings/security\""),
            "an account that has a password keeps the form that changes it"
        );
        assert!(
            !page.contains("href=\"/settings/delete\""),
            "erasure is a form in settings, not a separate page"
        );
        assert!(
            !page.contains("acct_"),
            "the internal account id stays internal"
        );
        assert!(
            !page.contains("<script>"),
            "a handle never reaches the page that lists editable things"
        );

        let empty = SettingsView {
            handle: None,
            sessions: Vec::new(),
            has_password: false,
            csrf: "token".to_owned(),
            delete_message: None,
            usage: SettingsUsage::default(),
        };
        let page = settings_page(Locale::En, &i18n, &assets, &empty).into_string();
        assert!(page.contains("No active sessions."));
        assert!(
            page.contains("This account signs in through a connected provider"),
            "an account without a password is told why there is no password form"
        );
        assert!(
            !page.contains("href=\"/settings/security\""),
            "a form that cannot succeed is not offered"
        );
        assert!(!page.contains("acct_"));
    }

    #[test]
    fn device_page_asks_with_a_token_and_escapes_the_claim() {
        let (_directory, store) = fixture();
        let assets = AssetUrls::from_store(&store).unwrap();
        let i18n = I18n::builtin("en", false).unwrap();
        let page = device_page(
            Locale::En,
            &i18n,
            &assets,
            DevicePage {
                done: false,
                csrf: Some("token"),
                view: Some(DeviceView {
                    name: "<script>alert(1)</script>",
                    platform: "windows",
                    age_secs: 12,
                }),
                message: None,
                code: "ABCD-EFGH",
            },
        )
        .into_string();
        assert!(page.contains("name=\"csrf_token\" value=\"token\""));
        assert!(page.contains("value=\"ABCD-EFGH\""));
        assert!(page.contains("Approve this editor"));
        assert!(!page.contains("<script>alert(1)</script>"));
        assert!(page.contains("&lt;script&gt;"));

        let done = device_page(
            Locale::En,
            &i18n,
            &assets,
            DevicePage {
                done: true,
                csrf: None,
                view: None,
                message: Some("Editor connected"),
                code: "",
            },
        )
        .into_string();
        assert!(done.contains("Editor connected"));
        assert!(!done.contains("name=\"user_code\""));
        assert!(!done.contains("name=\"csrf_token\""));
    }

    #[test]
    fn settings_erase_panel_is_an_inline_form_and_says_what_stays() {
        let (_directory, store) = fixture();
        let assets = AssetUrls::from_store(&store).unwrap();
        let i18n = I18n::builtin("en", false).unwrap();
        let view = SettingsView {
            handle: Some("moon".to_owned()),
            sessions: Vec::new(),
            has_password: false,
            csrf: "token".to_owned(),
            delete_message: Some("Type delete exactly to confirm.".to_owned()),
            usage: SettingsUsage::default(),
        };
        let page = settings_page(Locale::En, &i18n, &assets, &view).into_string();
        assert!(page.contains("method=\"post\" action=\"/settings/delete\""));
        assert!(page.contains("name=\"csrf_token\" value=\"token\""));
        assert!(page.contains("name=\"confirm\""));
        assert!(page.contains("Type delete to confirm"));
        assert!(page.contains("Type delete exactly to confirm."));
        assert!(page.contains("Signed in as @moon"));
        assert!(
            page.contains("The audit log keeps one entry"),
            "the panel says what erasure cannot remove"
        );
        assert!(!page.contains("Account erased"));
    }

    #[test]
    fn csrf_field_escapes_values() {
        let markup = csrf_field("\"><script>alert(1)</script>").into_string();
        assert!(!markup.contains("<script>"));
        assert!(markup.contains("&quot;"));
    }

    #[test]
    fn market_pages_name_their_owners_and_versions() {
        let (_directory, store) = fixture();
        let assets = AssetUrls::from_store(&store).unwrap();
        let i18n = I18n::builtin("en", false).unwrap();
        let list = market_page(
            Locale::En,
            &i18n,
            &assets,
            &MarketPageView {
                kind: Some("hair".to_owned()),
                query: Some("wool".to_owned()),
                kinds: vec!["hair".to_owned(), "shirt".to_owned()],
                cards: vec![MarketCard {
                    href: "/market/00000000-0000-0000-0000-000000000000".to_owned(),
                    title: "Wool Cap".to_owned(),
                    kind: "hair".to_owned(),
                    owner: Some(MarketOwner {
                        name: "Moon".to_owned(),
                        href: Some("/users/1/moon".to_owned()),
                    }),
                    license: License::Commercial,
                    version: 3,
                    price: Some(250),
                }],
                next: Some("/market?cursor=wool-cap:x".to_owned()),
                recent: false,
            },
        )
        .into_string();
        assert!(list.contains("Showing only hair"));
        assert!(list.contains("Results for \u{201c}wool\u{201d}"));
        assert!(list.contains("name=\"q\" value=\"wool\""));
        assert!(
            list.contains("href=\"/market?kind=hair\" aria-current=\"page\""),
            "the kinds come from the assets that exist and the current one is marked"
        );
        assert!(list.contains("href=\"/market?kind=shirt\""));
        assert!(list.contains(">All<"));
        assert!(list.contains("Wool Cap"));
        assert!(list.contains("href=\"/users/1/moon\""));
        assert!(list.contains("Commercial licence"));
        assert!(list.contains("250 Debucks"));
        assert!(list.contains("Next page"));

        let empty =
            market_page(Locale::En, &i18n, &assets, &MarketPageView::default()).into_string();
        assert!(empty.contains("Nothing is published yet."));
    }

    #[test]
    fn an_asset_page_draws_the_piece_it_belongs_to() {
        let (_directory, store) = fixture();
        let mut assets = AssetUrls::from_store(&store).unwrap();
        assets.avatar_js = Some("/static/avatar/avatar.js".to_owned());
        assets.body_a_glb = Some("models/body_a.glb".to_owned());
        assets.body_b_glb = Some("models/body_b.glb".to_owned());
        let i18n = I18n::builtin("en", false).unwrap();
        let page = asset_page(
            Locale::En,
            &i18n,
            &assets,
            &AssetView {
                title: "Plain Tee".to_owned(),
                kind: "shirt".to_owned(),
                slug: "plain-tee".to_owned(),
                id: "706a3366-26a6-58ac-9dd7-b823c28b5a15".to_owned(),
                owner: None,
                license: License::Personal,
                custody: Custody::Platform,
                moderation: Moderation::Visible,
                price: None,
                created: "2026-11-24".to_owned(),
                updated: "2026-11-24".to_owned(),
                versions: Vec::new(),
                favourite: None,
                wear: None,
                preview: Some(AvatarStage {
                    body: "a490f43d-da33-5de0-b034-77db16c78a71@1".to_owned(),
                    bodies: vec![CharacterBody {
                        value: "a490f43d-da33-5de0-b034-77db16c78a71@1".to_owned(),
                        label: "Body A".to_owned(),
                    }],
                    garments_a: "models/wardrobe/tee_a.glb".to_owned(),
                    garments_b: "models/wardrobe/tee_b.glb".to_owned(),
                    adjusts: "-".to_owned(),
                }),
                channel: Some("shirt".to_owned()),
                worn_by_viewer: Some(AssetWear {
                    channel: "shirt".to_owned(),
                    adjusted: true,
                }),
                contract: None,
                fit: Vec::new(),
                dependencies: Vec::new(),
            },
        )
        .into_string();
        assert!(page.contains("class=\"asset__preview\""));
        assert!(page.contains("data-garments-a=\"models/wardrobe/tee_a.glb\""));
        assert!(page.contains("data-adjusts=\"-\""));
        assert!(page.contains("src=\"/static/avatar/avatar.js\""));
        assert!(page.contains("Worn in Shirt"), "the channel is named");
        assert!(page.contains("You are wearing this in Shirt."));
        assert!(page.contains("Its placement is adjusted."));
        assert!(page.contains("data-poster"));
        assert!(
            page.contains("class=\"button character__poster\" data-poster hidden"),
            "the poster button waits for the island"
        );
    }

    #[test]
    fn asset_page_names_its_contract_and_dependencies() {
        let (_directory, store) = fixture();
        let assets = AssetUrls::from_store(&store).unwrap();
        let i18n = I18n::builtin("en", false).unwrap();
        let asset = asset_page(
            Locale::En,
            &i18n,
            &assets,
            &AssetView {
                title: "Wool Cap".to_owned(),
                kind: "hair".to_owned(),
                slug: "wool-cap".to_owned(),
                id: "00000000-0000-0000-0000-000000000000".to_owned(),
                owner: None,
                license: License::Personal,
                custody: Custody::Platform,
                moderation: Moderation::Hidden,
                price: None,
                created: "2026-11-24".to_owned(),
                updated: "2026-11-24".to_owned(),
                versions: vec![AssetVersionRow {
                    version: 3,
                    hash: "a".repeat(64),
                    bytes: "4096".to_owned(),
                    published: "2026-11-24".to_owned(),
                }],
                favourite: Some(FavouriteAction {
                    csrf: "token".to_owned(),
                    is_favourite: true,
                }),
                wear: None,
                preview: None,
                channel: None,
                worn_by_viewer: None,
                contract: Some(AssetKindContractView {
                    capabilities: vec!["fit-surface".to_owned()],
                    manifest_schema: "decay.outfit.v1".to_owned(),
                    validation_profile: "rig.v2".to_owned(),
                    runtime_policy: "resident".to_owned(),
                }),
                fit: vec!["height".to_owned(), "width".to_owned()],
                dependencies: vec![AssetDependencyRow {
                    title: "Base Body".to_owned(),
                    href: "/market/11111111-1111-1111-1111-111111111111".to_owned(),
                    linked: true,
                    version_range: "^1".to_owned(),
                }],
            },
        )
        .into_string();
        assert!(asset.contains("An erased account"));
        assert!(asset.contains("Hidden: only you can see this page."));
        assert!(asset.contains("Held by the platform"));
        assert!(asset.contains("The platform holds this asset"));
        assert!(asset.contains(">v3<"));
        assert!(asset.contains("4096 bytes"));
        assert!(asset.contains("Free"));
        assert!(asset.contains("Remove from favourites"));
        assert!(asset.contains("decay.outfit.v1"));
        assert!(asset.contains("fit-surface"));
        assert!(asset.contains("Fit channels"));
        assert!(asset.contains(">height<"));
        assert!(asset.contains("Base Body"));
        assert!(asset.contains("Follows the latest version"));
        assert!(!asset.contains("Nothing has been published yet"));
    }

    #[test]
    fn profile_design_lists_the_owners_published_assets() {
        let (_directory, store) = fixture();
        let assets = AssetUrls::from_store(&store).unwrap();
        let i18n = I18n::builtin("en", false).unwrap();
        let page = profile_page(
            Locale::En,
            &i18n,
            &assets,
            1,
            "Moon",
            "moon",
            false,
            &ProfileStats::default(),
            &ProfileActions::default(),
            &ProfileDesign {
                games: Vec::new(),
                assets: vec![ProfileAsset {
                    title: "Wool Cap".to_owned(),
                    href: "/market/00000000-0000-0000-0000-000000000000".to_owned(),
                    kind: "hair".to_owned(),
                    version: 2,
                    price: Some(75),
                }],
            },
            None,
            ProfileTab::Design,
        )
        .into_string();
        assert!(page.contains("Wool Cap"));
        assert!(page.contains("href=\"/market/00000000-0000-0000-0000-000000000000\""));
        assert!(page.contains("v2"));
        assert!(page.contains("75 Debucks"));
        assert!(!page.contains("No published assets yet."));
    }

    #[test]
    fn home_recent_rail_shows_published_assets() {
        let (_directory, store) = fixture();
        let assets = AssetUrls::from_store(&store).unwrap();
        let i18n = I18n::builtin("en", false).unwrap();
        let view = HomeView {
            assets: vec![MarketCard {
                href: "/market/00000000-0000-0000-0000-000000000000".to_owned(),
                title: "Wool Cap".to_owned(),
                kind: "hair".to_owned(),
                owner: Some(MarketOwner {
                    name: "Moon".to_owned(),
                    href: Some("/users/1/moon".to_owned()),
                }),
                license: License::Personal,
                version: 1,
                price: None,
            }],
            ..HomeView::default()
        };
        let page = home_page(Locale::En, &i18n, &assets, &view).into_string();
        assert!(page.contains("Wool Cap"));
        assert!(page.contains("href=\"/market/00000000-0000-0000-0000-000000000000\""));
        assert!(
            page.contains("href=\"/market?sort=recent\""),
            "the Recent heading leads to the newest-first market"
        );
    }

    #[test]
    fn favourites_page_lists_saved_assets_or_explains_the_empty_state() {
        let (_directory, store) = fixture();
        let assets = AssetUrls::from_store(&store).unwrap();
        let i18n = I18n::builtin("en", false).unwrap();
        let saved = favourites_page(
            Locale::En,
            &i18n,
            &assets,
            &FavouritesView {
                signed_in: true,
                cards: vec![MarketCard {
                    href: "/market/00000000-0000-0000-0000-000000000000".to_owned(),
                    title: "Wool Cap".to_owned(),
                    kind: "hair".to_owned(),
                    owner: None,
                    license: License::Personal,
                    version: 1,
                    price: None,
                }],
            },
        )
        .into_string();
        assert!(saved.contains("Wool Cap"));
        assert!(saved.contains("Assets you saved, newest first."));

        let empty = favourites_page(
            Locale::En,
            &i18n,
            &assets,
            &FavouritesView {
                signed_in: true,
                cards: Vec::new(),
            },
        )
        .into_string();
        assert!(empty.contains("No favourites yet. Save one from its market page."));

        let signed_out =
            favourites_page(Locale::En, &i18n, &assets, &FavouritesView::default()).into_string();
        assert!(signed_out.contains("Sign in to keep favourites."));
        assert!(signed_out.contains("href=\"/login\""));
    }
}

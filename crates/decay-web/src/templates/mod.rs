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

use maud::{DOCTYPE, Markup, PreEscaped, html};

use crate::assets::AssetUrls;
use crate::http::viewer::current;
use crate::i18n::{Direction, I18n, Locale};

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

fn topbar(locale: Locale, i18n: &I18n) -> Markup {
    let brand_label = i18n.t(locale, "nav.home");
    let primary_label = i18n.t(locale, "nav.primary_label");
    let listings = i18n.t(locale, "nav.listings");
    let store = i18n.t(locale, "nav.store");
    let design = i18n.t(locale, "nav.design");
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
                        a class="primary__link" href="/listings" { (listings) }
                        a class="primary__link" href="/store" { (store) }
                        a class="primary__link" href="/design" { (design) }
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

fn rail(locale: Locale, i18n: &I18n, current_path: Option<&str>) -> Markup {
    let label = i18n.t(locale, "rail.label");
    let toggle_label = i18n.t(locale, "rail.browse_toggle");
    html! {
        aside class="rail" aria-label=(label) {
            details class="rail__details" {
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
                        (rail_tail(locale, i18n, current_path))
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
                    &i18n.t(locale, "rail.fandoms"),
                    "/fandoms",
                    IconName::UsersThree,
                    current_path == Some("/fandoms"),
                ))
                (rail_link(
                    &i18n.t(locale, "rail.your_games"),
                    "/games",
                    IconName::Code,
                    current_path == Some("/games"),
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
                    &i18n.t(locale, "rail.popular"),
                    "/discover/popular",
                    IconName::TrendUp,
                    current_path == Some("/discover/popular"),
                ))
                (rail_link(
                    &i18n.t(locale, "rail.trending"),
                    "/discover/trending",
                    IconName::Fire,
                    current_path == Some("/discover/trending"),
                ))
                (rail_link(
                    &i18n.t(locale, "rail.promising"),
                    "/discover/promising",
                    IconName::ShootingStar,
                    current_path == Some("/discover/promising"),
                ))
                (rail_link(
                    &i18n.t(locale, "rail.recommended"),
                    "/discover/recommended",
                    IconName::Heart,
                    current_path == Some("/discover/recommended"),
                ))
            }
        }
    }
}

fn rail_tail(locale: Locale, i18n: &I18n, current_path: Option<&str>) -> Markup {
    html! {
        ul class="rail__list rail__list--tail" {
            (rail_link(
                &i18n.t(locale, "rail.disputes"),
                "/disputes",
                IconName::Scales,
                current_path == Some("/disputes"),
            ))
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

fn mobile_footer(locale: Locale, i18n: &I18n) -> Markup {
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

const HOME_FRIEND_LIMIT: usize = 14;
const HOME_RECENT_LIMIT: usize = 8;
const CHARACTER_SLOT_LIMIT: usize = 5;
const CHARACTER_ITEM_LIMIT: usize = 50;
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
const PROFILE_COUNTRIES: &[&str] = &[
    "Afghanistan",
    "Albania",
    "Algeria",
    "Andorra",
    "Angola",
    "Antigua and Barbuda",
    "Argentina",
    "Armenia",
    "Australia",
    "Austria",
    "Azerbaijan",
    "Bahamas",
    "Bahrain",
    "Bangladesh",
    "Barbados",
    "Belarus",
    "Belgium",
    "Belize",
    "Benin",
    "Bhutan",
    "Bolivia",
    "Bosnia and Herzegovina",
    "Botswana",
    "Brazil",
    "Brunei",
    "Bulgaria",
    "Burkina Faso",
    "Burundi",
    "Cabo Verde",
    "Cambodia",
    "Cameroon",
    "Canada",
    "Central African Republic",
    "Chad",
    "Chile",
    "China",
    "Colombia",
    "Comoros",
    "Costa Rica",
    "Côte d'Ivoire",
    "Croatia",
    "Cuba",
    "Cyprus",
    "Czechia",
    "Democratic Republic of the Congo",
    "Denmark",
    "Djibouti",
    "Dominica",
    "Dominican Republic",
    "Ecuador",
    "Egypt",
    "El Salvador",
    "Equatorial Guinea",
    "Eritrea",
    "Estonia",
    "Eswatini",
    "Ethiopia",
    "Fiji",
    "Finland",
    "France",
    "Gabon",
    "Gambia",
    "Georgia",
    "Germany",
    "Ghana",
    "Greece",
    "Grenada",
    "Guatemala",
    "Guinea",
    "Guinea-Bissau",
    "Guyana",
    "Haiti",
    "Honduras",
    "Hungary",
    "Iceland",
    "India",
    "Indonesia",
    "Iran",
    "Iraq",
    "Ireland",
    "Israel",
    "Italy",
    "Jamaica",
    "Japan",
    "Jordan",
    "Kazakhstan",
    "Kenya",
    "Kiribati",
    "Kuwait",
    "Kyrgyzstan",
    "Laos",
    "Latvia",
    "Lebanon",
    "Lesotho",
    "Liberia",
    "Libya",
    "Liechtenstein",
    "Lithuania",
    "Luxembourg",
    "Madagascar",
    "Malawi",
    "Malaysia",
    "Maldives",
    "Mali",
    "Malta",
    "Marshall Islands",
    "Mauritania",
    "Mauritius",
    "Mexico",
    "Micronesia",
    "Moldova",
    "Monaco",
    "Mongolia",
    "Montenegro",
    "Morocco",
    "Mozambique",
    "Myanmar",
    "Namibia",
    "Nauru",
    "Nepal",
    "Netherlands",
    "New Zealand",
    "Nicaragua",
    "Niger",
    "Nigeria",
    "North Korea",
    "North Macedonia",
    "Norway",
    "Oman",
    "Pakistan",
    "Palau",
    "Palestine",
    "Panama",
    "Papua New Guinea",
    "Paraguay",
    "Peru",
    "Philippines",
    "Poland",
    "Portugal",
    "Qatar",
    "Republic of the Congo",
    "Romania",
    "Russia",
    "Rwanda",
    "Saint Kitts and Nevis",
    "Saint Lucia",
    "Saint Vincent and the Grenadines",
    "Samoa",
    "San Marino",
    "Sao Tome and Principe",
    "Saudi Arabia",
    "Senegal",
    "Serbia",
    "Seychelles",
    "Sierra Leone",
    "Singapore",
    "Slovakia",
    "Slovenia",
    "Solomon Islands",
    "Somalia",
    "South Africa",
    "South Korea",
    "South Sudan",
    "Spain",
    "Sri Lanka",
    "Sudan",
    "Suriname",
    "Sweden",
    "Switzerland",
    "Syria",
    "Tajikistan",
    "Tanzania",
    "Thailand",
    "Timor-Leste",
    "Togo",
    "Tonga",
    "Trinidad and Tobago",
    "Tunisia",
    "Turkey",
    "Turkmenistan",
    "Tuvalu",
    "Uganda",
    "Ukraine",
    "United Arab Emirates",
    "United Kingdom",
    "United States",
    "Uruguay",
    "Uzbekistan",
    "Vanuatu",
    "Vatican City",
    "Venezuela",
    "Vietnam",
    "Yemen",
    "Zambia",
    "Zimbabwe",
];
const PROFILE_AGE_BANDS: &[&str] = &["13–15", "16–17", "18–20", "21+"];
const EXCHANGE_FILTER_LIMIT: usize = 4;
const EXCHANGE_ITEM_LIMIT: usize = 48;
/// Seven per rail keeps all eight listing rails inside the 100 KiB page budget.
const LISTINGS_CAROUSEL_LIMIT: usize = 7;

/// Recommended is a finite, scroll-fed wall of 100 logical four-card rows.
/// The first batch is server-rendered; later batches use the same markup from
/// the fragment endpoint. The existing flex-basis breakpoints reflow the list
/// into fewer columns on smaller screens without changing the 400-card cap.
const HOME_RECOMMENDED_ROWS: usize = 100;
const HOME_RECOMMENDED_PER_ROW: usize = 4;
const HOME_RECOMMENDED_TOTAL: usize = HOME_RECOMMENDED_ROWS * HOME_RECOMMENDED_PER_ROW;
pub(crate) const HOME_RECOMMENDED_BATCH: usize = 40;

const HOME_TIERS: [&str; 5] = [
    "home.recent.tier.legacy",
    "home.recent.tier.light",
    "home.recent.tier.standard",
    "home.recent.tier.heavy",
    "home.recent.tier.extreme",
];

const LISTING_SECTIONS: [(&str, &str, &str); 8] = [
    (
        "featured",
        "listings.featured.heading",
        "/discovery/featured",
    ),
    ("popular", "listings.popular.heading", "/discovery/popular"),
    (
        "trending",
        "listings.trending.heading",
        "/discovery/trending",
    ),
    (
        "promising",
        "listings.promising.heading",
        "/discovery/promising",
    ),
    (
        "play-with-friends",
        "listings.play_with_friends.heading",
        "/discovery/play-with-friends",
    ),
    (
        "most-returned-to",
        "listings.most_returned_to.heading",
        "/discovery/most-returned-to",
    ),
    (
        "most-earning",
        "listings.most_earning.heading",
        "/discovery/most-earning",
    ),
    (
        "most-rated",
        "listings.most_rated.heading",
        "/discovery/most-rated",
    ),
];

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

fn game_card_content(
    title: &str,
    creator: &str,
    tier_label: &str,
    tier: &str,
    playing: &str,
) -> Markup {
    html! {
        div class="game-card__art" aria-hidden="true" {}
        div class="game-card__body" {
            div class="game-card__heading" {
                span class="game-card__title" { (title) }
                span class="game-card__tier" {
                    span class="visually-hidden" { (tier_label) }
                    (tier)
                }
            }
            div class="game-card__meta" {
                span class="game-card__creator" { (creator) }
                span class="game-card__players" {
                    (icon(IconName::Users, "game-card__players-icon"))
                    span class="visually-hidden" { (playing) }
                    span class="game-card__players-count" aria-hidden="true" { "0" }
                }
            }
        }
    }
}

fn game_card(title: &str, creator: &str, tier_label: &str, tier: &str, playing: &str) -> Markup {
    html! {
        a class="game-card" href="/games/1/placeholder-game-name" draggable="false" {
            (game_card_content(title, creator, tier_label, tier, playing))
        }
    }
}

fn listing_carousel(
    section_index: usize,
    slug: &str,
    heading_key: &str,
    href: &str,
    locale: Locale,
    i18n: &I18n,
) -> Markup {
    let heading = i18n.t(locale, heading_key);
    let previous = i18n.t(locale, "listings.previous");
    let next = i18n.t(locale, "listings.next");
    let card_title = i18n.t(locale, "home.recent.title");
    let card_creator = i18n.t(locale, "home.recent.creator");
    let playing = i18n.format(locale, "home.recent.playing", &[("count", "0")]);
    let tier_label = i18n.t(locale, "home.recent.tier_label");
    let tiers = HOME_TIERS.map(|key| i18n.t(locale, key));
    let heading_id = format!("{slug}-heading");
    let rail_id = format!("{slug}-rail");
    html! {
        section class="carousel" data-carousel="" aria-labelledby=(&heading_id) {
            div class="section-header" {
                (section_heading(&heading_id, href, &heading))
                div class="carousel__controls" {
                    button
                        class="carousel__arrow"
                        type="button"
                        data-carousel-previous=""
                        aria-label=(&previous)
                        aria-controls=(&rail_id)
                        disabled="" {
                        (icon(IconName::ArrowLeft, "carousel__arrow-icon"))
                    }
                    button
                        class="carousel__arrow"
                        type="button"
                        data-carousel-next=""
                        aria-label=(&next)
                        aria-controls=(&rail_id)
                        disabled="" {
                        (icon(IconName::ArrowRight, "carousel__arrow-icon"))
                    }
                }
            }
            ul
                class="carousel__rail"
                id=(&rail_id)
                data-carousel-rail=""
                tabindex="0"
                aria-labelledby=(&heading_id) {
                @for index in 0..LISTINGS_CAROUSEL_LIMIT {
                    li class="carousel__item" {
                        (game_card(
                            &card_title,
                            &card_creator,
                            &tier_label,
                            &tiers[(index + section_index) % tiers.len()],
                            &playing,
                        ))
                    }
                }
            }
        }
    }
}

/// Render a bounded batch of Recommended placeholder cards.
#[must_use]
pub fn recommended_items(locale: Locale, i18n: &I18n, start: usize, count: usize) -> Markup {
    let title = i18n.t(locale, "home.recent.title");
    let creator = i18n.t(locale, "home.recent.creator");
    let playing = i18n.format(locale, "home.recent.playing", &[("count", "0")]);
    let tier_label = i18n.t(locale, "home.recent.tier_label");
    let tiers = HOME_TIERS.map(|key| i18n.t(locale, key));
    let start = start.min(HOME_RECOMMENDED_TOTAL);
    let end = start.saturating_add(count).min(HOME_RECOMMENDED_TOTAL);
    html! {
        @for index in start..end {
            li class="recommended__item" data-recommended-item="" {
                a
                    class="game-card"
                    href="/games/1/placeholder-game-name"
                    draggable="false" {
                    (game_card_content(
                        &title,
                        &creator,
                        &tier_label,
                        &tiers[index % tiers.len()],
                        &playing,
                    ))
                }
            }
        }
    }
}

fn friends_section(locale: Locale, i18n: &I18n, friend_count: usize) -> Markup {
    let heading = i18n.t(locale, "home.friends.heading");
    let display_name = i18n.t(locale, "home.friends.display_name");
    let requests = i18n.t(locale, "home.friends.requests");
    let badge = i18n.t(locale, "home.friends.badge");
    html! {
        section class="friends" aria-labelledby="friends-heading" {
            div class="section-header" {
                (section_heading("friends-heading", "/friends", &heading))
            }
            ul class="friends__list" data-friends-list="" {
                @for _ in 0..friend_count.min(HOME_FRIEND_LIMIT) {
                    li class="friends__item" {
                        a class="friend" href="/users/2/placeholder-username" {
                            span class="friend__avatar" aria-hidden="true" {}
                            span class="friend__name" { (&display_name) }
                        }
                    }
                }
                li class="friends__item" data-friends-request="" {
                    a class="friend" href="/friends/requests" {
                        span class="friend__avatar" aria-hidden="true" {
                            (icon(IconName::UserPlus, "friend__avatar-icon"))
                        }
                        span class="friend__name" { (requests) }
                        span class="friend__badge" {
                            span class="visually-hidden" {
                                (i18n.t(locale, "home.friends.badge_label"))
                            }
                            span aria-hidden="true" { (badge) }
                        }
                    }
                }
            }
        }
    }
}

struct RecommendedSection<'a> {
    heading: &'a str,
    heading_id: &'a str,
    show_heading: bool,
    status_key: &'static str,
    load_more_key: &'static str,
    no_js_key: &'static str,
}

fn recommended_section(locale: Locale, i18n: &I18n, section: &RecommendedSection<'_>) -> Markup {
    let status_template = i18n.t(locale, section.status_key);
    let shown = HOME_RECOMMENDED_BATCH.to_string();
    let status = i18n.format(locale, section.status_key, &[("shown", &shown)]);
    let load_more = i18n.t(locale, section.load_more_key);
    let no_js = i18n.t(locale, section.no_js_key);
    html! {
        section class="recommended" aria-labelledby=(section.heading_id) {
            @if section.show_heading {
                div class="section-header" {
                    h2 class="section-heading" id=(section.heading_id) {
                        (section.heading)
                    }
                }
            }
            ul
                class="recommended__grid"
                data-recommended-list=""
                data-recommended-batch=(HOME_RECOMMENDED_BATCH)
                data-recommended-status-template=(status_template) {
                (recommended_items(locale, i18n, 0, HOME_RECOMMENDED_BATCH))
            }
            p
                class="visually-hidden"
                data-recommended-status=""
                role="status"
                aria-live="polite"
                aria-atomic="true" {
                (status)
            }
            button
                class="recommended__more"
                type="button"
                data-recommended-more="" {
                (load_more)
            }
            noscript {
                p class="recommended__note" { (no_js) }
            }
        }
    }
}

fn home_carousel(prefix: &str, slug: &str, href: &str, locale: Locale, i18n: &I18n) -> Markup {
    let heading_key = format!("{prefix}.heading");
    let previous_key = format!("{prefix}.previous");
    let next_key = format!("{prefix}.next");
    let heading = i18n.t(locale, &heading_key);
    let previous = i18n.t(locale, &previous_key);
    let next = i18n.t(locale, &next_key);
    let card_title = i18n.t(locale, "home.recent.title");
    let card_creator = i18n.t(locale, "home.recent.creator");
    let playing = i18n.format(locale, "home.recent.playing", &[("count", "0")]);
    let tier_label = i18n.t(locale, "home.recent.tier_label");
    let tiers = HOME_TIERS.map(|key| i18n.t(locale, key));
    let heading_id = format!("{slug}-heading");
    let rail_id = format!("{slug}-rail");
    html! {
        section class="carousel" data-carousel="" aria-labelledby=(&heading_id) {
            div class="section-header" {
                (section_heading(&heading_id, href, &heading))
                div class="carousel__controls" {
                    button
                        class="carousel__arrow"
                        type="button"
                        data-carousel-previous=""
                        aria-label=(&previous)
                        aria-controls=(&rail_id)
                        disabled="" {
                        (icon(IconName::ArrowLeft, "carousel__arrow-icon"))
                    }
                    button
                        class="carousel__arrow"
                        type="button"
                        data-carousel-next=""
                        aria-label=(&next)
                        aria-controls=(&rail_id)
                        disabled="" {
                        (icon(IconName::ArrowRight, "carousel__arrow-icon"))
                    }
                }
            }
            ul
                class="carousel__rail"
                id=(&rail_id)
                data-carousel-rail=""
                tabindex="0"
                aria-labelledby=(&heading_id) {
                @for index in 0..HOME_RECENT_LIMIT {
                    li class="carousel__item" {
                        (game_card(
                            &card_title,
                            &card_creator,
                            &tier_label,
                            &tiers[index % tiers.len()],
                            &playing,
                        ))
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

/// Shell home.
#[must_use]
pub fn home_page(locale: Locale, i18n: &I18n, assets: &AssetUrls) -> Markup {
    let recommended_heading = i18n.t(locale, "home.recommended.heading");
    let content = html! {
        h1 class="visually-hidden" { (i18n.t(locale, "shell.home.heading")) }
        div class="home-sections" {
            (support_section(locale, i18n))
            (home_carousel(
                "home.favourites",
                "favourites",
                "/discover/favourites",
                locale,
                i18n,
            ))
            (friends_section(locale, i18n, HOME_FRIEND_LIMIT))
            (home_carousel("home.recent", "recent", "/recent", locale, i18n))
            (recommended_section(
                locale,
                i18n,
                &RecommendedSection {
                    heading: &recommended_heading,
                    heading_id: "recommended-heading",
                    show_heading: true,
                    status_key: "home.recommended.status",
                    load_more_key: "home.recommended.load_more",
                    no_js_key: "home.recommended.no_js",
                },
            ))
        }
    };
    layout(
        locale,
        i18n,
        assets,
        "shell.home.title",
        Some("/home"),
        content,
    )
}

/// Listing rails, built from the same recent-game carousel as the home page.
#[must_use]
pub fn listings_page(locale: Locale, i18n: &I18n, assets: &AssetUrls) -> Markup {
    let content = html! {
        h1 class="visually-hidden" { (i18n.t(locale, "shell.listings.heading")) }
        div class="home-sections" {
            @for (index, (slug, heading_key, href)) in LISTING_SECTIONS.iter().enumerate() {
                (listing_carousel(index, slug, heading_key, href, locale, i18n))
            }
        }
    };
    layout(
        locale,
        i18n,
        assets,
        "shell.listings.title",
        Some("/listings"),
        content,
    )
}

/// A standalone 400-card Recommended wall with a non-clickable title.
#[must_use]
pub fn recommended_page(
    locale: Locale,
    i18n: &I18n,
    assets: &AssetUrls,
    title_key: &str,
    heading_id: &str,
    path: &str,
) -> Markup {
    let title = i18n.t(locale, title_key);
    let content = html! {
        header class="page-head" {
            div {
                h1 class="page-title" id=(heading_id) { (&title) }
            }
        }
        div class="home-sections" {
            (recommended_section(
                locale,
                i18n,
                &RecommendedSection {
                    heading: &title,
                    heading_id,
                    show_heading: false,
                    status_key: "discover.status",
                    load_more_key: "discover.load_more",
                    no_js_key: "discover.no_js",
                },
            ))
        }
    };
    layout(locale, i18n, assets, title_key, Some(path), content)
}

/// The selected character catalog tab.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum CharacterTab {
    /// Hair options.
    Hair,
    /// Shirt options.
    Shirts,
    /// Pants options.
    Pants,
    /// Body options.
    Body,
    /// Animation options.
    Animations,
}

impl CharacterTab {
    /// Every tab, in display order.
    pub const ALL: [Self; 5] = [
        Self::Hair,
        Self::Shirts,
        Self::Pants,
        Self::Body,
        Self::Animations,
    ];

    /// Parse the optional `tab` query value, defaulting to Hair.
    #[must_use]
    pub fn from_query(value: Option<&str>) -> Self {
        match value {
            Some("shirts") => Self::Shirts,
            Some("pants") => Self::Pants,
            Some("body") => Self::Body,
            Some("animations") => Self::Animations,
            _ => Self::Hair,
        }
    }

    const fn slug(self) -> &'static str {
        match self {
            Self::Hair => "hair",
            Self::Shirts => "shirts",
            Self::Pants => "pants",
            Self::Body => "body",
            Self::Animations => "animations",
        }
    }

    const fn label_key(self) -> &'static str {
        match self {
            Self::Hair => "character.tab.hair",
            Self::Shirts => "character.tab.shirts",
            Self::Pants => "character.tab.pants",
            Self::Body => "character.tab.body",
            Self::Animations => "character.tab.animations",
        }
    }
}

/// The character customization shell.
#[must_use]
pub fn character_page(
    locale: Locale,
    i18n: &I18n,
    assets: &AssetUrls,
    tab: CharacterTab,
) -> Markup {
    let heading = i18n.t(locale, "shell.character.heading");
    let slots_label = i18n.t(locale, "character.slots_label");
    let preview_label = i18n.t(locale, "character.preview_label");
    let catalog_label = i18n.t(locale, "character.catalog_label");
    let tabs_label = i18n.t(locale, "character.tabs_label");
    let items_label = i18n.t(locale, "character.items_label");
    let item_label = i18n.t(locale, "catalog.item_label");
    let content = html! {
        h1 class="visually-hidden" { (&heading) }
        div class="character" {
            aside class="character__slots" aria-label=(&slots_label) {
                ul class="character__slot-list" {
                    @for index in 0..CHARACTER_SLOT_LIMIT {
                        li class="character__slot" {
                            button
                                class="character__slot-select"
                                type="button"
                                aria-label=(i18n.format(
                                    locale,
                                    "character.slot_select",
                                    &[("index", &(index + 1).to_string())],
                                )) {
                                span class="character__slot-art" aria-hidden="true" {}
                            }
                            button
                                class="character__slot-remove"
                                type="button"
                                aria-label=(i18n.format(
                                    locale,
                                    "character.slot_remove",
                                    &[("index", &(index + 1).to_string())],
                                )) {
                                (icon(IconName::X, "character__slot-remove-icon"))
                            }
                        }
                    }
                }
            }
            section class="character__preview" aria-label=(&preview_label) {
                div class="character__stage" aria-hidden="true" {}
            }
            section class="character__catalog" aria-label=(&catalog_label) {
                nav class="character__tabs" aria-label=(&tabs_label) {
                    @for item in CharacterTab::ALL {
                        a
                            class="character__tab"
                            href=(format!("?tab={}", item.slug()))
                            aria-current=(if item == tab { "page" } else { "false" }) {
                            (i18n.t(locale, item.label_key()))
                        }
                    }
                }
                div class="character__items" tabindex="0" aria-label=(&items_label) {
                    @for _ in 0..CHARACTER_ITEM_LIMIT {
                        div class="character__item" aria-hidden="true" {
                            span class="character__item-art" {}
                            span class="character__item-label" { (&item_label) }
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
        "shell.character.title",
        Some("/character"),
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
    /// The revision this form was rendered from; the save carries it back.
    pub revision: u32,
    /// A refusal or a conflict, shown above the form that produced it.
    pub message: Option<String>,
    /// Set after a successful save and redirect.
    pub saved: bool,
}

/// The character editor: a form the server validates and the browser submits without JavaScript.
#[must_use]
pub fn character_editor_page(
    locale: Locale,
    i18n: &I18n,
    assets: &AssetUrls,
    view: &CharacterView,
) -> Markup {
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
            form method="post" action="/character" class="settings-form character__form" {
                (csrf_field(csrf))
                input type="hidden" name="expected_revision" value=(view.revision);
                label for="character-body" { (i18n.t(locale, "character.editor.body")) }
                select id="character-body" name="body" {
                    @for body in &view.bodies {
                        option value=(&body.value) selected[body.value == view.body] { (&body.label) }
                    }
                }
                fieldset class="character__fit" {
                    legend { (i18n.t(locale, "character.editor.fit")) }
                    @for (channel, value) in &view.fit {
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
                button type="submit" { (i18n.t(locale, "character.editor.save")) }
            }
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

/// The selected exchange category.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ExchangeCategory {
    /// Digital assets.
    Assets,
    /// Inventory items.
    Items,
    /// Character parts.
    Character,
    /// Studio plugins.
    Plugins,
    /// Games.
    Games,
    /// Work listings.
    Jobs,
}

impl ExchangeCategory {
    /// Every category, in display order.
    pub const ALL: [Self; 6] = [
        Self::Assets,
        Self::Items,
        Self::Character,
        Self::Plugins,
        Self::Games,
        Self::Jobs,
    ];

    /// Parse the optional `category` query value, defaulting to Assets.
    #[must_use]
    pub fn from_query(value: Option<&str>) -> Self {
        match value {
            Some("items") => Self::Items,
            Some("character") => Self::Character,
            Some("plugins") => Self::Plugins,
            Some("games") => Self::Games,
            Some("jobs") => Self::Jobs,
            _ => Self::Assets,
        }
    }

    const fn slug(self) -> &'static str {
        match self {
            Self::Assets => "assets",
            Self::Items => "items",
            Self::Character => "character",
            Self::Plugins => "plugins",
            Self::Games => "games",
            Self::Jobs => "jobs",
        }
    }

    const fn label_key(self) -> &'static str {
        match self {
            Self::Assets => "exchange.category.assets",
            Self::Items => "exchange.category.items",
            Self::Character => "exchange.category.character",
            Self::Plugins => "exchange.category.plugins",
            Self::Games => "exchange.category.games",
            Self::Jobs => "exchange.category.jobs",
        }
    }
}

fn exchange_filter(locale: Locale, i18n: &I18n, index: usize) -> Markup {
    let label = i18n.t(locale, "exchange.filter");
    let placeholder = i18n.t(locale, "exchange.filter_placeholder");
    let menu_id = format!("exchange-filter-menu-{index}");
    html! {
        div class="exchange-filter" {
            button
                class="exchange-filter__summary"
                type="button"
                popovertarget=(&menu_id)
                aria-controls=(&menu_id) {
                span class="exchange-filter__label" { (&label) }
                (icon(IconName::CaretDown, "exchange-filter__icon"))
            }
            div
                class="exchange-filter__menu"
                id=(&menu_id)
                popover=""
                role="group"
                aria-label=(&label) {
                span class="exchange-filter__item" aria-disabled="true" { (&placeholder) }
            }
        }
    }
}

/// The exchange loading shell.
#[must_use]
pub fn exchange_page(
    locale: Locale,
    i18n: &I18n,
    assets: &AssetUrls,
    category: ExchangeCategory,
) -> Markup {
    let heading = i18n.t(locale, "shell.exchange.heading");
    let categories_label = i18n.t(locale, "exchange.categories_label");
    let items_label = i18n.t(locale, "exchange.items_label");
    let item_label = i18n.t(locale, "catalog.item_label");
    let search_label = i18n.t(locale, "exchange.search_label");
    let search_placeholder = i18n.t(locale, "nav.search_placeholder");
    let clear_search = i18n.t(locale, "nav.search_clear");
    let content = html! {
        h1 class="visually-hidden" { (&heading) }
        div class="exchange" {
            aside class="exchange__sidebar" aria-label=(&categories_label) {
                nav aria-label=(&categories_label) {
                    ul class="exchange__categories" {
                        @for item in ExchangeCategory::ALL {
                            li class="exchange__category-item" {
                                a
                                    class="exchange__category"
                                    href=(format!("?category={}", item.slug()))
                                    aria-current=(if item == category { "page" } else { "false" }) {
                                    (i18n.t(locale, item.label_key()))
                                }
                            }
                        }
                    }
                }
            }
            section class="exchange__main" aria-labelledby="exchange-title" {
                div class="exchange__toolbar" {
                    h2 class="exchange__title" id="exchange-title" {
                        (i18n.t(locale, category.label_key()))
                    }
                    @for index in 0..EXCHANGE_FILTER_LIMIT {
                        (exchange_filter(locale, i18n, index))
                    }
                    form class="search exchange__search" role="search" action="/exchange" method="get" data-search="" {
                        label class="visually-hidden" for="exchange-search" { (&search_label) }
                        button class="search__submit" type="submit" aria-label=(&search_label) {
                            (icon(IconName::Search, "search__icon"))
                        }
                        input
                            class="search__input"
                            id="exchange-search"
                            type="search"
                            name="q"
                            placeholder=(&search_placeholder)
                            autocomplete="off"
                            spellcheck="false";
                        button class="search__clear" type="button" aria-label=(&clear_search) data-search-clear="" {
                            (icon(IconName::X, "search__clear-icon"))
                        }
                        input type="hidden" name="category" value=(category.slug());
                    }
                    @for index in EXCHANGE_FILTER_LIMIT..EXCHANGE_FILTER_LIMIT * 2 {
                        (exchange_filter(locale, i18n, index))
                    }
                }
                div class="exchange__items" tabindex="0" aria-label=(&items_label) {
                    @for _ in 0..EXCHANGE_ITEM_LIMIT {
                        div class="exchange__item" aria-hidden="true" {
                            span class="exchange__item-art" {}
                            span class="exchange__item-label" { (&item_label) }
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
        "shell.exchange.title",
        Some("/exchange"),
        content,
    )
}

/// Placeholder handle shown in profile content until accounts are wired.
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

fn profile_flag(label: &str) -> Markup {
    html! {
        span class="profile__flag" role="img" aria-label=(label) {
            svg
                class="profile__flag-icon"
                viewBox="0 0 20 14"
                aria-hidden="true"
                focusable="false" {
                rect width="20" height="14" fill="#ffffff" {}
                @for stripe in 0..7 {
                    rect
                        x="0"
                        y=(stripe * 2)
                        width="20"
                        height="1"
                        fill="#b42318" {}
                }
                rect width="8" height="7" fill="#3c3b6e" {}
                @for row in 0..3 {
                    @for column in 0..3 {
                        circle
                            cx=(1.5 + f64::from(column) * 2.5)
                            cy=(1.5 + f64::from(row) * 2.0)
                            r="0.45"
                            fill="#ffffff" {}
                    }
                }
            }
        }
    }
}

fn profile_actions(
    is_self: bool,
    friend: &str,
    edit: &str,
    confirm: &str,
    actions_label: &str,
    follow: &str,
    message: &str,
) -> Markup {
    if is_self {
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
    html! {
        div class="profile__actions" {
            button class="profile__primary-action" type="button" {
                (friend)
            }
            button
                class="profile__menu-toggle"
                type="button"
                popovertarget="profile-actions"
                aria-label=(actions_label) {
                (icon(IconName::CaretRight, "profile__menu-icon"))
            }
            div class="profile__menu-panel" id="profile-actions" popover="" {
                button
                    class="profile__menu-item"
                    type="button"
                    data-profile-action="follow" {
                    (follow)
                }
                button
                    class="profile__menu-item"
                    type="button"
                    data-profile-action="message" {
                    (message)
                }
            }
        }
    }
}

fn profile_stats(mutual_friends: &str, mutual_followers: &str, followers: &str) -> Markup {
    html! {
        ul class="profile__stats" {
            li {
                button
                    class="profile__stat"
                    type="button"
                    data-profile-stat="mutual-friends" {
                    (mutual_friends)
                }
            }
            li {
                button
                    class="profile__stat"
                    type="button"
                    data-profile-stat="mutual-followers" {
                    (mutual_followers)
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

fn profile_select(
    name: &str,
    group: &str,
    label: &str,
    selected: &str,
    options: &[&str],
) -> Markup {
    let value_id = format!("{name}-value");
    let menu_id = format!("{name}-menu");
    html! {
        div class="exchange-filter profile__select" data-profile-select=(group) {
            button
                class="exchange-filter__summary"
                type="button"
                popovertarget=(&menu_id)
                aria-controls=(&menu_id) {
                span class="profile__select-label" { (label) }
                span
                    class="profile__select-value"
                    id=(&value_id)
                    data-profile-select-value {
                    (selected)
                }
                (icon(IconName::CaretDown, "exchange-filter__icon"))
            }
            div
                class="exchange-filter__menu"
                id=(&menu_id)
                popover=""
                role="group"
                aria-label=(label) {
                @for option in options {
                    label class="exchange-filter__item profile__select-option" {
                        input
                            class="visually-hidden"
                            type="radio"
                            name=(name)
                            value=(option)
                            checked[*option == selected];
                        (option)
                    }
                }
            }
        }
    }
}

fn profile_meta_prompt(locale: Locale, i18n: &I18n) -> Markup {
    let country = i18n.t(locale, "profile.country");
    let age_band = i18n.t(locale, "profile.age_band");
    html! {
        div
            class="profile__prompt profile__prompt--options"
            id="profile-meta-prompt"
            popover=""
            role="dialog"
            aria-labelledby="profile-meta-prompt-title" {
            h2 class="profile__prompt-title" id="profile-meta-prompt-title" {
                (i18n.t(locale, "profile.meta_title"))
            }
            p class="profile__prompt-hint" {
                (i18n.t(locale, "profile.meta_hint"))
            }
            div class="profile__prompt-fields" {
                (profile_select(
                    "profile-country",
                    "country",
                    &country,
                    "United States",
                    PROFILE_COUNTRIES,
                ))
                (profile_select(
                    "profile-age-band",
                    "age",
                    &age_band,
                    PROFILE_AGE_BANDS[2],
                    PROFILE_AGE_BANDS,
                ))
            }
            (profile_prompt_actions(locale, i18n, "profile-meta-prompt"))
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
    tab: ProfileTab,
) -> Markup {
    let age = i18n.t(locale, "profile.age");
    let mutual_friends = i18n.format(locale, "profile.mutual_friends", &[("count", "0")]);
    let followers = i18n.format(locale, "profile.followers", &[("count", "0")]);
    let mutual_followers = i18n.format(locale, "profile.mutual_followers", &[("count", "0")]);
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
                        div class="profile__meta-row" {
                            div class="profile__field" {
                                p class="profile__meta" {
                                    (profile_flag(&i18n.t(locale, "profile.flag_label")))
                                    span class="profile__age" { (age) }
                                }
                                @if is_self {
                                    button
                                        class="profile__edit"
                                        type="button"
                                        popovertarget="profile-meta-prompt"
                                        aria-label=(i18n.t(locale, "profile.edit_meta")) {
                                        (icon(IconName::PencilSimple, "profile__edit-icon"))
                                    }
                                }
                            }
                        }
                    }
                    (profile_stats(&mutual_friends, &mutual_followers, &followers))
                    (profile_actions(
                        is_self,
                        &i18n.t(locale, "profile.friend"),
                        &i18n.t(locale, "profile.edit"),
                        &i18n.t(locale, "profile.confirm"),
                        &i18n.t(locale, "profile.actions_label"),
                        &i18n.t(locale, "profile.follow"),
                        &i18n.t(locale, "profile.message"),
                    ))
                }
            }
            (profile_bio(locale, i18n))
            (profile_tabs(
                &i18n.t(locale, "profile.tabs_label"),
                &i18n.t(locale, "profile.about"),
                &i18n.t(locale, "profile.design"),
                tab,
            ))
            div class="profile__panel" {}
            @if is_self {
                (profile_field_prompt(locale, i18n, "display_name", display_name))
                (profile_field_prompt(locale, i18n, "username", handle))
                (profile_meta_prompt(locale, i18n))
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

/// The facts one catalogue entry gives a page. Nothing else is shown, so no number here is invented.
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

/// One game's page, built only from catalogue facts: no counts, no ratings, no player numbers.
#[must_use]
pub fn experience_page(
    locale: Locale,
    i18n: &I18n,
    assets: &AssetUrls,
    game: &GameFacts<'_>,
) -> Markup {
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
    /// The experience handle.
    pub handle: String,
    /// Players in play sessions right now.
    pub players_now: i64,
    /// Editors in test sessions right now.
    pub editors_now: i64,
    /// Completed days, newest first.
    pub days: Vec<AnalyticsDay>,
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
        }
    }
}

/// The settings page. One page with the sections as tabs, because every tab describes the same account: a second page
/// that repeated any of them would be a second place to keep the same fact true. Every number is read from a store;
/// nothing is inferred from a filename.
// Four panels of one page: the length is the four tabs, not four responsibilities.
#[allow(clippy::too_many_lines)]
#[must_use]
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
                a class="topbar__link" href="/exchange" { (i18n.t(locale, "nav.exchange")) }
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::assets::AssetStore;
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

    fn assert_placeholder_destinations(page: &str) {
        assert!(page.contains("class=\"rail__link\" href=\"/users/me\""));
        assert_eq!(
            page.matches("class=\"friend\" href=\"/users/2/placeholder-username\"")
                .count(),
            HOME_FRIEND_LIMIT
        );
        assert_eq!(
            page.matches("class=\"game-card\" href=\"/games/1/placeholder-game-name\"")
                .count(),
            HOME_RECENT_LIMIT * 2 + HOME_RECOMMENDED_BATCH
        );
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
        let page = home_page(Locale::En, &i18n, &assets).into_string();
        assert!(page.len() < 100_000);
        assert!(page.starts_with("<!DOCTYPE html>"));
        assert!(page.contains("lang=\"en\""));
        assert!(page.contains("dir=\"ltr\""));
        assert!(page.contains("<header class=\"topbar\""));
        assert!(page.contains("<aside class=\"rail\""));
        assert!(page.contains("<main id=\"main\""));
        assert!(page.contains("<div class=\"main__inner\">"));
        assert!(page.contains("aria-current=\"page\""));
        assert!(page.contains("href=\"/listings\""));
        assert!(page.contains("class=\"brand\" href=\"/home\""));
        assert!(page.contains("class=\"rail__link\" href=\"/home\" aria-current=\"page\""));
        assert_account_links(&page);
        assert_placeholder_destinations(&page);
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
        assert!(page.contains("href=\"/discover/trending\""));
        assert!(page.contains("\u{00a9} 2026 Decay. All rights reserved."));
        assert!(!page.contains("href=\"#\""));
        assert!(page.contains("<script src=\"/assets/"));
        assert!(page.contains("/carousel.js\""));
        assert!(page.contains(" id=\"favourites-heading\""));
        assert!(page.contains("class=\"section-heading__link\" href=\"/discover/favourites\""));
        assert!(page.contains("Previous favourite games"));
        assert!(
            page.find("id=\"favourites-heading\"").unwrap()
                < page.find("id=\"friends-heading\"").unwrap()
        );
        assert!(page.contains(" id=\"friends-heading\""));
        assert!(page.contains("class=\"section-heading__link\" href=\"/friends\""));
        assert!(page.contains("data-friends-list"));
        assert!(page.contains("data-friends-request"));
        assert!(page.contains("href=\"/friends/requests\""));
        assert_eq!(page.matches("class=\"friend\"").count(), 15);
        assert_eq!(page.matches("class=\"friend__name\"").count(), 15);
        assert_eq!(page.matches(">Display Name<").count(), 14);
        assert!(
            page.find("id=\"friends-heading\"").unwrap()
                < page.find("id=\"recent-heading\"").unwrap()
        );
        assert!(page.contains(" id=\"recent-heading\""));
        assert!(page.contains("class=\"section-heading__link\" href=\"/recent\""));
        assert!(
            page.contains(
                "<h2 class=\"section-heading\" id=\"recommended-heading\">Recommended</h2>"
            )
        );
        assert!(page.contains("class=\"recommended__grid\""));
        assert!(
            page.find("id=\"recent-heading\"").unwrap()
                < page.find("id=\"recommended-heading\"").unwrap()
        );
        assert!(page.contains("data-recommended-list"));
        assert!(page.contains("data-recommended-more=\"\""));
        assert!(!page.contains("data-recommended-sentinel"));
        assert!(!page.contains("recommended__tile"));
        assert!(!page.contains("href=\"/recommended\""));
        assert_eq!(
            page.matches("recommended__item").count(),
            HOME_RECOMMENDED_BATCH
        );
        assert_eq!(
            page.matches("class=\"game-card\"").count(),
            HOME_RECENT_LIMIT * 2 + HOME_RECOMMENDED_BATCH
        );
        assert_eq!(
            page.matches("class=\"game-card\" href=\"/games/1/placeholder-game-name\"")
                .count(),
            HOME_RECENT_LIMIT * 2 + HOME_RECOMMENDED_BATCH
        );
        assert_eq!(
            page.matches("class=\"game-card__heading\"").count(),
            HOME_RECENT_LIMIT * 2 + HOME_RECOMMENDED_BATCH
        );
        assert_eq!(
            page.matches("class=\"game-card__tier\"").count(),
            HOME_RECENT_LIMIT * 2 + HOME_RECOMMENDED_BATCH
        );
        for tier in ["Legacy", "Light", "Standard", "Heavy", "Extreme"] {
            assert!(page.contains(tier));
        }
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
        assert!(page.contains("selected"));
        assert!(!page.contains("<script>"));
        assert!(!page.contains("onclick="));
    }

    #[test]
    fn f19_character_page_is_a_loading_editor_shell() {
        let (_directory, store) = fixture();
        let assets = AssetUrls::from_store(&store).unwrap();
        let i18n = I18n::builtin("en", false).unwrap();
        let page = character_page(Locale::En, &i18n, &assets, CharacterTab::Shirts).into_string();
        assert!(page.len() < 100_000);
        assert!(page.contains("lang=\"en\""));
        assert!(page.contains("<h1 class=\"visually-hidden\">Your character</h1>"));
        assert!(page.contains("class=\"rail__link\" href=\"/character\" aria-current=\"page\""));
        assert_eq!(
            page.matches("class=\"character__slot\"").count(),
            CHARACTER_SLOT_LIMIT
        );
        assert_eq!(
            page.matches("class=\"character__slot-remove\"").count(),
            CHARACTER_SLOT_LIMIT
        );
        assert_eq!(
            page.matches("class=\"character__slot-art\"").count(),
            CHARACTER_SLOT_LIMIT
        );
        assert_eq!(
            page.matches("class=\"character__tab\"").count(),
            CharacterTab::ALL.len()
        );
        assert!(page.contains("href=\"?tab=shirts\" aria-current=\"page\""));
        assert_eq!(
            page.matches("class=\"character__item\"").count(),
            CHARACTER_ITEM_LIMIT
        );
        assert_eq!(
            page.matches("class=\"character__item-art\"").count(),
            CHARACTER_ITEM_LIMIT
        );
        assert_eq!(
            page.matches("class=\"character__item-label\">Item name</span>")
                .count(),
            CHARACTER_ITEM_LIMIT
        );
        assert!(page.contains("class=\"character__stage\""));
        assert!(!page.contains("href=\"#\""));
        assert_eq!(
            CharacterTab::from_query(Some("animations")),
            CharacterTab::Animations
        );
        assert_eq!(
            CharacterTab::from_query(Some("missing")),
            CharacterTab::Hair
        );
    }

    #[test]
    fn f19_exchange_page_is_a_categorized_loading_shell() {
        let (_directory, store) = fixture();
        let assets = AssetUrls::from_store(&store).unwrap();
        let i18n = I18n::builtin("en", false).unwrap();
        let page = exchange_page(Locale::En, &i18n, &assets, ExchangeCategory::Items).into_string();
        assert!(page.len() < 100_000);
        assert!(page.contains("lang=\"en\""));
        assert!(page.contains("<title>The Exchange \u{00b7} Decay</title>"));
        assert!(page.contains("<h1 class=\"visually-hidden\">The Exchange</h1>"));
        assert!(page.contains("<h2 class=\"exchange__title\" id=\"exchange-title\">Items</h2>"));
        assert_eq!(
            page.matches("class=\"exchange__category\"").count(),
            ExchangeCategory::ALL.len()
        );
        assert!(page.contains("href=\"?category=items\" aria-current=\"page\""));
        assert_eq!(
            page.matches("class=\"exchange-filter\"").count(),
            EXCHANGE_FILTER_LIMIT * 2
        );
        assert_eq!(
            page.matches("class=\"exchange-filter__item\"").count(),
            EXCHANGE_FILTER_LIMIT * 2
        );
        assert_eq!(
            page.matches("id=\"exchange-filter-menu-").count(),
            EXCHANGE_FILTER_LIMIT * 2
        );
        assert!(page.contains("popovertarget=\"exchange-filter-menu-0\""));
        assert!(page.contains("id=\"exchange-filter-menu-7\""));
        assert!(page.contains("class=\"search exchange__search\""));
        assert!(page.contains("name=\"category\" value=\"items\""));
        assert_eq!(
            page.matches("class=\"exchange__item\"").count(),
            EXCHANGE_ITEM_LIMIT
        );
        assert_eq!(
            page.matches("class=\"exchange__item-art\"").count(),
            EXCHANGE_ITEM_LIMIT
        );
        assert_eq!(
            page.matches("class=\"exchange__item-label\">Item name</span>")
                .count(),
            EXCHANGE_ITEM_LIMIT
        );
        assert!(!page.contains("<select"));
        assert!(!page.contains("href=\"#\""));
        assert_eq!(
            ExchangeCategory::from_query(Some("jobs")),
            ExchangeCategory::Jobs
        );
        assert_eq!(
            ExchangeCategory::from_query(Some("missing")),
            ExchangeCategory::Assets
        );
    }

    #[test]
    fn f19_listings_page_stacks_eight_recent_carousels() {
        let (_directory, store) = fixture();
        let assets = AssetUrls::from_store(&store).unwrap();
        let i18n = I18n::builtin("en", false).unwrap();
        let page = listings_page(Locale::En, &i18n, &assets).into_string();

        assert!(
            page.len() < 100_000,
            "listings page is {} bytes",
            page.len()
        );
        assert!(page.contains("<title>Listings \u{00b7} Decay</title>"));
        assert!(page.contains("<h1 class=\"visually-hidden\">Listings</h1>"));
        assert!(page.contains("<div class=\"home-sections\">"));
        assert_eq!(
            page.matches("class=\"carousel\" data-carousel=\"\"")
                .count(),
            8
        );
        assert_eq!(page.matches("class=\"section-heading__link\"").count(), 8);
        assert_eq!(page.matches("class=\"carousel__arrow\"").count(), 16);
        assert_eq!(
            page.matches("class=\"game-card\"").count(),
            LISTING_SECTIONS.len() * LISTINGS_CAROUSEL_LIMIT
        );
        assert_eq!(
            page.matches("class=\"game-card\" href=\"/games/1/placeholder-game-name\"")
                .count(),
            LISTING_SECTIONS.len() * LISTINGS_CAROUSEL_LIMIT
        );
        for (slug, _, href) in LISTING_SECTIONS {
            assert!(page.contains(&format!("id=\"{slug}-heading\"")));
            assert!(page.contains(&format!("id=\"{slug}-rail\"")));
            assert!(page.contains(&format!("aria-labelledby=\"{slug}-heading\"")));
            assert!(page.contains(&format!("aria-controls=\"{slug}-rail\"")));
            assert!(page.contains(&format!("class=\"section-heading__link\" href=\"{href}\"")));
        }
        for heading in [
            "Featured",
            "Popular",
            "Trending",
            "Promising",
            "Play with Friends",
            "Most Returned To",
            "Most Earning",
            "Most Rated",
        ] {
            assert!(page.contains(heading));
        }
        assert!(!page.contains(" href=\"#\""));
        assert!(!page.contains("<script>"));
        assert!(!page.contains("onclick="));
        assert!(!page.contains("http://"));
        assert!(!page.contains("https://"));
    }

    #[test]
    fn f19_discover_and_recent_pages_are_standalone_recommended_walls() {
        let (_directory, store) = fixture();
        let assets = AssetUrls::from_store(&store).unwrap();
        let i18n = I18n::builtin("en", false).unwrap();
        for (title_key, heading_id, path, title) in [
            (
                "discover.popular.title",
                "popular-heading",
                "/discover/popular",
                "Popular",
            ),
            (
                "discover.trending.title",
                "trending-heading",
                "/discover/trending",
                "Trending",
            ),
            (
                "discover.promising.title",
                "promising-heading",
                "/discover/promising",
                "Promising",
            ),
            (
                "discover.recommended.title",
                "discover-recommended-heading",
                "/discover/recommended",
                "Recommended",
            ),
            (
                "home.favourites.heading",
                "favourites-heading",
                "/discover/favourites",
                "Favourites",
            ),
            ("home.recent.heading", "recent-heading", "/recent", "Recent"),
        ] {
            let page = recommended_page(Locale::En, &i18n, &assets, title_key, heading_id, path)
                .into_string();
            assert!(page.len() < 100_000);
            assert!(page.contains(&format!("<title>{title} \u{00b7} Decay</title>")));
            assert!(page.contains(&format!(
                "<h1 class=\"page-title\" id=\"{heading_id}\">{title}</h1>"
            )));
            assert_eq!(page.matches("<h1").count(), 1);
            assert!(!page.contains("class=\"section-heading\""));
            assert!(!page.contains("class=\"section-heading__link\""));
            assert!(!page.contains("data-carousel"));
            assert_eq!(page.matches("class=\"recommended__grid\"").count(), 1);
            assert_eq!(
                page.matches("data-recommended-item").count(),
                HOME_RECOMMENDED_BATCH
            );
            assert_eq!(
                page.matches("class=\"game-card\"").count(),
                HOME_RECOMMENDED_BATCH
            );
            assert!(page.contains("data-recommended-more=\"\""));
            assert!(!page.contains("data-recommended-sentinel"));
            assert!(
                page.contains(&format!("href=\"{path}\" aria-current=\"page\""))
                    || path == "/recent"
                    || path == "/discover/favourites"
            );
        }
    }

    #[test]
    fn f19_recommended_feed_batches_are_bounded() {
        let i18n = I18n::builtin("en", false).unwrap();
        let first = recommended_items(Locale::En, &i18n, 0, HOME_RECOMMENDED_BATCH).into_string();
        assert_eq!(
            first.matches("data-recommended-item").count(),
            HOME_RECOMMENDED_BATCH
        );
        assert!(!first.contains("data-recommended-item=\"\" aria-hidden=\"true\""));
        assert_eq!(
            first
                .matches("class=\"game-card\" href=\"/games/1/placeholder-game-name\"")
                .count(),
            HOME_RECOMMENDED_BATCH
        );
        assert!(first.contains(">Legacy<"));

        let tail = recommended_items(Locale::En, &i18n, 380, HOME_RECOMMENDED_BATCH).into_string();
        assert_eq!(tail.matches("data-recommended-item").count(), 20);
        assert!(
            recommended_items(Locale::En, &i18n, HOME_RECOMMENDED_TOTAL, 40)
                .into_string()
                .is_empty()
        );
    }

    #[test]
    fn f19_friends_section_shows_only_requests_without_friends() {
        let i18n = I18n::builtin("en", false).unwrap();
        let markup = friends_section(Locale::En, &i18n, 0).into_string();
        assert_eq!(markup.matches("class=\"friend\"").count(), 1);
        assert_eq!(markup.matches("class=\"friend__name\"").count(), 1);
        assert!(markup.contains("href=\"/friends/requests\""));
        assert!(markup.contains(">Friend Requests<"));
        assert!(!markup.contains("Display Name"));
    }

    #[test]
    fn f19_friends_section_is_capped_at_fourteen() {
        let i18n = I18n::builtin("en", false).unwrap();
        let markup = friends_section(Locale::En, &i18n, usize::MAX).into_string();
        assert_eq!(
            markup.matches("class=\"friend\"").count(),
            HOME_FRIEND_LIMIT + 1
        );
        assert_eq!(markup.matches(">Display Name<").count(), HOME_FRIEND_LIMIT);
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
            assert!(page.contains("aria-label=\"United States\""));
            assert!(page.contains("class=\"profile__flag-icon\""));
            assert!(!page.contains(">US<"));
            assert!(page.contains(">18+<"));
            assert!(page.contains("href=\"?tab=about\" aria-current=\"page\""));
            assert!(page.contains("href=\"?tab=design\""));
            assert!(page.contains("class=\"profile__stats\""));
            assert_eq!(page.matches("class=\"profile__stat\"").count(), 3);
            let mutual_friends = page.find(">0 Mutual Friends<").unwrap();
            let mutual_followers = page.find(">0 Mutual Followers<").unwrap();
            let followers = page.find(">0 Followers<").unwrap();
            assert!(mutual_friends < mutual_followers && mutual_followers < followers);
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
        assert!(!other.contains("data-profile-edit"));
        assert!(!other.contains("data-confirm-label"));
        assert!(!own.contains("popovertarget=\"profile-actions\""));
        assert!(!own.contains("data-profile-action"));
        assert_eq!(own.matches("class=\"profile__edit\"").count(), 3);
        assert!(own.contains("popovertarget=\"profile-display-name-prompt\""));
        assert!(own.contains("popovertarget=\"profile-username-prompt\""));
        assert!(own.contains("popovertarget=\"profile-meta-prompt\""));
        assert!(own.contains("role=\"dialog\""));
        assert_eq!(own.matches("popovertargetaction=\"hide\"").count(), 6);
        assert_eq!(
            own.matches("class=\"exchange-filter profile__select\"")
                .count(),
            2
        );
        assert_eq!(
            own.matches("type=\"radio\"").count(),
            PROFILE_COUNTRIES.len() + PROFILE_AGE_BANDS.len()
        );
        assert!(own.contains("id=\"profile-country-menu\""));
        assert!(own.contains("id=\"profile-age-band-menu\""));
        assert!(own.contains("aria-controls=\"profile-country-menu\""));
        assert!(own.contains("name=\"profile-country\""));
        assert!(own.contains("name=\"profile-age-band\""));
        assert!(own.contains(">United States</span>"));
        assert!(own.contains("value=\"United States\""));
        assert!(own.contains("value=\"Zimbabwe\""));
        assert!(own.contains("value=\"13–15\""));
        assert!(own.contains("value=\"21+\""));
        assert!(!own.contains("value=\"5–8\""));
        assert!(!own.contains("value=\"9–12\""));
        assert!(!other.contains("profile-display-name-prompt"));
        assert!(!other.contains("profile-username-prompt"));
        assert!(!other.contains("profile-meta-prompt"));
        assert!(other.contains(">Friend<"));
        assert!(other.contains("data-profile-action=\"follow\""));
        assert!(other.contains("data-profile-action=\"message\""));
        assert!(other.contains(">Follow<"));
        assert!(other.contains(">Message<"));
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
            ProfileTab::Design,
        )
        .into_string();
        assert!(page.contains("href=\"?tab=design\" aria-current=\"page\""));
        assert!(!page.contains("href=\"?tab=about\" aria-current=\"page\""));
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
            ProfileTab::About,
        )
        .into_string();
        assert!(page.contains("class=\"profile__handle\">@different-name</p>"));
        assert!(page.contains("class=\"profile__name\" id=\"profile-name\">Different Name</h1>"));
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
        };
        let page = settings_page(Locale::En, &i18n, &assets, &view).into_string();
        assert!(page.contains("id=\"settings-panel-account\""));
        assert!(page.contains("id=\"settings-panel-security\""));
        assert!(page.contains("id=\"settings-panel-danger\""));
        assert!(!page.contains("settings-panel-storage"));
        assert!(!page.contains("settings-panel-sessions"));
        assert!(page.contains("Active sessions"));
        assert!(page.contains("Editor / player"));
        assert!(page.contains("This browser"));
        assert!(page.contains("method=\"post\" action=\"/settings/delete\""));
        assert!(page.contains("name=\"confirm\""));
        assert!(page.contains("Type delete to confirm"));
        assert!(page.contains("type=\"radio\" name=\"settings-section\""));
        assert!(page.contains("name=\"csrf_token\" value=\"token\""));
        assert!(page.contains("/settings/devices/revoke"));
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
}

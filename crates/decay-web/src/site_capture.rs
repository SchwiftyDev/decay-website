//! The site capture: every public page the edge serves, rendered from the site's own rows (I6).
//!
//! The fallback capture is the two shells R-DEGRADE names; this one is the site. It renders:
//!
//! * the fallback pages, unchanged (`/`, `/home/`, `/character/`, the 404 shell);
//! * the copy pages (`about`, `help`, `privacy`, `terms`, `news`, `cookies`, `docs/agent`), in the same chrome the
//!   origin serves, so an edge page and an origin page are one design rather than two;
//! * `/market/`, from the same page of rows the origin renders;
//! * `/games/`, and one page per visible game at `/games/<number>/<handle>/`, from the same rows and the same view
//!   builders the routes use.
//!
//! Nothing here is a second renderer. The templates, the market query, the card shape and the game detail view are the
//! route's own; what this module adds is the loop that walks the rows and the capture writer that names each page by its
//! hash. A page that reads a session (the signed-in home, the editor, settings) is deliberately absent: it is the
//! origin's, and the edge proxies it.
//!
//! @requirements F-19, F-24, D47

use std::fs;
use std::path::Path;

use crate::app::AppState;
use crate::data::games::{GameCard, GameCursor, PgGames};
use crate::data::market::{MarketQuery, PAGE_LIMIT as MARKET_PAGE, PgMarket};
use crate::error::{Error, Result};
use crate::i18n::Locale;
use crate::render::{Manifest, write_capture};
use crate::routes::games::detail_view;
use crate::routes::market_pages::{card, owners_of};
use crate::servers::{self, Answer, Hosting, Visibility};
use crate::templates::{
    GamesView, MarketPageView, game_detail_page, games_page, market_page, prose_page,
};

/// The copy pages, in the order they are rendered: prose file, request path, title, and the page's own rail entry.
///
/// `/news` and `/docs/agent` are here for the same reason `/about` is: they are static prose the edge serves, and a
/// path that lives only on the Pages project is a path that stops answering when the apex moves.
pub const COPY_PAGES: &[(&str, &str, &str, Option<&str>)] = &[
    ("about", "/about/", "About Decay", None),
    ("news", "/news/", "News", None),
    ("help", "/help/", "Help", None),
    ("privacy", "/privacy/", "Privacy", None),
    ("terms", "/terms/", "Terms", None),
    ("cookies", "/cookies/", "Cookies", None),
    (
        "agent",
        "/docs/agent/",
        "Drive the editor from an agent",
        None,
    ),
];

/// How many games one capture renders. The platform's own ceiling is twenty games per account, and the list page is
/// one page; a cap here keeps a runaway row set from turning a publish into a thousand-object render.
pub const GAME_LIMIT: i64 = 200;

/// Render every public page and write the capture under `out`.
///
/// # Errors
///
/// A prose file that cannot be read, or an asset the chrome names that the static tree does not hold, refuses the
/// render rather than publishing a page with a missing stylesheet.
pub async fn write(state: &AppState, out: &Path, pages_dir: &Path) -> Result<Manifest> {
    let mut pages = crate::render::fallback_pages(Locale::En, &state.i18n, &state.asset_urls);

    for (slug, path, title, current) in COPY_PAGES {
        let source = pages_dir.join(format!("{slug}.html"));
        let body = fs::read_to_string(&source)
            .map_err(|error| Error::Config(format!("{}: {error}", source.display())))?;
        let markup = prose_page(
            Locale::En,
            &state.i18n,
            &state.asset_urls,
            title,
            *current,
            &body,
        );
        pages.push(((*path).to_owned(), 200, markup.into_string()));
    }

    pages.push(market(state).await);
    pages.extend(games(state).await);

    write_capture(out, "product", pages)
}

/// `/market/`: the first page of visible assets, from the same query the route makes.
async fn market(state: &AppState) -> (String, u16, String) {
    let mut view = MarketPageView::default();
    if let Some(db) = state.db.as_ref() {
        let query = MarketQuery {
            limit: MARKET_PAGE,
            ..MarketQuery::default()
        };
        match PgMarket::new(db.pool().clone()).page(&query).await {
            Ok(Ok(page)) => {
                let owners = owners_of(state, &page.items).await;
                view.cards = page
                    .items
                    .iter()
                    .map(|asset| card(asset, &owners))
                    .collect();
            }
            // A capture is not the place to fail a publish because the market query hiccuped: the page still exists
            // with its heading and its search form, and the next publish-triggered render fills it.
            Ok(Err(error)) => {
                tracing::error!(error = %error, "the market page was refused for the capture");
            }
            Err(error) => {
                tracing::error!(error = %error, "the market page could not be read for the capture");
            }
        }
    }
    (
        "/market/".to_owned(),
        200,
        market_page(Locale::En, &state.i18n, &state.asset_urls, &view).into_string(),
    )
}

/// `/games/` and one page per visible game.
async fn games(state: &AppState) -> Vec<(String, u16, String)> {
    let Some(db) = state.db.as_ref() else {
        return vec![(
            "/games/".to_owned(),
            200,
            games_page(
                Locale::En,
                &state.i18n,
                &state.asset_urls,
                &GamesView::default(),
            )
            .into_string(),
        )];
    };
    let store = PgGames::new(db.pool().clone());
    // Every row, one page at a time, because a capture that stopped at the first page would make page twenty a 404
    // the moment the origin is not there to answer it.
    let mut cards: Vec<GameCard> = Vec::new();
    let mut after: Option<GameCursor> = None;
    loop {
        let mut page = match store.page(after.as_ref(), 64).await {
            Ok(page) => page,
            Err(error) => {
                tracing::error!(error = %error, "the game list could not be read for the capture");
                break;
            }
        };
        if page.is_empty() {
            break;
        }
        let last = page.last().and_then(|card| GameCursor::new(&card.handle));
        cards.append(&mut page);
        after = last;
        if after.is_none() || i64::try_from(cards.len()).unwrap_or(GAME_LIMIT) >= GAME_LIMIT {
            break;
        }
    }

    let mut pages = Vec::with_capacity(cards.len() + 1);
    let list = GamesView {
        cards: cards.iter().map(crate::routes::games::card_view).collect(),
        next: None,
        claim: None,
    };
    pages.push((
        "/games/".to_owned(),
        200,
        games_page(Locale::En, &state.i18n, &state.asset_urls, &list).into_string(),
    ));

    let section = servers::section(Hosting::Client, Visibility::Listed, Answer::NoDirectory);
    for card in &cards {
        let Ok(Some(detail)) = store.find_number(card.number).await else {
            continue;
        };
        let view = detail_view(&detail, None, false, section.clone());
        pages.push((
            format!("/games/{}/{}/", detail.number, detail.handle),
            200,
            game_detail_page(Locale::En, &state.i18n, &state.asset_urls, &view).into_string(),
        ));
    }
    pages
}

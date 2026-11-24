//! `/exchange` is the catalog (D10).
//!
//! The old page was a loading shell: six categories, forty-eight empty tiles and a filter menu with nothing in it.
//! The catalog now exists at `/catalog`, so this path redirects there permanently instead of painting a second,
//! emptier catalog. Bookmarks and old links keep working; there is one place where assets are listed.

use axum::response::Redirect;

/// Send a reader to the catalog.
pub async fn exchange() -> Redirect {
    Redirect::permanent("/catalog")
}

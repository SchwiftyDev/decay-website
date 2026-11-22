//! Who is asking, for the shell's account chip and nothing else.
//!
//! The chrome needs to know whether to draw "Sign in" or the account menu, and that is the only question this module
//! answers. It is request-scoped rather than threaded through every page function: a layout is rendered inside a
//! request, the viewer is a property of that request, and a task-local says so once instead of adding a parameter to
//! thirty templates and their handlers.
//!
//! The lookup is gated on the `decay_viewer` hint, so an anonymous visitor costs one cookie parse and no store read.
//! A hint with no session behind it is signed out: the hint is a hint, never an authorization.

use axum::extract::{Request, State};
use axum::http::{HeaderMap, header};
use axum::middleware::Next;
use axum::response::{IntoResponse, Response};

use crate::app::AppState;
use crate::auth::session::{has_viewer_hint, token_from_cookie_header, viewer_hint_cookie};
use crate::data::accounts::Accounts;

/// What the shell knows about the visitor.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub enum Viewer {
    /// No live session: the shell offers sign in and sign up.
    #[default]
    SignedOut,
    /// A live session: the shell offers the account and sign out.
    SignedIn {
        /// The display name when chosen, otherwise the handle. Never the pseudonym: it is not a display name.
        label: Option<String>,
        /// Whether the account has finished the profile step. False means the site will only serve `/welcome`, the
        /// sign-out page and the assets needed to draw them.
        complete: bool,
    },
}

impl Viewer {
    /// Whether a session backed this request.
    #[must_use]
    pub const fn signed_in(&self) -> bool {
        matches!(self, Self::SignedIn { .. })
    }

    /// The account's display name, when it has one.
    #[must_use]
    pub fn label(&self) -> Option<&str> {
        match self {
            Self::SignedIn { label, .. } => label.as_deref(),
            Self::SignedOut => None,
        }
    }

    /// Whether this is a signed-in account that still has to answer the profile step.
    #[must_use]
    pub const fn needs_profile(&self) -> bool {
        matches!(self, Self::SignedIn { complete: false, .. })
    }
}

tokio::task_local! {
    static VIEWER: Viewer;
}

/// The viewer for the request being handled. Outside a request, signed out.
#[must_use]
pub fn current() -> Viewer {
    VIEWER.try_with(Clone::clone).unwrap_or_default()
}

/// Resolve the viewer once per request and make it visible to the templates.
///
/// This is also where an unfinished account is stopped. A Discord sign-in creates an account before the person has
/// chosen a name or a birthday, and until they have, there is nothing to show them: every page is replaced by
/// `/welcome`, apart from the sign-out page and the assets and provider routes needed to reach it. The rule lives
/// here rather than in thirty handlers because it is one question - has this session finished its account? - and one
/// answer, applied once.
pub async fn attach(State(state): State<AppState>, request: Request, next: Next) -> Response {
    let viewer = resolve(&state, request.headers()).await;
    if viewer.needs_profile() && !profile_path(request.uri().path()) {
        let mut response = axum::response::Redirect::to("/welcome").into_response();
        response
            .headers_mut()
            .insert(header::CACHE_CONTROL, header::HeaderValue::from_static("no-store"));
        return response;
    }
    let signed_in = viewer.signed_in();
    let mut response = VIEWER.scope(viewer, next.run(request)).await;
    // Re-state the hint on every signed-in response. A session issued before the hint became readable still carries an
    // HttpOnly copy, and only the page can use the readable one, so without this a visitor would stay "signed out" on
    // the static pages until they happened to sign in again.
    if signed_in
        && let Ok(hint) = viewer_hint_cookie()
    {
        response.headers_mut().append(header::SET_COOKIE, hint);
    }
    response
}

/// Paths an unfinished account may still reach: the profile step itself, the way out, and the plumbing that draws
/// them. Everything else - the rail, the store, settings, the device approval - waits until the account exists.
fn profile_path(path: &str) -> bool {
    // The stylesheets used to sit here as bare paths; they are content-addressed under `/static/` now, which the
    // prefix list below already allows.
    const EXACT: [&str; 5] = [
        "/welcome",
        "/signout",
        "/robots.txt",
        "/healthz",
        "/readyz",
    ];
    if EXACT.contains(&path) {
        return true;
    }
    // The provider round trip only. `/auth/device` is deliberately absent: approving an editor is something an
    // account does, and a half-made account has not finished being one yet.
    const PREFIX: [&str; 5] = ["/auth/discord/", "/assets/", "/static/", "/favicon", "/.well-known/"];
    PREFIX.iter().any(|prefix| path.starts_with(prefix))
}

async fn resolve(state: &AppState, headers: &HeaderMap) -> Viewer {
    let Some(raw) = headers
        .get(header::COOKIE)
        .and_then(|value| value.to_str().ok())
    else {
        return Viewer::SignedOut;
    };
    if !has_viewer_hint(raw) {
        return Viewer::SignedOut;
    }
    let Some(token) = token_from_cookie_header(raw) else {
        return Viewer::SignedOut;
    };
    let Some(session) = state.sessions.get(&token).await.ok().flatten() else {
        return Viewer::SignedOut;
    };
    if !session.is_valid_at(state.now()) {
        return Viewer::SignedOut;
    }
    match state.db.as_ref() {
        Some(db) => match Accounts::new(db.pool().clone())
            .find_by_pseudonym(session.subject.as_str())
            .await
            .ok()
            .flatten()
        {
            Some(account) => Viewer::SignedIn {
                label: account.preferred_name().map(str::to_owned),
                complete: account.profile_complete(),
            },
            // A session whose account row is gone is not a session any more. Treating it as signed out is what stops
            // a deleted account from holding a live-looking chrome.
            None => Viewer::SignedOut,
        },
        None => Viewer::SignedIn {
            label: None,
            complete: false,
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn f04_a_default_viewer_is_signed_out() {
        let viewer = Viewer::default();
        assert!(!viewer.signed_in());
        assert!(current() == Viewer::SignedOut);
        assert!(viewer.label().is_none());
        assert!(!viewer.needs_profile());
    }

    #[test]
    fn f04_an_unfinished_account_reaches_only_the_profile_step() {
        let unfinished = Viewer::SignedIn {
            label: None,
            complete: false,
        };
        assert!(unfinished.needs_profile());
        for path in [
            "/welcome",
            "/signout",
            "/auth/discord/callback",
            "/assets/x/y.css",
            "/robots.txt",
        ] {
            assert!(profile_path(path), "{path} must stay reachable");
        }
        for path in ["/home", "/settings", "/store", "/signup", "/auth/device"] {
            assert!(!profile_path(path), "{path} must wait for a finished account");
        }
    }

    #[tokio::test]
    async fn f04_the_viewer_is_scoped_to_its_request() {
        VIEWER
            .scope(
                Viewer::SignedIn {
                    label: Some("moon".to_owned()),
                    complete: true,
                },
                async {
                    assert!(current().signed_in());
                    assert_eq!(current().label(), Some("moon"));
                },
            )
            .await;
        assert!(!current().signed_in());
    }
}

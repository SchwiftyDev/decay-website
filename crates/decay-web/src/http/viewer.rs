//! Who is asking, for the shell's account chip and nothing else.
//!
//! The chrome needs to know whether to draw "Sign in" or the account menu, and that is the only question this module
//! answers. It is request-scoped rather than threaded through every page function: a layout is rendered inside a
//! request, the viewer is a property of that request, and a task-local says so once instead of adding a parameter to
//! thirty templates and their handlers.
//!
//! The `decay_viewer` hint is an optimization: it lets an anonymous visitor skip a store read. A session cookie without
//! the hint still resolves, so a session issued before the hint existed recovers its chrome instead of staying signed out.
//! A hint with no session behind it is signed out: the hint is a hint, never an authorization.

use axum::extract::{Request, State};
use axum::http::{HeaderMap, header};
use axum::middleware::Next;
use axum::response::{IntoResponse, Response};

use crate::app::AppState;
use crate::auth::session::{
    clear_viewer_hint_cookie, has_viewer_hint, token_from_cookie_header, viewer_hint_cookie,
};
use crate::data::accounts::Accounts;

/// What the shell knows about the visitor.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub enum Viewer {
    /// No live session: the shell offers sign in and sign up.
    #[default]
    SignedOut,
    /// A live session: the shell offers the account and sign out.
    SignedIn {
        /// The chrome label: `@handle` when the account has one, otherwise its display name. Never the pseudonym.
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

    /// The account's chrome label, when it has a handle or display name.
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
        matches!(
            self,
            Self::SignedIn {
                complete: false,
                ..
            }
        )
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
    let had_hint = request
        .headers()
        .get(header::COOKIE)
        .and_then(|value| value.to_str().ok())
        .is_some_and(has_viewer_hint);
    let viewer = resolve(&state, request.headers()).await;
    if viewer.needs_profile() && !profile_path(request.uri().path()) {
        let mut response = axum::response::Redirect::to("/welcome").into_response();
        response.headers_mut().insert(
            header::CACHE_CONTROL,
            header::HeaderValue::from_static("no-store"),
        );
        return response;
    }
    let signed_in = viewer.signed_in();
    let mut response = VIEWER.scope(viewer, next.run(request)).await;
    // A request can begin signed in and end as a sign-out or erasure. The handler's clear cookie must win: appending
    // the hint after `cleared` would undo it, leaving a stale "signed in" hint for the next request.
    let cleared_by_handler = response
        .headers()
        .get_all(header::SET_COOKIE)
        .iter()
        .filter_map(|value| value.to_str().ok())
        .any(|value| {
            value.starts_with("decay_viewer=;") || value.starts_with("__Host-decay_session=;")
        });
    if signed_in && !cleared_by_handler {
        // Re-state the hint so a session that predates the hint recovers its chrome and an existing hint keeps its TTL.
        if let Ok(hint) = viewer_hint_cookie() {
            response.headers_mut().append(header::SET_COOKIE, hint);
        }
    } else if !signed_in && had_hint && !cleared_by_handler {
        // A hint with no live session behind it is stale. Clearing it stops every anonymous request from paying for a
        // session lookup; a surviving session cookie can still recover the hint on a later request.
        if let Ok(hint) = clear_viewer_hint_cookie() {
            response.headers_mut().append(header::SET_COOKIE, hint);
        }
    }
    response
}

/// Paths an unfinished account may still reach: the profile step itself, the way out, and the plumbing that draws
/// them. Everything else - the rail, the store, settings, the device approval - waits until the account exists.
fn profile_path(path: &str) -> bool {
    // The stylesheets used to sit here as bare paths; they are content-addressed under `/static/` now, which the
    // prefix list below already allows.
    const EXACT: [&str; 5] = ["/welcome", "/signout", "/robots.txt", "/healthz", "/readyz"];
    // The provider round trip only. `/auth/device` is deliberately absent: approving an editor is something an
    // account does, and a half-made account has not finished being one yet.
    const PREFIX: [&str; 5] = [
        "/auth/discord/",
        "/assets/",
        "/static/",
        "/favicon",
        "/.well-known/",
    ];
    if EXACT.contains(&path) {
        return true;
    }
    PREFIX.iter().any(|prefix| path.starts_with(prefix))
}

async fn resolve(state: &AppState, headers: &HeaderMap) -> Viewer {
    let Some(raw) = headers
        .get(header::COOKIE)
        .and_then(|value| value.to_str().ok())
    else {
        return Viewer::SignedOut;
    };
    let Some(token) = token_from_cookie_header(raw) else {
        return Viewer::SignedOut;
    };
    let session = match state.sessions.get(&token).await {
        Ok(Some(session)) => session,
        Ok(None) => return Viewer::SignedOut,
        // A cookie has a session behind it but the store cannot answer. Treating that as signed out would erase the
        // viewer hint and show "Sign in" for the length of an outage; the handlers still decide what may load.
        Err(error) => {
            tracing::error!(error = %error, "session could not be read for the viewer");
            return Viewer::SignedIn {
                label: None,
                complete: true,
            };
        }
    };
    if !session.is_valid_at(state.now()) {
        return Viewer::SignedOut;
    }
    match state.db.as_ref() {
        Some(db) => match Accounts::new(db.pool().clone())
            .find_by_pseudonym(session.subject.as_str())
            .await
        {
            Ok(Some(account)) => Viewer::SignedIn {
                label: account.chrome_label(),
                complete: account.profile_complete(),
            },
            // A session whose account row is gone is not a session any more. Treating it as signed out is what stops
            // a deleted account from holding a live-looking chrome.
            Ok(None) => Viewer::SignedOut,
            // An unreadable account is not a deleted account. The chrome keeps the session it already had rather than
            // showing "Sign in" during a database outage; the handler still decides whether the page itself can load.
            Err(error) => {
                tracing::error!(error = %error, "account could not be read for the viewer");
                Viewer::SignedIn {
                    label: None,
                    complete: true,
                }
            }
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
            assert!(
                !profile_path(path),
                "{path} must wait for a finished account"
            );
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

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
use axum::response::Response;

use crate::app::AppState;
use crate::auth::session::{has_viewer_hint, token_from_cookie_header};
use crate::data::accounts::Accounts;

/// What the shell knows about the visitor.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub enum Viewer {
    /// No live session: the shell offers sign in and sign up.
    #[default]
    SignedOut,
    /// A live session: the shell offers the account and sign out.
    SignedIn {
        /// The handle when the account has one, otherwise nothing. Never the pseudonym: it is not a display name.
        label: Option<String>,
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
            Self::SignedIn { label } => label.as_deref(),
            Self::SignedOut => None,
        }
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
pub async fn attach(State(state): State<AppState>, request: Request, next: Next) -> Response {
    let viewer = resolve(&state, request.headers()).await;
    VIEWER.scope(viewer, next.run(request)).await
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
    let label = match state.db.as_ref() {
        Some(db) => Accounts::new(db.pool().clone())
            .find_by_pseudonym(session.subject.as_str())
            .await
            .ok()
            .flatten()
            .and_then(|account| account.handle),
        None => None,
    };
    Viewer::SignedIn { label }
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
    }

    #[tokio::test]
    async fn f04_the_viewer_is_scoped_to_its_request() {
        VIEWER
            .scope(
                Viewer::SignedIn {
                    label: Some("moon".to_owned()),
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

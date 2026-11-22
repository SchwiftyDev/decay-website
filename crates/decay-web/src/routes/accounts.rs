//! Signup and sign-in endpoints (A1c).
//!
//! Both are POST-only and both fail closed. With no database configured the
//! answer is 503 rather than a form that cannot work; with the breach checker
//! unavailable the answer is a refusal rather than an unchecked password.
//!
//! Cross-origin writes are refused before these handlers run: `http::guard`
//! applies the host and `Origin` policy to every unsafe method. A session-bound
//! CSRF token is added with the GET form pages, which do not exist yet; until
//! then a browser form post is accepted only same-origin.
//!
//! @requirements F-04, F-05, F-07

use axum::extract::{Form, Query, State};
use axum::http::{HeaderMap, HeaderValue, StatusCode, header};
use axum::response::{Html, IntoResponse, Response};
use serde::Deserialize;

use crate::app::AppState;
use crate::auth::password::{PasswordPolicy, UnavailableBreachChecker};
use crate::auth::registration::{SignInOutcome, SignupOutcome, SignupRequest, sign_in, signup};
use crate::auth::session::{session_cookie, viewer_hint_cookie};
use crate::crypto::random_bytes;
use crate::data::accounts::Accounts;
use crate::error::{Error, Result};
use crate::templates::{codes_page, signin_page, signup_page};

/// What the signup form posts.
#[derive(Debug, Deserialize)]
pub struct SignupForm {
    /// Requested handle.
    pub handle: String,
    /// Chosen password.
    pub password: String,
}

/// What the sign-in form posts.
#[derive(Debug, Deserialize)]
pub struct SignInForm {
    /// Handle.
    pub handle: String,
    /// Password.
    pub password: String,
}

/// Create an account and reply with its ten one-time codes.
pub async fn signup_endpoint(
    State(state): State<AppState>,
    headers: HeaderMap,
    Form(form): Form<SignupForm>,
) -> Response {
    let locale = crate::routes::device::locale(&state, &headers);
    let Some(db) = state.db.as_ref() else {
        return signup_refusal(
            &state,
            locale,
            "auth.signin.unavailable",
            StatusCode::SERVICE_UNAVAILABLE,
        );
    };
    let accounts = Accounts::new(db.pool().clone());
    let pseudonym = match mint_pseudonym() {
        Ok(pseudonym) => pseudonym,
        Err(error) => return problem(StatusCode::INTERNAL_SERVER_ERROR, &error.to_string()),
    };
    let request = SignupRequest {
        handle: form.handle,
        password: form.password,
        pseudonym,
    };
    let outcome = signup(
        &accounts,
        &PasswordPolicy::default(),
        &UnavailableBreachChecker,
        &request,
        state.now(),
    )
    .await;
    match outcome {
        Ok(SignupOutcome::Created { account, codes }) => {
            let handle = account.handle.clone().unwrap_or_default();
            let shown: Vec<String> = codes
                .iter()
                .map(crate::data::accounts::RecoveryCode::display)
                .collect();
            page(
                locale,
                codes_page(locale, &state.i18n, &state.asset_urls, &handle, &shown),
                StatusCode::CREATED,
            )
        }
        Ok(SignupOutcome::HandleTaken) => signup_refusal(
            &state,
            locale,
            "auth.signup.handle_taken",
            StatusCode::CONFLICT,
        ),
        Ok(SignupOutcome::Refused(reason)) => page(
            locale,
            signup_page(
                locale,
                &state.i18n,
                &state.asset_urls,
                Some(&reason),
                state.discord.is_some(),
            ),
            StatusCode::BAD_REQUEST,
        ),
        Err(error) => {
            tracing::error!(error = %error, "signup failed");
            signup_refusal(
                &state,
                locale,
                "auth.signin.unavailable",
                StatusCode::SERVICE_UNAVAILABLE,
            )
        }
    }
}

/// Verify a handle and password and set the session cookie.
pub async fn signin_endpoint(
    State(state): State<AppState>,
    headers: HeaderMap,
    Form(form): Form<SignInForm>,
) -> Response {
    let locale = crate::routes::device::locale(&state, &headers);
    let Some(db) = state.db.as_ref() else {
        return signin_refusal(
            &state,
            locale,
            "auth.signin.unavailable",
            StatusCode::SERVICE_UNAVAILABLE,
        );
    };
    let accounts = Accounts::new(db.pool().clone());
    let ttl = state.settings.security.session_ttl_secs;
    match sign_in(
        &accounts,
        &state.sessions,
        &form.handle,
        &form.password,
        ttl,
    )
    .await
    {
        Ok(SignInOutcome::SignedIn { account, issued }) => {
            signin_response(&SignInOutcome::SignedIn { account, issued }, ttl)
        }
        Ok(SignInOutcome::Refused) => signin_refusal(
            &state,
            locale,
            "auth.signin.failed",
            StatusCode::UNAUTHORIZED,
        ),
        Err(error) => {
            tracing::error!(error = %error, "sign-in failed");
            signin_refusal(
                &state,
                locale,
                "auth.signin.unavailable",
                StatusCode::SERVICE_UNAVAILABLE,
            )
        }
    }
}

/// Map a signup outcome to a response. The codes appear in this body once.
pub fn signup_response(outcome: &SignupOutcome) -> Response {
    match outcome {
        SignupOutcome::Created { account, codes } => {
            let mut body = format!(
                "account {} created. These ten codes are shown once.\n\n",
                account.handle.as_deref().unwrap_or("<handle released>")
            );
            for code in codes {
                body.push_str(&code.display());
                body.push('\n');
            }
            let mut response = (StatusCode::CREATED, body).into_response();
            response
                .headers_mut()
                .insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
            response.headers_mut().insert(
                header::CONTENT_TYPE,
                HeaderValue::from_static("text/plain; charset=utf-8"),
            );
            response
        }
        SignupOutcome::HandleTaken => problem(StatusCode::CONFLICT, "that name is taken"),
        SignupOutcome::Refused(reason) => problem(StatusCode::BAD_REQUEST, reason),
    }
}

/// Map a sign-in outcome to a response, setting the `__Host-` cookie on success.
pub fn signin_response(outcome: &SignInOutcome, ttl_secs: i64) -> Response {
    match outcome {
        SignInOutcome::SignedIn { issued, .. } => match session_cookie(&issued.token, ttl_secs) {
            Ok(cookie) => {
                let mut response = (StatusCode::SEE_OTHER, "signed in").into_response();
                let headers = response.headers_mut();
                headers.insert(header::SET_COOKIE, cookie);
                if let Ok(hint) = viewer_hint_cookie() {
                    headers.append(header::SET_COOKIE, hint);
                }
                headers.insert(header::LOCATION, HeaderValue::from_static("/home"));
                headers.insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
                response
            }
            Err(error) => problem(StatusCode::INTERNAL_SERVER_ERROR, &error.to_string()),
        },
        SignInOutcome::Refused => problem(
            StatusCode::UNAUTHORIZED,
            "that name and password do not match an account",
        ),
    }
}

fn problem(status: StatusCode, message: &str) -> Response {
    let mut response = (status, message.to_owned()).into_response();
    response
        .headers_mut()
        .insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    response.headers_mut().insert(
        header::CONTENT_TYPE,
        HeaderValue::from_static("text/plain; charset=utf-8"),
    );
    response
}

/// A public pseudonym with no relationship to the account id: 12 random bytes in
/// lower-case hex behind a prefix, which is inside the length and character
/// bounds `Pseudonym::parse` enforces.
pub fn mint_pseudonym() -> Result<String> {
    let bytes = random_bytes::<12>()?;
    let mut text = String::with_capacity(5 + 24);
    text.push_str("acct_");
    for byte in bytes {
        use std::fmt::Write as _;
        write!(&mut text, "{byte:02x}")
            .map_err(|error| Error::Config(format!("cannot format a pseudonym: {error}")))?;
    }
    Ok(text)
}

/// The sign-in form. `next` is where the browser should land afterwards, and the Discord start carries it through the
/// provider round trip so an editor waiting on a code is still there when the person comes back.
pub async fn login_page_endpoint(
    State(state): State<AppState>,
    headers: HeaderMap,
    Query(query): Query<crate::routes::discord::NextQuery>,
) -> Response {
    let locale = crate::routes::device::locale(&state, &headers);
    let next = query
        .next
        .as_deref()
        .and_then(crate::auth::discord::safe_next);
    let markup = signin_page(
        locale,
        &state.i18n,
        &state.asset_urls,
        None,
        next.as_deref(),
        state.discord.is_some(),
    );
    page(locale, markup, StatusCode::OK)
}

/// The sign-up form.
pub async fn signup_page_endpoint(State(state): State<AppState>, headers: HeaderMap) -> Response {
    let locale = crate::routes::device::locale(&state, &headers);
    let markup = signup_page(
        locale,
        &state.i18n,
        &state.asset_urls,
        None,
        state.discord.is_some(),
    );
    page(locale, markup, StatusCode::OK)
}

fn signin_refusal(
    state: &AppState,
    locale: crate::i18n::Locale,
    key: &str,
    status: StatusCode,
) -> Response {
    let message = state.i18n.t(locale, key);
    page(
        locale,
        signin_page(
            locale,
            &state.i18n,
            &state.asset_urls,
            Some(&message),
            None,
            state.discord.is_some(),
        ),
        status,
    )
}

fn signup_refusal(
    state: &AppState,
    locale: crate::i18n::Locale,
    key: &str,
    status: StatusCode,
) -> Response {
    let message = state.i18n.t(locale, key);
    page(
        locale,
        signup_page(
            locale,
            &state.i18n,
            &state.asset_urls,
            Some(&message),
            state.discord.is_some(),
        ),
        status,
    )
}

/// A form page: its own locale, never cached, never framed.
fn page(locale: crate::i18n::Locale, markup: maud::Markup, status: StatusCode) -> Response {
    let mut response = (status, Html(markup.into_string())).into_response();
    let headers = response.headers_mut();
    if let Ok(value) = HeaderValue::from_str(locale.tag()) {
        headers.insert(header::CONTENT_LANGUAGE, value);
    }
    headers.insert(header::VARY, HeaderValue::from_static("accept-language"));
    headers.insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    headers.insert(header::X_FRAME_OPTIONS, HeaderValue::from_static("DENY"));
    response
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::auth::session::SessionToken;
    use crate::data::accounts::{AccountRole, AccountRow, RecoveryCode};
    use crate::ids::Pseudonym;
    use uuid::Uuid;

    fn account() -> AccountRow {
        AccountRow {
            id: Uuid::nil(),
            user_number: 1,
            pseudonym: "acct_000000000000000000000000".to_owned(),
            handle: Some("moon".to_owned()),
            display_name: Some("Moon".to_owned()),
            date_of_birth: Some("2000-01-01".to_owned()),
            role: AccountRole::Player,
            state: "active".to_owned(),
        }
    }

    #[test]
    fn f04_signup_returns_the_codes_once_and_never_caches() {
        let codes = (0..crate::data::accounts::RECOVERY_CODE_COUNT)
            .map(|index| RecoveryCode {
                id: format!("{index:08x}"),
                secret: "ABCDEFGHJK".to_owned(),
            })
            .collect();
        let response = signup_response(&SignupOutcome::Created {
            account: account(),
            codes,
        });
        assert_eq!(response.status(), StatusCode::CREATED);
        assert_eq!(
            response.headers().get(header::CACHE_CONTROL).unwrap(),
            "no-store"
        );
    }

    #[test]
    fn f04_signup_refusals_map_to_form_statuses() {
        assert_eq!(
            signup_response(&SignupOutcome::HandleTaken).status(),
            StatusCode::CONFLICT
        );
        assert_eq!(
            signup_response(&SignupOutcome::Refused("too short".to_owned())).status(),
            StatusCode::BAD_REQUEST
        );
    }

    #[test]
    fn f05_signin_sets_the_host_cookie_and_redirects() {
        let token = SessionToken::generate().unwrap();
        let issued = crate::auth::session::IssuedSession {
            token,
            session: crate::auth::session::Session {
                subject: Pseudonym::parse("acct_000000000000000000000000").unwrap(),
                auth_level: crate::auth::session::AuthLevel::Authenticated,
                amr: vec![crate::auth::session::AuthMethod::Password],
                issued_at: 1_000,
                expires_at: 2_000,
                revoked_at: None,
            },
        };
        let response = signin_response(
            &SignInOutcome::SignedIn {
                account: account(),
                issued,
            },
            600,
        );
        assert_eq!(response.status(), StatusCode::SEE_OTHER);
        let cookie = response
            .headers()
            .get(header::SET_COOKIE)
            .unwrap()
            .to_str()
            .unwrap();
        assert!(cookie.starts_with("__Host-decay_session="));
        let hint = response
            .headers()
            .get_all(header::SET_COOKIE)
            .iter()
            .filter_map(|value| value.to_str().ok())
            .find(|value| value.starts_with("decay_viewer=1"));
        assert!(hint.is_some(), "signing in sets the viewer hint");
        assert_eq!(response.headers().get(header::LOCATION).unwrap(), "/home");
    }

    #[test]
    fn f04_signin_refusal_is_one_answer() {
        let response = signin_response(&SignInOutcome::Refused, 600);
        assert_eq!(response.status(), StatusCode::UNAUTHORIZED);
        assert!(response.headers().get(header::SET_COOKIE).is_none());
    }

    #[test]
    fn f04_a_minted_pseudonym_is_parseable() {
        let minted = mint_pseudonym().unwrap();
        assert!(Pseudonym::parse(&minted).is_ok());
        assert_eq!(minted.len(), 29);
        assert!(minted.starts_with("acct_"));
    }
}

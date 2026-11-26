//! The one page a Discord-created account sees before it exists.
//!
//! Discord proves who somebody is; it does not tell us what to call them. Until this form is answered the account has
//! no handle, no display name and no date of birth, and `http::viewer::attach` sends every other page back here. That
//! is why the page is a form rather than a settings row: there is nothing else to do with a half-made account.
//!
//! The form is CSRF-bound to the session, like every other write in the browser. A refusal re-renders the card with
//! the sentence for the field, so a taken handle costs one round trip and not a lost form.

use axum::extract::{Form, State};
use axum::http::{HeaderMap, HeaderValue, StatusCode, header};
use axum::response::{Html, IntoResponse, Redirect, Response};
use serde::Deserialize;

use crate::app::AppState;
use crate::auth::session::{Session, SessionToken, token_from_cookie_header};
use crate::data::accounts::{Accounts, ProfileField, ProfileOutcome, check_date_of_birth};
use crate::error::AppError;
use crate::templates::{WelcomePage, welcome_page};

/// What the profile form posts.
#[derive(Debug, Deserialize)]
pub struct WelcomeForm {
    /// Session-bound CSRF token.
    pub csrf_token: String,
    /// The unique public username.
    pub handle: String,
    /// The name shown on the profile.
    pub display_name: String,
    /// The typed month, 1-12.
    pub birth_month: String,
    /// The typed day of the month.
    pub birth_day: String,
    /// The typed four-digit year.
    pub birth_year: String,
}

/// Compose the three typed parts into the stored `YYYY-MM-DD` shape. A day that does not exist in that month is refused,
/// so a typed 02/30 never becomes a stored impossibility.
fn birth_date(month: &str, day: &str, year: &str) -> Option<String> {
    let month: u32 = month.trim().parse().ok()?;
    let day: u32 = day.trim().parse().ok()?;
    let year: u32 = year.trim().parse().ok()?;
    let text = format!("{year:04}-{month:02}-{day:02}");
    check_date_of_birth(&text).then_some(text)
}

/// The profile step (`/welcome`). A finished account is sent home; a signed-out one to the sign-in page.
pub async fn welcome_page_endpoint(State(state): State<AppState>, headers: HeaderMap) -> Response {
    let locale = crate::routes::device::locale(&state, &headers);
    let Some((token, session)) = session_of(&state, &headers).await else {
        return redirect("/login");
    };
    let Some(db) = state.db.as_ref() else {
        return AppError::Unavailable.into_response();
    };
    let accounts = Accounts::new(db.pool().clone());
    let account = match accounts.find_by_pseudonym(session.subject.as_str()).await {
        Ok(account) => account,
        Err(error) => {
            tracing::error!(error = %error, "welcome could not read the account");
            return AppError::Internal.into_response();
        }
    };
    if account
        .as_ref()
        .is_some_and(crate::data::accounts::AccountRow::profile_complete)
    {
        return redirect("/home");
    }
    let Ok(csrf) = state.csrf.issue(token.hash().as_bytes(), state.now()) else {
        return AppError::Unavailable.into_response();
    };
    let handle = account
        .as_ref()
        .and_then(|account| account.handle.clone())
        .unwrap_or_default();
    let display_name = account
        .as_ref()
        .and_then(|account| account.display_name.clone())
        .unwrap_or_default();
    card(
        &state,
        locale,
        WelcomePage {
            csrf: &csrf,
            handle: &handle,
            display_name: &display_name,
            birth_month: "",
            birth_day: "",
            birth_year: "",
            message: None,
            field: None,
        },
        Some(&csrf),
    )
}

/// Answer the profile step and let the person in.
pub async fn welcome_submit_endpoint(
    State(state): State<AppState>,
    headers: HeaderMap,
    Form(form): Form<WelcomeForm>,
) -> Response {
    let locale = crate::routes::device::locale(&state, &headers);
    let Some((token, session)) = session_of(&state, &headers).await else {
        return redirect("/login");
    };
    if !state
        .csrf
        .verify(&form.csrf_token, token.hash().as_bytes(), state.now())
    {
        // Forbidden, not a hop back to the form: `http/csrf.rs` defines a missing or mismatched token
        // as forbidden, and a 303 to `/welcome` is indistinguishable from "the form was submitted and
        // rejected for its data" to any client that does not follow it. This was the ninth branch
        // answering a CSRF failure with something other than 403, found by capturing the refusal.
        return AppError::Forbidden.into_response();
    }
    let Some(db) = state.db.as_ref() else {
        return AppError::Unavailable.into_response();
    };
    let accounts = Accounts::new(db.pool().clone());
    let account = match accounts.find_by_pseudonym(session.subject.as_str()).await {
        Ok(Some(account)) => account,
        Ok(None) => return redirect("/login"),
        Err(error) => {
            tracing::error!(error = %error, "welcome could not read the account");
            return AppError::Internal.into_response();
        }
    };
    if account.profile_complete() {
        return redirect("/home");
    }
    let Some(date_of_birth) = birth_date(&form.birth_month, &form.birth_day, &form.birth_year)
    else {
        let Ok(csrf) = state.csrf.issue(token.hash().as_bytes(), state.now()) else {
            return AppError::Unavailable.into_response();
        };
        let message = state.i18n.t(locale, "welcome.dob_invalid").into_owned();
        return card(
            &state,
            locale,
            WelcomePage {
                csrf: &csrf,
                handle: &form.handle,
                display_name: &form.display_name,
                birth_month: &form.birth_month,
                birth_day: &form.birth_day,
                birth_year: &form.birth_year,
                message: Some(&message),
                field: Some(ProfileField::DateOfBirth.input_name()),
            },
            Some(&csrf),
        );
    };
    let outcome = accounts
        .set_profile(
            &account.pseudonym,
            &form.handle,
            &form.display_name,
            &date_of_birth,
        )
        .await;
    let (message, field) = match outcome {
        Ok(ProfileOutcome::Completed) => return redirect("/home"),
        Ok(ProfileOutcome::HandleTaken) => (
            Some(state.i18n.t(locale, "welcome.handle_taken").into_owned()),
            Some(ProfileField::Handle),
        ),
        Ok(ProfileOutcome::Refused(field, reason)) => (Some(reason.to_owned()), Some(field)),
        Err(error) => {
            tracing::error!(error = %error, "welcome could not save the profile");
            return AppError::Internal.into_response();
        }
    };
    let Ok(csrf) = state.csrf.issue(token.hash().as_bytes(), state.now()) else {
        return AppError::Unavailable.into_response();
    };
    card(
        &state,
        locale,
        WelcomePage {
            csrf: &csrf,
            handle: &form.handle,
            display_name: &form.display_name,
            birth_month: &form.birth_month,
            birth_day: &form.birth_day,
            birth_year: &form.birth_year,
            message: message.as_deref(),
            field: field.map(ProfileField::input_name),
        },
        Some(&csrf),
    )
}

/// Render the card, with the headers a form page always carries.
fn card(
    state: &AppState,
    locale: crate::i18n::Locale,
    parts: WelcomePage<'_>,
    csrf: Option<&str>,
) -> Response {
    let markup = welcome_page(locale, &state.i18n, &state.asset_urls, parts).into_string();
    let mut response = (StatusCode::OK, Html(markup)).into_response();
    let headers = response.headers_mut();
    if let Some(token) = csrf
        && let Ok(cookie) = state.csrf.cookie(token)
    {
        headers.insert(header::SET_COOKIE, cookie);
    }
    if let Ok(value) = HeaderValue::from_str(locale.tag()) {
        headers.insert(header::CONTENT_LANGUAGE, value);
    }
    headers.insert(header::VARY, HeaderValue::from_static("accept-language"));
    headers.insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    headers.insert(header::X_FRAME_OPTIONS, HeaderValue::from_static("DENY"));
    response
}

fn redirect(to: &str) -> Response {
    let mut response = Redirect::to(to).into_response();
    response
        .headers_mut()
        .insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    response
}

/// The session behind this request, if it is still live.
async fn session_of(state: &AppState, headers: &HeaderMap) -> Option<(SessionToken, Session)> {
    let raw = headers.get(header::COOKIE)?.to_str().ok()?;
    let token = token_from_cookie_header(raw)?;
    let session = state.sessions.get(&token).await.ok().flatten()?;
    session.is_valid_at(state.now()).then_some((token, session))
}

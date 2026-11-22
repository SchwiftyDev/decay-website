//! Settings (A3): the account, what storage holds, and which editors are signed in.
//!
//! Every number comes from a store. The page shows the pseudonym the session carries, the handle when the account has
//! one, committed and reserved bytes from the storage ledger, and the live refresh chains. It never derives a value
//! from a filename or a count of files.
//!
//! All three writes are forms with a session-bound CSRF token: sign this browser out, sign out everywhere, and revoke
//! one editor. Signing out everywhere ends sessions and chains together, so a lost laptop does not keep an editor
//! signed in after the browser is gone.
//!
//! @requirements F-04, F-05, F-10

use axum::extract::{Form, State};
use axum::http::{HeaderMap, HeaderValue, StatusCode, header};
use axum::response::{Html, IntoResponse, Response};
use serde::Deserialize;
use uuid::Uuid;

use crate::app::AppState;
use crate::auth::password::{
    PasswordPolicy, UnavailableBreachChecker, check_password, create_password,
};
use crate::auth::session::{SessionToken, clear_session_cookie, clear_viewer_hint_cookie};
use crate::data::accounts::Accounts;
use crate::data::storage::Storage;
use crate::error::AppError;
use crate::render::civil_date;
use crate::routes::device::{current_session, fresh_enough, locale};
use crate::telemetry::AuditInput;
use crate::templates::{
    SettingsDevice, SettingsStorage, SettingsView, account_page, delete_page, notice_page,
    security_page, settings_page, signout_page, storage_page,
};

/// A form carrying only the CSRF token.
#[derive(Debug, Deserialize)]
pub struct CsrfForm {
    /// Session-bound CSRF token.
    pub csrf_token: String,
}

/// The password-change form.
#[derive(Debug, Deserialize)]
pub struct PasswordForm {
    /// Session-bound CSRF token.
    pub csrf_token: String,
    /// The password being replaced.
    pub current_password: String,
    /// The replacement.
    pub new_password: String,
    /// The replacement again.
    pub confirm_password: String,
}

/// The form that erases an account.
#[derive(Debug, Deserialize)]
pub struct DeleteForm {
    /// Session-bound CSRF token.
    pub csrf_token: String,
    /// Must be [`DELETE_CONFIRMATION`], ignoring case and surrounding spaces.
    pub confirm: String,
}

/// The word the erase form requires. Deliberately not localized: it is a guard rail, and the page prints it verbatim
/// so that what a person types is what the code compares.
pub const DELETE_CONFIRMATION: &str = "delete";

/// Whether the typed confirmation is the word the page asked for.
#[must_use]
pub fn confirmed(text: &str) -> bool {
    text.trim().eq_ignore_ascii_case(DELETE_CONFIRMATION)
}

/// The form that revokes one editor.
#[derive(Debug, Deserialize)]
pub struct RevokeForm {
    /// Session-bound CSRF token.
    pub csrf_token: String,
    /// The chain id the row belongs to.
    pub chain: String,
}

/// Render the settings page. Without a session it sends the visitor to sign in.
pub async fn settings_endpoint(State(state): State<AppState>, headers: HeaderMap) -> Response {
    let locale = locale(&state, &headers);
    let now = state.now();
    let Some((token, session)) = current_session(&state, &headers).await else {
        return redirect("/login");
    };
    let Ok(csrf) = state.csrf.issue(token.hash().as_bytes(), now) else {
        return AppError::Unavailable.into_response();
    };

    let mut handle = None;
    let mut storage = None;
    if let Some(db) = state.db.as_ref() {
        let accounts = Accounts::new(db.pool().clone());
        if let Ok(Some(account)) = accounts.find_by_pseudonym(session.subject.as_str()).await {
            handle = account.handle;
            if let Ok(usage) = Storage::new(db.pool().clone())
                .account_usage(account.id)
                .await
            {
                storage = Some(SettingsStorage {
                    committed: usage.account_committed,
                    reserved: usage.account_reserved,
                    experiences: usage.account_experiences,
                });
            }
        }
    }

    let devices = state
        .device_flow
        .chains_for(&session.subject)
        .await
        .unwrap_or_default()
        .into_iter()
        .filter(|(_, chain)| !chain.revoked)
        .map(|(id, chain)| SettingsDevice {
            id: id.to_string(),
            created: civil_date(
                u64::try_from(chain.created_at)
                    .unwrap_or(0)
                    .saturating_mul(1_000),
            ),
        })
        .collect();

    let view = SettingsView {
        pseudonym: session.subject.as_str().to_owned(),
        handle,
        storage,
        devices,
        csrf,
    };
    let markup = settings_page(locale, &state.i18n, &state.asset_urls, &view).into_string();
    let mut response = (StatusCode::OK, Html(markup)).into_response();
    let headers = response.headers_mut();
    if let Ok(value) = HeaderValue::from_str(locale.tag()) {
        headers.insert(header::CONTENT_LANGUAGE, value);
    }
    headers.insert(header::VARY, HeaderValue::from_static("accept-language"));
    headers.insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    if let Ok(cookie) = state.csrf.cookie(&view.csrf) {
        headers.insert(header::SET_COOKIE, cookie);
    }
    response
}

/// The sign-out confirmation: a link the shell can offer, and a POST that does the work.
pub async fn signout_page_endpoint(State(state): State<AppState>, headers: HeaderMap) -> Response {
    let locale = locale(&state, &headers);
    let now = state.now();
    let Some((token, _session)) = current_session(&state, &headers).await else {
        return redirect("/login");
    };
    let Ok(csrf) = state.csrf.issue(token.hash().as_bytes(), now) else {
        return AppError::Unavailable.into_response();
    };
    let markup = signout_page(locale, &state.i18n, &state.asset_urls, &csrf).into_string();
    let mut response = styled(locale, markup);
    if let Ok(cookie) = state.csrf.cookie(&csrf) {
        response.headers_mut().append(header::SET_COOKIE, cookie);
    }
    response
}

/// Render the account page (`/settings/account`). Read-only, so no token of its own.
pub async fn account_page_endpoint(State(state): State<AppState>, headers: HeaderMap) -> Response {
    let locale = locale(&state, &headers);
    let Some((_token, session)) = current_session(&state, &headers).await else {
        return redirect("/login");
    };
    let mut view = SettingsView {
        pseudonym: session.subject.as_str().to_owned(),
        handle: None,
        storage: None,
        devices: Vec::new(),
        csrf: String::new(),
    };
    if let Some(db) = state.db.as_ref()
        && let Ok(Some(account)) = Accounts::new(db.pool().clone())
            .find_by_pseudonym(session.subject.as_str())
            .await
    {
        view.handle = account.handle;
    }
    let markup = account_page(locale, &state.i18n, &state.asset_urls, &view).into_string();
    styled(locale, markup)
}

/// Render the storage page (`/settings/storage`). The numbers are the ledger's; without one the page says so.
pub async fn storage_page_endpoint(State(state): State<AppState>, headers: HeaderMap) -> Response {
    let locale = locale(&state, &headers);
    let Some((_token, session)) = current_session(&state, &headers).await else {
        return redirect("/login");
    };
    let mut view = SettingsView {
        pseudonym: session.subject.as_str().to_owned(),
        handle: None,
        storage: None,
        devices: Vec::new(),
        csrf: String::new(),
    };
    if let Some(db) = state.db.as_ref()
        && let Ok(Some(account)) = Accounts::new(db.pool().clone())
            .find_by_pseudonym(session.subject.as_str())
            .await
        && let Ok(usage) = Storage::new(db.pool().clone())
            .account_usage(account.id)
            .await
    {
        view.storage = Some(SettingsStorage {
            committed: usage.account_committed,
            reserved: usage.account_reserved,
            experiences: usage.account_experiences,
        });
    }
    let markup = storage_page(locale, &state.i18n, &state.asset_urls, &view).into_string();
    styled(locale, markup)
}

/// The erase confirmation page (`/settings/delete`). It needs a recent sign-in for the same reason the password form
/// does: an irreversible write should not be reachable from a session that has been sitting open for a day.
pub async fn delete_page_endpoint(State(state): State<AppState>, headers: HeaderMap) -> Response {
    let locale = locale(&state, &headers);
    let Some((token, session)) = current_session(&state, &headers).await else {
        return redirect("/login");
    };
    if !fresh_enough(&session, state.now()) {
        return redirect("/login");
    }
    let handle = match state.db.as_ref() {
        Some(db) => Accounts::new(db.pool().clone())
            .find_by_pseudonym(session.subject.as_str())
            .await
            .ok()
            .flatten()
            .and_then(|account| account.handle)
            .unwrap_or_default(),
        None => String::new(),
    };
    render_delete(&state, locale, &token, &handle, "", StatusCode::OK)
}

/// Erase the signed-in account: every row the schema keeps for it, and the Discord link with them.
///
/// The store does the delete in one transaction; this handler clears the cache entry that would otherwise keep the
/// browser's token answering until its TTL, and appends the one audit entry that says the erasure happened. Audit is
/// best-effort on purpose: a failure there is logged, but it must not resurrect an account whose rows are gone.
pub async fn delete_account_endpoint(
    State(state): State<AppState>,
    headers: HeaderMap,
    Form(form): Form<DeleteForm>,
) -> Response {
    let locale = locale(&state, &headers);
    let now = state.now();
    let Some((token, session)) = current_session(&state, &headers).await else {
        return redirect("/login");
    };
    if !fresh_enough(&session, now) {
        return redirect("/login");
    }
    if !state
        .csrf
        .verify(&form.csrf_token, token.hash().as_bytes(), now)
    {
        return AppError::Forbidden.into_response();
    }
    let Some(db) = state.db.as_ref() else {
        return AppError::Unavailable.into_response();
    };
    let accounts = Accounts::new(db.pool().clone());
    let Ok(account) = accounts.find_by_pseudonym(session.subject.as_str()).await else {
        tracing::error!("account could not be read for erasure");
        return AppError::Internal.into_response();
    };
    let Some(account) = account else {
        return cleared(redirect("/login"));
    };
    let handle = account.handle.clone().unwrap_or_default();
    if !confirmed(&form.confirm) {
        let message = state
            .i18n
            .t(locale, "settings.delete_mismatch")
            .into_owned();
        return render_delete(
            &state,
            locale,
            &token,
            &handle,
            &message,
            StatusCode::BAD_REQUEST,
        );
    }

    match accounts.erase(account.id, now).await {
        Ok(true) => {}
        Ok(false) => return cleared(redirect("/login")),
        Err(error) => {
            tracing::error!(error = %error, "account could not be erased");
            return AppError::Internal.into_response();
        }
    }

    let entry = AuditInput::new(
        session.subject.as_str(),
        "account.erase",
        account.id.to_string(),
        serde_json::json!({ "profile_complete": account.profile_complete() }),
    );
    match entry {
        Ok(input) => {
            if let Err(error) = state.audit.append(input, now).await {
                tracing::error!(error = %error, "account erasure was not audited");
            }
        }
        Err(error) => tracing::error!(error = %error, "account erasure audit entry was refused"),
    }

    // The rows are gone and the store deleted the sessions with them; this removes the in-process entry that would
    // otherwise answer for this token until its TTL. The device chains were rows the cascade already took.
    if let Err(error) = state.sessions.revoke_all(&session.subject).await {
        tracing::error!(error = %error, "sessions outlived their account");
    }

    let markup = notice_page(
        locale,
        &state.i18n,
        &state.asset_urls,
        "settings.deleted_title",
        "settings.deleted_body",
    )
    .into_string();
    cleared(styled(locale, markup))
}

/// Render the erase page with a freshly issued token.
fn render_delete(
    state: &AppState,
    locale: crate::i18n::Locale,
    token: &SessionToken,
    handle: &str,
    message: &str,
    status: StatusCode,
) -> Response {
    let Ok(csrf) = state.csrf.issue(token.hash().as_bytes(), state.now()) else {
        return AppError::Unavailable.into_response();
    };
    let markup = delete_page(
        locale,
        &state.i18n,
        &state.asset_urls,
        &csrf,
        handle,
        message,
    )
    .into_string();
    let mut response = (status, Html(markup)).into_response();
    let headers = response.headers_mut();
    if let Ok(value) = HeaderValue::from_str(locale.tag()) {
        headers.insert(header::CONTENT_LANGUAGE, value);
    }
    headers.insert(header::VARY, HeaderValue::from_static("accept-language"));
    headers.insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    if let Ok(cookie) = state.csrf.cookie(&csrf) {
        headers.insert(header::SET_COOKIE, cookie);
    }
    response
}

/// A no-store HTML page carrying its negotiated language.
fn styled(locale: crate::i18n::Locale, markup: String) -> Response {
    let mut response = (StatusCode::OK, Html(markup)).into_response();
    let headers = response.headers_mut();
    if let Ok(value) = HeaderValue::from_str(locale.tag()) {
        headers.insert(header::CONTENT_LANGUAGE, value);
    }
    headers.insert(header::VARY, HeaderValue::from_static("accept-language"));
    headers.insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    response
}

/// Sign this browser out. Editors stay signed in.
pub async fn signout_endpoint(
    State(state): State<AppState>,
    headers: HeaderMap,
    Form(form): Form<CsrfForm>,
) -> Response {
    let now = state.now();
    let Some((token, _session)) = current_session(&state, &headers).await else {
        return redirect("/login");
    };
    if !state
        .csrf
        .verify(&form.csrf_token, token.hash().as_bytes(), now)
    {
        return AppError::Forbidden.into_response();
    }
    if state.sessions.revoke(&token).await.is_err() {
        return AppError::Internal.into_response();
    }
    cleared(redirect("/login"))
}

/// Sign out every browser session and every editor for this account.
pub async fn signout_all_endpoint(
    State(state): State<AppState>,
    headers: HeaderMap,
    Form(form): Form<CsrfForm>,
) -> Response {
    let now = state.now();
    let Some((token, session)) = current_session(&state, &headers).await else {
        return redirect("/login");
    };
    if !state
        .csrf
        .verify(&form.csrf_token, token.hash().as_bytes(), now)
    {
        return AppError::Forbidden.into_response();
    }
    if state.sessions.revoke_all(&session.subject).await.is_err() {
        return AppError::Internal.into_response();
    }
    if let Err(error) = state.device_flow.revoke_all(&session.subject, now).await {
        tracing::error!(error = %error, "editors could not all be revoked");
    }
    cleared(redirect("/login"))
}

/// Revoke one editor, but only when it belongs to the signed-in account.
pub async fn revoke_device_endpoint(
    State(state): State<AppState>,
    headers: HeaderMap,
    Form(form): Form<RevokeForm>,
) -> Response {
    let now = state.now();
    let Some((token, session)) = current_session(&state, &headers).await else {
        return redirect("/login");
    };
    if !state
        .csrf
        .verify(&form.csrf_token, token.hash().as_bytes(), now)
    {
        return AppError::Forbidden.into_response();
    }
    let Ok(chain) = Uuid::parse_str(form.chain.trim()) else {
        return AppError::BadRequest.into_response();
    };
    if state.device_flow.chain_account(chain).await.as_ref() == Some(&session.subject)
        && let Err(error) = state.device_flow.revoke_chain(chain, now).await
    {
        tracing::error!(error = %error, "editor could not be revoked");
        return AppError::Internal.into_response();
    }
    redirect("/settings")
}

/// Render the password form. A stale session is sent to sign in again rather than shown a form it cannot use.
pub async fn security_page_endpoint(State(state): State<AppState>, headers: HeaderMap) -> Response {
    let locale = locale(&state, &headers);
    let now = state.now();
    let Some((token, session)) = current_session(&state, &headers).await else {
        return redirect("/login");
    };
    if !fresh_enough(&session, now) {
        return redirect("/login");
    }
    render_security(&state, locale, &token, None, StatusCode::OK)
}

/// Change the password, then end every session and every editor. This is A3's falsifier: a password change signs out
/// every device, including the one that made the change.
pub async fn change_password_endpoint(
    State(state): State<AppState>,
    headers: HeaderMap,
    Form(form): Form<PasswordForm>,
) -> Response {
    let locale = locale(&state, &headers);
    let now = state.now();
    let Some((token, session)) = current_session(&state, &headers).await else {
        return redirect("/login");
    };
    if !fresh_enough(&session, now) {
        return redirect("/login");
    }
    if !state
        .csrf
        .verify(&form.csrf_token, token.hash().as_bytes(), now)
    {
        return AppError::Forbidden.into_response();
    }
    let Some(db) = state.db.as_ref() else {
        return AppError::Unavailable.into_response();
    };
    let accounts = Accounts::new(db.pool().clone());
    let Ok(Some(account)) = accounts.find_by_pseudonym(session.subject.as_str()).await else {
        return redirect("/login");
    };
    let Ok(Some(encoded)) = accounts.credential(account.id).await else {
        return AppError::Internal.into_response();
    };

    let policy = PasswordPolicy::default();
    let current_ok = check_password(&policy, &form.current_password, &encoded);
    if let Err(key) = validate_change(
        &policy,
        &form.new_password,
        &form.confirm_password,
        current_ok,
    ) {
        return render_security(&state, locale, &token, Some(key), StatusCode::BAD_REQUEST);
    }

    let hashed = match create_password(&policy, &UnavailableBreachChecker, &form.new_password).await
    {
        Ok(hashed) => hashed,
        Err(crate::error::Error::Parse(_)) => {
            return render_security(
                &state,
                locale,
                &token,
                Some("security.breached"),
                StatusCode::BAD_REQUEST,
            );
        }
        Err(crate::error::Error::NotConfigured(_)) => {
            return render_security(
                &state,
                locale,
                &token,
                Some("security.unavailable"),
                StatusCode::SERVICE_UNAVAILABLE,
            );
        }
        Err(error) => {
            tracing::error!(error = %error, "password could not be hashed");
            return AppError::Internal.into_response();
        }
    };

    match accounts.update_credential(account.id, &hashed, now).await {
        Ok(true) => {}
        Ok(false) => return AppError::Internal.into_response(),
        Err(error) => {
            tracing::error!(error = %error, "credential could not be replaced");
            return AppError::Internal.into_response();
        }
    }
    if let Err(error) = state.sessions.revoke_all(&session.subject).await {
        tracing::error!(error = %error, "sessions could not all be revoked after a password change");
    }
    if let Err(error) = state.device_flow.revoke_all(&session.subject, now).await {
        tracing::error!(error = %error, "editors could not all be revoked after a password change");
    }
    cleared(redirect("/login"))
}

/// Check the parts of a change that do not need a store. Returning a key rather than a sentence keeps the copy in
/// the catalog.
fn validate_change(
    policy: &PasswordPolicy,
    new_password: &str,
    confirm_password: &str,
    current_ok: bool,
) -> std::result::Result<(), &'static str> {
    if !current_ok {
        return Err("security.wrong_password");
    }
    if new_password != confirm_password {
        return Err("security.mismatch");
    }
    policy.validate(new_password).map_err(|_| "security.weak")?;
    Ok(())
}

fn render_security(
    state: &AppState,
    locale: crate::i18n::Locale,
    token: &SessionToken,
    key: Option<&str>,
    status: StatusCode,
) -> Response {
    let now = state.now();
    let Ok(csrf) = state.csrf.issue(token.hash().as_bytes(), now) else {
        return AppError::Unavailable.into_response();
    };
    let message = key.map(|key| state.i18n.t(locale, key));
    let markup = security_page(
        locale,
        &state.i18n,
        &state.asset_urls,
        &csrf,
        message.as_deref(),
    )
    .into_string();
    let mut response = (status, Html(markup)).into_response();
    let headers = response.headers_mut();
    if let Ok(value) = HeaderValue::from_str(locale.tag()) {
        headers.insert(header::CONTENT_LANGUAGE, value);
    }
    headers.insert(header::VARY, HeaderValue::from_static("accept-language"));
    headers.insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    if let Ok(cookie) = state.csrf.cookie(&csrf) {
        headers.insert(header::SET_COOKIE, cookie);
    }
    response
}

fn redirect(location: &'static str) -> Response {
    let mut response = StatusCode::SEE_OTHER.into_response();
    let headers = response.headers_mut();
    headers.insert(header::LOCATION, HeaderValue::from_static(location));
    headers.insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    response
}

fn cleared(mut response: Response) -> Response {
    if let Ok(cookie) = clear_session_cookie() {
        response.headers_mut().insert(header::SET_COOKIE, cookie);
    }
    // The hint says "signed in"; leaving it behind would have every page ask for an account that is gone.
    if let Ok(hint) = clear_viewer_hint_cookie() {
        response.headers_mut().append(header::SET_COOKIE, hint);
    }
    response
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn f04_a_redirect_never_caches_and_names_a_fixed_path() {
        let response = redirect("/login");
        assert_eq!(response.status(), StatusCode::SEE_OTHER);
        assert_eq!(response.headers().get(header::LOCATION).unwrap(), "/login");
        assert_eq!(
            response.headers().get(header::CACHE_CONTROL).unwrap(),
            "no-store"
        );
    }

    #[test]
    fn f04_a_password_change_needs_the_current_password_matching_fields_and_policy() {
        let policy = PasswordPolicy::default();
        assert_eq!(
            validate_change(&policy, "a-new-long-password", "a-new-long-password", false),
            Err("security.wrong_password")
        );
        assert_eq!(
            validate_change(
                &policy,
                "a-new-long-password",
                "another-long-password",
                true
            ),
            Err("security.mismatch")
        );
        assert_eq!(
            validate_change(&policy, "short", "short", true),
            Err("security.weak")
        );
        assert_eq!(
            validate_change(&policy, "a-new-long-password", "a-new-long-password", true),
            Ok(())
        );
    }

    #[test]
    fn the_erase_form_needs_the_word_and_not_something_close_to_it() {
        assert!(confirmed("delete"));
        assert!(confirmed("  DELETE \n"));
        assert!(!confirmed(""));
        assert!(!confirmed("delet"));
        assert!(!confirmed("delete my account"));
        assert!(!confirmed("yes"));
    }

    #[test]
    fn f10_a_chain_id_that_is_not_one_is_refused_before_storage() {
        assert!(Uuid::parse_str("not-a-chain").is_err());
        assert!(Uuid::parse_str(&Uuid::nil().to_string()).is_ok());
    }
}

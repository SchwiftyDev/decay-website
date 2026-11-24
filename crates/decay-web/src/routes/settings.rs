//! Settings (A3): the account and everything currently signed in to it.
//!
//! The page shows the handle, never the internal account id. Browser sessions and desktop refresh chains are listed
//! together in Security, because they answer the same question: where is this account still signed in? The desktop
//! chain is shared by the editor and the player's launcher, so it is labelled for both rather than guessed at.
//!
//! All three writes are forms with a session-bound CSRF token: sign this browser out, sign out everywhere, and revoke
//! one desktop chain. Signing out everywhere ends sessions and chains together, so a lost laptop does not keep an
//! editor or player signed in after the browser is gone.
//!
//! @requirements F-04, F-05, F-10

use axum::body::Body;
use axum::extract::{Form, State};
use axum::http::{HeaderMap, HeaderValue, StatusCode, header};
use axum::response::{Html, IntoResponse, Response};
use serde::Deserialize;
use uuid::Uuid;

use crate::app::AppState;
use crate::auth::password::{
    PasswordPolicy, UnavailableBreachChecker, check_password, create_password,
};
use crate::auth::session::{Session, SessionToken, clear_session_cookie, clear_viewer_hint_cookie};
use crate::data::accounts::Accounts;
use crate::data::catalog::PgCatalog;
use crate::data::export::{EXPORT_VERSION, export_account};
use crate::data::storage::Storage;
use crate::error::AppError;
use crate::render::civil_date;
use crate::routes::device::{current_session_checked, fresh_enough, locale};
use crate::telemetry::AuditInput;
use crate::templates::{
    SettingsSession, SettingsSessionKind, SettingsUsage, SettingsView, security_page, settings_page,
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
    let (token, session) = match current_settings_session(&state, &headers).await {
        Ok(found) => found,
        Err(response) => return response,
    };
    render_settings(
        &state,
        locale,
        &token,
        &session.subject,
        None,
        StatusCode::OK,
    )
    .await
}

/// Download the signed-in account's owned data as one JSON document. This is a read, so it is a GET with no CSRF
/// token; the response is never cached, and the filename is the public number rather than the internal id.
pub async fn export_endpoint(State(state): State<AppState>, headers: HeaderMap) -> Response {
    let (_token, session) = match current_settings_session(&state, &headers).await {
        Ok(found) => found,
        Err(response) => return response,
    };
    let Some(db) = state.db.as_ref() else {
        return AppError::Unavailable.into_response();
    };
    let accounts = Accounts::new(db.pool().clone());
    let account = match accounts.find_by_pseudonym(session.subject.as_str()).await {
        Ok(Some(account)) => account,
        Ok(None) => return cleared(redirect("/login")),
        Err(error) => {
            tracing::error!(error = %error, "account could not be read for export");
            return AppError::Unavailable.into_response();
        }
    };
    let export = match export_account(db.pool(), account.id, state.now()).await {
        Ok(export) => export,
        Err(error) => {
            tracing::error!(error = %error, "account export could not be read");
            return AppError::Unavailable.into_response();
        }
    };
    let body = match serde_json::to_vec_pretty(&export) {
        Ok(body) => body,
        Err(error) => {
            tracing::error!(error = %error, "account export could not be encoded");
            return AppError::Unavailable.into_response();
        }
    };
    let filename = format!(
        "attachment; filename=\"decay-export-{}-v{}.json\"",
        account.user_number, EXPORT_VERSION
    );
    let mut response = Response::new(Body::from(body));
    let response_headers = response.headers_mut();
    response_headers.insert(
        header::CONTENT_TYPE,
        HeaderValue::from_static("application/json; charset=utf-8"),
    );
    if let Ok(value) = HeaderValue::from_str(&filename) {
        response_headers.insert(header::CONTENT_DISPOSITION, value);
    }
    response_headers.insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    response_headers.insert(
        header::X_CONTENT_TYPE_OPTIONS,
        HeaderValue::from_static("nosniff"),
    );
    response
}

/// Render Settings, optionally carrying a refused erase message in the danger panel.
async fn render_settings(
    state: &AppState,
    locale: crate::i18n::Locale,
    token: &SessionToken,
    pseudonym: &crate::ids::Pseudonym,
    delete_message: Option<&str>,
    status: StatusCode,
) -> Response {
    let now = state.now();
    let Ok(csrf) = state.csrf.issue(token.hash().as_bytes(), now) else {
        return AppError::Unavailable.into_response();
    };

    let mut handle = None;
    let mut has_password = false;
    let mut usage = SettingsUsage::default();
    if let Some(db) = state.db.as_ref() {
        let accounts = Accounts::new(db.pool().clone());
        let account = match accounts.find_by_pseudonym(pseudonym.as_str()).await {
            Ok(Some(account)) => account,
            Ok(None) => return cleared(redirect("/login")),
            Err(error) => {
                tracing::error!(error = %error, "account could not be read for settings");
                return AppError::Unavailable.into_response();
            }
        };
        has_password = match accounts.credential(account.id).await {
            Ok(credential) => credential.is_some(),
            Err(error) => {
                tracing::error!(error = %error, "credential state could not be read for settings");
                return AppError::Unavailable.into_response();
            }
        };
        usage = match usage_of(db, account.id).await {
            Ok(usage) => usage,
            Err(response) => return response,
        };
        handle = account.handle;
    }

    let day = |seconds: i64| civil_date(u64::try_from(seconds).unwrap_or(0).saturating_mul(1_000));
    let current = token.hash();
    let listed = match state.sessions.list_for(pseudonym).await {
        Ok(listed) => listed,
        Err(error) => {
            tracing::error!(error = %error, "browser sessions could not be read for settings");
            return AppError::Unavailable.into_response();
        }
    };
    let mut sessions: Vec<SettingsSession> = listed
        .into_iter()
        .rev()
        .map(|(hash, web)| SettingsSession {
            kind: SettingsSessionKind::Web,
            created: day(web.issued_at),
            current: hash == current,
            id: None,
        })
        .collect();
    let chains = match state.device_flow.chains_for(pseudonym).await {
        Ok(chains) => chains,
        Err(error) => {
            tracing::error!(error = %error, "editor chains could not be read for settings");
            return AppError::Unavailable.into_response();
        }
    };
    sessions.extend(
        chains
            .into_iter()
            .filter(|(_, chain)| chain.is_live(now))
            .map(|(id, chain)| SettingsSession {
                kind: SettingsSessionKind::Device,
                created: day(chain.created_at),
                current: false,
                id: Some(id.to_string()),
            }),
    );

    let view = SettingsView {
        handle,
        sessions,
        has_password,
        csrf,
        delete_message: delete_message.map(str::to_owned),
        usage,
    };
    let markup = settings_page(locale, &state.i18n, &state.asset_urls, &view).into_string();
    let mut response = (status, Html(markup)).into_response();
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

/// Sign this browser out now, with no confirmation step.
///
/// The menu row is the whole interaction: an action a person can undo by signing in again does not need a page asking
/// whether they meant it. This is the one state change the server answers on a GET, and that is a deliberate trade:
/// the alternative is minting a CSRF token for the chrome of every page, and losing that token would silently lose
/// the menu. The exposure is that another site can sign somebody out; it cannot read or change anything by doing so.
pub async fn signout_now_endpoint(State(state): State<AppState>, headers: HeaderMap) -> Response {
    let (token, _session) = match current_session_checked(&state, &headers).await {
        Ok(Some(found)) => found,
        Ok(None) => return cleared(redirect("/login")),
        Err(error) => {
            tracing::error!(error = %error, "session could not be read for sign-out");
            return AppError::Unavailable.into_response();
        }
    };
    if let Err(error) = state.sessions.revoke(&token).await {
        tracing::error!(error = %error, "session could not be revoked");
        return AppError::Unavailable.into_response();
    }
    cleared(redirect("/"))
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
    let (token, session) = match current_settings_session(&state, &headers).await {
        Ok(found) => found,
        Err(response) => return response,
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
    let account = match accounts.find_by_pseudonym(session.subject.as_str()).await {
        Ok(Some(account)) => account,
        Ok(None) => return cleared(redirect("/login")),
        Err(error) => {
            tracing::error!(error = %error, "account could not be read for erasure");
            return AppError::Unavailable.into_response();
        }
    };
    if !confirmed(&form.confirm) {
        let message = state
            .i18n
            .t(locale, "settings.delete_mismatch")
            .into_owned();
        return render_settings(
            &state,
            locale,
            &token,
            &session.subject,
            Some(&message),
            StatusCode::BAD_REQUEST,
        )
        .await;
    }

    match accounts.erase(account.id, now).await {
        Ok(true) => {}
        Ok(false) => return cleared(redirect("/login")),
        Err(error) => {
            tracing::error!(error = %error, "account could not be erased");
            return AppError::Unavailable.into_response();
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
    cleared(redirect("/signup"))
}

/// Sign this browser out. Editors stay signed in.
pub async fn signout_endpoint(
    State(state): State<AppState>,
    headers: HeaderMap,
    Form(form): Form<CsrfForm>,
) -> Response {
    let now = state.now();
    let (token, _session) = match current_settings_session(&state, &headers).await {
        Ok(found) => found,
        Err(response) => return response,
    };
    if !state
        .csrf
        .verify(&form.csrf_token, token.hash().as_bytes(), now)
    {
        return AppError::Forbidden.into_response();
    }
    if let Err(error) = state.sessions.revoke(&token).await {
        tracing::error!(error = %error, "session could not be revoked");
        return AppError::Unavailable.into_response();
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
    let (token, session) = match current_settings_session(&state, &headers).await {
        Ok(found) => found,
        Err(response) => return response,
    };
    if !state
        .csrf
        .verify(&form.csrf_token, token.hash().as_bytes(), now)
    {
        return AppError::Forbidden.into_response();
    }
    if let Err(error) = state.sessions.revoke_all(&session.subject).await {
        tracing::error!(error = %error, "sessions could not all be revoked");
        return AppError::Unavailable.into_response();
    }
    if let Err(error) = state.device_flow.revoke_all(&session.subject, now).await {
        // The browser session is already gone, but saying "signed out everywhere" while an editor or launcher chain
        // still works would be a false promise. Let the person sign in and retry rather than hiding the partial failure.
        tracing::error!(error = %error, "editors could not all be revoked");
        return AppError::Unavailable.into_response();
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
    let (token, session) = match current_settings_session(&state, &headers).await {
        Ok(found) => found,
        Err(response) => return response,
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
    match state.device_flow.chain_account(chain, now).await {
        Ok(Some(owner)) if owner == session.subject => {
            if let Err(error) = state.device_flow.revoke_chain(chain, now).await {
                tracing::error!(error = %error, "editor could not be revoked");
                return AppError::Unavailable.into_response();
            }
        }
        Ok(_) => {}
        Err(error) => {
            tracing::error!(error = %error, "editor chain could not be read for revocation");
            return AppError::Unavailable.into_response();
        }
    }
    redirect("/settings")
}

/// Render the password form. A stale session is sent to sign in again rather than shown a form it cannot use.
pub async fn security_page_endpoint(State(state): State<AppState>, headers: HeaderMap) -> Response {
    let locale = locale(&state, &headers);
    let now = state.now();
    let (token, session) = match current_settings_session(&state, &headers).await {
        Ok(found) => found,
        Err(response) => return response,
    };
    if !fresh_enough(&session, now) {
        return redirect("/login");
    }
    // A Discord sign-in has no password credential. The stable URL still exists for accounts that do, but reaching it
    // without one is a dead end, not a form: send the person back to the tab that told them so.
    let Some(db) = state.db.as_ref() else {
        return AppError::Unavailable.into_response();
    };
    let accounts = Accounts::new(db.pool().clone());
    let account = match accounts.find_by_pseudonym(session.subject.as_str()).await {
        Ok(Some(account)) => account,
        Ok(None) => return redirect("/login"),
        Err(error) => {
            tracing::error!(error = %error, "account could not be read for security settings");
            return AppError::Unavailable.into_response();
        }
    };
    match accounts.credential(account.id).await {
        Ok(Some(_)) => render_security(&state, locale, &token, None, StatusCode::OK),
        Ok(None) => redirect("/settings"),
        Err(error) => {
            tracing::error!(error = %error, "credential could not be read");
            AppError::Unavailable.into_response()
        }
    }
}

/// End every session and every editor, then change the password. This is A3's falsifier: a password change signs out
/// every device, including the one that made the change. Revoking first means a store failure cannot leave a new
/// password in place while another device still holds a live session.
pub async fn change_password_endpoint(
    State(state): State<AppState>,
    headers: HeaderMap,
    Form(form): Form<PasswordForm>,
) -> Response {
    let locale = locale(&state, &headers);
    let now = state.now();
    let (token, session) = match current_settings_session(&state, &headers).await {
        Ok(found) => found,
        Err(response) => return response,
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
    let account = match accounts.find_by_pseudonym(session.subject.as_str()).await {
        Ok(Some(account)) => account,
        Ok(None) => return redirect("/login"),
        Err(error) => {
            tracing::error!(error = %error, "account could not be read for a password change");
            return AppError::Unavailable.into_response();
        }
    };
    let encoded = match accounts.credential(account.id).await {
        Ok(Some(encoded)) => encoded,
        // The same dead end as the GET: no credential is not a server error.
        Ok(None) => return redirect("/settings"),
        Err(error) => {
            tracing::error!(error = %error, "credential could not be read");
            return AppError::Unavailable.into_response();
        }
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

    // Revoke before writing the credential. If either store refuses, the password is still the old one, so the 503
    // describes an unchanged account rather than a changed password with a device that may still be signed in. If the
    // credential write itself then fails, the person signs in with the old password and retries.
    if let Err(error) = state.sessions.revoke_all(&session.subject).await {
        tracing::error!(error = %error, "sessions could not all be revoked before a password change");
        return AppError::Unavailable.into_response();
    }
    if let Err(error) = state.device_flow.revoke_all(&session.subject, now).await {
        tracing::error!(error = %error, "editors could not all be revoked before a password change");
        return AppError::Unavailable.into_response();
    }
    match accounts.update_credential(account.id, &hashed, now).await {
        Ok(true) => {}
        Ok(false) => return AppError::Internal.into_response(),
        Err(error) => {
            tracing::error!(error = %error, "credential could not be replaced");
            return AppError::Unavailable.into_response();
        }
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

/// Resolve the browser session for a settings page. A missing session is the login redirect; an unreadable session
/// store is 503, so the page never presents an outage as "you are signed out".
async fn current_settings_session(
    state: &AppState,
    headers: &HeaderMap,
) -> std::result::Result<(SessionToken, Session), Response> {
    match current_session_checked(state, headers).await {
        Ok(Some(found)) => Ok(found),
        Ok(None) => Err(redirect("/login")),
        Err(error) => {
            tracing::error!(error = %error, "session could not be read for settings");
            Err(AppError::Unavailable.into_response())
        }
    }
}

/// Read what the account holds. A store that cannot answer makes the page 503 rather than showing zeros as facts.
async fn usage_of(
    db: &crate::data::Db,
    account: Uuid,
) -> std::result::Result<SettingsUsage, Response> {
    let stored = match Storage::new(db.pool().clone()).account_usage(account).await {
        Ok(stored) => stored,
        Err(error) => {
            tracing::error!(error = %error, "storage usage could not be read for settings");
            return Err(AppError::Unavailable.into_response());
        }
    };
    let published = match PgCatalog::new(db.pool().clone()).usage(account).await {
        Ok(published) => published,
        Err(error) => {
            tracing::error!(error = %error, "asset usage could not be read for settings");
            return Err(AppError::Unavailable.into_response());
        }
    };
    Ok(SettingsUsage {
        assets: published.assets,
        asset_bytes: published.bytes,
        experiences: stored.account_experiences,
        objects: stored.experience_objects,
        committed: stored.account_committed,
        reserved: stored.account_reserved,
    })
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

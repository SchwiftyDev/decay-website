//! The provider page: the third-party accounts, their derived files, and the Cloudflare reconcile.
//!
//! **Why it is a page and not a form in `data.bat`.** Switching an account is a sequence with three
//! kinds of answer: what is configured, whether the new value works, and what the account had to
//! change to accept it. A terminal can print all three, but the person doing it wants to see the old
//! and the new side by side before pressing the button, and a loopback page is already the console
//! for this machine.
//!
//! **Why blank means "keep".** The page never renders a stored secret into a field: a value in an
//! input is a value in the page source, in the browser's memory and in any screenshot. A blank field
//! therefore means "unchanged", and replacing a secret is typing a new one, never editing the old.
//!
//! **Why it restarts separately.** Saving and deriving is safe while the origin runs; restarting is
//! not. The apply button runs the reconcile, and the restart stays the panel's existing action so
//! there is one code path that stops and starts the chain.
//!
//! @requirements F-24

use std::sync::Mutex;
use std::time::Instant;

use axum::extract::{Form, State};
use axum::response::{Html, IntoResponse, Redirect, Response};
use maud::{Markup, html};
use serde::Deserialize;

use decay_provision::cloudflare::Client;
use decay_provision::derive::{self, Layout};
use decay_provision::providers::{Discord, Fault, Kind, Providers, R2Keys, Tunnel};
use decay_provision::reconcile;
use decay_provision::topology::Topology;

use super::PanelState;

/// The provider surface: the layout, and the last thing it said.
pub struct Desk {
    layout: Layout,
    last: Mutex<Option<(bool, Vec<String>, Instant)>>,
}

impl Desk {
    /// Build the desk for a machine.
    #[must_use]
    pub fn new(layout: Layout) -> Self {
        Self {
            layout,
            last: Mutex::new(None),
        }
    }

    /// The data folder, for the page's subtitle.
    fn data(&self) -> String {
        self.layout.data.display().to_string()
    }

    fn record(&self, ok: bool, lines: Vec<String>) {
        if let Ok(mut last) = self.last.lock() {
            *last = Some((ok, lines, Instant::now()));
        }
    }

    fn last(&self) -> Option<(bool, Vec<String>, u64)> {
        self.last.lock().ok().and_then(|last| {
            last.as_ref()
                .map(|(ok, lines, at)| (*ok, lines.clone(), at.elapsed().as_secs()))
        })
    }
}

/// The page's editable fields, all optional: blank keeps the stored value.
#[derive(Debug, Default, Deserialize)]
pub struct Fields {
    #[serde(default)]
    account_id: Option<String>,
    #[serde(default)]
    api_token: Option<String>,
    #[serde(default)]
    zone_name: Option<String>,
    #[serde(default)]
    zone_id: Option<String>,
    #[serde(default)]
    r2_endpoint: Option<String>,
    #[serde(default)]
    r2_access_key_id: Option<String>,
    #[serde(default)]
    r2_secret_access_key: Option<String>,
    #[serde(default)]
    client_id: Option<String>,
    #[serde(default)]
    client_secret: Option<String>,
    #[serde(default)]
    redirect_uri: Option<String>,
    #[serde(default)]
    token: Option<String>,
}

impl Fields {
    fn value(field: &Option<String>) -> Option<String> {
        field
            .as_deref()
            .map(str::trim)
            .filter(|value| !value.is_empty())
            .map(str::to_owned)
    }
}

/// `GET /providers`.
pub(super) async fn page(State(state): State<PanelState>) -> Response {
    let Some(desk) = state.desk.clone() else {
        return (
            axum::http::StatusCode::INTERNAL_SERVER_ERROR,
            "this panel has no data folder",
        )
            .into_response();
    };
    let document = Providers::load(&desk.layout.providers());
    let (document, fault) = match document {
        Ok(document) => (document, None),
        Err(fault) => (Providers::empty(), Some(fault.to_string())),
    };
    let (stale, drift_fault) = match derive::drift(&document, &desk.layout) {
        Ok(stale) => (stale, None),
        Err(fault) => (Vec::new(), Some(fault.to_string())),
    };
    let body = render(
        &document,
        &desk,
        fault.as_deref(),
        drift_fault.as_deref(),
        &stale,
    );
    Html(body.into_string()).into_response()
}

/// `POST /providers/{kind}`: save the fields that were typed, then derive.
pub(super) async fn save(
    State(state): State<PanelState>,
    axum::extract::Path(kind): axum::extract::Path<String>,
    Form(fields): Form<Fields>,
) -> Response {
    let Some(desk) = state.desk.clone() else {
        return Redirect::to("/providers").into_response();
    };
    let Some(kind) = Kind::from_slug(&kind) else {
        desk.record(false, vec![format!("unknown provider '{kind}'")]);
        return Redirect::to("/providers").into_response();
    };
    match apply_fields(&desk, kind, &fields) {
        Ok(lines) => desk.record(true, lines),
        Err(fault) => desk.record(false, vec![fault.to_string()]),
    }
    Redirect::to("/providers").into_response()
}

/// `POST /providers/test/{kind}`: ask the provider whether the stored value works.
pub(super) async fn test(
    State(state): State<PanelState>,
    axum::extract::Path(kind): axum::extract::Path<String>,
) -> Response {
    let Some(desk) = state.desk.clone() else {
        return Redirect::to("/providers").into_response();
    };
    let Some(kind) = Kind::from_slug(&kind) else {
        return Redirect::to("/providers").into_response();
    };
    let document = Providers::load(&desk.layout.providers());
    let Ok(document) = document else {
        desk.record(false, vec![String::from("the document does not load")]);
        return Redirect::to("/providers").into_response();
    };
    let (ok, lines) = probe(&document, kind).await;
    desk.record(ok, lines);
    Redirect::to("/providers").into_response()
}

/// `POST /providers/apply`: derive, then reconcile the account with the topology.
pub(super) async fn apply(State(state): State<PanelState>) -> Response {
    let Some(desk) = state.desk.clone() else {
        return Redirect::to("/providers").into_response();
    };
    let document = Providers::load(&desk.layout.providers());
    let Ok(document) = document else {
        desk.record(
            false,
            vec![String::from(
                "the provider document does not load; nothing was applied",
            )],
        );
        return Redirect::to("/providers").into_response();
    };
    let mut lines = Vec::new();
    let mut ok = true;
    match derive::apply(&document, &desk.layout) {
        Ok(outcome) => {
            for path in &outcome.written {
                lines.push(format!("wrote {}", short(path)));
            }
            for path in &outcome.unchanged {
                lines.push(format!("unchanged {}", short(path)));
            }
            lines.extend(outcome.notes.clone());
        }
        Err(fault) => {
            ok = false;
            lines.push(format!("derive refused: {fault}"));
        }
    }
    if ok {
        match reconcile(&document, &desk.layout).await {
            Ok(more) => lines.extend(more),
            Err(fault) => {
                ok = false;
                lines.push(format!("cloudflare refused: {fault}"));
            }
        }
    }
    desk.record(ok, lines);
    Redirect::to("/providers").into_response()
}

async fn reconcile(document: &Providers, layout: &Layout) -> Result<Vec<String>, Fault> {
    let Some(cloudflare) = document.cloudflare.as_ref() else {
        return Ok(vec![String::from(
            "cloudflare is not configured; the account was not touched",
        )]);
    };
    let topology = Topology::load(
        &layout
            .site
            .join("deploy")
            .join("cloudflare")
            .join("topology.toml"),
    )?;
    let client = Client::new(cloudflare)?;
    let mut lines = vec![format!("zone {}", client.verify().await?)];
    let plan = reconcile::plan(&client, &topology, false).await?;
    lines.extend(plan.notes.iter().cloned());
    if plan.changes.is_empty() {
        lines.push(String::from("the account already matches the topology"));
        return Ok(lines);
    }
    let env =
        std::fs::read_to_string(layout.data.join("env").join("decay.env")).unwrap_or_default();
    let secrets = |name: &str| decay_provision::env_value(&env, name);
    let report = reconcile::apply(&client, &topology, &plan, &secrets).await?;
    for line in report.done {
        lines.push(format!("done {line}"));
    }
    for line in report.failed {
        lines.push(format!("FAILED {line}"));
    }
    Ok(lines)
}

async fn probe(document: &Providers, kind: Kind) -> (bool, Vec<String>) {
    match kind {
        Kind::Cloudflare => match document.cloudflare.as_ref() {
            Some(cloudflare) => match Client::new(cloudflare) {
                Ok(client) => match client.verify().await {
                    Ok(status) => (
                        true,
                        vec![format!("token {status}; zone {}", client.zone_name())],
                    ),
                    Err(fault) => (false, vec![fault.to_string()]),
                },
                Err(fault) => (false, vec![fault.to_string()]),
            },
            None => (false, vec![String::from("cloudflare is not configured")]),
        },
        Kind::Discord => match document.discord.as_ref() {
            Some(discord) => (
                true,
                vec![
                    format!("client id {} digits", discord.client_id.len()),
                    format!("redirect {}", discord.redirect_uri),
                    String::from(
                        "an OAuth client has no read-only probe; the check is the sign-in button",
                    ),
                ],
            ),
            None => (false, vec![String::from("discord is not configured")]),
        },
        Kind::Tunnel => match document.tunnel.as_ref() {
            Some(tunnel) => (
                true,
                vec![
                    format!("token {} characters", tunnel.token.len()),
                    String::from("the probe is `data.bat restart`, which brings the tunnel up"),
                ],
            ),
            None => (false, vec![String::from("tunnel is not configured")]),
        },
    }
}

fn apply_fields(desk: &Desk, kind: Kind, fields: &Fields) -> Result<Vec<String>, Fault> {
    let mut document = Providers::load(&desk.layout.providers())?;
    match kind {
        Kind::Cloudflare => {
            let account_id = Fields::value(&fields.account_id);
            let api_token = Fields::value(&fields.api_token);
            let zone_name = Fields::value(&fields.zone_name);
            let zone_id = Fields::value(&fields.zone_id);
            match document.cloudflare.as_mut() {
                Some(cloudflare) => {
                    if let Some(value) = account_id {
                        cloudflare.account_id = value;
                    }
                    if let Some(value) = api_token {
                        cloudflare.api_token = value;
                    }
                    if let Some(value) = zone_name {
                        cloudflare.zone_name = value;
                    }
                    if let Some(value) = zone_id {
                        cloudflare.zone_id = Some(value);
                    }
                }
                None => {
                    let (Some(account_id), Some(api_token), Some(zone_name)) =
                        (account_id, api_token, zone_name)
                    else {
                        return Err(Fault::Document(String::from(
                            "a new cloudflare section needs account_id, api_token and zone_name",
                        )));
                    };
                    document.cloudflare = Some(decay_provision::providers::Cloudflare {
                        account_id,
                        api_token,
                        zone_name,
                        zone_id,
                        r2: None,
                    });
                }
            }
            let endpoint = Fields::value(&fields.r2_endpoint);
            let access_key_id = Fields::value(&fields.r2_access_key_id);
            let secret_access_key = Fields::value(&fields.r2_secret_access_key);
            if endpoint.is_some() || access_key_id.is_some() || secret_access_key.is_some() {
                let (Some(endpoint), Some(access_key_id), Some(secret_access_key)) =
                    (endpoint, access_key_id, secret_access_key)
                else {
                    return Err(Fault::Document(String::from(
                        "the R2 keys are three values: fill all three or none",
                    )));
                };
                if let Some(cloudflare) = document.cloudflare.as_mut() {
                    cloudflare.r2 = Some(R2Keys {
                        endpoint,
                        access_key_id,
                        secret_access_key,
                    });
                }
            }
        }
        Kind::Discord => {
            let client_id = Fields::value(&fields.client_id);
            let client_secret = Fields::value(&fields.client_secret);
            let redirect_uri = Fields::value(&fields.redirect_uri);
            match document.discord.as_mut() {
                Some(discord) => {
                    if let Some(value) = client_id {
                        discord.client_id = value;
                    }
                    if let Some(value) = client_secret {
                        discord.client_secret = value;
                    }
                    if let Some(value) = redirect_uri {
                        discord.redirect_uri = value;
                    }
                }
                None => {
                    let (Some(client_id), Some(client_secret), Some(redirect_uri)) =
                        (client_id, client_secret, redirect_uri)
                    else {
                        return Err(Fault::Document(String::from(
                            "a new discord section needs client_id, client_secret and redirect_uri",
                        )));
                    };
                    document.discord = Some(Discord {
                        client_id,
                        client_secret,
                        redirect_uri,
                    });
                }
            }
        }
        Kind::Tunnel => {
            let token = Fields::value(&fields.token);
            match (document.tunnel.as_mut(), token) {
                (Some(tunnel), Some(token)) => tunnel.token = token,
                (Some(_), None) => {}
                (None, Some(token)) => document.tunnel = Some(Tunnel { token }),
                (None, None) => {
                    return Err(Fault::Document(String::from(
                        "a new tunnel section needs its token",
                    )));
                }
            }
        }
    }
    document.save(&desk.layout.providers())?;
    let mut lines = vec![format!("saved {}", kind.slug())];
    match derive::apply(&document, &desk.layout) {
        Ok(outcome) => {
            for path in outcome.written {
                lines.push(format!("wrote {}", short(&path)));
            }
            lines.extend(outcome.notes);
        }
        Err(fault) => lines.push(format!("derive refused: {fault}")),
    }
    lines.push(String::from(
        "restart the chain (below) for the origin and the tunnel to read the new values",
    ));
    Ok(lines)
}

fn short(path: &std::path::Path) -> String {
    let name = path
        .file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_else(|| path.display().to_string());
    match path.parent().and_then(std::path::Path::file_name) {
        Some(parent) => format!("{}/{name}", parent.to_string_lossy()),
        None => name,
    }
}

fn render(
    document: &Providers,
    desk: &Desk,
    fault: Option<&str>,
    drift_fault: Option<&str>,
    stale: &[std::path::PathBuf],
) -> Markup {
    let last = desk.last();
    html! {
        (maud::DOCTYPE)
        html lang="en" {
            head {
                meta charset="utf-8";
                meta name="viewport" content="width=device-width, initial-scale=1";
                meta name="robots" content="noindex, nofollow";
                title { "Decay providers" }
                link rel="stylesheet" href="/panel.css";
            }
            body {
                main {
                    header {
                        h1 { "Providers" }
                        p class="sub" {
                            (desk.data()) " · "
                            a href="/" { "machine" } " · "
                            a href="https://d8.ie/status" { "outside view" }
                        }
                    }
                    @if let Some(fault) = fault {
                        p class="banner bad" { strong { "providers.toml " } (fault) }
                    }
                    @if let Some(fault) = drift_fault {
                        p class="banner bad" { strong { "derive " } (fault) }
                    }
                    @if !stale.is_empty() {
                        p class="banner" {
                            strong { "derived files are stale: " }
                            @for path in stale { code { (short(path)) } " " }
                            " — save or apply to rewrite them."
                        }
                    }
                    @if let Some((ok, lines, age)) = last {
                        p class=(if ok { "banner ok" } else { "banner bad" }) {
                            strong { (if ok { "last action ok" } else { "last action failed" }) }
                            " " (age) " s ago"
                        }
                        pre class="outcome" {
                            @for line in lines { (line) "\n" }
                        }
                    }
                    section {
                        h2 { "Document" }
                        p class="sub" {
                            code { "data/config/providers.toml" }
                            " — the only place an account is entered. Saving derives every consumer file."
                        }
                        p class="sub" {
                            "Blank fields keep the stored value. A stored secret is never rendered."
                        }
                    }
                    (card("Cloudflare", "cloudflare", document, &[
                        ("account_id", "Account id", false),
                        ("api_token", "API token", true),
                        ("zone_name", "Zone", false),
                        ("zone_id", "Zone id (optional)", false),
                        ("r2_endpoint", "R2 endpoint", false),
                        ("r2_access_key_id", "R2 access key id", true),
                        ("r2_secret_access_key", "R2 secret access key", true),
                    ]))
                    (card("Discord", "discord", document, &[
                        ("client_id", "Client id", false),
                        ("client_secret", "Client secret", true),
                        ("redirect_uri", "Redirect URI", false),
                    ]))
                    (card("Tunnel", "tunnel", document, &[
                        ("token", "Connector token", true),
                    ]))
                    section {
                        h2 { "Apply" }
                        p class="sub" {
                            "Writes every derived file, then makes the Cloudflare account match "
                            code { "deploy/cloudflare/topology.toml" }
                            " (DNS, Worker routes, buckets, lifecycle, the static.d8.ie domain and ORIGIN_SECRET)."
                        }
                        form method="post" action="/providers/apply" {
                            button type="submit" { "Derive and apply" }
                        }
                        p class="sub" {
                            "Then restart so the origin and the tunnel read the new values. "
                        }
                        form method="post" action="/action/restart-all" {
                            button type="submit" { "Restart the chain" }
                        }
                    }
                }
            }
        }
    }
}

fn card(title: &str, slug: &str, document: &Providers, fields: &[(&str, &str, bool)]) -> Markup {
    let kind = Kind::from_slug(slug);
    let current = kind.map(|kind| document.fields(kind)).unwrap_or_default();
    html! {
        section {
            h2 { (title) }
            @if current.is_empty() {
                p class="sub" { "Not configured." }
            } @else {
                table {
                    thead { tr { th { "field" } th { "stored" } } }
                    tbody {
                        @for field in &current {
                            tr {
                                td { code { (field.name) } }
                                td { (field.shown) }
                            }
                        }
                    }
                }
            }
            form method="post" action={ "/providers/" (slug) } {
                @for (name, label, secret) in fields {
                    p {
                        label {
                            (label) " "
                            input
                                type=(if *secret { "password" } else { "text" })
                                name=(name)
                                autocomplete="off"
                                placeholder=(if *secret { "blank keeps the stored value" } else { "" });
                        }
                    }
                }
                button type="submit" { "Save " (title) }
            }
            form method="post" action={ "/providers/test/" (slug) } {
                button type="submit" { "Test " (title) }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{Desk, render};
    use decay_provision::derive::Layout;
    use decay_provision::providers::Providers;

    #[test]
    fn the_page_never_renders_a_stored_secret() {
        let providers = r#"
schema_version = 1

[cloudflare]
account_id = "fedcba9876543210fedcba9876543210"
api_token = "0123456789abcdef0123456789abcdef01234567"
zone_name = "d8.ie"

[discord]
client_id = "123456789012345678"
client_secret = "0123456789abcdef0123456789abcdef"
redirect_uri = "https://d8.ie/auth/discord/callback"

[tunnel]
token = "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef"
"#;
        let document = Providers::parse(providers).unwrap_or_else(|_| Providers::empty());
        let desk = Desk::new(Layout {
            data: std::path::PathBuf::from("data"),
            site: std::path::PathBuf::from("website"),
        });
        let page = render(&document, &desk, None, None, &[]).into_string();
        assert!(!page.contains("0123456789abcdef0123456789abcdef01234567"));
        assert!(!page.contains("0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef"));
        assert!(page.contains("0123…4567"));
        assert!(page.contains("/providers/apply"));
    }
}

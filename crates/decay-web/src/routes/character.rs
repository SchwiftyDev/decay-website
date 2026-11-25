//! `/character` and `/v1/character` (D3): the editor shell and the saved look record.
//!
//! The page is still the shell D7 replaces; the API beside it is real. A signed-in account reads its active look and
//! writes a new one with the revision it last saw. An unchanged save writes no revision, and a stale
//! `expected_revision` answers 409 with the revision that is actually current, which is what makes two tabs produce a
//! refusal instead of a lost edit.
//!
//! The write is JSON with a session cookie, not a form: the engine and the editor island both speak this shape, and
//! the canonical bytes the server hashes are exactly the bytes the client sent (reordered keys are normalized, floats
//! are refused). Validation lives in [`crate::data::avatar`], so the refusal names the channel, the entry and the
//! field rather than a generic 400.
//!
//! @requirements F-02, F-26

use axum::Json;
use axum::extract::{Form, Path, Query, State};
use axum::http::{HeaderMap, HeaderValue, StatusCode, header};
use axum::response::{Html, IntoResponse, Redirect, Response};
use serde::Deserialize;
use serde_json::json;
use uuid::Uuid;

use crate::app::AppState;
use crate::cli::first_party_garments;
use crate::data::accounts::Accounts;
use crate::data::avatar::{
    Adjust, AssetPin, CHANNELS, FIT_CHANNELS, Look, LookRefusal, MAX_OFFSET_MM, MAX_ROTATION_MDEG,
    MAX_SCALE_PERMILLE, MIN_SCALE_PERMILLE, Piece, PresetOutcome, PresetVisibility, SaveOutcome,
    Side, TINT_CHANNELS,
};
use crate::error::AppError;
use crate::i18n::Locale;
use crate::routes::device::{current_session_checked, locale as request_locale};
use crate::templates::{
    CharacterBody, CharacterPreset, CharacterRevision, CharacterSlot, CharacterView,
    character_editor_page,
};

/// Query values the character page reads.
#[derive(Debug, Deserialize)]
pub struct CharacterQuery {
    /// Set by the redirect after a save.
    saved: Option<String>,
}

/// Render the character editor. A signed-in person sees the form; everyone else is offered sign-in.
pub async fn character(
    State(state): State<AppState>,
    headers: HeaderMap,
    Query(query): Query<CharacterQuery>,
) -> Response {
    let locale = state.i18n.negotiate(
        headers
            .get(header::ACCEPT_LANGUAGE)
            .and_then(|value| value.to_str().ok()),
    );
    let saved = query.saved.as_deref().is_some_and(|value| value == "1");
    let mut csrf = None;
    let mut account = None;
    if let Ok(Some((token, session))) = current_session_checked(&state, &headers).await {
        csrf = state.csrf.issue(token.hash().as_bytes(), state.now()).ok();
        account = account_id(&state, &session).await;
    }
    let view = match build_view(&state, account, csrf, None, saved).await {
        Ok(view) => view,
        Err(response) => return response,
    };
    render_page(&state, locale, &view, StatusCode::OK)
}

/// One body option, ready for the form.
fn body_options(worn: &AssetPin) -> Vec<CharacterBody> {
    let mut out: Vec<CharacterBody> = crate::cli::first_party_bodies()
        .into_iter()
        .map(|(id, title)| CharacterBody {
            value: format!("{id}@1"),
            label: title.to_owned(),
        })
        .collect();
    let current = format!("{}@{}", worn.asset, worn.version);
    if !out.iter().any(|body| body.value == current) {
        out.push(CharacterBody {
            label: current.clone(),
            value: current,
        });
    }
    out
}

/// The record as the form shows it, without a database read.
fn view_of(
    look: &Look,
    revision: u32,
    csrf: Option<String>,
    message: Option<String>,
    saved: bool,
    presets: Vec<CharacterPreset>,
    revisions: Vec<CharacterRevision>,
) -> CharacterView {
    CharacterView {
        csrf,
        body: format!("{}@{}", look.body.asset, look.body.version),
        bodies: body_options(&look.body),
        fit: FIT_CHANNELS
            .iter()
            .map(|channel| {
                (
                    (*channel).to_owned(),
                    look.fit.get(*channel).copied().unwrap_or(1_000),
                )
            })
            .collect(),
        tint: TINT_CHANNELS
            .iter()
            .map(|channel| {
                (
                    (*channel).to_owned(),
                    look.tint.get(*channel).cloned().unwrap_or_default(),
                )
            })
            .collect(),
        wardrobe: wardrobe_slots(look),
        presets,
        revisions,
        revision,
        message,
        saved,
    }
}

/// The earlier looks the page offers to restore: everything but the active revision, newest first, five at most.
async fn revision_rows(state: &AppState, account: Uuid, current: u32) -> Vec<CharacterRevision> {
    match state.avatars.revisions(account).await {
        Ok(revisions) => revisions
            .into_iter()
            .rev()
            .filter(|(revision, _)| *revision != current)
            .take(5)
            .map(|(revision, _)| CharacterRevision { revision })
            .collect(),
        Err(error) => {
            tracing::error!(error = %error, "revisions could not be read for /character");
            Vec::new()
        }
    }
}

/// The account's named looks, as the page lists them. A store that cannot answer lists nothing rather than failing
/// the editor, because the form above it still works.
async fn preset_rows(state: &AppState, account: Uuid) -> Vec<CharacterPreset> {
    match state.avatars.presets(account).await {
        Ok(presets) => presets
            .into_iter()
            .map(|preset| CharacterPreset {
                id: preset.id.to_string(),
                name: preset.name,
            })
            .collect(),
        Err(error) => {
            tracing::error!(error = %error, "presets could not be read for /character");
            Vec::new()
        }
    }
}

/// The wardrobe rows the form shows: every channel the platform ships an item for, and the item worn now.
///
/// A channel with no shipped item is absent rather than an empty select, because a control that can only answer
/// "nothing" is a control that teaches the visitor the wardrobe is empty when it is the channel that is.
pub(crate) fn wardrobe_slots(look: &Look) -> Vec<CharacterSlot> {
    CHANNELS
        .iter()
        .filter_map(|(channel, _)| {
            let options: Vec<CharacterBody> = first_party_garments()
                .iter()
                .filter(|garment| garment.channel == *channel)
                .map(|garment| CharacterBody {
                    value: format!("{}@1", garment.id),
                    label: garment.title.to_owned(),
                })
                .collect();
            if options.is_empty() {
                return None;
            }
            let piece = look.slots.get(*channel).and_then(|pieces| pieces.first());
            let worn = piece
                .map(|piece| format!("{}@{}", piece.pin.asset, piece.pin.version))
                .unwrap_or_default();
            let side =
                piece.map_or_else(|| "both".to_owned(), |piece| piece.side.as_str().to_owned());
            let adjust =
                piece
                    .and_then(|piece| piece.adjust.as_ref())
                    .map_or_else(String::new, |adjust| {
                        format!(
                            "{},{},{},{},{},{},{}",
                            adjust.t_mm[0],
                            adjust.t_mm[1],
                            adjust.t_mm[2],
                            adjust.r_mdeg[0],
                            adjust.r_mdeg[1],
                            adjust.r_mdeg[2],
                            adjust.s_permille
                        )
                    });
            Some(CharacterSlot {
                channel: (*channel).to_owned(),
                options,
                worn,
                adjust,
                side,
            })
        })
        .collect()
}

/// The account id behind a session, or `None` when the deployment has no database to look it up in.
async fn account_id(state: &AppState, session: &crate::auth::session::Session) -> Option<Uuid> {
    let db = state.db.as_ref()?;
    match Accounts::new(db.pool().clone())
        .find_by_pseudonym(session.subject.as_str())
        .await
    {
        Ok(Some(account)) => Some(account.id),
        Ok(None) => None,
        Err(error) => {
            tracing::error!(error = %error, "account could not be read for /character");
            None
        }
    }
}

/// Load the active look and build the form state.
async fn build_view(
    state: &AppState,
    account: Option<Uuid>,
    csrf: Option<String>,
    message: Option<String>,
    saved: bool,
) -> std::result::Result<CharacterView, Response> {
    let stored = match account {
        Some(id) => match state.avatars.load(id).await {
            Ok(stored) => stored,
            Err(error) => {
                tracing::error!(error = %error, "saved look could not be read for /character");
                return Err(AppError::Unavailable.into_response());
            }
        },
        None => None,
    };
    let (look, revision) =
        stored.map_or_else(|| (default_look(), 0), |saved| (saved.look, saved.revision));
    let presets = match account {
        Some(id) => preset_rows(state, id).await,
        None => Vec::new(),
    };
    let revisions = match account {
        Some(id) => revision_rows(state, id, revision).await,
        None => Vec::new(),
    };
    Ok(view_of(
        &look, revision, csrf, message, saved, presets, revisions,
    ))
}

/// The smallest look a signed-out visitor is shown: the first first-party body.
fn default_look() -> Look {
    let asset = crate::cli::first_party_bodies()
        .first()
        .map_or(Uuid::nil(), |(id, _)| *id);
    Look::new(AssetPin { asset, version: 1 })
}

fn render_page(
    state: &AppState,
    locale: Locale,
    view: &CharacterView,
    status: StatusCode,
) -> Response {
    let page = character_editor_page(locale, &state.i18n, &state.asset_urls, view).into_string();
    let mut response = (status, Html(page)).into_response();
    let response_headers = response.headers_mut();
    if let Ok(value) = HeaderValue::from_str(locale.tag()) {
        response_headers.insert(header::CONTENT_LANGUAGE, value);
    }
    response_headers.insert(header::VARY, HeaderValue::from_static("accept-language"));
    response_headers.insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    if let Some(csrf) = view.csrf.as_deref()
        && let Ok(cookie) = state.csrf.cookie(csrf)
    {
        response_headers.insert(header::SET_COOKIE, cookie);
    }
    response
}

/// The character form. Every fit and tint field is optional so an omitted one is a named default rather than a
/// generic 400 from the extractor.
#[derive(Debug, Deserialize)]
pub struct CharacterForm {
    /// Session-bound CSRF token.
    pub csrf_token: String,
    /// The revision the form was rendered from; empty means "write regardless".
    #[serde(default)]
    pub expected_revision: String,
    /// The body, as `uuid@version`.
    pub body: String,
    /// `height` per-mille.
    #[serde(default, rename = "fit.height")]
    pub fit_height: Option<String>,
    /// `width` per-mille.
    #[serde(default, rename = "fit.width")]
    pub fit_width: Option<String>,
    /// `depth` per-mille.
    #[serde(default, rename = "fit.depth")]
    pub fit_depth: Option<String>,
    /// `head` per-mille.
    #[serde(default, rename = "fit.head")]
    pub fit_head: Option<String>,
    /// `shoulder` per-mille.
    #[serde(default, rename = "fit.shoulder")]
    pub fit_shoulder: Option<String>,
    /// `hip` per-mille.
    #[serde(default, rename = "fit.hip")]
    pub fit_hip: Option<String>,
    /// `arm` per-mille.
    #[serde(default, rename = "fit.arm")]
    pub fit_arm: Option<String>,
    /// `leg` per-mille.
    #[serde(default, rename = "fit.leg")]
    pub fit_leg: Option<String>,
    /// `torso` per-mille.
    #[serde(default, rename = "fit.torso")]
    pub fit_torso: Option<String>,
    /// `skin` tint, empty for none.
    #[serde(default, rename = "tint.skin")]
    pub tint_skin: Option<String>,
    /// `hair` tint, empty for none.
    #[serde(default, rename = "tint.hair")]
    pub tint_hair: Option<String>,
    /// `eyes` tint, empty for none.
    #[serde(default, rename = "tint.eyes")]
    pub tint_eyes: Option<String>,
    /// The `hair` item, as `uuid@version`; empty wears none.
    #[serde(default, rename = "slot.hair")]
    pub slot_hair: Option<String>,
    /// The `hat` item.
    #[serde(default, rename = "slot.hat")]
    pub slot_hat: Option<String>,
    /// The `face` item.
    #[serde(default, rename = "slot.face")]
    pub slot_face: Option<String>,
    /// The `shirt` item.
    #[serde(default, rename = "slot.shirt")]
    pub slot_shirt: Option<String>,
    /// The `pants` item.
    #[serde(default, rename = "slot.pants")]
    pub slot_pants: Option<String>,
    /// The `shoes` item.
    #[serde(default, rename = "slot.shoes")]
    pub slot_shoes: Option<String>,
    /// The `back` item.
    #[serde(default, rename = "slot.back")]
    pub slot_back: Option<String>,
    /// The `waist` item.
    #[serde(default, rename = "slot.waist")]
    pub slot_waist: Option<String>,
    /// The `hair` item's adjustment, `tx,ty,tz,rx,ry,rz,scale`; empty sits as made.
    #[serde(default, rename = "adjust.hair")]
    pub adjust_hair: Option<String>,
    /// The `hat` item's adjustment.
    #[serde(default, rename = "adjust.hat")]
    pub adjust_hat: Option<String>,
    /// The `face` item's adjustment.
    #[serde(default, rename = "adjust.face")]
    pub adjust_face: Option<String>,
    /// The `shirt` item's adjustment.
    #[serde(default, rename = "adjust.shirt")]
    pub adjust_shirt: Option<String>,
    /// The `pants` item's adjustment.
    #[serde(default, rename = "adjust.pants")]
    pub adjust_pants: Option<String>,
    /// The `shoes` item's adjustment.
    #[serde(default, rename = "adjust.shoes")]
    pub adjust_shoes: Option<String>,
    /// The `back` item's adjustment.
    #[serde(default, rename = "adjust.back")]
    pub adjust_back: Option<String>,
    /// The `waist` item's adjustment.
    #[serde(default, rename = "adjust.waist")]
    pub adjust_waist: Option<String>,
    /// The `hair` item's side: `both`, `l` or `r`; empty means both.
    #[serde(default, rename = "side.hair")]
    pub side_hair: Option<String>,
    /// The `hat` item's side.
    #[serde(default, rename = "side.hat")]
    pub side_hat: Option<String>,
    /// The `face` item's side.
    #[serde(default, rename = "side.face")]
    pub side_face: Option<String>,
    /// The `shirt` item's side.
    #[serde(default, rename = "side.shirt")]
    pub side_shirt: Option<String>,
    /// The `pants` item's side.
    #[serde(default, rename = "side.pants")]
    pub side_pants: Option<String>,
    /// The `shoes` item's side.
    #[serde(default, rename = "side.shoes")]
    pub side_shoes: Option<String>,
    /// The `back` item's side.
    #[serde(default, rename = "side.back")]
    pub side_back: Option<String>,
    /// The `waist` item's side.
    #[serde(default, rename = "side.waist")]
    pub side_waist: Option<String>,
}

/// Save the form's body, proportions and tints, keeping the wardrobe the record already carries.
pub async fn character_save_endpoint(
    State(state): State<AppState>,
    headers: HeaderMap,
    Form(form): Form<CharacterForm>,
) -> Response {
    let locale = request_locale(&state, &headers);
    let (token, session) = match current_session_checked(&state, &headers).await {
        Ok(Some(found)) => found,
        Ok(None) => return Redirect::to("/login").into_response(),
        Err(error) => {
            tracing::error!(error = %error, "session could not be read for a character save");
            return AppError::Unavailable.into_response();
        }
    };
    if !state
        .csrf
        .verify(&form.csrf_token, token.hash().as_bytes(), state.now())
    {
        return Redirect::to("/character").into_response();
    }
    let Some(account) = account_id(&state, &session).await else {
        return Redirect::to("/login").into_response();
    };
    let stored = match state.avatars.load(account).await {
        Ok(stored) => stored,
        Err(error) => {
            tracing::error!(error = %error, "saved look could not be read for a character save");
            return AppError::Unavailable.into_response();
        }
    };
    let (mut look, revision) =
        stored.map_or_else(|| (default_look(), 0), |saved| (saved.look, saved.revision));
    let csrf = state.csrf.issue(token.hash().as_bytes(), state.now()).ok();
    if let Err(message) = apply_form(&mut look, &form) {
        let presets = preset_rows(&state, account).await;
        let revisions = revision_rows(&state, account, revision).await;
        let view = view_of(
            &look,
            revision,
            csrf,
            Some(message),
            false,
            presets,
            revisions,
        );
        return render_page(&state, locale, &view, StatusCode::BAD_REQUEST);
    }
    if let Err(refusal) = look.validate() {
        let presets = preset_rows(&state, account).await;
        let revisions = revision_rows(&state, account, revision).await;
        let view = view_of(
            &look,
            revision,
            csrf,
            Some(refusal.to_string()),
            false,
            presets,
            revisions,
        );
        return render_page(&state, locale, &view, StatusCode::BAD_REQUEST);
    }
    let expected = form.expected_revision.trim().parse::<u32>().ok();
    match state
        .avatars
        .save(account, &look, expected, state.now())
        .await
    {
        Ok(SaveOutcome::Saved { .. }) => Redirect::to("/character?saved=1").into_response(),
        Ok(SaveOutcome::Conflict { current }) => {
            let message = state.i18n.format(
                locale,
                "character.editor.conflict",
                &[("current", &current.to_string())],
            );
            let presets = preset_rows(&state, account).await;
            let revisions = revision_rows(&state, account, revision).await;
            let view = view_of(
                &look,
                revision,
                csrf,
                Some(message),
                false,
                presets,
                revisions,
            );
            render_page(&state, locale, &view, StatusCode::CONFLICT)
        }
        Err(error) => {
            tracing::error!(error = %error, "saved look could not be written for a character save");
            AppError::Unavailable.into_response()
        }
    }
}

/// Apply the form's values to the record. A field that cannot be read is a refusal naming it, never a silent default.
fn apply_form(look: &mut Look, form: &CharacterForm) -> std::result::Result<(), String> {
    look.body = parse_pin(&form.body, "body")?;
    let fit = [
        ("height", &form.fit_height),
        ("width", &form.fit_width),
        ("depth", &form.fit_depth),
        ("head", &form.fit_head),
        ("shoulder", &form.fit_shoulder),
        ("hip", &form.fit_hip),
        ("arm", &form.fit_arm),
        ("leg", &form.fit_leg),
        ("torso", &form.fit_torso),
    ];
    for (channel, value) in fit {
        let text = value.as_deref().map(str::trim).unwrap_or_default();
        if text.is_empty() {
            look.fit.remove(channel);
            continue;
        }
        let parsed: u32 = text
            .parse()
            .map_err(|_| format!("fit.{channel} is not a whole number of per-mille"))?;
        look.fit.insert(channel.to_owned(), parsed);
    }
    for (channel, value) in [
        ("skin", &form.tint_skin),
        ("hair", &form.tint_hair),
        ("eyes", &form.tint_eyes),
    ] {
        let text = value.as_deref().map(str::trim).unwrap_or_default();
        if text.is_empty() {
            look.tint.remove(channel);
            continue;
        }
        look.tint.insert(channel.to_owned(), text.to_owned());
    }
    for (channel, value, adjust, side) in [
        ("hair", &form.slot_hair, &form.adjust_hair, &form.side_hair),
        ("hat", &form.slot_hat, &form.adjust_hat, &form.side_hat),
        ("face", &form.slot_face, &form.adjust_face, &form.side_face),
        (
            "shirt",
            &form.slot_shirt,
            &form.adjust_shirt,
            &form.side_shirt,
        ),
        (
            "pants",
            &form.slot_pants,
            &form.adjust_pants,
            &form.side_pants,
        ),
        (
            "shoes",
            &form.slot_shoes,
            &form.adjust_shoes,
            &form.side_shoes,
        ),
        ("back", &form.slot_back, &form.adjust_back, &form.side_back),
        (
            "waist",
            &form.slot_waist,
            &form.adjust_waist,
            &form.side_waist,
        ),
    ] {
        apply_slot(
            look,
            channel,
            value.as_deref(),
            adjust.as_deref(),
            side.as_deref(),
        )?;
    }
    Ok(())
}

/// Wear, replace or clear one channel's item.
///
/// The wardrobe is the platform's own, so a pin is accepted only when it names a shipped garment in that channel. The
/// refusal says which rule it broke: an id the platform does not ship, or an item that belongs to another channel. An
/// empty value clears the channel, which is how an item comes off without a second endpoint.
fn apply_slot(
    look: &mut Look,
    channel: &str,
    value: Option<&str>,
    adjustment: Option<&str>,
    side: Option<&str>,
) -> std::result::Result<(), String> {
    let text = value.map(str::trim).unwrap_or_default();
    let adjust_text = adjustment.map(str::trim).unwrap_or_default();
    let side_text = side.map(str::trim).unwrap_or_default();
    let side_text = if side_text.is_empty() {
        "both"
    } else {
        side_text
    };
    let Some(side) = Side::parse(side_text) else {
        return Err(format!(
            "side.{channel} must be both, l or r, not {side_text:?}"
        ));
    };
    if text.is_empty() {
        if !adjust_text.is_empty() {
            return Err(format!(
                "adjust.{channel} has nothing to adjust; slot.{channel} is empty"
            ));
        }
        if side != Side::Both {
            return Err(format!(
                "side.{channel} has nothing to wear; slot.{channel} is empty"
            ));
        }
        look.slots.remove(channel);
        return Ok(());
    }
    let pin = parse_pin(text, &format!("slot.{channel}"))?;
    let Some(garment) = first_party_garments()
        .iter()
        .find(|garment| garment.id == pin.asset)
    else {
        return Err(format!(
            "slot.{channel} names an item the platform does not ship"
        ));
    };
    if garment.channel != channel {
        return Err(format!(
            "slot.{channel} names {}, which is worn in {}",
            garment.title, garment.channel
        ));
    }
    if pin.version != 1 {
        return Err(format!(
            "{} has no version {}; the wardrobe ships version 1",
            garment.title, pin.version
        ));
    }
    let was = look
        .slots
        .get(channel)
        .and_then(|pieces| pieces.first())
        .map(|piece| piece.side);
    let mut piece = Piece::new(pin.asset, pin.version);
    piece.side = side;
    piece.adjust = parse_adjust(adjust_text, &format!("adjust.{channel}"))?;
    // Moving a piece across the body's own plane mirrors its placement, exactly as `Look::mirror` does to a stored
    // piece: the offset across the frame and the two rotations that swing across it change sign, the twist and the
    // scale do not. Choosing a side is therefore the mirror action, and there is no second control to forget.
    if matches!(
        (was, side),
        (Some(Side::Left), Side::Right) | (Some(Side::Right), Side::Left)
    ) && let Some(adjust) = piece.adjust.as_mut()
    {
        adjust.t_mm[0] = adjust.t_mm[0].saturating_neg();
        adjust.r_mdeg[1] = adjust.r_mdeg[1].saturating_neg();
        adjust.r_mdeg[2] = adjust.r_mdeg[2].saturating_neg();
    }
    look.slots.insert(channel.to_owned(), vec![piece]);
    Ok(())
}

/// Read an adjustment: `tx,ty,tz,rx,ry,rz,scale` in millimetres, millidegrees and per-mille.
///
/// An empty value and an all-neutral one both mean "as made", and neither is stored: a record keeps an adjustment only
/// when the person actually changed something, so the canonical bytes and their hash stay honest.
fn parse_adjust(text: &str, field: &str) -> std::result::Result<Option<Adjust>, String> {
    let text = text.trim();
    if text.is_empty() {
        return Ok(None);
    }
    let parts: Vec<&str> = text.split(',').map(str::trim).collect();
    if parts.len() != 7 {
        return Err(format!(
            "{field} must be tx,ty,tz,rx,ry,rz,scale, like 0,0,0,0,0,0,1000"
        ));
    }
    let mut numbers = [0i64; 7];
    for (index, part) in parts.iter().enumerate() {
        numbers[index] = part
            .parse::<i64>()
            .map_err(|_| format!("{field} {part:?} is not a whole number"))?;
    }
    let t_mm = bounded(
        [numbers[0], numbers[1], numbers[2]],
        MAX_OFFSET_MM,
        field,
        "offset",
    )?;
    let r_mdeg = bounded(
        [numbers[3], numbers[4], numbers[5]],
        MAX_ROTATION_MDEG,
        field,
        "rotation",
    )?;
    let scale = numbers[6];
    if !(i64::from(MIN_SCALE_PERMILLE)..=i64::from(MAX_SCALE_PERMILLE)).contains(&scale) {
        return Err(format!(
            "{field} scale must be {MIN_SCALE_PERMILLE}..={MAX_SCALE_PERMILLE}, not {scale}"
        ));
    }
    let s_permille = u32::try_from(scale)
        .map_err(|_| format!("{field} scale is not a whole number of per-mille"))?;
    if t_mm == [0, 0, 0] && r_mdeg == [0, 0, 0] && s_permille == 1_000 {
        return Ok(None);
    }
    Ok(Some(Adjust {
        t_mm,
        r_mdeg,
        s_permille,
    }))
}

/// Three axes, each within plus or minus `limit`, with the refusal naming the axis it could not accept.
fn bounded(
    axes: [i64; 3],
    limit: i32,
    field: &str,
    name: &str,
) -> std::result::Result<[i32; 3], String> {
    let mut out = [0i32; 3];
    for (axis, value) in axes.iter().enumerate() {
        if value.unsigned_abs() > u64::try_from(limit).unwrap_or(u64::MAX) {
            return Err(format!("{field} {name}[{axis}] must be within ±{limit}"));
        }
        out[axis] =
            i32::try_from(*value).map_err(|_| format!("{field} {name}[{axis}] is too large"))?;
    }
    Ok(out)
}

/// Read a form value that pins an asset: `uuid@version` and nothing else. `field` names the control in the refusal.
fn parse_pin(text: &str, field: &str) -> std::result::Result<AssetPin, String> {
    let Some((id, version)) = text.split_once('@') else {
        return Err(format!(
            "{field} must be an asset id and a version, like <uuid>@1"
        ));
    };
    let asset =
        Uuid::parse_str(id.trim()).map_err(|_| format!("{field} {id:?} is not an asset id"))?;
    let version: u32 = version
        .trim()
        .parse()
        .map_err(|_| format!("{field} version {version:?} is not a whole number"))?;
    Ok(AssetPin { asset, version })
}

/// The body `POST /v1/character` accepts.
#[derive(Debug, Deserialize)]
pub struct SaveBody {
    /// The whole record, in the canonical schema.
    pub look: serde_json::Value,
    /// The revision the caller last saw. Absent means "write regardless".
    #[serde(default)]
    pub expected_revision: Option<u32>,
}

/// Read the signed-in account's active look.
pub async fn record_endpoint(State(state): State<AppState>, headers: HeaderMap) -> Response {
    let account = match account_for(&state, &headers).await {
        Ok(account) => account,
        Err(response) => return response,
    };
    match state.avatars.load(account).await {
        Ok(Some(saved)) => {
            let canonical = saved.look.to_canonical();
            let look = serde_json::from_str::<serde_json::Value>(&canonical)
                .unwrap_or(serde_json::Value::Null);
            json_response(
                StatusCode::OK,
                json!({
                    "revision": saved.revision,
                    "hash": saved.hash,
                    "look": look,
                    "canonical": canonical,
                }),
            )
        }
        Ok(None) => json_response(
            StatusCode::OK,
            json!({ "revision": 0, "hash": null, "look": null, "canonical": null }),
        ),
        Err(error) => {
            tracing::error!(error = %error, "saved look could not be read");
            AppError::Unavailable.into_response()
        }
    }
}

/// Write the signed-in account's active look.
pub async fn save_endpoint(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(body): Json<SaveBody>,
) -> Response {
    let account = match account_for(&state, &headers).await {
        Ok(account) => account,
        Err(response) => return response,
    };
    let text = serde_json::to_string(&body.look).unwrap_or_default();
    let look = match Look::from_json(&text) {
        Ok(look) => look,
        Err(refusal) => {
            let (status, answer) = refusal_answer(&refusal);
            return json_response(status, answer);
        }
    };
    match state
        .avatars
        .save(account, &look, body.expected_revision, state.now())
        .await
    {
        Ok(outcome) => {
            let (status, answer) = save_answer(&outcome, body.expected_revision);
            json_response(status, answer)
        }
        Err(error) => {
            tracing::error!(error = %error, "saved look could not be written");
            AppError::Unavailable.into_response()
        }
    }
}

/// The account behind the session. The look tables are keyed by the account id, so a run without a database cannot
/// answer this endpoint honestly; it says so instead of inventing an identity.
async fn account_for(state: &AppState, headers: &HeaderMap) -> std::result::Result<Uuid, Response> {
    let (_, session) = match current_session_checked(state, headers).await {
        Ok(Some(found)) => found,
        Ok(None) => return Err(AppError::Unauthorized.into_response()),
        Err(error) => {
            tracing::error!(error = %error, "session could not be read for /v1/character");
            return Err(AppError::Unavailable.into_response());
        }
    };
    let Some(db) = state.db.as_ref() else {
        return Err(AppError::Unavailable.into_response());
    };
    match Accounts::new(db.pool().clone())
        .find_by_pseudonym(session.subject.as_str())
        .await
    {
        Ok(Some(account)) => Ok(account.id),
        Ok(None) => Err(AppError::Unauthorized.into_response()),
        Err(error) => {
            tracing::error!(error = %error, "account could not be read for /v1/character");
            Err(AppError::Unavailable.into_response())
        }
    }
}

fn save_answer(outcome: &SaveOutcome, expected: Option<u32>) -> (StatusCode, serde_json::Value) {
    match outcome {
        SaveOutcome::Saved {
            revision,
            hash,
            changed,
        } => (
            StatusCode::OK,
            json!({ "revision": revision, "hash": hash, "changed": changed }),
        ),
        SaveOutcome::Conflict { current } => (
            StatusCode::CONFLICT,
            json!({
                "error": "revision_conflict",
                "current": current,
                "expected": expected,
            }),
        ),
    }
}

fn refusal_answer(refusal: &LookRefusal) -> (StatusCode, serde_json::Value) {
    (
        StatusCode::BAD_REQUEST,
        json!({ "error": "look_refused", "detail": refusal.to_string() }),
    )
}

fn json_response(status: StatusCode, body: serde_json::Value) -> Response {
    let mut response = (status, Json(body)).into_response();
    response
        .headers_mut()
        .insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    response
}

/// The signed-in account behind a CSRF-checked form post, and the session hash the page's token was issued for.
async fn form_account(
    state: &AppState,
    headers: &HeaderMap,
    csrf_token: &str,
) -> std::result::Result<(Uuid, Vec<u8>), Response> {
    let (token, session) = match current_session_checked(state, headers).await {
        Ok(Some(found)) => found,
        Ok(None) => return Err(Redirect::to("/login").into_response()),
        Err(error) => {
            tracing::error!(error = %error, "session could not be read for a character form");
            return Err(AppError::Unavailable.into_response());
        }
    };
    let hash = token.hash().as_bytes().to_vec();
    if !state.csrf.verify(csrf_token, &hash, state.now()) {
        return Err(Redirect::to("/character").into_response());
    }
    match account_id(state, &session).await {
        Some(account) => Ok((account, hash)),
        None => Err(Redirect::to("/login").into_response()),
    }
}

/// What naming a look posts.
#[derive(Debug, Deserialize)]
pub struct PresetNameForm {
    /// Session-bound CSRF token.
    pub csrf_token: String,
    /// The name inside the account's ten.
    pub name: String,
}

/// What wearing or deleting one posts: the token, and the revision the page was rendered from.
#[derive(Debug, Deserialize)]
pub struct PresetActionForm {
    /// Session-bound CSRF token.
    pub csrf_token: String,
    /// The revision the page was rendered from; empty means "write regardless".
    #[serde(default)]
    pub expected_revision: String,
}

/// Keep the active look under a name (D7).
///
/// The preset snapshots what the account is wearing now, not what the form posts, so naming a look cannot store a
/// half-typed edit. A full list of ten is a refusal the page shows, never a silent replace.
pub async fn preset_save_endpoint(
    State(state): State<AppState>,
    headers: HeaderMap,
    Form(form): Form<PresetNameForm>,
) -> Response {
    let locale = request_locale(&state, &headers);
    let (account, hash) = match form_account(&state, &headers, &form.csrf_token).await {
        Ok(found) => found,
        Err(response) => return response,
    };
    let look = match state.avatars.load(account).await {
        Ok(Some(saved)) => saved.look,
        Ok(None) => return Redirect::to("/character").into_response(),
        Err(error) => {
            tracing::error!(error = %error, "saved look could not be read for a preset");
            return AppError::Unavailable.into_response();
        }
    };
    match state
        .avatars
        .save_preset(
            account,
            &form.name,
            &look,
            PresetVisibility::Private,
            state.now(),
        )
        .await
    {
        Ok(PresetOutcome::Saved(_)) => Redirect::to("/character").into_response(),
        Ok(PresetOutcome::LimitReached { max }) => {
            let message = state.i18n.format(
                locale,
                "character.preset.limit",
                &[("max", &max.to_string())],
            );
            let csrf = state.csrf.issue(&hash, state.now()).ok();
            match build_view(&state, Some(account), csrf, Some(message), false).await {
                Ok(view) => render_page(&state, locale, &view, StatusCode::BAD_REQUEST),
                Err(response) => response,
            }
        }
        Err(error) => {
            tracing::error!(error = %error, "a preset could not be written");
            AppError::Unavailable.into_response()
        }
    }
}

/// Save a look the account chose through a form: the page's revision guards it, and a stale page is a conflict the
/// editor shows rather than a lost edit.
async fn save_from_form(
    state: &AppState,
    account: Uuid,
    hash: &[u8],
    look: &Look,
    expected_revision: &str,
    conflict_key: &str,
    headers: &HeaderMap,
) -> Response {
    let locale = request_locale(state, headers);
    let expected = expected_revision.trim().parse::<u32>().ok();
    match state
        .avatars
        .save(account, look, expected, state.now())
        .await
    {
        Ok(SaveOutcome::Saved { .. }) => Redirect::to("/character?saved=1").into_response(),
        Ok(SaveOutcome::Conflict { current }) => {
            let message =
                state
                    .i18n
                    .format(locale, conflict_key, &[("current", &current.to_string())]);
            let csrf = state.csrf.issue(hash, state.now()).ok();
            match build_view(state, Some(account), csrf, Some(message), false).await {
                Ok(view) => render_page(state, locale, &view, StatusCode::CONFLICT),
                Err(response) => response,
            }
        }
        Err(error) => {
            tracing::error!(error = %error, "a chosen look could not be saved");
            AppError::Unavailable.into_response()
        }
    }
}

/// Wear a named preset, keeping the revision the page was rendered from.
pub async fn preset_apply_endpoint(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(id): Path<Uuid>,
    Form(form): Form<PresetActionForm>,
) -> Response {
    let (account, hash) = match form_account(&state, &headers, &form.csrf_token).await {
        Ok(found) => found,
        Err(response) => return response,
    };
    let look = match state.avatars.preset_look(account, id).await {
        Ok(Some(look)) => look,
        Ok(None) => return Redirect::to("/character").into_response(),
        Err(error) => {
            tracing::error!(error = %error, "a preset's look could not be read");
            return AppError::Unavailable.into_response();
        }
    };
    save_from_form(
        &state,
        account,
        &hash,
        &look,
        &form.expected_revision,
        "character.preset.conflict",
        &headers,
    )
    .await
}

/// Restore an earlier look. The restore saves a new revision with that look's bytes rather than rewinding the counter,
/// so the history stays append-only and no page's `expected_revision` can become true a second time.
pub async fn revision_restore_endpoint(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(revision): Path<u32>,
    Form(form): Form<PresetActionForm>,
) -> Response {
    let (account, hash) = match form_account(&state, &headers, &form.csrf_token).await {
        Ok(found) => found,
        Err(response) => return response,
    };
    let look = match state.avatars.revision_look(account, revision).await {
        Ok(Some(look)) => look,
        Ok(None) => return Redirect::to("/character").into_response(),
        Err(error) => {
            tracing::error!(error = %error, "an earlier look could not be read");
            return AppError::Unavailable.into_response();
        }
    };
    save_from_form(
        &state,
        account,
        &hash,
        &look,
        &form.expected_revision,
        "character.revision.conflict",
        &headers,
    )
    .await
}

/// Delete a named preset. An id that is not this account's removes nothing and redirects, which is the same answer
/// the owner sees for an id that never existed.
pub async fn preset_delete_endpoint(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(id): Path<Uuid>,
    Form(form): Form<PresetActionForm>,
) -> Response {
    let (account, _) = match form_account(&state, &headers, &form.csrf_token).await {
        Ok(found) => found,
        Err(response) => return response,
    };
    match state.avatars.delete_preset(account, id, state.now()).await {
        Ok(_) => Redirect::to("/character").into_response(),
        Err(error) => {
            tracing::error!(error = %error, "a preset could not be deleted");
            AppError::Unavailable.into_response()
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn f26_a_stale_edit_answers_409_and_names_the_current_revision() {
        let (status, body) = save_answer(&SaveOutcome::Conflict { current: 4 }, Some(3));
        assert_eq!(status, StatusCode::CONFLICT);
        assert_eq!(body["error"], "revision_conflict");
        assert_eq!(body["current"], 4);
        assert_eq!(body["expected"], 3);

        let (status, body) = save_answer(
            &SaveOutcome::Saved {
                revision: 5,
                hash: "ab".repeat(32),
                changed: true,
            },
            Some(4),
        );
        assert_eq!(status, StatusCode::OK);
        assert_eq!(body["revision"], 5);
        assert_eq!(body["changed"], true);
    }

    #[test]
    fn a_body_field_must_be_an_id_and_a_version() {
        let pin = parse_pin("a490f43d-da33-5de0-b034-77db16c78a71@2", "body").expect("a body pin");
        assert_eq!(pin.version, 2);
        assert!(
            parse_pin("assets/models/player/body_a.glb", "body")
                .unwrap_err()
                .contains("like <uuid>@1")
        );
        assert!(
            parse_pin("not-a-uuid@1", "body")
                .unwrap_err()
                .contains("is not an asset id")
        );
        assert!(
            parse_pin("a490f43d-da33-5de0-b034-77db16c78a71@x", "body")
                .unwrap_err()
                .contains("is not a whole number")
        );
    }

    fn form() -> CharacterForm {
        CharacterForm {
            csrf_token: String::new(),
            expected_revision: String::new(),
            body: "a490f43d-da33-5de0-b034-77db16c78a71@1".to_owned(),
            fit_height: None,
            fit_width: None,
            fit_depth: None,
            fit_head: None,
            fit_shoulder: None,
            fit_hip: None,
            fit_arm: None,
            fit_leg: None,
            fit_torso: None,
            tint_skin: None,
            tint_hair: None,
            tint_eyes: None,
            slot_hair: None,
            slot_hat: None,
            slot_face: None,
            slot_shirt: None,
            slot_pants: None,
            slot_shoes: None,
            slot_back: None,
            slot_waist: None,
            adjust_hair: None,
            adjust_hat: None,
            adjust_face: None,
            adjust_shirt: None,
            adjust_pants: None,
            adjust_shoes: None,
            adjust_back: None,
            adjust_waist: None,
            side_hair: None,
            side_hat: None,
            side_face: None,
            side_shirt: None,
            side_pants: None,
            side_shoes: None,
            side_back: None,
            side_waist: None,
        }
    }

    #[test]
    fn moving_a_piece_to_the_other_side_mirrors_its_placement() {
        let beanie = garment("hat");
        let mut look = Look::new(AssetPin {
            asset: Uuid::nil(),
            version: 1,
        });
        let mut form = form();
        form.slot_hat = Some(format!("{}@1", beanie.id));
        form.side_hat = Some("l".to_owned());
        form.adjust_hat = Some("20,0,0,0,30,40,1000".to_owned());
        apply_form(&mut look, &form).expect("the beanie is shipped");
        assert_eq!(look.slots["hat"][0].side, Side::Left);
        let placed = look.slots["hat"][0].adjust.expect("an adjustment");
        form.side_hat = Some("r".to_owned());
        apply_form(&mut look, &form).expect("moving to the other side is a valid look");
        let moved = look.slots["hat"][0].adjust.expect("an adjustment");
        assert_eq!(look.slots["hat"][0].side, Side::Right);
        assert_eq!(
            moved.t_mm,
            [-placed.t_mm[0], placed.t_mm[1], placed.t_mm[2]]
        );
        assert_eq!(
            moved.r_mdeg,
            [placed.r_mdeg[0], -placed.r_mdeg[1], -placed.r_mdeg[2]]
        );
        assert_eq!(moved.s_permille, placed.s_permille);
        look.validate().expect("a mirrored piece is still valid");
    }

    #[test]
    fn a_side_that_is_not_a_side_is_refused_by_name() {
        let beanie = garment("hat");
        let mut look = Look::new(AssetPin {
            asset: Uuid::nil(),
            version: 1,
        });
        let mut form = form();
        form.slot_hat = Some(format!("{}@1", beanie.id));
        form.side_hat = Some("middle".to_owned());
        let refusal = apply_form(&mut look, &form).expect_err("middle is not a side");
        assert!(refusal.contains("side.hat"), "{refusal}");
        assert!(refusal.contains("both, l or r"), "{refusal}");
        assert!(look.slots.is_empty());
    }

    fn garment(channel: &str) -> &'static crate::cli::FirstPartyGarment {
        first_party_garments()
            .iter()
            .find(|garment| garment.channel == channel)
            .expect("a shipped garment in that channel")
    }

    #[test]
    fn a_shipped_garment_is_worn_and_survives_validation() {
        let tee = garment("shirt");
        let mut look = Look::new(AssetPin {
            asset: Uuid::parse_str("a490f43d-da33-5de0-b034-77db16c78a71").expect("a uuid"),
            version: 1,
        });
        let mut form = form();
        form.slot_shirt = Some(format!("{}@1", tee.id));
        apply_form(&mut look, &form).expect("the tee is shipped");
        assert_eq!(look.slots["shirt"].len(), 1);
        assert_eq!(look.slots["shirt"][0].pin.asset, tee.id);
        look.validate()
            .expect("a worn shipped garment is a valid look");
        assert!(look.to_canonical().contains(&tee.id.to_string()));
    }

    #[test]
    fn an_item_the_platform_does_not_ship_is_refused_by_name() {
        let mut look = Look::new(AssetPin {
            asset: Uuid::nil(),
            version: 1,
        });
        let mut form = form();
        form.slot_shirt = Some("b823c28b-5a15-58ac-9dd7-706a336626a6@1".to_owned());
        let refusal = apply_form(&mut look, &form).expect_err("an unshipped id");
        assert!(refusal.contains("slot.shirt"), "{refusal}");
        assert!(refusal.contains("does not ship"), "{refusal}");
        assert!(look.slots.is_empty());
    }

    #[test]
    fn a_garment_in_the_wrong_channel_is_refused_without_writing() {
        let beanie = garment("hat");
        let mut look = Look::new(AssetPin {
            asset: Uuid::nil(),
            version: 1,
        });
        let mut form = form();
        form.slot_shirt = Some(format!("{}@1", beanie.id));
        let refusal = apply_form(&mut look, &form).expect_err("a hat is not a shirt");
        assert!(refusal.contains("worn in hat"), "{refusal}");
        assert!(look.slots.is_empty());
    }

    #[test]
    fn an_adjustment_rides_on_the_worn_piece() {
        let tee = garment("shirt");
        let mut look = Look::new(AssetPin {
            asset: Uuid::nil(),
            version: 1,
        });
        apply_slot(
            &mut look,
            "shirt",
            Some(&format!("{}@1", tee.id)),
            Some("0,10,0,0,30,0,1050"),
            None,
        )
        .expect("a shipped shirt with a readable adjustment");
        let adjust = look.slots["shirt"][0]
            .adjust
            .as_ref()
            .expect("the adjustment is stored");
        assert_eq!(adjust.t_mm, [0, 10, 0]);
        assert_eq!(adjust.r_mdeg, [0, 30, 0]);
        assert_eq!(adjust.s_permille, 1_050);
    }

    #[test]
    fn a_neutral_adjustment_is_not_stored() {
        let tee = garment("shirt");
        let mut look = Look::new(AssetPin {
            asset: Uuid::nil(),
            version: 1,
        });
        apply_slot(
            &mut look,
            "shirt",
            Some(&format!("{}@1", tee.id)),
            Some("0, 0, 0, 0, 0, 0, 1000"),
            None,
        )
        .expect("a neutral adjustment is accepted and dropped");
        assert!(look.slots["shirt"][0].adjust.is_none());
    }

    #[test]
    fn an_adjustment_out_of_bounds_is_refused_by_field() {
        let tee = garment("shirt");
        let mut look = Look::new(AssetPin {
            asset: Uuid::nil(),
            version: 1,
        });
        let refusal = apply_slot(
            &mut look,
            "shirt",
            Some(&format!("{}@1", tee.id)),
            Some("0,400,0,0,0,0,1000"),
            None,
        )
        .expect_err("400 mm is past the platform bound");
        assert!(refusal.contains("adjust.shirt"), "{refusal}");
        assert!(refusal.contains("offset[1]"), "{refusal}");
    }

    #[test]
    fn an_adjustment_with_nothing_to_adjust_is_refused() {
        let mut look = Look::new(AssetPin {
            asset: Uuid::nil(),
            version: 1,
        });
        let refusal = apply_slot(
            &mut look,
            "shirt",
            Some(""),
            Some("0,10,0,0,0,0,1000"),
            None,
        )
        .expect_err("an empty slot cannot be adjusted");
        assert!(refusal.contains("nothing to adjust"), "{refusal}");
        assert!(look.slots.is_empty());
    }

    #[test]
    fn an_empty_slot_takes_the_item_off() {
        let tee = garment("shirt");
        let mut look = Look::new(AssetPin {
            asset: Uuid::nil(),
            version: 1,
        });
        look.wear("shirt", Piece::new(tee.id, 1)).expect("wear");
        let mut form = form();
        form.slot_shirt = Some(String::new());
        apply_form(&mut look, &form).expect("an empty slot is accepted");
        assert!(look.slots.is_empty());
    }

    #[test]
    fn f26_a_refused_look_names_the_channel_it_could_not_accept() {
        let refusal = LookRefusal::UnknownChannel("cape".to_owned());
        let (status, body) = refusal_answer(&refusal);
        assert_eq!(status, StatusCode::BAD_REQUEST);
        assert_eq!(body["error"], "look_refused");
        assert!(
            body["detail"]
                .as_str()
                .is_some_and(|detail| detail.contains("cape"))
        );
        assert!(!format!("{refusal:?}").contains("panicked"));
    }
}

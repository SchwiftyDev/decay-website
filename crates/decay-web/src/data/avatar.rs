//! The saved look (D3): canonical bytes, their hash, and the pointer an account holds.
//!
//! An appearance is content, not a person. [`Look`] is the whole record: a body pin, ordered pieces per wear
//! channel, tints and fit, all integers. [`Look::to_canonical`] writes it with sorted keys and no whitespace, and
//! [`Look::hash`] is BLAKE3 over exactly those bytes. Two accounts wearing the same outfit therefore resolve to one
//! `avatar_look` row, one poster and one preview bundle, and a published game can pin a hash with no account at all.
//!
//! Every bound here is a platform bound, not an asset's: the item-declared limits (a tophat's ±40 mm, a monocle's
//! ±8 mm) arrive with the wardrobe in D5, and the codec's job today is to refuse what no item could ever declare.
//! The eight wear channels and the nine fit channels are the defaults the plan ships at 1.0; `wear_channel` rows are
//! the cooker's (D5), and the codec reads its table here because a saved look has to be writable before a wardrobe
//! exists.
//!
//! [`Avatars`] is the in-memory store the drill runs against, and [`PgAvatars`] is the same behaviour in SQL. Both
//! deduplicate by construction, both write no revision for an unchanged save, both trim history to five pointers,
//! and both release a look only when the last reference goes away and the seven day grace has passed.
//!
//! @requirements F-26

use std::collections::{BTreeMap, HashMap, HashSet};
use std::fmt;
use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use serde_json::{Map, Value};
use sqlx::{PgPool, Row};
use uuid::Uuid;

use crate::error::{Error, Result};

/// The canonical record's ceiling. The worst honest look is thirteen adjusted entries at about 1.3 KiB.
pub const MAX_LOOK_BYTES: usize = 2048;
/// Total pieces one look may wear, which is the eight channels' layer budget: 1+1+1+3+3+1+1+2.
pub const MAX_PIECES: usize = 13;
/// How many pointers an account's history keeps. A trim removes pointers, never appearance bytes.
pub const REVISIONS_KEPT: usize = 5;
/// Named outfits per account.
pub const MAX_PRESETS: usize = 10;
/// The same seven day reclaimable window the storage ledger uses.
pub const LOOK_GRACE_SECS: i64 = 604_800;
/// The largest player offset the platform permits on any axis, in millimetres.
pub const MAX_OFFSET_MM: i32 = 250;
/// The largest player rotation the platform permits on any axis, in millidegrees (±180°).
pub const MAX_ROTATION_MDEG: i32 = 180_000;
/// The narrowest uniform scale a player may apply, in per-mille.
pub const MIN_SCALE_PERMILLE: u32 = 500;
/// The widest uniform scale a player may apply, in per-mille.
pub const MAX_SCALE_PERMILLE: u32 = 2_000;
/// The narrowest fit value a body may declare, in per-mille.
pub const MIN_FIT_PERMILLE: u32 = 900;
/// The widest fit value a body may declare, in per-mille.
pub const MAX_FIT_PERMILLE: u32 = 1_100;
/// The fit value that means "unmodified".
pub const NEUTRAL_FIT_PERMILLE: u32 = 1_000;

/// The eight wear channels that ship at 1.0, and how many layers each accepts.
pub const CHANNELS: [(&str, usize); 8] = [
    ("hair", 1),
    ("hat", 1),
    ("face", 1),
    ("shirt", 3),
    ("pants", 3),
    ("shoes", 1),
    ("back", 1),
    ("waist", 2),
];

/// The nine fit channels a body may declare. The first four are required of every body.
pub const FIT_CHANNELS: [&str; 9] = [
    "height", "width", "depth", "head", "shoulder", "hip", "arm", "leg", "torso",
];

/// Tint channels a look may carry today. An item's mask decides which of these it accepts (D5).
pub const TINT_CHANNELS: [&str; 3] = ["skin", "hair", "eyes"];

/// How many layers one channel accepts, or `None` when the channel is not one of the eight.
#[must_use]
pub fn channel_max(channel: &str) -> Option<usize> {
    CHANNELS
        .iter()
        .find(|(name, _)| *name == channel)
        .map(|(_, max)| *max)
}

/// Which side of a symmetric pair a piece is on. Absent means both.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Side {
    /// One entry that serves both sides.
    Both,
    /// The left piece of a pair.
    Left,
    /// The right piece of a pair.
    Right,
}

impl Side {
    /// The value stored in the canonical bytes.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Both => "both",
            Self::Left => "l",
            Self::Right => "r",
        }
    }

    /// Parse a stored value.
    #[must_use]
    pub fn parse(text: &str) -> Option<Self> {
        match text {
            "both" => Some(Self::Both),
            "l" => Some(Self::Left),
            "r" => Some(Self::Right),
            _ => None,
        }
    }
}

/// An asset at one version. A saved look never follows updates: a new version is a new entry the wearer chose.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct AssetPin {
    /// The asset's stable id.
    pub asset: Uuid,
    /// The version that was worn.
    pub version: u32,
}

/// The wearer's transform for one piece, in integer units.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Adjust {
    /// Offset on each axis, millimetres.
    pub t_mm: [i32; 3],
    /// Rotation on each axis, millidegrees.
    pub r_mdeg: [i32; 3],
    /// Uniform scale, per-mille.
    pub s_permille: u32,
}

/// One worn asset: the pin, the side, an optional tint and an optional adjustment.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Piece {
    /// The asset and version.
    pub pin: AssetPin,
    /// Which side of a pair.
    pub side: Side,
    /// `#rrggbb` when the item declares a tint mask.
    pub tint: Option<String>,
    /// The wearer's transform, when the channel permits one.
    pub adjust: Option<Adjust>,
}

impl Piece {
    /// A plain piece with no tint and no adjustment.
    #[must_use]
    pub const fn new(asset: Uuid, version: u32) -> Self {
        Self {
            pin: AssetPin { asset, version },
            side: Side::Both,
            tint: None,
            adjust: None,
        }
    }
}

/// The canonical saved look. Every field is integer or an id; there is nothing here a second language cannot hash.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Look {
    /// The body the wardrobe was fitted to.
    pub body: AssetPin,
    /// Ordered layers per wear channel. Empty channels are absent.
    pub slots: BTreeMap<String, Vec<Piece>>,
    /// Tint channel to `#rrggbb`.
    pub tint: BTreeMap<String, String>,
    /// Fit channel to per-mille.
    pub fit: BTreeMap<String, u32>,
}

impl Look {
    /// The smallest valid look: one body, nothing worn, no tints, no fit.
    #[must_use]
    pub fn new(body: AssetPin) -> Self {
        Self {
            body,
            slots: BTreeMap::new(),
            tint: BTreeMap::new(),
            fit: BTreeMap::new(),
        }
    }

    /// Append one piece to a channel, outermost last.
    ///
    /// # Errors
    ///
    /// Refuses an unknown channel, a full channel, a duplicate asset in the channel, a piece whose pin or
    /// adjustment is outside the platform bounds, and a malformed tint.
    pub fn wear(&mut self, channel: &str, piece: Piece) -> std::result::Result<(), LookRefusal> {
        let max =
            channel_max(channel).ok_or_else(|| LookRefusal::UnknownChannel(channel.to_owned()))?;
        let pieces = self.slots.entry(channel.to_owned()).or_default();
        if pieces.len() >= max {
            return Err(LookRefusal::ChannelFull {
                channel: channel.to_owned(),
                max,
            });
        }
        if piece.pin.version == 0 {
            return Err(LookRefusal::BadPin {
                field: format!("slots.{channel}[{}].v", pieces.len()),
            });
        }
        if let Some(index) = pieces
            .iter()
            .position(|worn| worn.pin.asset == piece.pin.asset)
        {
            return Err(LookRefusal::DuplicatePiece {
                channel: channel.to_owned(),
                index,
            });
        }
        check_piece(&piece, channel, pieces.len())?;
        pieces.push(piece);
        Ok(())
    }

    /// Mirror one worn piece to the other side.
    ///
    /// Mirroring is a record operation, not a render one: the side flips, the X offset and the Y and Z rotations
    /// negate, and the two entries are independent afterwards. A piece that is on both sides has no other side to move
    /// to, and an index the channel does not hold is refused rather than ignored.
    ///
    /// # Errors
    ///
    /// Refuses an unknown channel, an index the channel does not hold, and a piece that is on both sides.
    pub fn mirror(&mut self, channel: &str, index: usize) -> std::result::Result<(), LookRefusal> {
        if channel_max(channel).is_none() {
            return Err(LookRefusal::UnknownChannel(channel.to_owned()));
        }
        let piece = self
            .slots
            .get_mut(channel)
            .and_then(|pieces| pieces.get_mut(index))
            .ok_or_else(|| LookRefusal::NoSuchPiece {
                channel: channel.to_owned(),
                index,
            })?;
        piece.side = match piece.side {
            Side::Left => Side::Right,
            Side::Right => Side::Left,
            Side::Both => {
                return Err(LookRefusal::NotASide {
                    field: format!("slots.{channel}[{index}].side"),
                });
            }
        };
        if let Some(adjust) = piece.adjust.as_mut() {
            // The frame mirrors about the body's own YZ plane, so the offset across it and the two rotations that
            // swing across it change sign; the up offset and the twist about X do not.
            adjust.t_mm[0] = adjust.t_mm[0].saturating_neg();
            adjust.r_mdeg[1] = adjust.r_mdeg[1].saturating_neg();
            adjust.r_mdeg[2] = adjust.r_mdeg[2].saturating_neg();
        }
        Ok(())
    }

    /// Check every rule the canonical record has to satisfy.
    ///
    /// # Errors
    ///
    /// Returns the first refusal, naming the channel, the entry, the field and the bound.
    pub fn validate(&self) -> std::result::Result<(), LookRefusal> {
        if self.body.version == 0 {
            return Err(LookRefusal::BadPin {
                field: "body.v".to_owned(),
            });
        }
        let mut total = 0_usize;
        for (channel, pieces) in &self.slots {
            let max =
                channel_max(channel).ok_or_else(|| LookRefusal::UnknownChannel(channel.clone()))?;
            if pieces.len() > max {
                return Err(LookRefusal::ChannelFull {
                    channel: channel.clone(),
                    max,
                });
            }
            if pieces.is_empty() {
                continue;
            }
            total = total.saturating_add(pieces.len());
            let mut seen = HashSet::new();
            for (index, piece) in pieces.iter().enumerate() {
                if piece.pin.version == 0 {
                    return Err(LookRefusal::BadPin {
                        field: format!("slots.{channel}[{index}].v"),
                    });
                }
                if !seen.insert(piece.pin.asset) {
                    return Err(LookRefusal::DuplicatePiece {
                        channel: channel.clone(),
                        index,
                    });
                }
                check_piece(piece, channel, index)?;
            }
        }
        if total > MAX_PIECES {
            return Err(LookRefusal::TooManyPieces(total));
        }
        for (channel, colour) in &self.tint {
            if !TINT_CHANNELS.contains(&channel.as_str()) {
                return Err(LookRefusal::UnknownTintChannel(channel.clone()));
            }
            check_colour(colour, &format!("tint.{channel}"))?;
        }
        for (channel, value) in &self.fit {
            if !FIT_CHANNELS.contains(&channel.as_str()) {
                return Err(LookRefusal::UnknownFitChannel(channel.clone()));
            }
            if !(MIN_FIT_PERMILLE..=MAX_FIT_PERMILLE).contains(value) {
                return Err(LookRefusal::FitOutOfRange {
                    channel: channel.clone(),
                    value: *value,
                });
            }
        }
        let written = self.to_canonical();
        if written.len() > MAX_LOOK_BYTES {
            return Err(LookRefusal::TooLarge(written.len()));
        }
        Ok(())
    }

    /// The canonical bytes: sorted keys, no whitespace, integers only.
    ///
    /// This is the one producer of saved-look bytes on the platform, so two languages cannot disagree about a hash
    /// by formatting the same record differently.
    #[must_use]
    pub fn to_canonical(&self) -> String {
        let mut out = String::with_capacity(512);
        out.push_str("{\"body\":{\"asset\":\"");
        out.push_str(&self.body.asset.to_string());
        out.push_str("\",\"v\":");
        out.push_str(&self.body.version.to_string());
        out.push_str("},\"fit\":{");
        for (index, (channel, value)) in self.fit.iter().enumerate() {
            if index > 0 {
                out.push(',');
            }
            out.push('"');
            out.push_str(channel);
            out.push_str("\":");
            out.push_str(&value.to_string());
        }
        out.push_str("},\"slots\":{");
        let mut written_channel = 0_usize;
        for (channel, pieces) in &self.slots {
            if pieces.is_empty() {
                continue;
            }
            if written_channel > 0 {
                out.push(',');
            }
            written_channel += 1;
            out.push('"');
            out.push_str(channel);
            out.push_str("\":[");
            for (index, piece) in pieces.iter().enumerate() {
                if index > 0 {
                    out.push(',');
                }
                write_piece(&mut out, piece);
            }
            out.push(']');
        }
        out.push_str("},\"tint\":{");
        for (index, (channel, colour)) in self.tint.iter().enumerate() {
            if index > 0 {
                out.push(',');
            }
            out.push('"');
            out.push_str(channel);
            out.push_str("\":\"");
            out.push_str(colour);
            out.push('"');
        }
        out.push_str("},\"v\":1}");
        out
    }

    /// BLAKE3 of [`Self::to_canonical`], lower-case hex.
    #[must_use]
    pub fn hash(&self) -> String {
        blake3::hash(self.to_canonical().as_bytes())
            .to_hex()
            .to_string()
    }

    /// Parse a record from JSON, accepting any key order, then validate and canonicalize it.
    ///
    /// # Errors
    ///
    /// Refuses malformed JSON, an unknown field, a missing field, a float, a version other than 1, and every
    /// semantic rule [`Self::validate`] checks.
    pub fn from_json(text: &str) -> std::result::Result<Self, LookRefusal> {
        let value: Value = serde_json::from_str(text).map_err(|_| LookRefusal::NotJson)?;
        let look = Self::from_value(&value)?;
        look.validate()?;
        Ok(look)
    }

    /// Parse bytes that are required to already be canonical. A stored row that is not is a corruption, not a
    /// variant.
    ///
    /// # Errors
    ///
    /// As [`Self::from_json`], plus [`LookRefusal::NotCanonical`] when the text is not the canonical spelling.
    pub fn from_canonical(text: &str) -> std::result::Result<Self, LookRefusal> {
        let look = Self::from_json(text)?;
        if look.to_canonical() == text {
            Ok(look)
        } else {
            Err(LookRefusal::NotCanonical)
        }
    }

    fn from_value(value: &Value) -> std::result::Result<Self, LookRefusal> {
        let root = as_object(value, "look")?;
        reject_unknown(root, "look", &["v", "body", "slots", "tint", "fit"])?;
        let version = as_i64(required(root, "v", "look")?, "v")?;
        if version != 1 {
            return Err(LookRefusal::Version(version));
        }
        let body = parse_pin(required(root, "body", "look")?, "body")?;
        let slots = parse_slots(required(root, "slots", "look")?)?;
        let tint = parse_tint(required(root, "tint", "look")?)?;
        let fit = parse_fit(required(root, "fit", "look")?)?;
        Ok(Self {
            body,
            slots,
            tint,
            fit,
        })
    }
}

/// Why a look was refused. Every variant names the field, and the channel and entry where there is one.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum LookRefusal {
    /// The body was not JSON at all.
    NotJson,
    /// A field is not the type the record requires.
    WrongType {
        /// Dotted path to the field.
        field: String,
        /// What it should have been.
        expected: &'static str,
    },
    /// A field the record does not define.
    UnknownField(String),
    /// A defined field that is absent.
    MissingField(String),
    /// The record version is not the one this build writes.
    Version(i64),
    /// A pin's asset is not a UUID.
    BadUuid {
        /// Dotted path to the field.
        field: String,
    },
    /// A number is not an integer.
    BadInteger {
        /// Dotted path to the field.
        field: String,
    },
    /// A pin's version is zero.
    BadPin {
        /// Dotted path to the field.
        field: String,
    },
    /// A channel outside the eight wear channels.
    UnknownChannel(String),
    /// A channel has more layers than it accepts.
    ChannelFull {
        /// The channel.
        channel: String,
        /// How many layers it accepts.
        max: usize,
    },
    /// The same asset appears twice in one channel.
    DuplicatePiece {
        /// The channel.
        channel: String,
        /// The repeated entry.
        index: usize,
    },
    /// The channel has no entry at that index.
    NoSuchPiece {
        /// The channel.
        channel: String,
        /// The index that was asked for.
        index: usize,
    },
    /// A piece on both sides has no other side to mirror to.
    NotASide {
        /// Dotted path to the field.
        field: String,
    },
    /// The side is not `both`, `l` or `r`.
    BadSide {
        /// Dotted path to the field.
        field: String,
        /// The value that was refused.
        value: String,
    },
    /// A tint is not lower-case `#rrggbb`.
    BadColour {
        /// Dotted path to the field.
        field: String,
    },
    /// An adjustment axis is outside the platform bound.
    AdjustmentOutOfLimit {
        /// Dotted path to the axis.
        field: String,
        /// Inclusive minimum.
        min: i64,
        /// Inclusive maximum.
        max: i64,
    },
    /// A tint channel the record does not define.
    UnknownTintChannel(String),
    /// A fit channel the body model does not define.
    UnknownFitChannel(String),
    /// A fit value outside the per-mille range.
    FitOutOfRange {
        /// The fit channel.
        channel: String,
        /// The value that was refused.
        value: u32,
    },
    /// More pieces than one look may wear.
    TooManyPieces(usize),
    /// The canonical bytes exceed [`MAX_LOOK_BYTES`].
    TooLarge(usize),
    /// The stored text is valid but is not its own canonical spelling.
    NotCanonical,
}

impl fmt::Display for LookRefusal {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NotJson => formatter.write_str("a look is a JSON object"),
            Self::WrongType { field, expected } => {
                write!(formatter, "{field} must be {expected}")
            }
            Self::UnknownField(field) => write!(formatter, "{field} is not a field of a look"),
            Self::MissingField(field) => write!(formatter, "{field} is required"),
            Self::Version(version) => write!(formatter, "a look is version 1, not {version}"),
            Self::BadUuid { field } => write!(formatter, "{field} is not an asset id"),
            Self::BadInteger { field } => write!(formatter, "{field} must be a whole number"),
            Self::BadPin { field } => write!(formatter, "{field} must be at least 1"),
            Self::UnknownChannel(channel) => write!(
                formatter,
                "channel {channel:?} is not one of the eight wear channels"
            ),
            Self::ChannelFull { channel, max } => {
                write!(
                    formatter,
                    "channel {channel:?} accepts at most {max} pieces"
                )
            }
            Self::DuplicatePiece { channel, index } => write!(
                formatter,
                "slots.{channel}[{index}] wears an asset already in that channel"
            ),
            Self::BadSide { field, value } => {
                write!(
                    formatter,
                    "{field} is {value:?}; use \"l\", \"r\" or leave it out"
                )
            }
            Self::NoSuchPiece { channel, index } => {
                write!(formatter, "slots.{channel}[{index}] is not worn")
            }
            Self::NotASide { field } => write!(
                formatter,
                "{field} is on both sides; mirroring needs a piece that is on one"
            ),
            Self::BadColour { field } => {
                write!(formatter, "{field} is not a lower-case #rrggbb colour")
            }
            Self::AdjustmentOutOfLimit { field, min, max } => {
                write!(formatter, "{field} is outside {min}..={max}")
            }
            Self::UnknownTintChannel(channel) => {
                write!(
                    formatter,
                    "tint channel {channel:?} is not skin, hair or eyes"
                )
            }
            Self::UnknownFitChannel(channel) => {
                write!(
                    formatter,
                    "fit channel {channel:?} is not declared by the body model"
                )
            }
            Self::FitOutOfRange { channel, value } => write!(
                formatter,
                "fit {channel:?} must be {MIN_FIT_PERMILLE}..={MAX_FIT_PERMILLE}, not {value}"
            ),
            Self::TooManyPieces(count) => {
                write!(
                    formatter,
                    "a look wears at most {MAX_PIECES} pieces, not {count}"
                )
            }
            Self::TooLarge(size) => {
                write!(
                    formatter,
                    "a look is at most {MAX_LOOK_BYTES} bytes, not {size}"
                )
            }
            Self::NotCanonical => formatter.write_str("stored look bytes are not canonical"),
        }
    }
}

fn check_piece(piece: &Piece, channel: &str, index: usize) -> std::result::Result<(), LookRefusal> {
    if let Some(colour) = piece.tint.as_deref() {
        check_colour(colour, &format!("slots.{channel}[{index}].tint"))?;
    }
    let Some(adjust) = piece.adjust else {
        return Ok(());
    };
    for (axis, value) in adjust.t_mm.iter().enumerate() {
        if value.unsigned_abs() > u32::try_from(MAX_OFFSET_MM).unwrap_or(u32::MAX) {
            return Err(LookRefusal::AdjustmentOutOfLimit {
                field: format!("slots.{channel}[{index}].t_mm[{axis}]"),
                min: -i64::from(MAX_OFFSET_MM),
                max: i64::from(MAX_OFFSET_MM),
            });
        }
    }
    for (axis, value) in adjust.r_mdeg.iter().enumerate() {
        if value.unsigned_abs() > u32::try_from(MAX_ROTATION_MDEG).unwrap_or(u32::MAX) {
            return Err(LookRefusal::AdjustmentOutOfLimit {
                field: format!("slots.{channel}[{index}].r_mdeg[{axis}]"),
                min: -i64::from(MAX_ROTATION_MDEG),
                max: i64::from(MAX_ROTATION_MDEG),
            });
        }
    }
    if !(MIN_SCALE_PERMILLE..=MAX_SCALE_PERMILLE).contains(&adjust.s_permille) {
        return Err(LookRefusal::AdjustmentOutOfLimit {
            field: format!("slots.{channel}[{index}].s_permille"),
            min: i64::from(MIN_SCALE_PERMILLE),
            max: i64::from(MAX_SCALE_PERMILLE),
        });
    }
    Ok(())
}

fn check_colour(text: &str, field: &str) -> std::result::Result<(), LookRefusal> {
    let bytes = text.as_bytes();
    if bytes.len() == 7
        && bytes[0] == b'#'
        && bytes[1..].iter().all(u8::is_ascii_hexdigit)
        && !text.chars().any(char::is_uppercase)
    {
        Ok(())
    } else {
        Err(LookRefusal::BadColour {
            field: field.to_owned(),
        })
    }
}

fn write_piece(out: &mut String, piece: &Piece) {
    out.push('{');
    let mut written = 0_usize;
    if let Some(adjust) = piece.adjust {
        out.push_str("\"adjust\":{\"r_mdeg\":[");
        write_triplet(out, adjust.r_mdeg);
        out.push_str("],\"s_permille\":");
        out.push_str(&adjust.s_permille.to_string());
        out.push_str(",\"t_mm\":[");
        write_triplet(out, adjust.t_mm);
        out.push_str("]}");
        written += 1;
    }
    if written > 0 {
        out.push(',');
    }
    out.push_str("\"asset\":\"");
    out.push_str(&piece.pin.asset.to_string());
    out.push('"');
    if piece.side != Side::Both {
        out.push_str(",\"side\":\"");
        out.push_str(piece.side.as_str());
        out.push('"');
    }
    if let Some(colour) = piece.tint.as_deref() {
        out.push_str(",\"tint\":\"");
        out.push_str(colour);
        out.push('"');
    }
    out.push_str(",\"v\":");
    out.push_str(&piece.pin.version.to_string());
    out.push('}');
}

fn write_triplet(out: &mut String, values: [i32; 3]) {
    for (index, value) in values.iter().enumerate() {
        if index > 0 {
            out.push(',');
        }
        out.push_str(&value.to_string());
    }
}

fn as_object<'a>(
    value: &'a Value,
    field: &str,
) -> std::result::Result<&'a Map<String, Value>, LookRefusal> {
    value.as_object().ok_or_else(|| LookRefusal::WrongType {
        field: field.to_owned(),
        expected: "an object",
    })
}

fn required<'a>(
    map: &'a Map<String, Value>,
    key: &str,
    parent: &str,
) -> std::result::Result<&'a Value, LookRefusal> {
    map.get(key)
        .ok_or_else(|| LookRefusal::MissingField(join(parent, key)))
}

fn join(parent: &str, key: &str) -> String {
    if parent == "look" {
        key.to_owned()
    } else {
        format!("{parent}.{key}")
    }
}

fn reject_unknown(
    map: &Map<String, Value>,
    parent: &str,
    allowed: &[&str],
) -> std::result::Result<(), LookRefusal> {
    for key in map.keys() {
        if !allowed.contains(&key.as_str()) {
            return Err(LookRefusal::UnknownField(join(parent, key)));
        }
    }
    Ok(())
}

fn as_string<'a>(value: &'a Value, field: &str) -> std::result::Result<&'a str, LookRefusal> {
    value.as_str().ok_or_else(|| LookRefusal::WrongType {
        field: field.to_owned(),
        expected: "a string",
    })
}

fn as_i64(value: &Value, field: &str) -> std::result::Result<i64, LookRefusal> {
    value
        .as_i64()
        .or_else(|| value.as_u64().and_then(|number| i64::try_from(number).ok()))
        .ok_or_else(|| LookRefusal::BadInteger {
            field: field.to_owned(),
        })
}

fn as_u32(value: &Value, field: &str) -> std::result::Result<u32, LookRefusal> {
    let number = as_i64(value, field)?;
    u32::try_from(number).map_err(|_| LookRefusal::BadInteger {
        field: field.to_owned(),
    })
}

fn as_i32(value: &Value, field: &str) -> std::result::Result<i32, LookRefusal> {
    let number = as_i64(value, field)?;
    i32::try_from(number).map_err(|_| LookRefusal::BadInteger {
        field: field.to_owned(),
    })
}

fn as_triplet(value: &Value, field: &str) -> std::result::Result<[i32; 3], LookRefusal> {
    let array = value.as_array().ok_or_else(|| LookRefusal::WrongType {
        field: field.to_owned(),
        expected: "an array of three whole numbers",
    })?;
    if array.len() != 3 {
        return Err(LookRefusal::WrongType {
            field: field.to_owned(),
            expected: "an array of three whole numbers",
        });
    }
    Ok([
        as_i32(&array[0], &format!("{field}[0]"))?,
        as_i32(&array[1], &format!("{field}[1]"))?,
        as_i32(&array[2], &format!("{field}[2]"))?,
    ])
}

fn parse_pin(value: &Value, field: &str) -> std::result::Result<AssetPin, LookRefusal> {
    let map = as_object(value, field)?;
    reject_unknown(map, field, &["asset", "v"])?;
    pin_from(map, field)
}

fn pin_from(map: &Map<String, Value>, field: &str) -> std::result::Result<AssetPin, LookRefusal> {
    let asset = as_string(required(map, "asset", field)?, &join(field, "asset"))?;
    let asset = Uuid::parse_str(asset).map_err(|_| LookRefusal::BadUuid {
        field: join(field, "asset"),
    })?;
    let version = as_u32(required(map, "v", field)?, &join(field, "v"))?;
    if version == 0 {
        return Err(LookRefusal::BadPin {
            field: join(field, "v"),
        });
    }
    Ok(AssetPin { asset, version })
}

fn parse_piece(value: &Value, field: &str) -> std::result::Result<Piece, LookRefusal> {
    let map = as_object(value, field)?;
    reject_unknown(map, field, &["adjust", "asset", "side", "tint", "v"])?;
    let pin = pin_from(map, field)?;
    let side = match map.get("side") {
        None => Side::Both,
        Some(value) => {
            let text = as_string(value, &join(field, "side"))?;
            Side::parse(text).ok_or_else(|| LookRefusal::BadSide {
                field: join(field, "side"),
                value: text.to_owned(),
            })?
        }
    };
    let tint = match map.get("tint") {
        None => None,
        Some(value) => {
            let text = as_string(value, &join(field, "tint"))?;
            check_colour(text, &join(field, "tint"))?;
            Some(text.to_owned())
        }
    };
    let adjust = match map.get("adjust") {
        None => None,
        Some(value) => Some(parse_adjust(value, &join(field, "adjust"))?),
    };
    Ok(Piece {
        pin,
        side,
        tint,
        adjust,
    })
}

fn parse_adjust(value: &Value, field: &str) -> std::result::Result<Adjust, LookRefusal> {
    let map = as_object(value, field)?;
    reject_unknown(map, field, &["r_mdeg", "s_permille", "t_mm"])?;
    Ok(Adjust {
        r_mdeg: as_triplet(required(map, "r_mdeg", field)?, &join(field, "r_mdeg"))?,
        s_permille: as_u32(
            required(map, "s_permille", field)?,
            &join(field, "s_permille"),
        )?,
        t_mm: as_triplet(required(map, "t_mm", field)?, &join(field, "t_mm"))?,
    })
}

fn parse_slots(value: &Value) -> std::result::Result<BTreeMap<String, Vec<Piece>>, LookRefusal> {
    let map = as_object(value, "slots")?;
    let mut slots = BTreeMap::new();
    for (channel, value) in map {
        let array = value.as_array().ok_or_else(|| LookRefusal::WrongType {
            field: format!("slots.{channel}"),
            expected: "an array of pieces",
        })?;
        let mut pieces = Vec::with_capacity(array.len());
        for (index, value) in array.iter().enumerate() {
            pieces.push(parse_piece(value, &format!("slots.{channel}[{index}]"))?);
        }
        if !pieces.is_empty() {
            slots.insert(channel.clone(), pieces);
        }
    }
    Ok(slots)
}

fn parse_tint(value: &Value) -> std::result::Result<BTreeMap<String, String>, LookRefusal> {
    let map = as_object(value, "tint")?;
    let mut tint = BTreeMap::new();
    for (channel, value) in map {
        let colour = as_string(value, &format!("tint.{channel}"))?;
        check_colour(colour, &format!("tint.{channel}"))?;
        tint.insert(channel.clone(), colour.to_owned());
    }
    Ok(tint)
}

fn parse_fit(value: &Value) -> std::result::Result<BTreeMap<String, u32>, LookRefusal> {
    let map = as_object(value, "fit")?;
    let mut fit = BTreeMap::new();
    for (channel, value) in map {
        fit.insert(channel.clone(), as_u32(value, &format!("fit.{channel}"))?);
    }
    Ok(fit)
}

/// One account's active look, as stored.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct SavedAvatar {
    /// The record.
    pub look: Look,
    /// Its canonical hash, which is the pointer target.
    pub hash: String,
    /// The account's revision, which a save must state.
    pub revision: u32,
    /// When the pointer last moved.
    pub updated_at: i64,
}

/// Who may see a named outfit.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum PresetVisibility {
    /// Only the wearer.
    Private,
    /// Anyone with the link.
    Unlisted,
    /// Listed on the profile.
    Public,
}

impl PresetVisibility {
    /// The value stored in the `visibility` column.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Private => "private",
            Self::Unlisted => "unlisted",
            Self::Public => "public",
        }
    }

    /// Parse a stored value.
    #[must_use]
    pub fn parse(text: &str) -> Option<Self> {
        match text {
            "private" => Some(Self::Private),
            "unlisted" => Some(Self::Unlisted),
            "public" => Some(Self::Public),
            _ => None,
        }
    }
}

/// One named outfit. It is a pointer to a look, never a copy.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Preset {
    /// Stable identity, so a rename does not move the row.
    pub id: Uuid,
    /// The name inside the account's ten.
    pub name: String,
    /// The look it points at.
    pub hash: String,
    /// Who may see it.
    pub visibility: PresetVisibility,
    /// When it was created.
    pub created_at: i64,
}

/// What a save did.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum SaveOutcome {
    /// The pointer is at `revision`. `changed` is false when the bytes were already the active look.
    Saved {
        /// The account's revision after the call.
        revision: u32,
        /// The active look's hash.
        hash: String,
        /// Whether a revision was written.
        changed: bool,
    },
    /// The caller's `expected_revision` is not the stored one.
    Conflict {
        /// The revision the account is actually on.
        current: u32,
    },
}

/// What saving a preset did.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum PresetOutcome {
    /// The preset was created or replaced in place.
    Saved(Preset),
    /// The account already holds [`MAX_PRESETS`] presets under other names.
    LimitReached {
        /// The cap.
        max: usize,
    },
}

/// The look store.
#[async_trait]
pub trait AvatarStore: Send + Sync + fmt::Debug {
    /// The account's active look, when it has one.
    async fn load(&self, account: Uuid) -> Result<Option<SavedAvatar>>;

    /// Save a look. `expected` is the revision the caller last saw; `None` means "write unconditionally".
    async fn save(
        &self,
        account: Uuid,
        look: &Look,
        expected: Option<u32>,
        now: i64,
    ) -> Result<SaveOutcome>;

    /// The retained revisions, oldest first.
    async fn revisions(&self, account: Uuid) -> Result<Vec<(u32, String)>>;

    /// The look one retained revision carried. None when the revision is not this account's.
    async fn revision_look(&self, account: Uuid, revision: u32) -> Result<Option<Look>>;

    /// The account's presets, by name.
    async fn presets(&self, account: Uuid) -> Result<Vec<Preset>>;

    /// Create or replace a named preset.
    async fn save_preset(
        &self,
        account: Uuid,
        name: &str,
        look: &Look,
        visibility: PresetVisibility,
        now: i64,
    ) -> Result<PresetOutcome>;

    /// The look a preset points at, when the preset belongs to this account.
    ///
    /// A preset stores a hash, not a copy, so wearing one is a read of the shared look followed by a normal save. An
    /// id that belongs to somebody else answers `None` rather than reading their look.
    async fn preset_look(&self, account: Uuid, id: Uuid) -> Result<Option<Look>>;

    /// Delete one preset. False when it was not this account's.
    async fn delete_preset(&self, account: Uuid, id: Uuid, now: i64) -> Result<bool>;

    /// Drop the pointer, the history and the presets, then release the looks that lost their last reference. The
    /// database does this through `ON DELETE CASCADE`; the method is what the drill calls for an erased account.
    async fn forget(&self, account: Uuid, now: i64) -> Result<()>;

    /// Delete looks whose grace has passed and that nothing names. Returns how many disappeared.
    async fn sweep(&self, now: i64) -> Result<u64>;
}

#[derive(Clone, Debug)]
struct LookRow {
    bytes: String,
    reclaim_after: Option<i64>,
}

#[derive(Clone, Debug)]
struct Pointer {
    hash: String,
    revision: u32,
    updated_at: i64,
}

#[derive(Debug, Default)]
struct Inner {
    looks: HashMap<String, LookRow>,
    avatars: HashMap<Uuid, Pointer>,
    revisions: HashMap<Uuid, BTreeMap<u32, String>>,
    presets: HashMap<Uuid, Vec<Preset>>,
    pins: HashSet<String>,
}

impl Inner {
    fn references(&self, hash: &str) -> usize {
        let pointers = self
            .avatars
            .values()
            .filter(|pointer| pointer.hash == hash)
            .count();
        let history = self
            .revisions
            .values()
            .flat_map(BTreeMap::values)
            .filter(|worn| *worn == hash)
            .count();
        let presets = self
            .presets
            .values()
            .flatten()
            .filter(|preset| preset.hash == hash)
            .count();
        let pinned = usize::from(self.pins.contains(hash));
        pointers + history + presets + pinned
    }

    fn touch(&mut self, hash: &str, now: i64) {
        let referenced = self.references(hash) > 0;
        let Some(row) = self.looks.get_mut(hash) else {
            return;
        };
        if referenced {
            row.reclaim_after = None;
        } else if row.reclaim_after.is_none() {
            row.reclaim_after = Some(now.saturating_add(LOOK_GRACE_SECS));
        }
    }

    fn touch_all(&mut self, now: i64) {
        let hashes: Vec<String> = self.looks.keys().cloned().collect();
        for hash in hashes {
            self.touch(&hash, now);
        }
    }

    fn link(&mut self, hash: &str, bytes: &str) -> Result<()> {
        if let Some(row) = self.looks.get_mut(hash) {
            if row.bytes != bytes {
                return Err(Error::Parse(
                    "two looks share a hash but not their bytes".to_owned(),
                ));
            }
            row.reclaim_after = None;
            return Ok(());
        }
        self.looks.insert(
            hash.to_owned(),
            LookRow {
                bytes: bytes.to_owned(),
                reclaim_after: None,
            },
        );
        Ok(())
    }
}

fn lock<T>(lock: &Mutex<T>) -> Result<std::sync::MutexGuard<'_, T>> {
    lock.lock()
        .map_err(|_| Error::Crypto("avatar store lock poisoned".to_owned()))
}

/// In-memory look storage for tests, local development and the deletion drill. It implements the same
/// deduplication, revision trim and reclaim rules as [`PgAvatars`], so a drill here is a statement about both.
#[derive(Clone, Debug, Default)]
pub struct Avatars {
    inner: Arc<Mutex<Inner>>,
}

impl Avatars {
    /// An empty store.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Mark a look as pinned by a published experience, as `experience.look_hash` does in SQL.
    pub fn pin_look(&self, hash: &str) -> Result<()> {
        let mut inner = lock(&self.inner)?;
        inner.pins.insert(hash.to_owned());
        inner.touch(hash, 0);
        Ok(())
    }

    /// Remove a pin, as unpublishing or retargeting the experience does.
    pub fn unpin_look(&self, hash: &str) -> Result<()> {
        let mut inner = lock(&self.inner)?;
        inner.pins.remove(hash);
        inner.touch_all(0);
        Ok(())
    }

    /// How many distinct looks the store holds.
    #[must_use]
    pub fn look_count(&self) -> usize {
        self.inner
            .lock()
            .map(|inner| inner.looks.len())
            .unwrap_or(0)
    }

    /// The reclaim window start for one look, for the drill.
    #[must_use]
    pub fn look_reclaim_after(&self, hash: &str) -> Option<i64> {
        self.inner
            .lock()
            .ok()?
            .looks
            .get(hash)
            .and_then(|row| row.reclaim_after)
    }

    /// The canonical bytes of one stored look, for the drill.
    #[must_use]
    pub fn look_bytes(&self, hash: &str) -> Option<String> {
        self.inner
            .lock()
            .ok()?
            .looks
            .get(hash)
            .map(|row| row.bytes.clone())
    }
}

#[async_trait]
impl AvatarStore for Avatars {
    async fn load(&self, account: Uuid) -> Result<Option<SavedAvatar>> {
        let inner = lock(&self.inner)?;
        let Some(pointer) = inner.avatars.get(&account) else {
            return Ok(None);
        };
        let Some(row) = inner.looks.get(&pointer.hash) else {
            return Err(Error::Parse(
                "an avatar points at a look that is not stored".to_owned(),
            ));
        };
        let look = Look::from_canonical(&row.bytes)
            .map_err(|refusal| Error::Parse(refusal.to_string()))?;
        if look.hash() != pointer.hash {
            return Err(Error::Parse(
                "a stored look does not hash to its pointer".to_owned(),
            ));
        }
        Ok(Some(SavedAvatar {
            look,
            hash: pointer.hash.clone(),
            revision: pointer.revision,
            updated_at: pointer.updated_at,
        }))
    }

    async fn save(
        &self,
        account: Uuid,
        look: &Look,
        expected: Option<u32>,
        now: i64,
    ) -> Result<SaveOutcome> {
        look.validate()
            .map_err(|refusal| Error::Parse(refusal.to_string()))?;
        let canonical = look.to_canonical();
        let hash = look.hash();
        let mut inner = lock(&self.inner)?;
        let current = inner.avatars.get(&account).map(|pointer| pointer.revision);
        // `0` is what `GET /v1/character` answers for an account with no look, so a client that round-trips that answer
        // into a save must be allowed to. Comparing the two `Option`s would make a fresh account conflict with itself
        // permanently.
        if let Some(expected) = expected
            && current.unwrap_or(0) != expected
        {
            return Ok(SaveOutcome::Conflict {
                current: current.unwrap_or(0),
            });
        }
        if let Some(pointer) = inner.avatars.get(&account)
            && pointer.hash == hash
        {
            return Ok(SaveOutcome::Saved {
                revision: pointer.revision,
                hash,
                changed: false,
            });
        }
        let previous = inner
            .avatars
            .get(&account)
            .map(|pointer| pointer.hash.clone());
        let revision = current.unwrap_or(0).saturating_add(1);
        inner.link(&hash, &canonical)?;
        inner.avatars.insert(
            account,
            Pointer {
                hash: hash.clone(),
                revision,
                updated_at: now,
            },
        );
        let history = inner.revisions.entry(account).or_default();
        history.insert(revision, hash.clone());
        while history.len() > REVISIONS_KEPT {
            if let Some(oldest) = history.keys().next().copied() {
                history.remove(&oldest);
            }
        }
        if let Some(previous) = previous {
            inner.touch(&previous, now);
        }
        inner.touch(&hash, now);
        Ok(SaveOutcome::Saved {
            revision,
            hash,
            changed: true,
        })
    }

    async fn revisions(&self, account: Uuid) -> Result<Vec<(u32, String)>> {
        let inner = lock(&self.inner)?;
        Ok(inner
            .revisions
            .get(&account)
            .map(|history| {
                history
                    .iter()
                    .map(|(revision, hash)| (*revision, hash.clone()))
                    .collect()
            })
            .unwrap_or_default())
    }

    async fn revision_look(&self, account: Uuid, revision: u32) -> Result<Option<Look>> {
        let inner = lock(&self.inner)?;
        let Some(hash) = inner
            .revisions
            .get(&account)
            .and_then(|history| history.get(&revision))
        else {
            return Ok(None);
        };
        let Some(row) = inner.looks.get(hash) else {
            return Ok(None);
        };
        Look::from_canonical(&row.bytes)
            .map(Some)
            .map_err(|refusal| Error::Parse(refusal.to_string()))
    }

    async fn presets(&self, account: Uuid) -> Result<Vec<Preset>> {
        let inner = lock(&self.inner)?;
        let mut presets = inner.presets.get(&account).cloned().unwrap_or_default();
        presets.sort_by(|left, right| left.name.cmp(&right.name));
        Ok(presets)
    }

    async fn preset_look(&self, account: Uuid, id: Uuid) -> Result<Option<Look>> {
        let inner = lock(&self.inner)?;
        let Some(preset) = inner
            .presets
            .get(&account)
            .and_then(|list| list.iter().find(|preset| preset.id == id))
        else {
            return Ok(None);
        };
        let Some(row) = inner.looks.get(&preset.hash) else {
            return Ok(None);
        };
        Look::from_canonical(&row.bytes)
            .map(Some)
            .map_err(|refusal| Error::Parse(refusal.to_string()))
    }

    async fn save_preset(
        &self,
        account: Uuid,
        name: &str,
        look: &Look,
        visibility: PresetVisibility,
        now: i64,
    ) -> Result<PresetOutcome> {
        look.validate()
            .map_err(|refusal| Error::Parse(refusal.to_string()))?;
        let name = checked_preset_name(name)?;
        let canonical = look.to_canonical();
        let hash = look.hash();
        let mut inner = lock(&self.inner)?;
        inner.link(&hash, &canonical)?;
        let replacement = inner.presets.get_mut(&account).and_then(|presets| {
            presets
                .iter_mut()
                .find(|preset| preset.name == name)
                .map(|existing| {
                    let previous = existing.hash.clone();
                    existing.hash.clone_from(&hash);
                    existing.visibility = visibility;
                    (previous, existing.clone())
                })
        });
        if let Some((previous, stored)) = replacement {
            inner.touch(&previous, now);
            inner.touch(&hash, now);
            return Ok(PresetOutcome::Saved(stored));
        }
        let presets = inner.presets.entry(account).or_default();
        if presets.len() >= MAX_PRESETS {
            return Ok(PresetOutcome::LimitReached { max: MAX_PRESETS });
        }
        let preset = Preset {
            id: Uuid::new_v4(),
            name: name.to_owned(),
            hash: hash.clone(),
            visibility,
            created_at: now,
        };
        presets.push(preset.clone());
        inner.touch(&hash, now);
        Ok(PresetOutcome::Saved(preset))
    }

    async fn delete_preset(&self, account: Uuid, id: Uuid, now: i64) -> Result<bool> {
        let mut inner = lock(&self.inner)?;
        let Some(presets) = inner.presets.get_mut(&account) else {
            return Ok(false);
        };
        let Some(index) = presets.iter().position(|preset| preset.id == id) else {
            return Ok(false);
        };
        let removed = presets.remove(index);
        inner.touch(&removed.hash, now);
        Ok(true)
    }

    async fn forget(&self, account: Uuid, now: i64) -> Result<()> {
        let mut inner = lock(&self.inner)?;
        inner.avatars.remove(&account);
        inner.revisions.remove(&account);
        inner.presets.remove(&account);
        inner.touch_all(now);
        Ok(())
    }

    async fn sweep(&self, now: i64) -> Result<u64> {
        let mut inner = lock(&self.inner)?;
        let hashes: Vec<String> = inner.looks.keys().cloned().collect();
        let mut removed = 0_u64;
        for hash in hashes {
            let expired = inner
                .looks
                .get(&hash)
                .and_then(|row| row.reclaim_after)
                .is_some_and(|after| after <= now);
            if expired && inner.references(&hash) == 0 {
                inner.looks.remove(&hash);
                removed = removed.saturating_add(1);
            }
        }
        Ok(removed)
    }
}

fn checked_preset_name(name: &str) -> Result<&str> {
    let trimmed = name.trim();
    if trimmed.is_empty() || trimmed.chars().count() > 32 || trimmed.chars().any(char::is_control) {
        return Err(Error::Parse(
            "a preset name is 1 to 32 printable characters".to_owned(),
        ));
    }
    Ok(trimmed)
}

/// The same store against `PostgreSQL`.
#[derive(Clone, Debug)]
pub struct PgAvatars {
    pool: PgPool,
}

impl PgAvatars {
    /// Bind the store.
    #[must_use]
    pub fn new(pool: PgPool) -> Self {
        Self { pool }
    }

    /// Pin a look to a published experience (`Character.look = "fixed"`), or clear the pin when `hash` is `None`.
    /// The experience's row is the fourth reference source the reclaim rule counts.
    ///
    /// # Errors
    ///
    /// Returns the database error, or `Ok(false)` when the experience does not exist.
    pub async fn set_experience_look(
        &self,
        experience: Uuid,
        hash: Option<&str>,
        now: i64,
    ) -> Result<bool> {
        let mut transaction = self.pool.begin().await?;
        let previous: Option<Option<String>> =
            sqlx::query_scalar("SELECT look_hash FROM experience WHERE id = $1 FOR UPDATE")
                .bind(experience)
                .fetch_optional(&mut *transaction)
                .await?;
        let Some(previous) = previous else {
            transaction.rollback().await?;
            return Ok(false);
        };
        sqlx::query("UPDATE experience SET look_hash = $2 WHERE id = $1")
            .bind(experience)
            .bind(hash)
            .execute(&mut *transaction)
            .await?;
        if let Some(previous) = previous {
            sqlx::query("SELECT avatar_look_touch($1, $2)")
                .bind(&previous)
                .bind(now)
                .execute(&mut *transaction)
                .await?;
        }
        if let Some(hash) = hash {
            sqlx::query("SELECT avatar_look_touch($1, $2)")
                .bind(hash)
                .bind(now)
                .execute(&mut *transaction)
                .await?;
        }
        transaction.commit().await?;
        Ok(true)
    }
}

#[async_trait]
impl AvatarStore for PgAvatars {
    async fn load(&self, account: Uuid) -> Result<Option<SavedAvatar>> {
        let row = sqlx::query(
            "SELECT a.look_hash, a.revision, a.updated_at, l.bytes \
               FROM avatar a JOIN avatar_look l ON l.hash = a.look_hash \
              WHERE a.account_id = $1",
        )
        .bind(account)
        .fetch_optional(&self.pool)
        .await?;
        let Some(row) = row else {
            return Ok(None);
        };
        let hash: String = row.try_get("look_hash")?;
        let bytes: String = row.try_get("bytes")?;
        let revision: i32 = row.try_get("revision")?;
        let look =
            Look::from_canonical(&bytes).map_err(|refusal| Error::Parse(refusal.to_string()))?;
        if look.hash() != hash {
            return Err(Error::Parse(
                "a stored look does not hash to its pointer".to_owned(),
            ));
        }
        Ok(Some(SavedAvatar {
            look,
            hash,
            revision: u32::try_from(revision).unwrap_or(0),
            updated_at: row.try_get("updated_at")?,
        }))
    }

    async fn save(
        &self,
        account: Uuid,
        look: &Look,
        expected: Option<u32>,
        now: i64,
    ) -> Result<SaveOutcome> {
        look.validate()
            .map_err(|refusal| Error::Parse(refusal.to_string()))?;
        let canonical = look.to_canonical();
        let hash = look.hash();
        let mut transaction = self.pool.begin().await?;
        // **The account row is the lock, not the avatar row.** A first save has no avatar row to take, so two concurrent
        // first saves both read "no look", both write revision 1, and the second overwrites the first while both are told
        // they saved. The account exists before the look does, so it is the row that can always be locked first; a second
        // save then waits and sees the revision the first one wrote, which is a conflict rather than a lost look.
        sqlx::query("SELECT 1 FROM account WHERE id = $1 FOR UPDATE")
            .bind(account)
            .execute(&mut *transaction)
            .await?;
        let existing =
            sqlx::query("SELECT revision, look_hash FROM avatar WHERE account_id = $1 FOR UPDATE")
                .bind(account)
                .fetch_optional(&mut *transaction)
                .await?;
        let current = existing
            .as_ref()
            .map(|row| row.try_get::<i32, _>("revision"))
            .transpose()?
            .and_then(|revision| u32::try_from(revision).ok());
        // `0` is what `GET /v1/character` answers for an account with no look, so a client that round-trips that answer
        // into a save must be allowed to. Comparing the two `Option`s would make a fresh account conflict with itself
        // permanently.
        if let Some(expected) = expected
            && current.unwrap_or(0) != expected
        {
            transaction.rollback().await?;
            return Ok(SaveOutcome::Conflict {
                current: current.unwrap_or(0),
            });
        }
        if let Some(row) = existing.as_ref() {
            let stored: String = row.try_get("look_hash")?;
            if stored == hash {
                transaction.rollback().await?;
                return Ok(SaveOutcome::Saved {
                    revision: current.unwrap_or(0),
                    hash,
                    changed: false,
                });
            }
        }
        let revision = current.unwrap_or(0).saturating_add(1);
        sqlx::query(
            "INSERT INTO avatar_look (hash, bytes, created_at) VALUES ($1, $2, $3) \
             ON CONFLICT (hash) DO UPDATE SET reclaim_after = NULL",
        )
        .bind(&hash)
        .bind(&canonical)
        .bind(now)
        .execute(&mut *transaction)
        .await?;
        sqlx::query(
            "INSERT INTO avatar (account_id, look_hash, revision, updated_at) \
             VALUES ($1, $2, $3, $4) \
             ON CONFLICT (account_id) DO UPDATE \
                SET look_hash = EXCLUDED.look_hash, \
                    revision = EXCLUDED.revision, \
                    updated_at = EXCLUDED.updated_at",
        )
        .bind(account)
        .bind(&hash)
        .bind(i32::try_from(revision).unwrap_or(i32::MAX))
        .bind(now)
        .execute(&mut *transaction)
        .await?;
        sqlx::query(
            "INSERT INTO avatar_revision (account_id, revision, look_hash, created_at) \
             VALUES ($1, $2, $3, $4)",
        )
        .bind(account)
        .bind(i32::try_from(revision).unwrap_or(i32::MAX))
        .bind(&hash)
        .bind(now)
        .execute(&mut *transaction)
        .await?;
        let kept = u32::try_from(REVISIONS_KEPT).unwrap_or(u32::MAX);
        let keep_from = i32::try_from(revision.saturating_sub(kept)).unwrap_or(0);
        sqlx::query("DELETE FROM avatar_revision WHERE account_id = $1 AND revision <= $2")
            .bind(account)
            .bind(keep_from)
            .execute(&mut *transaction)
            .await?;
        transaction.commit().await?;
        Ok(SaveOutcome::Saved {
            revision,
            hash,
            changed: true,
        })
    }

    async fn revisions(&self, account: Uuid) -> Result<Vec<(u32, String)>> {
        let rows = sqlx::query(
            "SELECT revision, look_hash FROM avatar_revision \
              WHERE account_id = $1 ORDER BY revision",
        )
        .bind(account)
        .fetch_all(&self.pool)
        .await?;
        let mut revisions = Vec::with_capacity(rows.len());
        for row in &rows {
            let revision: i32 = row.try_get("revision")?;
            revisions.push((
                u32::try_from(revision).unwrap_or(0),
                row.try_get("look_hash")?,
            ));
        }
        Ok(revisions)
    }

    async fn revision_look(&self, account: Uuid, revision: u32) -> Result<Option<Look>> {
        let bytes: Option<String> = sqlx::query_scalar(
            "SELECT l.bytes FROM avatar_revision r JOIN avatar_look l ON l.hash = r.look_hash \
              WHERE r.account_id = $1 AND r.revision = $2",
        )
        .bind(account)
        .bind(i32::try_from(revision).unwrap_or(i32::MAX))
        .fetch_optional(&self.pool)
        .await?;
        match bytes {
            Some(text) => Look::from_canonical(&text)
                .map(Some)
                .map_err(|refusal| Error::Parse(refusal.to_string())),
            None => Ok(None),
        }
    }

    async fn presets(&self, account: Uuid) -> Result<Vec<Preset>> {
        let rows = sqlx::query(
            "SELECT id, name, look_hash, visibility, created_at FROM avatar_preset \
              WHERE account_id = $1 ORDER BY name",
        )
        .bind(account)
        .fetch_all(&self.pool)
        .await?;
        // `preset_look` joins the same rows to `avatar_look`, so a preset never copies bytes.
        let mut presets = Vec::with_capacity(rows.len());
        for row in &rows {
            let visibility: String = row.try_get("visibility")?;
            presets.push(Preset {
                id: row.try_get("id")?,
                name: row.try_get("name")?,
                hash: row.try_get("look_hash")?,
                visibility: PresetVisibility::parse(&visibility)
                    .unwrap_or(PresetVisibility::Private),
                created_at: row.try_get("created_at")?,
            });
        }
        Ok(presets)
    }

    async fn preset_look(&self, account: Uuid, id: Uuid) -> Result<Option<Look>> {
        let bytes: Option<String> = sqlx::query_scalar(
            "SELECT l.bytes FROM avatar_preset p JOIN avatar_look l ON l.hash = p.look_hash \
              WHERE p.account_id = $1 AND p.id = $2",
        )
        .bind(account)
        .bind(id)
        .fetch_optional(&self.pool)
        .await?;
        match bytes {
            Some(text) => Look::from_canonical(&text)
                .map(Some)
                .map_err(|refusal| Error::Parse(refusal.to_string())),
            None => Ok(None),
        }
    }

    async fn save_preset(
        &self,
        account: Uuid,
        name: &str,
        look: &Look,
        visibility: PresetVisibility,
        now: i64,
    ) -> Result<PresetOutcome> {
        look.validate()
            .map_err(|refusal| Error::Parse(refusal.to_string()))?;
        let name = checked_preset_name(name)?;
        let canonical = look.to_canonical();
        let hash = look.hash();
        let mut transaction = self.pool.begin().await?;
        let existing: Option<Uuid> =
            sqlx::query_scalar("SELECT id FROM avatar_preset WHERE account_id = $1 AND name = $2")
                .bind(account)
                .bind(name)
                .fetch_optional(&mut *transaction)
                .await?;
        if existing.is_none() {
            let count: i64 =
                sqlx::query_scalar("SELECT count(*) FROM avatar_preset WHERE account_id = $1")
                    .bind(account)
                    .fetch_one(&mut *transaction)
                    .await?;
            if usize::try_from(count).unwrap_or(usize::MAX) >= MAX_PRESETS {
                transaction.rollback().await?;
                return Ok(PresetOutcome::LimitReached { max: MAX_PRESETS });
            }
        }
        sqlx::query(
            "INSERT INTO avatar_look (hash, bytes, created_at) VALUES ($1, $2, $3) \
             ON CONFLICT (hash) DO UPDATE SET reclaim_after = NULL",
        )
        .bind(&hash)
        .bind(&canonical)
        .bind(now)
        .execute(&mut *transaction)
        .await?;
        let row = sqlx::query(
            "INSERT INTO avatar_preset (id, account_id, name, look_hash, visibility, created_at) \
             VALUES ($1, $2, $3, $4, $5, $6) \
             ON CONFLICT (account_id, name) DO UPDATE \
                SET look_hash = EXCLUDED.look_hash, \
                    visibility = EXCLUDED.visibility \
             RETURNING id, name, look_hash, visibility, created_at",
        )
        .bind(existing.unwrap_or_else(Uuid::new_v4))
        .bind(account)
        .bind(name)
        .bind(&hash)
        .bind(visibility.as_str())
        .bind(now)
        .fetch_one(&mut *transaction)
        .await?;
        transaction.commit().await?;
        let stored_visibility: String = row.try_get("visibility")?;
        Ok(PresetOutcome::Saved(Preset {
            id: row.try_get("id")?,
            name: row.try_get("name")?,
            hash: row.try_get("look_hash")?,
            visibility: PresetVisibility::parse(&stored_visibility)
                .unwrap_or(PresetVisibility::Private),
            created_at: row.try_get("created_at")?,
        }))
    }

    async fn delete_preset(&self, account: Uuid, id: Uuid, now: i64) -> Result<bool> {
        let removed = sqlx::query(
            "DELETE FROM avatar_preset WHERE account_id = $1 AND id = $2 RETURNING look_hash",
        )
        .bind(account)
        .bind(id)
        .fetch_optional(&self.pool)
        .await?;
        let Some(row) = removed else {
            return Ok(false);
        };
        let hash: String = row.try_get("look_hash")?;
        sqlx::query("SELECT avatar_look_touch($1, $2)")
            .bind(&hash)
            .bind(now)
            .execute(&self.pool)
            .await?;
        Ok(true)
    }

    async fn forget(&self, account: Uuid, _now: i64) -> Result<()> {
        let mut transaction = self.pool.begin().await?;
        sqlx::query("DELETE FROM avatar_preset WHERE account_id = $1")
            .bind(account)
            .execute(&mut *transaction)
            .await?;
        sqlx::query("DELETE FROM avatar_revision WHERE account_id = $1")
            .bind(account)
            .execute(&mut *transaction)
            .await?;
        sqlx::query("DELETE FROM avatar WHERE account_id = $1")
            .bind(account)
            .execute(&mut *transaction)
            .await?;
        transaction.commit().await?;
        Ok(())
    }

    async fn sweep(&self, now: i64) -> Result<u64> {
        let removed: i64 = sqlx::query_scalar("SELECT avatar_look_sweep($1)")
            .bind(now)
            .fetch_one(&self.pool)
            .await?;
        Ok(u64::try_from(removed).unwrap_or(0))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample() -> Look {
        let mut look = Look::new(AssetPin {
            asset: Uuid::from_u128(1),
            version: 4,
        });
        look.wear("hair", Piece::new(Uuid::from_u128(2), 2))
            .unwrap();
        let mut hat = Piece::new(Uuid::from_u128(5), 1);
        hat.side = Side::Left;
        hat.adjust = Some(Adjust {
            t_mm: [0, 20, 0],
            r_mdeg: [0, 0, 0],
            s_permille: 1_000,
        });
        look.wear("hat", hat).unwrap();
        let mut first = Piece::new(Uuid::from_u128(3), 3);
        first.tint = Some("#a03030".to_owned());
        let mut second = Piece::new(Uuid::from_u128(4), 1);
        second.tint = Some("#202020".to_owned());
        look.wear("shirt", first).unwrap();
        look.wear("shirt", second).unwrap();
        look.tint.insert("skin".to_owned(), "#e0b090".to_owned());
        look.fit.insert("height".to_owned(), 1_000);
        look
    }

    #[test]
    fn a_mirrored_piece_flips_side_and_negates_only_across_the_body() {
        let mut look = sample();
        look.slots.get_mut("hat").unwrap()[0].adjust = Some(Adjust {
            t_mm: [12, 20, -3],
            r_mdeg: [4, 7, 9],
            s_permille: 1_050,
        });
        look.mirror("hat", 0).unwrap();
        let mirrored = &look.slots["hat"][0];
        assert_eq!(mirrored.side, Side::Right);
        let adjust = mirrored.adjust.expect("the adjustment stays");
        assert_eq!(
            adjust.t_mm,
            [-12, 20, -3],
            "the offset across the body flips and the others do not"
        );
        assert_eq!(adjust.r_mdeg, [4, -7, -9]);
        assert_eq!(adjust.s_permille, 1_050, "scale is not a mirror");
        look.validate().unwrap();
    }

    #[test]
    fn mirroring_twice_restores_the_record_and_its_hash() {
        let mut look = sample();
        look.slots.get_mut("hat").unwrap()[0].adjust = Some(Adjust {
            t_mm: [12, 20, -3],
            r_mdeg: [4, 7, 9],
            s_permille: 1_050,
        });
        let before = look.hash();
        look.mirror("hat", 0).unwrap();
        look.mirror("hat", 0).unwrap();
        assert_eq!(look.hash(), before);
    }

    #[test]
    fn a_refused_mirror_leaves_the_record_alone() {
        let mut look = sample();
        let before = look.hash();
        assert!(matches!(
            look.mirror("hair", 0),
            Err(LookRefusal::NotASide { .. })
        ));
        assert_eq!(look.hash(), before);
        assert!(matches!(
            look.mirror("hat", 4),
            Err(LookRefusal::NoSuchPiece { index: 4, .. })
        ));
        assert!(matches!(
            look.mirror("tail", 0),
            Err(LookRefusal::UnknownChannel(_))
        ));
    }

    #[test]
    fn f26_the_canonical_codec_is_sorted_and_whitespace_free() {
        let canonical = sample().to_canonical();
        assert_eq!(
            canonical,
            concat!(
                r##"{"body":{"asset":"00000000-0000-0000-0000-000000000001","v":4},"##,
                r##""fit":{"height":1000},"##,
                r##""slots":{"##,
                r##""hair":[{"asset":"00000000-0000-0000-0000-000000000002","v":2}],"##,
                r##""hat":[{"adjust":{"r_mdeg":[0,0,0],"s_permille":1000,"t_mm":[0,20,0]},"##,
                r##""asset":"00000000-0000-0000-0000-000000000005","side":"l","v":1}],"##,
                r##""shirt":[{"asset":"00000000-0000-0000-0000-000000000003","tint":"#a03030","v":3},"##,
                r##"{"asset":"00000000-0000-0000-0000-000000000004","tint":"#202020","v":1}]},"##,
                r##""tint":{"skin":"#e0b090"},"v":1}"##,
            )
        );
        assert!(!canonical.contains(' '));
        assert!(!canonical.contains('\n'));
        assert_eq!(sample().hash().len(), 64);
    }

    #[test]
    fn f26_key_order_in_the_input_cannot_change_the_hash() {
        let reordered = concat!(
            r##"{"v":1,"tint":{"skin":"#e0b090"},"fit":{"height":1000},"slots":{"##,
            r##""shirt":[{"v":3,"tint":"#a03030","asset":"00000000-0000-0000-0000-000000000003"},"##,
            r##"{"v":1,"tint":"#202020","asset":"00000000-0000-0000-0000-000000000004"}],"##,
            r##""hat":[{"v":1,"side":"l","asset":"00000000-0000-0000-0000-000000000005","##,
            r##""adjust":{"s_permille":1000,"t_mm":[0,20,0],"r_mdeg":[0,0,0]}}],"##,
            r##""hair":[{"v":2,"asset":"00000000-0000-0000-0000-000000000002"}]},"##,
            r##""body":{"v":4,"asset":"00000000-0000-0000-0000-000000000001"}}"##,
        );
        let parsed = Look::from_json(reordered).expect("reordered record parses");
        assert_eq!(parsed, sample());
        assert_eq!(parsed.hash(), sample().hash());
        assert_eq!(parsed.to_canonical(), sample().to_canonical());
    }

    #[test]
    fn f26_the_canonical_codec_round_trips_ten_thousand_looks() {
        for index in 0..10_000_usize {
            let look = generated(index);
            let canonical = look.to_canonical();
            assert!(
                canonical.len() <= MAX_LOOK_BYTES,
                "generated look {index} is {} bytes",
                canonical.len()
            );
            let parsed = Look::from_json(&canonical).expect("canonical bytes parse");
            assert_eq!(parsed, look, "look {index} did not round-trip");
            assert_eq!(
                parsed.to_canonical(),
                canonical,
                "look {index} was not byte-stable"
            );
            assert_eq!(parsed.hash(), look.hash(), "look {index} hash moved");
            assert_eq!(look.hash().len(), 64);
            let again = Look::from_canonical(&canonical).expect("stored bytes are canonical");
            assert_eq!(again, look);
        }
    }

    #[test]
    fn f26_an_unknown_channel_and_an_out_of_limit_adjustment_are_refused_by_name() {
        let mut look = Look::new(AssetPin {
            asset: Uuid::from_u128(1),
            version: 1,
        });
        let mut piece = Piece::new(Uuid::from_u128(9), 1);
        piece.adjust = Some(Adjust {
            t_mm: [0, 251, 0],
            r_mdeg: [0, 0, 0],
            s_permille: 1_000,
        });
        let refusal = look.wear("hat", piece).unwrap_err();
        assert_eq!(
            refusal,
            LookRefusal::AdjustmentOutOfLimit {
                field: "slots.hat[0].t_mm[1]".to_owned(),
                min: -250,
                max: 250,
            }
        );
        assert!(refusal.to_string().contains("slots.hat[0].t_mm[1]"));

        look.slots
            .insert("cape".to_owned(), vec![Piece::new(Uuid::from_u128(10), 1)]);
        let refusal = look.validate().unwrap_err();
        assert_eq!(refusal, LookRefusal::UnknownChannel("cape".to_owned()));
        assert!(refusal.to_string().contains("cape"));

        let mut too_many = Look::new(AssetPin {
            asset: Uuid::from_u128(1),
            version: 1,
        });
        for asset in 0..2 {
            too_many
                .slots
                .entry("hat".to_owned())
                .or_default()
                .push(Piece::new(Uuid::from_u128(100 + asset), 1));
        }
        assert!(matches!(
            too_many.validate(),
            Err(LookRefusal::ChannelFull { .. })
        ));

        let mut duplicate = Look::new(AssetPin {
            asset: Uuid::from_u128(1),
            version: 1,
        });
        duplicate.slots.insert(
            "shirt".to_owned(),
            vec![
                Piece::new(Uuid::from_u128(7), 1),
                Piece::new(Uuid::from_u128(7), 2),
            ],
        );
        assert!(matches!(
            duplicate.validate(),
            Err(LookRefusal::DuplicatePiece { .. })
        ));
    }

    #[test]
    fn f26_a_float_an_unknown_field_and_an_oversized_record_are_refused() {
        assert_eq!(
            Look::from_json(
                r#"{"v":1,"body":{"asset":"00000000-0000-0000-0000-000000000001","v":1.0},"slots":{},"tint":{},"fit":{}}"#
            )
            .unwrap_err(),
            LookRefusal::BadInteger {
                field: "body.v".to_owned()
            }
        );
        assert_eq!(
            Look::from_json(
                r#"{"v":1,"body":{"asset":"00000000-0000-0000-0000-000000000001","v":1},"slots":{},"tint":{},"fit":{},"hat":{}}"#
            )
            .unwrap_err(),
            LookRefusal::UnknownField("hat".to_owned())
        );
        let mut huge = Look::new(AssetPin {
            asset: Uuid::from_u128(1),
            version: 1,
        });
        for asset in 0..13_u128 {
            let channel = CHANNELS[usize::try_from(asset).unwrap_or(0) % 8].0;
            let mut piece = Piece::new(Uuid::from_u128(asset + 1), 1);
            piece.adjust = Some(Adjust {
                t_mm: [-250, 250, -250],
                r_mdeg: [180_000, -180_000, 0],
                s_permille: 2_000,
            });
            piece.tint = Some("#abcdef".to_owned());
            if huge.wear(channel, piece).is_err() {
                break;
            }
        }
        huge.tint.insert("skin".to_owned(), "#e0b090".to_owned());
        huge.fit.insert("height".to_owned(), 1_100);
        let size = huge.to_canonical().len();
        assert!(size <= MAX_LOOK_BYTES, "the honest worst case fits: {size}");
    }

    #[tokio::test]
    async fn f26_two_accounts_wearing_one_look_store_one_row() {
        let store = Avatars::new();
        let first = Uuid::from_u128(10);
        let second = Uuid::from_u128(11);
        let look = sample();
        let saved = store.save(first, &look, None, 1_000).await.unwrap();
        assert_eq!(
            saved,
            SaveOutcome::Saved {
                revision: 1,
                hash: look.hash(),
                changed: true
            }
        );
        let saved = store.save(second, &look, None, 1_100).await.unwrap();
        assert!(matches!(saved, SaveOutcome::Saved { revision: 1, .. }));
        assert_eq!(
            store.look_count(),
            1,
            "the same bytes are one look row, not one per account"
        );
        assert_eq!(
            store.look_bytes(&look.hash()).as_deref(),
            Some(look.to_canonical().as_str())
        );
        let loaded = store.load(first).await.unwrap().expect("first has a look");
        assert_eq!(loaded.look, look);
        assert_eq!(loaded.hash, look.hash());
    }

    #[tokio::test]
    async fn f26_an_unchanged_save_writes_no_revision_and_a_stale_edit_conflicts() {
        let store = Avatars::new();
        let account = Uuid::from_u128(12);
        let look = sample();
        store.save(account, &look, None, 1_000).await.unwrap();
        let unchanged = store.save(account, &look, Some(1), 2_000).await.unwrap();
        assert_eq!(
            unchanged,
            SaveOutcome::Saved {
                revision: 1,
                hash: look.hash(),
                changed: false
            }
        );
        assert_eq!(store.revisions(account).await.unwrap().len(), 1);
        assert_eq!(store.look_count(), 1);

        let mut changed = look.clone();
        changed.fit.insert("height".to_owned(), 1_050);
        let saved = store.save(account, &changed, Some(1), 3_000).await.unwrap();
        assert!(matches!(
            saved,
            SaveOutcome::Saved {
                revision: 2,
                changed: true,
                ..
            }
        ));
        assert_eq!(
            store.save(account, &look, Some(1), 4_000).await.unwrap(),
            SaveOutcome::Conflict { current: 2 }
        );
        assert!(matches!(
            store.save(account, &look, Some(0), 5_000).await.unwrap(),
            SaveOutcome::Conflict { current: 2 }
        ));
    }

    #[tokio::test]
    async fn f26_old_revisions_are_trimmed_to_five_pointers() {
        let store = Avatars::new();
        let account = Uuid::from_u128(13);
        for step in 0..8_u32 {
            let mut look = sample();
            look.fit.insert("height".to_owned(), 900 + step * 10);
            store
                .save(account, &look, None, i64::from(step))
                .await
                .unwrap();
        }
        let revisions = store.revisions(account).await.unwrap();
        assert_eq!(revisions.len(), REVISIONS_KEPT);
        assert_eq!(
            revisions
                .iter()
                .map(|(revision, _)| *revision)
                .collect::<Vec<_>>(),
            vec![4, 5, 6, 7, 8]
        );
        assert_eq!(
            store.look_count(),
            8,
            "a trim removes pointers, not bytes others may wear"
        );
    }

    #[tokio::test]
    async fn f26_presets_are_pointers_capped_at_ten() {
        let store = Avatars::new();
        let account = Uuid::from_u128(14);
        let look = sample();
        let mut ids = Vec::new();
        for index in 0..MAX_PRESETS {
            let outcome = store
                .save_preset(
                    account,
                    &format!("outfit {index}"),
                    &look,
                    PresetVisibility::Private,
                    1_000,
                )
                .await
                .unwrap();
            let PresetOutcome::Saved(preset) = outcome else {
                panic!("preset {index} was refused");
            };
            ids.push(preset.id);
        }
        assert_eq!(
            store
                .save_preset(
                    account,
                    "one too many",
                    &look,
                    PresetVisibility::Private,
                    1_000
                )
                .await
                .unwrap(),
            PresetOutcome::LimitReached { max: MAX_PRESETS }
        );
        let replaced = store
            .save_preset(account, "outfit 0", &look, PresetVisibility::Public, 1_100)
            .await
            .unwrap();
        let PresetOutcome::Saved(preset) = replaced else {
            panic!("a same-name save must replace in place");
        };
        assert_eq!(preset.id, ids[0]);
        assert_eq!(preset.visibility, PresetVisibility::Public);
        assert_eq!(store.presets(account).await.unwrap().len(), MAX_PRESETS);
        assert_eq!(store.look_count(), 1);

        assert!(store.delete_preset(account, ids[0], 1_200).await.unwrap());
        assert!(!store.delete_preset(account, ids[0], 1_300).await.unwrap());
        assert_eq!(store.presets(account).await.unwrap().len(), MAX_PRESETS - 1);
    }

    #[tokio::test]
    async fn f26_deleting_an_account_leaves_no_orphan_look_but_a_pinned_look_survives() {
        let store = Avatars::new();
        let author = Uuid::from_u128(20);
        let other = Uuid::from_u128(21);
        let shared = sample();
        store.save(author, &shared, None, 1_000).await.unwrap();
        store.save(other, &shared, None, 1_000).await.unwrap();
        store
            .save_preset(author, "mine", &shared, PresetVisibility::Public, 1_000)
            .await
            .unwrap();
        assert_eq!(store.look_count(), 1);

        store.forget(author, 2_000).await.unwrap();
        assert!(
            store.load(author).await.unwrap().is_none(),
            "the pointer cascades"
        );
        assert!(store.presets(author).await.unwrap().is_empty());
        assert!(
            store.revisions(author).await.unwrap().is_empty(),
            "the retained pointers cascade with the account"
        );
        assert_eq!(
            store.look_count(),
            1,
            "another account still wears the same bytes"
        );

        store.forget(other, 3_000).await.unwrap();
        assert_eq!(
            store.look_reclaim_after(&shared.hash()),
            Some(3_000 + LOOK_GRACE_SECS),
            "the last reference starts the seven day window"
        );
        assert_eq!(store.sweep(3_000 + LOOK_GRACE_SECS - 1).await.unwrap(), 0);
        assert_eq!(store.look_count(), 1, "grace has not passed");
        assert_eq!(store.sweep(3_000 + LOOK_GRACE_SECS).await.unwrap(), 1);
        assert_eq!(
            store.look_count(),
            0,
            "an unreferenced look is not an orphan forever"
        );

        let pinned = {
            let mut look = sample();
            look.body.version = 5;
            look
        };
        let hash = pinned.hash();
        store.save(author, &pinned, None, 4_000).await.unwrap();
        store.pin_look(&hash).unwrap();
        store.forget(author, 5_000).await.unwrap();
        assert_eq!(
            store.sweep(5_000 + LOOK_GRACE_SECS + 1).await.unwrap(),
            0,
            "a published game pinning the look keeps it alive"
        );
        assert_eq!(store.look_count(), 1);
        assert!(store.look_bytes(&hash).is_some());
    }

    fn generated(index: usize) -> Look {
        let body = AssetPin {
            asset: Uuid::from_u128(u128::try_from(index).unwrap_or(0) + 1),
            version: u32::try_from(index % 5).unwrap_or(0) + 1,
        };
        let mut look = Look::new(body);
        let count = index % 4;
        for step in 0..count {
            let channel = CHANNELS[(index + step) % CHANNELS.len()].0;
            let asset = Uuid::from_u128(
                u128::try_from(
                    index
                        .saturating_mul(31)
                        .saturating_add(step)
                        .saturating_add(1),
                )
                .unwrap_or(0),
            );
            let mut piece = Piece::new(asset, u32::try_from((index + step) % 7).unwrap_or(0) + 1);
            piece.side = match step % 3 {
                0 => Side::Both,
                1 => Side::Left,
                _ => Side::Right,
            };
            if step % 2 == 0 {
                piece.tint = Some(format!(
                    "#{:02x}{:02x}{:02x}",
                    index % 256,
                    (step * 40) % 256,
                    (index + step) % 256
                ));
            }
            if step % 3 == 0 {
                piece.adjust = Some(Adjust {
                    t_mm: [
                        i32::try_from(index % 401).unwrap_or(0) - 200,
                        i32::try_from(step).unwrap_or(0),
                        -3,
                    ],
                    r_mdeg: [0, i32::try_from(index % 2_001).unwrap_or(0) - 1_000, 0],
                    s_permille: 1_000,
                });
            }
            let _ = look.wear(channel, piece);
        }
        if index.is_multiple_of(5) {
            look.fit.insert(
                "height".to_owned(),
                900 + u32::try_from(index % 201).unwrap_or(0),
            );
        }
        if index.is_multiple_of(7) {
            look.tint.insert("skin".to_owned(), "#e0b090".to_owned());
        }
        look
    }
}

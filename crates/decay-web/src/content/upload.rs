//! Upload validation.
//!
//! The declared filename and extension are ignored. The bytes decide the type.
//! Only PNG and JPEG are accepted, with pixel and byte bounds. SVG, HTML, JS and
//! polyglot payloads are rejected because the site serves user media from a
//! separate origin with `nosniff`.
//!
//! @requirements F-13

use crate::error::{Error, Result};

/// Accepted image families.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ImageKind {
    /// PNG.
    Png,
    /// JPEG.
    Jpeg,
}

impl ImageKind {
    /// Canonical media type.
    #[must_use]
    pub const fn mime(self) -> &'static str {
        match self {
            Self::Png => "image/png",
            Self::Jpeg => "image/jpeg",
        }
    }
}

/// Upload bounds.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct UploadLimits {
    /// Maximum encoded bytes.
    pub max_bytes: usize,
    /// Maximum width in pixels.
    pub max_width: u32,
    /// Maximum height in pixels.
    pub max_height: u32,
}

impl Default for UploadLimits {
    fn default() -> Self {
        Self {
            max_bytes: 2 * 1024 * 1024,
            max_width: 2048,
            max_height: 2048,
        }
    }
}

/// A validated image header.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct ValidatedImage {
    /// Detected family.
    pub kind: ImageKind,
    /// Pixel width.
    pub width: u32,
    /// Pixel height.
    pub height: u32,
    /// Encoded length.
    pub bytes: usize,
}

const PNG_SIGNATURE: &[u8] = &[0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A];
const SCRIPT_MARKERS: &[&[u8]] = &[
    b"<script",
    b"</script",
    b"<svg",
    b"<?php",
    b"javascript:",
    b"onerror=",
    b"onload=",
    b"<!doctype html",
];

pub(crate) fn contains_ignore_ascii_case(haystack: &[u8], needle: &[u8]) -> bool {
    if needle.is_empty() || haystack.len() < needle.len() {
        return false;
    }
    haystack.windows(needle.len()).any(|window| {
        window
            .iter()
            .zip(needle)
            .all(|(a, b)| a.eq_ignore_ascii_case(b))
    })
}

fn looks_active(bytes: &[u8]) -> bool {
    SCRIPT_MARKERS
        .iter()
        .any(|marker| contains_ignore_ascii_case(bytes, marker))
}

fn png_dimensions(bytes: &[u8]) -> Option<(u32, u32)> {
    if bytes.len() < 24 || !bytes.starts_with(PNG_SIGNATURE) || &bytes[12..16] != b"IHDR" {
        return None;
    }
    let width = u32::from_be_bytes(bytes.get(16..20)?.try_into().ok()?);
    let height = u32::from_be_bytes(bytes.get(20..24)?.try_into().ok()?);
    Some((width, height))
}

fn jpeg_dimensions(bytes: &[u8]) -> Option<(u32, u32)> {
    if bytes.len() < 4 || bytes[0] != 0xFF || bytes[1] != 0xD8 {
        return None;
    }
    let mut index = 2;
    while index + 3 < bytes.len() {
        if bytes[index] != 0xFF {
            index += 1;
            continue;
        }
        let marker = bytes[index + 1];
        if marker == 0xD8 || marker == 0xD9 || (0xD0..=0xD7).contains(&marker) {
            index += 2;
            continue;
        }
        let length = usize::from(u16::from_be_bytes([bytes[index + 2], bytes[index + 3]]));
        if length < 2 {
            return None;
        }
        let is_sof = (0xC0..=0xCF).contains(&marker) && !matches!(marker, 0xC4 | 0xC8 | 0xCC);
        if is_sof {
            let segment = bytes.get(index + 4..index + 2 + length)?;
            if segment.len() < 5 {
                return None;
            }
            let height = u32::from(u16::from_be_bytes([segment[1], segment[2]]));
            let width = u32::from(u16::from_be_bytes([segment[3], segment[4]]));
            return Some((width, height));
        }
        index += 2 + length;
    }
    None
}

/// Validate an upload by bytes, not by filename or extension.
pub fn validate(declared_mime: &str, bytes: &[u8], limits: UploadLimits) -> Result<ValidatedImage> {
    if bytes.is_empty() {
        return Err(Error::Parse("empty upload".to_owned()));
    }
    if bytes.len() > limits.max_bytes {
        return Err(Error::Parse("upload exceeds byte limit".to_owned()));
    }
    if looks_active(bytes) {
        return Err(Error::UnsupportedMedia(
            "active content in an image upload".to_owned(),
        ));
    }
    let (kind, dimensions) = if bytes.starts_with(PNG_SIGNATURE) {
        (
            ImageKind::Png,
            png_dimensions(bytes).ok_or_else(|| Error::Parse("invalid PNG header".to_owned()))?,
        )
    } else if bytes.starts_with(&[0xFF, 0xD8]) {
        (
            ImageKind::Jpeg,
            jpeg_dimensions(bytes).ok_or_else(|| Error::Parse("invalid JPEG header".to_owned()))?,
        )
    } else {
        return Err(Error::UnsupportedMedia(
            "only PNG and JPEG are accepted".to_owned(),
        ));
    };
    if declared_mime != kind.mime() {
        return Err(Error::UnsupportedMedia(
            "declared media type does not match bytes".to_owned(),
        ));
    }
    let (width, height) = dimensions;
    if width == 0 || height == 0 || width > limits.max_width || height > limits.max_height {
        return Err(Error::Parse("image dimensions out of range".to_owned()));
    }
    Ok(ValidatedImage {
        kind,
        width,
        height,
        bytes: bytes.len(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn png(width: u32, height: u32) -> Vec<u8> {
        let mut bytes = Vec::new();
        bytes.extend_from_slice(PNG_SIGNATURE);
        bytes.extend_from_slice(&13_u32.to_be_bytes());
        bytes.extend_from_slice(b"IHDR");
        bytes.extend_from_slice(&width.to_be_bytes());
        bytes.extend_from_slice(&height.to_be_bytes());
        bytes.extend_from_slice(&[8, 6, 0, 0, 0]);
        bytes
    }

    #[test]
    fn f13_valid_png_is_accepted() {
        let image = png(64, 48);
        let validated = validate("image/png", &image, UploadLimits::default()).unwrap();
        assert_eq!(validated.kind, ImageKind::Png);
        assert_eq!(validated.width, 64);
        assert_eq!(validated.height, 48);
    }

    #[test]
    fn f13_extension_cannot_override_bytes() {
        let image = png(8, 8);
        assert!(validate("image/svg+xml", &image, UploadLimits::default()).is_err());
        assert!(validate("text/html", &image, UploadLimits::default()).is_err());
    }

    #[test]
    fn f13_svg_is_rejected() {
        let svg = b"<svg xmlns=\"http://www.w3.org/2000/svg\"><script>alert(1)</script></svg>";
        assert!(validate("image/svg+xml", svg, UploadLimits::default()).is_err());
    }

    #[test]
    fn f13_content_with_js_disguised_as_image_is_rejected() {
        let mut image = png(8, 8);
        image.extend_from_slice(b"<script>alert(1)</script>");
        assert!(validate("image/png", &image, UploadLimits::default()).is_err());
        let mut image = png(8, 8);
        image.extend_from_slice(b"javascript:alert(1)");
        assert!(validate("image/png", &image, UploadLimits::default()).is_err());
    }

    #[test]
    fn f13_upload_bounds_are_enforced() {
        let image = png(4096, 4096);
        assert!(validate("image/png", &image, UploadLimits::default()).is_err());
        let limits = UploadLimits {
            max_bytes: 8,
            ..UploadLimits::default()
        };
        assert!(validate("image/png", &png(8, 8), limits).is_err());
    }
}

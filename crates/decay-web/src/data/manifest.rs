//! The cooked bundle manifest, read by the origin for one reason: a head may not name objects that do not exist.
//!
//! The authoritative writer is `decay/src/cooker/emit_manifest.cpp` and the authoritative reader is
//! `decay/src/launcher/bundle_signature.cpp`; this is the site's half of the same format, and it exists because
//! `POST /v1/publish/manifest` receives a hash it cannot check without reading the object that hash names. It parses
//! only what a presence check needs - the header, the entry table, and where the signature starts - and refuses
//! anything it does not fully understand rather than reading past a field it guessed.
//!
//! @requirements F-09, F-23

use ed25519_dalek::Verifier;

/// The packed header size at formats 5 and later.
pub const HEADER_SIZE: usize = 40;
/// The header size at formats 1 to 4, which carried the cook clock after the aggregate hash.
pub const V4_HEADER_SIZE: usize = 48;
/// `"DBCM"` little-endian.
pub const MAGIC: u32 = 0x4d43_4244;
/// The newest format this reader knows. A newer one is refused rather than misparsed.
pub const FORMAT_VERSION_MAX: u32 = 8;
/// The format where the header lost its cook-clock field.
pub const VERSION_FIELD_MOVED: u32 = 5;
/// Ed25519's signature length.
pub const SIGNATURE_BYTES: usize = 64;
/// The most entries a manifest may name, so a corrupt count cannot reserve an unbounded table.
pub const MAX_ENTRIES: u32 = 4_096;

/// One entry: a path, the hash of its bytes, and its size.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Entry {
    /// The path the cooker recorded, forward-slashed UTF-8.
    pub path: String,
    /// Lowercase hex SHA-256 of the entry's bytes.
    pub hash: String,
    /// The entry's size in bytes.
    pub bytes: u64,
}

/// What the origin needs from a manifest.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Manifest {
    /// The manifest format version.
    pub version: u32,
    /// The bundle version the cooker stamped.
    pub bundle_version: u32,
    /// Every object the bundle names.
    pub entries: Vec<Entry>,
    /// The header's declared total, which must equal the entry sum.
    pub total_bytes: u64,
    /// Where the signature begins, or zero when the bundle is unsigned.
    pub signature_offset: u32,
}

fn u16_at(bytes: &[u8], at: usize) -> Option<u16> {
    let slice = bytes.get(at..at.checked_add(2)?)?;
    Some(u16::from_le_bytes([slice[0], slice[1]]))
}

fn u32_at(bytes: &[u8], at: usize) -> Option<u32> {
    let slice = bytes.get(at..at.checked_add(4)?)?;
    Some(u32::from_le_bytes([slice[0], slice[1], slice[2], slice[3]]))
}

fn u64_at(bytes: &[u8], at: usize) -> Option<u64> {
    let slice = bytes.get(at..at.checked_add(8)?)?;
    Some(u64::from_le_bytes([
        slice[0], slice[1], slice[2], slice[3], slice[4], slice[5], slice[6], slice[7],
    ]))
}

fn hex_lower(bytes: &[u8]) -> String {
    let mut text = String::with_capacity(bytes.len() * 2);
    for byte in bytes {
        text.push(char::from_digit(u32::from(byte >> 4), 16).unwrap_or('0'));
        text.push(char::from_digit(u32::from(byte & 0x0f), 16).unwrap_or('0'));
    }
    text
}

/// Read a manifest, or say in one sentence why it is not one.
///
/// Every read is bounds-checked against the bytes it was handed. The entry table is walked rather than indexed, so
/// a declared count that disagrees with the bytes fails at the first entry that runs off the end - which is the
/// failure mode a corrupt manifest actually has.
///
/// # Errors
///
/// The sentence names the field that did not hold: magic, version, header, entries, the declared total, or the
/// signature window.
pub fn read(bytes: &[u8]) -> Result<Manifest, String> {
    if bytes.len() < HEADER_SIZE {
        return Err(format!(
            "the manifest is {} bytes, shorter than its {HEADER_SIZE}-byte header",
            bytes.len()
        ));
    }
    let magic = u32_at(bytes, 0).unwrap_or(0);
    if magic != MAGIC {
        return Err(format!("magic is {magic:#010x}, not {MAGIC:#010x}"));
    }
    let version = u32_at(bytes, 4).unwrap_or(0);
    if version == 0 || version > FORMAT_VERSION_MAX {
        return Err(format!(
            "format version {version} is outside 1..={FORMAT_VERSION_MAX}"
        ));
    }
    let header_size = if version >= VERSION_FIELD_MOVED {
        HEADER_SIZE
    } else {
        V4_HEADER_SIZE
    };
    if bytes.len() < header_size {
        return Err(format!(
            "format {version} needs a {header_size}-byte header, got {}",
            bytes.len()
        ));
    }
    let bundle_version = u32_at(bytes, 8).unwrap_or(0);
    let entry_count = u32_at(bytes, 12).unwrap_or(0);
    if entry_count > MAX_ENTRIES {
        return Err(format!("entryCount {entry_count} exceeds {MAX_ENTRIES}"));
    }
    let total_bytes = u64_at(bytes, 16).unwrap_or(0);
    let signature_offset = u32_at(bytes, header_size - 8).unwrap_or(0);

    let mut cursor = header_size;
    let mut entries = Vec::with_capacity(usize::try_from(entry_count).unwrap_or(0));
    for index in 0..entry_count {
        let path_len = u16_at(bytes, cursor)
            .ok_or_else(|| format!("entry {index} runs off the end before its path length"))?;
        let size = u64_at(bytes, cursor + 2)
            .ok_or_else(|| format!("entry {index} runs off the end before its size"))?;
        let digest_at = cursor + 2 + 8;
        let digest = bytes
            .get(digest_at..digest_at + 32)
            .ok_or_else(|| format!("entry {index} runs off the end before its hash"))?;
        let path_at = digest_at + 32;
        let path = bytes
            .get(path_at..path_at + usize::from(path_len))
            .ok_or_else(|| format!("entry {index} runs off the end inside its path"))?;
        entries.push(Entry {
            path: String::from_utf8_lossy(path).into_owned(),
            hash: hex_lower(digest),
            bytes: size,
        });
        cursor = path_at + usize::from(path_len);
    }

    let declared: u64 = entries.iter().map(|entry| entry.bytes).sum();
    if declared != total_bytes {
        return Err(format!(
            "the header declares {total_bytes} bytes and the entries sum to {declared}"
        ));
    }

    if signature_offset != 0 {
        let offset = usize::try_from(signature_offset).unwrap_or(usize::MAX);
        if offset < cursor || offset + SIGNATURE_BYTES > bytes.len() {
            return Err(format!(
                "signatureOffset {signature_offset} does not leave a {SIGNATURE_BYTES}-byte signature in a \
                 {}-byte manifest whose entries end at {cursor}",
                bytes.len()
            ));
        }
    }

    Ok(Manifest {
        version,
        bundle_version,
        entries,
        total_bytes,
        signature_offset,
    })
}

/// Check a manifest's signature against one 64-hex public key.
///
/// The signature covers `bytes[..signatureOffset]`, which is the entry list and every block after it, so a chunk
/// named by a verified manifest is a chunk the key authorised.
///
/// # Errors
///
/// The sentence names the reason, because a refusal a publisher cannot read is a refusal they will re-upload.
pub fn verify(bytes: &[u8], manifest: &Manifest, anchor_hex: &str) -> Result<(), String> {
    if manifest.signature_offset == 0 {
        return Err("the manifest is unsigned (signatureOffset is 0)".to_owned());
    }
    let key_bytes = decode_hex_32(anchor_hex)
        .ok_or_else(|| format!("the anchor is not 64 hex characters: {anchor_hex:?}"))?;
    let key = ed25519_dalek::VerifyingKey::from_bytes(&key_bytes)
        .map_err(|error| format!("the anchor is not an Ed25519 public key: {error}"))?;
    let offset = usize::try_from(manifest.signature_offset).unwrap_or(usize::MAX);
    let signature_bytes = bytes
        .get(offset..offset + SIGNATURE_BYTES)
        .ok_or_else(|| "the signature does not fit inside the manifest".to_owned())?;
    let signature = ed25519_dalek::Signature::from_slice(signature_bytes)
        .map_err(|error| format!("the signature field is malformed: {error}"))?;
    key.verify(&bytes[..offset], &signature)
        .map_err(|_| "the signature does not verify against the release anchor".to_owned())
}

fn decode_hex_32(text: &str) -> Option<[u8; 32]> {
    let text = text.trim();
    if text.len() != 64 {
        return None;
    }
    let mut out = [0_u8; 32];
    for (index, chunk) in text.as_bytes().chunks_exact(2).enumerate() {
        let high = (chunk[0] as char).to_digit(16)?;
        let low = (chunk[1] as char).to_digit(16)?;
        out[index] = u8::try_from((high << 4) | low).ok()?;
    }
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn manifest_bytes(entries: &[(&str, &[u8])], signed: bool) -> Vec<u8> {
        let mut bytes = vec![0_u8; HEADER_SIZE];
        bytes[0..4].copy_from_slice(&MAGIC.to_le_bytes());
        bytes[4..8].copy_from_slice(&FORMAT_VERSION_MAX.to_le_bytes());
        bytes[8..12].copy_from_slice(&3_u32.to_le_bytes());
        bytes[12..16].copy_from_slice(&u32::try_from(entries.len()).unwrap().to_le_bytes());
        let mut total = 0_u64;
        for (path, body) in entries {
            let hash = {
                use sha2::Digest;
                sha2::Sha256::digest(body)
            };
            let len = u16::try_from(path.len()).unwrap();
            bytes.extend_from_slice(&len.to_le_bytes());
            bytes.extend_from_slice(&u64::try_from(body.len()).unwrap().to_le_bytes());
            bytes.extend_from_slice(&hash);
            bytes.extend_from_slice(path.as_bytes());
            total += u64::try_from(body.len()).unwrap();
        }
        bytes[16..24].copy_from_slice(&total.to_le_bytes());
        if signed {
            let offset = u32::try_from(bytes.len()).unwrap();
            bytes[32..36].copy_from_slice(&offset.to_le_bytes());
            bytes.extend_from_slice(&[0x11_u8; SIGNATURE_BYTES]);
        }
        bytes
    }

    #[test]
    fn a_manifest_reads_back_its_entries_and_their_hashes() {
        let bytes = manifest_bytes(&[("a.bin", b"hello"), ("b/c.bin", b"")], false);
        let read_back = read(&bytes).expect("a manifest");
        assert_eq!(read_back.version, FORMAT_VERSION_MAX);
        assert_eq!(read_back.bundle_version, 3);
        assert_eq!(read_back.entries.len(), 2);
        assert_eq!(read_back.entries[0].path, "a.bin");
        assert_eq!(read_back.entries[0].bytes, 5);
        assert_eq!(
            read_back.entries[0].hash,
            "2cf24dba5fb0a30e26e83b2ac5b9e29e1b161e5c1fa7425e73043362938b9824"
        );
        assert_eq!(read_back.total_bytes, 5);
        assert_eq!(read_back.signature_offset, 0);
    }

    #[test]
    fn a_manifest_that_is_not_one_is_refused_by_name() {
        let bytes = manifest_bytes(&[("a.bin", b"hello")], false);
        let mut wrong_magic = bytes.clone();
        wrong_magic[0] ^= 0xFF;
        assert!(read(&wrong_magic).expect_err("magic").contains("magic"));

        let mut future = bytes.clone();
        future[4..8].copy_from_slice(&99_u32.to_le_bytes());
        assert!(read(&future).expect_err("version").contains("version"));

        assert!(
            read(&bytes[..HEADER_SIZE - 1])
                .expect_err("short")
                .contains("header")
        );

        // A declared count one greater than the bytes hold: the walk refuses at the entry that runs off the end.
        let mut overcount = bytes.clone();
        overcount[12..16].copy_from_slice(&2_u32.to_le_bytes());
        assert!(read(&overcount).expect_err("count").contains("entry 1"));

        // A total the entries contradict is a header that lies about the bytes it names.
        let mut lying = bytes.clone();
        lying[16..24].copy_from_slice(&6_u64.to_le_bytes());
        assert!(read(&lying).expect_err("total").contains("declares"));
    }

    #[test]
    fn a_signature_must_fit_inside_the_manifest() {
        let mut bytes = manifest_bytes(&[("a.bin", b"hello")], false);
        let short = u32::try_from(bytes.len()).unwrap() - 8;
        bytes[32..36].copy_from_slice(&short.to_le_bytes());
        assert!(
            read(&bytes)
                .expect_err("offset")
                .contains("signatureOffset")
        );
    }

    #[test]
    fn an_unsigned_manifest_is_not_a_verified_one() {
        let bytes = manifest_bytes(&[("a.bin", b"hello")], false);
        let manifest = read(&bytes).expect("a manifest");
        assert!(
            verify(&bytes, &manifest, &"ab".repeat(32))
                .expect_err("unsigned")
                .contains("unsigned")
        );
    }
}

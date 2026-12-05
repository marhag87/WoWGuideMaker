//! The text format of strings pasted between the game and the app: a prefix, then standard
//! base64 of raw-Deflate-compressed bytes, which the addon reads and writes with
//! `C_EncodingUtil` (`EncodeBase64`, `CompressString(…, Deflate)`).

use base64::Engine;

/// Prefix of guide strings for the WoWGuideMaker addon (the RestedXP guide text).
pub const GUIDE_PREFIX: &str = "WGM1G:";

/// Prefix of character strings from the addon (`/wgm`, Copy my character): CBOR of the
/// character's snapshot and events.
pub const SNAPSHOT_PREFIX: &str = "WGM1S:";

/// Prefix of a character from a guide shared from the web app, as the page keeps it in place
/// of the string the addon made: CBOR of the `model::Snapshot` itself, without its event log.
pub const SHARED_SNAPSHOT_PREFIX: &str = "WGM1P:";

/// `prefix` + standard base64 of the raw-Deflate-compressed `bytes`.
pub fn encode_game_string(prefix: &str, bytes: &[u8]) -> String {
    use std::io::Write as _;

    let mut encoder =
        flate2::write::DeflateEncoder::new(Vec::new(), flate2::Compression::default());
    // Writing to a Vec can't fail.
    let _ = encoder.write_all(bytes);
    let compressed = encoder.finish().unwrap_or_default();
    format!(
        "{prefix}{}",
        base64::engine::general_purpose::STANDARD.encode(compressed)
    )
}

/// The bytes of a string made by [`encode_game_string`], or `None` when it isn't one. Pasted
/// text may wrap or lose its base64 padding: whitespace is ignored, padding optional.
pub fn decode_game_string(prefix: &str, text: &str) -> Option<Vec<u8>> {
    use std::io::Read as _;

    let encoded: String = text
        .trim()
        .strip_prefix(prefix)?
        .chars()
        .filter(|c| !c.is_whitespace())
        .collect();
    let compressed = base64::engine::GeneralPurpose::new(
        &base64::alphabet::STANDARD,
        base64::engine::GeneralPurposeConfig::new()
            .with_decode_padding_mode(base64::engine::DecodePaddingMode::Indifferent),
    )
    .decode(encoded)
    .ok()?;
    let mut bytes = Vec::new();
    flate2::read::DeflateDecoder::new(compressed.as_slice())
        .read_to_end(&mut bytes)
        .ok()?;
    Some(bytes)
}

/// The most bytes [`decode_url_string`] inflates to: a share code is a few kilobytes, so a
/// link that inflates past this is damaged or made to harm.
const URL_STRING_LIMIT: u64 = 16 << 20;

/// Base64url without padding of the raw-Deflate-compressed `bytes`, for the web app's share
/// links: URL-safe as it is, in the part after `#`.
pub fn encode_url_string(bytes: &[u8]) -> String {
    use std::io::Write as _;

    let mut encoder = flate2::write::DeflateEncoder::new(Vec::new(), flate2::Compression::best());
    // Writing to a Vec can't fail.
    let _ = encoder.write_all(bytes);
    let compressed = encoder.finish().unwrap_or_default();
    base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(compressed)
}

/// The bytes of a string made by [`encode_url_string`], or `None` when it isn't one.
/// Whitespace is ignored (a link wrapped in a message), padding optional.
pub fn decode_url_string(text: &str) -> Option<Vec<u8>> {
    use std::io::Read as _;

    let encoded: String = text.chars().filter(|c| !c.is_whitespace()).collect();
    let compressed = base64::engine::GeneralPurpose::new(
        &base64::alphabet::URL_SAFE,
        base64::engine::GeneralPurposeConfig::new()
            .with_decode_padding_mode(base64::engine::DecodePaddingMode::Indifferent),
    )
    .decode(encoded)
    .ok()?;
    let mut bytes = Vec::new();
    flate2::read::DeflateDecoder::new(compressed.as_slice())
        .take(URL_STRING_LIMIT + 1)
        .read_to_end(&mut bytes)
        .ok()?;
    (bytes.len() as u64 <= URL_STRING_LIMIT).then_some(bytes)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn url_strings_round_trip_in_the_url_alphabet() {
        let bytes: Vec<u8> = (0..=255).cycle().take(3000).collect();
        let string = encode_url_string(&bytes);
        assert!(
            string
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_'),
            "{string}"
        );
        assert_eq!(
            decode_url_string(&string).as_deref(),
            Some(bytes.as_slice())
        );
        let wrapped = format!(" {}\n{} ", &string[..20], &string[20..]);
        assert_eq!(
            decode_url_string(&wrapped).as_deref(),
            Some(bytes.as_slice())
        );
        assert_eq!(decode_url_string("not base64!"), None);
        assert_eq!(decode_url_string(&string[..string.len() / 2]), None);
    }

    #[test]
    fn round_trips_and_tolerates_wrapping() {
        let string = encode_game_string(GUIDE_PREFIX, b"#name Test");
        assert!(string.starts_with(GUIDE_PREFIX));
        let wrapped = format!("  {}\n{}  ", &string[..10], &string[10..]);
        assert_eq!(
            decode_game_string(GUIDE_PREFIX, &wrapped).as_deref(),
            Some(&b"#name Test"[..])
        );
        let unpadded = string.trim_end_matches('=');
        assert!(decode_game_string(GUIDE_PREFIX, unpadded).is_some());
        assert_eq!(decode_game_string(GUIDE_PREFIX, "WGM1S:abc"), None);
        assert_eq!(decode_game_string(GUIDE_PREFIX, "WGM1G:not base64!"), None);
    }
}

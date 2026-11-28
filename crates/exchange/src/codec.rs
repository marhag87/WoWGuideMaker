//! The text format of strings pasted between the game and the app: a prefix, then standard
//! base64 of raw-Deflate-compressed bytes, which the addon reads and writes with
//! `C_EncodingUtil` (`EncodeBase64`, `CompressString(…, Deflate)`).

use base64::Engine;

/// Prefix of guide strings for the WoWGuideMaker addon (the RestedXP guide text).
pub const GUIDE_PREFIX: &str = "WGM1G:";

/// Prefix of character strings from the addon (`/wgm`, Copy my character): CBOR of the
/// character's snapshot and events.
pub const SNAPSHOT_PREFIX: &str = "WGM1S:";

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

#[cfg(test)]
mod tests {
    use super::*;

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

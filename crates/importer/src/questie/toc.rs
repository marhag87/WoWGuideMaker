//! Reading QuestieDB's baked TOC metadata store.
//!
//! QuestieDB (Forever) ships its data as `## X-<key>: <value>` lines in `QuestieDB_Forever.toc`.
//! The value encodings, as implemented by `src/read/baked.lua` in QuestieDB:
//!
//! - `X-<Entity>-IDS`: base64 → zlib → CBOR list of all ids.
//! - `X-<Entity>-<id>-S`: base64 → CBOR map of scalar fields by field index, plus `p`, a
//!   bitmask of which table fields are present (bit `field - 1`).
//! - `X-<Entity>-<id>-<field>`: base64 → CBOR value of one table field.
//! - A value of exactly `~N~` means the real value is split over keys `<key>-1` .. `<key>-N`.

use std::collections::HashMap;
use std::io::Read;

use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use ciborium::Value;
use flate2::read::ZlibDecoder;

use crate::questie::QuestieError;

/// All `X-` metadata of the TOC file, keyed without the `X-` prefix.
#[derive(Debug, Default)]
pub struct TocMetadata {
    values: HashMap<String, String>,
}

impl TocMetadata {
    pub fn parse(text: &str) -> Self {
        let values = text
            .lines()
            .filter_map(|line| line.strip_prefix("## X-"))
            .filter_map(|rest| rest.split_once(':'))
            .map(|(key, value)| (key.trim().to_owned(), value.trim().to_owned()))
            .collect();
        Self { values }
    }

    pub fn len(&self) -> usize {
        self.values.len()
    }

    pub fn is_empty(&self) -> bool {
        self.values.is_empty()
    }

    /// A raw value with chunked values reassembled. `key` is without the `X-` prefix.
    pub fn get(&self, key: &str) -> Result<Option<String>, QuestieError> {
        let Some(value) = self.values.get(key) else {
            return Ok(None);
        };
        let Some(parts) = chunk_count(value) else {
            return Ok(Some(value.clone()));
        };
        let mut joined = String::new();
        for part in 1..=parts {
            let piece = self.values.get(&format!("{key}-{part}")).ok_or_else(|| {
                QuestieError::MissingChunk {
                    key: key.to_owned(),
                    part,
                }
            })?;
            joined.push_str(piece);
        }
        Ok(Some(joined))
    }

    /// Decode a base64 CBOR value.
    pub fn cbor(&self, key: &str) -> Result<Option<Value>, QuestieError> {
        self.get(key)?
            .map(|text| decode_cbor(key, &base64(key, &text)?))
            .transpose()
    }

    /// Decode a base64, zlib-compressed CBOR value.
    pub fn compressed_cbor(&self, key: &str) -> Result<Option<Value>, QuestieError> {
        self.get(key)?
            .map(|text| {
                let compressed = base64(key, &text)?;
                let mut bytes = Vec::new();
                ZlibDecoder::new(compressed.as_slice())
                    .read_to_end(&mut bytes)
                    .map_err(|source| QuestieError::Decompress {
                        key: key.to_owned(),
                        source,
                    })?;
                decode_cbor(key, &bytes)
            })
            .transpose()
    }
}

/// `~N~` → `N`.
fn chunk_count(value: &str) -> Option<usize> {
    value.strip_prefix('~')?.strip_suffix('~')?.parse().ok()
}

fn base64(key: &str, text: &str) -> Result<Vec<u8>, QuestieError> {
    STANDARD
        .decode(text)
        .map_err(|source| QuestieError::Base64 {
            key: key.to_owned(),
            source,
        })
}

fn decode_cbor(key: &str, bytes: &[u8]) -> Result<Value, QuestieError> {
    ciborium::from_reader(bytes).map_err(|error| QuestieError::Cbor {
        key: key.to_owned(),
        message: error.to_string(),
    })
}

#[cfg(test)]
mod tests {
    use std::io::Write;

    use flate2::Compression;
    use flate2::write::ZlibEncoder;
    use testresult::TestResult;

    use super::*;

    fn encode(value: &Value) -> TestResult<String> {
        let mut bytes = Vec::new();
        ciborium::into_writer(value, &mut bytes)?;
        Ok(STANDARD.encode(bytes))
    }

    #[test]
    fn parses_only_x_lines() {
        let meta = TocMetadata::parse("## Title: Foo\r\n## X-Flavor: Forever\r\nsrc\\a.lua\r\n");
        assert_eq!(meta.len(), 1);
        assert_eq!(
            meta.get("Flavor").ok().flatten().as_deref(),
            Some("Forever")
        );
    }

    #[test]
    fn reassembles_chunks() -> TestResult {
        let meta = TocMetadata::parse("## X-K: ~3~\n## X-K-1: ab\n## X-K-2: cd\n## X-K-3: ef\n");
        assert_eq!(meta.get("K")?.as_deref(), Some("abcdef"));
        Ok(())
    }

    #[test]
    fn missing_chunk_is_an_error() {
        let meta = TocMetadata::parse("## X-K: ~2~\n## X-K-1: ab\n");
        assert!(matches!(
            meta.get("K"),
            Err(QuestieError::MissingChunk { part: 2, .. })
        ));
    }

    #[test]
    fn decodes_cbor_and_compressed_cbor() -> TestResult {
        let ids = Value::Array(vec![Value::Integer(2.into()), Value::Integer(5.into())]);
        let mut cbor = Vec::new();
        ciborium::into_writer(&ids, &mut cbor)?;
        let mut encoder = ZlibEncoder::new(Vec::new(), Compression::default());
        encoder.write_all(&cbor)?;
        let compressed = STANDARD.encode(encoder.finish()?);

        let text = format!("## X-A: {}\n## X-B: {compressed}\n", encode(&ids)?);
        let meta = TocMetadata::parse(&text);
        assert_eq!(meta.cbor("A")?, Some(ids.clone()));
        assert_eq!(meta.compressed_cbor("B")?, Some(ids));
        Ok(())
    }
}

//! BLTE, the block encoding every stored file is wrapped in.
//!
//! `BLTE`, a big-endian header size, then (when the size isn't 0) a table of blocks: flags,
//! a 3-byte block count, and per block its encoded and decoded size and a checksum. Each
//! block starts with a mode byte: `N` plain, `Z` zlib, `F` nested BLTE, `E` encrypted.

use std::io::Read;

use flate2::read::ZlibDecoder;

use crate::Error;
use crate::Result;
use crate::bytes::Reader;
use crate::format_error;

const WHAT: &str = "BLTE";

/// Decodes a BLTE-encoded file.
pub fn decode(data: &[u8]) -> Result<Vec<u8>> {
    let mut reader = Reader::new(data, WHAT);
    if reader.take(4)? != b"BLTE" {
        return Err(format_error(WHAT, "no BLTE signature"));
    }
    let header_size = reader.u32_be()? as usize;
    let mut out = Vec::new();
    if header_size == 0 {
        decode_block(&data[8..], &mut out)?;
        return Ok(out);
    }
    let _flags = reader.u8()?;
    let count = reader.uint_be(3)? as usize;
    let mut blocks = Vec::with_capacity(count);
    for _ in 0..count {
        let encoded = reader.u32_be()? as usize;
        let decoded = reader.u32_be()? as usize;
        reader.skip(16)?;
        blocks.push((encoded, decoded));
    }
    let mut reader = Reader::at(data, header_size, WHAT);
    for (encoded, decoded) in blocks {
        let start = out.len();
        decode_block(reader.take(encoded)?, &mut out)?;
        if out.len() - start != decoded {
            return Err(format_error(
                WHAT,
                format!(
                    "block decoded to {} bytes, expected {decoded}",
                    out.len() - start
                ),
            ));
        }
    }
    Ok(out)
}

fn decode_block(block: &[u8], out: &mut Vec<u8>) -> Result<()> {
    let Some((&mode, body)) = block.split_first() else {
        return Err(format_error(WHAT, "empty block"));
    };
    match mode {
        b'N' => out.extend_from_slice(body),
        b'Z' => {
            ZlibDecoder::new(body)
                .read_to_end(out)
                .map_err(|error| format_error(WHAT, format!("zlib: {error}")))?;
        }
        b'F' => out.extend(decode(body)?),
        other => return Err(Error::UnsupportedBlock(char::from(other))),
    }
    Ok(())
}

#[cfg(test)]
pub(crate) mod tests {
    use std::io::Write;

    use flate2::Compression;
    use flate2::write::ZlibEncoder;
    use testresult::TestResult;

    use super::decode;
    use crate::Error;

    /// Wraps blocks (mode byte included) in a BLTE header with a block table.
    pub(crate) fn blte(blocks: &[(Vec<u8>, usize)]) -> Vec<u8> {
        let header_size = 12 + 24 * blocks.len();
        let mut out = b"BLTE".to_vec();
        out.extend((header_size as u32).to_be_bytes());
        out.push(0x0f);
        out.extend(&(blocks.len() as u32).to_be_bytes()[1..]);
        for (block, decoded) in blocks {
            out.extend((block.len() as u32).to_be_bytes());
            out.extend((*decoded as u32).to_be_bytes());
            out.extend([0; 16]);
        }
        for (block, _) in blocks {
            out.extend(block);
        }
        out
    }

    pub(crate) fn plain(data: &[u8]) -> Vec<u8> {
        blte(&[([b"N".as_slice(), data].concat(), data.len())])
    }

    fn zlib(data: &[u8]) -> TestResult<Vec<u8>> {
        let mut encoder = ZlibEncoder::new(vec![b'Z'], Compression::default());
        encoder.write_all(data)?;
        Ok(encoder.finish()?)
    }

    #[test]
    fn decodes_plain_and_zlib_blocks() -> TestResult {
        let data = blte(&[
            ([b"N".as_slice(), b"hello "].concat(), 6),
            (zlib(b"world")?, 5),
        ]);
        assert_eq!(decode(&data)?, b"hello world");
        Ok(())
    }

    #[test]
    fn decodes_a_single_headerless_block() -> TestResult {
        let mut data = b"BLTE\0\0\0\0".to_vec();
        data.extend(zlib(b"one block")?);
        assert_eq!(decode(&data)?, b"one block");
        Ok(())
    }

    #[test]
    fn refuses_encrypted_blocks_and_bad_sizes() {
        let encrypted = blte(&[(b"Esecret".to_vec(), 6)]);
        assert!(matches!(
            decode(&encrypted),
            Err(Error::UnsupportedBlock('E'))
        ));
        let short = blte(&[(b"Nabc".to_vec(), 4)]);
        assert!(decode(&short).is_err());
    }
}

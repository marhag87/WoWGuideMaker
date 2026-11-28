//! The chunked layout of WDT and ADT files: a 4-byte tag (stored reversed) and a
//! little-endian size, then the body.

use crate::Result;
use crate::bytes::Reader;

/// One chunk: its tag as read (`MVER`, not `REVM`) and body.
pub(crate) struct Chunk<'a> {
    pub tag: [u8; 4],
    pub body: &'a [u8],
}

/// Splits `data` into chunks.
pub(crate) fn chunks<'a>(data: &'a [u8], what: &'static str) -> Result<Vec<Chunk<'a>>> {
    let mut reader = Reader::new(data, what);
    let mut out = Vec::new();
    while reader.remaining() >= 8 {
        let mut tag = reader.array::<4>()?;
        tag.reverse();
        let size = reader.u32_le()? as usize;
        let body = reader.take(size)?;
        out.push(Chunk { tag, body });
    }
    Ok(out)
}

#[cfg(test)]
pub(crate) mod tests {
    use testresult::TestResult;

    use super::chunks;

    /// Writes one chunk with its tag reversed, as the client stores it.
    pub(crate) fn chunk(tag: &[u8; 4], body: &[u8]) -> Vec<u8> {
        let mut out: Vec<u8> = tag.iter().rev().copied().collect();
        out.extend((body.len() as u32).to_le_bytes());
        out.extend(body);
        out
    }

    #[test]
    fn splits_chunks() -> TestResult {
        let data = [chunk(b"MVER", &18u32.to_le_bytes()), chunk(b"MAIN", b"ab")].concat();
        let found = chunks(&data, "test")?;
        assert_eq!(found.len(), 2);
        assert_eq!(&found[0].tag, b"MVER");
        assert_eq!(found[1].body, b"ab");
        assert!(chunks(&data[..data.len() - 1], "test").is_err());
        Ok(())
    }
}

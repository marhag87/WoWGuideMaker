//! The encoding table: content key (hash of the decoded file) → encoding key (what the
//! indexes know).
//!
//! Header (big-endian): `EN`, version, key sizes, page sizes in KiB, page counts, a spare
//! byte and the size of the encoding-spec strings. Then the strings, an index of the
//! content-key pages (first key and checksum per page), and the pages. A page entry is a
//! key count, a 5-byte file size, the content key and its encoding keys; a count of 0 pads
//! the rest of the page.

use crate::Result;
use crate::bytes::Reader;
use crate::format_error;

const WHAT: &str = "encoding";
const HEADER_LEN: usize = 22;

#[derive(Debug)]
pub struct Encoding {
    data: Vec<u8>,
    ckey_len: usize,
    ekey_len: usize,
    page_len: usize,
    /// First content key of each page, and where the page starts.
    pages: Vec<(usize, usize)>,
}

impl Encoding {
    pub fn parse(data: Vec<u8>) -> Result<Self> {
        let mut reader = Reader::new(&data, WHAT);
        if reader.take(2)? != b"EN" {
            return Err(format_error(WHAT, "no EN signature"));
        }
        let version = reader.u8()?;
        if version != 1 {
            return Err(format_error(WHAT, format!("version {version}")));
        }
        let ckey_len = usize::from(reader.u8()?);
        let ekey_len = usize::from(reader.u8()?);
        let page_len = usize::from(reader.u16_be()?) * 1024;
        let _spec_page_len = reader.u16_be()?;
        let page_count = reader.u32_be()? as usize;
        let _spec_page_count = reader.u32_be()?;
        let _unknown = reader.u8()?;
        let spec_len = reader.u32_be()? as usize;
        if ckey_len == 0 || ekey_len == 0 || page_len == 0 {
            return Err(format_error(WHAT, "zero key or page size"));
        }
        let index_at = HEADER_LEN + spec_len;
        let pages_at = index_at + page_count * (ckey_len + 16);
        let mut reader = Reader::at(&data, index_at, WHAT);
        let mut pages = Vec::with_capacity(page_count);
        for page in 0..page_count {
            let first = reader.pos();
            reader.skip(ckey_len + 16)?;
            pages.push((first, pages_at + page * page_len));
        }
        if pages
            .last()
            .is_some_and(|(_, start)| start + page_len > data.len())
        {
            return Err(format_error(WHAT, "pages run past the end"));
        }
        Ok(Self {
            data,
            ckey_len,
            ekey_len,
            page_len,
            pages,
        })
    }

    /// The first encoding key of a content key.
    pub fn ekey(&self, ckey: &[u8]) -> Result<Option<Vec<u8>>> {
        Ok(self.entry(ckey)?.map(|(_, ekey)| ekey))
    }

    /// The decoded size of the file with a content key.
    pub fn size(&self, ckey: &[u8]) -> Result<Option<u64>> {
        Ok(self.entry(ckey)?.map(|(size, _)| size))
    }

    /// A content key's entry: the file's size and its first encoding key.
    fn entry(&self, ckey: &[u8]) -> Result<Option<(u64, Vec<u8>)>> {
        if ckey.len() != self.ckey_len {
            return Ok(None);
        }
        let first_key = |(at, _): &(usize, usize)| &self.data[*at..*at + self.ckey_len];
        let after = self.pages.partition_point(|page| first_key(page) <= ckey);
        let Some((_, start)) = after.checked_sub(1).map(|page| self.pages[page]) else {
            return Ok(None);
        };
        let page = &self.data[start..start + self.page_len];
        let mut reader = Reader::new(page, WHAT);
        while reader.remaining() > 6 + self.ckey_len {
            let count = usize::from(reader.u8()?);
            if count == 0 {
                break;
            }
            let size = reader.uint_be(5)?;
            let key = reader.take(self.ckey_len)?;
            let ekeys = reader.take(count * self.ekey_len)?;
            if key == ckey {
                return Ok(Some((size, ekeys[..self.ekey_len].to_vec())));
            }
        }
        Ok(None)
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use testresult::TestResult;

    use super::Encoding;

    /// Builds an encoding table with 16-byte keys and 1 KiB pages, `per_page` entries each.
    pub(crate) fn encoding_file(entries: &[([u8; 16], [u8; 16])], per_page: usize) -> Vec<u8> {
        let pages: Vec<&[([u8; 16], [u8; 16])]> = entries.chunks(per_page).collect();
        let spec = b"z\0";
        let mut out = b"EN".to_vec();
        out.extend([1, 16, 16]);
        out.extend(1u16.to_be_bytes());
        out.extend(1u16.to_be_bytes());
        out.extend((pages.len() as u32).to_be_bytes());
        out.extend(0u32.to_be_bytes());
        out.push(0);
        out.extend((spec.len() as u32).to_be_bytes());
        out.extend(spec);
        for page in &pages {
            out.extend(page[0].0);
            out.extend([0; 16]);
        }
        for page in &pages {
            let start = out.len();
            for (ckey, ekey) in *page {
                out.push(1);
                out.extend([0, 0, 0, 0, 10]);
                out.extend(ckey);
                out.extend(ekey);
            }
            out.resize(start + 1024, 0);
        }
        out
    }

    #[test]
    fn finds_keys_across_pages() -> TestResult {
        let entries: Vec<([u8; 16], [u8; 16])> = (0..10u8)
            .map(|index| ([index * 10; 16], [index + 100; 16]))
            .collect();
        let encoding = Encoding::parse(encoding_file(&entries, 3))?;
        for (ckey, ekey) in &entries {
            assert_eq!(encoding.ekey(ckey)?.as_deref(), Some(ekey.as_slice()));
            // Every entry says 10 bytes.
            assert_eq!(encoding.size(ckey)?, Some(10));
        }
        assert_eq!(encoding.ekey(&[5; 16])?, None);
        assert_eq!(encoding.size(&[5; 16])?, None);
        assert_eq!(encoding.ekey(&[255; 16])?, None);
        Ok(())
    }
}

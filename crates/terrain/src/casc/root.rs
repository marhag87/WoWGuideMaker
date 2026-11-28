//! The root manifest (`MFST`, WoW 8.2 and later): FileDataID → content key, and the path
//! hashes of files that still have names.
//!
//! Header: `TSFM`, then either the header size and version (10.1.7 and later) or directly
//! the total and named file counts. Then blocks: record count, content and locale flags,
//! FileDataID deltas, content keys, and (unless the block is flagged nameless) path hashes.

use std::collections::HashMap;

use crate::Result;
use crate::bytes::Reader;
use crate::format_error;

const WHAT: &str = "root";
/// The locale we read (`enUS`).
pub const LOCALE_EN_US: u32 = 0x2;
const CONTENT_LOW_VIOLENCE: u32 = 0x80;
const CONTENT_NO_NAME_HASH: u32 = 0x1000_0000;

/// Lookups, and a sorted list of the files: the maps' order never reaches output.
#[derive(Debug, Default)]
pub struct Root {
    files: HashMap<u32, [u8; 16]>,
    names: HashMap<u64, u32>,
}

impl Root {
    pub fn parse(data: &[u8], locale: u32) -> Result<Self> {
        let mut reader = Reader::new(data, WHAT);
        if reader.take(4)? != b"TSFM" {
            return Err(format_error(
                WHAT,
                "not an MFST root (pre-8.2 clients aren't read)",
            ));
        }
        let first = reader.u32_le()?;
        let (version, total, named) = if first < 0x100 {
            let header_size = first as usize;
            let version = reader.u32_le()?;
            let total = reader.u32_le()?;
            let named = reader.u32_le()?;
            reader = Reader::at(data, header_size, WHAT);
            (version, total, named)
        } else {
            let named = reader.u32_le()?;
            (0, first, named)
        };
        let nameless_allowed = total != named;
        let mut root = Root::default();
        while reader.remaining() > 0 {
            let count = reader.u32_le()? as usize;
            let (content, locales) = if version >= 2 {
                let locales = reader.u32_le()?;
                let first = reader.u32_le()?;
                let second = reader.u32_le()?;
                let third = reader.u8()?;
                (first | second | (u32::from(third) << 17), locales)
            } else {
                let content = reader.u32_le()?;
                (content, reader.u32_le()?)
            };
            let mut deltas = Reader::new(reader.take(count * 4)?, WHAT);
            let mut ckeys = Reader::new(reader.take(count * 16)?, WHAT);
            let mut hashes = if nameless_allowed && content & CONTENT_NO_NAME_HASH != 0 {
                None
            } else {
                Some(Reader::new(reader.take(count * 8)?, WHAT))
            };
            if locales & locale == 0 || content & CONTENT_LOW_VIOLENCE != 0 {
                continue;
            }
            let mut id: i64 = -1;
            for _ in 0..count {
                id += 1 + i64::from(deltas.i32_le()?);
                let file = u32::try_from(id)
                    .map_err(|_| format_error(WHAT, format!("FileDataID {id} out of range")))?;
                root.files.entry(file).or_insert(ckeys.array()?);
                if let Some(hashes) = hashes.as_mut() {
                    root.names.entry(hashes.u64_le()?).or_insert(file);
                }
            }
        }
        Ok(root)
    }

    pub fn len(&self) -> usize {
        self.files.len()
    }

    pub fn is_empty(&self) -> bool {
        self.files.is_empty()
    }

    /// Every FileDataID, in order.
    pub fn file_ids(&self) -> Vec<u32> {
        let mut files: Vec<u32> = self.files.keys().copied().collect();
        files.sort_unstable();
        files
    }

    pub fn ckey(&self, file: u32) -> Option<&[u8; 16]> {
        self.files.get(&file)
    }

    /// The FileDataID of a path hash ([`super::jenkins::path_hash`]).
    pub fn file_by_hash(&self, hash: u64) -> Option<u32> {
        self.names.get(&hash).copied()
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use testresult::TestResult;

    use super::LOCALE_EN_US;
    use super::Root;

    pub(crate) struct Block {
        pub locales: u32,
        pub content: u32,
        pub files: Vec<(u32, [u8; 16], Option<u64>)>,
    }

    /// Builds a version 2 `MFST` root.
    pub(crate) fn root_file(blocks: &[Block]) -> Vec<u8> {
        let total: usize = blocks.iter().map(|block| block.files.len()).sum();
        let named: usize = blocks
            .iter()
            .flat_map(|block| &block.files)
            .filter(|file| file.2.is_some())
            .count();
        let mut out = b"TSFM".to_vec();
        for value in [24, 2, total as u32, named as u32, 0] {
            out.extend(value.to_le_bytes());
        }
        for block in blocks {
            out.extend((block.files.len() as u32).to_le_bytes());
            out.extend(block.locales.to_le_bytes());
            out.extend(block.content.to_le_bytes());
            out.extend(0u32.to_le_bytes());
            out.push(0);
            let mut previous: i64 = -1;
            for (id, _, _) in &block.files {
                out.extend(((i64::from(*id) - previous - 1) as i32).to_le_bytes());
                previous = i64::from(*id);
            }
            for (_, ckey, _) in &block.files {
                out.extend(ckey);
            }
            if block.files.iter().all(|file| file.2.is_some()) {
                for (_, _, hash) in &block.files {
                    out.extend(hash.unwrap_or_default().to_le_bytes());
                }
            }
        }
        out
    }

    #[test]
    fn reads_ids_keys_and_names_for_the_locale() -> TestResult {
        let data = root_file(&[
            Block {
                locales: 0xffff_ffff,
                content: 0,
                files: vec![(10, [1; 16], Some(0xabc)), (12, [2; 16], Some(0xdef))],
            },
            Block {
                locales: 0xffff_ffff,
                content: 0x1000_0000,
                files: vec![(20, [3; 16], None)],
            },
            Block {
                locales: 0x10,
                content: 0,
                files: vec![(30, [4; 16], Some(0x123))],
            },
        ]);
        let root = Root::parse(&data, LOCALE_EN_US)?;
        assert_eq!(root.len(), 3);
        assert_eq!(root.ckey(12), Some(&[2; 16]));
        assert_eq!(root.ckey(20), Some(&[3; 16]));
        assert_eq!(root.ckey(30), None);
        assert_eq!(root.file_by_hash(0xdef), Some(12));
        Ok(())
    }
}

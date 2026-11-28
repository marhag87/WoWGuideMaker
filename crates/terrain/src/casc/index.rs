//! Local `.idx` indexes: where each encoded file sits in the `data.NNN` archives.
//!
//! Version 7 layout: a 16-byte header (with its own size and hash in front), padded to 16
//! bytes, then the entries' size and hash, then entries of a 9-byte key prefix, a 5-byte
//! big-endian location (archive number above the low 30 bits, offset in them) and a
//! little-endian 4-byte size. Files are named `BBVVVVVVVV.idx`: bucket, then version.

use std::collections::BTreeMap;
use std::fs::read;
use std::fs::read_dir;
use std::path::Path;

use crate::Error;
use crate::Result;
use crate::bytes::Reader;
use crate::format_error;

/// Encoding keys are looked up by their first 9 bytes.
pub const KEY_LEN: usize = 9;

/// Where an encoded file is: archive `data.NNN`, offset, and size including the 30-byte
/// header in front of the BLTE data.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Location {
    pub archive: u16,
    pub offset: u32,
    pub size: u32,
}

/// An index entry: key prefix and location.
pub type Entry = ([u8; KEY_LEN], Location);

/// The entries of each of the 16 buckets, sorted by key.
#[derive(Debug, Default)]
pub struct Index {
    buckets: Vec<Vec<Entry>>,
}

/// The bucket a key's entry is in.
pub fn bucket(key: &[u8]) -> u8 {
    let folded = key.iter().take(KEY_LEN).fold(0, |acc, byte| acc ^ byte);
    (folded & 0x0f) ^ (folded >> 4)
}

/// Parses one `.idx` file.
pub fn parse(data: &[u8]) -> Result<(u8, Vec<Entry>)> {
    const WHAT: &str = ".idx";
    let mut reader = Reader::new(data, WHAT);
    let header_size = reader.u32_le()? as usize;
    let _header_hash = reader.u32_le()?;
    let start = reader.pos();
    let version = reader.u16_le()?;
    let bucket = reader.u8()?;
    let _extra = reader.u8()?;
    let size_len = reader.u8()?;
    let location_len = reader.u8()?;
    let key_len = reader.u8()?;
    let offset_bits = reader.u8()?;
    if version != 7 || size_len != 4 || location_len != 5 || usize::from(key_len) != KEY_LEN {
        return Err(format_error(
            WHAT,
            format!(
                "unsupported layout: version {version}, sizes {size_len}/{location_len}/{key_len}"
            ),
        ));
    }
    let entries_at = (start + header_size + 15) & !15;
    let mut reader = Reader::at(data, entries_at, WHAT);
    let entries_size = reader.u32_le()? as usize;
    let _entries_hash = reader.u32_le()?;
    let entry_len = KEY_LEN + 5 + 4;
    let count = entries_size / entry_len;
    let offset_mask = (1u64 << offset_bits) - 1;
    let mut entries = Vec::with_capacity(count);
    for _ in 0..count {
        let key = reader.array::<KEY_LEN>()?;
        let location = reader.uint_be(5)?;
        let size = reader.u32_le()?;
        let archive = u16::try_from(location >> offset_bits)
            .map_err(|_| format_error(WHAT, "archive number out of range"))?;
        entries.push((
            key,
            Location {
                archive,
                offset: (location & offset_mask) as u32,
                size,
            },
        ));
    }
    Ok((bucket, entries))
}

impl Index {
    /// Loads the newest index of each bucket in `data_dir` (`Data/data`).
    pub fn load(data_dir: &Path) -> Result<Self> {
        let io = |source| Error::Io {
            path: data_dir.to_owned(),
            source,
        };
        let mut newest: BTreeMap<u8, (u32, std::path::PathBuf)> = BTreeMap::new();
        for entry in read_dir(data_dir).map_err(io)? {
            let path = entry.map_err(io)?.path();
            let Some(name) = path.file_name().and_then(|name| name.to_str()) else {
                continue;
            };
            let Some(stem) = name.strip_suffix(".idx") else {
                continue;
            };
            if stem.len() != 10 {
                continue;
            }
            let (Ok(bucket), Ok(version)) = (
                u8::from_str_radix(&stem[..2], 16),
                u32::from_str_radix(&stem[2..], 16),
            ) else {
                continue;
            };
            if newest
                .get(&bucket)
                .is_none_or(|(known, _)| version > *known)
            {
                newest.insert(bucket, (version, path));
            }
        }
        let mut index = Index {
            buckets: vec![Vec::new(); 16],
        };
        for (_, path) in newest.values() {
            let data = read(path).map_err(|source| Error::Io {
                path: path.clone(),
                source,
            })?;
            let (bucket, entries) = parse(&data)?;
            index.add(bucket, entries);
        }
        Ok(index)
    }

    /// Adds one file's entries; the first entry for a key wins.
    pub fn add(&mut self, bucket: u8, mut entries: Vec<Entry>) {
        if self.buckets.len() < 16 {
            self.buckets.resize(16, Vec::new());
        }
        entries.sort_by_key(|(key, _)| *key);
        entries.dedup_by_key(|(key, _)| *key);
        self.buckets[usize::from(bucket & 0x0f)] = entries;
    }

    pub fn len(&self) -> usize {
        self.buckets.iter().map(Vec::len).sum()
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// Finds an encoding key (only its first 9 bytes are used).
    pub fn find(&self, ekey: &[u8]) -> Option<Location> {
        let prefix: [u8; KEY_LEN] = ekey.get(..KEY_LEN)?.try_into().ok()?;
        let entries = self.buckets.get(usize::from(bucket(&prefix)))?;
        entries
            .binary_search_by_key(&prefix, |(key, _)| *key)
            .ok()
            .map(|found| entries[found].1)
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use testresult::TestResult;

    use super::Index;
    use super::KEY_LEN;
    use super::Location;
    use super::bucket;
    use super::parse;

    /// Builds a version 7 `.idx` file.
    pub(crate) fn idx_file(bucket: u8, entries: &[([u8; KEY_LEN], Location)]) -> Vec<u8> {
        let mut out = Vec::new();
        out.extend(16u32.to_le_bytes());
        out.extend(0u32.to_le_bytes());
        out.extend(7u16.to_le_bytes());
        out.extend([bucket, 0, 4, 5, KEY_LEN as u8, 30]);
        out.extend(0x40_0000_0000u64.to_le_bytes());
        out.resize(0x20, 0);
        out.extend(((entries.len() * 18) as u32).to_le_bytes());
        out.extend(0u32.to_le_bytes());
        for (key, location) in entries {
            out.extend(key);
            let packed = (u64::from(location.archive) << 30) | u64::from(location.offset);
            out.extend(&packed.to_be_bytes()[3..]);
            out.extend(location.size.to_le_bytes());
        }
        out
    }

    #[test]
    fn buckets_fold_the_key() {
        assert_eq!(bucket(&[0; 9]), 0);
        assert_eq!(bucket(&[0x12, 0, 0, 0, 0, 0, 0, 0, 0, 0xff]), 0x03);
    }

    #[test]
    fn parses_and_finds_entries() -> TestResult {
        let key = [0xab, 1, 2, 3, 4, 5, 6, 7, 8];
        let location = Location {
            archive: 5,
            offset: 0x1234_5678 & 0x3fff_ffff,
            size: 999,
        };
        let data = idx_file(bucket(&key), &[(key, location)]);
        let (found_bucket, entries) = parse(&data)?;
        assert_eq!(found_bucket, bucket(&key));
        assert_eq!(entries, vec![(key, location)]);

        let mut index = Index::default();
        index.add(found_bucket, entries);
        let mut ekey = key.to_vec();
        ekey.extend([0xee; 7]);
        assert_eq!(index.find(&ekey), Some(location));
        assert_eq!(index.find(&[0; 16]), None);
        Ok(())
    }
}

//! A minimal reader for local CASC storage: the Battle.net install's `Data/` folder.
//!
//! Lookup chain: `.build.info` names the product's build config; the build config gives the
//! encoding table's encoding key and the root manifest's content key. The root maps a
//! FileDataID (or a path hash) to a content key, the encoding table maps that to an encoding
//! key, the `.idx` indexes map that to a place in a `data.NNN` archive, and the file there
//! is BLTE-encoded. Encrypted blocks aren't read; the map files we need aren't encrypted.

pub mod blte;
pub mod build_info;
pub mod encoding;
pub mod index;
pub mod jenkins;
pub mod root;

use std::fs::File;
use std::fs::read_to_string;
use std::io::Read;
use std::io::Seek;
use std::io::SeekFrom;
use std::path::Path;
use std::path::PathBuf;

use crate::Error;
use crate::Result;
use crate::bytes::hex;
use crate::format_error;
use build_info::BuildInfo;
use encoding::Encoding;
use index::Index;
use root::Root;

/// Bytes in front of each file's BLTE data in a `data.NNN` archive.
const ARCHIVE_HEADER_LEN: usize = 30;

/// An opened product in a local install.
#[derive(Debug)]
pub struct Storage {
    data_dir: PathBuf,
    pub build: BuildInfo,
    pub build_name: Option<String>,
    index: Index,
    encoding: Encoding,
    root: Root,
}

impl Storage {
    /// Opens `product` (e.g. `wowf`) in the install at `install` (the folder holding
    /// `.build.info` and `Data/`). Reads the `enUS` locale.
    pub fn open(install: &Path, product: &str) -> Result<Self> {
        let read_text =
            |path: PathBuf| read_to_string(&path).map_err(|source| Error::Io { path, source });
        let build = build_info::product(&read_text(install.join(".build.info"))?, product)?;
        let key = hex(&build.build_key);
        let config_path = install
            .join("Data/config")
            .join(&key[0..2])
            .join(&key[2..4])
            .join(&key);
        let config = build_info::build_config(&read_text(config_path)?)?;
        let data_dir = install.join("Data/data");
        let index = Index::load(&data_dir)?;
        tracing::debug!(entries = index.len(), "loaded local indexes");
        let encoding = Encoding::parse(read_archived(&data_dir, &index, &config.encoding)?)?;
        let root_ekey = encoding
            .ekey(&config.root)?
            .ok_or_else(|| Error::UnknownContentKey(hex(&config.root)))?;
        let root = Root::parse(
            &read_archived(&data_dir, &index, &root_ekey)?,
            root::LOCALE_EN_US,
        )?;
        tracing::debug!(files = root.len(), "loaded root manifest");
        Ok(Storage {
            data_dir,
            build,
            build_name: config.build_name,
            index,
            encoding,
            root,
        })
    }

    /// Reads a file by encoding key.
    pub fn read_ekey(&self, ekey: &[u8]) -> Result<Vec<u8>> {
        read_archived(&self.data_dir, &self.index, ekey)
    }

    /// Reads a file by content key.
    pub fn read_ckey(&self, ckey: &[u8]) -> Result<Vec<u8>> {
        let ekey = self
            .encoding
            .ekey(ckey)?
            .ok_or_else(|| Error::UnknownContentKey(hex(ckey)))?;
        self.read_ekey(&ekey)
    }

    /// Reads a file by FileDataID.
    pub fn read_file(&self, file: u32) -> Result<Vec<u8>> {
        let ckey = self.root.ckey(file).ok_or(Error::UnknownFile(file))?;
        self.read_ckey(ckey)
    }

    /// The FileDataID of a path, when the root still lists its name.
    pub fn file_id(&self, path: &str) -> Option<u32> {
        self.root.file_by_hash(jenkins::path_hash(path))
    }

    /// Reads a file by path.
    pub fn read_path(&self, path: &str) -> Result<Vec<u8>> {
        let file = self
            .file_id(path)
            .ok_or_else(|| Error::UnknownPath(path.to_owned()))?;
        self.read_file(file)
    }

    /// Every FileDataID in the install, in order.
    pub fn files(&self) -> Vec<u32> {
        self.root.file_ids()
    }

    /// A file's decoded size, without reading it.
    pub fn file_size(&self, file: u32) -> Result<Option<u64>> {
        match self.root.ckey(file) {
            Some(ckey) => self.encoding.size(ckey),
            None => Ok(None),
        }
    }

    pub fn has_file(&self, file: u32) -> bool {
        self.root.ckey(file).is_some()
    }

    pub fn file_count(&self) -> usize {
        self.root.len()
    }
}

/// Reads and decodes a file from the `data.NNN` archives by encoding key.
fn read_archived(data_dir: &Path, index: &Index, ekey: &[u8]) -> Result<Vec<u8>> {
    let location = index.find(ekey).ok_or_else(|| Error::NotLocal(hex(ekey)))?;
    let path = data_dir.join(format!("data.{:03}", location.archive));
    let io = |source| Error::Io {
        path: path.clone(),
        source,
    };
    let mut file = File::open(&path).map_err(io)?;
    file.seek(SeekFrom::Start(u64::from(location.offset)))
        .map_err(io)?;
    let mut data = vec![0; location.size as usize];
    file.read_exact(&mut data).map_err(io)?;
    let body = data
        .get(ARCHIVE_HEADER_LEN..)
        .ok_or_else(|| format_error("archive", "entry shorter than its header"))?;
    blte::decode(body)
}

#[cfg(test)]
mod tests {
    use std::fs::create_dir_all;
    use std::fs::remove_dir_all;
    use std::fs::write;
    use std::path::PathBuf;

    use testresult::TestResult;

    use super::Storage;
    use super::blte::tests::plain;
    use super::encoding::tests::encoding_file;
    use super::index::KEY_LEN;
    use super::index::Location;
    use super::index::bucket;
    use super::index::tests::idx_file;
    use super::jenkins::path_hash;
    use super::root::tests::Block;
    use super::root::tests::root_file;
    use crate::bytes::hex;

    /// A whole install in a temporary folder: three files in one archive.
    fn fake_install() -> TestResult<PathBuf> {
        let dir = std::env::temp_dir().join(format!("wgm-terrain-casc-{}", std::process::id()));
        let _ = remove_dir_all(&dir);
        create_dir_all(dir.join("Data/data"))?;

        let file_ckey = [0x11; 16];
        let file_ekey = [0x21; 16];
        let root_ckey = [0x12; 16];
        let root_ekey = [0x22; 16];
        let encoding_ekey = [0x23; 16];
        let root = root_file(&[Block {
            locales: 0xffff_ffff,
            content: 0,
            files: vec![(
                782_779,
                file_ckey,
                Some(path_hash("world/maps/test/test.wdt")),
            )],
        }]);
        let encoding = encoding_file(&[(file_ckey, file_ekey), (root_ckey, root_ekey)], 10);

        let mut archive = Vec::new();
        let mut entries: Vec<Vec<([u8; KEY_LEN], Location)>> = vec![Vec::new(); 16];
        for (ekey, body) in [
            (file_ekey, plain(b"MVER")),
            (root_ekey, plain(&root)),
            (encoding_ekey, plain(&encoding)),
        ] {
            let offset = archive.len() as u32;
            let mut header = ekey;
            header.reverse();
            archive.extend(header);
            archive.extend(((body.len() + 30) as u32).to_le_bytes());
            archive.extend([0; 10]);
            archive.extend(&body);
            let prefix: [u8; KEY_LEN] = ekey[..KEY_LEN].try_into()?;
            entries[usize::from(bucket(&prefix))].push((
                prefix,
                Location {
                    archive: 0,
                    offset,
                    size: archive.len() as u32 - offset,
                },
            ));
        }
        write(dir.join("Data/data/data.000"), archive)?;
        for (bucket, entries) in entries.iter().enumerate() {
            write(
                dir.join(format!("Data/data/{bucket:02x}00000001.idx")),
                idx_file(bucket as u8, entries),
            )?;
        }

        let build_key = [0x7a; 16];
        let key = hex(&build_key);
        let config_dir = dir.join("Data/config").join(&key[0..2]).join(&key[2..4]);
        create_dir_all(&config_dir)?;
        write(
            config_dir.join(&key),
            format!(
                "root = {}\nencoding = {} {}\nbuild-name = TEST\n",
                hex(&root_ckey),
                hex(&[0x99; 16]),
                hex(&encoding_ekey)
            ),
        )?;
        write(
            dir.join(".build.info"),
            format!("Build Key!HEX:16|Version!STRING:0|Product!STRING:0\n{key}|1.0|wowf\n"),
        )?;
        Ok(dir)
    }

    #[test]
    fn reads_a_file_through_the_whole_chain() -> TestResult {
        let dir = fake_install()?;
        let storage = Storage::open(&dir, "wowf")?;
        assert_eq!(storage.build_name.as_deref(), Some("TEST"));
        assert_eq!(storage.file_count(), 1);
        assert_eq!(storage.read_file(782_779)?, b"MVER");
        assert_eq!(storage.read_path("World\\Maps\\Test\\Test.wdt")?, b"MVER");
        assert!(storage.read_file(1).is_err());
        assert!(Storage::open(&dir, "wow").is_err());
        remove_dir_all(dir)?;
        Ok(())
    }
}

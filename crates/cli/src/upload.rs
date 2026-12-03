//! `wgm upload`: put a release folder (`wgm release`) where testers load it: an R2 bucket
//! (docs/distribution.md), or a folder standing in for one (`out/release/site`).
//!
//! The release's content-named files go up first (only those not there yet: a name is its
//! content), then the page, then `release.txt`, so a page never points at a file that isn't
//! there yet, and an open page learns of the release once it is all up. The files of the
//! release before stay, so a tab left open keeps working; older releases' files go. Which
//! release had which files is kept in the bucket (`releases.ron`).

use std::collections::BTreeSet;
use std::error::Error;
use std::fs;
use std::io::Write;
use std::path::Path;
use std::path::PathBuf;
use std::time::Duration;

use clap::Args;
use rusty_s3::Bucket;
use rusty_s3::Credentials;
use rusty_s3::S3Action;
use rusty_s3::UrlStyle;

use crate::release::RELEASE_FILE;

/// The files every release replaces, under the same names, checked by browsers every time.
const ENTRY_FILES: [&str; 3] = ["OpenMap-MIT.txt", "index.html", RELEASE_FILE];
/// Which release had which files, newest first.
const MANIFEST: &str = "releases.ron";
/// Releases whose files stay up: this one and the one before.
const KEEP: usize = 2;

const KEPT: &str = "public, max-age=31536000, immutable";
const CHECKED: &str = "no-cache";

#[derive(Args, Debug)]
pub struct UploadArgs {
    /// The release folder: `out/release/<id>`.
    release: PathBuf,
    /// `r2` for the bucket (`WGM_R2_ENDPOINT`, `WGM_R2_BUCKET`, `WGM_R2_ACCESS_KEY_ID` and
    /// `WGM_R2_SECRET_ACCESS_KEY` from the environment), or a folder to stand in for it.
    #[arg(long, default_value = "r2")]
    to: String,
}

/// Where releases go.
pub trait Store {
    /// Every object's name.
    fn list(&self) -> Result<BTreeSet<String>, Box<dyn Error>>;
    fn get(&self, key: &str) -> Result<Option<Vec<u8>>, Box<dyn Error>>;
    fn put(&self, key: &str, bytes: &[u8], cache: &str) -> Result<(), Box<dyn Error>>;
    fn delete(&self, key: &str) -> Result<(), Box<dyn Error>>;
}

/// A folder standing in for the bucket. It keeps no headers: a static server there serves
/// files as they are.
pub struct Folder(pub PathBuf);

impl Store for Folder {
    fn list(&self) -> Result<BTreeSet<String>, Box<dyn Error>> {
        let mut found = BTreeSet::new();
        let mut pending = vec![self.0.clone()];
        while let Some(next) = pending.pop() {
            let Ok(entries) = fs::read_dir(&next) else {
                continue;
            };
            for entry in entries {
                let path = entry?.path();
                if path.is_dir() {
                    pending.push(path);
                } else {
                    found.insert(key_of(&self.0, &path)?);
                }
            }
        }
        Ok(found)
    }

    fn get(&self, key: &str) -> Result<Option<Vec<u8>>, Box<dyn Error>> {
        match fs::read(self.0.join(key)) {
            Ok(bytes) => Ok(Some(bytes)),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(None),
            Err(error) => Err(error.into()),
        }
    }

    fn put(&self, key: &str, bytes: &[u8], _cache: &str) -> Result<(), Box<dyn Error>> {
        let path = self.0.join(key);
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent)?;
        }
        Ok(fs::write(path, bytes)?)
    }

    fn delete(&self, key: &str) -> Result<(), Box<dyn Error>> {
        let path = self.0.join(key);
        fs::remove_file(&path)?;
        // A content-named folder (`maps-<hash>/`) goes with its last file.
        if let Some(parent) = path.parent()
            && parent != self.0
            && fs::read_dir(parent)?.next().is_none()
        {
            fs::remove_dir(parent)?;
        }
        Ok(())
    }
}

/// A file's object name: its path under `root`, with `/`.
fn key_of(root: &Path, path: &Path) -> Result<String, Box<dyn Error>> {
    Ok(path
        .strip_prefix(root)?
        .components()
        .map(|part| part.as_os_str().to_string_lossy().into_owned())
        .collect::<Vec<_>>()
        .join("/"))
}

/// An R2 bucket, over its S3 API.
pub struct R2 {
    bucket: Bucket,
    credentials: Credentials,
    agent: ureq::Agent,
}

/// How long a signed request stays good.
const SIGNED_FOR: Duration = Duration::from_secs(15 * 60);

impl R2 {
    pub fn from_env() -> Result<Self, Box<dyn Error>> {
        let var = |name: &str| {
            std::env::var(name).map_err(|_| format!("{name} isn't set (docs/distribution.md)"))
        };
        let bucket = Bucket::new(
            var("WGM_R2_ENDPOINT")?.parse()?,
            UrlStyle::Path,
            var("WGM_R2_BUCKET")?,
            "auto",
        )?;
        let credentials = Credentials::new(
            var("WGM_R2_ACCESS_KEY_ID")?,
            var("WGM_R2_SECRET_ACCESS_KEY")?,
        );
        let agent = ureq::Agent::config_builder()
            .http_status_as_error(false)
            .build()
            .into();
        Ok(Self {
            bucket,
            credentials,
            agent,
        })
    }
}

fn failed(what: &str, key: &str, response: &mut ureq::http::Response<ureq::Body>) -> String {
    let body = response.body_mut().read_to_string().unwrap_or_default();
    format!("{what} {key}: HTTP {}: {body}", response.status())
}

impl Store for R2 {
    fn list(&self) -> Result<BTreeSet<String>, Box<dyn Error>> {
        let mut found = BTreeSet::new();
        let mut token: Option<String> = None;
        loop {
            let mut action = self.bucket.list_objects_v2(Some(&self.credentials));
            if let Some(token) = &token {
                action.with_continuation_token(token.clone());
            }
            let url = action.sign(SIGNED_FOR);
            let mut response = self.agent.get(url.as_str()).call()?;
            if !response.status().is_success() {
                return Err(failed("listing", "the bucket", &mut response).into());
            }
            let page = rusty_s3::actions::ListObjectsV2::parse_response(
                &response.body_mut().read_to_string()?,
            )?;
            found.extend(page.contents.into_iter().map(|object| object.key));
            match page.next_continuation_token {
                Some(next) => token = Some(next),
                None => return Ok(found),
            }
        }
    }

    fn get(&self, key: &str) -> Result<Option<Vec<u8>>, Box<dyn Error>> {
        let url = self
            .bucket
            .get_object(Some(&self.credentials), key)
            .sign(SIGNED_FOR);
        let mut response = self.agent.get(url.as_str()).call()?;
        match response.status().as_u16() {
            404 => Ok(None),
            status if (200..300).contains(&status) => Ok(Some(
                response
                    .body_mut()
                    .with_config()
                    .limit(u64::MAX)
                    .read_to_vec()?,
            )),
            _ => Err(failed("reading", key, &mut response).into()),
        }
    }

    fn put(&self, key: &str, bytes: &[u8], cache: &str) -> Result<(), Box<dyn Error>> {
        let kind = content_type(key);
        // Data and code go up compressed, which browsers undo by themselves.
        let packed = compressible(key).then(|| gzip(bytes)).transpose()?;
        let mut action = self.bucket.put_object(Some(&self.credentials), key);
        let headers = action.headers_mut();
        headers.insert("cache-control", cache.to_owned());
        headers.insert("content-type", kind.to_owned());
        if packed.is_some() {
            headers.insert("content-encoding", "gzip");
        }
        let url = action.sign(SIGNED_FOR);
        let mut request = self
            .agent
            .put(url.as_str())
            .header("cache-control", cache)
            .header("content-type", kind);
        if packed.is_some() {
            request = request.header("content-encoding", "gzip");
        }
        let mut response = request.send(packed.as_deref().unwrap_or(bytes))?;
        if !response.status().is_success() {
            return Err(failed("uploading", key, &mut response).into());
        }
        Ok(())
    }

    fn delete(&self, key: &str) -> Result<(), Box<dyn Error>> {
        let url = self
            .bucket
            .delete_object(Some(&self.credentials), key)
            .sign(SIGNED_FOR);
        let mut response = self.agent.delete(url.as_str()).call()?;
        if !response.status().is_success() {
            return Err(failed("deleting", key, &mut response).into());
        }
        Ok(())
    }
}

fn content_type(key: &str) -> &'static str {
    match key.rsplit_once('.').map(|(_, extension)| extension) {
        Some("html") => "text/html; charset=utf-8",
        Some("js") => "text/javascript",
        Some("wasm") => "application/wasm",
        Some("css") => "text/css",
        Some("json") => "application/json",
        Some("cbor") => "application/cbor",
        Some("jpg") => "image/jpeg",
        Some("png") => "image/png",
        Some("zip") => "application/zip",
        Some("txt" | "ron") => "text/plain; charset=utf-8",
        _ => "application/octet-stream",
    }
}

/// Files worth sending gzipped: the datasets above all (82 MB to about 39).
fn compressible(key: &str) -> bool {
    matches!(
        key.rsplit_once('.').map(|(_, extension)| extension),
        Some("cbor" | "wasm" | "js" | "css" | "json")
    )
}

fn gzip(bytes: &[u8]) -> Result<Vec<u8>, Box<dyn Error>> {
    let mut encoder = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::best());
    encoder.write_all(bytes)?;
    Ok(encoder.finish()?)
}

/// Which release had which files, newest first.
type Manifest = Vec<(String, BTreeSet<String>)>;

/// Upload the release in `folder` (named by its id) to `store`.
pub fn upload(folder: &Path, store: &dyn Store) -> Result<(), Box<dyn Error>> {
    let id = fs::read_to_string(folder.join(RELEASE_FILE))?
        .trim()
        .to_owned();
    let files = Folder(folder.to_path_buf()).list()?;
    let present = store.list()?;
    let content: Vec<&String> = files
        .iter()
        .filter(|key| !ENTRY_FILES.contains(&key.as_str()))
        .collect();
    let new: Vec<&&String> = content
        .iter()
        .filter(|key| !present.contains(**key))
        .collect();
    println!(
        "release {id}: {} files, {} new, {} there already",
        files.len(),
        new.len(),
        content.len() - new.len()
    );
    let mut small = 0;
    for key in &new {
        let bytes = fs::read(folder.join(key.as_str()))?;
        // The big ones by name; the map images and the like as a count.
        if bytes.len() >= 1_000_000 {
            println!("  {key} ({:.1} MB)", bytes.len() as f64 / 1e6);
        } else {
            small += 1;
        }
        store.put(key, &bytes, KEPT)?;
    }
    if small > 0 {
        println!("  and {small} smaller files");
    }
    // The page once everything it asks for is up; release.txt last.
    for key in ENTRY_FILES {
        store.put(key, &fs::read(folder.join(key))?, CHECKED)?;
    }

    let mut releases: Manifest = match store.get(MANIFEST)? {
        Some(bytes) => ron::from_str(&String::from_utf8(bytes)?)?,
        None => Vec::new(),
    };
    releases.retain(|(release, _)| *release != id);
    releases.insert(0, (id.clone(), files));
    let gone: Vec<(String, BTreeSet<String>)> = releases.split_off(KEEP.min(releases.len()));
    let kept: BTreeSet<&String> = releases.iter().flat_map(|(_, files)| files).collect();
    let mut deleted = 0;
    for key in gone.iter().flat_map(|(_, files)| files) {
        if !kept.contains(key) && !ENTRY_FILES.contains(&key.as_str()) && present.contains(key) {
            store.delete(key)?;
            deleted += 1;
        }
    }
    store.put(
        MANIFEST,
        ron::ser::to_string_pretty(&releases, ron::ser::PrettyConfig::default())?.as_bytes(),
        CHECKED,
    )?;
    println!(
        "up: release {id}{}; {deleted} files of older releases deleted",
        releases
            .get(1)
            .map(|(before, _)| format!(", and {before}'s files kept"))
            .unwrap_or_default()
    );
    Ok(())
}

pub fn run(args: UploadArgs) -> Result<(), Box<dyn Error>> {
    if args.to == "r2" {
        upload(&args.release, &R2::from_env()?)
    } else {
        upload(&args.release, &Folder(PathBuf::from(&args.to)))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use testresult::TestResult;

    /// A fresh folder under the system's temporary one.
    fn scratch(name: &str) -> Result<PathBuf, Box<dyn Error>> {
        let path = std::env::temp_dir().join(format!("wgm-upload-{name}-{}", std::process::id()));
        if path.exists() {
            fs::remove_dir_all(&path)?;
        }
        fs::create_dir_all(&path)?;
        Ok(path)
    }

    /// A release folder: `id`, the entry files, and `files` (shared content keeps its name).
    fn release(root: &Path, id: &str, files: &[&str]) -> Result<PathBuf, Box<dyn Error>> {
        let folder = root.join(id);
        fs::create_dir_all(&folder)?;
        fs::write(folder.join(RELEASE_FILE), format!("{id}\n"))?;
        fs::write(folder.join("index.html"), id)?;
        fs::write(folder.join("OpenMap-MIT.txt"), "MIT")?;
        for file in files {
            let path = folder.join(file);
            if let Some(parent) = path.parent() {
                fs::create_dir_all(parent)?;
            }
            fs::write(path, file)?;
        }
        Ok(folder)
    }

    #[test]
    fn releases_keep_the_one_before_and_drop_older_ones() -> TestResult {
        let root = scratch("releases")?;
        let site = Folder(root.join("site"));
        let a = release(
            &root,
            "aaaaaaaaaaaa",
            &["dataset-1.cbor", "worker-a.js", "maps-1/1411.jpg"],
        )?;
        let b = release(
            &root,
            "bbbbbbbbbbbb",
            &["dataset-1.cbor", "worker-b.js", "maps-2/1411.jpg"],
        )?;
        let c = release(
            &root,
            "cccccccccccc",
            &["dataset-2.cbor", "worker-c.js", "maps-2/1411.jpg"],
        )?;
        upload(&a, &site)?;
        upload(&b, &site)?;
        // A tab on release a still finds its files.
        let after_b = site.list()?;
        assert!(after_b.contains("worker-a.js") && after_b.contains("maps-1/1411.jpg"));
        assert_eq!(
            fs::read_to_string(root.join("site").join(RELEASE_FILE))?,
            "bbbbbbbbbbbb\n"
        );
        upload(&c, &site)?;
        let after_c = site.list()?;
        // a's own files are gone; what b or c use stays.
        assert!(!after_c.contains("worker-a.js"));
        assert!(!after_c.contains("maps-1/1411.jpg"));
        assert!(!root.join("site").join("maps-1").exists());
        for kept in [
            "worker-b.js",
            "worker-c.js",
            "dataset-1.cbor",
            "dataset-2.cbor",
            "maps-2/1411.jpg",
            "index.html",
            MANIFEST,
        ] {
            assert!(after_c.contains(kept), "{kept} missing: {after_c:?}");
        }
        assert_eq!(
            fs::read_to_string(root.join("site").join("index.html"))?,
            "cccccccccccc"
        );
        // Uploading the same release again changes nothing.
        upload(&c, &site)?;
        assert_eq!(site.list()?, after_c);
        fs::remove_dir_all(&root)?;
        Ok(())
    }

    #[test]
    fn files_get_their_types_and_data_goes_compressed() {
        assert_eq!(content_type("web-1.wasm"), "application/wasm");
        assert_eq!(content_type("index.html"), "text/html; charset=utf-8");
        assert_eq!(content_type("maps-2/1411.jpg"), "image/jpeg");
        assert_eq!(content_type("favicon-3.png"), "image/png");
        assert!(compressible("dataset-1.cbor"));
        assert!(!compressible("maps-2/1411.jpg"));
        assert!(!compressible("WoWGuideMaker-v1-1.zip"));
    }
}

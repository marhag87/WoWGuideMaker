//! `wgm release`: the web app as a folder ready to upload (docs/distribution.md).
//!
//! Every file the page fetches is named by its content, and the page is built knowing those
//! names (`WGM_RELEASE_ID`, `WGM_DATASET_FILE`, …: see `crates/web/build.rs`), so a page only
//! ever loads its own files, whatever a static host or a browser's cache serves under other
//! names. `release.txt` names the release, for the page to offer a reload when a newer one is
//! out. The addon goes along as a zip named with its version and content.

use std::error::Error;
use std::fs;
use std::path::Path;
use std::path::PathBuf;
use std::process::Command;

use clap::Args;

/// The web app's data, written by `wgm web-data`.
const WEB_DATA: &str = "crates/web/data";
/// The player's addon, shipped with the release.
const ADDON: &str = "addon/WoWGuideMaker";
/// The addon's folder name inside its zip, which players unpack into `Interface/AddOns`.
const ADDON_NAME: &str = "WoWGuideMaker";

#[derive(Args, Debug)]
pub struct ReleaseArgs {
    /// Where the release folder goes: `<out>/<release id>/`.
    #[arg(long, default_value = "out/release")]
    out: PathBuf,
    /// Build from uncommitted changes too (the page then shows the commit with a `+`).
    #[arg(long)]
    allow_dirty: bool,
}

/// What a release is made of, named by content.
#[derive(Debug, Clone, PartialEq)]
pub struct Names {
    pub id: String,
    pub dataset: String,
    pub page: String,
    pub maps: String,
    pub addon: String,
    pub addon_version: String,
}

/// FNV-1a: enough to tell versions apart, no dependency (as `crates/web/build.rs`).
pub(crate) fn fnv(hash: u64, bytes: &[u8]) -> u64 {
    bytes.iter().fold(hash, |hash, byte| {
        (hash ^ u64::from(*byte)).wrapping_mul(0x0100_0000_01b3)
    })
}

pub(crate) const FNV_START: u64 = 0xcbf2_9ce4_8422_2325;

/// The hash of named contents, in the order given: each name, then its bytes.
fn hash_of<'a>(parts: impl IntoIterator<Item = (&'a str, &'a [u8])>) -> u64 {
    parts.into_iter().fold(FNV_START, |hash, (name, bytes)| {
        let hash = fnv(hash, name.as_bytes());
        let hash = fnv(hash, &(bytes.len() as u64).to_le_bytes());
        fnv(hash, bytes)
    })
}

/// Files: each path (relative, with `/`) and its bytes.
type Files = Vec<(String, Vec<u8>)>;

/// Every file under `folder`, as (path relative to it with `/`, bytes), sorted by path.
fn read_tree(folder: &Path) -> Result<Files, Box<dyn Error>> {
    let mut found = Vec::new();
    let mut pending = vec![folder.to_path_buf()];
    while let Some(next) = pending.pop() {
        for entry in fs::read_dir(&next)? {
            let path = entry?.path();
            if path.is_dir() {
                pending.push(path);
            } else {
                let relative = path
                    .strip_prefix(folder)?
                    .components()
                    .map(|part| part.as_os_str().to_string_lossy().into_owned())
                    .collect::<Vec<_>>()
                    .join("/");
                found.push((relative, fs::read(&path)?));
            }
        }
    }
    found.sort_by(|a, b| a.0.cmp(&b.0));
    Ok(found)
}

/// `## Version: 3` from a TOC file.
fn toc_version(toc: &str) -> Option<String> {
    toc.lines().find_map(|line| {
        line.strip_prefix("## Version:")
            .map(|version| version.trim().to_owned())
    })
}

/// The release's names: each file's from its content, the release's from all of them and the
/// code (`commit`, plus `changes`: the uncommitted diff, when building from one).
pub fn names(
    commit: &str,
    changes: &[u8],
    dataset: &[u8],
    page: &[u8],
    maps: &[(String, Vec<u8>)],
    addon: &[(String, Vec<u8>)],
    addon_version: &str,
) -> Names {
    let hex = |hash: u64| format!("{hash:016x}");
    let dataset_hash = hash_of([("dataset", dataset)]);
    let page_hash = hash_of([("page", page)]);
    let maps_hash = hash_of(maps.iter().map(|(name, bytes)| (name.as_str(), &bytes[..])));
    let addon_hash = hash_of(
        addon
            .iter()
            .map(|(name, bytes)| (name.as_str(), &bytes[..])),
    );
    let id = hash_of([
        ("commit", commit.as_bytes()),
        ("changes", changes),
        ("dataset", &dataset_hash.to_le_bytes()[..]),
        ("page", &page_hash.to_le_bytes()[..]),
        ("maps", &maps_hash.to_le_bytes()[..]),
        ("addon", &addon_hash.to_le_bytes()[..]),
    ]);
    let addon_id = format!("{:08x}", addon_hash & 0xffff_ffff);
    Names {
        id: format!("{:012x}", id & 0xffff_ffff_ffff),
        dataset: format!("dataset-{}.cbor", hex(dataset_hash)),
        page: format!("page-{}.cbor", hex(page_hash)),
        maps: format!("maps-{}", hex(maps_hash)),
        addon: format!("{ADDON_NAME}-v{addon_version}-{addon_id}.zip"),
        addon_version: format!("{addon_version}+{addon_id}"),
    }
}

fn git(args: &[&str]) -> Result<Vec<u8>, Box<dyn Error>> {
    let output = Command::new("git").args(args).output()?;
    if !output.status.success() {
        return Err(format!("git {} failed", args.join(" ")).into());
    }
    Ok(output.stdout)
}

pub fn run(args: ReleaseArgs) -> Result<(), Box<dyn Error>> {
    let data = Path::new(WEB_DATA);
    let dataset = fs::read(data.join("dataset.cbor"))
        .map_err(|error| format!("{WEB_DATA}/dataset.cbor: {error} (run wgm web-data first)"))?;
    let page = fs::read(data.join("page.cbor"))
        .map_err(|error| format!("{WEB_DATA}/page.cbor: {error} (run wgm web-data first)"))?;
    let maps = read_tree(&data.join("maps"))?;
    let addon = read_tree(Path::new(ADDON))?
        .into_iter()
        .filter(|(name, _)| name.ends_with(".lua") || name.ends_with(".toc"))
        .collect::<Vec<_>>();
    let toc = addon
        .iter()
        .find(|(name, _)| name.ends_with(".toc"))
        .ok_or("the addon has no .toc")?;
    let addon_version = toc_version(&String::from_utf8_lossy(&toc.1))
        .ok_or("the addon's .toc has no ## Version")?;

    let commit = String::from_utf8(git(&["rev-parse", "--short", "HEAD"])?)?
        .trim()
        .to_owned();
    let changes = git(&["diff", "HEAD"])?;
    if !changes.is_empty() && !args.allow_dirty {
        return Err(
            "uncommitted changes: commit first, or pass --allow-dirty to release them".into(),
        );
    }
    let names = names(
        &commit,
        &changes,
        &dataset,
        &page,
        &maps,
        &addon,
        &addon_version,
    );
    let stage = std::path::absolute(args.out.join(&names.id))?;
    println!("release {} from {commit}", names.id);

    // The page and its worker, built knowing the release's names. Trunk empties its folder
    // first, so the rest goes in after.
    let status = Command::new("trunk")
        .args(["build", "--release", "--dist"])
        .arg(&stage)
        .current_dir("crates/web")
        // Trunk refuses NO_COLOR=1, which some terminals set.
        .env_remove("NO_COLOR")
        .env("WGM_RELEASE_ID", &names.id)
        .env("WGM_DATASET_FILE", &names.dataset)
        .env("WGM_PAGE_FILE", &names.page)
        .env("WGM_MAPS_DIR", &names.maps)
        .env("WGM_ADDON_FILE", &names.addon)
        .env("WGM_ADDON_VERSION", &names.addon_version)
        .status()?;
    if !status.success() {
        return Err("trunk build failed".into());
    }
    let rename = |from: &str, to: &str| -> Result<(), Box<dyn Error>> {
        fs::rename(stage.join(from), stage.join(to))
            .map_err(|error| format!("renaming {from} to {to}: {error}").into())
    };
    rename("dataset.cbor", &names.dataset)?;
    rename("page.cbor", &names.page)?;
    rename("maps", &names.maps)?;
    rename("worker.js", &format!("worker-{}.js", names.id))?;
    rename("worker_bg.wasm", &format!("worker-{}_bg.wasm", names.id))?;
    // The addon as players install it: its folder in the zip, its version stamped with the
    // release's (`+<content>`), which its character strings carry for the page to compare.
    let stamped: Vec<(String, Vec<u8>)> = addon
        .iter()
        .map(|(name, bytes)| {
            let bytes = if name.ends_with(".toc") {
                String::from_utf8_lossy(bytes)
                    .replace(
                        &format!("## Version: {addon_version}"),
                        &format!("## Version: {}", names.addon_version),
                    )
                    .into_bytes()
            } else {
                bytes.clone()
            };
            (format!("{ADDON_NAME}/{name}"), bytes)
        })
        .collect();
    fs::write(stage.join(&names.addon), export::zip::stored(&stamped))?;
    fs::write(stage.join(RELEASE_FILE), format!("{}\n", names.id))?;

    let files = read_tree(&stage)?;
    let bytes: usize = files.iter().map(|(_, bytes)| bytes.len()).sum();
    println!(
        "{} files, {:.1} MB, in {}",
        files.len(),
        bytes as f64 / 1e6,
        stage.display()
    );
    Ok(())
}

/// Names the current release, for pages to compare with their own (`web::planning`).
pub const RELEASE_FILE: &str = "release.txt";

#[cfg(test)]
mod tests {
    use super::*;

    fn sample(dataset: &[u8], commit: &str) -> Names {
        let maps = vec![("1411.jpg".to_owned(), vec![1, 2, 3])];
        let addon = vec![("WoWGuideMaker.toc".to_owned(), b"## Version: 1\n".to_vec())];
        names(commit, b"", dataset, b"page", &maps, &addon, "1")
    }

    #[test]
    fn files_are_named_by_their_content() {
        let a = sample(b"one", "abc1234");
        let b = sample(b"two", "abc1234");
        // A new dataset: its own name, and a new release, but the same page data and maps.
        assert_ne!(a.dataset, b.dataset);
        assert_ne!(a.id, b.id);
        assert_eq!(a.page, b.page);
        assert_eq!(a.maps, b.maps);
        // The same inputs make the same names.
        assert_eq!(a, sample(b"one", "abc1234"));
        // New code alone is a new release with the same data files.
        let c = sample(b"one", "def5678");
        assert_ne!(a.id, c.id);
        assert_eq!(a.dataset, c.dataset);
        assert_eq!(a.id.len(), 12);
        assert!(a.dataset.starts_with("dataset-") && a.dataset.ends_with(".cbor"));
        assert!(a.addon.starts_with("WoWGuideMaker-v1-") && a.addon.ends_with(".zip"));
        assert!(a.addon_version.starts_with("1+"));
    }

    #[test]
    fn versions_come_from_the_toc() {
        assert_eq!(
            toc_version("## Title: X\n## Version: 3\n").as_deref(),
            Some("3")
        );
        assert_eq!(toc_version("## Title: X\n"), None);
    }
}

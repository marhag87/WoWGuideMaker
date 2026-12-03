//! Stamps the build:
//!
//! - `WGM_BUILD`: the git commit, so the page and the guides it makes say which version they
//!   are. A `+` marks changes not committed yet.
//! - `WGM_BUILD_ID`: a hash of the sources the page and its worker are built from. The worker
//!   is started as `worker.js?v=<id>`, so a browser never runs a cached worker from another
//!   build (its messages would not fit the page's).
//! - `WGM_DATASET_HASH`, `WGM_PAGE_DATASET_HASH`, `WGM_MAPS_HASH`: hashes of the worker's
//!   dataset, the page's and the zone map list, fetched with them for the same reason.
//!
//! A release (`wgm release`) also passes in `WGM_RELEASE_ID` and the names it gives the files
//! (`WGM_DATASET_FILE`, `WGM_PAGE_FILE`, `WGM_MAPS_DIR`), which the page then fetches instead.

use std::fs;
use std::path::Path;
use std::path::PathBuf;
use std::process::Command;

/// The crates the page is built from.
const SOURCES: [&str; 7] = [
    "src",
    "../model/src",
    "../travel/src",
    "../sim/src",
    "../planner/src",
    "../export/src",
    "../exchange/src",
];

fn git(args: &[&str]) -> Option<String> {
    let output = Command::new("git").args(args).output().ok()?;
    output
        .status
        .success()
        .then(|| String::from_utf8_lossy(&output.stdout).trim().to_owned())
}

/// FNV-1a: enough to tell versions apart, no dependency.
fn fnv(hash: u64, bytes: &[u8]) -> u64 {
    bytes.iter().fold(hash, |hash, byte| {
        (hash ^ u64::from(*byte)).wrapping_mul(0x0100_0000_01b3)
    })
}

const FNV_START: u64 = 0xcbf2_9ce4_8422_2325;

fn file_hash(path: &str) -> String {
    fs::read(path).map_or_else(
        |_| "none".to_owned(),
        |bytes| format!("{:016x}", fnv(FNV_START, &bytes)),
    )
}

/// Every file under `folder`, sorted, so the hash doesn't depend on directory order.
fn files(folder: &Path, out: &mut Vec<PathBuf>) {
    let Ok(entries) = fs::read_dir(folder) else {
        return;
    };
    for entry in entries.filter_map(Result::ok) {
        let path = entry.path();
        if path.is_dir() {
            files(&path, out);
        } else {
            out.push(path);
        }
    }
}

fn main() {
    let commit = git(&["rev-parse", "--short", "HEAD"]).unwrap_or_else(|| "unknown".to_owned());
    let changed = git(&["status", "--porcelain", "--untracked-files=no"])
        .is_some_and(|status| !status.is_empty());
    let build = if changed {
        format!("{commit}+")
    } else {
        commit
    };
    println!("cargo:rustc-env=WGM_BUILD={build}");

    let mut sources = Vec::new();
    for folder in SOURCES {
        files(Path::new(folder), &mut sources);
    }
    sources.sort();
    let id = sources.iter().fold(FNV_START, |hash, path| {
        let hash = fnv(hash, path.to_string_lossy().as_bytes());
        fnv(hash, &fs::read(path).unwrap_or_default())
    });
    println!("cargo:rustc-env=WGM_BUILD_ID={id:016x}");

    println!(
        "cargo:rustc-env=WGM_DATASET_HASH={}",
        file_hash("data/dataset.cbor")
    );
    println!("cargo:rerun-if-changed=data/dataset.cbor");
    println!(
        "cargo:rustc-env=WGM_PAGE_DATASET_HASH={}",
        file_hash("data/page.cbor")
    );
    println!("cargo:rerun-if-changed=data/page.cbor");
    // The map lists change whenever the art does (`wgm web-data` rewrites both): the zones'
    // list, and the continents', whose files are named by their content.
    println!(
        "cargo:rustc-env=WGM_MAPS_HASH={}",
        file_hash("data/maps/maps.json") + &file_hash("data/maps/continents.json")
    );
    println!("cargo:rerun-if-changed=data/maps/maps.json");
    println!("cargo:rerun-if-changed=data/maps/continents.json");
    // A release's names for the files (`wgm release`).
    for name in [
        "WGM_RELEASE_ID",
        "WGM_DATASET_FILE",
        "WGM_PAGE_FILE",
        "WGM_MAPS_DIR",
        "WGM_ADDON_FILE",
        "WGM_ADDON_VERSION",
    ] {
        println!("cargo:rerun-if-env-changed={name}");
    }
    // A new commit, or code changed in the crates the page is built from.
    for path in [
        "../../.git/HEAD",
        "../../.git/index",
        "../../.git/refs/heads",
    ]
    .into_iter()
    .chain(SOURCES)
    {
        println!("cargo:rerun-if-changed={path}");
    }
}

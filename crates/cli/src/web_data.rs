//! `wgm web-data`: the dataset in the compact form the web app loads (CBOR), and optionally
//! the zone map images its guide map draws under the route.
//!
//! Two files: `dataset.cbor` for the planning worker, and `page.cbor` next to it for the
//! page, without the navigation graphs. The page only shows settings (dungeons, quest names),
//! and decoding the graphs (most of the 82 MB) held up its dungeon list for 1.5 s.

use std::collections::BTreeMap;
use std::collections::BTreeSet;
use std::error::Error;
use std::fs::create_dir_all;
use std::fs::read_dir;
use std::fs::remove_file;
use std::fs::write;
use std::io::Cursor;
use std::path::Path;
use std::path::PathBuf;

use clap::Args;
use image::codecs::jpeg::JpegEncoder;
use model::Dataset;
use model::UiMapId;

use crate::simulate;

/// JPEG quality for zone maps: about a tenth of the PNG's size, no visible loss at map zoom.
const JPEG_QUALITY: u8 = 82;

#[derive(Debug, Args)]
pub struct WebDataArgs {
    /// Dataset from `wgm import --out` (RON).
    #[arg(long)]
    dataset: PathBuf,
    /// Where to write it, usually `crates/web/data/dataset.cbor` (not committed: it is
    /// derived from QuestieDB). The page's copy goes next to it as `page.cbor`.
    #[arg(long, default_value = "crates/web/data/dataset.cbor")]
    out: PathBuf,
    /// A folder of zone map images, `Zone_<area id>_<Zone_Name>_<InternalName>.png`, each the
    /// zone map's frame (1002 × 668). They are matched to the dataset's zone maps by name and
    /// written as JPEG to `maps/` next to the dataset, with `maps/maps.json` listing them. Not
    /// committed: the art is Blizzard's.
    #[arg(long)]
    maps: Option<PathBuf>,
    /// Keep the dataset's navigation graphs. Left out by default: Kalimdor's alone is 27 MB,
    /// and fitting them to the web is pathfinding step 6 (docs/pathfinding.md).
    #[arg(long)]
    navigation: bool,
}

pub fn run(args: WebDataArgs) -> Result<(), Box<dyn Error>> {
    let mut dataset = simulate::load_dataset(&args.dataset)?;
    if !args.navigation {
        dataset.navigation.clear();
    }
    let mut bytes = Vec::new();
    ciborium::into_writer(&dataset, &mut bytes)?;
    let folder = args.out.parent().unwrap_or(Path::new("."));
    create_dir_all(folder)?;
    write(&args.out, &bytes)?;
    println!(
        "wrote {} ({:.1} MB)",
        args.out.display(),
        bytes.len() as f64 / 1_000_000.0
    );
    // The page's copy: the same without the navigation graphs, which only planning needs.
    let page = folder.join(PAGE_FILE);
    let page_bytes = if dataset.navigation.is_empty() {
        bytes
    } else {
        dataset.navigation.clear();
        let mut light = Vec::new();
        ciborium::into_writer(&dataset, &mut light)?;
        light
    };
    write(&page, &page_bytes)?;
    println!(
        "wrote {} ({:.1} MB)",
        page.display(),
        page_bytes.len() as f64 / 1_000_000.0
    );
    let maps = folder.join("maps");
    create_dir_all(&maps)?;
    match &args.maps {
        Some(images) => write_maps(&dataset, images, &maps)?,
        // The web build copies the folder, so it must exist; no list means no map art.
        None if !maps.join("maps.json").exists() => write(maps.join("maps.json"), "[]")?,
        None => {}
    }
    Ok(())
}

/// The page's dataset file, next to the worker's.
const PAGE_FILE: &str = "page.cbor";

/// A zone name as file names and the dataset both can spell it: "Un'Goro Crater" and
/// "UnGoro_Crater" are both `ungorocrater`.
pub(crate) fn key(name: &str) -> String {
    name.chars()
        .filter(char::is_ascii_alphanumeric)
        .map(|c| c.to_ascii_lowercase())
        .collect()
}

/// The zone name in `Zone_<area id>_<Zone_Name>_<InternalName>.png`.
pub(crate) fn zone_name(file: &str) -> Option<String> {
    let stem = file.strip_suffix(".png")?.strip_prefix("Zone_")?;
    let parts: Vec<&str> = stem.split('_').collect();
    (parts.len() >= 3).then(|| parts[1..parts.len() - 1].join(" "))
}

fn write_maps(dataset: &Dataset, images: &Path, out: &Path) -> Result<(), Box<dyn Error>> {
    // Every dataset zone map by name; several maps can share one (Zephras Isle).
    let mut zones: BTreeMap<String, Vec<UiMapId>> = BTreeMap::new();
    for zone in dataset.zones.values() {
        zones.entry(key(&zone.name)).or_default().push(zone.id);
    }
    // Start over: the folder is generated.
    for entry in read_dir(out)?.filter_map(Result::ok) {
        if entry.path().extension().is_some_and(|ext| ext == "jpg") {
            remove_file(entry.path())?;
        }
    }
    let mut files: Vec<PathBuf> = read_dir(images)?
        .filter_map(Result::ok)
        .map(|entry| entry.path())
        .collect();
    files.sort();
    let mut written = BTreeSet::new();
    let mut unused = Vec::new();
    let mut total = 0;
    for file in files {
        let Some(name) = file
            .file_name()
            .and_then(|name| name.to_str())
            .and_then(zone_name)
        else {
            continue;
        };
        let Some(ids) = zones.get(&key(&name)) else {
            unused.push(name);
            continue;
        };
        let picture = image::open(&file)?.to_rgb8();
        let mut jpeg = Vec::new();
        JpegEncoder::new_with_quality(&mut Cursor::new(&mut jpeg), JPEG_QUALITY)
            .encode_image(&picture)?;
        for id in ids {
            write(out.join(format!("{}.jpg", id.0)), &jpeg)?;
            total += jpeg.len();
            written.insert(*id);
        }
    }
    let list: Vec<String> = written.iter().map(|id| id.0.to_string()).collect();
    write(out.join("maps.json"), format!("[{}]", list.join(",")))?;
    println!(
        "wrote {} zone maps to {} ({:.1} MB)",
        written.len(),
        out.display(),
        total as f64 / 1_000_000.0
    );
    if !unused.is_empty() {
        println!(
            "images for zones the dataset has no map for: {}",
            unused.join(", ")
        );
    }
    let missing: Vec<&str> = dataset
        .zones
        .values()
        .filter(|zone| !written.contains(&zone.id))
        .map(|zone| zone.name.as_str())
        .collect();
    if !missing.is_empty() {
        println!("zone maps without an image: {}", missing.join(", "));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_from_files() {
        assert_eq!(
            zone_name("Zone_215_Mulgore_Mulgore.png").as_deref(),
            Some("Mulgore")
        );
        assert_eq!(
            zone_name("Zone_12_Elwynn_Forest_ElwynnForest.png").as_deref(),
            Some("Elwynn Forest")
        );
        assert_eq!(zone_name("notes.txt"), None);
        assert_eq!(key("Un'Goro Crater"), key("UnGoro Crater"));
    }
}

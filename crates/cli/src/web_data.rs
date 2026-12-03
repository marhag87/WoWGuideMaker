//! `wgm web-data`: the dataset in the compact form the web app loads (CBOR), and optionally
//! the map art its guide map draws under the route: each zone's map, and continents' maps
//! merged by hand from `wgm stitch-maps`' files; and the page's icon, the game's.
//!
//! Two files: `dataset.cbor` for the planning worker, and `page.cbor` next to it for the
//! page, without the navigation graphs. The page only shows settings (dungeons, quest names),
//! and decoding the graphs (most of the 82 MB) held up its dungeon list for 1.5 s.

use std::collections::BTreeMap;
use std::collections::BTreeSet;
use std::error::Error;
use std::fs::create_dir_all;
use std::fs::read;
use std::fs::read_dir;
use std::fs::read_to_string;
use std::fs::remove_file;
use std::fs::write;
use std::io::Cursor;
use std::path::Path;
use std::path::PathBuf;

use clap::Args;
use image::ImageFormat;
use image::Rgb;
use image::RgbImage;
use image::RgbaImage;
use image::codecs::jpeg::JpegEncoder;
use image::imageops::FilterType;
use image::imageops::crop_imm;
use image::imageops::resize;
use model::Dataset;
use model::UiMapId;
use serde::Serialize;
use terrain::casc::Storage;

use crate::blp;
use crate::psd;
use crate::release::FNV_START;
use crate::release::fnv;
use crate::simulate;
use crate::stitch_maps::Canvas;

/// JPEG quality for zone maps: about a tenth of the PNG's size, no visible loss at map zoom.
const JPEG_QUALITY: u8 = 82;

/// The game's icon on the addon's minimap button (`addon/WoWGuideMaker/WoWGuideMaker.lua`), a
/// spyglass: the page's icon too (the player: "Can we make the addon icon also be the website
/// favicon?").
const ICON: &str = "Interface/Icons/INV_Misc_Spyglass_03.blp";

/// The page's icon, next to the dataset; `crates/web/index.html` links it.
const ICON_FILE: &str = "favicon.png";

/// The page's icon's size, in pixels a side.
const ICON_SIZE: u32 = 64;

/// The guide map's background under art (`.map.with-art svg` in `crates/web/style.css`): a
/// continent map's transparent parts are filled with it, so its edges fade into the map's.
const MAP_BACKGROUND: [u8; 3] = [0x1b, 0x1a, 0x16];

#[derive(Debug, Args)]
pub struct WebDataArgs {
    /// Dataset from `wgm import --out` (RON). Left out, the datasets there are kept and only
    /// map art is written (`--continent`; `--maps` needs the dataset's zones).
    #[arg(long)]
    dataset: Option<PathBuf>,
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
    /// A continent's map merged by hand from `wgm stitch-maps`' file: the PSD saved again (its
    /// merged image is read) or an image exported from the whole canvas, with stitch-maps'
    /// `<name>.ron` beside it saying where it lies. Written as JPEG to
    /// `maps/continent-<map id>-<hash>.jpg` and listed in `maps/continents.json`; the guide map
    /// draws it under everything on that continent instead of the zones' art. Once per
    /// continent; left out, the continent maps already there are kept.
    #[arg(long)]
    continent: Vec<PathBuf>,
    /// Keep the dataset's navigation graphs. Left out by default: Kalimdor's alone is 27 MB,
    /// and fitting them to the web is pathfinding step 6 (docs/pathfinding.md).
    #[arg(long)]
    navigation: bool,
    /// The Battle.net install (the folder with `.build.info`), to cut the page's icon from:
    /// the game's own on the addon's minimap button, written as `favicon.png` next to the
    /// dataset. Not committed: the art is Blizzard's. Left out, the icon already there is kept
    /// (a blank one where there's none, as the web build needs the file).
    #[arg(long)]
    client: Option<PathBuf>,
    /// The product in that install.
    #[arg(long, default_value = "wowf")]
    product: String,
}

pub fn run(args: WebDataArgs) -> Result<(), Box<dyn Error>> {
    let folder = args.out.parent().unwrap_or(Path::new("."));
    let maps = folder.join("maps");
    create_dir_all(&maps)?;
    match &args.dataset {
        Some(dataset) => write_datasets(&args, dataset, &maps)?,
        None if args.maps.is_some() => return Err("--maps needs --dataset".into()),
        None => {}
    }
    if !maps.join("maps.json").exists() {
        // The web build copies the folder, so it must exist; no list means no map art.
        write(maps.join("maps.json"), "[]")?;
    }
    if !args.continent.is_empty() {
        write_continents(&args.continent, &maps)?;
    } else if !maps.join(CONTINENTS_FILE).exists() {
        write(maps.join(CONTINENTS_FILE), "[]")?;
    }
    let icon = folder.join(ICON_FILE);
    match &args.client {
        Some(client) => write_icon(client, &args.product, &icon)?,
        None if !icon.exists() => write(&icon, png(&RgbaImage::new(1, 1))?)?,
        None => {}
    }
    Ok(())
}

/// The page's icon: the game's ([`ICON`]), its frame trimmed as the addon's button trims it
/// (`SetTexCoord(0.05, 0.95, 0.05, 0.95)`), at [`ICON_SIZE`] pixels a side.
fn write_icon(client: &Path, product: &str, out: &Path) -> Result<(), Box<dyn Error>> {
    let storage = Storage::open(client, product)?;
    let data = storage
        .read_path(ICON)
        .map_err(|error| format!("{ICON}: {error}"))?;
    let icon = blp::decode(&data).map_err(|error| format!("{ICON}: {error}"))?;
    let (width, height) = icon.dimensions();
    let (left, top) = (width / 20, height / 20);
    let trimmed = crop_imm(&icon, left, top, width - 2 * left, height - 2 * top).to_image();
    let sized = resize(&trimmed, ICON_SIZE, ICON_SIZE, FilterType::Lanczos3);
    let bytes = png(&sized)?;
    write(out, &bytes)?;
    println!(
        "wrote {} (the game's {width} × {height} icon, {} bytes)",
        out.display(),
        bytes.len()
    );
    Ok(())
}

/// An image as PNG.
fn png(image: &RgbaImage) -> Result<Vec<u8>, Box<dyn Error>> {
    let mut bytes = Vec::new();
    image.write_to(&mut Cursor::new(&mut bytes), ImageFormat::Png)?;
    Ok(bytes)
}

/// The worker's dataset and the page's, and the zone maps when asked for.
fn write_datasets(args: &WebDataArgs, path: &Path, maps: &Path) -> Result<(), Box<dyn Error>> {
    let mut dataset = simulate::load_dataset(path)?;
    if !args.navigation {
        dataset.navigation.clear();
    }
    let mut bytes = Vec::new();
    ciborium::into_writer(&dataset, &mut bytes)?;
    let folder = args.out.parent().unwrap_or(Path::new("."));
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
    if let Some(images) = &args.maps {
        write_maps(&dataset, images, maps)?;
    }
    Ok(())
}

/// The list of continent maps, next to `maps.json`.
const CONTINENTS_FILE: &str = "continents.json";

/// A continent's map as the page reads it from [`CONTINENTS_FILE`]: its file, and where it
/// lies as a zone map's corners are given.
#[derive(Debug, Serialize)]
struct ContinentArt {
    map: u16,
    file: String,
    origin: [f32; 2],
    right: [f32; 2],
    down: [f32; 2],
}

/// Write the continent maps given, replacing those there, and their list.
fn write_continents(paths: &[PathBuf], out: &Path) -> Result<(), Box<dyn Error>> {
    for entry in read_dir(out)?.filter_map(Result::ok) {
        let name = entry.file_name();
        if name
            .to_str()
            .is_some_and(|name| name.starts_with("continent-") && name.ends_with(".jpg"))
        {
            remove_file(entry.path())?;
        }
    }
    let mut list: Vec<ContinentArt> = Vec::new();
    for path in paths {
        let placement = path.with_extension("ron");
        let text = read_to_string(&placement)
            .map_err(|error| format!("{}: {error}", placement.display()))?;
        let canvas: Canvas =
            ron::from_str(&text).map_err(|error| format!("{}: {error}", placement.display()))?;
        let image = if path
            .extension()
            .is_some_and(|extension| extension.eq_ignore_ascii_case("psd"))
        {
            psd::read_merged(&read(path)?)
        } else {
            image::open(path)
                .map(|image| image.to_rgba8())
                .map_err(|error| error.to_string())
        }
        .map_err(|error| format!("{}: {error}", path.display()))?;
        let (width, height) = image.dimensions();
        if !same_shape((width, height), (canvas.width, canvas.height)) {
            return Err(format!(
                "{} is {width} × {height}, not the shape of the canvas ({} × {}): export the \
                 whole canvas, uncropped, or it won't line up",
                path.display(),
                canvas.width,
                canvas.height
            )
            .into());
        }
        if list.iter().any(|art| art.map == canvas.map) {
            return Err(format!("two maps given for {}", canvas.name).into());
        }
        let mut jpeg = Vec::new();
        JpegEncoder::new_with_quality(&mut Cursor::new(&mut jpeg), JPEG_QUALITY)
            .encode_image(&flatten(&image, MAP_BACKGROUND))?;
        let file = format!(
            "continent-{}-{:08x}.jpg",
            canvas.map,
            fnv(FNV_START, &jpeg) as u32
        );
        write(out.join(&file), &jpeg)?;
        println!(
            "wrote {} ({width} × {height}, {:.1} MB) for {}",
            out.join(&file).display(),
            jpeg.len() as f64 / 1_000_000.0,
            canvas.name
        );
        list.push(ContinentArt {
            map: canvas.map,
            file,
            origin: canvas.origin,
            right: canvas.right,
            down: canvas.down,
        });
    }
    list.sort_by_key(|art| art.map);
    write(out.join(CONTINENTS_FILE), serde_json::to_string(&list)?)?;
    Ok(())
}

/// Whether an image has the canvas's shape (resized evenly), to half a percent.
fn same_shape(image: (u32, u32), canvas: (u32, u32)) -> bool {
    let shape = |(width, height): (u32, u32)| f64::from(width) / f64::from(height.max(1));
    (shape(image) / shape(canvas) - 1.0).abs() <= 0.005
}

/// The image over a plain background.
fn flatten(image: &RgbaImage, background: [u8; 3]) -> RgbImage {
    RgbImage::from_fn(image.width(), image.height(), |x, y| {
        let pixel = image.get_pixel(x, y).0;
        let alpha = u32::from(pixel[3]);
        Rgb(std::array::from_fn(|channel| {
            let mixed =
                u32::from(pixel[channel]) * alpha + u32::from(background[channel]) * (255 - alpha);
            ((mixed + 127) / 255) as u8
        }))
    })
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
    // Start over: the folder is generated. Only the zone maps (`<UiMap id>.jpg`): the
    // continent maps stay.
    for entry in read_dir(out)?.filter_map(Result::ok) {
        let path = entry.path();
        let zone_map = path.extension().is_some_and(|ext| ext == "jpg")
            && path
                .file_stem()
                .and_then(|stem| stem.to_str())
                .is_some_and(|stem| stem.parse::<u32>().is_ok());
        if zone_map {
            remove_file(path)?;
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
    fn continent_maps_keep_the_canvas_shape() {
        assert!(same_shape((4137, 6692), (4137, 6692)));
        assert!(same_shape((2068, 3346), (4137, 6692)));
        assert!(!same_shape((4137, 6000), (4137, 6692)));
    }

    #[test]
    fn transparent_parts_take_the_background() {
        let mut image = RgbaImage::from_pixel(3, 1, image::Rgba([200, 100, 50, 255]));
        image.put_pixel(1, 0, image::Rgba([200, 100, 50, 0]));
        image.put_pixel(2, 0, image::Rgba([200, 100, 50, 128]));
        let flat = flatten(&image, [0, 0, 100]);
        assert_eq!(flat.get_pixel(0, 0).0, [200, 100, 50]);
        assert_eq!(flat.get_pixel(1, 0).0, [0, 0, 100]);
        assert_eq!(flat.get_pixel(2, 0).0, [100, 50, 75]);
    }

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

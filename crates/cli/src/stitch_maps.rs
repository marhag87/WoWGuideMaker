//! `wgm stitch-maps`: every zone's map art laid out where the zone is in the world, one
//! layered Photoshop file per continent, for merging by hand into one continent map (fading
//! the zones' edges into each other in Photopea, then exporting one image).
//!
//! Each zone map is a layer of its own, named after the zone, scaled from its 1002 × 668 art to
//! one common scale (pixels per yard) and placed on its map rectangle. Larger zones lie lower,
//! so cities sit on top of the zones around them. Next to each file go a preview of all the
//! layers merged as they lie (JPEG) and the world rectangle the canvas covers (RON, with a
//! zone's `origin`, `right` and `down`), for placing the finished image on the web map.
//!
//! The art is Blizzard's (docs/data-sources.md#zone-map-art): the files stay in the ignored
//! `out/` folder.

use std::collections::BTreeMap;
use std::error::Error;
use std::fs::File;
use std::fs::create_dir_all;
use std::fs::metadata;
use std::fs::read_dir;
use std::fs::write;
use std::io::BufWriter;
use std::io::Cursor;
use std::io::Write;
use std::path::Path;
use std::path::PathBuf;

use clap::Args;
use image::Rgb;
use image::RgbImage;
use image::RgbaImage;
use image::codecs::jpeg::JpegEncoder;
use image::imageops::FilterType;
use image::imageops::resize;
use model::MapId;
use model::Zone;
use serde::Deserialize;
use serde::Serialize;

use crate::psd;
use crate::psd::Layer;
use crate::simulate;
use crate::web_data::key;
use crate::web_data::zone_name;

/// Pixels per yard: about the Eastern Kingdoms zones' own (half of them have more), and half
/// again Kalimdor's, whose zones are larger (The Barrens' art has 0.1). Kalimdor comes to
/// 4137 × 6692.
const DEFAULT_SCALE: f32 = 0.3;

/// JPEG quality of the merged previews.
const PREVIEW_QUALITY: u8 = 85;

#[derive(Debug, Args)]
pub struct StitchMapsArgs {
    /// Dataset from `wgm import --out` (RON): where each zone map lies in the world.
    #[arg(long)]
    dataset: PathBuf,
    /// The zone map images, `Zone_<area id>_<Zone_Name>_<InternalName>.png`, matched to the
    /// dataset's zone maps by name as `wgm web-data --maps` does.
    #[arg(long, default_value = "zones")]
    maps: PathBuf,
    /// Folder for `<continent>.psd`, `<continent>.jpg` (the preview) and `<continent>.ron`
    /// (where the canvas lies). Keep it out of git: the art is Blizzard's.
    #[arg(long, default_value = "out/continents")]
    out: PathBuf,
    /// Pixels per yard on every continent.
    #[arg(long, default_value_t = DEFAULT_SCALE)]
    scale: f32,
    /// Leave the layers' positions unlocked. By default each is locked, so a stray drag with
    /// the move tool can't shift a zone off its place.
    #[arg(long)]
    unlocked: bool,
    /// Replace PSDs already in the folder. Without it the command stops rather than write over
    /// a file that may hold merging done by hand.
    #[arg(long)]
    overwrite: bool,
}

/// Where a continent's canvas lies in the world, as a zone map's is given: the world
/// positions (yards) of its corners (0, 0), (1, 0) and (0, 1). A finished image placed with
/// these lines up with the zones however it is resized, as long as it is not cropped.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub(crate) struct Canvas {
    pub(crate) map: u16,
    pub(crate) name: String,
    pub(crate) width: u32,
    pub(crate) height: u32,
    /// Pixels per yard.
    pub(crate) scale: f32,
    pub(crate) origin: [f32; 2],
    pub(crate) right: [f32; 2],
    pub(crate) down: [f32; 2],
}

/// A zone map's rectangle on a canvas, in pixels.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Rect {
    pub(crate) left: i32,
    pub(crate) top: i32,
    pub(crate) width: u32,
    pub(crate) height: u32,
}

/// Every continent's zone maps with their art, matched by name as `wgm web-data --maps` does;
/// zone maps sharing an image and a map (Zephras Isle's two) are drawn once. Also the names
/// of images for zones the dataset has no map for.
pub(crate) type ArtByContinent<'a> = BTreeMap<MapId, Vec<(&'a Zone, PathBuf)>>;

pub(crate) fn art_by_continent<'a>(
    zones: impl Iterator<Item = &'a Zone>,
    maps: &Path,
) -> Result<(ArtByContinent<'a>, Vec<String>), Box<dyn Error>> {
    let mut by_name: BTreeMap<String, Vec<&Zone>> = BTreeMap::new();
    for zone in zones {
        by_name.entry(key(&zone.name)).or_default().push(zone);
    }
    let mut files: Vec<PathBuf> = read_dir(maps)
        .map_err(|error| format!("{}: {error}", maps.display()))?
        .filter_map(Result::ok)
        .map(|entry| entry.path())
        .collect();
    files.sort();
    let mut continents: ArtByContinent = BTreeMap::new();
    let mut unused = Vec::new();
    for file in files {
        let Some(name) = file
            .file_name()
            .and_then(|name| name.to_str())
            .and_then(zone_name)
        else {
            continue;
        };
        let Some(zones) = by_name.get(&key(&name)) else {
            unused.push(name);
            continue;
        };
        let mut maps: Vec<MapId> = Vec::new();
        for zone in zones {
            if !maps.contains(&zone.map) {
                maps.push(zone.map);
                continents
                    .entry(zone.map)
                    .or_default()
                    .push((zone, file.clone()));
            }
        }
    }
    Ok((continents, unused))
}

pub fn run(args: StitchMapsArgs) -> Result<(), Box<dyn Error>> {
    if !args.scale.is_finite() || args.scale <= 0.0 {
        return Err("--scale must be above 0".into());
    }
    let dataset = simulate::load_dataset(&args.dataset)?;
    let (continents, unused) = art_by_continent(dataset.zones.values(), &args.maps)?;
    // Before anything is written: never over a file that may hold merging done by hand.
    let existing: Vec<String> = continents
        .iter()
        .filter(|(_, zones)| zones.len() >= 2)
        .map(|(map, _)| {
            args.out
                .join(format!("{}.psd", slug(&continent_name(*map))))
        })
        .filter(|path| path.exists())
        .map(|path| path.display().to_string())
        .collect();
    if !existing.is_empty() && !args.overwrite {
        return Err(format!(
            "already there, and may hold merging done by hand: {}. Move them away first, or \
             pass --overwrite to replace them",
            existing.join(" and ")
        )
        .into());
    }
    create_dir_all(&args.out)?;
    for (map, zones) in &continents {
        let name = continent_name(*map);
        if zones.len() < 2 {
            println!("{name}: one zone map, nothing to stitch");
            continue;
        }
        let list: Vec<&Zone> = zones.iter().map(|(zone, _)| *zone).collect();
        let canvas = canvas(*map, &name, &list, args.scale, 0.0);
        if canvas.width > psd::MAX_SIDE || canvas.height > psd::MAX_SIDE {
            return Err(format!(
                "{name} would be {} × {} pixels, more than a PSD holds ({}): use a smaller --scale",
                canvas.width,
                canvas.height,
                psd::MAX_SIDE
            )
            .into());
        }
        let mut layers = Vec::new();
        for (zone, file) in zones {
            let rect = place(zone, &canvas);
            let art = image::open(file)
                .map_err(|error| format!("{}: {error}", file.display()))?
                .to_rgba8();
            layers.push(Layer {
                name: zone.name.clone(),
                left: rect.left,
                top: rect.top,
                image: resize(&art, rect.width, rect.height, FilterType::Lanczos3),
                visible: true,
                locked: !args.unlocked,
            });
        }
        // Bottom to top: larger zones first, so cities lie on top of the zones around them.
        layers.sort_by(|a, b| {
            let area =
                |layer: &Layer| u64::from(layer.image.width()) * u64::from(layer.image.height());
            area(b).cmp(&area(a)).then_with(|| a.name.cmp(&b.name))
        });
        let composite = merge(canvas.width, canvas.height, &layers);
        let stem = slug(&name);
        let path = args.out.join(format!("{stem}.psd"));
        let mut out = BufWriter::new(File::create(&path)?);
        psd::write(&mut out, &layers, &composite)?;
        out.flush()?;
        drop(out);
        let mut jpeg = Vec::new();
        JpegEncoder::new_with_quality(&mut Cursor::new(&mut jpeg), PREVIEW_QUALITY)
            .encode_image(&composite)?;
        write(args.out.join(format!("{stem}.jpg")), &jpeg)?;
        let placement = ron::ser::to_string_pretty(&canvas, ron::ser::PrettyConfig::default())?;
        write(args.out.join(format!("{stem}.ron")), placement + "\n")?;
        println!(
            "{name}: {} × {} pixels, {} zone layers, {} ({:.0} MB)",
            canvas.width,
            canvas.height,
            layers.len(),
            path.display(),
            metadata(&path)?.len() as f64 / 1_000_000.0
        );
    }
    if !unused.is_empty() {
        println!(
            "images for zones the dataset has no map for: {}",
            unused.join(", ")
        );
    }
    let placed: Vec<&Zone> = continents
        .values()
        .flatten()
        .map(|(zone, _)| *zone)
        .collect();
    let missing: Vec<&str> = dataset
        .zones
        .values()
        .filter(|zone| {
            !placed
                .iter()
                .any(|other| other.map == zone.map && key(&other.name) == key(&zone.name))
        })
        .map(|zone| zone.name.as_str())
        .collect();
    if !missing.is_empty() {
        println!("zone maps without an image: {}", missing.join(", "));
    }
    Ok(())
}

pub(crate) fn continent_name(map: MapId) -> String {
    match map.0 {
        0 => "Eastern Kingdoms".into(),
        1 => "Kalimdor".into(),
        2991 => "Zephras".into(),
        id => format!("Map {id}"),
    }
}

/// "Eastern Kingdoms" → "eastern-kingdoms".
pub(crate) fn slug(name: &str) -> String {
    name.split_whitespace()
        .map(str::to_lowercase)
        .collect::<Vec<_>>()
        .join("-")
}

/// The canvas around all of `zones` and `margin` yards past them, at `scale` pixels per yard.
/// World x grows to the north and y to the west, so the canvas's top left corner is the
/// zones' largest x and y.
pub(crate) fn canvas(map: MapId, name: &str, zones: &[&Zone], scale: f32, margin: f32) -> Canvas {
    let scale_wide = f64::from(scale);
    let margin = f64::from(margin);
    let north = zones
        .iter()
        .map(|zone| f64::from(zone.origin[0]))
        .fold(f64::MIN, f64::max)
        + margin;
    let west = zones
        .iter()
        .map(|zone| f64::from(zone.origin[1]))
        .fold(f64::MIN, f64::max)
        + margin;
    let south = zones
        .iter()
        .map(|zone| f64::from(zone.down[0]))
        .fold(f64::MAX, f64::min)
        - margin;
    let east = zones
        .iter()
        .map(|zone| f64::from(zone.right[1]))
        .fold(f64::MAX, f64::min)
        - margin;
    let width = ((west - east) * scale_wide).ceil().max(1.0) as u32;
    let height = ((north - south) * scale_wide).ceil().max(1.0) as u32;
    Canvas {
        map: map.0,
        name: name.to_string(),
        width,
        height,
        scale,
        origin: [north as f32, west as f32],
        right: [north as f32, (west - f64::from(width) / scale_wide) as f32],
        down: [(north - f64::from(height) / scale_wide) as f32, west as f32],
    }
}

/// A zone map's rectangle on the canvas. Edges are rounded on their own, so zones that meet
/// in the world meet on the canvas too.
pub(crate) fn place(zone: &Zone, canvas: &Canvas) -> Rect {
    let scale = f64::from(canvas.scale);
    let across = |y: f32| ((f64::from(canvas.origin[1]) - f64::from(y)) * scale).round() as i32;
    let down = |x: f32| ((f64::from(canvas.origin[0]) - f64::from(x)) * scale).round() as i32;
    let (left, right) = (across(zone.origin[1]), across(zone.right[1]));
    let (top, bottom) = (down(zone.origin[0]), down(zone.down[0]));
    Rect {
        left,
        top,
        width: u32::try_from(right - left).unwrap_or(0).max(1),
        height: u32::try_from(bottom - top).unwrap_or(0).max(1),
    }
}

/// The layers merged as they lie, bottom to top, over black.
fn merge(width: u32, height: u32, layers: &[Layer]) -> RgbImage {
    let mut composite = RgbImage::from_pixel(width, height, Rgb([0, 0, 0]));
    for layer in layers {
        blend(&mut composite, &layer.image, layer.left, layer.top);
    }
    composite
}

fn blend(composite: &mut RgbImage, image: &RgbaImage, left: i32, top: i32) {
    let (width, height) = composite.dimensions();
    for (x, y, pixel) in image.enumerate_pixels() {
        let (Ok(cx), Ok(cy)) = (
            u32::try_from(left + x as i32),
            u32::try_from(top + y as i32),
        ) else {
            continue;
        };
        if cx >= width || cy >= height {
            continue;
        }
        let alpha = u32::from(pixel.0[3]);
        let below = composite.get_pixel_mut(cx, cy);
        for channel in 0..3 {
            let mixed =
                u32::from(pixel.0[channel]) * alpha + u32::from(below.0[channel]) * (255 - alpha);
            below.0[channel] = ((mixed + 127) / 255) as u8;
        }
    }
}

#[cfg(test)]
mod tests {
    use image::Rgba;
    use model::UiMapId;

    use super::*;

    /// A zone map `width` × `height` yards with its top left (north west) corner at world
    /// (`x`, `y`).
    fn zone(name: &str, x: f32, y: f32, width: f32, height: f32) -> Zone {
        Zone {
            id: UiMapId(1),
            name: name.into(),
            map: MapId(1),
            origin: [x, y],
            right: [x, y - width],
            down: [x - height, y],
        }
    }

    #[test]
    fn zones_lie_where_they_are_in_the_world() {
        // Two zones side by side and a small one inside the first.
        let west = zone("West", 1000.0, 500.0, 300.0, 200.0);
        let east = zone("East", 950.0, 200.0, 400.0, 250.0);
        let city = zone("City", 900.0, 400.0, 50.0, 30.0);
        let zones = [&west, &east, &city];
        let canvas = canvas(MapId(1), "Test", &zones, 0.5, 0.0);
        // 500 to -200 across (700 yards), 1000 to 700 down (300 yards).
        assert_eq!((canvas.width, canvas.height), (350, 150));
        assert_eq!(canvas.origin, [1000.0, 500.0]);
        assert_eq!(canvas.right, [1000.0, -200.0]);
        assert_eq!(canvas.down, [700.0, 500.0]);
        let rect = |left, top, width, height| Rect {
            left,
            top,
            width,
            height,
        };
        assert_eq!(place(&west, &canvas), rect(0, 0, 150, 100));
        assert_eq!(place(&east, &canvas), rect(150, 25, 200, 125));
        assert_eq!(place(&city, &canvas), rect(50, 50, 25, 15));
        // Every point on the canvas maps back to the world through the canvas's corners,
        // the way a zone map's percentages do.
        let world = |px: f32, py: f32| {
            [
                canvas.origin[0] + (canvas.down[0] - canvas.origin[0]) * py / canvas.height as f32,
                canvas.origin[1] + (canvas.right[1] - canvas.origin[1]) * px / canvas.width as f32,
            ]
        };
        assert_eq!(world(150.0, 25.0), [950.0, 200.0]);
    }

    #[test]
    fn a_margin_widens_the_canvas_on_every_side() {
        let west = zone("West", 1000.0, 500.0, 300.0, 200.0);
        let east = zone("East", 950.0, 200.0, 400.0, 250.0);
        let canvas = canvas(MapId(1), "Test", &[&west, &east], 0.5, 100.0);
        assert_eq!((canvas.width, canvas.height), (450, 250));
        assert_eq!(canvas.origin, [1100.0, 600.0]);
        assert_eq!(canvas.down, [600.0, 600.0]);
        assert_eq!(
            place(&west, &canvas),
            Rect {
                left: 50,
                top: 50,
                width: 150,
                height: 100,
            }
        );
    }

    #[test]
    fn layers_merge_over_each_other() {
        let below = Layer {
            name: "Below".into(),
            left: 0,
            top: 0,
            image: RgbaImage::from_pixel(2, 2, Rgba([200, 0, 0, 255])),
            visible: true,
            locked: true,
        };
        let above = Layer {
            name: "Above".into(),
            left: 1,
            top: -1,
            image: RgbaImage::from_pixel(3, 2, Rgba([0, 0, 255, 128])),
            visible: true,
            locked: true,
        };
        let merged = merge(3, 2, &[below, above]);
        assert_eq!(merged.get_pixel(0, 0).0, [200, 0, 0]);
        assert_eq!(merged.get_pixel(1, 0).0, [100, 0, 128]);
        assert_eq!(merged.get_pixel(2, 0).0, [0, 0, 128]);
        assert_eq!(merged.get_pixel(0, 1).0, [200, 0, 0]);
        assert_eq!(merged.get_pixel(1, 1).0, [200, 0, 0]);
    }

    #[test]
    fn continents_get_file_names() {
        assert_eq!(slug(&continent_name(MapId(0))), "eastern-kingdoms");
        assert_eq!(slug(&continent_name(MapId(1))), "kalimdor");
        assert_eq!(slug(&continent_name(MapId(9))), "map-9");
    }
}

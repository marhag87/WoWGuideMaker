//! `wgm openmap-tiles`: the OpenMap addon's world map, painted as its map draws it from afar,
//! one image per continent with the `.ron` that places it, for trying it on the web map as a
//! continent map (`wgm web-data --continent out/openmap/kalimdor.png`). A closed trial: our own
//! composed maps (`wgm compose-maps`) are the hosted ones, and this stays local.
//!
//! OpenMap bakes every zone's map onto the world map with the edges blended and the gaps between
//! zones painted (`Media/Textures/Forever/MapZones/<i>_<j>.blp`, laid out in
//! `Data/Forever/ZoneArt.lua`): tiles of 512 pixels at 16 pixels a world map unit, of which the
//! middle 510 cover the tile's place and the edge pixel on each side repeats its neighbours'.
//! Tile (i, j) lies at `i` and `j` times 510 / 16 units across and down the world map's art
//! (1002 × 668 units). The tiles hold neither the sea nor the cities, which OpenMap draws
//! around them, so this paints those the same way (`Map/Stitch.lua`):
//!
//! - under the tiles, the sea: its colour as the world and continent maps paint it
//!   (`MapSeaField`), mottled paper (`MapSeaDark`, `MapSeaLight`) and Blizzard's wave strokes
//!   along the coasts (`MapHatch` through `MapCoast`); then the continent's land as a smooth
//!   colour field (`MapLand`), the zone maps' blank paper on land no zone covers (`MapPaper`
//!   through `MapGapLand`, `ns.MapGaps`), each zone's own map (`zones/`) on that land without
//!   its banner for a city (`MapBannerHole`), and each city OpenMap cuts out of its zone
//!   (`ns.MapCityCuts`) as its own map cut down to the city (`MapCityMask`): they show only
//!   where the tiles leave a hole, as round Orgrimmar, whose map rectangle they leave out;
//! - over them, the zones' name banners for the cities (`ns.MapBanners`), which OpenMap cuts
//!   out of the zones' art to draw at every zoom.
//!
//! The art is Blizzard's, put together by OpenMap's tools, with Santiago Reyes's paintings of
//! the gaps: the files stay in the ignored `out/` folder and are never hosted
//! (docs/data-sources.md#continent-maps).

use std::collections::BTreeMap;
use std::collections::BTreeSet;
use std::error::Error;
use std::fs::create_dir_all;
use std::fs::metadata;
use std::fs::read;
use std::fs::read_dir;
use std::fs::read_to_string;
use std::fs::write;
use std::path::Path;
use std::path::PathBuf;

use ciborium::Value;
use clap::Args;
use image::Rgb;
use image::RgbImage;
use image::RgbaImage;
use image::imageops::replace;
use importer::lua_literal;
use importer::questie::lua;
use model::Zone;

use crate::blp;
use crate::simulate;
use crate::stitch_maps::Canvas;
use crate::stitch_maps::continent_name;
use crate::stitch_maps::slug;
use crate::web_data::key;
use crate::web_data::zone_name;

/// Every classic map's art, the world map's (uiMap 947) included, in its own units.
const ART: [f64; 2] = [1002.0, 668.0];

/// OpenMap's sea where no map paints one, out to the image's edges (Stitch.lua's `SEA`).
const SEA: [f32; 3] = [0.50 * 255.0, 0.49 * 255.0, 0.41 * 255.0];

/// The sea paper's tile, in continent art pixels of the Eastern Kingdoms' map, whose scale it
/// takes on every continent (`SEA_TILE`, `ns.ClientMaps.seaScale or 1415`).
const SEA_TILE: f64 = 128.0;

/// The wave strokes' tile, in its continent's art pixels, and their strength (`HATCH_W`,
/// `HATCH_H`, `HATCH_ALPHA`).
const HATCH: [f64; 2] = [34.0, 84.0];
const HATCH_ALPHA: f32 = 0.6;

/// Land no zone paints: its colour field tinted toward the zone art's parchment and greyed
/// (`LAND_TINT`, `LAND_DESAT`).
const LAND_TINT: [f32; 3] = [0.96, 0.92, 0.84];
const LAND_DESATURATION: f32 = 0.25;

/// How far in from each side a zone's map fades in under the tiles, in its art's pixels: just
/// past the edge, where some have a line round them.
const ZONE_EDGE: f64 = 12.0;

/// The gaps' paper, twice, at sizes and offsets that never line up: its size (times the
/// paper's), offset (tiles) and strength (`PAPER_LAYERS`).
const PAPER_LAYERS: [[f64; 3]; 2] = [[1.0, 0.0, 1.0], [2.618, 0.41, 0.5]];

/// Where the world map and a continent's own map lie on the continent.
#[derive(Debug, Clone, Copy, PartialEq)]
struct WorldMap {
    map: u16,
    /// The continent's own map (uiMap).
    continent: u32,
    /// Yards the world map's whole width and height span, and the world y and x of its top left
    /// corner.
    width: f64,
    height: f64,
    left: f64,
    top: f64,
    /// The continent map's corners: its north and west, south and east edges (world x, y).
    corners: [f64; 4],
}

/// The classic clients' world map on each continent, as HereBeDragons (Questie's copy) has it.
/// The dump's map 947 agrees: its corner (0, 0) is Kalimdor's (14824.53, 8723.96), (0, 1)
/// Kalimdor's (-15091.57, 8723.96) and (1, 0) the Eastern Kingdoms' (9894.93, -12087.49).
/// Kalimdor lies on the world map's left half, the Eastern Kingdoms on its right. The continent
/// maps' corners are the dump's (maps 1414 and 1415).
const WORLD_MAPS: [WorldMap; 2] = [
    WorldMap {
        map: 1,
        continent: 1414,
        width: 44878.66,
        height: 29916.10,
        left: 8723.96,
        top: 14824.53,
        corners: [12799.9, 17066.6, -11733.3, -19733.2],
    },
    WorldMap {
        map: 0,
        continent: 1415,
        width: 44688.53,
        height: 29795.11,
        left: 32601.04,
        top: 9894.93,
        corners: [7466.6, 16000.0, -16000.0, -19199.9],
    },
];

/// A rectangle on the world map's art, in its units.
#[derive(Debug, Clone, Copy, PartialEq)]
struct Rect {
    left: f64,
    top: f64,
    width: f64,
    height: f64,
}

impl WorldMap {
    /// The world map units across and down at a world position (yards).
    fn across(&self, y: f64) -> f64 {
        (self.left - y) / self.width * ART[0]
    }

    fn down(&self, x: f64) -> f64 {
        (self.top - x) / self.height * ART[1]
    }

    /// A map's rectangle from its north and west, south and east edges.
    fn rect(&self, [north, west, south, east]: [f64; 4]) -> Rect {
        let (left, top) = (self.across(west), self.down(north));
        Rect {
            left,
            top,
            width: self.across(east) - left,
            height: self.down(south) - top,
        }
    }

    /// A zone map's rectangle.
    fn zone(&self, zone: &Zone) -> Rect {
        self.rect([
            f64::from(zone.origin[0]),
            f64::from(zone.origin[1]),
            f64::from(zone.down[0]),
            f64::from(zone.right[1]),
        ])
    }
}

#[derive(Debug, Args)]
pub struct OpenMapTilesArgs {
    /// The OpenMap addon's folder (`Interface/AddOns/OpenMap`).
    #[arg(long)]
    openmap: PathBuf,
    /// Dataset from `wgm import --out` (RON): where the cities' maps lie.
    #[arg(long)]
    dataset: PathBuf,
    /// The zone map images (`Zone_<area id>_<Zone_Name>_<InternalName>.png`), for the cities'
    /// own maps.
    #[arg(long, default_value = "zones")]
    maps: PathBuf,
    /// Folder for `<continent>.png` and `<continent>.ron` (where the image lies). Keep it out
    /// of git: the art is Blizzard's.
    #[arg(long, default_value = "out/openmap")]
    out: PathBuf,
}

/// The tiles' layout, from `Data/Forever/ZoneArt.lua`.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Layout {
    /// Pixels a world map unit.
    px: u32,
    /// A tile's pixels.
    size: u32,
    /// The pixels of a tile that cover its place.
    step: u32,
    /// Every tile's column and row.
    tiles: Vec<(u32, u32)>,
}

/// The cities OpenMap draws over the zones, from `Data/Forever/Banners.lua`.
#[derive(Debug, Clone, Default, PartialEq)]
struct Cities {
    /// Cities whose own map is drawn cut down to the city (`MapCityMask/<city>`).
    cut: BTreeSet<u32>,
    /// A zone's name banner for a city (`MapBanner/<city>`), by city.
    banners: BTreeMap<u32, Banner>,
}

/// Land no zone map covers, from `Data/Forever/Gaps.lua`: squares of `tile` units from each
/// continent map's top left corner, with a mask of the land in each
/// (`MapGapLand/<continent>_<column>_<row>`), and the paper laid on it, `paper` units a tile.
#[derive(Debug, Clone, Default, PartialEq)]
struct Gaps {
    tile: f64,
    paper: f64,
    squares: BTreeMap<u32, Vec<(i64, i64)>>,
}

/// Where a zone's banner for a city lies, in the zone's art pixels.
#[derive(Debug, Clone, Copy, PartialEq)]
struct Banner {
    zone: u32,
    x: f64,
    y: f64,
    width: f64,
    height: f64,
}

pub fn run(args: OpenMapTilesArgs) -> Result<(), Box<dyn Error>> {
    let lua_file = |name: &str| -> Result<String, String> {
        let path = args.openmap.join("Data/Forever").join(name);
        read_to_string(&path).map_err(|error| format!("{}: {error}", path.display()))
    };
    let layout = read_layout(&lua_file("ZoneArt.lua")?)?;
    let cities = read_cities(&lua_file("Banners.lua")?)?;
    let gaps = read_gaps(&lua_file("Gaps.lua")?)?;
    let dataset = simulate::load_dataset(&args.dataset)?;
    let zones: BTreeMap<u32, &Zone> = dataset
        .zones
        .values()
        .map(|zone| (zone.id.0, zone))
        .collect();
    let textures = args.openmap.join("Media/Textures/Forever");
    let texture = |name: &str| -> Result<RgbaImage, String> {
        let path = textures.join(name);
        Ok(image::open(&path)
            .map_err(|error| format!("{}: {error}", path.display()))?
            .to_rgba8())
    };
    let shared = Shared {
        world_field: texture("MapSeaField/947.tga")?,
        dark: texture("MapSeaDark.tga")?,
        light: texture("MapSeaLight.tga")?,
        hatch: texture("MapHatch.tga")?,
        feather: texture("MapFeatherWide.tga")?,
        paper: texture("MapPaper.tga")?,
        paper_size: gaps.paper,
        // The sea paper's tile, in world map units: the Eastern Kingdoms' art pixels.
        sea_tile: SEA_TILE * WORLD_MAPS[1].rect(WORLD_MAPS[1].corners).width / ART[0],
    };
    let folder = textures.join("MapZones");
    create_dir_all(&args.out)?;
    for world in &WORLD_MAPS {
        let tiles: Vec<(u32, u32)> = layout
            .tiles
            .iter()
            .copied()
            .filter(|&(column, _)| continent_of(&layout, column) == world.map)
            .collect();
        let name = continent_name(model::MapId(world.map));
        if tiles.is_empty() {
            println!("{name}: no tiles");
            continue;
        }
        let (baked, canvas) = stitch(&layout, &tiles, world, &name, |column, row| {
            let path = folder.join(format!("{column}_{row}.blp"));
            let data = read(&path).map_err(|error| format!("{}: {error}", path.display()))?;
            blp::decode(&data).map_err(|error| format!("{}: {error}", path.display()))
        })?;
        let id = world.continent;
        let mut gap_land = BTreeMap::new();
        for &(column, row) in gaps.squares.get(&id).into_iter().flatten() {
            gap_land.insert(
                (column, row),
                texture(&format!("MapGapLand/{id}_{column}_{row}.tga"))?,
            );
        }
        let continent = Continent {
            rect: world.rect(world.corners),
            field: texture(&format!("MapSeaField/{id}.tga"))?,
            coast: texture(&format!("MapCoast/{id}.tga"))?,
            land: texture(&format!("MapLand/{id}.tga"))?,
            gap_tile: gaps.tile,
            gap_land,
        };
        // Under the tiles, every zone's own map on the land, to fill the land the tiles leave
        // open; not the cities. Larger zones lower.
        let mut under = Vec::new();
        let mut on_continent: Vec<&Zone> = zones
            .values()
            .copied()
            .filter(|zone| zone.map.0 == world.map)
            .filter(|zone| {
                !cities.cut.contains(&zone.id.0) && !cities.banners.contains_key(&zone.id.0)
            })
            .collect();
        on_continent.sort_by(|a, b| {
            let area = |zone: &Zone| {
                let rect = world.zone(zone);
                rect.width * rect.height
            };
            area(b).total_cmp(&area(a)).then(a.id.cmp(&b.id))
        });
        for zone in on_continent {
            let Some(file) = zone_art(&args.maps, &zone.name)? else {
                println!("{name}: no map image for {}", zone.name);
                continue;
            };
            under.push(Overlay {
                art: image::open(&file)
                    .map_err(|error| format!("{}: {error}", file.display()))?
                    .to_rgba8(),
                // Without its banner for a city where OpenMap has one cut out to draw on its own
                // (`MapBannerHole`, `ns.MapBannerHoles`).
                masks: match textures.join(format!("MapBannerHole/{}.tga", zone.id.0)) {
                    hole if hole.exists() => {
                        vec![texture(&format!("MapBannerHole/{}.tga", zone.id.0))?]
                    }
                    _ => Vec::new(),
                },
                // Only its outermost edge faded: the tiles leave just a hole to fill, and
                // OpenMap's own feathers fade so much of a zone's art that the hole was left
                // bare round Orgrimmar.
                edge: ZONE_EDGE,
                rect: world.zone(zone),
            });
        }
        // Under them too, the cities they leave out, cut down to the city.
        let mut cut_cities = Vec::new();
        for &city in &cities.cut {
            let Some(zone) = zones.get(&city).filter(|zone| zone.map.0 == world.map) else {
                continue;
            };
            let Some(file) = zone_art(&args.maps, &zone.name)? else {
                println!("{name}: no map image for {}", zone.name);
                continue;
            };
            let art = image::open(&file)
                .map_err(|error| format!("{}: {error}", file.display()))?
                .to_rgba8();
            cut_cities.push(Overlay {
                art,
                masks: vec![texture(&format!("MapCityMask/{city}.tga"))?],
                edge: 0.0,
                rect: world.zone(zone),
            });
        }
        // Over them, the zones' banners for the cities.
        let mut banners = Vec::new();
        for (&city, banner) in &cities.banners {
            let Some(zone) = zones
                .get(&banner.zone)
                .filter(|zone| zone.map.0 == world.map)
            else {
                continue;
            };
            let rect = world.zone(zone);
            let (sx, sy) = (rect.width / ART[0], rect.height / ART[1]);
            banners.push(Overlay {
                art: texture(&format!("MapBanner/{city}.tga"))?,
                masks: Vec::new(),
                edge: 0.0,
                rect: Rect {
                    left: rect.left + banner.x * sx,
                    top: rect.top + banner.y * sy,
                    width: banner.width * sx,
                    height: banner.height * sy,
                },
            });
        }
        let frame = Frame {
            left: f64::from(tiles.iter().map(|tile| tile.0).min().unwrap_or(0)) * units(&layout),
            top: f64::from(tiles.iter().map(|tile| tile.1).min().unwrap_or(0)) * units(&layout),
            px: f64::from(layout.px),
        };
        let image = paint(
            &baked,
            frame,
            &shared,
            &continent,
            [&under, &cut_cities, &banners],
        );
        let stem = slug(&name);
        let path = args.out.join(format!("{stem}.png"));
        image.save(&path)?;
        let placement = ron::ser::to_string_pretty(&canvas, ron::ser::PrettyConfig::default())?;
        write(args.out.join(format!("{stem}.ron")), placement + "\n")?;
        println!(
            "{name}: {} tiles over {} zone maps and {} cities, {} banners over them, {} × {} \
             pixels ({:.3} a yard), {} ({:.0} MB)",
            tiles.len(),
            under.len(),
            cut_cities.len(),
            banners.len(),
            canvas.width,
            canvas.height,
            canvas.scale,
            path.display(),
            metadata(&path)?.len() as f64 / 1_000_000.0
        );
    }
    Ok(())
}

/// The zone map image for a zone, matched by name as `wgm web-data --maps` does.
fn zone_art(maps: &Path, name: &str) -> Result<Option<PathBuf>, String> {
    let mut files: Vec<PathBuf> = read_dir(maps)
        .map_err(|error| format!("{}: {error}", maps.display()))?
        .filter_map(Result::ok)
        .map(|entry| entry.path())
        .filter(|path| {
            path.file_name()
                .and_then(|file| file.to_str())
                .and_then(zone_name)
                .is_some_and(|found| key(&found) == key(name))
        })
        .collect();
    files.sort();
    Ok(files.into_iter().next())
}

/// A top-level table assigned in OpenMap's data: `ns.<name> = { ... }`.
fn table<'a>(assignments: &'a [lua_literal::Assignment], name: &str) -> Option<&'a Value> {
    assignments
        .iter()
        .find(|assignment| assignment.target == name && assignment.keys.is_empty())
        .map(|assignment| &assignment.value)
}

/// A table's field by name.
fn field<'a>(table: &'a Value, name: &str) -> Option<&'a Value> {
    lua::pairs(table)
        .into_iter()
        .find(|(key, _)| lua::is_key(key, name))
        .map(|(_, value)| value)
}

/// `ns.MapZoneArt = { px = 16, size = 512, step = 510, tiles = { i * 256 + j, ... } }`.
fn read_layout(source: &str) -> Result<Layout, String> {
    let assignments = lua_literal::assignments(source).map_err(|error| error.to_string())?;
    let table = table(&assignments, "ns.MapZoneArt").ok_or("no ns.MapZoneArt table")?;
    let number = |name: &str| -> Result<u32, String> {
        field(table, name)
            .and_then(lua::int)
            .and_then(|value| u32::try_from(value).ok())
            .filter(|&value| value > 0)
            .ok_or(format!("no {name}"))
    };
    let (px, size, step) = (number("px")?, number("size")?, number("step")?);
    if step > size || !(size - step).is_multiple_of(2) {
        return Err(format!("tiles of {size} pixels with {step} placed"));
    }
    let mut tiles: Vec<(u32, u32)> = lua::ids(field(table, "tiles").ok_or("no tiles")?)
        .into_iter()
        .map(|key| (key / 256, key % 256))
        .collect();
    tiles.sort_unstable();
    tiles.dedup();
    Ok(Layout {
        px,
        size,
        step,
        tiles,
    })
}

/// `ns.MapCityCuts` (`[city] = true`) and `ns.MapBanners`
/// (`[city] = { zone, x, y, width, height }`).
fn read_cities(source: &str) -> Result<Cities, String> {
    let assignments = lua_literal::assignments(source).map_err(|error| error.to_string())?;
    let set = |name: &str| -> BTreeSet<u32> {
        table(&assignments, name)
            .map(lua::pairs)
            .unwrap_or_default()
            .into_iter()
            .filter_map(|(key, _)| u32::try_from(lua::int(&key)?).ok())
            .collect()
    };
    let mut banners = BTreeMap::new();
    for (city, banner) in table(&assignments, "ns.MapBanners")
        .map(lua::pairs)
        .unwrap_or_default()
    {
        let Some(city) = lua::int(&city).and_then(|city| u32::try_from(city).ok()) else {
            continue;
        };
        let numbers: Vec<f64> = lua::array(banner)
            .into_iter()
            .map(|value| value.and_then(lua::number))
            .collect::<Option<_>>()
            .ok_or(format!("banner for {city} isn't numbers"))?;
        let [zone, x, y, width, height] = numbers[..] else {
            return Err(format!("banner for {city} isn't 5 numbers"));
        };
        banners.insert(
            city,
            Banner {
                zone: zone as u32,
                x,
                y,
                width,
                height,
            },
        );
    }
    Ok(Cities {
        cut: set("ns.MapCityCuts"),
        banners,
    })
}

/// `ns.MapGaps = { tile = 64, paper = 21.62, [continent] = { column, row, over, ... } }`.
fn read_gaps(source: &str) -> Result<Gaps, String> {
    let assignments = lua_literal::assignments(source).map_err(|error| error.to_string())?;
    let table = table(&assignments, "ns.MapGaps").ok_or("no ns.MapGaps table")?;
    let number = |name: &str| -> Result<f64, String> {
        field(table, name)
            .and_then(lua::number)
            .filter(|&value| value > 0.0)
            .ok_or(format!("no {name}"))
    };
    let mut squares = BTreeMap::new();
    for (continent, list) in lua::pairs(table) {
        let Some(continent) = lua::int(&continent).and_then(|id| u32::try_from(id).ok()) else {
            continue;
        };
        let numbers: Vec<i64> = lua::array(list)
            .into_iter()
            .map(|value| value.and_then(lua::int))
            .collect::<Option<_>>()
            .ok_or(format!("gaps of {continent} aren't whole numbers"))?;
        let (threes, rest) = numbers.as_chunks::<3>();
        if !rest.is_empty() {
            return Err(format!("gaps of {continent} aren't in threes"));
        }
        squares.insert(
            continent,
            threes
                .iter()
                .map(|&[column, row, _]| (column, row))
                .collect(),
        );
    }
    Ok(Gaps {
        tile: number("tile")?,
        paper: number("paper")?,
        squares,
    })
}

/// The continent (map id) a column of tiles lies on: Kalimdor left of the world map's middle,
/// the Eastern Kingdoms right of it.
fn continent_of(layout: &Layout, column: u32) -> u16 {
    let middle = (f64::from(column) + 0.5) * units(layout);
    if middle < ART[0] / 2.0 { 1 } else { 0 }
}

/// World map units a tile covers.
fn units(layout: &Layout) -> f64 {
    f64::from(layout.step) / f64::from(layout.px)
}

/// The tiles laid side by side, each by the pixels covering its place, and where the image lies
/// in the world. A tile missing from the list stays transparent.
fn stitch(
    layout: &Layout,
    tiles: &[(u32, u32)],
    world: &WorldMap,
    name: &str,
    mut load: impl FnMut(u32, u32) -> Result<RgbaImage, String>,
) -> Result<(RgbaImage, Canvas), Box<dyn Error>> {
    let first_column = tiles.iter().map(|tile| tile.0).min().unwrap_or(0);
    let last_column = tiles.iter().map(|tile| tile.0).max().unwrap_or(0);
    let first_row = tiles.iter().map(|tile| tile.1).min().unwrap_or(0);
    let last_row = tiles.iter().map(|tile| tile.1).max().unwrap_or(0);
    let step = layout.step;
    let width = (last_column - first_column + 1) * step;
    let height = (last_row - first_row + 1) * step;
    let inset = (layout.size - step) / 2;
    let mut image = RgbaImage::new(width, height);
    for &(column, row) in tiles {
        let tile = load(column, row)?;
        if tile.dimensions() != (layout.size, layout.size) {
            return Err(format!(
                "tile {column}_{row} is {} × {} pixels, not {}",
                tile.width(),
                tile.height(),
                layout.size
            )
            .into());
        }
        let middle = image::imageops::crop_imm(&tile, inset, inset, step, step).to_image();
        replace(
            &mut image,
            &middle,
            i64::from((column - first_column) * step),
            i64::from((row - first_row) * step),
        );
    }
    // World map units at the image's edges, then the world there.
    let units = units(layout);
    let px = f64::from(layout.px);
    let across = |unit: f64| world.left - unit / ART[0] * world.width;
    let down = |unit: f64| world.top - unit / ART[1] * world.height;
    let (left, top) = (
        f64::from(first_column) * units,
        f64::from(first_row) * units,
    );
    let (right, bottom) = (left + f64::from(width) / px, top + f64::from(height) / px);
    let canvas = Canvas {
        map: world.map,
        name: name.to_string(),
        width,
        height,
        scale: (px * ART[0] / world.width) as f32,
        origin: [down(top) as f32, across(left) as f32],
        right: [down(top) as f32, across(right) as f32],
        down: [down(bottom) as f32, across(left) as f32],
    };
    Ok((image, canvas))
}

/// Where the image's pixels lie on the world map's art: the units at its top left corner, and
/// pixels a unit.
#[derive(Debug, Clone, Copy, PartialEq)]
struct Frame {
    left: f64,
    top: f64,
    px: f64,
}

/// The textures every continent's sea takes.
struct Shared {
    world_field: RgbaImage,
    dark: RgbaImage,
    light: RgbaImage,
    hatch: RgbaImage,
    feather: RgbaImage,
    /// The sea paper's tile, in units.
    sea_tile: f64,
    /// The gaps' paper, and its tile in units.
    paper: RgbaImage,
    paper_size: f64,
}

/// A continent's own sea colour, coastal band and land, laid over its map's rectangle, and
/// the land in its gaps' squares.
struct Continent {
    rect: Rect,
    field: RgbaImage,
    coast: RgbaImage,
    land: RgbaImage,
    gap_tile: f64,
    gap_land: BTreeMap<(i64, i64), RgbaImage>,
}

/// Art drawn under or over the tiles: a zone's or city's map through its masks, or a
/// banner.
struct Overlay {
    art: RgbaImage,
    /// Masks over the same rectangle, their alpha multiplied.
    masks: Vec<RgbaImage>,
    /// How far in from each side its art fades in, in the art's pixels (`ART`); 0 for none.
    edge: f64,
    rect: Rect,
}

/// The image as OpenMap's map draws it from afar: the sea, land, zone maps and cities under
/// the tiles, the banners over them.
fn paint(
    baked: &RgbaImage,
    frame: Frame,
    shared: &Shared,
    continent: &Continent,
    [zones, cities, banners]: [&[Overlay]; 3],
) -> RgbImage {
    let world = Rect {
        left: 0.0,
        top: 0.0,
        width: ART[0],
        height: ART[1],
    };
    let rect = continent.rect;
    let paper = Rect {
        left: 0.0,
        top: 0.0,
        width: shared.sea_tile,
        height: shared.sea_tile,
    };
    // The wave strokes take their own continent's scale.
    let k = rect.width / ART[0];
    let hatch = Rect {
        left: 0.0,
        top: 0.0,
        width: HATCH[0] * k,
        height: HATCH[1] * k,
    };
    RgbImage::from_fn(baked.width(), baked.height(), |px, py| {
        let x = frame.left + (f64::from(px) + 0.5) / frame.px;
        let y = frame.top + (f64::from(py) + 0.5) / frame.px;
        let mut colour = SEA;
        // The sea's colour, the world's under the continent's, each faded at its map's edges.
        for (field, place) in [(&shared.world_field, world), (&continent.field, rect)] {
            if let (Some(fade), Some(sea)) = (
                stretched(&shared.feather, place, x, y),
                stretched(field, place, x, y),
            ) {
                over(&mut colour, sea, fade[3] / 255.0);
            }
        }
        for texture in [&shared.dark, &shared.light] {
            let mottle = repeated(texture, paper, x, y);
            over(&mut colour, mottle, mottle[3] / 255.0);
        }
        if let Some(band) = stretched(&continent.coast, rect, x, y).filter(|band| band[3] > 0.0) {
            let stroke = repeated(&shared.hatch, hatch, x, y);
            over(
                &mut colour,
                stroke,
                stroke[3] / 255.0 * band[3] / 255.0 * HATCH_ALPHA,
            );
        }
        // How much of the point is land: the continent's land, or a gap's.
        let mut on_land: f32 = 0.0;
        if let (Some(fade), Some(land)) = (
            stretched(&shared.feather, rect, x, y),
            stretched(&continent.land, rect, x, y),
        ) {
            on_land = land[3] / 255.0 * fade[3] / 255.0;
            let grey = 0.299 * land[0] + 0.587 * land[1] + 0.114 * land[2];
            let tinted: [f32; 3] = std::array::from_fn(|i| {
                (land[i] + (grey - land[i]) * LAND_DESATURATION) * LAND_TINT[i]
            });
            let tinted = [tinted[0], tinted[1], tinted[2], 255.0];
            over(&mut colour, tinted, land[3] / 255.0 * fade[3] / 255.0);
        }
        let square = (
            ((x - rect.left) / continent.gap_tile).floor() as i64,
            ((y - rect.top) / continent.gap_tile).floor() as i64,
        );
        if let Some(mask) = continent.gap_land.get(&square) {
            let place = Rect {
                left: rect.left + square.0 as f64 * continent.gap_tile,
                top: rect.top + square.1 as f64 * continent.gap_tile,
                width: continent.gap_tile,
                height: continent.gap_tile,
            };
            if let (Some(land), Some(fade)) = (
                stretched(mask, place, x, y),
                stretched(&shared.feather, rect, x, y),
            ) {
                let alpha = land[3] / 255.0 * fade[3] / 255.0;
                on_land = on_land.max(alpha);
                for [size, offset, strength] in PAPER_LAYERS {
                    let size = shared.paper_size * size;
                    let tile = Rect {
                        left: -offset * size,
                        top: -1.7 * offset * size,
                        width: size,
                        height: size,
                    };
                    let paper = repeated(&shared.paper, tile, x, y);
                    over(&mut colour, paper, alpha * strength as f32);
                }
            }
        }
        let tile = baked.get_pixel(px, py).0.map(f32::from);
        if tile[3] < 255.0 {
            if on_land > 0.0 {
                for zone in zones {
                    zone.paint(&mut colour, x, y, on_land);
                }
            }
            for city in cities {
                city.paint(&mut colour, x, y, 1.0);
            }
        }
        over(&mut colour, tile, tile[3] / 255.0);
        for banner in banners {
            banner.paint(&mut colour, x, y, 1.0);
        }
        Rgb(colour.map(|channel| channel.round().clamp(0.0, 255.0) as u8))
    })
}

impl Overlay {
    /// Its art laid over `colour` at a point, through its mask, at `strength`.
    fn paint(&self, colour: &mut [f32; 3], x: f64, y: f64, strength: f32) {
        let Some(art) = stretched(&self.art, self.rect, x, y) else {
            return;
        };
        let mask: f32 = self
            .masks
            .iter()
            .map(|mask| stretched(mask, self.rect, x, y).map_or(0.0, |mask| mask[3] / 255.0))
            .product();
        over(
            colour,
            art,
            art[3] / 255.0 * mask * self.fade(x, y) * strength,
        );
    }

    /// How much of its art shows at a point for its faded edge: 0 on the edge, 1 from `edge`
    /// in, smoothly.
    fn fade(&self, x: f64, y: f64) -> f32 {
        if self.edge <= 0.0 {
            return 1.0;
        }
        let u = (x - self.rect.left) / self.rect.width * ART[0];
        let v = (y - self.rect.top) / self.rect.height * ART[1];
        let inside = u.min(ART[0] - u).min(v).min(ART[1] - v);
        let t = (inside / self.edge).clamp(0.0, 1.0);
        (t * t * (3.0 - 2.0 * t)) as f32
    }
}

/// `colour` with `paint` laid over it at `alpha`.
fn over(colour: &mut [f32; 3], paint: [f32; 4], alpha: f32) {
    for (channel, new) in colour.iter_mut().zip(paint) {
        *channel += (new - *channel) * alpha;
    }
}

/// A texture stretched over a rectangle, at a point (filtered); `None` off it.
fn stretched(texture: &RgbaImage, place: Rect, x: f64, y: f64) -> Option<[f32; 4]> {
    let u = (x - place.left) / place.width;
    let v = (y - place.top) / place.height;
    ((0.0..=1.0).contains(&u) && (0.0..=1.0).contains(&v)).then(|| bilinear(texture, u, v, false))
}

/// A texture repeated in tiles the size of `tile`, from its corner.
fn repeated(texture: &RgbaImage, tile: Rect, x: f64, y: f64) -> [f32; 4] {
    let u = ((x - tile.left) / tile.width).rem_euclid(1.0);
    let v = ((y - tile.top) / tile.height).rem_euclid(1.0);
    bilinear(texture, u, v, true)
}

/// Bilinear filtering at (u, v) in 0..1, wrapping round the edges or held at them.
fn bilinear(texture: &RgbaImage, u: f64, v: f64, wrap: bool) -> [f32; 4] {
    let (width, height) = texture.dimensions();
    let fx = u * f64::from(width) - 0.5;
    let fy = v * f64::from(height) - 0.5;
    let (x0, y0) = (fx.floor(), fy.floor());
    let (tx, ty) = ((fx - x0) as f32, (fy - y0) as f32);
    let texel = |x: f64, y: f64| -> [f32; 4] {
        let (x, y) = if wrap {
            (
                x.rem_euclid(f64::from(width)),
                y.rem_euclid(f64::from(height)),
            )
        } else {
            (
                x.clamp(0.0, f64::from(width - 1)),
                y.clamp(0.0, f64::from(height - 1)),
            )
        };
        texture.get_pixel(x as u32, y as u32).0.map(f32::from)
    };
    let (a, b) = (texel(x0, y0), texel(x0 + 1.0, y0));
    let (c, d) = (texel(x0, y0 + 1.0), texel(x0 + 1.0, y0 + 1.0));
    std::array::from_fn(|i| {
        let top = a[i] + (b[i] - a[i]) * tx;
        let bottom = c[i] + (d[i] - c[i]) * tx;
        top + (bottom - top) * ty
    })
}

#[cfg(test)]
mod tests {
    use image::Rgba;
    use testresult::TestResult;

    use super::*;

    const ZONE_ART: &str = "local _, ns = ...\n\nns.MapZoneArt = {\n\tpx = 16, size = 512, \
                            step = 510,\n\tdesaturate = 0,\n\ttiles = { 770, 1026, 5124, 7172 \
                            },\n\tlocales = { deDE = true },\n}\n";

    const BANNERS: &str = "local _, ns = ...\nns.MapBanners = {\n\t[1454] = { 1411, 276, 7, \
                           512, 128 },\n\t[1457] = { 1438, 113, 427, 512, 64 },\n}\n\
                           ns.MapCityCuts = {\n\t[1454] = true,\n\t[1455] = true,\n}\n\
                           ns.MapCityTitles = {\n\t[1454] = true,\n}\n";

    #[test]
    fn the_layout_is_read_from_zone_art() -> TestResult {
        let layout = read_layout(ZONE_ART)?;
        assert_eq!((layout.px, layout.size, layout.step), (16, 512, 510));
        assert_eq!(layout.tiles, vec![(3, 2), (4, 2), (20, 4), (28, 4)]);
        assert!(read_layout("ns.Other = {}").is_err());
        Ok(())
    }

    #[test]
    fn cities_and_banners_are_read() -> TestResult {
        let cities = read_cities(BANNERS)?;
        assert_eq!(cities.cut, BTreeSet::from([1454, 1455]));
        assert_eq!(
            cities.banners.get(&1457),
            Some(&Banner {
                zone: 1438,
                x: 113.0,
                y: 427.0,
                width: 512.0,
                height: 64.0
            })
        );
        Ok(())
    }

    #[test]
    fn gaps_are_read_in_threes() -> TestResult {
        let gaps = read_gaps(
            "local _, ns = ...\nns.MapGaps = {\n\ttile = 64,\n\tpaper = 21.62,\n\t[1414] = \
             { 6, 1, 0, 7, 1, 0 },\n\tminimap = { [1414] = { 1700 } },\n}\n",
        )?;
        assert_eq!((gaps.tile, gaps.paper), (64.0, 21.62));
        assert_eq!(gaps.squares, BTreeMap::from([(1414, vec![(6, 1), (7, 1)])]));
        Ok(())
    }

    #[test]
    fn columns_left_of_the_middle_are_kalimdor() -> TestResult {
        let layout = read_layout(ZONE_ART)?;
        assert_eq!(continent_of(&layout, 3), 1);
        assert_eq!(continent_of(&layout, 11), 1);
        assert_eq!(continent_of(&layout, 20), 0);
        Ok(())
    }

    #[test]
    fn the_world_map_covers_its_own_corners() {
        let kalimdor = WORLD_MAPS[0];
        let world = kalimdor.rect([14824.53, 8723.96, -15091.57, 8723.96 - 44878.66]);
        assert!(world.left.abs() < 1e-6 && world.top.abs() < 1e-6);
        assert!((world.width - ART[0]).abs() < 1e-6);
        assert!((world.height - ART[1]).abs() < 0.01);
        // Kalimdor's own map keeps the art's shape.
        let continent = kalimdor.rect(kalimdor.corners);
        assert!((continent.width / continent.height - ART[0] / ART[1]).abs() < 0.01);
    }

    #[test]
    fn tiles_are_laid_by_their_middle_and_placed_in_the_world() -> TestResult {
        let layout = Layout {
            px: 2,
            size: 4,
            step: 2,
            tiles: vec![(1, 1), (2, 2)],
        };
        let world = WorldMap {
            map: 1,
            continent: 1414,
            width: 1002.0,
            height: 668.0,
            left: 100.0,
            top: 50.0,
            corners: [0.0; 4],
        };
        let (image, canvas) = stitch(&layout, &layout.tiles, &world, "Kalimdor", |column, _| {
            // Each tile's edge is grey, its middle the column's colour.
            let mut tile = RgbaImage::from_pixel(4, 4, Rgba([9, 9, 9, 255]));
            for (x, y) in [(1, 1), (2, 1), (1, 2), (2, 2)] {
                tile.put_pixel(x, y, Rgba([column as u8, 0, 0, 255]));
            }
            Ok(tile)
        })?;
        assert_eq!(image.dimensions(), (4, 4));
        assert_eq!(image.get_pixel(0, 0).0, [1, 0, 0, 255]);
        assert_eq!(image.get_pixel(1, 1).0, [1, 0, 0, 255]);
        assert_eq!(image.get_pixel(3, 3).0, [2, 0, 0, 255]);
        assert_eq!(image.get_pixel(3, 0).0, [0, 0, 0, 0], "no tile there");
        // A yard a unit: tile (1, 1) starts one unit in, so the top left is one yard south and
        // east of the world map's corner; four pixels are two units.
        assert_eq!(canvas.scale, 2.0);
        assert_eq!(canvas.origin, [49.0, 99.0]);
        assert_eq!(canvas.right, [49.0, 97.0]);
        assert_eq!(canvas.down, [47.0, 99.0]);
        Ok(())
    }

    #[test]
    fn textures_are_stretched_or_repeated_and_filtered() {
        // Black on the left, red on the right.
        let texture = RgbaImage::from_fn(2, 1, |x, _| Rgba([255 * x as u8, 0, 0, 255]));
        let place = Rect {
            left: 10.0,
            top: 10.0,
            width: 4.0,
            height: 2.0,
        };
        assert_eq!(stretched(&texture, place, 9.0, 11.0), None);
        // Texel middles at 11 and 13; halfway between them, halfway between the colours.
        assert_eq!(
            stretched(&texture, place, 11.0, 11.0).map(|c| c[0]),
            Some(0.0)
        );
        assert_eq!(
            stretched(&texture, place, 12.0, 11.0).map(|c| c[0]),
            Some(127.5)
        );
        // Repeated, the right edge wraps round to the left one.
        assert_eq!(repeated(&texture, place, 14.0, 11.0)[0], 127.5);
        assert_eq!(repeated(&texture, place, 17.0, 11.0)[0], 255.0);
    }

    #[test]
    fn layers_are_laid_over_each_other() {
        let mut colour = [100.0, 100.0, 100.0];
        over(&mut colour, [200.0, 0.0, 100.0, 255.0], 0.5);
        assert_eq!(colour, [150.0, 50.0, 100.0]);
    }

    #[test]
    fn a_zone_map_fades_in_from_its_edge_only() {
        let zone = Overlay {
            art: RgbaImage::from_pixel(4, 4, image::Rgba([200, 0, 100, 255])),
            masks: Vec::new(),
            edge: 12.0,
            rect: Rect {
                left: 100.0,
                top: 50.0,
                width: ART[0],
                height: ART[1],
            },
        };
        assert_eq!(zone.fade(100.0, 300.0), 0.0);
        assert_eq!(zone.fade(106.0, 300.0), 0.5);
        assert_eq!(zone.fade(112.0, 300.0), 1.0);
        assert_eq!(zone.fade(600.0, 300.0), 1.0);
        assert_eq!(zone.fade(600.0, 50.0 + ART[1] - 6.0), 0.5);
        let mut colour = [0.0, 0.0, 0.0];
        zone.paint(&mut colour, 600.0, 300.0, 1.0);
        assert_eq!(colour, [200.0, 0.0, 100.0]);
        let cut = Overlay { edge: 0.0, ..zone };
        assert_eq!(cut.fade(100.0, 300.0), 1.0);
    }
}

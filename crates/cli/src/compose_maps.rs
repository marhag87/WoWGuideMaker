//! `wgm compose-maps`: one map per continent, composed by program from the zone maps' art
//! over the client's own terrain, for the web map (`wgm web-data --continent`).
//!
//! - **Whose land:** every terrain chunk (33⅓ yards) names its area, and QuestieDB's
//!   `areaIdToUiMapId` gives each area's zone map, sub-areas too (Razor Hill is Durotar's);
//!   an area it doesn't know is looked up through its parent (`subZoneToParentZone`). A zone's
//!   art is drawn on its own land, and neighbouring zones' art fades into each other across
//!   their border ([`SEAM`]). A capital city's land is drawn from its zone's map where that
//!   reaches (Elwynn Forest's shows Stormwind), else from the city's own ([`CITY_ZONES`]).
//! - **A zone map's frame** fades out in a wobbly band ([`FRAME_BORDER`]), so its burnt paper
//!   and straight edges don't show. Land its own map doesn't reach, or no zone owns, is drawn
//!   from the other zone maps that show it, the one deepest inside its frame foremost.
//! - **Land no zone map shows** is painted: its colour carried over from the zone maps round
//!   it (a pull-push fill of their colours), shaded by the terrain's heights.
//! - **The sea** is the continent's commonest liquid (and the dry ground at exactly 0 along
//!   the world's edge). A zone map's own painted sea is kept near its coasts ([`ART_SEA`]),
//!   then gives way to a painted sea: the colour of the zone maps' open sea off the coasts
//!   ([`SEA_SAMPLE`]) carried out, in blotches bluer near the coasts and warmer farther out,
//!   on the paper's grain, with wave strokes along every coast. Other water (lakes, rivers)
//!   no zone map shows takes the sea's colour.
//!
//! The image is the same whatever the number of threads: every pixel is worked out on its own,
//! and the colour fields' cells are summed by one thread each, in order.
//!
//! The art is Blizzard's (docs/data-sources.md#zone-map-art) and the terrain the client's: the
//! images stay in the ignored `out/` folder until hosted with the web app.

use std::collections::BTreeMap;
use std::error::Error;
use std::fs::create_dir_all;
use std::fs::metadata;
use std::fs::read_to_string;
use std::fs::write;
use std::path::PathBuf;
use std::thread::scope;

use clap::Args;
use image::Rgb;
use image::RgbImage;
use image::RgbaImage;
use image::imageops::FilterType;
use image::imageops::resize;
use importer::pipeline::files;
use importer::questie::support;
use model::MapId;
use model::Zone;
use terrain::adt::Tile;
use terrain::casc::Storage;
use terrain::coords::CHUNK_SIZE;
use terrain::coords::CHUNKS;
use terrain::coords::TILE_SIZE;
use terrain::coords::TILES;
use terrain::wdt::Wdt;
use terrain::wdt::known_wdt;

use crate::simulate;
use crate::stitch_maps;
use crate::stitch_maps::Canvas;
use crate::stitch_maps::Rect;
use crate::stitch_maps::continent_name;
use crate::stitch_maps::slug;
use crate::terrain_graph::gentle_threads;

/// Pixels per yard, as `wgm stitch-maps` lays the zones out.
const DEFAULT_SCALE: f32 = 0.3;

/// Sea painted round the zone maps, in yards past them on every side.
const DEFAULT_MARGIN: f32 = 1200.0;

/// How far the zones' art blends into each other across a border: the spread (standard
/// deviation) of the blur over the chunks' owners, in yards.
const SEAM: f32 = 45.0;

/// Chunks the blur reaches each way: three spreads.
const SEAM_REACH: i32 = 4;

/// How a zone map fades in from its frame, in its art's pixels (of [`ART_SIZE`]): none of the
/// border (the burnt paper round the edge) shows, then it fades in over [`FRAME_FADE`],
/// starting up to [`FRAME_WOBBLE`] further in as a noise [`FRAME_WOBBLE_SIZE`] yards across
/// has it, so the frame's straight lines don't show.
const FRAME_BORDER: f32 = 20.0;
const FRAME_WOBBLE: f32 = 30.0;
const FRAME_FADE: f32 = 40.0;
const FRAME_WOBBLE_SIZE: f64 = 250.0;

/// A zone map's art, in pixels.
const ART_SIZE: [f32; 2] = [1002.0, 668.0];

/// A zone map's own painted sea is kept up to the first distance from land (yards), and has
/// given way to the painted sea by the second.
const ART_SEA: [f32; 2] = [80.0, 220.0];

/// Wave strokes along the coasts: how far out they reach (yards), how far apart they lie, and
/// how dark they are at the shore.
const WAVE_REACH: f32 = 260.0;
const WAVE_SPACING: f32 = 15.0;
const WAVE_DARKNESS: f32 = 0.3;

/// Where the sea's colour is taken from: the zone maps' sea this far off their coasts
/// (yards), past the lines they draw along them.
const SEA_SAMPLE: [f32; 2] = [100.0, 500.0];

/// How the painted sea's colour turns bluer (or warmer, the other way) in blotches, per
/// channel, and how far out from the coasts blue is likelier (yards).
const SEA_TINT: [f32; 3] = [-0.03, 0.04, 0.1];
const SEA_BLUE_REACH: f32 = 1500.0;

/// How much the painted sea and land are mottled, and how grainy the paper is, either way.
const MOTTLE: f32 = 0.3;
const GRAIN: f32 = 0.05;

/// Pixels per side of a cell of the colour fields carried into land and sea no zone map shows.
const FIELD_CELL: usize = 16;

/// Relief on land no zone map shows: how much the heights are exaggerated (steep slopes less
/// so), how strongly the shade shows, and how high the light is (degrees).
const RELIEF_EXAGGERATION: f32 = 1.5;
const RELIEF_STRENGTH: f32 = 0.5;
const RELIEF_LIGHT: f32 = 35.0;

/// The capital cities and the zone maps that show them (UiMap ids).
const CITY_ZONES: [(u32, u32); 6] = [
    (1453, 1429), // Stormwind City, in Elwynn Forest
    (1454, 1411), // Orgrimmar, in Durotar
    (1455, 1426), // Ironforge, in Dun Morogh
    (1456, 1412), // Thunder Bluff, in Mulgore
    (1457, 1438), // Darnassus, in Teldrassil
    (1458, 1420), // Undercity, in Tirisfal Glades
];

/// A chunk no zone map owns.
const NOBODY: u16 = u16::MAX;

/// Chunks per side of a continent.
const CHUNK_GRID: usize = TILES * CHUNKS;

/// How many zone maps' shares a chunk keeps.
const SHARES: usize = 4;

#[derive(Debug, Args)]
pub struct ComposeMapsArgs {
    /// Dataset from `wgm import --out` (RON): where each zone map lies in the world.
    #[arg(long)]
    dataset: PathBuf,
    /// The zone map images, `Zone_<area id>_<Zone_Name>_<InternalName>.png`, matched to the
    /// dataset's zone maps by name as `wgm web-data --maps` does.
    #[arg(long, default_value = "zones")]
    maps: PathBuf,
    /// The Battle.net install: the folder with `.build.info` and `Data/`
    /// (e.g. `D:\Games\World of Warcraft`), for the terrain.
    #[arg(long)]
    client: PathBuf,
    /// The product in that install.
    #[arg(long, default_value = "wowf")]
    product: String,
    /// The QuestieDB folder (by default Questie's release bundle in `cache/questie`): its
    /// `areaIdToUiMapId` and `subZoneToParentZone` give each terrain area's zone map.
    #[arg(long, default_value = "cache/questie/QuestieDB")]
    questie: PathBuf,
    /// Folder for `<continent>.png` and `<continent>.ron` (where it lies), for `wgm web-data
    /// --continent`. Keep it out of git: the art is Blizzard's.
    #[arg(long, default_value = "out/composed")]
    out: PathBuf,
    /// Pixels per yard on every continent.
    #[arg(long, default_value_t = DEFAULT_SCALE)]
    scale: f32,
    /// Sea painted round the zone maps, in yards past them on every side.
    #[arg(long, default_value_t = DEFAULT_MARGIN)]
    margin: f32,
    /// Also write `<continent>-owners.png`: whose land each pixel is (each zone map in a
    /// colour of its own, land nobody's grey, the sea blue).
    #[arg(long)]
    owners: bool,
    /// Threads; by default half the logical processors less two. The images are the same
    /// whatever the count.
    #[arg(long)]
    threads: Option<usize>,
}

pub fn run(args: ComposeMapsArgs) -> Result<(), Box<dyn Error>> {
    if !args.scale.is_finite() || args.scale <= 0.0 {
        return Err("--scale must be above 0".into());
    }
    if !args.margin.is_finite() || args.margin < 0.0 {
        return Err("--margin can't be below 0".into());
    }
    let threads = args.threads.unwrap_or_else(gentle_threads).max(1);
    let dataset = simulate::load_dataset(&args.dataset)?;
    let (continents, _) = stitch_maps::art_by_continent(dataset.zones.values(), &args.maps)?;
    let questie = |file: &str| {
        let path = args.questie.join(file);
        read_to_string(&path).map_err(|error| format!("{}: {error}", path.display()))
    };
    let areas = Areas {
        maps: support::area_to_ui_map(&questie(files::AREA_TO_UI_MAP)?)?,
        parents: support::sub_zones(&questie(files::SUB_ZONES)?)?,
    };
    let storage = Storage::open(&args.client, &args.product)?;
    create_dir_all(&args.out)?;
    for (map, zones) in &continents {
        let name = continent_name(*map);
        let Some(folder) = terrain_folder(*map) else {
            println!("{name}: no terrain known for it, left out");
            continue;
        };
        if zones.len() < 2 {
            println!("{name}: one zone map, nothing to compose");
            continue;
        }
        let list: Vec<&Zone> = zones.iter().map(|(zone, _)| *zone).collect();
        let canvas = stitch_maps::canvas(*map, &name, &list, args.scale, args.margin);
        let mut arts = Vec::new();
        for (zone, file) in zones {
            let rect = stitch_maps::place(zone, &canvas);
            let art = image::open(file)
                .map_err(|error| format!("{}: {error}", file.display()))?
                .to_rgba8();
            arts.push(ZoneArt {
                id: zone.id.0,
                art: resize(&art, rect.width, rect.height, FilterType::Lanczos3),
                rect,
                zone: None,
            });
        }
        for (city, zone) in CITY_ZONES {
            let index = |id: u32| arts.iter().position(|art| art.id == id);
            if let (Some(city), Some(zone)) = (index(city), index(zone)) {
                arts[city].zone = Some(zone);
            }
        }
        let wdt = known_wdt(folder).ok_or_else(|| format!("don't know {folder}'s WDT"))?;
        let wdt = Wdt::parse(&storage.read_file(wdt)?)?;
        let terrain = read_terrain(&storage, &wdt, &canvas)?;
        let owners = Owners::new(&terrain.areas, &areas, &arts);
        let shore = shore_distance(&terrain, canvas.scale);
        let world = World {
            canvas: &canvas,
            terrain: &terrain,
            owners: &owners,
            arts: &arts,
            shore: &shore,
        };
        let image = compose(&world, threads);
        let stem = slug(&name);
        let path = args.out.join(format!("{stem}.png"));
        image.save(&path)?;
        let placement = ron::ser::to_string_pretty(&canvas, ron::ser::PrettyConfig::default())?;
        write(args.out.join(format!("{stem}.ron")), placement + "\n")?;
        if args.owners {
            owners_image(&world).save(args.out.join(format!("{stem}-owners.png")))?;
        }
        println!(
            "{name}: {} × {} pixels, {} zone maps over {} terrain tiles (the sea: liquid {}), {} \
             ({:.0} MB)",
            canvas.width,
            canvas.height,
            arts.len(),
            wdt.tiles.len(),
            terrain
                .sea_kind
                .map_or("none".into(), |kind| kind.to_string()),
            path.display(),
            metadata(&path)?.len() as f64 / 1_000_000.0
        );
        let unowned = owners.unowned(&terrain);
        if !unowned.is_empty() {
            let list: Vec<String> = unowned
                .iter()
                .take(12)
                .map(|(area, chunks)| format!("{area} ({chunks})"))
                .collect();
            println!(
                "  areas no zone map owns (chunks), commonest first: {}",
                list.join(", ")
            );
        }
    }
    Ok(())
}

/// The folder under `World/Maps` with a continent's terrain.
fn terrain_folder(map: MapId) -> Option<&'static str> {
    match map.0 {
        0 => Some("Azeroth"),
        1 => Some("Kalimdor"),
        _ => None,
    }
}

/// Which zone map each terrain area belongs to: QuestieDB's tables.
struct Areas {
    /// Area → UiMap.
    maps: BTreeMap<u16, u32>,
    /// Sub-area → the area it is part of.
    parents: BTreeMap<u16, u16>,
}

impl Areas {
    /// The zone map (of `arts`) an area's land belongs to: its own, or its parent's.
    fn owner(&self, area: u32, arts: &[ZoneArt]) -> Option<usize> {
        let mut area = u16::try_from(area).ok()?;
        for _ in 0..8 {
            if let Some(&map) = self.maps.get(&area)
                && let Some(index) = arts.iter().position(|art| art.id == map)
            {
                return Some(index);
            }
            match self.parents.get(&area) {
                Some(&parent) if parent != area => area = parent,
                _ => return None,
            }
        }
        None
    }
}

/// A zone map's art, resized to its rectangle on the canvas.
struct ZoneArt {
    /// Its UiMap id.
    id: u32,
    art: RgbaImage,
    rect: Rect,
    /// For a capital city, the zone map that shows it (an index into the continent's), drawn
    /// over the city's own.
    zone: Option<usize>,
}

/// A zone map's art at a pixel.
#[derive(Debug, Clone, Copy, PartialEq)]
struct Seen {
    colour: [f32; 3],
    /// How much of it shows: its transparency, faded in from its frame.
    cover: f32,
    /// How far in from its frame, in its art's pixels.
    depth: f32,
}

impl ZoneArt {
    /// The art at a pixel of the canvas, faded in from its frame ([`FRAME_BORDER`]) as far in
    /// as `wobble` (0 to 1) has it.
    fn at(&self, px: usize, py: usize, wobble: f32) -> Option<Seen> {
        let x = i64::try_from(px).ok()? - i64::from(self.rect.left);
        let y = i64::try_from(py).ok()? - i64::from(self.rect.top);
        let (width, height) = (i64::from(self.rect.width), i64::from(self.rect.height));
        if !(0..width).contains(&x) || !(0..height).contains(&y) {
            return None;
        }
        let pixel = self.art.get_pixel(x as u32, y as u32).0;
        let across = ART_SIZE[0] / width as f32;
        let down = ART_SIZE[1] / height as f32;
        let inside = ((x as f32 + 0.5) * across)
            .min((width as f32 - x as f32 - 0.5) * across)
            .min((y as f32 + 0.5) * down)
            .min((height as f32 - y as f32 - 0.5) * down);
        let start = FRAME_BORDER + FRAME_WOBBLE * wobble;
        let fade = smoothstep(between(inside, start, start + FRAME_FADE));
        Some(Seen {
            colour: [pixel[0], pixel[1], pixel[2]].map(f32::from),
            cover: f32::from(pixel[3]) / 255.0 * fade,
            depth: inside,
        })
    }
}

/// A zone map's art at a pixel: a city's zone's map's over the city's own.
fn zone_at(arts: &[ZoneArt], index: usize, px: usize, py: usize, wobble: f32) -> Option<Seen> {
    let own = arts[index].at(px, py, wobble);
    let Some(over) = arts[index]
        .zone
        .and_then(|zone| arts[zone].at(px, py, wobble))
    else {
        return own;
    };
    let Some(under) = own else {
        return Some(over);
    };
    let cover = over.cover + (1.0 - over.cover) * under.cover;
    if cover <= 0.0 {
        return Some(over);
    }
    Some(Seen {
        colour: std::array::from_fn(|c| {
            (over.colour[c] * over.cover + under.colour[c] * (1.0 - over.cover) * under.cover)
                / cover
        }),
        cover,
        depth: over.depth.max(under.depth),
    })
}

/// Every zone map's art that shows at a pixel, mixed: the colour, the ones deepest inside
/// their frames foremost, and the most any of them shows. Cities' own maps are left out:
/// they show the city alone.
fn covering(arts: &[ZoneArt], px: usize, py: usize, wobble: f32) -> Option<([f32; 3], f32)> {
    let mut sum = [0.0; 3];
    let mut total = 0.0;
    let mut most: f32 = 0.0;
    let seen = arts
        .iter()
        .filter(|art| art.zone.is_none())
        .filter_map(|art| art.at(px, py, wobble));
    for seen in seen {
        let weight = seen.cover * seen.depth * seen.depth;
        for (sum, colour) in sum.iter_mut().zip(seen.colour) {
            *sum += colour * weight;
        }
        total += weight;
        most = most.max(seen.cover);
    }
    (total > 0.0).then(|| (sum.map(|sum| sum / total), most))
}

/// The owners' art at a pixel, given each owner's share and its art there (none for land
/// nobody owns): their colours times how much of each shows, added up, and how much shows in
/// all. What the owners' own maps don't show, `others` (the other maps there) fills in.
fn blend(
    owners: &[(f32, Option<Seen>)],
    others: impl FnOnce() -> Option<([f32; 3], f32)>,
) -> ([f32; 3], f32) {
    let mut sum = [0.0; 3];
    let mut shown = 0.0;
    let mut missing = 0.0;
    for (share, seen) in owners {
        let (colour, cover) = seen.map_or(([0.0; 3], 0.0), |seen| (seen.colour, seen.cover));
        for (sum, colour) in sum.iter_mut().zip(colour) {
            *sum += colour * share * cover;
        }
        shown += share * cover;
        missing += share * (1.0 - cover);
    }
    if missing > 1e-4
        && let Some((colour, cover)) = others()
    {
        for (sum, colour) in sum.iter_mut().zip(colour) {
            *sum += colour * missing * cover;
        }
        shown += missing * cover;
    }
    (sum, shown)
}

/// What lies on a pixel.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Cover {
    Land,
    /// Lakes and rivers: any liquid but the sea's.
    Water,
    /// The sea, and everywhere off the terrain.
    Sea,
}

/// The terrain under the canvas.
struct Terrain {
    width: usize,
    height: usize,
    /// Ground height at each pixel; NaN off the terrain.
    ground: Vec<f32>,
    cover: Vec<Cover>,
    /// Each chunk's area, continent-wide ([`CHUNK_GRID`] per side, by column and row from the
    /// north west); 0 where there's no chunk.
    areas: Vec<u32>,
    /// The sea's liquid: the continent's commonest.
    sea_kind: Option<u16>,
}

/// Reads every tile of the continent: its chunks' areas, and the ground and water under each
/// pixel of the canvas.
fn read_terrain(storage: &Storage, wdt: &Wdt, canvas: &Canvas) -> Result<Terrain, Box<dyn Error>> {
    let (width, height) = (canvas.width as usize, canvas.height as usize);
    let scale = f64::from(canvas.scale);
    let (north, west) = (f64::from(canvas.origin[0]), f64::from(canvas.origin[1]));
    let mut ground = vec![f32::NAN; width * height];
    let mut liquid: Vec<Option<u16>> = vec![None; width * height];
    let mut areas = vec![0; CHUNK_GRID * CHUNK_GRID];
    let mut counts: BTreeMap<u16, u64> = BTreeMap::new();
    for entry in &wdt.tiles {
        let tile = Tile::parse(entry.id, &storage.read_file(entry.root)?)?;
        for row in 0..CHUNKS {
            for column in 0..CHUNKS {
                let gx = usize::from(entry.id.x) * CHUNKS + column;
                let gy = usize::from(entry.id.y) * CHUNKS + row;
                areas[gy * CHUNK_GRID + gx] = tile.chunk(row, column).area;
            }
        }
        // The pixels whose centres lie on the tile.
        let size = f64::from(TILE_SIZE);
        let columns = pixels(west - f64::from(entry.id.west()), size, scale, width);
        let rows = pixels(north - f64::from(entry.id.north()), size, scale, height);
        for py in rows {
            let x = (north - (py as f64 + 0.5) / scale) as f32;
            for px in columns.clone() {
                let y = (west - (px as f64 + 0.5) / scale) as f32;
                let Some(sample) = tile.sample(x, y) else {
                    continue;
                };
                let i = py * width + px;
                ground[i] = sample.ground;
                if let Some(water) = sample.water.filter(|water| water.level > sample.ground) {
                    liquid[i] = Some(water.kind);
                    *counts.entry(water.kind).or_default() += 1;
                }
            }
        }
    }
    let sea_kind = counts
        .iter()
        .max_by(|a, b| a.1.cmp(b.1).then(b.0.cmp(a.0)))
        .map(|(&kind, _)| kind);
    let cover = ground
        .iter()
        .zip(&liquid)
        .map(|(ground, liquid)| match liquid {
            _ if ground.is_nan() => Cover::Sea,
            // Flat ground at exactly 0 with no water fills the edges of the world's last
            // tiles, out at sea.
            None if *ground == 0.0 => Cover::Sea,
            None => Cover::Land,
            Some(kind) if Some(*kind) == sea_kind => Cover::Sea,
            Some(_) => Cover::Water,
        })
        .collect();
    Ok(Terrain {
        width,
        height,
        ground,
        cover,
        areas,
        sea_kind,
    })
}

/// The pixels (of `count`) whose centres lie `start` to `start + size` yards from the canvas's
/// edge, at `scale` pixels a yard.
fn pixels(start: f64, size: f64, scale: f64, count: usize) -> std::ops::Range<usize> {
    let first = (start * scale - 0.5).ceil().max(0.0) as usize;
    let end = (((start + size) * scale - 0.5).ceil().max(0.0) as usize).min(count);
    first.min(end)..end
}

/// A zone map's share of a point.
#[derive(Debug, Clone, Copy, PartialEq)]
struct Share {
    /// Index into the continent's zone maps, or [`NOBODY`].
    zone: u16,
    weight: f32,
}

const NO_SHARE: Share = Share {
    zone: NOBODY,
    weight: 0.0,
};

/// Each chunk's owner, and its shares among the zone maps round it: the owners blurred over
/// [`SEAM`], so zones blend across their borders.
struct Owners {
    owner: Vec<u16>,
    shares: Vec<[Share; SHARES]>,
}

impl Owners {
    fn new(areas: &[u32], lookup: &Areas, arts: &[ZoneArt]) -> Self {
        let mut known: BTreeMap<u32, u16> = BTreeMap::new();
        let owner: Vec<u16> = areas
            .iter()
            .map(|&area| {
                *known.entry(area).or_insert_with(|| {
                    lookup
                        .owner(area, arts)
                        .and_then(|index| u16::try_from(index).ok())
                        .unwrap_or(NOBODY)
                })
            })
            .collect();
        let shares = blur(&owner, CHUNK_GRID);
        Self { owner, shares }
    }

    /// The zone maps' shares of a point given in chunks from the continent's north-west
    /// corner: the shares of the four chunks round it, weighed by how near their middles are.
    fn at(&self, column: f64, row: f64) -> Vec<Share> {
        let (fx, fy) = (column - 0.5, row - 0.5);
        let (x0, y0) = (fx.floor(), fy.floor());
        let (tx, ty) = ((fx - x0) as f32, (fy - y0) as f32);
        let mut out: Vec<Share> = Vec::with_capacity(SHARES * 2);
        for (dx, dy, weight) in [
            (0, 0, (1.0 - tx) * (1.0 - ty)),
            (1, 0, tx * (1.0 - ty)),
            (0, 1, (1.0 - tx) * ty),
            (1, 1, tx * ty),
        ] {
            let (x, y) = (x0 as i64 + dx, y0 as i64 + dy);
            let max = CHUNK_GRID as i64;
            let shares = if (0..max).contains(&x) && (0..max).contains(&y) {
                self.shares[y as usize * CHUNK_GRID + x as usize]
            } else {
                [
                    Share {
                        zone: NOBODY,
                        weight: 1.0,
                    },
                    NO_SHARE,
                    NO_SHARE,
                    NO_SHARE,
                ]
            };
            for share in shares.iter().filter(|share| share.weight > 0.0) {
                match out.iter_mut().find(|known| known.zone == share.zone) {
                    Some(known) => known.weight += share.weight * weight,
                    None => out.push(Share {
                        zone: share.zone,
                        weight: share.weight * weight,
                    }),
                }
            }
        }
        out
    }

    /// The areas of chunks no zone map owns, with how many chunks each, commonest first.
    fn unowned(&self, terrain: &Terrain) -> Vec<(u32, usize)> {
        let mut counts: BTreeMap<u32, usize> = BTreeMap::new();
        for (i, &area) in terrain.areas.iter().enumerate() {
            if area != 0 && self.owner[i] == NOBODY {
                *counts.entry(area).or_default() += 1;
            }
        }
        let mut list: Vec<(u32, usize)> = counts.into_iter().collect();
        list.sort_by(|a, b| b.1.cmp(&a.1).then(a.0.cmp(&b.0)));
        list
    }
}

/// Each chunk's shares: its neighbours' owners within [`SEAM_REACH`], weighed by a Gaussian of
/// spread [`SEAM`]; the [`SHARES`] largest, adding up to 1.
fn blur(owner: &[u16], side: usize) -> Vec<[Share; SHARES]> {
    let spread = SEAM / CHUNK_SIZE;
    let kernel: Vec<(i32, i32, f32)> = (-SEAM_REACH..=SEAM_REACH)
        .flat_map(|dy| (-SEAM_REACH..=SEAM_REACH).map(move |dx| (dx, dy)))
        .map(|(dx, dy)| {
            let distance = (dx * dx + dy * dy) as f32;
            (dx, dy, (-distance / (2.0 * spread * spread)).exp())
        })
        .collect();
    let mut shares = vec![[NO_SHARE; SHARES]; side * side];
    let mut found: Vec<Share> = Vec::new();
    for y in 0..side {
        for x in 0..side {
            found.clear();
            for &(dx, dy, weight) in &kernel {
                let (nx, ny) = (x as i64 + i64::from(dx), y as i64 + i64::from(dy));
                let zone = if (0..side as i64).contains(&nx) && (0..side as i64).contains(&ny) {
                    owner[ny as usize * side + nx as usize]
                } else {
                    NOBODY
                };
                match found.iter_mut().find(|share| share.zone == zone) {
                    Some(share) => share.weight += weight,
                    None => found.push(Share { zone, weight }),
                }
            }
            found.sort_by(|a, b| b.weight.total_cmp(&a.weight).then(a.zone.cmp(&b.zone)));
            found.truncate(SHARES);
            let total: f32 = found.iter().map(|share| share.weight).sum();
            for (slot, share) in shares[y * side + x].iter_mut().zip(&found) {
                *slot = Share {
                    zone: share.zone,
                    weight: share.weight / total,
                };
            }
        }
    }
    shares
}

/// Every pixel's distance from land (anything not sea), in yards, up to as far as the painted
/// sea needs ([`ART_SEA`], [`WAVE_REACH`]): a two-pass chamfer distance.
fn shore_distance(terrain: &Terrain, scale: f32) -> Vec<f32> {
    let (width, height) = (terrain.width, terrain.height);
    let far = u32::MAX / 2;
    let mut steps: Vec<u32> = terrain
        .cover
        .iter()
        .map(|cover| if *cover == Cover::Sea { far } else { 0 })
        .collect();
    // 3 a step across, 4 a diagonal one: about a third of a pixel each.
    let forward = [(-1i64, 0i64, 3u32), (-1, -1, 4), (0, -1, 3), (1, -1, 4)];
    let backward = [(1i64, 0i64, 3u32), (1, 1, 4), (0, 1, 3), (-1, 1, 4)];
    let mut pass = |order: &mut dyn Iterator<Item = (usize, usize)>, near: &[(i64, i64, u32)]| {
        for (x, y) in order {
            let mut best = steps[y * width + x];
            for &(dx, dy, cost) in near {
                let (nx, ny) = (x as i64 + dx, y as i64 + dy);
                if (0..width as i64).contains(&nx) && (0..height as i64).contains(&ny) {
                    best = best.min(steps[ny as usize * width + nx as usize].saturating_add(cost));
                }
            }
            steps[y * width + x] = best;
        }
    };
    pass(
        &mut (0..height).flat_map(|y| (0..width).map(move |x| (x, y))),
        &forward,
    );
    pass(
        &mut (0..height)
            .rev()
            .flat_map(|y| (0..width).rev().map(move |x| (x, y))),
        &backward,
    );
    steps
        .into_iter()
        .map(|step| step as f32 / 3.0 / scale)
        .collect()
}

/// Everything a continent's image is made from.
struct World<'a> {
    canvas: &'a Canvas,
    terrain: &'a Terrain,
    owners: &'a Owners,
    arts: &'a [ZoneArt],
    shore: &'a [f32],
}

impl World<'_> {
    /// The world point (yards) at a pixel's centre.
    fn world(&self, px: usize, py: usize) -> (f64, f64) {
        let scale = f64::from(self.canvas.scale);
        (
            f64::from(self.canvas.origin[0]) - (py as f64 + 0.5) / scale,
            f64::from(self.canvas.origin[1]) - (px as f64 + 0.5) / scale,
        )
    }

    /// The zone maps' art at a pixel: their colours times how much of each shows, added up,
    /// and how much shows in all (up to 1). Off the coast, a zone map's own sea gives way to
    /// the painted sea.
    fn art(&self, px: usize, py: usize) -> ([f32; 3], f32) {
        let (sum, shown) = self.all_art(px, py);
        let i = py * self.terrain.width + px;
        let keep = match self.terrain.cover[i] {
            Cover::Sea => 1.0 - smoothstep(between(self.shore[i], ART_SEA[0], ART_SEA[1])),
            _ => 1.0,
        };
        (sum.map(|sum| sum * keep), (shown * keep).min(1.0))
    }

    /// The zone maps' art at a pixel, their sea too, as [`World::art`].
    fn all_art(&self, px: usize, py: usize) -> ([f32; 3], f32) {
        let (x, y) = self.world(px, py);
        let wobble = noise(x / FRAME_WOBBLE_SIZE, y / FRAME_WOBBLE_SIZE, 11);
        let chunk = f64::from(CHUNK_SIZE);
        let half = (CHUNK_GRID / 2) as f64;
        let owners: Vec<(f32, Option<Seen>)> = self
            .owners
            .at(half - y / chunk, half - x / chunk)
            .iter()
            .map(|share| {
                let seen = (share.zone != NOBODY)
                    .then(|| zone_at(self.arts, usize::from(share.zone), px, py, wobble))
                    .flatten();
                (share.weight, seen)
            })
            .collect();
        let (sum, shown) = blend(&owners, || covering(self.arts, px, py, wobble));
        (sum, shown.min(1.0))
    }

    /// The painted colour at a pixel, where no zone map shows, on mottled, grainy paper: land
    /// shaded by its heights, water in the sea's colour, the sea in blotches with wave
    /// strokes along the coasts.
    fn painted(&self, px: usize, py: usize, fields: &Fields) -> [f32; 3] {
        let (x, y) = self.world(px, py);
        let i = py * self.terrain.width + px;
        let paper = 1.0 + MOTTLE * mottle(x, y) + GRAIN * grain(px, py);
        match self.terrain.cover[i] {
            Cover::Land => {
                let shade = self.relief(px, py) * paper;
                fields.land.at(px, py).map(|channel| channel * shade)
            }
            Cover::Water => fields.water.at(px, py).map(|channel| channel * paper),
            Cover::Sea => {
                let shore = self.shore[i];
                let blue = sea_blue(x, y, shore);
                let darken = waves(x, y, shore);
                let colour = fields.water.at(px, py);
                std::array::from_fn(|c| {
                    colour[c] * (1.0 + SEA_TINT[c] * blue) * paper * (1.0 - darken)
                })
            }
        }
    }

    /// How much brighter or darker the ground is for its slope: lit from the north west.
    fn relief(&self, px: usize, py: usize) -> f32 {
        let (width, height) = (self.terrain.width, self.terrain.height);
        let ground = |x: usize, y: usize| self.terrain.ground[y * width + x];
        let here = ground(px, py);
        if here.is_nan() {
            return 1.0;
        }
        let at = |x: usize, y: usize| {
            let value = ground(x, y);
            if value.is_nan() { here } else { value }
        };
        let yards = 1.0 / self.canvas.scale;
        let (west, east) = (
            at(px.saturating_sub(1), py),
            at((px + 1).min(width - 1), py),
        );
        let (north, south) = (
            at(px, py.saturating_sub(1)),
            at(px, (py + 1).min(height - 1)),
        );
        // Rise per yard eastward and southward, exaggerated, steep slopes less.
        let east_rise = (east - west) / (2.0 * yards) * RELIEF_EXAGGERATION;
        let south_rise = (south - north) / (2.0 * yards) * RELIEF_EXAGGERATION;
        let steep = 1.0 / (1.0 + 0.5 * east_rise.hypot(south_rise));
        shade(east_rise * steep, south_rise * steep)
    }
}

/// The light on ground rising `east` and `south` yards a yard, lit from the north west
/// [`RELIEF_LIGHT`] up, against flat ground's: 1 on the flat, more on slopes facing the light.
fn shade(east: f32, south: f32) -> f32 {
    let normal = [-east, -south, 1.0];
    let length = (normal[0] * normal[0] + normal[1] * normal[1] + 1.0).sqrt();
    let (up, across) = RELIEF_LIGHT.to_radians().sin_cos();
    let toward = -across * std::f32::consts::FRAC_1_SQRT_2;
    let lit = ((normal[0] * toward + normal[1] * toward + normal[2] * up) / length).max(0.0);
    1.0 + RELIEF_STRENGTH * (lit / up - 1.0)
}

/// How much bluer (1) or warmer (-1) the painted sea is at a world point `shore` yards out:
/// blotches, bluer near the coasts.
fn sea_blue(x: f64, y: f64, shore: f32) -> f32 {
    let near = 1.0 - between(shore, 0.0, SEA_BLUE_REACH);
    let blotch = 0.6 * noise(x / 1500.0, y / 1500.0, 5) + 0.4 * noise(x / 500.0, y / 500.0, 6);
    2.0 * smoothstep(between(blotch + 0.3 * near, 0.35, 0.85)) - 1.0
}

/// How much wave strokes darken the sea at a world point `shore` yards out: horizontal strokes,
/// broken into dashes, fading out to [`WAVE_REACH`].
fn waves(x: f64, y: f64, shore: f32) -> f32 {
    if shore >= WAVE_REACH {
        return 0.0;
    }
    let line = x / f64::from(WAVE_SPACING);
    let phase = (line - line.floor()) as f32;
    let stroke = (1.0 - (phase - 0.5).abs() / 0.18).clamp(0.0, 1.0);
    let dash = smoothstep(between(noise(y / 40.0, line.floor(), 7), 0.35, 0.55));
    let fade = (1.0 - shore / WAVE_REACH).powf(1.5);
    WAVE_DARKNESS * stroke * dash * fade
}

/// A colour field over the canvas in cells of [`FIELD_CELL`] pixels: the zone maps' colours
/// carried into land and sea they don't show.
struct Field {
    columns: usize,
    rows: usize,
    colours: Vec<[f32; 3]>,
}

impl Field {
    /// The field at a pixel, filtered between the cells' middles.
    fn at(&self, px: usize, py: usize) -> [f32; 3] {
        let cell = FIELD_CELL as f64;
        sample(
            &self.colours,
            self.columns,
            self.rows,
            (px as f64 + 0.5) / cell - 0.5,
            (py as f64 + 0.5) / cell - 0.5,
        )
    }
}

/// The land's colour field and the water's.
struct Fields {
    land: Field,
    water: Field,
}

/// A grid of colours sampled at (`x`, `y`) in cells, filtered between their middles and held at
/// the edges.
fn sample(colours: &[[f32; 3]], columns: usize, rows: usize, x: f64, y: f64) -> [f32; 3] {
    let x = x.clamp(0.0, (columns - 1) as f64);
    let y = y.clamp(0.0, (rows - 1) as f64);
    let (x0, y0) = (x.floor() as usize, y.floor() as usize);
    let (x1, y1) = ((x0 + 1).min(columns - 1), (y0 + 1).min(rows - 1));
    let (tx, ty) = ((x - x0 as f64) as f32, (y - y0 as f64) as f32);
    let at = |x: usize, y: usize| colours[y * columns + x];
    std::array::from_fn(|i| {
        let top = at(x0, y0)[i] + (at(x1, y0)[i] - at(x0, y0)[i]) * tx;
        let bottom = at(x0, y1)[i] + (at(x1, y1)[i] - at(x0, y1)[i]) * tx;
        top + (bottom - top) * ty
    })
}

/// Cells' colours and how much of each is known: each cell's mean of colour times weight, and
/// its mean weight (0 to 1).
struct Known {
    columns: usize,
    rows: usize,
    sums: Vec<[f32; 3]>,
    weights: Vec<f32>,
}

/// Fills in every cell (pull-push): a cell fully known keeps its colour, and the rest of each
/// cell's weight takes the colour of the coarser cells round it, so colours carry smoothly
/// into the unknown. With nothing known at all, everything is `fallback`.
fn pull_push(known: &Known, fallback: [f32; 3]) -> Vec<[f32; 3]> {
    let Known {
        columns,
        rows,
        sums,
        weights,
    } = known;
    let (columns, rows) = (*columns, *rows);
    if columns <= 1 && rows <= 1 {
        let weight = weights.first().copied().unwrap_or(0.0);
        let sum = sums.first().copied().unwrap_or([0.0; 3]);
        return vec![if weight > 0.0 {
            sum.map(|channel| channel / weight)
        } else {
            fallback
        }];
    }
    let (coarse_columns, coarse_rows) = (columns.div_ceil(2), rows.div_ceil(2));
    let mut coarse = Known {
        columns: coarse_columns,
        rows: coarse_rows,
        sums: vec![[0.0; 3]; coarse_columns * coarse_rows],
        weights: vec![0.0; coarse_columns * coarse_rows],
    };
    for cy in 0..coarse_rows {
        for cx in 0..coarse_columns {
            let mut count = 0.0;
            let c = cy * coarse_columns + cx;
            for (x, y) in [
                (2 * cx, 2 * cy),
                (2 * cx + 1, 2 * cy),
                (2 * cx, 2 * cy + 1),
                (2 * cx + 1, 2 * cy + 1),
            ] {
                if x < columns && y < rows {
                    for (sum, add) in coarse.sums[c].iter_mut().zip(sums[y * columns + x]) {
                        *sum += add;
                    }
                    coarse.weights[c] += weights[y * columns + x];
                    count += 1.0;
                }
            }
            coarse.sums[c] = coarse.sums[c].map(|sum| sum / count);
            coarse.weights[c] /= count;
        }
    }
    let filled = pull_push(&coarse, fallback);
    let mut colours = Vec::with_capacity(columns * rows);
    for y in 0..rows {
        for x in 0..columns {
            let i = y * columns + x;
            let rest = (1.0 - weights[i]).max(0.0);
            let below = sample(
                &filled,
                coarse_columns,
                coarse_rows,
                (x as f64 + 0.5) / 2.0 - 0.5,
                (y as f64 + 0.5) / 2.0 - 0.5,
            );
            let own = if weights[i] > 1.0 {
                sums[i].map(|sum| sum / weights[i])
            } else {
                sums[i]
            };
            colours.push(std::array::from_fn(|c| own[c] + rest * below[c]));
        }
    }
    colours
}

/// The continent's image, in two passes: the zone maps' colours summed into the land's and the
/// water's fields, then every pixel: the zone maps' art over what's painted where they don't
/// show.
fn compose(world: &World, threads: usize) -> RgbImage {
    let (width, height) = (world.terrain.width, world.terrain.height);
    let (columns, rows) = (width.div_ceil(FIELD_CELL), height.div_ceil(FIELD_CELL));
    // Pass 1: each thread sums whole rows of cells.
    let band = rows.div_ceil(threads).max(1);
    let bands: Vec<(Known, Known)> = scope(|scope| {
        let handles: Vec<_> = (0..rows)
            .step_by(band)
            .map(|first| {
                let last = (first + band).min(rows);
                scope.spawn(move || field_rows(world, columns, first..last))
            })
            .collect();
        handles
            .into_iter()
            .map(|handle| handle.join().expect("a field thread failed"))
            .collect()
    });
    let mut land = Known {
        columns,
        rows,
        sums: Vec::with_capacity(columns * rows),
        weights: Vec::with_capacity(columns * rows),
    };
    let mut water = Known {
        columns,
        rows,
        sums: Vec::with_capacity(columns * rows),
        weights: Vec::with_capacity(columns * rows),
    };
    for (band_land, band_water) in bands {
        land.sums.extend(band_land.sums);
        land.weights.extend(band_land.weights);
        water.sums.extend(band_water.sums);
        water.weights.extend(band_water.weights);
    }
    let fallback_land = [190.0, 160.0, 115.0];
    let fallback_water = [140.0, 150.0, 140.0];
    let fields = Fields {
        land: Field {
            columns,
            rows,
            colours: pull_push(&land, fallback_land),
        },
        water: Field {
            columns,
            rows,
            colours: pull_push(&water, fallback_water),
        },
    };
    // Pass 2: each thread paints whole rows of pixels.
    let mut buffer = vec![0u8; width * height * 3];
    let rows_each = height.div_ceil(threads).max(1);
    let fields = &fields;
    scope(|scope| {
        for (band, out) in buffer.chunks_mut(rows_each * width * 3).enumerate() {
            scope.spawn(move || {
                let first = band * rows_each;
                for (row, line) in out.chunks_mut(width * 3).enumerate() {
                    let py = first + row;
                    for (px, pixel) in line.chunks_mut(3).enumerate() {
                        let (art, shown) = world.art(px, py);
                        let rest = 1.0 - shown;
                        let painted = if rest > 0.0 {
                            world.painted(px, py, fields)
                        } else {
                            [0.0; 3]
                        };
                        for c in 0..3 {
                            pixel[c] = (art[c] + rest * painted[c]).round().clamp(0.0, 255.0) as u8;
                        }
                    }
                }
            });
        }
    });
    RgbImage::from_raw(width as u32, height as u32, buffer).expect("the buffer fits the image")
}

/// The land's and the water's known colours over cell rows `range`.
fn field_rows(world: &World, columns: usize, range: std::ops::Range<usize>) -> (Known, Known) {
    let (width, height) = (world.terrain.width, world.terrain.height);
    let cells = columns * range.len();
    let empty = || Known {
        columns,
        rows: range.len(),
        sums: vec![[0.0; 3]; cells],
        weights: vec![0.0; cells],
    };
    let (mut land, mut water) = (empty(), empty());
    let mut counts = vec![0.0f32; cells];
    for (row, cell_row) in range.clone().enumerate() {
        for py in cell_row * FIELD_CELL..((cell_row + 1) * FIELD_CELL).min(height) {
            for px in 0..width {
                let c = row * columns + px / FIELD_CELL;
                counts[c] += 1.0;
                let i = py * width + px;
                let (field, (art, shown)) = match world.terrain.cover[i] {
                    Cover::Land => (&mut land, world.art(px, py)),
                    Cover::Water => (&mut water, world.art(px, py)),
                    // The sea's colour from the zone maps' sea off their coasts: nearer in are
                    // the lines they draw along them, farther out some paint bare paper.
                    Cover::Sea if (SEA_SAMPLE[0]..SEA_SAMPLE[1]).contains(&world.shore[i]) => {
                        (&mut water, world.all_art(px, py))
                    }
                    Cover::Sea => continue,
                };
                for (sum, add) in field.sums[c].iter_mut().zip(art) {
                    *sum += add;
                }
                field.weights[c] += shown;
            }
        }
    }
    for field in [&mut land, &mut water] {
        for (c, count) in counts.iter().enumerate() {
            if *count > 0.0 {
                field.sums[c] = field.sums[c].map(|sum| sum / count);
                field.weights[c] /= count;
            }
        }
    }
    (land, water)
}

/// Whose land each pixel is: the zone map with the largest share in a colour of its own, land
/// nobody's grey, water and sea blue.
fn owners_image(world: &World) -> RgbImage {
    let (width, height) = (world.terrain.width, world.terrain.height);
    RgbImage::from_fn(width as u32, height as u32, |px, py| {
        let (px, py) = (px as usize, py as usize);
        let i = py * width + px;
        if world.terrain.cover[i] != Cover::Land {
            return Rgb([60, 90, 140]);
        }
        let (x, y) = world.world(px, py);
        let chunk = f64::from(CHUNK_SIZE);
        let half = (CHUNK_GRID / 2) as f64;
        let shares = world.owners.at(half - y / chunk, half - x / chunk);
        let top = shares
            .iter()
            .max_by(|a, b| a.weight.total_cmp(&b.weight).then(b.zone.cmp(&a.zone)));
        match top {
            Some(share) if share.zone != NOBODY => {
                let tone =
                    |seed: u64| (80.0 + 170.0 * noise_hash(i64::from(share.zone), 0, seed)) as u8;
                Rgb([tone(1), tone(2), tone(3)])
            }
            _ => Rgb([128, 128, 128]),
        }
    })
}

/// 0 at `low`, 1 at `high`, in between linearly, held outside.
fn between(value: f32, low: f32, high: f32) -> f32 {
    ((value - low) / (high - low)).clamp(0.0, 1.0)
}

/// A smooth step from 0 to 1 over 0 to 1.
fn smoothstep(t: f32) -> f32 {
    t * t * (3.0 - 2.0 * t)
}

/// A number in 0..1 from a lattice point and a seed, the same every time.
fn noise_hash(x: i64, y: i64, seed: u64) -> f32 {
    let mut hash = (x as u64).wrapping_mul(0x9E37_79B9_7F4A_7C15)
        ^ (y as u64).wrapping_mul(0xC2B2_AE3D_27D4_EB4F)
        ^ seed.wrapping_mul(0x1656_67B1_9E37_79F9);
    hash ^= hash >> 33;
    hash = hash.wrapping_mul(0xFF51_AFD7_ED55_8CCD);
    hash ^= hash >> 33;
    hash = hash.wrapping_mul(0xC4CE_B9FE_1A85_EC53);
    hash ^= hash >> 33;
    (hash >> 40) as f32 / (1u64 << 24) as f32
}

/// The paper's grain at a pixel, about -0.5 to 0.5: every pixel its own.
fn grain(px: usize, py: usize) -> f32 {
    noise_hash(px as i64, py as i64, 9) - 0.5
}

/// Smooth value noise in 0..1 at a point in lattice units.
fn noise(x: f64, y: f64, seed: u64) -> f32 {
    let (x0, y0) = (x.floor(), y.floor());
    let (tx, ty) = (smoothstep((x - x0) as f32), smoothstep((y - y0) as f32));
    let (ix, iy) = (x0 as i64, y0 as i64);
    let top =
        noise_hash(ix, iy, seed) + (noise_hash(ix + 1, iy, seed) - noise_hash(ix, iy, seed)) * tx;
    let bottom = noise_hash(ix, iy + 1, seed)
        + (noise_hash(ix + 1, iy + 1, seed) - noise_hash(ix, iy + 1, seed)) * tx;
    top + (bottom - top) * ty
}

/// The paper's mottle at a world point (yards), about -0.5 to 0.5: noise at three sizes.
fn mottle(x: f64, y: f64) -> f32 {
    0.5 * noise(x / 400.0, y / 400.0, 1)
        + 0.3 * noise(x / 120.0, y / 120.0, 2)
        + 0.2 * noise(x / 1200.0, y / 1200.0, 3)
        - 0.5
}

#[cfg(test)]
mod tests {
    use image::Rgba;

    use super::*;

    fn art(id: u32, rect: Rect, colour: [u8; 4]) -> ZoneArt {
        ZoneArt {
            id,
            art: RgbaImage::from_pixel(rect.width, rect.height, Rgba(colour)),
            rect,
            zone: None,
        }
    }

    fn rect(left: i32, top: i32, width: u32, height: u32) -> Rect {
        Rect {
            left,
            top,
            width,
            height,
        }
    }

    #[test]
    fn areas_belong_to_their_zone_map_or_their_parents() {
        let arts = [
            art(1411, rect(0, 0, 10, 10), [0; 4]),
            art(1413, rect(0, 0, 10, 10), [0; 4]),
            art(1454, rect(0, 0, 10, 10), [0; 4]),
        ];
        let areas = Areas {
            maps: BTreeMap::from([(14, 1411), (17, 1413), (1637, 1454), (2257, 0)]),
            parents: BTreeMap::from([(362, 14), (9000, 9001)]),
        };
        assert_eq!(areas.owner(14, &arts), Some(0));
        assert_eq!(areas.owner(17, &arts), Some(1));
        assert_eq!(areas.owner(1637, &arts), Some(2));
        // Razor Hill isn't in the first table here: through its parent, Durotar.
        assert_eq!(areas.owner(362, &arts), Some(0));
        assert_eq!(areas.owner(2257, &arts), None);
        assert_eq!(areas.owner(9000, &arts), None);
        assert_eq!(areas.owner(70_000, &arts), None);
    }

    #[test]
    fn a_zone_map_fades_in_past_its_border_as_far_in_as_the_wobble_has_it() {
        // 1002 pixels of art over 100 on the canvas: 10 art pixels a canvas pixel.
        let zone = art(1, rect(10, 20, 100, 100), [200, 100, 50, 255]);
        let cover = |px: usize, wobble: f32| zone.at(px, 70, wobble).map(|seen| seen.cover);
        assert_eq!(cover(5, 0.0), None);
        // The border: none of it.
        assert_eq!(cover(11, 0.0), Some(0.0));
        let fading = cover(14, 0.0).expect("on the map");
        assert!(fading > 0.0 && fading < 1.0, "{fading}");
        assert!(cover(14, 1.0) < Some(fading));
        assert_eq!(cover(60, 1.0), Some(1.0));
        let seen = zone.at(60, 70, 0.0).expect("on the map");
        assert_eq!(seen.colour, [200.0, 100.0, 50.0]);
    }

    #[test]
    fn a_city_is_drawn_from_its_zones_map_where_that_reaches() {
        let mut arts = vec![
            art(1411, rect(0, 0, 100, 100), [10, 10, 10, 255]),
            art(1454, rect(50, 50, 100, 100), [200, 200, 200, 255]),
        ];
        arts[1].zone = Some(0);
        let colour = |px: usize| zone_at(&arts, 1, px, 70, 0.0).map(|seen| seen.colour);
        assert_eq!(colour(70), Some([10.0; 3]));
        // Past the zone's map, the city's own.
        assert_eq!(colour(120), Some([200.0; 3]));
        // Other places aren't drawn from a city's map.
        assert_eq!(
            covering(&arts, 120, 70, 0.0).map(|(colour, _)| colour),
            None
        );
    }

    #[test]
    fn where_the_owners_maps_end_the_others_there_fill_in() {
        let seen = |colour: f32, cover: f32| {
            Some(Seen {
                colour: [colour; 3],
                cover,
                depth: 100.0,
            })
        };
        // A zone's own map shows fully.
        assert_eq!(blend(&[(1.0, seen(50.0, 1.0))], || None), ([50.0; 3], 1.0));
        // Past its frame, the paint shows unless another map is there.
        assert_eq!(blend(&[(1.0, seen(50.0, 0.4))], || None), ([20.0; 3], 0.4));
        let (sum, shown) = blend(&[(0.5, seen(50.0, 0.0)), (0.5, seen(100.0, 1.0))], || {
            Some(([100.0; 3], 1.0))
        });
        assert_eq!((sum, shown), ([100.0; 3], 1.0));
        // Land nobody owns.
        assert_eq!(
            blend(&[(1.0, None)], || Some(([30.0; 3], 0.5))),
            ([15.0; 3], 0.5)
        );
    }

    #[test]
    fn the_map_deepest_inside_its_frame_shows_foremost() {
        let arts = [
            art(1, rect(0, 0, 100, 100), [10, 10, 10, 255]),
            art(2, rect(80, 0, 100, 100), [210, 210, 210, 255]),
        ];
        // Near the first's edge, well inside the second's.
        let (colour, cover) = covering(&arts, 95, 50, 0.0).expect("both are there");
        assert!(colour[0] > 150.0, "{colour:?}");
        assert_eq!(cover, 1.0);
        assert_eq!(covering(&arts, 300, 50, 0.0), None);
    }

    #[test]
    fn owners_blend_across_a_border_and_add_up_to_one() {
        // Zone 0 west of column 12, zone 1 east of it; off the grid is nobody's.
        let side = 24;
        let owner: Vec<u16> = (0..side * side)
            .map(|i| if i % side < 12 { 0 } else { 1 })
            .collect();
        let shares = blur(&owner, side);
        let deep = shares[12 * side + 6];
        assert_eq!(deep[0].zone, 0);
        assert!(deep[0].weight > 0.99, "{deep:?}");
        let border = shares[12 * side + 11];
        let total: f32 = border.iter().map(|share| share.weight).sum();
        assert!((total - 1.0).abs() < 1e-5);
        let of = |zone: u16| {
            border
                .iter()
                .filter(|share| share.zone == zone)
                .map(|share| share.weight)
                .sum::<f32>()
        };
        assert!(of(0) > of(1) && of(1) > 0.2, "{border:?}");
    }

    #[test]
    fn the_shore_is_measured_from_land_across_the_sea() {
        let width = 6;
        let terrain = Terrain {
            width,
            height: 1,
            ground: vec![0.0; width],
            cover: vec![
                Cover::Land,
                Cover::Sea,
                Cover::Sea,
                Cover::Sea,
                Cover::Water,
                Cover::Sea,
            ],
            areas: Vec::new(),
            sea_kind: None,
        };
        // Half a pixel a yard: a pixel is two yards.
        let shore = shore_distance(&terrain, 0.5);
        assert_eq!(shore, vec![0.0, 2.0, 4.0, 2.0, 0.0, 2.0]);
    }

    #[test]
    fn pull_push_keeps_known_colours_and_carries_them_into_the_unknown() {
        let known = Known {
            columns: 4,
            rows: 1,
            sums: vec![[100.0; 3], [0.0; 3], [0.0; 3], [50.0, 100.0, 150.0]],
            weights: vec![1.0, 0.0, 0.0, 1.0],
        };
        let filled = pull_push(&known, [0.0; 3]);
        assert_eq!(filled[0], [100.0; 3]);
        assert_eq!(filled[3], [50.0, 100.0, 150.0]);
        for cell in &filled[1..3] {
            assert!(cell.iter().all(|c| (50.0..=150.0).contains(c)), "{cell:?}");
        }
        let nothing = Known {
            columns: 2,
            rows: 2,
            sums: vec![[0.0; 3]; 4],
            weights: vec![0.0; 4],
        };
        assert_eq!(
            pull_push(&nothing, [1.0, 2.0, 3.0]),
            vec![[1.0, 2.0, 3.0]; 4]
        );
    }

    #[test]
    fn slopes_facing_the_light_are_lighter() {
        assert!((shade(0.0, 0.0) - 1.0).abs() < 1e-6);
        // Rising eastward faces west, toward the light.
        assert!(shade(0.5, 0.0) > 1.0);
        assert!(shade(-0.5, 0.0) < 1.0);
        assert!(shade(0.0, -0.5) < 1.0);
        // Facing it squarely, lighter still.
        assert!(shade(1.0, 1.0) > shade(0.5, 0.0));
    }

    #[test]
    fn the_sea_is_bluer_near_the_coasts() {
        let points = (0..200).map(|i| (f64::from(i) * 97.0, f64::from(i) * -61.0));
        let mean = |shore: f32| {
            points
                .clone()
                .map(|(x, y)| sea_blue(x, y, shore))
                .sum::<f32>()
                / 200.0
        };
        assert!(mean(0.0) > mean(SEA_BLUE_REACH) + 0.2);
        for (x, y) in points.clone() {
            assert!((-1.0..=1.0).contains(&sea_blue(x, y, 300.0)));
        }
    }

    #[test]
    fn waves_lie_along_the_shore_and_fade_out() {
        let near = (0..60)
            .flat_map(|i| {
                (0..40).map(move |j| waves(f64::from(i) * 0.5, f64::from(j) * 10.0, 10.0))
            })
            .fold(0.0f32, f32::max);
        assert!(near > 0.1, "{near}");
        assert_eq!(waves(7.5, 10.0, WAVE_REACH), 0.0);
        assert!(waves(7.5, 10.0, 200.0) <= waves(7.5, 10.0, 10.0));
    }

    #[test]
    fn the_noise_is_the_same_every_time_and_in_range() {
        assert_eq!(noise(3.3, 4.4, 1), noise(3.3, 4.4, 1));
        assert_ne!(noise(3.3, 4.4, 1), noise(3.3, 4.4, 2));
        for i in 0..100 {
            let value = mottle(f64::from(i) * 13.7, f64::from(i) * -7.1);
            assert!((-0.5..=0.5).contains(&value), "{value}");
        }
    }

    #[test]
    fn pixels_on_a_tile_are_those_whose_middles_lie_on_it() {
        // Two pixels a yard: a tile 10 yards on from 5 yards in holds pixels 10 to 29.
        assert_eq!(pixels(5.0, 10.0, 2.0, 100), 10..30);
        assert_eq!(pixels(-5.0, 10.0, 2.0, 100), 0..10);
        assert_eq!(pixels(45.0, 10.0, 2.0, 100), 90..100);
        assert_eq!(pixels(60.0, 10.0, 2.0, 100), 100..100);
    }
}

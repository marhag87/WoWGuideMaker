//! `wgm terrain ...`: reading the client's map data (see `docs/pathfinding.md`).

use std::collections::BTreeMap;
use std::error::Error;
use std::fmt::Write as _;
use std::path::PathBuf;

use clap::Args;
use clap::Subcommand;
use image::Rgb;
use image::RgbImage;
use terrain::adt::Sample;
use terrain::adt::Tile;
use terrain::adt::liquid_name;
use terrain::casc::Storage;
use terrain::coords::CHUNKS;
use terrain::coords::TILE_SIZE;
use terrain::coords::TILES;
use terrain::coords::TileId;
use terrain::wdt::Wdt;
use terrain::wdt::known_wdt;

#[derive(Debug, Args)]
pub struct ClientArgs {
    /// The Battle.net install: the folder with `.build.info` and `Data/`
    /// (e.g. `D:\Games\World of Warcraft`).
    #[arg(long)]
    client: PathBuf,
    /// The product in that install.
    #[arg(long, default_value = "wowf")]
    product: String,
    /// The continent's folder name under `World/Maps` (`Kalimdor`, `Azeroth`).
    #[arg(long, default_value = "Kalimdor")]
    map: String,
    /// The continent's WDT by FileDataID, for maps the tool doesn't know.
    #[arg(long)]
    wdt: Option<u32>,
    /// Where tiles' walk grids are kept once built, a file each, to be read back instead of
    /// built again (until the grid code, the walk rules or the client's build change).
    #[arg(long, default_value = "out/grid-cache")]
    grid_cache: PathBuf,
    /// Build every tile's walk grid from the client, neither reading nor writing the cache.
    #[arg(long)]
    no_grid_cache: bool,
}

impl ClientArgs {
    /// The grid cache's folder, unless it's turned off.
    pub(crate) fn grid_cache(&self) -> Option<PathBuf> {
        (!self.no_grid_cache).then(|| self.grid_cache.clone())
    }

    /// The map, as the grid cache names its sets: the folder name, and the WDT when given.
    pub(crate) fn map_label(&self) -> String {
        match self.wdt {
            Some(wdt) => format!("{}.{wdt}", self.map),
            None => self.map.clone(),
        }
    }
}

#[derive(Debug, Subcommand)]
pub enum TerrainCommand {
    /// List the continent's tiles (from its WDT).
    Tiles {
        #[command(flatten)]
        client: ClientArgs,
        /// Also decode every tile and print totals (checks the decoder on the whole map).
        #[arg(long)]
        decode: bool,
    },
    /// Decode one tile: terrain heights, holes and water.
    Tile {
        #[command(flatten)]
        client: ClientArgs,
        /// The tile as `X_Y` (column_row, as in the file names), e.g. `39_33`.
        #[arg(long, conflicts_with = "at")]
        tile: Option<TileId>,
        /// A world point (`x,y`, yards, x north and y west) whose tile to decode.
        #[arg(long, allow_hyphen_values = true, value_parser = parse_point)]
        at: Option<(f32, f32)>,
        /// World points (`x,y`) to sample: ground, water level and depth.
        #[arg(long = "point", allow_hyphen_values = true, value_parser = parse_point)]
        points: Vec<(f32, f32)>,
        /// Print one chunk's header, heights and liquid layers (`ROW,COLUMN`, 0-15).
        #[arg(long = "chunk", value_parser = parse_chunk)]
        chunks: Vec<(usize, usize)>,
        /// Print the tile as text, a character per ~8 yards.
        #[arg(long)]
        text: bool,
        /// List the models placed on the tile within this many yards of each `--point` (all
        /// of them without points).
        #[arg(long)]
        objects: Option<f32>,
        /// Write a picture of the tile (north up): land shaded by height, water blue by
        /// depth, holes magenta.
        #[arg(long)]
        png: Option<PathBuf>,
    },
    /// The fastest way on foot between two points, over terrain and water.
    Path(crate::terrain_path::PathArgs),
    /// Plan the routes to check in game and write them for the WoWGuideMakerPath addon.
    Addon(crate::terrain_path::AddonArgs),
    /// Check runs recorded by the WoWGuideMakerPath addon against the walk grid.
    Track(crate::terrain_track::TrackArgs),
    /// Build the navigation graph of a continent from the walk grid.
    Graph(crate::terrain_graph::GraphArgs),
    /// Put navigation graphs into a dataset.
    Attach(crate::terrain_graph::AttachArgs),
    /// Give a navigation graph a spot on each zeppelin's and airship's boarding floor (a
    /// tower's top, a platform off a cliff), so routes to the dock go up to it rather than to
    /// the ground below; and one on the floor at each NPC teleport's spots (Sanath Lim-yo's
    /// up Archmage Xylem's tower), so routes start and end there.
    Docks(crate::terrain_graph::DocksArgs),
    /// Compare the navigation graph's lengths with the walk grid's, for the check routes.
    Compare(crate::terrain_graph::CompareArgs),
    /// Find the client's maps: every WDT, with its FileDataID and where its tiles are. For
    /// maps whose folder name the client no longer lists (Forever's own, like Zephras Isle).
    Maps {
        #[command(flatten)]
        client: ClientArgs,
    },
    /// Write a navigation graph again in the current format (it reads every older one), so
    /// an old graph needn't be built again.
    Recode {
        /// The graph to read.
        #[arg(long)]
        navigation: PathBuf,
        /// Where to write it.
        #[arg(long)]
        out: PathBuf,
        /// Also drop what the walkable network can't reach or get back from (see `NavGraph::prune`).
        #[arg(long)]
        prune: bool,
    },
    /// The way on foot over the navigation graph between two points, and why there's none.
    Way(crate::terrain_graph::WayArgs),
    /// How two navigation graphs of a map differ, however their nodes are numbered: a full
    /// build against an area rebuilt into one, or before and after a fix.
    Diff(crate::terrain_graph::DiffArgs),
    /// How open the walk grid is, cluster by cluster: open ground, rough, walls, water.
    Survey(crate::terrain_survey::SurveyArgs),
    /// Print the walk grid's surfaces in the cells around a point.
    Cells {
        #[command(flatten)]
        client: ClientArgs,
        /// The world point `x,y`.
        #[arg(long, allow_hyphen_values = true, value_parser = parse_point)]
        at: (f32, f32),
        /// Cells on each side of it.
        #[arg(long, default_value_t = 2)]
        radius: u32,
        /// Walk out from the surface nearest this height instead, within `--radius` cells:
        /// draws what's reached and lists why the steps off its edge are refused.
        #[arg(long, allow_hyphen_values = true)]
        flood: Option<f32>,
        /// With `--flood`: walk out from this point `x,y,z` too, and list the refused steps
        /// from the first area into this one (why one can't walk from there to here).
        #[arg(long, allow_hyphen_values = true, value_parser = parse_point3)]
        toward: Option<(f32, f32, Option<f32>)>,
        /// With `--flood`: draw the window, a pixel a cell (north up): the area red, the one
        /// reached from `--toward` green, other ground grey by height.
        #[arg(long)]
        png: Option<PathBuf>,
        /// List each cell's surfaces with the top of the solid near each of its corners
        /// (what a diagonal step past the corner checks).
        #[arg(long, conflicts_with = "flood")]
        corners: bool,
    },
    /// Print a model's collision mesh: size and bounds.
    Model {
        #[command(flatten)]
        client: ClientArgs,
        /// The model's FileDataID.
        file: u32,
        /// It's a WMO (root file), not an M2.
        #[arg(long)]
        wmo: bool,
    },
}

/// A world point `x,y,z`, the height optional.
pub(crate) fn parse_point3(text: &str) -> Result<(f32, f32, Option<f32>), String> {
    let bad = || format!("{text:?} isn't a world point x,y or x,y,z");
    let parts: Vec<&str> = text.split(',').collect();
    let number = |part: &str| part.trim().parse::<f32>().map_err(|_| bad());
    match parts.as_slice() {
        [x, y] => Ok((number(x)?, number(y)?, None)),
        [x, y, z] => Ok((number(x)?, number(y)?, Some(number(z)?))),
        _ => Err(bad()),
    }
}

pub(crate) fn parse_point(text: &str) -> Result<(f32, f32), String> {
    let bad = || format!("{text:?} isn't a world point x,y");
    let (x, y) = text.split_once(',').ok_or_else(bad)?;
    Ok((
        x.trim().parse().map_err(|_| bad())?,
        y.trim().parse().map_err(|_| bad())?,
    ))
}

fn parse_chunk(text: &str) -> Result<(usize, usize), String> {
    let bad = || format!("{text:?} isn't a chunk ROW,COLUMN (0-15)");
    let (row, column) = text.split_once(',').ok_or_else(bad)?;
    let row: usize = row.trim().parse().map_err(|_| bad())?;
    let column: usize = column.trim().parse().map_err(|_| bad())?;
    if row >= CHUNKS || column >= CHUNKS {
        return Err(bad());
    }
    Ok((row, column))
}

pub fn run(command: TerrainCommand) -> Result<(), Box<dyn Error>> {
    match command {
        TerrainCommand::Path(args) => crate::terrain_path::run(args),
        TerrainCommand::Track(args) => crate::terrain_track::run(args),
        TerrainCommand::Graph(args) => crate::terrain_graph::graph(args),
        TerrainCommand::Attach(args) => crate::terrain_graph::attach(args),
        TerrainCommand::Docks(args) => crate::terrain_graph::docks(args),
        TerrainCommand::Compare(args) => crate::terrain_graph::compare(args),
        TerrainCommand::Way(args) => crate::terrain_graph::way(args),
        TerrainCommand::Diff(args) => crate::terrain_graph::diff(args),
        TerrainCommand::Survey(args) => crate::terrain_survey::survey(args),
        TerrainCommand::Maps { client } => maps(&client),
        TerrainCommand::Recode {
            navigation,
            out,
            prune,
        } => {
            let mut graph = crate::terrain_graph::read_graph(&navigation)?;
            if prune {
                let (nodes, edges) = (graph.nodes.len(), graph.edges.len());
                let pruned = graph.prune();
                println!(
                    "pruned {} of {nodes} nodes and {} of {edges} edges; {} spots cut off",
                    pruned.nodes, pruned.edges, pruned.spots
                );
            }
            let bytes = graph.encode();
            std::fs::write(&out, &bytes).map_err(|error| format!("{}: {error}", out.display()))?;
            println!(
                "{}: {:.1} MB -> {}: {:.1} MB",
                navigation.display(),
                std::fs::metadata(&navigation)?.len() as f64 / 1e6,
                out.display(),
                bytes.len() as f64 / 1e6
            );
            Ok(())
        }
        TerrainCommand::Cells {
            client,
            at,
            radius,
            flood,
            toward,
            png,
            corners,
        } => match flood {
            Some(z) => crate::terrain_path::flood(&client, at, z, toward, radius, png.as_deref()),
            None => crate::terrain_path::cells(&client, at, radius, corners),
        },
        TerrainCommand::Model { client, file, wmo } => {
            let storage = Storage::open(&client.client, &client.product)?;
            let data = storage.read_file(file)?;
            let mesh = if wmo {
                let mut mesh = terrain::models::Mesh::default();
                for group in terrain::models::wmo_groups(&data)? {
                    let (part, flags) =
                        terrain::models::wmo_group_collision(&storage.read_file(group)?)?;
                    println!(
                        "group {group}: {} triangles, flags {flags:#x}",
                        part.triangles.len()
                    );
                    mesh.extend(&part);
                }
                mesh
            } else {
                terrain::models::m2_collision(&data)?
            };
            println!(
                "{file}: {} bytes, {} collision vertices, {} triangles",
                data.len(),
                mesh.vertices.len(),
                mesh.triangles.len()
            );
            if let Some((low, high)) = mesh.bounds() {
                println!("bounds {low:?} to {high:?}");
            }
            Ok(())
        }
        TerrainCommand::Addon(args) => crate::terrain_path::addon(args),
        TerrainCommand::Tiles { client, decode } => {
            let (storage, wdt) = open(&client)?;
            print!("{}", tile_list(&storage, &client.map, &wdt));
            if decode {
                print!("{}", decode_all(&storage, &wdt));
            }
            Ok(())
        }
        TerrainCommand::Tile {
            client,
            tile,
            at,
            points,
            chunks,
            text,
            objects,
            png,
        } => {
            let off_map = "the point is off the map";
            let id = match (tile, at.or(points.first().copied())) {
                (Some(tile), _) => tile,
                (None, Some((x, y))) => TileId::containing(x, y).ok_or(off_map)?,
                (None, None) => return Err("give --tile, --at or a --point".into()),
            };
            let (storage, wdt) = open(&client)?;
            let entry = wdt
                .tile(id)
                .ok_or_else(|| format!("{} has no tile {id}", client.map))?;
            let tile = Tile::parse(id, &storage.read_file(entry.root)?)?;
            print!("{}", tile_report(&client.map, entry.root, &tile));
            for (x, y) in &points {
                println!("{}", point_report(&tile, *x, *y));
            }
            for (row, column) in chunks {
                print!("{}", chunk_report(&tile, row, column));
            }
            if let Some(radius) = objects {
                let placements = terrain::objects::parse(&storage.read_file(entry.obj0)?)?;
                print!("{}", objects_report(&placements, &points, radius));
            }
            if text {
                print!("{}", tile_text(&tile));
            }
            if let Some(path) = png {
                tile_image(&tile).save(&path)?;
                println!("wrote {}", path.display());
            }
            Ok(())
        }
    }
}

pub(crate) fn open(client: &ClientArgs) -> Result<(Storage, Wdt), Box<dyn Error>> {
    let storage = Storage::open(&client.client, &client.product)?;
    let map = &client.map;
    let file = client
        .wdt
        .or_else(|| known_wdt(map))
        .or_else(|| storage.file_id(&format!("World/Maps/{map}/{map}.wdt")))
        .ok_or_else(|| format!("don't know {map}'s WDT; give its FileDataID with --wdt"))?;
    let wdt = Wdt::parse(&storage.read_file(file)?)?;
    Ok((storage, wdt))
}

/// Every WDT in the install: files the size of a WDT with tiles (its MAIN and MAID tables
/// take 160 KiB whatever the map) that parse as one.
fn maps(client: &ClientArgs) -> Result<(), Box<dyn Error>> {
    let storage = Storage::open(&client.client, &client.product)?;
    let files = storage.files();
    println!("{} files; WDTs:", files.len());
    for file in files {
        let Some(size) = storage.file_size(file)? else {
            continue;
        };
        if !(140_000..4_000_000).contains(&size) {
            continue;
        }
        let Ok(data) = storage.read_file(file) else {
            continue;
        };
        let Ok(wdt) = Wdt::parse(&data) else {
            continue;
        };
        if wdt.tiles.is_empty() {
            continue;
        }
        let rows = wdt.tiles.iter().map(|tile| tile.id.y);
        let columns = wdt.tiles.iter().map(|tile| tile.id.x);
        let (top, bottom) = (rows.clone().min().unwrap_or(0), rows.max().unwrap_or(0));
        let (left, right) = (
            columns.clone().min().unwrap_or(0),
            columns.max().unwrap_or(0),
        );
        // World x falls going south (down the rows), y going east (along the columns).
        let world = |tile: u8| TILES as f32 / 2.0 * TILE_SIZE - f32::from(tile) * TILE_SIZE;
        println!(
            "  {file}: {} tiles, columns {left}-{right}, rows {top}-{bottom}; x {:.0} to {:.0}, y {:.0} to {:.0}",
            wdt.tiles.len(),
            world(bottom + 1),
            world(top),
            world(right + 1),
            world(left),
        );
    }
    Ok(())
}

fn tile_list(storage: &Storage, map: &str, wdt: &Wdt) -> String {
    let mut out = String::new();
    let _ = writeln!(
        out,
        "{} {} ({}), {} files",
        storage.build.product,
        storage.build.version,
        storage.build_name.as_deref().unwrap_or("?"),
        storage.file_count()
    );
    let _ = writeln!(
        out,
        "{map}: {} tiles (WDT flags {:#x}); `#` has a tile, column X left to right, row Y down",
        wdt.tiles.len(),
        wdt.flags
    );
    let header: String = (0..TILES)
        .map(|x| char::from(b'0' + (x % 10) as u8))
        .collect();
    let _ = writeln!(out, "   {header}");
    for y in 0..TILES {
        let row: String = (0..TILES)
            .map(|x| {
                let id = TileId {
                    x: x as u8,
                    y: y as u8,
                };
                if wdt.tile(id).is_some() { '#' } else { '.' }
            })
            .collect();
        let _ = writeln!(out, "{y:2} {row}");
    }
    let missing = wdt
        .tiles
        .iter()
        .filter(|tile| tile.root == 0 || !storage.has_file(tile.root))
        .count();
    if missing > 0 {
        let _ = writeln!(out, "{missing} tiles have no root ADT in the storage");
    }
    out
}

/// Decodes every tile and sums up what it found.
fn decode_all(storage: &Storage, wdt: &Wdt) -> String {
    let mut out = String::new();
    let mut decoded = 0;
    let mut low = f32::INFINITY;
    let mut high = f32::NEG_INFINITY;
    let mut holes = 0;
    // (kind, format) to [layers, cells, with surface heights, sloped, sloped but flat]
    let mut liquids: BTreeMap<(u16, u16), [u32; 5]> = BTreeMap::new();
    for entry in &wdt.tiles {
        let tile = storage
            .read_file(entry.root)
            .and_then(|data| Tile::parse(entry.id, &data));
        let tile = match tile {
            Ok(tile) => tile,
            Err(error) => {
                let _ = writeln!(out, "tile {}: {error}", entry.id);
                continue;
            }
        };
        decoded += 1;
        let (tile_low, tile_high) = tile.height_range();
        low = low.min(tile_low);
        high = high.max(tile_high);
        for chunk in &tile.chunks {
            holes += chunk.holes.count_ones();
            for liquid in &chunk.liquids {
                let counts = liquids.entry((liquid.kind, liquid.format)).or_default();
                counts[0] += 1;
                counts[1] += liquid.cells.count_ones();
                counts[2] += u32::from(liquid.heights_read);
                let sloped = liquid.max_level - liquid.min_level > 0.01;
                counts[3] += u32::from(sloped);
                counts[4] += u32::from(sloped && !liquid.heights_read);
            }
        }
    }
    let _ = writeln!(
        out,
        "decoded {decoded} of {} tiles: ground {low:.1} to {high:.1}, {holes} hole squares",
        wdt.tiles.len()
    );
    let _ = writeln!(
        out,
        "liquid type, format: layers, cells; layers with surface heights, sloped, sloped but read as flat"
    );
    for ((kind, format), [layers, cells, read, sloped, flat]) in &liquids {
        let _ = writeln!(
            out,
            "  {kind:5} {format:6}: {layers:6} {cells:8}; {read:6} {sloped:6} {flat:6}"
        );
    }
    out
}

fn tile_report(map: &str, file: u32, tile: &Tile) -> String {
    let (low, high) = tile.height_range();
    let holes: u32 = tile
        .chunks
        .iter()
        .map(|chunk| chunk.holes.count_ones())
        .sum();
    let mut liquids: BTreeMap<u16, u32> = BTreeMap::new();
    for chunk in &tile.chunks {
        for liquid in &chunk.liquids {
            *liquids.entry(liquid.kind).or_default() += liquid.cells.count_ones();
        }
    }
    let mut out = String::new();
    let id = tile.id;
    let _ = writeln!(out, "{map}_{id} (FileDataID {file})");
    let _ = writeln!(
        out,
        "  world x {:.1} to {:.1} (north to south), y {:.1} to {:.1} (west to east)",
        id.north(),
        id.north() - TILE_SIZE,
        id.west(),
        id.west() - TILE_SIZE
    );
    let _ = writeln!(out, "  ground {low:.1} to {high:.1} yards");
    let _ = writeln!(out, "  {holes} of 16384 squares are holes");
    for (kind, cells) in &liquids {
        let _ = writeln!(out, "  {} (type {kind}): {cells} cells", liquid_name(*kind));
    }
    out
}

fn point_report(tile: &Tile, x: f32, y: f32) -> String {
    let Some(sample) = tile.sample(x, y) else {
        return format!("{x:.1}, {y:.1}: not in tile {}", tile.id);
    };
    let mut out = format!("{x:.1}, {y:.1}: ground {:.2}", sample.ground);
    if sample.hole {
        out.push_str(", hole");
    }
    match (sample.water, sample.depth()) {
        (Some(water), Some(depth)) => {
            let _ = write!(
                out,
                ", {} (type {}) at {:.2}, depth {depth:.2}",
                liquid_name(water.kind),
                water.kind,
                water.level
            );
            if sample.deep {
                out.push_str(", deep");
            }
        }
        _ => out.push_str(", dry"),
    }
    out
}

fn chunk_report(tile: &Tile, row: usize, column: usize) -> String {
    let chunk = tile.chunk(row, column);
    let mut out = String::new();
    let _ = writeln!(
        out,
        "chunk {row},{column}: flags {:#x}, area {}, position {:.1}, {:.1}, {:.1}, holes {:#018x}, deep {:#018x}",
        chunk.flags,
        chunk.area,
        chunk.position[0],
        chunk.position[1],
        chunk.position[2],
        chunk.holes,
        chunk.deep
    );
    for corner_row in 0..=8 {
        let heights: String = (0..=8)
            .map(|corner| format!("{:7.1}", chunk.corner(corner_row, corner)))
            .collect();
        let _ = writeln!(out, "  {heights}");
    }
    for liquid in &chunk.liquids {
        let surface = if liquid.heights_read {
            let (low, high) = liquid
                .levels
                .iter()
                .fold((f32::INFINITY, f32::NEG_INFINITY), |(low, high), level| {
                    (low.min(*level), high.max(*level))
                });
            format!("surface {low:.2} to {high:.2}")
        } else {
            "flat".to_owned()
        };
        let _ = writeln!(
            out,
            "  {} (type {}, format {}): levels {:.2} to {:.2}, {surface}, cells {},{} {}x{}, mask {:#018x}",
            liquid_name(liquid.kind),
            liquid.kind,
            liquid.format,
            liquid.min_level,
            liquid.max_level,
            liquid.x,
            liquid.y,
            liquid.width,
            liquid.height,
            liquid.cells,
        );
    }
    out
}

fn objects_report(
    placements: &[terrain::objects::Placement],
    points: &[(f32, f32)],
    radius: f32,
) -> String {
    let mut out = String::new();
    let _ = writeln!(out, "{} models on the tile", placements.len());
    for placement in placements {
        let [x, y, z] = placement.world();
        let near = points.is_empty()
            || points
                .iter()
                .any(|(px, py)| (px - x).hypot(py - y) <= radius);
        if !near {
            continue;
        }
        let file = match &placement.file {
            terrain::objects::ModelFile::Id(id) => id.to_string(),
            terrain::objects::ModelFile::Path(path) => path.clone(),
        };
        let _ = writeln!(
            out,
            "  {:?} {file}: at {x:.1}, {y:.1}, {z:.1}, rotation {:.0} {:.0} {:.0}, scale {:.2}, flags {:#x}",
            placement.kind,
            placement.rotation[0],
            placement.rotation[1],
            placement.rotation[2],
            placement.scale,
            placement.flags
        );
    }
    out
}

/// Characters for the text map.
fn glyph(sample: &Sample) -> char {
    match sample.depth() {
        _ if sample.hole => 'O',
        Some(depth) if depth >= 1.5 => '~',
        Some(depth) if depth > 0.0 => ',',
        _ => '.',
    }
}

/// Samples the tile on an `n` by `n` grid at the centre of each step, north row first.
fn grid(tile: &Tile, n: usize) -> Vec<Vec<Sample>> {
    let step = TILE_SIZE / n as f32;
    (0..n)
        .map(|row| {
            (0..n)
                .filter_map(|column| {
                    tile.sample(
                        tile.id.north() - (row as f32 + 0.5) * step,
                        tile.id.west() - (column as f32 + 0.5) * step,
                    )
                })
                .collect()
        })
        .collect()
}

fn tile_text(tile: &Tile) -> String {
    let mut out = String::from(
        "  `.` dry, `,` water under 1.5 yards deep, `~` deeper, `O` hole; north up, west left\n",
    );
    for row in grid(tile, 64) {
        out.extend(row.iter().map(glyph));
        out.push('\n');
    }
    out
}

fn tile_image(tile: &Tile) -> RgbImage {
    const SIZE: usize = 512;
    let (low, high) = tile.height_range();
    let span = (high - low).max(1.0);
    let mut image = RgbImage::new(SIZE as u32, SIZE as u32);
    for (row, samples) in grid(tile, SIZE).iter().enumerate() {
        for (column, sample) in samples.iter().enumerate() {
            let shade = ((sample.ground - low) / span).clamp(0.0, 1.0);
            let colour = match sample.depth() {
                _ if sample.hole => [230, 0, 230],
                Some(depth) if depth > 0.0 => {
                    let deep = (depth / 10.0).clamp(0.0, 1.0);
                    [
                        (40.0 - 30.0 * deep) as u8,
                        (140.0 - 90.0 * deep) as u8,
                        (230.0 - 90.0 * deep) as u8,
                    ]
                }
                _ => [
                    (70.0 + 150.0 * shade) as u8,
                    (110.0 + 120.0 * shade) as u8,
                    (50.0 + 160.0 * shade) as u8,
                ],
            };
            image.put_pixel(column as u32, row as u32, Rgb(colour));
        }
    }
    image
}

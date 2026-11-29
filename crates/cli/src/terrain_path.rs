//! `wgm terrain path`: the fastest way on foot between two points over the walk grid, and
//! `wgm terrain addon`: test routes for the WoWGuideMakerPath addon.

use std::collections::BTreeMap;
use std::collections::BTreeSet;
use std::error::Error;
use std::fmt::Write as _;
use std::fs::read_dir;
use std::fs::read_to_string;
use std::fs::write;
use std::path::PathBuf;

use clap::Args;
use image::Rgb;
use image::RgbImage;
use model::Dataset;
use model::MapId;
use model::Position;
use serde::Deserialize;
use terrain::coords::TileId;
use terrain::grid::GRID_SIDE;
use terrain::grid::Grids;
use terrain::grid::TileGrid;
use terrain::grid::WalkRules;
use terrain::path::Path;
use terrain::path::Waypoint;
use terrain::path::find_path;

use crate::terrain::ClientArgs;
use crate::terrain::open;
use crate::terrain::parse_point3;
use crate::tile_loader::Loader;
use crate::web_data::key;
use crate::web_data::zone_name;

#[derive(Debug, Args)]
pub struct PathArgs {
    #[command(flatten)]
    client: ClientArgs,
    /// Start, as a world point `x,y`, or `x,y,z` to pick a surface (a cave floor, a bridge).
    #[arg(long, allow_hyphen_values = true, value_parser = parse_point3)]
    from: (f32, f32, Option<f32>),
    /// Goal, as a world point `x,y` or `x,y,z`.
    #[arg(long, allow_hyphen_values = true, value_parser = parse_point3)]
    to: (f32, f32, Option<f32>),
    /// Steepest slope that can be walked up, in degrees.
    #[arg(long)]
    max_slope: Option<f32>,
    /// Largest drop between neighbouring cells (about a yard apart) going down.
    #[arg(long)]
    max_drop: Option<f32>,
    /// Water at least this deep is swum.
    #[arg(long)]
    swim_depth: Option<f32>,
    /// Also print every Nth step of the path: position, ground and water.
    #[arg(long)]
    steps: Option<usize>,
    /// Terrain and water only: leave out the placed models (rocks, docks, buildings).
    #[arg(long)]
    terrain_only: bool,
    /// Give up after searching this many cells.
    #[arg(long, default_value_t = 20_000_000)]
    limit: usize,
    /// Draw the path over the terrain (north up): land shaded by height, water blue, holes
    /// magenta, the path red on land and yellow in water.
    #[arg(long)]
    png: Option<PathBuf>,
    /// Pixels per cell in `--png`.
    #[arg(long, default_value_t = 1)]
    zoom: u32,
    /// Draw the path on the zone maps it crosses: a folder of zone map images
    /// (`Zone_<area id>_<Zone_Name>_<InternalName>.png`, the `zones/` folder). Needs
    /// `--dataset` for the zones' placement and `--overlay` for where to write.
    #[arg(long, requires_all = ["dataset", "overlay"])]
    maps: Option<PathBuf>,
    /// The dataset whose zone maps place the images.
    #[arg(long)]
    dataset: Option<PathBuf>,
    /// Where to write the overlays: `<OVERLAY>-<Zone>.png` for each zone the path crosses.
    #[arg(long)]
    overlay: Option<PathBuf>,
}

pub fn run(args: PathArgs) -> Result<(), Box<dyn Error>> {
    let defaults = WalkRules::default();
    let rules = WalkRules {
        max_slope: args.max_slope.unwrap_or(defaults.max_slope),
        max_drop: args.max_drop.unwrap_or(defaults.max_drop),
        swim_depth: args.swim_depth.unwrap_or(defaults.swim_depth),
        ..defaults
    };
    let (storage, wdt) = open(&args.client)?;
    let mut loader = Loader::new(&storage, &wdt, args.terrain_only, rules).cached(&args.client);
    let mut grids = Grids::new(|id: TileId| loader.grid(id));
    let path = find_path(&mut grids, args.from, args.to, &rules, args.limit)?;
    print!(
        "{}",
        report(
            &path,
            (args.from.0, args.from.1),
            (args.to.0, args.to.1),
            &rules,
            grids.loaded().len()
        )
    );
    if let Some(every) = args.steps {
        for (index, step) in path.steps.iter().enumerate().step_by(every.max(1)) {
            let layers = grids.layers(step.gx, step.gy);
            if let Some(cell) = (0..layers)
                .filter_map(|layer| grids.cell(step.gx, step.gy, layer))
                .find(|cell| cell.ground == step.ground)
            {
                let water = cell
                    .water
                    .map(|level| format!(", water {level:.1}"))
                    .unwrap_or_default();
                println!(
                    "  {index:5}: {:8.1}, {:8.1}  ground {:7.1}{water}",
                    step.x, step.y, cell.ground
                );
            }
        }
    }
    if let Some(file) = args.png {
        let image = draw(&mut grids, &path);
        let zoom = args.zoom.max(1);
        let image = image::imageops::resize(
            &image,
            image.width() * zoom,
            image.height() * zoom,
            image::imageops::FilterType::Nearest,
        );
        image.save(&file)?;
        println!("wrote {}", file.display());
    }
    if let (Some(maps), Some(dataset), Some(overlay)) = (args.maps, args.dataset, args.overlay) {
        let dataset = crate::simulate::load_dataset(&dataset)?;
        for file in overlay_zones(&dataset, &path, &maps, &overlay)? {
            println!("wrote {}", file.display());
        }
    }
    Ok(())
}

fn report(
    path: &Path,
    from: (f32, f32),
    to: (f32, f32),
    rules: &WalkRules,
    tiles: usize,
) -> String {
    let straight = (to.0 - from.0).hypot(to.1 - from.1);
    let mut out = String::new();
    let _ = writeln!(
        out,
        "{:.0} s over {:.0} yards ({:.0} swum); straight line {straight:.0} yards, {:.0} s at run speed",
        path.seconds,
        path.length,
        path.swim_length,
        straight / rules.run_speed
    );
    let _ = writeln!(out, "searched {} cells over {tiles} tiles", path.explored);
    // Runs on land and in water, with where each starts.
    let mut start = 0;
    for index in 1..=path.steps.len() {
        let ends = index == path.steps.len() || path.steps[index].swims != path.steps[start].swims;
        if !ends {
            continue;
        }
        let run = &path.steps[start..index.min(path.steps.len())];
        let length: f32 = run
            .windows(2)
            .map(|pair| (pair[1].x - pair[0].x).hypot(pair[1].y - pair[0].y))
            .sum();
        let first = run[0];
        let _ = writeln!(
            out,
            "  {} from {:.0}, {:.0}: {length:.0} yards",
            if first.swims { "swim" } else { "run " },
            first.x,
            first.y
        );
        start = index;
    }
    out
}

/// Draws the area around the path, a pixel per cell (up to 2048 across, then coarser).
fn draw<F: FnMut(TileId) -> Option<TileGrid>>(grids: &mut Grids<F>, path: &Path) -> RgbImage {
    const MARGIN: u32 = 60;
    const MAX_SIDE: u32 = 2048;
    let low_x = path
        .steps
        .iter()
        .map(|step| step.gx)
        .min()
        .unwrap_or(0)
        .saturating_sub(MARGIN);
    let high_x =
        (path.steps.iter().map(|step| step.gx).max().unwrap_or(0) + MARGIN).min(GRID_SIDE - 1);
    let low_y = path
        .steps
        .iter()
        .map(|step| step.gy)
        .min()
        .unwrap_or(0)
        .saturating_sub(MARGIN);
    let high_y =
        (path.steps.iter().map(|step| step.gy).max().unwrap_or(0) + MARGIN).min(GRID_SIDE - 1);
    let scale = ((high_x - low_x + 1).max(high_y - low_y + 1))
        .div_ceil(MAX_SIDE)
        .max(1);
    let width = (high_x - low_x) / scale + 1;
    let height = (high_y - low_y) / scale + 1;

    let mut cells = Vec::with_capacity((width * height) as usize);
    for row in 0..height {
        for column in 0..width {
            // The top surface: docks and bridges show over the water under them.
            let (gx, gy) = (low_x + column * scale, low_y + row * scale);
            let top = grids.layers(gx, gy).checked_sub(1);
            cells.push(top.and_then(|layer| grids.cell(gx, gy, layer)));
        }
    }
    let (low, high) = cells
        .iter()
        .flatten()
        .filter(|cell| !cell.hole)
        .fold((f32::INFINITY, f32::NEG_INFINITY), |(low, high), cell| {
            (low.min(cell.ground), high.max(cell.ground))
        });
    let span = (high - low).max(1.0);
    let mut image = RgbImage::new(width, height);
    for (index, cell) in cells.iter().enumerate() {
        let colour = match cell {
            None => [0, 0, 0],
            Some(cell) if cell.hole => [230, 0, 230],
            Some(cell) if cell.depth() > 0.0 => {
                let deep = (cell.depth() / 10.0).clamp(0.0, 1.0);
                [
                    (40.0 - 30.0 * deep) as u8,
                    (140.0 - 90.0 * deep) as u8,
                    (230.0 - 90.0 * deep) as u8,
                ]
            }
            Some(cell) => {
                let shade = ((cell.ground - low) / span).clamp(0.0, 1.0);
                [
                    (70.0 + 150.0 * shade) as u8,
                    (110.0 + 120.0 * shade) as u8,
                    (50.0 + 160.0 * shade) as u8,
                ]
            }
        };
        image.put_pixel(index as u32 % width, index as u32 / width, Rgb(colour));
    }
    for step in &path.steps {
        let colour = if step.swims {
            [255, 230, 0]
        } else {
            [230, 20, 20]
        };
        let (column, row) = ((step.gx - low_x) / scale, (step.gy - low_y) / scale);
        for (dx, dy) in [(0, 0), (1, 0), (0, 1), (1, 1)] {
            if column + dx < width && row + dy < height {
                image.put_pixel(column + dx, row + dy, Rgb(colour));
            }
        }
    }
    image
}

/// A dot to draw on a zone map.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Mark {
    pub x: f32,
    pub y: f32,
    pub radius: i32,
    pub colour: [u8; 3],
}

/// The path as marks: a dark edge, then red on land and yellow in water, and the ends.
pub(crate) fn path_marks(path: &Path) -> Vec<Mark> {
    let mut marks = Vec::new();
    for (radius, land, water) in [
        (3, [20, 20, 20], [20, 20, 20]),
        (2, [230, 30, 30], [255, 220, 0]),
    ] {
        for step in &path.steps {
            let colour = if step.swims { water } else { land };
            marks.push(Mark {
                x: step.x,
                y: step.y,
                radius,
                colour,
            });
        }
    }
    for (step, colour) in [
        (path.steps.first(), [40, 220, 60]),
        (path.steps.last(), [40, 120, 255]),
    ] {
        if let Some(step) = step {
            for (radius, colour) in [(7, [20, 20, 20]), (5, colour)] {
                marks.push(Mark {
                    x: step.x,
                    y: step.y,
                    radius,
                    colour,
                });
            }
        }
    }
    marks
}

/// Draws a path on the image of each zone it passes through, in the order reached.
fn overlay_zones(
    dataset: &Dataset,
    path: &Path,
    maps: &std::path::Path,
    overlay: &std::path::Path,
) -> Result<Vec<PathBuf>, Box<dyn Error>> {
    draw_on_zones(dataset, &path_marks(path), maps, overlay)
}

/// Draws marks (Kalimdor world points) on the image of each zone they fall in, in the order
/// reached, as `<overlay>-<Zone>.png`.
pub(crate) fn draw_on_zones(
    dataset: &Dataset,
    marks: &[Mark],
    maps: &std::path::Path,
    overlay: &std::path::Path,
) -> Result<Vec<PathBuf>, Box<dyn Error>> {
    let mut images: BTreeMap<String, PathBuf> = BTreeMap::new();
    for entry in read_dir(maps)?.filter_map(Result::ok) {
        let file = entry.path();
        let name = file
            .file_name()
            .and_then(|name| name.to_str())
            .and_then(zone_name);
        if let Some(name) = name {
            images.insert(key(&name), file);
        }
    }
    let position = |x: f32, y: f32| Position::new(MapId(1), x, y);
    let mut zones: Vec<&model::Zone> = Vec::new();
    for mark in marks {
        if let Some((zone, ..)) = dataset.zone_at(&position(mark.x, mark.y))
            && !zones.iter().any(|known| known.id == zone.id)
        {
            zones.push(zone);
        }
    }
    let stem = overlay
        .file_name()
        .and_then(|name| name.to_str())
        .unwrap_or("path")
        .trim_end_matches(".png")
        .to_owned();
    let mut written = Vec::new();
    for zone in zones {
        let Some(file) = images.get(&key(&zone.name)) else {
            tracing::warn!("no map image for {}", zone.name);
            continue;
        };
        let mut image = image::open(file)?.to_rgb8();
        let (width, height) = (image.width() as f32, image.height() as f32);
        for mark in marks {
            let Some((u, v)) = zone.local(&position(mark.x, mark.y)) else {
                continue;
            };
            let (px, py) = (u / 100.0 * width, v / 100.0 * height);
            let radius = mark.radius;
            for dy in -radius..=radius {
                for dx in -radius..=radius {
                    if dx * dx + dy * dy > radius * radius {
                        continue;
                    }
                    let (x, y) = (px as i32 + dx, py as i32 + dy);
                    if x >= 0 && y >= 0 && (x as u32) < image.width() && (y as u32) < image.height()
                    {
                        image.put_pixel(x as u32, y as u32, Rgb(mark.colour));
                    }
                }
            }
        }
        let name: String = zone
            .name
            .chars()
            .filter(char::is_ascii_alphanumeric)
            .collect();
        let out = overlay.with_file_name(format!("{stem}-{name}.png"));
        image.save(&out)?;
        written.push(out);
    }
    Ok(written)
}

#[derive(Debug, Args)]
pub struct AddonArgs {
    #[command(flatten)]
    client: ClientArgs,
    /// Routes to plan (RON: name, from, to, check).
    #[arg(long, default_value = "data/forever/path-checks.ron")]
    routes: PathBuf,
    /// Where to write them: the addon's `Paths.lua`.
    #[arg(long, default_value = "addon/WoWGuideMakerPath/Paths.lua")]
    out: PathBuf,
    /// Terrain and water only: leave out the placed models.
    #[arg(long)]
    terrain_only: bool,
    /// Waypoints keep within this many yards of the path.
    #[arg(long, default_value_t = 3.0)]
    tolerance: f32,
}

/// A route to walk in game.
#[derive(Debug, Deserialize)]
pub(crate) struct Route {
    pub name: String,
    pub from: (f32, f32),
    pub to: (f32, f32),
    /// What to look out for.
    #[serde(default)]
    pub check: String,
}

/// The routes to check (`data/forever/path-checks.ron`).
pub(crate) fn read_routes(path: &std::path::Path) -> Result<Vec<Route>, Box<dyn Error>> {
    let text = read_to_string(path).map_err(|error| format!("{}: {error}", path.display()))?;
    Ok(ron::from_str(&text)?)
}

/// Plans each route and writes them as Lua for the WoWGuideMakerPath addon.
pub fn addon(args: AddonArgs) -> Result<(), Box<dyn Error>> {
    let routes = read_routes(&args.routes)?;
    let rules = WalkRules::default();
    let (storage, wdt) = open(&args.client)?;
    let mut loader = Loader::new(&storage, &wdt, args.terrain_only, rules).cached(&args.client);
    let mut grids = Grids::new(|id: TileId| loader.grid(id));
    let mut lua = String::new();
    lua.push_str("-- Generated by `wgm terrain addon` from the walk grid (docs/pathfinding.md).\n");
    lua.push_str("-- Not committed: it is built from the game client's map data.\n");
    lua.push_str("WoWGuideMakerPaths = {\n");
    for route in &routes {
        let from = (route.from.0, route.from.1, None);
        let to = (route.to.0, route.to.1, None);
        let path = find_path(&mut grids, from, to, &rules, 20_000_000)
            .map_err(|error| format!("{}: {error}", route.name))?;
        let waypoints = path.waypoints(args.tolerance);
        println!(
            "{}: {:.0} s over {:.0} yards, {} waypoints",
            route.name,
            path.seconds,
            path.length,
            waypoints.len()
        );
        let _ = writeln!(lua, "  {{");
        let _ = writeln!(lua, "    name = {},", lua_string(&route.name));
        let _ = writeln!(lua, "    check = {},", lua_string(&route.check));
        let _ = writeln!(lua, "    map = 1,");
        let _ = writeln!(lua, "    seconds = {:.0},", path.seconds);
        let _ = writeln!(lua, "    yards = {:.0},", path.length);
        let _ = writeln!(lua, "    points = {{");
        for waypoint in &waypoints {
            let _ = writeln!(
                lua,
                "      {{ x = {:.1}, y = {:.1}, z = {:.1}, note = {} }},",
                waypoint.x,
                waypoint.y,
                waypoint.ground,
                lua_string(&note(waypoint, &rules))
            );
        }
        let _ = writeln!(lua, "    }},");
        let _ = writeln!(lua, "  }},");
    }
    lua.push_str("}\n");
    write(&args.out, lua).map_err(|error| format!("{}: {error}", args.out.display()))?;
    println!("wrote {} routes to {}", routes.len(), args.out.display());
    Ok(())
}

/// What the way to a waypoint is like, for the player.
fn note(waypoint: &Waypoint, rules: &WalkRules) -> String {
    let mut parts = Vec::new();
    if waypoint.swims {
        parts.push("swim".to_owned());
    }
    if waypoint.steepest_rise >= 40.0 {
        parts.push(format!("steep climb {:.0}°, jump", waypoint.steepest_rise));
    } else if waypoint.steepest_rise >= 30.0 {
        parts.push(format!("climb {:.0}°", waypoint.steepest_rise));
    }
    if waypoint.steepest_fall > rules.max_slope {
        parts.push(format!("drop down {:.0}°", waypoint.steepest_fall));
    }
    parts.join(", ")
}

/// A Lua string literal.
fn lua_string(text: &str) -> String {
    let mut out = String::from("\"");
    for char in text.chars() {
        match char {
            '\\' => out.push_str("\\\\"),
            '"' => out.push_str("\\\""),
            '\n' => out.push_str("\\n"),
            other => out.push(other),
        }
    }
    out.push('"');
    out
}

/// A surface of the walk grid: cell column and row, layer.
type Spot = (u32, u32, usize);

/// Steps refused off an area's edge, by reason: the rise and both ends.
type Refused = BTreeMap<&'static str, Vec<(f32, Spot, Spot)>>;

/// The surfaces walked to from `start` within the window `inside` allows, and the refused
/// steps off their edge (to the surface nearest in height of each neighbour cell no step
/// reaches).
fn walk_out<F: FnMut(TileId) -> Option<TileGrid>>(
    grids: &mut Grids<F>,
    start: Spot,
    inside: &dyn Fn(u32, u32) -> bool,
    rules: &WalkRules,
) -> (BTreeSet<Spot>, Refused) {
    let mut seen: BTreeSet<Spot> = BTreeSet::from([start]);
    let mut queue = std::collections::VecDeque::from([start]);
    let mut refused = Refused::new();
    let climb = terrain::grid::CELL_SIZE * rules.max_slope.to_radians().tan();
    while let Some((x, y, layer)) = queue.pop_front() {
        let Some(cell) = grids.cell(x, y, layer) else {
            continue;
        };
        // Diagonal steps as the search takes them (past a corner nothing solid comes near);
        // the refused steps listed are the straight ones.
        for (dx, dy) in [(1, 1), (1, -1), (-1, 1), (-1, -1)] {
            let (Some(nx), Some(ny)) = (x.checked_add_signed(dx), y.checked_add_signed(dy)) else {
                continue;
            };
            if !inside(nx, ny) || !grids.diagonal_open((x, y), &cell, (dx, dy), rules) {
                continue;
            }
            let distance = terrain::grid::CELL_SIZE * std::f32::consts::SQRT_2;
            for next_layer in 0..grids.layers(nx, ny) {
                let Some(next) = grids.cell(nx, ny, next_layer) else {
                    continue;
                };
                if terrain::grid::step_cost(&cell, &next, distance, rules).is_some()
                    && seen.insert((nx, ny, next_layer))
                {
                    queue.push_back((nx, ny, next_layer));
                }
            }
        }
        for (dx, dy) in [(1, 0), (-1, 0), (0, 1), (0, -1)] {
            let (Some(nx), Some(ny)) = (x.checked_add_signed(dx), y.checked_add_signed(dy)) else {
                continue;
            };
            if !inside(nx, ny) {
                continue;
            }
            let mut nearest: Option<(f32, usize)> = None;
            let mut open = false;
            for next_layer in 0..grids.layers(nx, ny) {
                let Some(next) = grids.cell(nx, ny, next_layer) else {
                    continue;
                };
                if terrain::grid::step_cost(&cell, &next, terrain::grid::CELL_SIZE, rules).is_some()
                {
                    open = true;
                    if seen.insert((nx, ny, next_layer)) {
                        queue.push_back((nx, ny, next_layer));
                    }
                } else {
                    let rise = next.ground - cell.ground;
                    if nearest.is_none_or(|(known, _)| rise.abs() < known.abs()) {
                        nearest = Some((rise, next_layer));
                    }
                }
            }
            let (false, Some((rise, next_layer))) = (open, nearest) else {
                continue;
            };
            let Some(next) = grids.cell(nx, ny, next_layer) else {
                continue;
            };
            let reason =
                if cell.ground.max(next.ground) + rules.height > cell.ceiling.min(next.ceiling) {
                    "headroom"
                } else if (cell.steep || next.steep) && rise > rules.jump {
                    "steep"
                } else if cell.steep && next.steep && rise > 0.0 {
                    "steep to steep"
                } else if rise > climb {
                    "too high"
                } else if rise < -rules.max_drop {
                    "too deep"
                } else {
                    "other (water)"
                };
            refused
                .entry(reason)
                .or_default()
                .push((rise, (x, y, layer), (nx, ny, next_layer)));
        }
    }
    (seen, refused)
}

/// The surface of the cell at `at` nearest the height `z`.
fn spot_near<F: FnMut(TileId) -> Option<TileGrid>>(
    grids: &mut Grids<F>,
    at: (f32, f32),
    z: f32,
) -> Result<Spot, Box<dyn Error>> {
    let (gx, gy) = terrain::grid::cell_at(at.0, at.1).ok_or("off the map")?;
    let layer = (0..grids.layers(gx, gy))
        .filter_map(|layer| {
            let cell = grids.cell(gx, gy, layer)?;
            Some((layer, (cell.ground - z).abs()))
        })
        .min_by(|a, b| a.1.total_cmp(&b.1))
        .map(|(layer, _)| layer)
        .ok_or("no surface there")?;
    Ok((gx, gy, layer))
}

/// Walks out from the surface nearest `z` at a point, within `radius` cells, and prints a map
/// of the cells reached (`@` the start, `#` reached, `x` a refused step's target, `:` reached
/// from `toward`) and, by reason, the refused steps off the reached area's edge nearest in
/// height (a doorway too low, a step too high, a drop too deep): with `toward`, the steps into
/// the area reached from there, and where the two areas come nearest. `png` draws the window:
/// the area red, `toward`'s green, other ground grey by height.
pub(crate) fn flood(
    client: &ClientArgs,
    at: (f32, f32),
    z: f32,
    toward: Option<(f32, f32, Option<f32>)>,
    radius: u32,
    png: Option<&std::path::Path>,
) -> Result<(), Box<dyn Error>> {
    let rules = WalkRules::default();
    let (storage, wdt) = open(client)?;
    let mut loader = Loader::new(&storage, &wdt, false, rules).cached(client);
    let mut grids = Grids::new(|id: TileId| loader.grid(id));
    let start = spot_near(&mut grids, at, z)?;
    let (gx, gy, _) = start;
    let inside = |x: u32, y: u32| x.abs_diff(gx) <= radius && y.abs_diff(gy) <= radius;
    let (seen, mut refused) = walk_out(&mut grids, start, &inside, &rules);
    let other = match toward {
        Some((x, y, z)) => {
            let from = spot_near(&mut grids, (x, y), z.unwrap_or(f32::INFINITY))?;
            if seen.contains(&from) {
                println!("{x:.1}, {y:.1} is reached from the start");
            }
            let (other, _) = walk_out(&mut grids, from, &inside, &rules);
            println!("{} surfaces reached from {x:.1}, {y:.1}", other.len());
            // Where the two areas come nearest (a doorway between them, say), at most 6
            // cells apart and 4 yards in height.
            let mut by_cell: BTreeMap<(u32, u32), Vec<usize>> = BTreeMap::new();
            for (cx, cy, layer) in &seen {
                by_cell.entry((*cx, *cy)).or_default().push(*layer);
            }
            let mut near: Vec<(u32, Spot, Spot)> = Vec::new();
            for &(ox, oy, olayer) in &other {
                let Some(there) = grids.cell(ox, oy, olayer) else {
                    continue;
                };
                for dx in -6_i32..=6 {
                    for dy in -6_i32..=6 {
                        let (Some(sx), Some(sy)) =
                            (ox.checked_add_signed(dx), oy.checked_add_signed(dy))
                        else {
                            continue;
                        };
                        for &layer in by_cell.get(&(sx, sy)).into_iter().flatten() {
                            let Some(here) = grids.cell(sx, sy, layer) else {
                                continue;
                            };
                            if (here.ground - there.ground).abs() <= 4.0 {
                                let apart = (dx * dx + dy * dy) as u32;
                                near.push((apart, (sx, sy, layer), (ox, oy, olayer)));
                            }
                        }
                    }
                }
            }
            near.sort_unstable();
            // The nearest pair at each height (in 4-yard bands of this area's surface): a
            // building's upper floor shouldn't hide its ground floor's doorway.
            let mut bands = BTreeSet::new();
            near.retain(|(_, here, _)| {
                grids
                    .cell(here.0, here.1, here.2)
                    .is_some_and(|cell| bands.insert((cell.ground / 4.0).floor() as i32))
            });
            println!("nearest surfaces of the two areas, at each height:");
            for (apart, here, there) in near.iter().take(16) {
                let (Some(a), Some(b)) = (
                    grids.cell(here.0, here.1, here.2),
                    grids.cell(there.0, there.1, there.2),
                ) else {
                    continue;
                };
                let (ax, ay) = terrain::grid::cell_centre(here.0, here.1);
                let (bx, by) = terrain::grid::cell_centre(there.0, there.1);
                println!(
                    "  {:.1} cells: {ax:.1}, {ay:.1} at {:.1} (headroom to {:.1}) and {bx:.1}, \
                     {by:.1} at {:.1} (headroom to {:.1})",
                    f64::from(*apart).sqrt(),
                    a.ground,
                    a.ceiling,
                    b.ground,
                    b.ceiling
                );
            }
            for steps in refused.values_mut() {
                steps.retain(|(_, _, to)| other.contains(to));
            }
            refused.retain(|_, steps| !steps.is_empty());
            other
        }
        None => BTreeSet::new(),
    };
    let reached: BTreeSet<(u32, u32)> = seen.iter().map(|(x, y, _)| (*x, *y)).collect();
    let reached_other: BTreeSet<(u32, u32)> = other.iter().map(|(x, y, _)| (*x, *y)).collect();
    let targets: BTreeSet<(u32, u32)> = refused
        .values()
        .flatten()
        .filter(|(rise, ..)| rise.abs() < 3.0)
        .map(|(_, _, (x, y, _))| (*x, *y))
        .collect();
    println!(
        "{} surfaces reached from {:.1} at {:.1}, {:.1}; rules: height {}, jump {}, drop {}, \
         slope {}",
        seen.len(),
        grids.cell(gx, gy, start.2).map_or(z, |cell| cell.ground),
        at.0,
        at.1,
        rules.height,
        rules.jump,
        rules.max_drop,
        rules.max_slope
    );
    if let Some(png) = png {
        let side = 2 * radius + 1;
        let mut image = RgbImage::new(side, side);
        let (x0, y0) = (gx.saturating_sub(radius), gy.saturating_sub(radius));
        for py in 0..side {
            for px in 0..side {
                let (x, y) = (x0 + px, y0 + py);
                let layers = grids.layers(x, y);
                let colour = if (0..layers).any(|layer| seen.contains(&(x, y, layer))) {
                    Rgb([230, 40, 40])
                } else if (0..layers).any(|layer| other.contains(&(x, y, layer))) {
                    Rgb([40, 200, 60])
                } else {
                    // The highest surface under the start's height plus 25, grey by height.
                    let top = (0..layers)
                        .filter_map(|layer| grids.cell(x, y, layer))
                        .map(|cell| cell.ground)
                        .filter(|ground| *ground < z + 25.0)
                        .fold(f32::NEG_INFINITY, f32::max);
                    if top.is_finite() {
                        let shade =
                            (((top - (z - 45.0)) / 70.0).clamp(0.0, 1.0) * 200.0) as u8 + 30;
                        Rgb([shade, shade, shade])
                    } else {
                        Rgb([0, 0, 60])
                    }
                };
                image.put_pixel(px, py, colour);
            }
        }
        image.put_pixel(gx - x0, gy - y0, Rgb([255, 255, 0]));
        image.save(png)?;
        println!("drew {}", png.display());
    }
    if radius <= 60 {
        println!("rows north to south, columns west to east");
        for y in gy.saturating_sub(radius)..=gy + radius {
            let line: String = (gx.saturating_sub(radius)..=gx + radius)
                .map(|x| {
                    if (x, y) == (gx, gy) {
                        '@'
                    } else if targets.contains(&(x, y)) {
                        'x'
                    } else if reached.contains(&(x, y)) {
                        '#'
                    } else if reached_other.contains(&(x, y)) {
                        ':'
                    } else {
                        '.'
                    }
                })
                .collect();
            println!("{line}");
        }
    }
    for (reason, steps) in &mut refused {
        steps.sort_by(|a, b| a.0.abs().total_cmp(&b.0.abs()));
        println!("{reason}: {} steps; nearest in height:", steps.len());
        for (rise, from, to) in steps.iter().take(12) {
            let (Some(a), Some(b)) = (
                grids.cell(from.0, from.1, from.2),
                grids.cell(to.0, to.1, to.2),
            ) else {
                continue;
            };
            let (x, y) = terrain::grid::cell_centre(to.0, to.1);
            println!(
                "  at {x:.1}, {y:.1}: {:.1}{} (headroom to {:.1}) to {:.1}{} (headroom to \
                 {:.1}), rise {rise:.1}",
                a.ground,
                if a.steep { "*" } else { "" },
                a.ceiling,
                b.ground,
                if b.steep { "*" } else { "" },
                b.ceiling
            );
        }
    }
    Ok(())
}

/// Prints the surfaces of the cells around a point: height, headroom, water; `*` marks steep.
pub(crate) fn cells(
    client: &ClientArgs,
    at: (f32, f32),
    radius: u32,
    corners: bool,
) -> Result<(), Box<dyn Error>> {
    let rules = WalkRules::default();
    let (storage, wdt) = open(client)?;
    let mut loader = Loader::new(&storage, &wdt, false, rules).cached(client);
    let mut grids = Grids::new(|id: TileId| loader.grid(id));
    let (gx, gy) = terrain::grid::cell_at(at.0, at.1).ok_or("off the map")?;
    if corners {
        println!(
            "each cell's surfaces, lowest first: height ^ceiling [the bottom..top of the solid \
             under it near the north-west, north-east, south-west and south-east corners; - \
             none]"
        );
        for row in gy.saturating_sub(radius)..=gy + radius {
            for column in gx.saturating_sub(radius)..=gx + radius {
                let (id, index) = terrain::grid::split(column, row);
                let Some(grid) = grids.tile(id) else {
                    continue;
                };
                let mut below = f32::NEG_INFINITY;
                let text: Vec<String> = grid
                    .cell_surfaces(index)
                    .iter()
                    .map(|surface| {
                        let near: Vec<String> = (0..4)
                            .map(|corner| {
                                surface
                                    .corner_range(corner, below)
                                    .map_or("-".to_owned(), |(bottom, top)| {
                                        format!("{bottom:.1}..{top:.1}")
                                    })
                            })
                            .collect();
                        below = surface.ceiling;
                        format!(
                            "{:.1}^{:.1} [{}]",
                            surface.z,
                            surface.ceiling,
                            near.join(" ")
                        )
                    })
                    .collect();
                let (x, y) = terrain::grid::cell_centre(column, row);
                println!(
                    "row {}, column {} ({x:.1}, {y:.1}): {}",
                    i64::from(row) - i64::from(gy),
                    i64::from(column) - i64::from(gx),
                    text.join(" / ")
                );
            }
        }
        return Ok(());
    }
    println!(
        "rows north to south, columns west to east; surface height, `*` steep, `~level` water"
    );
    for row in gy.saturating_sub(radius)..=gy + radius {
        let mut line = String::new();
        for column in gx.saturating_sub(radius)..=gx + radius {
            let layers = grids.layers(column, row);
            let text: Vec<String> = (0..layers)
                .filter_map(|layer| grids.cell(column, row, layer))
                .map(|cell| {
                    let mut text = format!("{:.1}", cell.ground);
                    if cell.steep {
                        text.push('*');
                    }
                    if let Some(level) = cell.water {
                        text.push_str(&format!("~{level:.0}"));
                    }
                    if cell.ceiling.is_finite() {
                        text.push_str(&format!("^{:.0}", cell.ceiling));
                    }
                    text
                })
                .collect();
            let cell = if text.is_empty() {
                "-".to_owned()
            } else {
                text.join("/")
            };
            let mark = if (column, row) == (gx, gy) { ">" } else { " " };
            line.push_str(&format!("{mark}{cell:>14}"));
        }
        println!("{line}");
    }
    Ok(())
}

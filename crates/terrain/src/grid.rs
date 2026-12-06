//! The walk grid: per cell of about a yard, every surface a character can stand on (the ground,
//! and the tops of models: docks, bridges, rocks, floors) with the headroom above it, and the
//! water surface; and the movement rules between neighbouring cells.
//!
//! Terrain and placed models' collision triangles are rasterized into solid spans per cell
//! ([`crate::voxel`]); the top of each span with room to stand above it is a surface.
//!
//! Pure (no I/O): tiles come in through a loader, so tests use hand-made grids and step 3
//! can move this into `travel`. See `docs/pathfinding.md`.
//!
//! Cells are addressed globally: column `gx` grows east and row `gy` grows south,
//! [`CELLS_PER_TILE`] per tile, so tile `(x, y)` holds columns `x * CELLS_PER_TILE ..` and rows
//! `y * CELLS_PER_TILE ..`.

use std::collections::HashMap;

use crate::adt::Tile;
use crate::coords::TILE_SIZE;
use crate::coords::TILES;
use crate::coords::TileId;
use crate::models::Mesh;
use crate::voxel::Columns;
use crate::voxel::NOT_NEAR as NOT_NEAR_SPAN;
use crate::voxel::Span;

/// Cells per tile side.
pub const CELLS_PER_TILE: usize = 512;
/// Yards per cell side (~1.04).
pub const CELL_SIZE: f32 = TILE_SIZE / CELLS_PER_TILE as f32;
/// The terrain is a sheet this thick, as in the game, not solid all the way down: what's
/// under it (Undercity, a cave's far end, a cellar) keeps its floors, reached only through
/// the terrain's holes.
pub const TERRAIN_SHEET: f32 = 1.0;
/// Cells per continent side.
pub const GRID_SIDE: u32 = (TILES * CELLS_PER_TILE) as u32;

/// How characters move over terrain. (verify) All of these against logged movement.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct WalkRules {
    /// Steepest slope a character can walk up, in degrees.
    pub max_slope: f32,
    /// Largest height a character drops between two neighbouring cells when going down a
    /// slope too steep to walk up (sliding, small jumps). Higher drops are cliffs.
    pub max_drop: f32,
    /// Water at least this deep is swum; shallower water is waded at run speed.
    pub swim_depth: f32,
    /// Yards per second on land.
    pub run_speed: f32,
    /// Yards per second swimming.
    pub swim_speed: f32,
    /// Headroom a character needs, in yards.
    pub height: f32,
    /// Highest ledge a jump gets onto, in yards, where the ground is too steep to walk up.
    pub jump: f32,
    /// Steepest a character can go up between two steep surfaces, in degrees: along the
    /// crease where two steep slopes meet (a gully's floor), which cells too coarse to hold
    /// the crease see as steep on both sides.
    pub crease_slope: f32,
    /// Extra seconds per yard climbed, so paths go round hills as players do unless going
    /// over saves a lot. Not travel time: [`WalkRules::plain`] leaves it out.
    pub climb_cost: f32,
    /// Extra seconds per move on or onto steep ground (jumping up, sliding down), which
    /// players avoid when there's a way round.
    pub steep_cost: f32,
    /// How far a character's body reaches across, in yards: a diagonal step between two
    /// blocked cells passes their shared corner when nothing solid comes this close to it
    /// (a doorway at an angle to the grid). (verify)
    pub radius: f32,
}

impl WalkRules {
    /// The same rules without the preference costs: what can be done, and how long it takes.
    pub fn plain(&self) -> Self {
        Self {
            climb_cost: 0.0,
            steep_cost: 0.0,
            ..*self
        }
    }
}

impl Default for WalkRules {
    fn default() -> Self {
        Self {
            max_slope: 55.0,
            max_drop: 4.0,
            swim_depth: 1.5,
            run_speed: 7.0,
            swim_speed: 4.722,
            height: 2.0,
            jump: 1.5,
            crease_slope: 40.0,
            climb_cost: 0.3,
            steep_cost: 0.5,
            radius: 0.35,
        }
    }
}

/// One surface of a cell: where a character stands, and what is above.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Cell {
    /// Height of the surface (ground, or the top of a model).
    pub ground: f32,
    /// Water surface height, when the cell has water.
    pub water: Option<f32>,
    /// No surface: a hole in the terrain with nothing under it. Only for building grids
    /// ([`TileGrid::from_fn`]); grids keep no hole surfaces.
    pub hole: bool,
    /// Bottom of the next solid thing above, or infinity.
    pub ceiling: f32,
    /// Too steep to stand on (a rock face, a terrain ledge): only slid down, never climbed.
    pub steep: bool,
    /// The bottom of a crease in the terrain: lower than the ground on both sides of it
    /// along some direction (a gully's floor).
    pub crease: bool,
}

impl Cell {
    /// Open ground at a height.
    pub fn ground(ground: f32) -> Self {
        Self {
            ground,
            water: None,
            hole: false,
            ceiling: f32::INFINITY,
            steep: false,
            crease: false,
        }
    }
}

impl Cell {
    pub fn depth(&self) -> f32 {
        self.water.map_or(0.0, |level| level - self.ground)
    }

    pub fn swims(&self, rules: &WalkRules) -> bool {
        self.depth() >= rules.swim_depth
    }

    /// The height a character moves at: the water surface when swimming, else the ground.
    pub fn surface(&self, rules: &WalkRules) -> f32 {
        match self.water {
            Some(level) if self.swims(rules) => level,
            _ => self.ground,
        }
    }
}

/// The seconds to move from `from` to its neighbour `to`, `distance` yards apart, or `None`
/// when that move can't be made.
pub fn step_cost(from: &Cell, to: &Cell, distance: f32, rules: &WalkRules) -> Option<f32> {
    if from.hole || to.hole {
        return None;
    }
    let (from_swims, to_swims) = (from.swims(rules), to.swims(rules));
    let (from_at, to_at) = (from.surface(rules), to.surface(rules));
    // Room to pass: under both ceilings, above both surfaces.
    if from_at.max(to_at) + rules.height > from.ceiling.min(to.ceiling) {
        return None;
    }
    let rise = to_at - from_at;
    // On or onto a steep surface you go down (sliding), or up a ledge you can jump: onto it
    // from footing, or off it onto footing. From steep to steep ground above only along a
    // gentle crease: a face is not climbed by jumping again and again. Swimming floats over.
    let (from_steep, to_steep) = (from.steep && !from_swims, to.steep && !to_swims);
    if (from_steep || to_steep) && rise > rules.jump {
        return None;
    }
    if from_steep && to_steep && rise > 0.0 {
        let along_crease = from.crease && to.crease;
        if !along_crease || rise > distance * rules.crease_slope.to_radians().tan() {
            return None;
        }
    }
    let climb = distance * rules.max_slope.to_radians().tan();
    let allowed = match (from_swims, to_swims) {
        // Swimming goes anywhere; climbing out needs a bank no steeper than a walkable slope.
        (true, true) => true,
        (true, false) => rise <= climb,
        // Diving in is fine from any height: the water breaks the fall.
        (false, true) => true,
        (false, false) => rise <= climb && rise >= -rules.max_drop,
    };
    if !allowed {
        return None;
    }
    let speed = |swims: bool| {
        if swims {
            rules.swim_speed
        } else {
            rules.run_speed
        }
    };
    let walked = if from_swims || to_swims {
        distance
    } else {
        distance.hypot(rise)
    };
    let seconds = walked * 0.5 * (1.0 / speed(from_swims) + 1.0 / speed(to_swims));
    let mut preference = rules.climb_cost * rise.max(0.0);
    if from_steep || to_steep {
        preference += rules.steep_cost;
    }
    Some(seconds + preference)
}

/// One surface of a cell, as stored.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Surface {
    pub z: f32,
    pub ceiling: f32,
    /// Formed by a triangle steeper than the slope limit.
    pub steep: bool,
    /// The terrain's crease bottom (see [`Cell::crease`]).
    pub crease: bool,
    /// Under the terrain's sheet (a floor of Undercity, a cave's): the water over the terrain
    /// there (a lake, a river) doesn't reach it.
    pub under: bool,
    /// For each corner of the cell (north-west, north-east, south-west, south-east), the
    /// solid under the surface (down to the ceiling of the one below) within
    /// [`WalkRules::radius`] of it, walls and other steep faces only (a floor is stood on,
    /// not walked into; the terrain counts whole): how far under `z` its top is, in quarter
    /// yards rounded down (never too low), at most 254, or [`NOT_NEAR`] when none comes that
    /// near ...
    pub corner_drops: [u8; 4],
    /// ... and how far under that its bottom is, in quarter yards rounded up (never too
    /// high), or [`ALL_THE_WAY`] down to the surface below's ceiling.
    pub corner_depths: [u8; 4],
}

/// No solid near a corner ([`Surface::corner_drops`]).
pub const NOT_NEAR: u8 = u8::MAX;

/// Solid near a corner from the top all the way down ([`Surface::corner_depths`]).
pub const ALL_THE_WAY: u8 = u8::MAX;

impl Surface {
    /// The bottom and top of the solid under the surface near `corner` (0..4), if any comes
    /// near; `below` is the ceiling of the surface under this one.
    pub fn corner_range(&self, corner: usize, below: f32) -> Option<(f32, f32)> {
        let drop = self.corner_drops[corner];
        if drop == NOT_NEAR {
            return None;
        }
        let top = self.z - f32::from(drop) / 4.0;
        let depth = self.corner_depths[corner];
        let bottom = if depth == ALL_THE_WAY {
            below
        } else {
            top - f32::from(depth) / 4.0
        };
        Some((bottom, top))
    }
}

/// One tile's cells, row by row (rows south, columns east): each cell's surfaces, lowest
/// first, and its water level.
#[derive(Clone, Debug, PartialEq)]
pub struct TileGrid {
    pub id: TileId,
    /// Where each cell's surfaces start in `surfaces` (one more entry than cells).
    start: Vec<u32>,
    surfaces: Vec<Surface>,
    water: Vec<Option<f32>>,
}

impl TileGrid {
    /// The terrain alone.
    pub fn from_tile(tile: &Tile) -> Self {
        Self::build(tile, &[], &WalkRules::default())
    }

    /// The terrain and the colliding parts of placed models (world-space meshes; only the
    /// parts over this tile count).
    ///
    /// The terrain is a sheet ([`TERRAIN_SHEET`]): a model's floor far enough under it is a
    /// surface of its own, with the terrain as its ceiling.
    ///
    /// The ground is its height at each cell's centre, steep where the terrain right there is
    /// steeper than `max_slope` (so a sharp ledge shows even when neighbouring centres differ
    /// little; a gully's floor, between two steep sides, does not). Models are rasterized triangle by triangle
    /// as Recast does; a model's surface is steep where the triangle forming it is. Surfaces
    /// need the character's `height` above them.
    pub fn build(tile: &Tile, meshes: &[Mesh], rules: &WalkRules) -> Self {
        let flat_enough = rules.max_slope.to_radians().cos();
        let steepest = rules.max_slope.to_radians().tan();
        let id = tile.id;
        let mut columns = Columns::new(CELLS_PER_TILE, CELL_SIZE);
        let cells = CELLS_PER_TILE * CELLS_PER_TILE;
        let mut water = Vec::with_capacity(cells);
        let mut ground = vec![None; cells];
        for row in 0..CELLS_PER_TILE {
            for column in 0..CELLS_PER_TILE {
                let (x, y) = cell_centre(
                    u32::from(id.x) * CELLS_PER_TILE as u32 + column as u32,
                    u32::from(id.y) * CELLS_PER_TILE as u32 + row as u32,
                );
                let sample = tile.sample(x, y);
                water.push(sample.and_then(|sample| sample.water.map(|water| water.level)));
                let Some(sample) = sample.filter(|sample| !sample.hole) else {
                    continue;
                };
                ground[row * CELLS_PER_TILE + column] = Some(sample.ground);
                let span = Span {
                    walkable: gradient(tile, x, y, sample.ground) <= steepest,
                    ..Span::solid(sample.ground - TERRAIN_SHEET, sample.ground)
                };
                columns.add(row * CELLS_PER_TILE + column, span);
            }
        }
        let creases = creases(&ground);
        let terrain = ground.clone();
        let (north, west) = (id.north(), id.west());
        for mesh in meshes {
            for [a, b, c] in &mesh.triangles {
                let corner = |index: u32| {
                    let [x, y, z] = mesh.vertices[index as usize];
                    [north - x, west - y, z]
                };
                let triangle = [corner(*a), corner(*b), corner(*c)];
                columns.rasterize(triangle, upright(&triangle) >= flat_enough, rules.radius);
            }
        }
        Self::from_columns(id, &columns, water, (&creases, &terrain), rules.height)
    }

    /// `creases`: per cell, the height of the ground there when it is a crease's bottom;
    /// `terrain`: the terrain's height, where it isn't a hole.
    fn from_columns(
        id: TileId,
        columns: &Columns,
        water: Vec<Option<f32>>,
        (creases, terrain): (&[Option<f32>], &[Option<f32>]),
        height: f32,
    ) -> Self {
        let mut start = Vec::with_capacity(columns.cells.len() + 1);
        let mut surfaces = Vec::with_capacity(columns.cells.len());
        for (cell, spans) in columns.cells.iter().enumerate() {
            start.push(surfaces.len() as u32);
            // Near each corner, the bottom and top of the spans since the last surface (those
            // too low to stand under among them).
            let mut near = [NOT_NEAR_SPAN; 4];
            for (index, span) in spans.iter().enumerate() {
                for (range, span_range) in near.iter_mut().zip(span.corners) {
                    *range = (range.0.min(span_range.0), range.1.max(span_range.1));
                }
                let ceiling = spans
                    .get(index + 1)
                    .map_or(f32::INFINITY, |above| above.low);
                if ceiling - span.high >= height {
                    surfaces.push(Surface {
                        z: span.high,
                        ceiling,
                        steep: !span.walkable,
                        crease: creases[cell].is_some_and(|z| (z - span.high).abs() < 1e-3),
                        under: terrain[cell].is_some_and(|z| span.high < z - TERRAIN_SHEET),
                        corner_drops: near.map(|(_, top)| {
                            if top.is_finite() {
                                ((span.high - top) * 4.0).floor().clamp(0.0, 254.0) as u8
                            } else {
                                NOT_NEAR
                            }
                        }),
                        corner_depths: near.map(|(bottom, top)| {
                            // From the top as stored (rounded up), so the bottom never comes
                            // out too high.
                            let drop = ((span.high - top) * 4.0).floor().clamp(0.0, 254.0);
                            let depth = ((span.high - drop / 4.0 - bottom) * 4.0).ceil();
                            if (0.0..255.0).contains(&depth) {
                                depth as u8
                            } else {
                                ALL_THE_WAY
                            }
                        }),
                    });
                    near = [NOT_NEAR_SPAN; 4];
                }
            }
        }
        start.push(surfaces.len() as u32);
        Self {
            id,
            start,
            surfaces,
            water,
        }
    }

    /// Builds a grid from a function of row and column (for tests and fixtures): the ground,
    /// and a roof at the ceiling when it is finite; a hole gives the cell no surface.
    pub fn from_fn(id: TileId, mut cell: impl FnMut(usize, usize) -> Cell) -> Self {
        let mut columns = Columns::new(CELLS_PER_TILE, CELL_SIZE);
        let mut water = Vec::with_capacity(CELLS_PER_TILE * CELLS_PER_TILE);
        let mut creases = vec![None; CELLS_PER_TILE * CELLS_PER_TILE];
        let mut terrain = vec![None; CELLS_PER_TILE * CELLS_PER_TILE];
        for row in 0..CELLS_PER_TILE {
            for column in 0..CELLS_PER_TILE {
                let cell = cell(row, column);
                water.push(cell.water);
                if cell.crease {
                    creases[row * CELLS_PER_TILE + column] = Some(cell.ground);
                }
                if !cell.hole {
                    let index = row * CELLS_PER_TILE + column;
                    terrain[index] = Some(cell.ground);
                    let ground = Span {
                        walkable: !cell.steep,
                        ..Span::solid(cell.ground - TERRAIN_SHEET, cell.ground)
                    };
                    columns.add(index, ground);
                    if cell.ceiling.is_finite() {
                        let roof = Span::solid(cell.ceiling, cell.ceiling + 1.0);
                        columns.add(index, roof);
                    }
                }
            }
        }
        Self::from_columns(id, &columns, water, (&creases, &terrain), 0.0)
    }

    /// The surfaces of the cell at `index` (row * CELLS_PER_TILE + column), lowest first.
    pub fn cell_surfaces(&self, index: usize) -> &[Surface] {
        &self.surfaces[self.start[index] as usize..self.start[index + 1] as usize]
    }

    /// Where the cell's surfaces start among the tile's (for per-surface arrays).
    pub fn first_surface(&self, index: usize) -> usize {
        self.start[index] as usize
    }

    pub fn surface_count(&self) -> usize {
        self.surfaces.len()
    }

    /// Surface `layer` of the cell at `index`, as a [`Cell`].
    pub fn cell(&self, index: usize, layer: usize) -> Option<Cell> {
        let surface = self.cell_surfaces(index).get(layer)?;
        Some(Cell {
            ground: surface.z,
            water: self.water[index].filter(|level| *level > surface.z && !surface.under),
            hole: false,
            ceiling: surface.ceiling,
            steep: surface.steep,
            crease: surface.crease,
        })
    }

    /// Whether nothing solid in the cell at `index` comes near `corner` (0..4: north-west,
    /// north-east, south-west, south-east) between the heights `low` and `high` (a lintel
    /// over a door is above them, a jamb isn't): the solid under each surface near the
    /// corner ([`Surface::corner_range`]).
    pub fn corner_clear(&self, index: usize, corner: usize, low: f32, high: f32) -> bool {
        let mut below = f32::NEG_INFINITY;
        for surface in self.cell_surfaces(index) {
            let near = surface.corner_range(corner, below);
            if near.is_some_and(|(bottom, top)| bottom <= high && top >= low) {
                return false;
            }
            below = surface.ceiling;
        }
        true
    }

    /// Shuts the surfaces of the cell at `index` from `low` to `high` up, where a door the map
    /// data doesn't show stands ([`crate::doors::Wall`]): no headroom over them, and solid all
    /// the way down at their corners, so no step onto or off them and no diagonal step past
    /// them goes through. Returns how many it shut.
    pub fn shut(&mut self, index: usize, low: f32, high: f32) -> usize {
        let range = self.start[index] as usize..self.start[index + 1] as usize;
        let mut shut = 0;
        for surface in &mut self.surfaces[range] {
            if (low..=high).contains(&surface.z) {
                surface.ceiling = surface.z;
                surface.corner_drops = [0; 4];
                surface.corner_depths = [ALL_THE_WAY; 4];
                shut += 1;
            }
        }
        shut
    }

    /// The highest surface no higher than `z + reach` (where something at height `z`
    /// stands), else the lowest.
    pub fn layer_near(&self, index: usize, z: f32, reach: f32) -> Option<usize> {
        let surfaces = self.cell_surfaces(index);
        surfaces
            .iter()
            .rposition(|surface| surface.z <= z + reach)
            .or_else(|| (!surfaces.is_empty()).then_some(0))
    }

    /// The grid as compressed bytes, to keep on disk: the tile, then (deflated) each cell's
    /// surface count, the surfaces' heights, ceilings, flags and corner drops, and the water.
    /// Floats are
    /// stored exactly, a byte plane at a time (all their lowest bytes, then the next ...),
    /// which compresses far better. [`TileGrid::decode`] gives the same grid back.
    pub fn encode(&self) -> Vec<u8> {
        use std::io::Write as _;
        let cells = self.water.len();
        let mut raw = Vec::with_capacity(cells * 8 + self.surfaces.len() * 9);
        raw.extend_from_slice(&(cells as u32).to_le_bytes());
        raw.extend_from_slice(&(self.surfaces.len() as u32).to_le_bytes());
        for cell in 0..cells {
            let count = self.start[cell + 1] - self.start[cell];
            raw.extend_from_slice(&(count as u16).to_le_bytes());
        }
        let heights: Vec<u32> = self.surfaces.iter().map(|s| s.z.to_bits()).collect();
        let ceilings: Vec<u32> = self.surfaces.iter().map(|s| s.ceiling.to_bits()).collect();
        put_planes(&mut raw, &heights);
        put_planes(&mut raw, &ceilings);
        raw.extend(self.surfaces.iter().map(|surface| {
            u8::from(surface.steep) | u8::from(surface.crease) << 1 | u8::from(surface.under) << 2
        }));
        for corner in 0..4 {
            raw.extend(
                self.surfaces
                    .iter()
                    .map(|surface| surface.corner_drops[corner]),
            );
        }
        for corner in 0..4 {
            raw.extend(
                self.surfaces
                    .iter()
                    .map(|surface| surface.corner_depths[corner]),
            );
        }
        raw.extend(self.water.iter().map(|level| u8::from(level.is_some())));
        let levels: Vec<u32> = self.water.iter().flatten().map(|l| l.to_bits()).collect();
        put_planes(&mut raw, &levels);
        let mut out = Vec::with_capacity(raw.len() / 3);
        out.extend_from_slice(GRID_MAGIC);
        out.extend_from_slice(&[self.id.x, self.id.y]);
        let mut encoder = flate2::write::DeflateEncoder::new(out, flate2::Compression::fast());
        // Writing to a Vec doesn't fail.
        let _ = encoder.write_all(&raw);
        encoder.finish().unwrap_or_default()
    }

    /// A grid from [`TileGrid::encode`]'s bytes.
    pub fn decode(data: &[u8]) -> crate::Result<Self> {
        use std::io::Read as _;
        const WHAT: &str = "stored walk grid";
        let bad = |message: &str| crate::format_error(WHAT, message.to_owned());
        let header = GRID_MAGIC.len() + 2;
        if data.len() < header || &data[..GRID_MAGIC.len()] != GRID_MAGIC {
            return Err(bad("not a stored walk grid (or an older format)"));
        }
        let id = TileId {
            x: data[GRID_MAGIC.len()],
            y: data[GRID_MAGIC.len() + 1],
        };
        let mut raw = Vec::new();
        flate2::read::DeflateDecoder::new(&data[header..])
            .read_to_end(&mut raw)
            .map_err(|error| bad(&error.to_string()))?;
        let mut at = 0;
        let mut take = |count: usize| -> crate::Result<&[u8]> {
            let part = raw.get(at..at + count).ok_or_else(|| bad("cut short"))?;
            at += count;
            Ok(part)
        };
        let word = |bytes: &[u8]| u32::from_le_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]);
        let cells = word(take(4)?) as usize;
        let count = word(take(4)?) as usize;
        let mut start = Vec::with_capacity(cells + 1);
        start.push(0);
        let mut total = 0u32;
        let (pairs, _) = take(cells * 2)?.as_chunks::<2>();
        for pair in pairs {
            total += u32::from(u16::from_le_bytes(*pair));
            start.push(total);
        }
        if total as usize != count {
            return Err(bad("surface counts don't add up"));
        }
        let heights = get_planes(take(count * 4)?, count);
        let ceilings = get_planes(take(count * 4)?, count);
        let flags = take(count)?;
        let drops = take(count * 4)?;
        let depths = take(count * 4)?;
        let surfaces = (0..count)
            .map(|index| Surface {
                z: f32::from_bits(heights[index]),
                ceiling: f32::from_bits(ceilings[index]),
                steep: flags[index] & 1 != 0,
                crease: flags[index] & 2 != 0,
                under: flags[index] & 4 != 0,
                corner_drops: [0, 1, 2, 3].map(|corner| drops[corner * count + index]),
                corner_depths: [0, 1, 2, 3].map(|corner| depths[corner * count + index]),
            })
            .collect();
        let wet: Vec<bool> = take(cells)?.iter().map(|flag| *flag != 0).collect();
        let wet_count = wet.iter().filter(|wet| **wet).count();
        let mut levels = get_planes(take(wet_count * 4)?, wet_count).into_iter();
        let water = wet
            .iter()
            .map(|wet| {
                if *wet {
                    levels.next().map(f32::from_bits)
                } else {
                    None
                }
            })
            .collect();
        Ok(Self {
            id,
            start,
            surfaces,
            water,
        })
    }
}

/// Bytes a stored walk grid starts with ([`TileGrid::encode`]); a new format gets a new one.
const GRID_MAGIC: &[u8; 8] = b"WGMGRID2";

/// Appends 32-bit values a byte plane at a time: every value's lowest byte, then the next.
fn put_planes(out: &mut Vec<u8>, values: &[u32]) {
    for shift in [0, 8, 16, 24] {
        out.extend(values.iter().map(|value| (value >> shift) as u8));
    }
}

/// The `count` values [`put_planes`] stored in `bytes` (`count * 4` of them).
fn get_planes(bytes: &[u8], count: usize) -> Vec<u32> {
    (0..count)
        .map(|index| {
            (0..4).fold(0u32, |value, plane| {
                value | u32::from(bytes[plane * count + index]) << (8 * plane)
            })
        })
        .collect()
}

/// Per cell, its ground height when it is lower than the ground one or two cells away on
/// both sides along a row, a column or a diagonal: the bottom of a crease (two cells away
/// too, for a crease that runs between two rows of cells). Cells near the tile's edge
/// aren't.
fn creases(ground: &[Option<f32>]) -> Vec<Option<f32>> {
    const MARGIN: f32 = 0.05;
    const DIRECTIONS: [(isize, isize); 4] = [(1, 0), (0, 1), (1, 1), (1, -1)];
    let side = CELLS_PER_TILE;
    let mut out = vec![None; ground.len()];
    for row in 2..side - 2 {
        for column in 2..side - 2 {
            let Some(here) = ground[row * side + column] else {
                continue;
            };
            let at = |dr: isize, dc: isize| {
                ground[row.wrapping_add_signed(dr) * side + column.wrapping_add_signed(dc)]
            };
            let higher = |height: Option<f32>| height.is_some_and(|height| height > here + MARGIN);
            let crease = DIRECTIONS.iter().any(|(dr, dc)| {
                (1..=2).any(|reach| {
                    higher(at(dr * reach, dc * reach)) && higher(at(-dr * reach, -dc * reach))
                })
            });
            if crease {
                out[row * side + column] = Some(here);
            }
        }
    }
    out
}

/// The terrain's slope (rise per yard) right at a point at height `ground`, from heights a
/// little to each side (one side only at the tile's edge).
fn gradient(tile: &Tile, x: f32, y: f32, ground: f32) -> f32 {
    const STEP: f32 = 0.25;
    let height = |x: f32, y: f32| tile.sample(x, y).map(|sample| sample.ground);
    let slope = |plus: Option<f32>, minus: Option<f32>| match (plus, minus) {
        (Some(plus), Some(minus)) => (plus - minus) / (2.0 * STEP),
        (Some(plus), None) => (plus - ground) / STEP,
        (None, Some(minus)) => (ground - minus) / STEP,
        (None, None) => 0.0,
    };
    let along_x = slope(height(x + STEP, y), height(x - STEP, y));
    let along_y = slope(height(x, y + STEP), height(x, y - STEP));
    along_x.hypot(along_y)
}

/// How upright a triangle's normal is: 1 for flat, 0 for a vertical wall.
fn upright([a, b, c]: &[[f32; 3]; 3]) -> f32 {
    let u = [b[0] - a[0], b[1] - a[1], b[2] - a[2]];
    let v = [c[0] - a[0], c[1] - a[1], c[2] - a[2]];
    let normal = [
        u[1] * v[2] - u[2] * v[1],
        u[2] * v[0] - u[0] * v[2],
        u[0] * v[1] - u[1] * v[0],
    ];
    let length = (normal[0] * normal[0] + normal[1] * normal[1] + normal[2] * normal[2]).sqrt();
    if length < f32::EPSILON {
        0.0
    } else {
        normal[2].abs() / length
    }
}

/// Solid this little over the floor at a corner is stepped over, not walked into, passing
/// the corner diagonally.
pub const CORNER_STEP: f32 = 0.5;

/// The heights a character standing on `here` passes a corner at: from [`CORNER_STEP`]
/// over its surface to its height over it.
pub fn corner_band(here: &Cell, rules: &WalkRules) -> (f32, f32) {
    let at = here.surface(rules);
    (at + CORNER_STEP, at + rules.height)
}

/// The corner (0..4: north-west, north-east, south-west, south-east) of cell `side` that a
/// diagonal step from cell `from` by `(dx, dy)` (columns east, rows south) passes: the
/// lattice point the two cells beside the step share with both ends.
pub fn corner_of(side: (u32, u32), from: (u32, u32), (dx, dy): (i32, i32)) -> usize {
    let point = (from.0 + u32::from(dx > 0), from.1 + u32::from(dy > 0));
    let east = point.0 > side.0;
    let south = point.1 > side.1;
    usize::from(south) * 2 + usize::from(east)
}

/// World `(x, y)` of a cell's centre.
pub fn cell_centre(gx: u32, gy: u32) -> (f32, f32) {
    let half = 32.0 * TILE_SIZE;
    (
        half - (gy as f32 + 0.5) * CELL_SIZE,
        half - (gx as f32 + 0.5) * CELL_SIZE,
    )
}

/// The cell `(gx, gy)` containing a world point.
pub fn cell_at(x: f32, y: f32) -> Option<(u32, u32)> {
    let half = 32.0 * TILE_SIZE;
    let gx = ((half - y) / CELL_SIZE).floor();
    let gy = ((half - x) / CELL_SIZE).floor();
    let range = 0.0..GRID_SIDE as f32;
    (range.contains(&gx) && range.contains(&gy)).then_some((gx as u32, gy as u32))
}

/// The tile holding a cell, and the cell's index in it.
pub fn split(gx: u32, gy: u32) -> (TileId, usize) {
    let per = CELLS_PER_TILE as u32;
    let id = TileId {
        x: (gx / per) as u8,
        y: (gy / per) as u8,
    };
    (id, ((gy % per) * per + gx % per) as usize)
}

/// The tiles a search has loaded, keyed for lookup only (nothing iterates them unsorted).
pub struct Grids<F> {
    load: F,
    tiles: HashMap<TileId, Option<TileGrid>>,
}

impl<F: FnMut(TileId) -> Option<TileGrid>> Grids<F> {
    /// `load` returns a tile's grid, or `None` where the map has no tile.
    pub fn new(load: F) -> Self {
        Self {
            load,
            tiles: HashMap::new(),
        }
    }

    pub fn tile(&mut self, id: TileId) -> Option<&TileGrid> {
        let load = &mut self.load;
        self.tiles.entry(id).or_insert_with(|| load(id)).as_ref()
    }

    /// A surface of a cell, loading its tile when needed. `None` off the map, where there's
    /// no tile, or past the cell's surfaces.
    pub fn cell(&mut self, gx: u32, gy: u32, layer: usize) -> Option<Cell> {
        if gx >= GRID_SIDE || gy >= GRID_SIDE {
            return None;
        }
        let (id, index) = split(gx, gy);
        self.tile(id).and_then(|grid| grid.cell(index, layer))
    }

    /// How many surfaces a cell has.
    pub fn layers(&mut self, gx: u32, gy: u32) -> usize {
        if gx >= GRID_SIDE || gy >= GRID_SIDE {
            return 0;
        }
        let (id, index) = split(gx, gy);
        self.tile(id)
            .map_or(0, |grid| grid.cell_surfaces(index).len())
    }

    /// Whether nothing solid in the cell comes near `corner` between `low` and `high`
    /// ([`TileGrid::corner_clear`]); clear off the map and where there's no tile.
    pub fn corner_clear(&mut self, gx: u32, gy: u32, corner: usize, low: f32, high: f32) -> bool {
        if gx >= GRID_SIDE || gy >= GRID_SIDE {
            return true;
        }
        let (id, index) = split(gx, gy);
        self.tile(id)
            .is_none_or(|grid| grid.corner_clear(index, corner, low, high))
    }

    /// Whether a diagonal step from the surface `here` of cell `(gx, gy)` by `(dx, dy)` gets
    /// past the corner between: each of the two cells beside it can be stepped onto from
    /// `here`, or has nothing solid near the corner at the height a character passes it
    /// ([`corner_band`]). A wall through the corner blocks; a doorway at an angle to the
    /// grid, its open cells meeting only at a corner between two cells of wall, doesn't.
    pub fn diagonal_open(
        &mut self,
        (gx, gy): (u32, u32),
        here: &Cell,
        (dx, dy): (i32, i32),
        rules: &WalkRules,
    ) -> bool {
        let (Some(nx), Some(ny)) = (gx.checked_add_signed(dx), gy.checked_add_signed(dy)) else {
            return false;
        };
        let (low, high) = corner_band(here, rules);
        for side in [(nx, gy), (gx, ny)] {
            let open = (0..self.layers(side.0, side.1)).any(|layer| {
                self.cell(side.0, side.1, layer)
                    .is_some_and(|there| step_cost(here, &there, CELL_SIZE, rules).is_some())
            });
            let corner = corner_of(side, (gx, gy), (dx, dy));
            if !open && !self.corner_clear(side.0, side.1, corner, low, high) {
                return false;
            }
        }
        true
    }

    /// Forgets the loaded tiles `drop` picks, to free their memory.
    pub fn unload(&mut self, drop: impl Fn(TileId) -> bool) {
        self.tiles.retain(|id, _| !drop(*id));
    }

    /// The tiles loaded so far, to read from several threads at once: nothing more loads.
    pub fn view(&self) -> Loaded<'_> {
        Loaded { tiles: &self.tiles }
    }

    /// The tiles loaded so far, sorted.
    pub fn loaded(&self) -> Vec<TileId> {
        let mut ids: Vec<TileId> = self
            .tiles
            .iter()
            .filter(|(_, grid)| grid.is_some())
            .map(|(id, _)| *id)
            .collect();
        ids.sort();
        ids
    }
}

/// Tiles already loaded ([`Grids::view`]), read only: a tile not loaded is no tile.
#[derive(Clone, Copy)]
pub struct Loaded<'a> {
    tiles: &'a HashMap<TileId, Option<TileGrid>>,
}

impl Loaded<'_> {
    pub fn tile(&self, id: TileId) -> Option<&TileGrid> {
        self.tiles.get(&id).and_then(Option::as_ref)
    }

    /// A surface of a cell, as [`Grids::cell`].
    pub fn cell(&self, gx: u32, gy: u32, layer: usize) -> Option<Cell> {
        if gx >= GRID_SIDE || gy >= GRID_SIDE {
            return None;
        }
        let (id, index) = split(gx, gy);
        self.tile(id).and_then(|grid| grid.cell(index, layer))
    }

    /// How many surfaces a cell has, as [`Grids::layers`].
    pub fn layers(&self, gx: u32, gy: u32) -> usize {
        if gx >= GRID_SIDE || gy >= GRID_SIDE {
            return 0;
        }
        let (id, index) = split(gx, gy);
        self.tile(id)
            .map_or(0, |grid| grid.cell_surfaces(index).len())
    }
}

#[cfg(test)]
mod tests {
    use testresult::TestResult;

    use super::CELL_SIZE;
    use super::CELLS_PER_TILE;
    use super::Cell;
    use super::TERRAIN_SHEET;
    use super::TileGrid;
    use super::WalkRules;
    use super::cell_at;
    use super::cell_centre;
    use super::split;
    use super::step_cost;
    use crate::adt::Tile;
    use crate::coords::TileId;
    use crate::models::Mesh;

    const PER: u32 = CELLS_PER_TILE as u32;

    fn land(ground: f32) -> Cell {
        Cell::ground(ground)
    }

    fn water(ground: f32, level: f32) -> Cell {
        Cell {
            water: Some(level),
            ..Cell::ground(ground)
        }
    }

    #[test]
    fn cells_and_world_points_agree() -> TestResult {
        let (gx, gy) = cell_at(-902.2, -3759.1).ok_or("on the map")?;
        let (tile, _) = split(gx, gy);
        assert_eq!(tile, TileId { x: 39, y: 33 });
        let (x, y) = cell_centre(gx, gy);
        assert!((x + 902.2).abs() <= CELL_SIZE && (y + 3759.1).abs() <= CELL_SIZE);
        assert_eq!(
            split(PER * 2 + 3, PER + 1),
            (TileId { x: 2, y: 1 }, CELLS_PER_TILE + 3)
        );
        Ok(())
    }

    #[test]
    fn a_stored_grid_comes_back_the_same() -> TestResult {
        // Hills, a pond, holes, steep cells, creases and a roof: every field of a surface.
        let id = TileId { x: 31, y: 29 };
        let grid = TileGrid::from_fn(id, |row, column| Cell {
            water: (row < 40 && column < 40).then_some(3.25),
            hole: row % 61 == 7,
            ceiling: if (200..220).contains(&row) {
                12.5
            } else {
                f32::INFINITY
            },
            steep: column % 13 == 0,
            crease: column % 17 == 0,
            ..Cell::ground((row as f32 / 9.0).sin() * 4.0 + column as f32 * 0.01)
        });
        let bytes = grid.encode();
        assert_eq!(TileGrid::decode(&bytes)?, grid);
        // Compressed well below the 8 bytes or so of each cell and surface.
        assert!(
            bytes.len() < CELLS_PER_TILE * CELLS_PER_TILE * 4,
            "{}",
            bytes.len()
        );
        assert!(TileGrid::decode(&bytes[..bytes.len() / 2]).is_err());
        assert!(TileGrid::decode(b"WGMNAV7").is_err());
        Ok(())
    }

    #[test]
    fn slopes_can_be_walked_up_to_the_limit_and_dropped_further() {
        let rules = WalkRules::default().plain();
        let d = CELL_SIZE;
        let gentle = step_cost(&land(0.0), &land(1.0), d, &rules);
        assert!(gentle.is_some_and(|seconds| seconds > d / 7.0));
        // A 60° rise can't be climbed, but can be slid down.
        let steep = d * 60f32.to_radians().tan();
        assert_eq!(step_cost(&land(0.0), &land(steep), d, &rules), None);
        assert!(step_cost(&land(steep), &land(0.0), d, &rules).is_some());
        // A cliff can't be dropped either.
        assert_eq!(step_cost(&land(10.0), &land(0.0), d, &rules), None);
        let hole = Cell {
            hole: true,
            ..land(0.0)
        };
        assert_eq!(step_cost(&land(0.0), &hole, d, &rules), None);
    }

    #[test]
    fn water_is_swum_and_left_by_low_banks() {
        let rules = WalkRules::default().plain();
        let d = CELL_SIZE;
        // Wading in shallow water is running.
        let near = |found: Option<f32>, expected: f32| {
            found.is_some_and(|found| (found - expected).abs() < 1e-5)
        };
        assert!(near(
            step_cost(&land(0.0), &water(0.0, 1.0), d, &rules),
            d / 7.0
        ));
        let swim = step_cost(&water(-5.0, 0.0), &water(-9.0, 0.0), d, &rules);
        assert!(near(swim, d / 4.722));
        // Diving off a cliff into deep water works; climbing back up it doesn't.
        assert!(step_cost(&land(20.0), &water(-5.0, 0.0), d, &rules).is_some());
        assert_eq!(step_cost(&water(-5.0, 0.0), &land(20.0), d, &rules), None);
        assert!(step_cost(&water(-5.0, 0.0), &land(0.5), d, &rules).is_some());
    }

    #[test]
    fn steep_surfaces_are_only_slid_down() {
        let rules = WalkRules::default();
        let steep = |ground: f32| Cell {
            steep: true,
            ..land(ground)
        };
        // A ledge taller than a jump can't be climbed; a lower one can, onto it and off it.
        assert_eq!(step_cost(&land(0.0), &steep(2.0), CELL_SIZE, &rules), None);
        assert!(step_cost(&land(0.0), &steep(1.2), CELL_SIZE, &rules).is_some());
        assert!(step_cost(&steep(0.0), &land(1.2), CELL_SIZE, &rules).is_some());
        // But not up a steep face jump after jump; only gently, along a crease.
        assert_eq!(step_cost(&steep(0.0), &steep(0.5), CELL_SIZE, &rules), None);
        let crease = |ground: f32| Cell {
            crease: true,
            ..steep(ground)
        };
        assert!(step_cost(&crease(0.0), &crease(0.5), CELL_SIZE, &rules).is_some());
        assert_eq!(
            step_cost(&crease(0.0), &crease(1.0), CELL_SIZE, &rules),
            None
        );
        assert!(step_cost(&steep(1.0), &steep(0.0), CELL_SIZE, &rules).is_some());
        assert!(step_cost(&steep(1.0), &land(0.0), CELL_SIZE, &rules).is_some());
    }

    #[test]
    fn a_sharp_terrain_ledge_is_steep_though_cells_barely_differ() -> TestResult {
        // A tile flat at 10 whose chunk 0 has raised centre points: each square is four
        // triangles rising 6 yards over half a square (about 70°).
        let id = TileId { x: 39, y: 33 };
        let tile = Tile::parse(id, &crate::adt::tests::adt_file(id, 10.0, 6.0, 0, &[]))?;
        let grid = TileGrid::build(&tile, &[], &WalkRules::default());
        let cell = grid.cell(0, 0).ok_or("surface")?;
        assert!(cell.steep, "{cell:?}");
        // Elsewhere the ground is flat.
        assert!(
            !grid
                .cell(100 * CELLS_PER_TILE + 100, 0)
                .ok_or("surface")?
                .steep
        );
        Ok(())
    }

    #[test]
    fn creases_are_lower_than_both_sides() {
        let side = CELLS_PER_TILE;
        // A V running west to east along row 5: rows rise a yard per row away from it.
        let ground: Vec<Option<f32>> = (0..side * side)
            .map(|index| Some((index / side).abs_diff(5) as f32))
            .collect();
        let found = super::creases(&ground);
        assert_eq!(found[5 * side + 7], Some(0.0));
        assert_eq!(found[4 * side + 7], None);
        assert_eq!(found[5 * side], None);
        // A crease between two rows: rows 5 and 6 equal, rising away from both.
        let ground: Vec<Option<f32>> = (0..side * side)
            .map(|index| {
                let row = index / side;
                Some(if row <= 5 { 5 - row } else { row - 6 } as f32)
            })
            .collect();
        let found = super::creases(&ground);
        assert_eq!(found[5 * side + 7], Some(0.0));
        assert_eq!(found[6 * side + 7], Some(0.0));
        // A face rising one way only isn't a crease.
        let face: Vec<Option<f32>> = (0..side * side)
            .map(|index| Some((index / side) as f32))
            .collect();
        assert!(super::creases(&face).iter().all(Option::is_none));
    }

    #[test]
    fn low_ceilings_block() {
        let rules = WalkRules::default();
        let low = Cell {
            ceiling: 1.5,
            ..land(0.0)
        };
        let roomy = Cell {
            ceiling: 2.5,
            ..land(0.0)
        };
        assert_eq!(step_cost(&land(0.0), &low, CELL_SIZE, &rules), None);
        assert!(step_cost(&land(0.0), &roomy, CELL_SIZE, &rules).is_some());
    }

    /// A flat tile 10 yards up under water at 12, with a dock at 15, a wall and a hole.
    fn modelled() -> TileResult {
        let id = TileId { x: 39, y: 33 };
        let tile = Tile::flat(id, 10.0, Some(12.0), true);
        let (north, west) = (id.north(), id.west());
        let at =
            |row: f32, column: f32, z: f32| [north - row * CELL_SIZE, west - column * CELL_SIZE, z];
        // Over rows and columns 10..20.
        let dock = Mesh {
            vertices: vec![
                at(10.0, 10.0, 15.0),
                at(10.0, 20.0, 15.0),
                at(20.0, 20.0, 15.0),
                at(20.0, 10.0, 15.0),
            ],
            triangles: vec![[0, 1, 2], [0, 2, 3]],
        };
        // A cellar's floor at 2, under the ground, over rows and columns 50..60.
        let cellar = Mesh {
            vertices: vec![
                at(50.0, 50.0, 2.0),
                at(50.0, 60.0, 2.0),
                at(60.0, 60.0, 2.0),
                at(60.0, 50.0, 2.0),
            ],
            triangles: vec![[0, 1, 2], [0, 2, 3]],
        };
        // Another under the water, over rows 22..28 and columns 2..8.
        let wet_cellar = Mesh {
            vertices: vec![
                at(22.0, 2.0, 2.0),
                at(22.0, 8.0, 2.0),
                at(28.0, 8.0, 2.0),
                at(28.0, 2.0, 2.0),
            ],
            triangles: vec![[0, 1, 2], [0, 2, 3]],
        };
        // Along column 40.5, rows 0..30, from below the ground up to 30.
        let wall = Mesh {
            vertices: vec![
                at(0.0, 40.5, 0.0),
                at(30.0, 40.5, 0.0),
                at(30.0, 40.5, 30.0),
                at(0.0, 40.5, 30.0),
            ],
            triangles: vec![[0, 1, 2], [0, 2, 3]],
        };
        Ok(TileGrid::build(
            &tile?,
            &[dock, cellar, wet_cellar, wall],
            &WalkRules::default(),
        ))
    }

    type TileResult = TestResult<TileGrid>;

    #[test]
    fn models_add_surfaces_and_walls() -> TestResult {
        let grid = modelled()?;
        let index = |row: usize, column: usize| row * CELLS_PER_TILE + column;
        let heights = |row: usize, column: usize| -> Vec<f32> {
            grid.cell_surfaces(index(row, column))
                .iter()
                .map(|surface| surface.z)
                .collect()
        };
        // Under the dock: the ground (with 5 yards of headroom) and the deck.
        assert_eq!(heights(15, 15), vec![10.0, 15.0]);
        let under = grid.cell(index(15, 15), 0).ok_or("ground")?;
        assert_eq!(under.ceiling, 15.0);
        // Water reaches the ground, not the deck.
        assert_eq!(under.water, Some(12.0));
        assert_eq!(grid.cell(index(15, 15), 1).ok_or("deck")?.water, None);
        // A wall can't be stood on: its top is steep, only to be dropped from.
        assert_eq!(heights(5, 40), vec![30.0]);
        assert!(grid.cell(index(5, 40), 0).ok_or("wall")?.steep);
        assert!(!grid.cell(index(5, 30), 0).ok_or("ground")?.steep);
        assert_eq!(grid.layer_near(index(15, 15), 15.0, 1.0), Some(1));
        assert_eq!(grid.layer_near(index(15, 15), 10.5, 1.0), Some(0));
        // The terrain is a sheet: the cellar under it keeps its floor, roofed by the ground.
        assert_eq!(heights(55, 55), vec![2.0, 10.0]);
        let cellar = grid.cell(index(55, 55), 0).ok_or("cellar")?;
        assert_eq!(cellar.ceiling, 10.0 - TERRAIN_SHEET);
        assert_eq!(cellar.water, None);
        // One under the water over chunk 0: the water stays above the ground, not in it.
        let wet = grid.cell(index(25, 5), 0).ok_or("cellar under the water")?;
        assert_eq!((wet.ground, wet.water), (2.0, None));
        assert_eq!(
            grid.cell(index(25, 5), 1).ok_or("ground")?.water,
            Some(12.0)
        );
        // The terrain's hole (chunk 0, squares 0..2: the first 8⅓ yards) has no surface.
        assert!(heights(0, 0).is_empty());
        assert_eq!(heights(25, 25), vec![10.0]);
        Ok(())
    }
}

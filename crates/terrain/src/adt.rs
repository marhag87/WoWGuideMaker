//! ADT root files: one tile's terrain heights, holes and liquids.
//!
//! The root ADT (split format, 6.0 and later) holds 256 `MCNK` chunks (16 × 16, row by
//! row) and one `MH2O` chunk for the tile's liquids.
//!
//! - `MCNK`: a 128-byte header (flags, column and row index, hole masks, area, position),
//!   then sub-chunks; `MCVT` has 145 heights relative to the header's position: 9 × 9
//!   corner points interleaved with 8 × 8 centre points (rows of 9, 8, 9, …).
//! - Holes: a 4 × 4 mask (one bit per 2 × 2 squares), or with flag `0x10000` an 8 × 8 mask
//!   (one bit per square, a byte per row).
//! - `MH2O`: per chunk an offset to its liquid instances, a count and an offset to its
//!   attributes (fishable and deep masks). An instance has a liquid type, a vertex format
//!   or liquid object, min and max level, the covered rectangle of cells, an optional
//!   bitmap of cells inside it, and optional vertex data (heights first, except the
//!   depth-only format). All offsets count from the start of the `MH2O` body.

use crate::Result;
use crate::bytes::Reader;
use crate::chunks::chunks;
use crate::coords::CELL_SIZE;
use crate::coords::CELLS;
use crate::coords::CHUNK_SIZE;
use crate::coords::CHUNKS;
use crate::coords::TileId;
use crate::format_error;

const WHAT: &str = "ADT";
const MCNK_HEADER_LEN: usize = 128;
const HEIGHTS: usize = 145;
const ROW_STRIDE: usize = 17;
const FLAG_HIGH_RES_HOLES: u32 = 0x1_0000;
/// Liquid vertex formats are numbers below this; larger values are liquid objects.
const LIQUID_OBJECT_START: u16 = 42;
/// The vertex format with depths only, no heights.
const DEPTH_ONLY: u16 = 2;

/// Well-known `LiquidType` ids. Others are zone-specific variants; we keep the raw id.
pub fn liquid_name(kind: u16) -> &'static str {
    match kind {
        1 => "water",
        2 => "ocean",
        3 => "magma",
        4 => "slime",
        _ => "liquid",
    }
}

/// One liquid layer of a chunk.
#[derive(Clone, Debug, PartialEq)]
pub struct Liquid {
    /// `LiquidType` id.
    pub kind: u16,
    /// Liquid vertex format (below 42) or `LiquidObject` id.
    pub format: u16,
    pub min_level: f32,
    pub max_level: f32,
    /// First column and row of the covered rectangle, in cells.
    pub x: u8,
    pub y: u8,
    pub width: u8,
    pub height: u8,
    /// Covered cells of the chunk's 8 × 8: bit `row * 8 + column`.
    pub cells: u64,
    /// Surface heights at the rectangle's `(width + 1) × (height + 1)` corners, row by row.
    pub levels: Vec<f32>,
    /// `levels` came from the vertex data; otherwise the surface is flat at `min_level`.
    pub heights_read: bool,
}

impl Liquid {
    pub fn covers(&self, row: usize, column: usize) -> bool {
        row < CELLS && column < CELLS && self.cells >> (row * CELLS + column) & 1 != 0
    }

    /// The surface height in a covered cell, at `u` (south) and `v` (east) in `0..1`.
    fn level(&self, row: usize, column: usize, u: f32, v: f32) -> f32 {
        let width = usize::from(self.width) + 1;
        let local_row = row - usize::from(self.y);
        let local_column = column - usize::from(self.x);
        let at = |r: usize, c: usize| {
            self.levels
                .get((local_row + r) * width + local_column + c)
                .copied()
                .unwrap_or(self.min_level)
        };
        let north = at(0, 0) + (at(0, 1) - at(0, 0)) * v;
        let south = at(1, 0) + (at(1, 1) - at(1, 0)) * v;
        north + (south - north) * u
    }
}

/// Water (or another liquid) at a point.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Water {
    pub level: f32,
    pub kind: u16,
}

/// What a tile says about one point.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Sample {
    pub ground: f32,
    /// The terrain has a hole here (a cave mouth or a building's floor instead).
    pub hole: bool,
    pub water: Option<Water>,
    /// The cell is in the deep-water (fatigue) mask.
    pub deep: bool,
}

impl Sample {
    /// Water depth above the ground; negative when the surface is below the ground.
    pub fn depth(&self) -> Option<f32> {
        self.water.map(|water| water.level - self.ground)
    }
}

/// One of a tile's 16 × 16 chunks.
#[derive(Clone, Debug, PartialEq)]
pub struct Chunk {
    pub row: u8,
    pub column: u8,
    pub flags: u32,
    pub area: u32,
    /// The header's position: north-west corner and base height.
    pub position: [f32; 3],
    /// 145 absolute heights, `MCVT` order.
    pub heights: Vec<f32>,
    /// Holes over the 8 × 8 squares: bit `row * 8 + column`.
    pub holes: u64,
    pub liquids: Vec<Liquid>,
    /// Deep-water (fatigue) cells: bit `row * 8 + column`.
    pub deep: u64,
}

impl Chunk {
    /// Corner point `row`, `column` in `0..=8`.
    pub fn corner(&self, row: usize, column: usize) -> f32 {
        self.heights[row * ROW_STRIDE + column]
    }

    /// Centre point of square `row`, `column` in `0..8`.
    pub fn centre(&self, row: usize, column: usize) -> f32 {
        self.heights[row * ROW_STRIDE + 9 + column]
    }

    pub fn is_hole(&self, row: usize, column: usize) -> bool {
        self.holes >> (row * CELLS + column) & 1 != 0
    }

    /// Samples the chunk at `south` and `east` yards from its north-west corner.
    pub fn sample(&self, south: f32, east: f32) -> Sample {
        let max = CELLS as f32 - 1e-4;
        let fr = (south / CELL_SIZE).clamp(0.0, max);
        let fc = (east / CELL_SIZE).clamp(0.0, max);
        let (row, column) = (fr as usize, fc as usize);
        let (u, v) = (fr - row as f32, fc - column as f32);
        let water = self
            .liquids
            .iter()
            .filter(|liquid| liquid.covers(row, column))
            .map(|liquid| Water {
                level: liquid.level(row, column, u, v),
                kind: liquid.kind,
            })
            .max_by(|a, b| a.level.total_cmp(&b.level));
        Sample {
            ground: self.ground(row, column, u, v),
            hole: self.is_hole(row, column),
            water,
            deep: self.deep >> (row * CELLS + column) & 1 != 0,
        }
    }

    /// The ground in square `row`, `column` at `u` (south) and `v` (east) in `0..1`. Each
    /// square is four triangles meeting at its centre point, as the client draws it.
    fn ground(&self, row: usize, column: usize, u: f32, v: f32) -> f32 {
        let nw = ((0.0, 0.0), self.corner(row, column));
        let ne = ((0.0, 1.0), self.corner(row, column + 1));
        let sw = ((1.0, 0.0), self.corner(row + 1, column));
        let se = ((1.0, 1.0), self.corner(row + 1, column + 1));
        let centre = ((0.5, 0.5), self.centre(row, column));
        let (a, b) = if u <= v && u <= 1.0 - v {
            (nw, ne)
        } else if v >= u && v >= 1.0 - u {
            (ne, se)
        } else if u >= v && u >= 1.0 - v {
            (se, sw)
        } else {
            (sw, nw)
        };
        triangle((u, v), a, b, centre)
    }
}

/// Interpolates heights over a triangle (barycentric).
fn triangle(
    p: (f32, f32),
    ((ax, ay), ha): ((f32, f32), f32),
    ((bx, by), hb): ((f32, f32), f32),
    ((cx, cy), hc): ((f32, f32), f32),
) -> f32 {
    let det = (by - cy) * (ax - cx) + (cx - bx) * (ay - cy);
    let wa = ((by - cy) * (p.0 - cx) + (cx - bx) * (p.1 - cy)) / det;
    let wb = ((cy - ay) * (p.0 - cx) + (ax - cx) * (p.1 - cy)) / det;
    wa * ha + wb * hb + (1.0 - wa - wb) * hc
}

/// One tile's terrain.
#[derive(Clone, Debug, PartialEq)]
pub struct Tile {
    pub id: TileId,
    /// 256 chunks, row by row.
    pub chunks: Vec<Chunk>,
}

impl Tile {
    /// Parses a root ADT.
    pub fn parse(id: TileId, data: &[u8]) -> Result<Self> {
        let mut found: Vec<Option<Chunk>> = vec![None; CHUNKS * CHUNKS];
        let mut liquids = None;
        for chunk in chunks(data, WHAT)? {
            match &chunk.tag {
                b"MCNK" => {
                    let parsed = parse_mcnk(chunk.body)?;
                    let index = usize::from(parsed.row) * CHUNKS + usize::from(parsed.column);
                    let slot = found
                        .get_mut(index)
                        .ok_or_else(|| format_error(WHAT, "MCNK index out of range"))?;
                    *slot = Some(parsed);
                }
                b"MH2O" => liquids = Some(parse_mh2o(chunk.body)?),
                _ => {}
            }
        }
        let mut chunks = Vec::with_capacity(CHUNKS * CHUNKS);
        for (index, chunk) in found.into_iter().enumerate() {
            let mut chunk =
                chunk.ok_or_else(|| format_error(WHAT, format!("chunk {index} is missing")))?;
            if let Some((layers, deep)) = liquids
                .as_mut()
                .map(|all: &mut Vec<_>| std::mem::take(&mut all[index]))
            {
                chunk.liquids = layers;
                chunk.deep = deep;
            }
            chunks.push(chunk);
        }
        Ok(Self { id, chunks })
    }

    pub fn chunk(&self, row: usize, column: usize) -> &Chunk {
        &self.chunks[row * CHUNKS + column]
    }

    /// Samples a world point, if it's in this tile.
    pub fn sample(&self, x: f32, y: f32) -> Option<Sample> {
        let (south, east) = self.id.offset(x, y);
        let range = 0.0..CHUNK_SIZE * CHUNKS as f32;
        if !range.contains(&south) || !range.contains(&east) {
            return None;
        }
        let row = ((south / CHUNK_SIZE) as usize).min(CHUNKS - 1);
        let column = ((east / CHUNK_SIZE) as usize).min(CHUNKS - 1);
        Some(self.chunk(row, column).sample(
            south - row as f32 * CHUNK_SIZE,
            east - column as f32 * CHUNK_SIZE,
        ))
    }

    /// Lowest and highest terrain point.
    pub fn height_range(&self) -> (f32, f32) {
        self.chunks
            .iter()
            .flat_map(|chunk| &chunk.heights)
            .fold((f32::INFINITY, f32::NEG_INFINITY), |(low, high), height| {
                (low.min(*height), high.max(*height))
            })
    }
}

fn parse_mcnk(body: &[u8]) -> Result<Chunk> {
    let mut header = Reader::new(body, WHAT);
    let flags = header.u32_le()?;
    let column = header.u32_le()?;
    let row = header.u32_le()?;
    if column as usize >= CHUNKS || row as usize >= CHUNKS {
        return Err(format_error(WHAT, format!("MCNK index {column}, {row}")));
    }
    let mut header = Reader::at(body, 0x14, WHAT);
    let high_res_holes = header.u64_le()?;
    let area = Reader::at(body, 0x34, WHAT).u32_le()?;
    let low_res_holes = Reader::at(body, 0x3c, WHAT).u16_le()?;
    let mut header = Reader::at(body, 0x68, WHAT);
    let position = [header.f32_le()?, header.f32_le()?, header.f32_le()?];
    let holes = if flags & FLAG_HIGH_RES_HOLES != 0 {
        high_res_holes
    } else {
        expand_low_res_holes(low_res_holes)
    };
    let sub = body
        .get(MCNK_HEADER_LEN..)
        .ok_or_else(|| format_error(WHAT, "MCNK shorter than its header"))?;
    let mut heights = vec![position[2]; HEIGHTS];
    for chunk in chunks(sub, WHAT)? {
        if &chunk.tag == b"MCVT" {
            let mut reader = Reader::new(chunk.body, WHAT);
            for height in &mut heights {
                *height += reader.f32_le()?;
            }
        }
    }
    Ok(Chunk {
        row: row as u8,
        column: column as u8,
        flags,
        area,
        position,
        heights,
        holes,
        liquids: Vec::new(),
        deep: 0,
    })
}

/// Spreads the 4 × 4 hole mask (bit `row * 4 + column`, each 2 × 2 squares) to 8 × 8.
fn expand_low_res_holes(mask: u16) -> u64 {
    let mut holes = 0;
    for row in 0..CELLS {
        for column in 0..CELLS {
            if mask >> ((row / 2) * 4 + column / 2) & 1 != 0 {
                holes |= 1 << (row * CELLS + column);
            }
        }
    }
    holes
}

/// Per chunk: its liquid layers and deep mask.
fn parse_mh2o(body: &[u8]) -> Result<Vec<(Vec<Liquid>, u64)>> {
    let mut headers = Reader::new(body, WHAT);
    let mut out = Vec::with_capacity(CHUNKS * CHUNKS);
    for _ in 0..CHUNKS * CHUNKS {
        let instances_at = headers.u32_le()? as usize;
        let count = headers.u32_le()? as usize;
        let attributes_at = headers.u32_le()? as usize;
        let mut layers = Vec::with_capacity(count);
        if count > 0 {
            let mut reader = Reader::at(body, instances_at, WHAT);
            for _ in 0..count {
                layers.push(parse_liquid(body, &mut reader)?);
            }
        }
        let deep = if count > 0 && attributes_at != 0 {
            let mut reader = Reader::at(body, attributes_at, WHAT);
            let _fishable = reader.u64_le()?;
            reader.u64_le()?
        } else {
            0
        };
        out.push((layers, deep));
    }
    Ok(out)
}

fn parse_liquid(body: &[u8], reader: &mut Reader) -> Result<Liquid> {
    let kind = reader.u16_le()?;
    let format = reader.u16_le()?;
    let min_level = reader.f32_le()?;
    let max_level = reader.f32_le()?;
    let x = reader.u8()?;
    let y = reader.u8()?;
    let width = reader.u8()?;
    let height = reader.u8()?;
    let bitmap_at = reader.u32_le()? as usize;
    let vertices_at = reader.u32_le()? as usize;
    if usize::from(x) + usize::from(width) > CELLS || usize::from(y) + usize::from(height) > CELLS {
        return Err(format_error(
            WHAT,
            format!("liquid rectangle {x},{y} {width}×{height} leaves the chunk"),
        ));
    }
    let mut cells = 0;
    let mut bits = (bitmap_at != 0).then(|| Reader::at(body, bitmap_at, WHAT));
    let mut byte = 0;
    for index in 0..usize::from(width) * usize::from(height) {
        let set = match bits.as_mut() {
            None => true,
            Some(bits) => {
                if index % 8 == 0 {
                    byte = bits.u8()?;
                }
                byte >> (index % 8) & 1 != 0
            }
        };
        if set {
            let row = usize::from(y) + index / usize::from(width);
            let column = usize::from(x) + index % usize::from(width);
            cells |= 1 << (row * CELLS + column);
        }
    }
    let corners = (usize::from(width) + 1) * (usize::from(height) + 1);
    let read = vertex_heights(body, format, vertices_at, corners, min_level, max_level)?;
    let heights_read = read.is_some();
    let levels = read.unwrap_or_else(|| vec![min_level; corners]);
    Ok(Liquid {
        kind,
        format,
        min_level,
        max_level,
        x,
        y,
        width,
        height,
        cells,
        levels,
        heights_read,
    })
}

/// Surface heights from the vertex data, when it has them. A liquid object's vertex format
/// lives in the client's database tables, which we don't read; every format but depth-only
/// starts with the heights, so for those we take the floats when they fit the min and max
/// level (a depth-only layer's bytes don't).
fn vertex_heights(
    body: &[u8],
    format: u16,
    at: usize,
    corners: usize,
    min_level: f32,
    max_level: f32,
) -> Result<Option<Vec<f32>>> {
    if at == 0 || format == DEPTH_ONLY {
        return Ok(None);
    }
    let mut reader = Reader::at(body, at, WHAT);
    if reader.remaining() < corners * 4 {
        return if format < LIQUID_OBJECT_START {
            Err(format_error(WHAT, "liquid heights run past MH2O"))
        } else {
            Ok(None)
        };
    }
    let mut levels = Vec::with_capacity(corners);
    for _ in 0..corners {
        levels.push(reader.f32_le()?);
    }
    let fits = levels
        .iter()
        .all(|level| level.is_finite() && *level >= min_level - 0.5 && *level <= max_level + 0.5);
    Ok((format < LIQUID_OBJECT_START || fits).then_some(levels))
}

#[cfg(test)]
pub(crate) mod tests {
    use testresult::TestResult;

    use super::HEIGHTS;
    use super::Tile;
    use super::expand_low_res_holes;
    use super::liquid_name;
    use crate::chunks::tests::chunk;
    use crate::coords::CELL_SIZE;
    use crate::coords::CHUNK_SIZE;
    use crate::coords::CHUNKS;
    use crate::coords::TileId;

    impl Tile {
        /// A flat tile at `ground`, with water at `water` over chunk 0 and, when `hole`, a
        /// hole in chunk 0's north-west 2 × 2 squares.
        pub(crate) fn flat(
            id: TileId,
            ground: f32,
            water: Option<f32>,
            hole: bool,
        ) -> crate::Result<Tile> {
            let liquids: Vec<LiquidFixture> = water
                .map(|level| LiquidFixture {
                    chunk: 0,
                    kind: 1,
                    format: 0,
                    rect: [0, 0, 8, 8],
                    bitmap: None,
                    levels: None,
                    level,
                    max_level: level,
                    deep: 0,
                })
                .into_iter()
                .collect();
            Tile::parse(id, &adt_file(id, ground, 0.0, u16::from(hole), &liquids))
        }
    }

    pub(crate) struct LiquidFixture {
        pub chunk: usize,
        pub kind: u16,
        pub format: u16,
        pub rect: [u8; 4],
        pub bitmap: Option<Vec<u8>>,
        pub levels: Option<Vec<f32>>,
        pub level: f32,
        pub max_level: f32,
        pub deep: u64,
    }

    /// A root ADT: every chunk flat at `base`, except `centre` raises chunk 0's centre
    /// points; `low_holes` goes in chunk 0's 4 × 4 mask.
    pub(crate) fn adt_file(
        tile: TileId,
        base: f32,
        centre: f32,
        low_holes: u16,
        liquids: &[LiquidFixture],
    ) -> Vec<u8> {
        let mut out = chunk(b"MVER", &18u32.to_le_bytes());
        out.extend(chunk(b"MH2O", &mh2o(liquids)));
        for row in 0..CHUNKS {
            for column in 0..CHUNKS {
                let mut header = vec![0u8; 128];
                header[4..8].copy_from_slice(&(column as u32).to_le_bytes());
                header[8..12].copy_from_slice(&(row as u32).to_le_bytes());
                header[0x34..0x38].copy_from_slice(&12u32.to_le_bytes());
                if row == 0 && column == 0 {
                    header[0x3c..0x3e].copy_from_slice(&low_holes.to_le_bytes());
                }
                let north = tile.north() - row as f32 * CHUNK_SIZE;
                let west = tile.west() - column as f32 * CHUNK_SIZE;
                for (index, value) in [north, west, base].iter().enumerate() {
                    header[0x68 + index * 4..0x6c + index * 4]
                        .copy_from_slice(&value.to_le_bytes());
                }
                let mut heights = Vec::new();
                for index in 0..HEIGHTS {
                    let is_centre = index % 17 >= 9;
                    let raise = if row == 0 && column == 0 && is_centre {
                        centre
                    } else {
                        0.0
                    };
                    heights.extend(raise.to_le_bytes());
                }
                header.extend(chunk(b"MCVT", &heights));
                out.extend(chunk(b"MCNK", &header));
            }
        }
        out
    }

    fn mh2o(liquids: &[LiquidFixture]) -> Vec<u8> {
        let header_len = 256 * 12;
        let mut headers = vec![0u8; header_len];
        let mut tail = Vec::new();
        for liquid in liquids {
            let at = |tail: &Vec<u8>| (header_len + tail.len()) as u32;
            let bitmap_at = liquid.bitmap.as_ref().map(|bitmap| {
                let offset = at(&tail);
                tail.extend(bitmap);
                offset
            });
            let vertices_at = liquid.levels.as_ref().map(|levels| {
                let offset = at(&tail);
                for level in levels {
                    tail.extend(level.to_le_bytes());
                }
                offset
            });
            let attributes_at = at(&tail);
            tail.extend(0u64.to_le_bytes());
            tail.extend(liquid.deep.to_le_bytes());
            let instance_at = at(&tail);
            tail.extend(liquid.kind.to_le_bytes());
            tail.extend(liquid.format.to_le_bytes());
            tail.extend(liquid.level.to_le_bytes());
            tail.extend(liquid.max_level.to_le_bytes());
            tail.extend(liquid.rect);
            tail.extend(bitmap_at.unwrap_or(0).to_le_bytes());
            tail.extend(vertices_at.unwrap_or(0).to_le_bytes());
            let header = &mut headers[liquid.chunk * 12..liquid.chunk * 12 + 12];
            header[0..4].copy_from_slice(&instance_at.to_le_bytes());
            header[4..8].copy_from_slice(&1u32.to_le_bytes());
            header[8..12].copy_from_slice(&attributes_at.to_le_bytes());
        }
        headers.extend(tail);
        headers
    }

    const TILE: TileId = TileId { x: 39, y: 33 };

    /// A world point at `south`, `east` yards into the tile.
    fn point(south: f32, east: f32) -> (f32, f32) {
        (TILE.north() - south, TILE.west() - east)
    }

    #[test]
    fn interpolates_the_ground_over_four_triangles() -> TestResult {
        let tile = Tile::parse(TILE, &adt_file(TILE, 10.0, 4.0, 0, &[]))?;
        let at = |south: f32, east: f32| {
            let (x, y) = point(south, east);
            tile.sample(x, y).map(|sample| sample.ground)
        };
        let near = |found: Option<f32>, expected: f32| {
            found.is_some_and(|found| (found - expected).abs() < 1e-3)
        };
        // World coordinates this far out keep about a thousandth of a yard.
        assert!(near(at(0.0, 0.0), 10.0));
        assert!(near(at(CELL_SIZE * 0.5, CELL_SIZE * 0.5), 14.0));
        // Halfway from a corner to the centre.
        let quarter = at(CELL_SIZE * 0.25, CELL_SIZE * 0.25).ok_or("inside")?;
        assert!((quarter - 12.0).abs() < 1e-3, "{quarter}");
        // On a square's edge only the corners count.
        let edge = at(0.0, CELL_SIZE * 0.5).ok_or("inside")?;
        assert!((edge - 10.0).abs() < 1e-3, "{edge}");
        // Other chunks are flat.
        assert!(near(at(CHUNK_SIZE * 3.5, CHUNK_SIZE * 7.2), 10.0));
        assert_eq!(tile.height_range(), (10.0, 14.0));
        assert_eq!(tile.chunk(0, 0).area, 12);
        let (x, y) = point(-1.0, 5.0);
        assert_eq!(tile.sample(x, y), None);
        Ok(())
    }

    #[test]
    fn reads_holes() -> TestResult {
        // Bit 0 of the 4 × 4 mask: squares (0..2, 0..2); bit 5: (2..4, 2..4).
        assert_eq!(expand_low_res_holes(0b1), 0b11 | 0b11 << 8);
        let tile = Tile::parse(TILE, &adt_file(TILE, 0.0, 0.0, 0b10_0001, &[]))?;
        let chunk = tile.chunk(0, 0);
        assert!(chunk.is_hole(1, 1));
        assert!(chunk.is_hole(3, 2));
        assert!(!chunk.is_hole(2, 0));
        let (x, y) = point(CELL_SIZE * 0.5, CELL_SIZE * 1.5);
        assert!(tile.sample(x, y).ok_or("inside")?.hole);
        Ok(())
    }

    #[test]
    fn reads_flat_and_sloped_water() -> TestResult {
        let flat = LiquidFixture {
            chunk: 17,
            kind: 2,
            format: 0,
            rect: [2, 0, 2, 2],
            // Cells (0, 2), (0, 3) and (1, 3) of the 2 × 2 rectangle; not (1, 2).
            bitmap: Some(vec![0b1011]),
            levels: None,
            level: 12.5,
            max_level: 12.5,
            deep: 1 << 3,
        };
        let sloped = LiquidFixture {
            chunk: 0,
            kind: 1,
            format: 0,
            rect: [0, 7, 1, 1],
            bitmap: None,
            levels: Some(vec![11.0, 13.0, 11.0, 13.0]),
            level: 11.0,
            max_level: 13.0,
            deep: 0,
        };
        let tile = Tile::parse(TILE, &adt_file(TILE, 10.0, 0.0, 0, &[flat, sloped]))?;
        let sample = |chunk_row: f32, chunk_column: f32, row: f32, column: f32| {
            let (x, y) = point(
                chunk_row * CHUNK_SIZE + row * CELL_SIZE,
                chunk_column * CHUNK_SIZE + column * CELL_SIZE,
            );
            tile.sample(x, y).ok_or("inside")
        };
        let ocean = sample(1.0, 1.0, 0.5, 3.5)?;
        assert_eq!(ocean.water.map(|water| water.kind), Some(2));
        assert_eq!(ocean.depth(), Some(2.5));
        assert!(ocean.deep);
        assert!(sample(1.0, 1.0, 1.5, 3.5)?.water.is_some());
        assert_eq!(sample(1.0, 1.0, 1.5, 2.5)?.water, None);
        assert_eq!(sample(1.0, 1.0, 0.5, 4.5)?.water, None);
        assert!(!sample(1.0, 1.0, 1.5, 3.5)?.deep);
        let river = sample(0.0, 0.0, 7.5, 0.5)?.water.ok_or("river")?;
        assert_eq!(liquid_name(river.kind), "water");
        assert!((river.level - 12.0).abs() < 1e-4, "{}", river.level);
        Ok(())
    }

    #[test]
    fn ignores_vertex_data_that_isnt_heights_for_liquid_objects() -> TestResult {
        let object = LiquidFixture {
            chunk: 0,
            kind: 2,
            format: 100,
            rect: [0, 0, 1, 1],
            bitmap: None,
            // Depth bytes, read as floats, are nowhere near the level.
            levels: Some(vec![f32::from_le_bytes([3, 4, 5, 6]); 4]),
            level: 20.0,
            max_level: 20.0,
            deep: 0,
        };
        let tile = Tile::parse(TILE, &adt_file(TILE, -5.0, 0.0, 0, &[object]))?;
        let chunk = tile.chunk(0, 0);
        assert_eq!(chunk.liquids[0].levels, vec![20.0; 4]);
        assert!(!chunk.liquids[0].heights_read);
        Ok(())
    }
}

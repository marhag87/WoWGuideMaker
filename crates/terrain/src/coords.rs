//! Tiles, chunks and world coordinates.
//!
//! World coordinates are in yards, `x` north and `y` west (as in `model::Position`). A
//! continent is 64 × 64 tiles of 533⅓ yards, centred on (0, 0). Tile files are named
//! `Map_X_Y`, where `X` is the column (world `y`, growing east) and `Y` the row (world `x`,
//! growing south). Each tile has 16 × 16 chunks in the same order, and each chunk 8 × 8
//! squares (cells) of ~4.17 yards.

use std::fmt;
use std::str::FromStr;

/// Tiles per side of a continent.
pub const TILES: usize = 64;
/// Yards per tile side.
pub const TILE_SIZE: f32 = 1600.0 / 3.0;
/// Chunks per tile side.
pub const CHUNKS: usize = 16;
/// Yards per chunk side.
pub const CHUNK_SIZE: f32 = TILE_SIZE / CHUNKS as f32;
/// Squares (cells) per chunk side.
pub const CELLS: usize = 8;
/// Yards per cell side.
pub const CELL_SIZE: f32 = CHUNK_SIZE / CELLS as f32;

/// A tile: `x` column, `y` row, as in the tile file names.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct TileId {
    pub x: u8,
    pub y: u8,
}

impl TileId {
    /// The tile containing a world point.
    pub fn containing(x: f32, y: f32) -> Option<Self> {
        let column = (32.0 - y / TILE_SIZE).floor();
        let row = (32.0 - x / TILE_SIZE).floor();
        let range = 0.0..TILES as f32;
        (range.contains(&column) && range.contains(&row)).then_some(Self {
            x: column as u8,
            y: row as u8,
        })
    }

    /// World `x` of the tile's north edge.
    pub fn north(self) -> f32 {
        (32.0 - f32::from(self.y)) * TILE_SIZE
    }

    /// World `y` of the tile's west edge.
    pub fn west(self) -> f32 {
        (32.0 - f32::from(self.x)) * TILE_SIZE
    }

    /// Where a world point falls in this tile: yards south of the north edge and east of
    /// the west edge. Both are in `0..TILE_SIZE` for points inside.
    pub fn offset(self, x: f32, y: f32) -> (f32, f32) {
        (self.north() - x, self.west() - y)
    }
}

impl fmt::Display for TileId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}_{}", self.x, self.y)
    }
}

impl FromStr for TileId {
    type Err = String;

    /// `X_Y`, as in the file names (`39_33`).
    fn from_str(text: &str) -> Result<Self, Self::Err> {
        let bad = || format!("tile {text:?} isn't X_Y (column_row, 0-63)");
        let (x, y) = text.split_once(['_', ',']).ok_or_else(bad)?;
        let x: u8 = x.trim().parse().map_err(|_| bad())?;
        let y: u8 = y.trim().parse().map_err(|_| bad())?;
        if usize::from(x) >= TILES || usize::from(y) >= TILES {
            return Err(bad());
        }
        Ok(Self { x, y })
    }
}

#[cfg(test)]
mod tests {
    use testresult::TestResult;

    use super::TILE_SIZE;
    use super::TileId;

    #[test]
    fn finds_the_tile_of_a_point() -> TestResult {
        // Ratchet's flight master; Gazlowe is just across the tile edge to the west.
        assert_eq!(
            TileId::containing(-898.1, -3769.2),
            Some(TileId { x: 39, y: 33 })
        );
        assert_eq!(
            TileId::containing(-835.3, -3728.7),
            Some(TileId { x: 38, y: 33 })
        );
        assert_eq!(TileId::containing(0.0, 0.0), Some(TileId { x: 32, y: 32 }));
        assert_eq!(TileId::containing(32.0 * TILE_SIZE + 1.0, 0.0), None);
        let tile: TileId = "39_33".parse()?;
        assert_eq!(tile.to_string(), "39_33");
        let (south, east) = tile.offset(-898.1, -3769.2);
        assert!((0.0..TILE_SIZE).contains(&south) && (0.0..TILE_SIZE).contains(&east));
        assert!("64_1".parse::<TileId>().is_err());
        Ok(())
    }
}

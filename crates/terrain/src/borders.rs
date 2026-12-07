//! Land borders no one walks across. The walk grid sees gentle hills between Felwood and
//! Moonglade, and between Felwood and Winterspring, and walks over them; the game's guides
//! know only Timbermaw Hold's tunnels, which run under those hills (the player picked shutting
//! the hills, 2026-12-07). A closed border shuts every cell next to the other side's, on the
//! ground and over it; floors under the terrain (a tunnel's) stay open. Which zone a cell is in
//! comes from the terrain's own areas, as the dataset keeps them ([`ZoneChunks`]). The borders
//! are hand-made, in `data/forever/borders.ron` (see `docs/pathfinding.md`, "Closed borders").

use model::Position;
use model::UiMapId;
use model::ZoneChunks;

use crate::grid::CELLS_PER_TILE;
use crate::grid::TileGrid;
use crate::grid::cell_centre;

/// The closed borders on one continent, with its zones' chunks.
#[derive(Clone, Debug)]
pub struct Borders {
    zones: ZoneChunks,
    /// Pairs of zones whose shared border is shut, either way round.
    closed: Vec<[UiMapId; 2]>,
}

impl Borders {
    pub fn new(zones: ZoneChunks, closed: Vec<[UiMapId; 2]>) -> Self {
        Self { zones, closed }
    }

    /// Whether the border between `a` and `b` is shut.
    fn closed(&self, a: UiMapId, b: UiMapId) -> bool {
        self.closed
            .iter()
            .any(|pair| *pair == [a, b] || *pair == [b, a])
    }

    /// Shuts the surfaces on and over the ground (not those under the terrain: a tunnel's
    /// floor) of `grid`'s cells that have a neighbour, diagonals too, across a closed border:
    /// the cells either side of it, so no step crosses. Returns how many it shut.
    pub fn shut(&self, grid: &mut TileGrid) -> usize {
        let zones: Vec<UiMapId> = self.closed.iter().flatten().copied().collect();
        let per = CELLS_PER_TILE as u32;
        let (west, north) = (u32::from(grid.id.x) * per, u32::from(grid.id.y) * per);
        // The tile's cells' zones and the ring round it: `side` cells a row.
        let side = per as usize + 2;
        let mut zone = Vec::with_capacity(side * side);
        for row in 0..side as u32 {
            for column in 0..side as u32 {
                let (x, y) = cell_centre(
                    (west + column).wrapping_sub(1),
                    (north + row).wrapping_sub(1),
                );
                let here = self.zones.zone(&Position::new(self.zones.map, x, y));
                zone.push(here.filter(|here| zones.contains(here)));
            }
        }
        if zone.iter().all(Option::is_none) {
            return 0;
        }
        let mut shut = 0;
        for row in 0..CELLS_PER_TILE {
            for column in 0..CELLS_PER_TILE {
                let Some(here) = zone[(row + 1) * side + column + 1] else {
                    continue;
                };
                let across = (0..3).any(|dy| {
                    (0..3).any(|dx| {
                        zone[(row + dy) * side + column + dx]
                            .is_some_and(|there| there != here && self.closed(here, there))
                    })
                });
                if !across {
                    continue;
                }
                let index = row * CELLS_PER_TILE + column;
                // On the ground and over it: from the lowest surface not under the terrain.
                let lowest = grid
                    .cell_surfaces(index)
                    .iter()
                    .find(|surface| !surface.under)
                    .map(|surface| surface.z);
                if let Some(low) = lowest {
                    shut += grid.shut(index, low, f32::INFINITY);
                }
            }
        }
        shut
    }
}

#[cfg(test)]
mod tests {
    use model::MapId;
    use testresult::TestResult;

    use super::*;
    use crate::adt::Tile;
    use crate::coords::TILE_SIZE;
    use crate::coords::TileId;
    use crate::grid::CELL_SIZE;
    use crate::grid::Cell;
    use crate::grid::Grids;
    use crate::grid::WalkRules;
    use crate::models::Mesh;
    use crate::path::find_path;

    const TILE: TileId = TileId { x: 30, y: 30 };

    /// The tile split down the middle between two zones, as whole chunks: its west half 1,
    /// its east half 2.
    fn halves() -> ZoneChunks {
        let zones: Vec<Option<UiMapId>> = (0..16)
            .flat_map(|_| (0..16).map(|column| Some(UiMapId(if column < 8 { 1 } else { 2 }))))
            .collect();
        ZoneChunks::from_grid(
            MapId(1),
            [TILE.north(), TILE.west()],
            TILE_SIZE / 16.0,
            16,
            &zones,
        )
    }

    fn flat() -> TileGrid {
        TileGrid::from_fn(TILE, |_, _| Cell::ground(0.0))
    }

    #[test]
    fn a_closed_border_is_shut_and_an_open_one_walked() {
        let middle = TILE.north() - TILE_SIZE / 2.0;
        let from = (middle, TILE.west() - TILE_SIZE / 4.0, None);
        let to = (middle, TILE.west() - TILE_SIZE * 3.0 / 4.0, None);
        let walk = |grid: TileGrid| {
            let mut grids = Grids::new(move |id| (id == TILE).then(|| grid.clone()));
            find_path(&mut grids, from, to, &WalkRules::default(), 2_000_000).is_ok()
        };
        // Open: walked straight across.
        assert!(walk(flat()));
        let mut grid = flat();
        let borders = Borders::new(halves(), vec![[UiMapId(2), UiMapId(1)]]);
        // A cell either side, the length of the tile.
        assert_eq!(borders.shut(&mut grid), 2 * CELLS_PER_TILE);
        assert!(!walk(grid));
        // Another pair's border leaves this one open.
        let mut grid = flat();
        let others = Borders::new(halves(), vec![[UiMapId(1), UiMapId(3)]]);
        assert_eq!(others.shut(&mut grid), 0);
        assert!(walk(grid));
    }

    #[test]
    fn a_floor_under_the_terrain_passes_under_a_closed_border() -> TestResult {
        // A tunnel's floor 8 yards under the ground, across the border over rows 50..60.
        let tile = Tile::flat(TILE, 10.0, None, false)?;
        let at = |row: f32, column: f32, z: f32| {
            [
                TILE.north() - row * CELL_SIZE,
                TILE.west() - column * CELL_SIZE,
                z,
            ]
        };
        let tunnel = Mesh {
            vertices: vec![
                at(50.0, 240.0, 2.0),
                at(50.0, 272.0, 2.0),
                at(60.0, 272.0, 2.0),
                at(60.0, 240.0, 2.0),
            ],
            triangles: vec![[0, 1, 2], [0, 2, 3]],
        };
        let mut grid = TileGrid::build(&tile, &[tunnel], &WalkRules::default());
        let index = 55 * CELLS_PER_TILE + 255;
        let before = grid.cell_surfaces(index).to_vec();
        assert!(before.iter().any(|surface| surface.under), "{before:?}");
        let borders = Borders::new(halves(), vec![[UiMapId(1), UiMapId(2)]]);
        borders.shut(&mut grid);
        let after = grid.cell_surfaces(index);
        assert_eq!(before.len(), after.len());
        for (before, after) in before.iter().zip(after) {
            if before.under {
                assert_eq!(before, after);
            } else {
                assert_eq!(after.ceiling, after.z);
            }
        }
        Ok(())
    }
}

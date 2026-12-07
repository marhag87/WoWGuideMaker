//! Doors the client's map data doesn't show. A door is the server's object, not part of the
//! models the walk grid is built from, so its doorway looks open. Locked ones are walled off:
//! the Searing Gorge gate, between Loch Modan and Searing Gorge, opens only with the Key to
//! Searing Gorge, yet routes walked through it (a tester: "Step 125 takes you through a locked
//! door. You need a key to unlock it"). A [`Wall`] across the doorway shuts the cells under
//! it ([`TileGrid::shut`]), and a ride across it ([`Wall::ride`]) lets those with the key
//! through. Timbermaw Hold's tunnels are walled off the same way at each mouth, their rides
//! taken only by those standing Unfriendly or better with the furbolgs. The doors are
//! hand-made, in `data/forever/doors.ron` (see `docs/pathfinding.md`, "Locked doors").

use model::Pass;

use crate::grid::CELL_SIZE;
use crate::grid::CELLS_PER_TILE;
use crate::grid::TileGrid;
use crate::grid::cell_at;
use crate::grid::cell_centre;
use crate::navgraph::Ride;

/// Half a wall's thickness, in yards: three cells across where it runs with the grid, two or
/// three where it runs across it, so no diagonal step slips between them.
pub const WALL_HALF_THICKNESS: f32 = 1.5;
/// How far under and over the doorway's floor a wall reaches, in yards: the floor there, not
/// one over or under it (the gatehouse's top, a cellar).
pub const WALL_REACH: f32 = 5.0;

/// How far from a wall's line, either side, a door's ride starts and ends: clear of the cells
/// it shuts (within [`WALL_HALF_THICKNESS`] of the line, by their centres).
pub const DOOR_SIDE: f32 = 4.0;
/// Seconds to unlock a door and go through.
pub const DOOR_SECONDS: f32 = 3.0;

/// A wall across a doorway, from one side to the other (world `x`, `y`; past the jambs does
/// no harm), standing on the floor at height `z`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Wall {
    pub from: (f32, f32),
    pub to: (f32, f32),
    pub z: f32,
}

impl Wall {
    /// Shuts the surfaces of `grid`'s cells the wall stands on: those whose centre is within
    /// [`WALL_HALF_THICKNESS`] of it, within [`WALL_REACH`] of its height. Returns how many.
    pub fn shut(&self, grid: &mut TileGrid) -> usize {
        let reach = WALL_HALF_THICKNESS + CELL_SIZE;
        let corners = [
            (
                self.from.0.min(self.to.0) - reach,
                self.from.1.min(self.to.1) - reach,
            ),
            (
                self.from.0.max(self.to.0) + reach,
                self.from.1.max(self.to.1) + reach,
            ),
        ];
        let cells: Vec<(u32, u32)> = corners
            .iter()
            .filter_map(|(x, y)| cell_at(*x, *y))
            .collect();
        let [first, second] = cells.as_slice() else {
            return 0;
        };
        let per = CELLS_PER_TILE as u32;
        let (west, north) = (u32::from(grid.id.x) * per, u32::from(grid.id.y) * per);
        let columns = first.0.min(second.0).max(west)..=first.0.max(second.0).min(west + per - 1);
        let rows = first.1.min(second.1).max(north)..=first.1.max(second.1).min(north + per - 1);
        let mut shut = 0;
        for gy in rows {
            for gx in columns.clone() {
                if self.distance(cell_centre(gx, gy)) > WALL_HALF_THICKNESS {
                    continue;
                }
                let index = ((gy - north) * per + gx - west) as usize;
                shut += grid.shut(index, self.z - WALL_REACH, self.z + WALL_REACH);
            }
        }
        shut
    }

    /// The two points [`DOOR_SIDE`] either side of the wall's middle, across its line, at its
    /// height.
    pub fn sides(&self) -> [(f32, f32, f32); 2] {
        let (dx, dy) = (self.to.0 - self.from.0, self.to.1 - self.from.1);
        let length = (dx * dx + dy * dy).sqrt().max(f32::EPSILON);
        let (across_x, across_y) = (-dy / length * DOOR_SIDE, dx / length * DOOR_SIDE);
        let (x, y) = (
            (self.from.0 + self.to.0) / 2.0,
            (self.from.1 + self.to.1) / 2.0,
        );
        [
            (x + across_x, y + across_y, self.z),
            (x - across_x, y - across_y, self.z),
        ]
    }

    /// The ride through the door for those holding its key (or standing high enough): from
    /// one side of the wall to the other ([`Wall::sides`]), in [`DOOR_SECONDS`].
    pub fn ride(&self, name: &str, pass: Pass) -> Ride {
        Ride {
            name: name.to_owned(),
            ends: self.sides(),
            seconds: DOOR_SECONDS,
            pass: Some(pass),
        }
    }

    /// How far a point is from the wall's line, end to end.
    fn distance(&self, (x, y): (f32, f32)) -> f32 {
        let (dx, dy) = (self.to.0 - self.from.0, self.to.1 - self.from.1);
        let length = dx * dx + dy * dy;
        let along = if length > 0.0 {
            (((x - self.from.0) * dx + (y - self.from.1) * dy) / length).clamp(0.0, 1.0)
        } else {
            0.0
        };
        let (nearest_x, nearest_y) = (self.from.0 + along * dx, self.from.1 + along * dy);
        (x - nearest_x).hypot(y - nearest_y)
    }
}

#[cfg(test)]
mod tests {
    use model::ItemId;
    use model::Pass;
    use testresult::TestResult;

    use super::Wall;
    use crate::coords::TileId;
    use crate::grid::CELLS_PER_TILE;
    use crate::grid::Cell;
    use crate::grid::Grids;
    use crate::grid::TileGrid;
    use crate::grid::WalkRules;
    use crate::grid::cell_centre;
    use crate::path::PathError;
    use crate::path::find_path;

    const PER: u32 = CELLS_PER_TILE as u32;
    const TILE: TileId = TileId { x: 30, y: 30 };

    /// The world point of a cell of the test tile.
    fn at(row: u32, column: u32) -> (f32, f32) {
        cell_centre(30 * PER + column, 30 * PER + row)
    }

    /// Flat ground at 10, cut north to south by a cliff 20 yards up (columns 250 to 259)
    /// but for a doorway 8 cells wide at rows 300 to 307, and a roof over the doorway at 30
    /// with a floor on it at 31 (the gatehouse's top, which a wall at 10 leaves alone).
    fn cell(row: usize, column: usize) -> Cell {
        let cliff = (250..260).contains(&column);
        let doorway = (300..308).contains(&row);
        match (cliff, doorway) {
            (true, false) => Cell::ground(30.0),
            (true, true) => Cell {
                ceiling: 30.0,
                ..Cell::ground(10.0)
            },
            _ => Cell::ground(10.0),
        }
    }

    #[test]
    fn a_wall_across_a_doorway_shuts_it() -> TestResult {
        let rules = WalkRules::default();
        let (from, to) = (at(303, 100), at(303, 400));
        let (from, to) = ((from.0, from.1, None), (to.0, to.1, None));
        let mut open = Grids::new(|id| (id == TILE).then(|| TileGrid::from_fn(id, cell)));
        let through = find_path(&mut open, from, to, &rules, 2_000_000)?;
        assert!(through.length < 320.0, "{}", through.length);

        // From one cliff face to the other, a little past each side of the doorway.
        let wall = Wall {
            from: at(296, 255),
            to: at(311, 255),
            z: 10.0,
        };
        let mut shut_cells = 0;
        let mut walled = Grids::new(|id| {
            (id == TILE).then(|| {
                let mut grid = TileGrid::from_fn(id, cell);
                shut_cells = wall.shut(&mut grid);
                grid
            })
        });
        let found = find_path(&mut walled, from, to, &rules, 2_000_000);
        assert!(
            matches!(found, Err(PathError::NoPath { .. })),
            "through the wall: {found:?}"
        );
        drop(walled);
        // Three cells thick across the doorway's 8 rows; the cliff on either side is too high.
        assert!((16..=60).contains(&shut_cells), "{shut_cells}");

        // The gatehouse's top and the ground off the wall's line are left as they were.
        let mut grid = TileGrid::from_fn(TILE, cell);
        wall.shut(&mut grid);
        let top = grid.cell(303 * CELLS_PER_TILE + 255, 1).ok_or("no top")?;
        assert!(top.ceiling > top.ground + rules.height, "{top:?}");
        let beside = grid.cell(303 * CELLS_PER_TILE + 250, 0).ok_or("no floor")?;
        assert!(beside.ceiling >= 30.0, "{beside:?}");
        let under = grid.cell(303 * CELLS_PER_TILE + 255, 0).ok_or("no floor")?;
        assert_eq!(under.ceiling, under.ground);
        Ok(())
    }

    #[test]
    fn a_door_with_a_key_is_a_ride_through_its_wall() -> TestResult {
        let wall = Wall {
            from: at(296, 255),
            to: at(311, 255),
            z: 10.0,
        };
        let key = ItemId(5396);
        let ride = wall.ride("gate", Pass::Key(key));
        let mut grids = Grids::new(|id| {
            (id == TILE).then(|| {
                let mut grid = TileGrid::from_fn(id, cell);
                wall.shut(&mut grid);
                grid
            })
        });
        let graph = crate::navgraph::build_with(
            &mut grids,
            model::MapId(0),
            &[TILE],
            &WalkRules::default(),
            crate::navgraph::MAX_OPENING,
            crate::navgraph::MIN_PART,
            true,
            std::slice::from_ref(&ride),
            2,
            |_, _| {},
        );
        // A link each way, with the key, between the doorway's two sides.
        assert_eq!(graph.links.len(), 2, "{:?}", graph.links);
        assert!(
            graph
                .links
                .iter()
                .all(|link| link.pass == Some(Pass::Key(key)))
        );
        let west = TILE.west();
        let column = |node: u32| (west - graph.nodes[node as usize].y) / crate::grid::CELL_SIZE;
        let (a, b) = (column(graph.links[0].from), column(graph.links[0].to));
        assert!(a.min(b) < 254.0 && a.max(b) > 257.0, "{a} {b}");
        Ok(())
    }
}

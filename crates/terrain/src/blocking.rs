//! Mobs with no way round them: where the ground leaves no room to pass outside their reach.
//!
//! The player: "I avoid most mobs, unless they are part of a quest". A run goes round a mob
//! that attacks on sight where there is room, and fights it where there is none: in a canyon
//! (Thunder Ridge in Durotar: "you have to fight 10-15 lizards on the way out"), on a bridge,
//! at a doorway. Which is which follows from the walk grid around each spawn: its reach, with
//! those of the mobs standing near it, either splits the ground around them, so that one side
//! can't be walked to from the other without coming within reach, or leaves a way round.

use std::collections::BTreeMap;
use std::collections::HashMap;
use std::collections::VecDeque;

use crate::coords::TileId;
use crate::grid::CELL_SIZE;
use crate::grid::CELLS_PER_TILE;
use crate::grid::Grids;
use crate::grid::TileGrid;
use crate::grid::WalkRules;
use crate::grid::cell_at;
use crate::grid::cell_centre;
use crate::grid::step_cost;
use crate::path::NEIGHBOURS;
use crate::path::locate;

/// How far round a mob's reach a way may go, in yards: the ground looked at runs this far
/// past it. A way round further off is a detour nobody takes.
pub const ROOM_YARDS: f32 = 30.0;

/// Which of `places` (x, y), the spawns of mobs that attack on sight on one map, have no way
/// round them: their reach (`reach` yards), with that of the others within twice it, splits
/// the walkable ground within [`ROOM_YARDS`] of it into parts a way would cross it between.
/// A spawn with no ground under it, or with ground only one side of its reach (a dead end, a
/// house it stands in), has a way round: going there at all is another matter, a run's ends.
/// In `places`' order.
pub fn no_way_round<F: FnMut(TileId) -> Option<TileGrid>>(
    grids: &mut Grids<F>,
    rules: &WalkRules,
    places: &[(f32, f32)],
    reach: f32,
) -> Vec<bool> {
    // The places by 50-yard square, to find each one's neighbours.
    let square = |value: f32| (value / 50.0).floor() as i32;
    let mut squares: BTreeMap<(i32, i32), Vec<usize>> = BTreeMap::new();
    for (index, (x, y)) in places.iter().enumerate() {
        squares
            .entry((square(*x), square(*y)))
            .or_default()
            .push(index);
    }
    // Tile by tile, so each loads once and goes once passed.
    let tile_of = |(x, y): (f32, f32)| {
        cell_at(x, y).map(|(gx, gy)| {
            let per = CELLS_PER_TILE as u32;
            (gx / per, gy / per)
        })
    };
    let mut order: Vec<usize> = (0..places.len()).collect();
    order.sort_by_key(|index| tile_of(places[*index]));
    let together = 2.0 * reach;
    let mut found = vec![false; places.len()];
    for index in order {
        let (x, y) = places[index];
        let Some(tile) = tile_of((x, y)) else {
            continue;
        };
        grids.unload(|id| u32::from(id.x) + 1 < tile.0);
        let mut near = Vec::new();
        for sx in square(x - together)..=square(x + together) {
            for sy in square(y - together)..=square(y + together) {
                for other in squares.get(&(sx, sy)).into_iter().flatten() {
                    let (ox, oy) = places[*other];
                    if (ox - x).hypot(oy - y) <= together {
                        near.push((ox, oy));
                    }
                }
            }
        }
        found[index] = splits(grids, rules, (x, y), &near, reach);
    }
    found
}

/// Whether the reach of the mob at `at`, joined with that of those `near` it (`at` among
/// them), splits the ground within [`ROOM_YARDS`] past it ([`no_way_round`]).
fn splits<F: FnMut(TileId) -> Option<TileGrid>>(
    grids: &mut Grids<F>,
    rules: &WalkRules,
    at: (f32, f32),
    near: &[(f32, f32)],
    reach: f32,
) -> bool {
    let Some(start) = locate(grids, at.0, at.1, None, rules) else {
        return false;
    };
    let half = ((reach + ROOM_YARDS) / CELL_SIZE).ceil() as u32;
    let (sx, sy) = (start.0, start.1);
    let inside = |gx: u32, gy: u32| gx.abs_diff(sx) <= half && gy.abs_diff(sy) <= half;
    // The ground walked to from the spawn's floor within the square, both ways a step goes.
    let mut ids: HashMap<(u32, u32, usize), u32> = HashMap::new();
    let mut nodes = vec![start];
    let mut ways: Vec<Vec<u32>> = vec![Vec::new()];
    ids.insert(start, 0);
    let mut queue = VecDeque::from([0u32]);
    while let Some(node) = queue.pop_front() {
        let (gx, gy, layer) = nodes[node as usize];
        let Some(cell) = grids.cell(gx, gy, layer) else {
            continue;
        };
        for (dx, dy) in NEIGHBOURS {
            let (Some(nx), Some(ny)) = (gx.checked_add_signed(dx), gy.checked_add_signed(dy))
            else {
                continue;
            };
            if !inside(nx, ny) {
                continue;
            }
            let diagonal = dx != 0 && dy != 0;
            if diagonal && !grids.diagonal_open((gx, gy), &cell, (dx, dy), rules) {
                continue;
            }
            let distance = if diagonal {
                CELL_SIZE * std::f32::consts::SQRT_2
            } else {
                CELL_SIZE
            };
            for next_layer in 0..grids.layers(nx, ny) {
                let Some(next) = grids.cell(nx, ny, next_layer) else {
                    continue;
                };
                if step_cost(&cell, &next, distance, rules).is_none() {
                    continue;
                }
                let key = (nx, ny, next_layer);
                let next_id = match ids.get(&key) {
                    Some(id) => *id,
                    None => {
                        let id = nodes.len() as u32;
                        ids.insert(key, id);
                        nodes.push(key);
                        ways.push(Vec::new());
                        queue.push_back(id);
                        id
                    }
                };
                ways[node as usize].push(next_id);
                ways[next_id as usize].push(node);
            }
        }
    }
    let within: Vec<bool> = nodes
        .iter()
        .map(|(gx, gy, _)| {
            let (cx, cy) = cell_centre(*gx, *gy);
            near.iter().any(|(x, y)| (cx - x).hypot(cy - y) <= reach)
        })
        .collect();
    // The ground out of reach, in parts; a part reaching the square's edge leads away.
    const NONE: u32 = u32::MAX;
    let mut part = vec![NONE; nodes.len()];
    let mut leads_away: Vec<bool> = Vec::new();
    for first in 0..nodes.len() {
        if within[first] || part[first] != NONE {
            continue;
        }
        let label = leads_away.len() as u32;
        let mut away = false;
        part[first] = label;
        let mut queue = VecDeque::from([first as u32]);
        while let Some(node) = queue.pop_front() {
            let (gx, gy, _) = nodes[node as usize];
            away |= gx.abs_diff(sx) == half || gy.abs_diff(sy) == half;
            for next in &ways[node as usize] {
                let next = *next as usize;
                if !within[next] && part[next] == NONE {
                    part[next] = label;
                    queue.push_back(next as u32);
                }
            }
        }
        leads_away.push(away);
    }
    // From the spawn, through the ground within reach and the pockets it shuts in: the parts
    // leading away it borders. Two or more, and a way from one to another crosses it.
    let mut seen = vec![false; nodes.len()];
    let mut sides: Vec<u32> = Vec::new();
    seen[0] = true;
    let mut queue = VecDeque::from([0u32]);
    while let Some(node) = queue.pop_front() {
        for next in &ways[node as usize] {
            let next = *next as usize;
            if seen[next] {
                continue;
            }
            seen[next] = true;
            let label = part[next];
            if label != NONE && leads_away[label as usize] {
                if !sides.contains(&label) {
                    sides.push(label);
                }
            } else {
                queue.push_back(next as u32);
            }
        }
    }
    sides.len() >= 2
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::grid::Cell;

    const PER: u32 = CELLS_PER_TILE as u32;
    const TILE: TileId = TileId { x: 30, y: 30 };
    const REACH: f32 = 15.0;

    /// The world point of a cell of the test tile.
    fn at(row: u32, column: u32) -> (f32, f32) {
        cell_centre(30 * PER + column, 30 * PER + row)
    }

    /// Ground at 10 in the rows of `low`, a plateau 20 yards up elsewhere: a valley running
    /// west to east between cliffs nobody climbs or drops down.
    fn valley(low: std::ops::Range<usize>) -> impl FnMut(TileId) -> Option<TileGrid> {
        move |id| {
            (id == TILE).then(|| {
                TileGrid::from_fn(id, |row, _| {
                    Cell::ground(if low.contains(&row) { 10.0 } else { 30.0 })
                })
            })
        }
    }

    fn found(low: std::ops::Range<usize>, places: &[(f32, f32)]) -> Vec<bool> {
        let mut grids = Grids::new(valley(low));
        no_way_round(&mut grids, &WalkRules::default(), places, REACH)
    }

    #[test]
    fn a_mob_in_open_ground_is_gone_round() {
        assert_eq!(found(0..512, &[at(256, 256)]), vec![false]);
    }

    #[test]
    fn a_mob_in_a_canyon_narrower_than_its_reach_is_not() {
        // 21 yards wide: 15 yards either way covers it.
        assert_eq!(found(246..266, &[at(256, 256)]), vec![true]);
        // 104 yards wide: room either side.
        assert_eq!(found(206..306, &[at(256, 256)]), vec![false]);
    }

    #[test]
    fn mobs_across_a_valley_shut_it_together() {
        // 58 yards wide: one in the middle leaves 14 yards either side; two 29 yards apart
        // across it leave none, though neither would alone.
        let valley = 302..358;
        assert_eq!(found(valley.clone(), &[at(330, 256)]), vec![false]);
        assert_eq!(
            found(valley.clone(), &[at(316, 256), at(344, 256)]),
            vec![true, true]
        );
        // Further apart than twice their reach, each is judged alone.
        assert_eq!(
            found(valley, &[at(316, 256), at(344, 300)]),
            vec![false, false]
        );
    }

    #[test]
    fn a_mob_at_a_dead_end_is_gone_round() {
        // A canyon 21 yards wide ending 10 yards east of the mob: no ground past it.
        let mut grids = Grids::new(|id| {
            (id == TILE).then(|| {
                TileGrid::from_fn(id, |row, column| {
                    let floor = (246..266).contains(&row) && column < 266;
                    Cell::ground(if floor { 10.0 } else { 30.0 })
                })
            })
        });
        let found = no_way_round(&mut grids, &WalkRules::default(), &[at(256, 256)], REACH);
        assert_eq!(found, vec![false]);
    }
}

//! Shortest paths over the walk grid (A*, 8 neighbours), loading tiles as the search reaches
//! them. Pure, like [`crate::grid`].

use std::cmp::Reverse;
use std::collections::BinaryHeap;
use std::collections::HashMap;

use crate::coords::TileId;
use crate::grid::CELL_SIZE;
use crate::grid::GRID_SIDE;
use crate::grid::Grids;
use crate::grid::TileGrid;
use crate::grid::WalkRules;
use crate::grid::cell_at;
use crate::grid::cell_centre;
use crate::grid::split;
use crate::grid::step_cost;

/// Why no path came back.
#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
pub enum PathError {
    #[error("the start is off the map or in a hole")]
    Start,
    #[error("the goal is off the map or in a hole")]
    Goal,
    #[error("no path ({explored} cells searched)")]
    NoPath { explored: usize },
    #[error("gave up after searching {explored} cells")]
    Limit { explored: usize },
}

/// One cell of a path.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Step {
    pub gx: u32,
    pub gy: u32,
    /// World `x` and `y` of the cell's centre.
    pub x: f32,
    pub y: f32,
    pub ground: f32,
    pub swims: bool,
    /// Which of the cell's surfaces.
    pub layer: usize,
    /// A corner of the straightened path: the path runs in straight lines between these
    /// (the steps between only show the cells the lines cross).
    pub corner: bool,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Path {
    pub steps: Vec<Step>,
    /// Time along the path, in seconds (travel only, without the preference costs).
    pub seconds: f32,
    /// Horizontal length, in yards.
    pub length: f32,
    /// Of which swum.
    pub swim_length: f32,
    /// Cells the search expanded.
    pub explored: usize,
}

/// A point to head for, and what the way there from the previous one is like.
#[derive(Clone, Debug, PartialEq)]
pub struct Waypoint {
    pub x: f32,
    pub y: f32,
    pub ground: f32,
    /// The way here swims.
    pub swims: bool,
    /// Steepest rise on the way here, in degrees (0 when it only goes down).
    pub steepest_rise: f32,
    /// Steepest fall on the way here, in degrees (0 when it only goes up).
    pub steepest_fall: f32,
}

impl Path {
    /// The path as few straight legs as stay within `tolerance` yards of it
    /// (Ramer-Douglas-Peucker), cut wherever it goes in or out of water.
    pub fn waypoints(&self, tolerance: f32) -> Vec<Waypoint> {
        if self.steps.is_empty() {
            return Vec::new();
        }
        let mut keep = vec![false; self.steps.len()];
        let mut start = 0;
        for index in 1..self.steps.len() {
            let last = index + 1 == self.steps.len();
            if last || self.steps[index].swims != self.steps[index - 1].swims {
                simplify(&self.steps, start, index, tolerance, &mut keep);
                start = index;
            }
        }
        keep[0] = true;
        keep[self.steps.len() - 1] = true;
        let kept: Vec<usize> = (0..self.steps.len()).filter(|index| keep[*index]).collect();
        let mut out = Vec::with_capacity(kept.len());
        let mut previous = 0;
        for index in kept {
            let leg = &self.steps[previous..=index];
            let mut rise: f32 = 0.0;
            let mut fall: f32 = 0.0;
            for pair in leg.windows(2) {
                if pair[0].swims || pair[1].swims {
                    continue;
                }
                let run = (pair[1].x - pair[0].x).hypot(pair[1].y - pair[0].y);
                let angle = (pair[1].ground - pair[0].ground).atan2(run).to_degrees();
                rise = rise.max(angle);
                fall = fall.max(-angle);
            }
            let step = self.steps[index];
            out.push(Waypoint {
                x: step.x,
                y: step.y,
                ground: step.ground,
                // Mostly swum: a leg into the water ends at its first swum cell.
                swims: leg.iter().skip(1).filter(|step| step.swims).count() * 2 >= leg.len(),
                steepest_rise: rise,
                steepest_fall: fall,
            });
            previous = index;
        }
        out
    }
}

/// Marks the steps of `first..=last` to keep (Ramer-Douglas-Peucker).
fn simplify(steps: &[Step], first: usize, last: usize, tolerance: f32, keep: &mut [bool]) {
    let mut stack = vec![(first, last)];
    while let Some((a, b)) = stack.pop() {
        keep[a] = true;
        keep[b] = true;
        if b <= a + 1 {
            continue;
        }
        let (ax, ay, bx, by) = (steps[a].x, steps[a].y, steps[b].x, steps[b].y);
        let length = (bx - ax).hypot(by - ay);
        let distance = |step: &Step| {
            if length < f32::EPSILON {
                (step.x - ax).hypot(step.y - ay)
            } else {
                ((bx - ax) * (ay - step.y) - (ax - step.x) * (by - ay)).abs() / length
            }
        };
        let (far, farthest) = (a + 1..b)
            .map(|index| (index, distance(&steps[index])))
            .fold(
                (a, 0.0),
                |best, next| if next.1 > best.1 { next } else { best },
            );
        if farthest > tolerance {
            stack.push((a, far));
            stack.push((far, b));
        }
    }
}

/// Per-tile search arrays, one entry per surface.
struct TileState {
    cost: Vec<f32>,
    parent: Vec<u64>,
    closed: Vec<bool>,
}

impl TileState {
    fn new(surfaces: usize) -> Self {
        Self {
            cost: vec![f32::INFINITY; surfaces],
            parent: vec![NO_PARENT; surfaces],
            closed: vec![false; surfaces],
        }
    }
}

const NO_PARENT: u64 = u64::MAX;

/// A search node: a cell and one of its surfaces.
fn pack(gx: u32, gy: u32, layer: usize) -> u64 {
    ((u64::from(gy) * u64::from(GRID_SIDE) + u64::from(gx)) << 8) | layer as u64
}

fn unpack(node: u64) -> (u32, u32, usize) {
    let cell = node >> 8;
    (
        (cell % u64::from(GRID_SIDE)) as u32,
        (cell / u64::from(GRID_SIDE)) as u32,
        (node & 0xff) as usize,
    )
}

pub(crate) const NEIGHBOURS: [(i32, i32); 8] = [
    (1, 0),
    (-1, 0),
    (0, 1),
    (0, -1),
    (1, 1),
    (1, -1),
    (-1, 1),
    (-1, -1),
];

/// The search's per-surface arrays, kept per tile; lookups only.
struct States {
    tiles: HashMap<TileId, TileState>,
}

impl States {
    /// The slot of a surface: its tile's arrays and index. Loads the tile if needed.
    fn slot<F: FnMut(TileId) -> Option<TileGrid>>(
        &mut self,
        grids: &mut Grids<F>,
        gx: u32,
        gy: u32,
        layer: usize,
    ) -> Option<(&mut TileState, usize)> {
        let (id, index) = split(gx, gy);
        let grid = grids.tile(id)?;
        let at = grid.first_surface(index) + layer;
        let count = grid.surface_count();
        let state = self
            .tiles
            .entry(id)
            .or_insert_with(|| TileState::new(count));
        Some((state, at))
    }
}

/// The surface a point is on: the highest one under it, given its height. Without one, the
/// lowest surface that can be stood on and isn't under deep water: the ground beside a tent
/// rather than its roof, the dock rather than the seabed under it.
pub(crate) fn locate<F: FnMut(TileId) -> Option<TileGrid>>(
    grids: &mut Grids<F>,
    x: f32,
    y: f32,
    z: Option<f32>,
    rules: &WalkRules,
) -> Option<(u32, u32, usize)> {
    let (gx, gy) = cell_at(x, y)?;
    if let Some(z) = z {
        let (id, index) = split(gx, gy);
        let layer = grids.tile(id)?.layer_near(index, z, 1.0)?;
        return Some((gx, gy, layer));
    }
    // Without a height: the lowest dry surface that can be stood on. A point beside a rock or
    // a wall can fall in a cell the rock fills, so the nearest cell around it with such a
    // surface does, within about 2 yards.
    let standable = |grids: &mut Grids<F>, gx: u32, gy: u32| {
        (0..grids.layers(gx, gy)).find(|layer| {
            grids
                .cell(gx, gy, *layer)
                .is_some_and(|cell| !cell.swims(rules) && !cell.steep)
        })
    };
    // Or, in open water with nowhere to stand, swimming.
    let swimmable = |grids: &mut Grids<F>, gx: u32, gy: u32| {
        (0..grids.layers(gx, gy)).find(|layer| {
            grids
                .cell(gx, gy, *layer)
                .is_some_and(|cell| cell.swims(rules))
        })
    };
    let usable = |grids: &mut Grids<F>, gx: u32, gy: u32| {
        standable(grids, gx, gy).or_else(|| swimmable(grids, gx, gy))
    };
    if let Some(layer) = usable(grids, gx, gy) {
        return Some((gx, gy, layer));
    }
    let mut best: Option<(u32, (u32, u32, usize))> = None;
    let reach = (2.0 / CELL_SIZE).ceil() as i32;
    for dy in -reach..=reach {
        for dx in -reach..=reach {
            let distance = dx.unsigned_abs().pow(2) + dy.unsigned_abs().pow(2);
            if best.is_some_and(|(known, _)| known <= distance) {
                continue;
            }
            let (Some(cx), Some(cy)) = (gx.checked_add_signed(dx), gy.checked_add_signed(dy))
            else {
                continue;
            };
            if let Some(layer) = usable(grids, cx, cy) {
                best = Some((distance, (cx, cy, layer)));
            }
        }
    }
    if let Some((_, found)) = best {
        return Some(found);
    }
    // Nothing to stand on nearby (deep water, a cliff face): the lowest dry surface, else the
    // top one.
    let count = grids.layers(gx, gy);
    let layer = (0..count)
        .find(|layer| {
            grids
                .cell(gx, gy, *layer)
                .is_some_and(|cell| !cell.swims(rules))
        })
        .or_else(|| count.checked_sub(1))?;
    Some((gx, gy, layer))
}

/// The fastest path between two world points `(x, y)` or `(x, y, z)`, searching at most
/// `limit` surfaces. Without a height, a point is on the lowest dry surface of its cell
/// (see [`locate`]).
pub fn find_path<F: FnMut(TileId) -> Option<TileGrid>>(
    grids: &mut Grids<F>,
    from: (f32, f32, Option<f32>),
    to: (f32, f32, Option<f32>),
    rules: &WalkRules,
    limit: usize,
) -> Result<Path, PathError> {
    let start = locate(grids, from.0, from.1, from.2, rules).ok_or(PathError::Start)?;
    let goal = locate(grids, to.0, to.1, to.2, rules).ok_or(PathError::Goal)?;
    let fastest = rules.run_speed.max(rules.swim_speed);
    // Octile distance at the fastest speed never overestimates.
    let estimate = |gx: u32, gy: u32| {
        let dx = gx.abs_diff(goal.0) as f32;
        let dy = gy.abs_diff(goal.1) as f32;
        (dx.max(dy) + (std::f32::consts::SQRT_2 - 1.0) * dx.min(dy)) * CELL_SIZE / fastest
    };

    let mut states = States {
        tiles: HashMap::new(),
    };
    let mut open = BinaryHeap::new();
    if let Some((state, at)) = states.slot(grids, start.0, start.1, start.2) {
        state.cost[at] = 0.0;
    }
    let start_node = pack(start.0, start.1, start.2);
    open.push(Reverse((estimate(start.0, start.1).to_bits(), start_node)));
    let mut explored = 0;
    while let Some(Reverse((_, node))) = open.pop() {
        let (gx, gy, layer) = unpack(node);
        let Some((here, at)) = states.slot(grids, gx, gy, layer) else {
            continue;
        };
        if here.closed[at] {
            continue;
        }
        here.closed[at] = true;
        let cost = here.cost[at];
        explored += 1;
        if (gx, gy, layer) == goal {
            let steps = walk_back(grids, &mut states, goal, rules);
            let steps = straighten(grids, steps, rules);
            return Ok(measure(grids, steps, explored, rules));
        }
        if explored >= limit {
            return Err(PathError::Limit { explored });
        }
        let Some(cell) = grids.cell(gx, gy, layer) else {
            continue;
        };
        for (dx, dy) in NEIGHBOURS {
            let (Some(nx), Some(ny)) = (gx.checked_add_signed(dx), gy.checked_add_signed(dy))
            else {
                continue;
            };
            let diagonal = dx != 0 && dy != 0;
            // No squeezing past a corner something solid comes near.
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
                let Some(step) = step_cost(&cell, &next, distance, rules) else {
                    continue;
                };
                let Some((there, slot)) = states.slot(grids, nx, ny, next_layer) else {
                    continue;
                };
                let new_cost = cost + step;
                if there.closed[slot] || new_cost >= there.cost[slot] {
                    continue;
                }
                there.cost[slot] = new_cost;
                there.parent[slot] = node;
                let priority = new_cost + estimate(nx, ny);
                open.push(Reverse((priority.to_bits(), pack(nx, ny, next_layer))));
            }
        }
    }
    Err(PathError::NoPath { explored })
}

fn walk_back<F: FnMut(TileId) -> Option<TileGrid>>(
    grids: &mut Grids<F>,
    states: &mut States,
    goal: (u32, u32, usize),
    rules: &WalkRules,
) -> Vec<Step> {
    let mut nodes = vec![goal];
    let mut node = pack(goal.0, goal.1, goal.2);
    loop {
        let (gx, gy, layer) = unpack(node);
        let parent = states
            .slot(grids, gx, gy, layer)
            .map_or(NO_PARENT, |(state, at)| state.parent[at]);
        if parent == NO_PARENT {
            break;
        }
        nodes.push(unpack(parent));
        node = parent;
    }
    nodes.reverse();
    nodes
        .iter()
        .map(|&(gx, gy, layer)| step_at(grids, gx, gy, layer, rules))
        .collect()
}

fn step_at<F: FnMut(TileId) -> Option<TileGrid>>(
    grids: &mut Grids<F>,
    gx: u32,
    gy: u32,
    layer: usize,
    rules: &WalkRules,
) -> Step {
    let (x, y) = cell_centre(gx, gy);
    let cell = grids.cell(gx, gy, layer);
    Step {
        gx,
        gy,
        x,
        y,
        ground: cell.map_or(0.0, |cell| cell.ground),
        swims: cell.is_some_and(|cell| cell.swims(rules)),
        layer,
        corner: true,
    }
}

/// The cost of moving between two neighbouring steps, with the given rules.
fn move_cost<F: FnMut(TileId) -> Option<TileGrid>>(
    grids: &mut Grids<F>,
    from: &Step,
    to: &Step,
    rules: &WalkRules,
) -> Option<f32> {
    let here = grids.cell(from.gx, from.gy, from.layer)?;
    let there = grids.cell(to.gx, to.gy, to.layer)?;
    let diagonal = from.gx != to.gx && from.gy != to.gy;
    // No squeezing past a corner something solid comes near, as in the search.
    let step = (
        i32::from(to.gx > from.gx) - i32::from(to.gx < from.gx),
        i32::from(to.gy > from.gy) - i32::from(to.gy < from.gy),
    );
    if diagonal && !grids.diagonal_open((from.gx, from.gy), &here, step, rules) {
        return None;
    }
    let distance = if diagonal {
        CELL_SIZE * std::f32::consts::SQRT_2
    } else {
        CELL_SIZE
    };
    step_cost(&here, &there, distance, rules)
}

/// The cells a straight line from one step to another crosses, each on the surface nearest
/// in height to the last, and their cost; `None` where the line can't be walked.
fn line<F: FnMut(TileId) -> Option<TileGrid>>(
    grids: &mut Grids<F>,
    from: &Step,
    to: &Step,
    rules: &WalkRules,
) -> Option<(Vec<Step>, f32)> {
    let (x0, y0) = (from.gx as f32 + 0.5, from.gy as f32 + 0.5);
    let (x1, y1) = (to.gx as f32 + 0.5, to.gy as f32 + 0.5);
    let samples = ((x1 - x0).abs().max((y1 - y0).abs()) * 4.0).ceil().max(1.0) as usize;
    let mut steps = vec![*from];
    let mut cost = 0.0;
    for sample in 1..=samples {
        let t = sample as f32 / samples as f32;
        let (gx, gy) = (
            (x0 + (x1 - x0) * t).floor() as u32,
            (y0 + (y1 - y0) * t).floor() as u32,
        );
        let last = *steps.last()?;
        if (gx, gy) == (last.gx, last.gy) {
            continue;
        }
        let mut best: Option<(f32, Step, f32)> = None;
        for layer in 0..grids.layers(gx, gy) {
            let next = step_at(grids, gx, gy, layer, rules);
            let Some(step) = move_cost(grids, &last, &next, rules) else {
                continue;
            };
            let gap = (next.ground - last.ground).abs();
            if best.is_none_or(|(known, ..)| gap < known) {
                best = Some((gap, next, step));
            }
        }
        let (_, next, step) = best?;
        cost += step;
        steps.push(Step {
            corner: false,
            ..next
        });
    }
    let end = steps.last_mut()?;
    end.corner = true;
    let end = *end;
    if (end.gx, end.gy, end.layer) != (to.gx, to.gy, to.layer) {
        return None;
    }
    // The cells crossed form a staircase; the line itself is shorter.
    let stairs: f32 = steps
        .windows(2)
        .map(|pair| (pair[1].x - pair[0].x).hypot(pair[1].y - pair[0].y))
        .sum();
    let straight = (to.x - from.x).hypot(to.y - from.y);
    let scale = if stairs > 0.0 { straight / stairs } else { 1.0 };
    Some((steps, cost * scale))
}

/// Straightens the grid's staircase: from each point, the farthest later point a straight line
/// reaches walkably at no more than the path's own cost (so it never cuts over a hill the
/// path went round), found by doubling and then halving the reach.
fn straighten<F: FnMut(TileId) -> Option<TileGrid>>(
    grids: &mut Grids<F>,
    steps: Vec<Step>,
    rules: &WalkRules,
) -> Vec<Step> {
    if steps.len() < 3 {
        return steps;
    }
    let mut cumulative = vec![0.0f32; steps.len()];
    for index in 1..steps.len() {
        let step = move_cost(grids, &steps[index - 1], &steps[index], rules).unwrap_or(f32::MAX);
        cumulative[index] = cumulative[index - 1] + step;
    }
    let last = steps.len() - 1;
    let mut out = vec![steps[0]];
    let mut anchor = 0;
    while anchor < last {
        let try_line = |grids: &mut Grids<F>, end: usize| {
            let budget = (cumulative[end] - cumulative[anchor]) * 1.02 + 0.1;
            line(grids, &steps[anchor], &steps[end], rules).filter(|(_, cost)| *cost <= budget)
        };
        let mut good = anchor + 1;
        let mut good_line = vec![steps[anchor], steps[anchor + 1]];
        good_line[1].corner = true;
        // Double the reach while the line holds, then halve the gap to the first failure.
        let mut reach = 2;
        let mut bad = None;
        while anchor + reach <= last {
            match try_line(grids, anchor + reach) {
                Some((found, _)) => {
                    good = anchor + reach;
                    good_line = found;
                    reach *= 2;
                }
                None => {
                    bad = Some(anchor + reach);
                    break;
                }
            }
        }
        if bad.is_none() && good < last {
            match try_line(grids, last) {
                Some((found, _)) => {
                    good = last;
                    good_line = found;
                }
                None => bad = Some(last),
            }
        }
        if let Some(mut bad) = bad {
            while bad - good > 1 {
                let middle = (good + bad) / 2;
                match try_line(grids, middle) {
                    Some((found, _)) => {
                        good = middle;
                        good_line = found;
                    }
                    None => bad = middle,
                }
            }
        }
        out.extend_from_slice(&good_line[1..]);
        anchor = good;
    }
    out
}

/// Length, swum length and travel time of a path, along the straight lines between its
/// corners (the cells between, a staircase, scaled to the line).
fn measure<F: FnMut(TileId) -> Option<TileGrid>>(
    grids: &mut Grids<F>,
    steps: Vec<Step>,
    explored: usize,
    rules: &WalkRules,
) -> Path {
    let plain = rules.plain();
    let mut length = 0.0;
    let mut swim_length = 0.0;
    let mut seconds = 0.0;
    let mut start = 0;
    for index in 1..steps.len() {
        if !steps[index].corner && index + 1 < steps.len() {
            continue;
        }
        let segment = &steps[start..=index];
        let straight = (steps[index].x - steps[start].x).hypot(steps[index].y - steps[start].y);
        let mut stairs = 0.0;
        let mut swum = 0.0;
        let mut time = 0.0;
        for pair in segment.windows(2) {
            let leg = (pair[1].x - pair[0].x).hypot(pair[1].y - pair[0].y);
            stairs += leg;
            swum += leg
                * 0.5
                * (f32::from(u8::from(pair[0].swims)) + f32::from(u8::from(pair[1].swims)));
            time += move_cost(grids, &pair[0], &pair[1], &plain).unwrap_or(leg / plain.run_speed);
        }
        let scale = if stairs > 0.0 { straight / stairs } else { 1.0 };
        length += straight;
        swim_length += swum * scale;
        seconds += time * scale;
        start = index;
    }
    Path {
        steps,
        seconds,
        length,
        swim_length,
        explored,
    }
}

#[cfg(test)]
mod tests {
    use testresult::TestResult;

    use super::PathError;
    use super::find_path;
    use crate::coords::TileId;
    use crate::grid::CELL_SIZE;
    use crate::grid::CELLS_PER_TILE;
    use crate::grid::Cell;
    use crate::grid::Grids;
    use crate::grid::TileGrid;
    use crate::grid::WalkRules;
    use crate::grid::cell_centre;

    const PER: u32 = CELLS_PER_TILE as u32;

    const TILE: TileId = TileId { x: 30, y: 30 };

    /// A world point at a cell of the test tile, on its lowest dry surface.
    fn at(row: u32, column: u32) -> (f32, f32, Option<f32>) {
        let (x, y) = cell_centre(30 * PER + column, 30 * PER + row);
        (x, y, None)
    }

    /// One tile from a function of (row, column); the tiles around it don't exist.
    fn grids(
        cell: impl Fn(usize, usize) -> Cell + 'static,
    ) -> Grids<impl FnMut(TileId) -> Option<TileGrid>> {
        Grids::new(move |id| (id == TILE).then(|| TileGrid::from_fn(id, &cell)))
    }

    fn land(ground: f32) -> Cell {
        Cell::ground(ground)
    }

    #[test]
    fn walks_through_a_doorway_at_an_angle_and_not_through_a_wall() -> TestResult {
        // Flat ground at 10, cut by a wall 3 yards high at 45° to the grid, its cells only
        // corner to corner (row - column = 100.3), with a doorway `gap` yards wide at row 300.
        let built = |gap: f32| {
            let tile = crate::adt::Tile::flat(TILE, 10.0, None, false);
            let (north, west) = (TILE.north(), TILE.west());
            let point = |t: f32, z: f32| {
                let (row, column) = (t, t - 100.3);
                [north - row * CELL_SIZE, west - column * CELL_SIZE, z]
            };
            let half = gap / 2.0 / (std::f32::consts::SQRT_2 * CELL_SIZE);
            let pieces = [(100.3, 300.0 - half), (300.0 + half, 512.0)];
            let walls: Vec<crate::models::Mesh> = pieces
                .iter()
                .map(|(from, to)| crate::models::Mesh {
                    vertices: vec![
                        point(*from, 9.0),
                        point(*to, 9.0),
                        point(*to, 13.0),
                        point(*from, 13.0),
                    ],
                    triangles: vec![[0, 1, 2], [0, 2, 3]],
                })
                .collect();
            let grid = tile
                .map(|tile| TileGrid::build(&tile, &walls, &WalkRules::default()))
                .ok();
            Grids::new(move |id| (id == TILE).then(|| grid.clone()).flatten())
        };
        let rules = WalkRules::default();
        // From south-west of the wall to north-east of it.
        let (from, to) = (at(320, 100), at(100, 320));
        let through = find_path(&mut built(2.0), from, to, &rules, 2_000_000)?;
        assert!(through.length < 400.0, "{}", through.length);
        for gap in [0.0, 0.5] {
            let found = find_path(&mut built(gap), from, to, &rules, 2_000_000);
            assert!(
                matches!(found, Err(PathError::NoPath { .. })),
                "a {gap}-yard gap: {found:?}"
            );
        }
        Ok(())
    }

    #[test]
    fn crosses_open_ground_in_a_straight_line() -> TestResult {
        let mut grids = grids(|_, _| land(0.0));
        let rules = WalkRules::default();
        let path = find_path(&mut grids, at(10, 10), at(10, 60), &rules, 100_000)?;
        // A diagonal comes out straight, not as a staircase.
        let diagonal = find_path(&mut grids, at(10, 10), at(30, 60), &rules, 100_000)?;
        let straight = (20.0f32.hypot(50.0) * CELL_SIZE * 1.01).max(0.0);
        assert!(
            diagonal.length <= straight,
            "{} > {straight}",
            diagonal.length
        );
        assert_eq!(path.steps.len(), 51);
        assert!((path.length - 50.0 * CELL_SIZE).abs() < 0.01);
        assert!((path.seconds - path.length / rules.run_speed).abs() < 0.05);
        assert_eq!(path.waypoints(1.0).len(), 2);
        assert_eq!(grids.loaded(), vec![TILE]);
        Ok(())
    }

    #[test]
    fn goes_round_a_cliff_it_cant_climb() -> TestResult {
        // A plateau 30 yards up over rows 0..100, columns 50..60, except a ramp up at row 120
        // and beyond: the plateau runs to row 150 and rises gently from column 40.
        let mut grids = grids(|row, column| {
            let plateau = (50..60).contains(&column) && row < 150;
            if !plateau {
                return land(0.0);
            }
            if row >= 100 {
                // The ramp: rises 1 yard per cell (~25°) going north.
                land((150 - row).min(30) as f32)
            } else {
                land(30.0)
            }
        });
        let rules = WalkRules::default();
        // From the west foot of the cliff to the top: up the ramp at the south end.
        let path = find_path(&mut grids, at(20, 40), at(20, 55), &rules, 1_000_000)?;
        let deepest = path.steps.iter().map(|step| step.gy).max().unwrap_or(0) - 30 * PER;
        assert!(deepest >= 120, "went round to row {deepest}");
        let waypoints = path.waypoints(3.0);
        assert!(waypoints.len() < 10, "{waypoints:?}");
        let steepest = waypoints
            .iter()
            .map(|waypoint| waypoint.steepest_rise)
            .fold(0.0, f32::max);
        // Up the ramp, or onto its low end from the side: never steeper than the limit.
        assert!(steepest > 20.0 && steepest <= rules.max_slope, "{steepest}");
        // Back down there's no need: the drop off the west edge is a cliff too.
        let down = find_path(&mut grids, at(20, 55), at(20, 40), &rules, 1_000_000)?;
        assert!(down.seconds > 100.0 * CELL_SIZE / rules.run_speed);
        Ok(())
    }

    #[test]
    fn goes_round_a_hill_unless_over_saves_a_lot() -> TestResult {
        // A smooth mound 12 yards high around (50, 50), rising half a yard a cell.
        let mut grids = grids(|row, column| {
            let distance = (row as f32 - 50.0).hypot(column as f32 - 50.0);
            land((12.0 - distance * 0.5).max(0.0))
        });
        let highest = |path: &super::Path| {
            path.steps
                .iter()
                .map(|step| step.ground)
                .fold(0.0, f32::max)
        };
        // Without the preference the shortest way is straight over the top.
        let plain = WalkRules::default().plain();
        let over = find_path(&mut grids, at(50, 20), at(50, 80), &plain, 1_000_000)?;
        assert!(highest(&over) > 11.0, "{}", highest(&over));
        // With it, a player's way stays lower.
        let rules = WalkRules::default();
        let path = find_path(&mut grids, at(50, 20), at(50, 80), &rules, 1_000_000)?;
        assert!(highest(&path) < highest(&over) - 2.0, "{}", highest(&path));
        Ok(())
    }

    #[test]
    fn swims_only_when_it_pays() -> TestResult {
        // A river 10 cells wide along columns 100..110, crossing every row.
        let mut grids = grids(|_, column| {
            if (100..110).contains(&column) {
                Cell {
                    water: Some(0.0),
                    ..Cell::ground(-5.0)
                }
            } else {
                land(0.0)
            }
        });
        let rules = WalkRules::default();
        let path = find_path(&mut grids, at(50, 90), at(50, 120), &rules, 1_000_000)?;
        assert!((path.swim_length - 10.0 * CELL_SIZE).abs() < CELL_SIZE + 0.01);
        // Run to the bank, swim across, run on.
        let waypoints = path.waypoints(1.0);
        let swims: Vec<bool> = waypoints.iter().map(|waypoint| waypoint.swims).collect();
        assert_eq!(swims, vec![false, false, true, false]);
        assert!(
            waypoints
                .iter()
                .all(|waypoint| waypoint.steepest_rise < 1.0)
        );
        Ok(())
    }

    #[test]
    fn a_point_in_a_rock_starts_beside_it() -> TestResult {
        // A steep rock fills cell (10, 10); the rest is open ground.
        let mut grids = grids(|row, column| Cell {
            steep: (row, column) == (10, 10),
            ..land(if (row, column) == (10, 10) { 8.0 } else { 0.0 })
        });
        let rules = WalkRules::default();
        let path = find_path(&mut grids, at(10, 10), at(10, 20), &rules, 100_000)?;
        assert!(path.steps[0].gx != 30 * PER + 10 || path.steps[0].gy != 30 * PER + 10);
        assert!(path.length < 11.0 * CELL_SIZE);
        Ok(())
    }

    #[test]
    fn reports_blocked_ends_and_dead_ends() {
        let rules = WalkRules::default();
        // A band of holes across the whole tile, columns 98 to 102: nothing to stand on within
        // about 2 yards of column 100.
        let mut walled = grids(|_, column| Cell {
            hole: (96..=104).contains(&column),
            ..land(0.0)
        });
        assert_eq!(
            find_path(&mut walled, at(5, 100), at(5, 5), &rules, 1000),
            Err(PathError::Start)
        );
        assert!(matches!(
            find_path(&mut walled, at(5, 5), at(5, 200), &rules, 10_000_000),
            Err(PathError::NoPath { .. })
        ));
        assert!(matches!(
            find_path(&mut walled, at(5, 5), at(5, 90), &rules, 10),
            Err(PathError::Limit { explored: 10 })
        ));
    }
}

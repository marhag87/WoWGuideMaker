//! Zones: named maps placed in the world, for showing positions as zone percentages the way
//! the game and guide addons do ("Elwynn Forest 48.2, 42.9").

use std::collections::BTreeMap;

use serde::Deserialize;
use serde::Serialize;

use crate::ids::MapId;
use crate::ids::UiMapId;
use crate::position::Position;

/// A zone map and where it sits in the world. `origin`, `right` and `down` are the world
/// positions (yards) of the map points (0,0), (1,0) and (0,1).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Zone {
    pub id: UiMapId,
    pub name: String,
    pub map: MapId,
    pub origin: [f32; 2],
    pub right: [f32; 2],
    pub down: [f32; 2],
}

impl Zone {
    /// Map coordinates of a world position as percentages (0–100 inside the zone), or `None`
    /// on another map. Values outside 0–100 mean the position is outside the zone.
    pub fn local(&self, position: &Position) -> Option<(f32, f32)> {
        if position.map != self.map {
            return None;
        }
        let across = [
            self.right[0] - self.origin[0],
            self.right[1] - self.origin[1],
        ];
        let downwards = [self.down[0] - self.origin[0], self.down[1] - self.origin[1]];
        let offset = [position.x - self.origin[0], position.y - self.origin[1]];
        let det = across[0] * downwards[1] - across[1] * downwards[0];
        if det.abs() < f32::EPSILON {
            return None;
        }
        let x = (offset[0] * downwards[1] - offset[1] * downwards[0]) / det;
        let y = (across[0] * offset[1] - across[1] * offset[0]) / det;
        Some((x * 100.0, y * 100.0))
    }

    /// How far inside the zone map a position is: the distance to the nearest map edge in
    /// percent (0–50), or `None` outside the map. Zone maps are bounding rectangles that overlap
    /// their neighbours, so a point near one map's edge usually belongs to the next zone.
    pub fn margin(&self, position: &Position) -> Option<f32> {
        let (x, y) = self.local(position)?;
        let margin = x.min(100.0 - x).min(y).min(100.0 - y);
        (margin >= 0.0).then_some(margin)
    }

    /// The world position of map percentages (the inverse of [`Zone::local`]).
    pub fn world(&self, x: f32, y: f32) -> Position {
        let (x, y) = (x / 100.0, y / 100.0);
        Position::new(
            self.map,
            self.origin[0]
                + x * (self.right[0] - self.origin[0])
                + y * (self.down[0] - self.origin[0]),
            self.origin[1]
                + x * (self.right[1] - self.origin[1])
                + y * (self.down[1] - self.origin[1]),
        )
    }

    /// Area in square yards.
    pub fn area(&self) -> f32 {
        let across = [
            self.right[0] - self.origin[0],
            self.right[1] - self.origin[1],
        ];
        let downwards = [self.down[0] - self.origin[0], self.down[1] - self.origin[1]];
        (across[0] * downwards[1] - across[1] * downwards[0]).abs()
    }
}

/// Which zone positions belong to, learned from positions with a known zone (QuestieDB gives
/// every spawn's zone). The world is cut into square cells; each cell that has samples keeps
/// its most common zone.
///
/// Zone maps alone can't decide this: they are rectangles that overlap their neighbours.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct ZoneHints {
    /// Cell size in yards.
    pub cell: f32,
    /// Sorted by `(map, x, y)`, one per cell.
    pub cells: Vec<ZoneCell>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct ZoneCell {
    pub map: MapId,
    pub x: i32,
    pub y: i32,
    pub zone: UiMapId,
}

impl ZoneHints {
    /// Cells searched around a position, in each direction.
    pub const REACH: i32 = 2;

    /// Builds hints from samples. Ties go to the lower zone id.
    pub fn from_samples(cell: f32, samples: impl IntoIterator<Item = (UiMapId, Position)>) -> Self {
        let mut counts: BTreeMap<(MapId, i32, i32), BTreeMap<UiMapId, usize>> = BTreeMap::new();
        for (zone, position) in samples {
            let (x, y) = cell_of(cell, &position);
            *counts
                .entry((position.map, x, y))
                .or_default()
                .entry(zone)
                .or_default() += 1;
        }
        let cells = counts
            .into_iter()
            .filter_map(|((map, x, y), zones)| {
                let zone = zones
                    .into_iter()
                    .max_by(|a, b| a.1.cmp(&b.1).then(b.0.cmp(&a.0)))?
                    .0;
                Some(ZoneCell { map, x, y, zone })
            })
            .collect();
        Self { cell, cells }
    }

    /// Zones of the cells near a position, nearest cell first (at most `REACH` cells away).
    pub fn near(&self, position: &Position) -> Vec<UiMapId> {
        if self.cells.is_empty() || self.cell <= 0.0 {
            return Vec::new();
        }
        let (cx, cy) = cell_of(self.cell, position);
        let mut found: Vec<(i32, &ZoneCell)> = Vec::new();
        for x in cx - Self::REACH..=cx + Self::REACH {
            for y in cy - Self::REACH..=cy + Self::REACH {
                let key = (position.map, x, y);
                if let Ok(index) = self
                    .cells
                    .binary_search_by(|cell| (cell.map, cell.x, cell.y).cmp(&key))
                {
                    found.push(((x - cx).pow(2) + (y - cy).pow(2), &self.cells[index]));
                }
            }
        }
        found.sort_by_key(|(distance, cell)| (*distance, cell.x, cell.y));
        found.into_iter().map(|(_, cell)| cell.zone).collect()
    }
}

/// The zone a position is in: see [`crate::Dataset::zone_at`].
pub fn zone_of<'a>(
    zones: &'a BTreeMap<UiMapId, Zone>,
    hints: &ZoneHints,
    position: &Position,
) -> Option<&'a Zone> {
    let hinted = hints
        .near(position)
        .into_iter()
        .filter_map(|id| zones.get(&id))
        .find(|zone| zone.margin(position).is_some());
    match hinted {
        Some(zone) => Some(zone),
        None => zones
            .values()
            .filter_map(|zone| Some((zone, zone.margin(position)?)))
            .max_by(|a, b| a.1.total_cmp(&b.1).then(b.0.id.cmp(&a.0.id)))
            .map(|(zone, _)| zone),
    }
}

fn cell_of(cell: f32, position: &Position) -> (i32, i32) {
    (
        (position.x / cell).floor() as i32,
        (position.y / cell).floor() as i32,
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn local_coordinates_invert_the_placement() {
        // WoW style: map x runs along world −y, map y along world −x.
        let zone = Zone {
            id: UiMapId(1429),
            name: "Elwynn Forest".to_owned(),
            map: MapId(0),
            origin: [1000.0, 2000.0],
            right: [1000.0, 0.0],
            down: [-500.0, 2000.0],
        };
        let (x, y) = zone
            .local(&Position::new(MapId(0), 250.0, 1000.0))
            .expect("same map");
        assert!(
            (x - 50.0).abs() < 1e-3 && (y - 50.0).abs() < 1e-3,
            "{x}, {y}"
        );
        assert_eq!(zone.local(&Position::new(MapId(1), 0.0, 0.0)), None);
        let back = zone.world(50.0, 50.0);
        assert!((back.x - 250.0).abs() < 1e-3 && (back.y - 1000.0).abs() < 1e-3);
        assert!((zone.area() - 3_000_000.0).abs() < 1.0);
    }

    #[test]
    fn margin_is_the_distance_to_the_nearest_edge() {
        let zone = Zone {
            id: UiMapId(1),
            name: "Square".to_owned(),
            map: MapId(0),
            origin: [0.0, 0.0],
            right: [100.0, 0.0],
            down: [0.0, 100.0],
        };
        let margin = |x, y| zone.margin(&Position::new(MapId(0), x, y));
        assert_eq!(margin(50.0, 50.0), Some(50.0));
        assert_eq!(margin(10.0, 70.0), Some(10.0));
        assert_eq!(margin(-1.0, 50.0), None);
        assert_eq!(zone.margin(&Position::new(MapId(1), 50.0, 50.0)), None);
    }

    #[test]
    fn hints_keep_the_most_common_zone_per_cell() {
        let at = |x, y| Position::new(MapId(0), x, y);
        let hints = ZoneHints::from_samples(
            50.0,
            [
                (UiMapId(2), at(10.0, 10.0)),
                (UiMapId(1), at(20.0, 20.0)),
                (UiMapId(2), at(30.0, 30.0)),
                (UiMapId(3), at(160.0, 10.0)),
            ],
        );
        assert_eq!(hints.cells.len(), 2);
        assert_eq!(hints.near(&at(5.0, 5.0)), vec![UiMapId(2)]);
        assert_eq!(hints.near(&at(120.0, 10.0)), vec![UiMapId(3), UiMapId(2)]);
        assert_eq!(hints.near(&at(1000.0, 10.0)), Vec::<UiMapId>::new());
        assert_eq!(
            hints.near(&Position::new(MapId(1), 5.0, 5.0)),
            Vec::<UiMapId>::new()
        );
    }
}

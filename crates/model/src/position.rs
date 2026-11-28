use serde::Deserialize;
use serde::Serialize;

use crate::ids::MapId;

/// A point in world coordinates, in yards.
///
/// Zone percentages from QuestieDB and Wowhead are converted to world coordinates at import
/// time, so distances can be computed directly.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct Position {
    pub map: MapId,
    pub x: f32,
    pub y: f32,
}

impl Position {
    pub const fn new(map: MapId, x: f32, y: f32) -> Self {
        Self { map, x, y }
    }

    /// Straight-line distance in yards, or `None` if the points are on different maps.
    pub fn distance(&self, other: &Position) -> Option<f32> {
        // In f64 with a plain square root, not `hypot`: every platform rounds these the
        // same way, so the CLI and the web app (WASM) get identical distances and plans.
        (self.map == other.map).then(|| {
            let dx = f64::from(self.x - other.x);
            let dy = f64::from(self.y - other.y);
            (dx * dx + dy * dy).sqrt() as f32
        })
    }
}

/// Inclusive level range, e.g. an NPC that spawns at level 3 to 4.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct LevelRange {
    pub min: u8,
    pub max: u8,
}

impl LevelRange {
    pub const fn new(min: u8, max: u8) -> Self {
        Self { min, max }
    }

    pub const fn single(level: u8) -> Self {
        Self::new(level, level)
    }

    pub const fn contains(&self, level: u8) -> bool {
        self.min <= level && level <= self.max
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn distance_same_map() {
        let a = Position::new(MapId(0), 0.0, 0.0);
        let b = Position::new(MapId(0), 3.0, 4.0);
        assert_eq!(a.distance(&b), Some(5.0));
    }

    #[test]
    fn distance_different_maps() {
        let a = Position::new(MapId(0), 0.0, 0.0);
        let b = Position::new(MapId(1), 0.0, 0.0);
        assert_eq!(a.distance(&b), None);
    }

    #[test]
    fn level_range_contains() {
        let range = LevelRange::new(3, 4);
        assert!(!range.contains(2));
        assert!(range.contains(3));
        assert!(range.contains(4));
        assert!(!range.contains(5));
    }
}

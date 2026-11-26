//! Areas that can only be entered or left through a few exits, like a camp on a mesa reached
//! by one ramp. Straight-line travel estimates are badly wrong for them: leaving Camp Narache
//! for Bloodhoof means going west to the ramp first.

use serde::Deserialize;
use serde::Serialize;

use crate::ids::UiMapId;
use crate::source::Source;

/// An enclosed area, in the percentages of one zone map (as players read them in game).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Enclosure {
    pub name: String,
    /// The zone map the coordinates are in.
    pub zone: UiMapId,
    /// The area's outline, as zone percentages, in order around it. Empty means the whole zone:
    /// every position `Dataset::zone_at` puts in it (a city on a mesa, like Thunder Bluff).
    #[serde(default)]
    pub outline: Vec<[f32; 2]>,
    /// Where paths leave the area (outside it, at the bottom of the ramp), as zone percentages.
    pub exits: Vec<[f32; 2]>,
    /// Extra time each time an exit is used, such as waiting for and riding an elevator.
    #[serde(default)]
    pub exit_seconds: f32,
    pub source: Source,
    /// How the outline and exits were found.
    #[serde(default)]
    pub note: String,
}

/// Whether a point is inside a polygon (ray casting). Points exactly on an edge may go either
/// way.
pub fn inside(polygon: &[[f32; 2]], point: [f32; 2]) -> bool {
    let mut inside = false;
    let mut previous = match polygon.last() {
        Some(last) => *last,
        None => return false,
    };
    for &current in polygon {
        let crosses = (current[1] > point[1]) != (previous[1] > point[1]);
        if crosses {
            let x = current[0]
                + (point[1] - current[1]) * (previous[0] - current[0]) / (previous[1] - current[1]);
            if point[0] < x {
                inside = !inside;
            }
        }
        previous = current;
    }
    inside
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn points_inside_and_outside_a_polygon() {
        let square = [[0.0, 0.0], [10.0, 0.0], [10.0, 10.0], [0.0, 10.0]];
        assert!(inside(&square, [5.0, 5.0]));
        assert!(!inside(&square, [15.0, 5.0]));
        assert!(!inside(&square, [5.0, -1.0]));
        let notch = [
            [0.0, 0.0],
            [10.0, 0.0],
            [10.0, 10.0],
            [5.0, 5.0],
            [0.0, 10.0],
        ];
        assert!(!inside(&notch, [5.0, 8.0]), "inside the notch is outside");
        assert!(inside(&notch, [2.0, 3.0]));
        assert!(!inside(&[], [0.0, 0.0]));
    }
}

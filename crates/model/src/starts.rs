//! Where each race starts, in world coordinates.

use crate::MapId;
use crate::Position;
use crate::Race;

/// The races the web app offers, with their starting position. Human and Tauren are checked
/// against the game data; the others are the Classic starting points **(verify)**. Forever's
/// Skyborne races are left out until their start is known.
pub const STARTS: [(Race, &str, Position); 8] = [
    (
        Race::Human,
        "Northshire",
        Position::new(MapId(0), -8949.95, -132.49),
    ),
    (
        Race::Dwarf,
        "Coldridge Valley",
        Position::new(MapId(0), -6240.32, 331.03),
    ),
    (
        Race::Gnome,
        "Coldridge Valley",
        Position::new(MapId(0), -6240.32, 331.03),
    ),
    (
        Race::NightElf,
        "Shadowglen",
        Position::new(MapId(1), 10311.3, 832.46),
    ),
    (
        Race::Orc,
        "Valley of Trials",
        Position::new(MapId(1), -618.52, -4251.67),
    ),
    (
        Race::Troll,
        "Valley of Trials",
        Position::new(MapId(1), -618.52, -4251.67),
    ),
    (
        Race::Tauren,
        "Camp Narache",
        Position::new(MapId(1), -2917.58, -257.98),
    ),
    (
        Race::Undead,
        "Deathknell",
        Position::new(MapId(0), 1676.71, 1677.45),
    ),
];

/// Where a race starts (Northshire for one not in [`STARTS`]).
pub fn start_of(race: Race) -> Position {
    STARTS
        .iter()
        .find(|(known, ..)| *known == race)
        .map_or(STARTS[0].2, |(_, _, position)| *position)
}

//! Races, classes and factions.
//!
//! The Classic Era races plus Forever's Skyborne, which (like Pandaren in later expansions)
//! has one variant per faction.

use serde::Deserialize;
use serde::Serialize;

use crate::ids::TaxiNodeId;

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub enum Faction {
    Alliance,
    Horde,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub enum Race {
    Human,
    Dwarf,
    NightElf,
    Gnome,
    Orc,
    Undead,
    Tauren,
    Troll,
    SkyborneAlliance,
    SkyborneHorde,
}

impl Race {
    pub const ALL: [Race; 10] = [
        Race::Human,
        Race::Dwarf,
        Race::NightElf,
        Race::Gnome,
        Race::Orc,
        Race::Undead,
        Race::Tauren,
        Race::Troll,
        Race::SkyborneAlliance,
        Race::SkyborneHorde,
    ];

    /// The race's name as people write it: "Night Elf".
    pub const fn name(self) -> &'static str {
        match self {
            Race::Human => "Human",
            Race::Dwarf => "Dwarf",
            Race::NightElf => "Night Elf",
            Race::Gnome => "Gnome",
            Race::Orc => "Orc",
            Race::Undead => "Undead",
            Race::Tauren => "Tauren",
            Race::Troll => "Troll",
            Race::SkyborneAlliance => "Skyborne (Alliance)",
            Race::SkyborneHorde => "Skyborne (Horde)",
        }
    }

    pub const fn faction(self) -> Faction {
        match self {
            Race::Human | Race::Dwarf | Race::NightElf | Race::Gnome | Race::SkyborneAlliance => {
                Faction::Alliance
            }
            Race::Orc | Race::Undead | Race::Tauren | Race::Troll | Race::SkyborneHorde => {
                Faction::Horde
            }
        }
    }

    /// The flight points a new character of this race knows from the start: its home city's
    /// (the client's TaxiNodes ids). Night elves know Rut'theran Village, below Darnassus, and
    /// Auberdine across the sea (the player: "Night Elf starts with Rut'theran Village and
    /// Auberdine unlocked"). Skyborne start on Zephras Isle, which has none, knowing Stormwind
    /// or, for the Horde, Thunder Bluff and Orgrimmar (the player, 2026-12-12: "When they go to
    /// Mulgore they start with Thunder Bluff and Orgrimmar unlocked"; the Alliance's "start
    /// with stormwind unlocked, no other fps").
    pub const fn home_flight_points(self) -> &'static [TaxiNodeId] {
        match self {
            Race::Human => &[TaxiNodeId(2)],
            Race::Dwarf | Race::Gnome => &[TaxiNodeId(6)],
            Race::NightElf => &[TaxiNodeId(27), TaxiNodeId(26)],
            Race::Undead => &[TaxiNodeId(11)],
            Race::Tauren => &[TaxiNodeId(22)],
            Race::Orc | Race::Troll => &[TaxiNodeId(23)],
            Race::SkyborneAlliance => &[TaxiNodeId(2)],
            Race::SkyborneHorde => &[TaxiNodeId(22), TaxiNodeId(23)],
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub enum Class {
    Warrior,
    Paladin,
    Hunter,
    Rogue,
    Priest,
    Shaman,
    Mage,
    Warlock,
    Druid,
}

impl Class {
    pub const ALL: [Class; 9] = [
        Class::Warrior,
        Class::Paladin,
        Class::Hunter,
        Class::Rogue,
        Class::Priest,
        Class::Shaman,
        Class::Mage,
        Class::Warlock,
        Class::Druid,
    ];

    pub const fn name(self) -> &'static str {
        match self {
            Class::Warrior => "Warrior",
            Class::Paladin => "Paladin",
            Class::Hunter => "Hunter",
            Class::Rogue => "Rogue",
            Class::Priest => "Priest",
            Class::Shaman => "Shaman",
            Class::Mage => "Mage",
            Class::Warlock => "Warlock",
            Class::Druid => "Druid",
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn race_factions() {
        assert_eq!(Race::Gnome.faction(), Faction::Alliance);
        assert_eq!(Race::Troll.faction(), Faction::Horde);
        assert_eq!(Race::SkyborneAlliance.faction(), Faction::Alliance);
        assert_eq!(Race::SkyborneHorde.faction(), Faction::Horde);
    }

    #[test]
    fn night_elves_start_knowing_rutheran_village_and_auberdine() {
        assert_eq!(
            Race::NightElf.home_flight_points(),
            [TaxiNodeId(27), TaxiNodeId(26)]
        );
        assert_eq!(Race::Orc.home_flight_points(), [TaxiNodeId(23)]);
    }

    #[test]
    fn skyborne_start_knowing_their_factions_capitals() {
        assert_eq!(
            Race::SkyborneAlliance.home_flight_points(),
            [TaxiNodeId(2)],
            "Stormwind"
        );
        assert_eq!(
            Race::SkyborneHorde.home_flight_points(),
            [TaxiNodeId(22), TaxiNodeId(23)],
            "Thunder Bluff and Orgrimmar"
        );
    }
}

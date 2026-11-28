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

    /// The flight point a new character of this race knows from the start: its home city's
    /// (the client's TaxiNodes ids). Night elves know Rut'theran Village, below Darnassus
    /// **(verify)**. `None` for Skyborne, whose home isn't known yet.
    pub const fn home_flight_point(self) -> Option<TaxiNodeId> {
        match self {
            Race::Human => Some(TaxiNodeId(2)),
            Race::Dwarf | Race::Gnome => Some(TaxiNodeId(6)),
            Race::NightElf => Some(TaxiNodeId(27)),
            Race::Undead => Some(TaxiNodeId(11)),
            Race::Tauren => Some(TaxiNodeId(22)),
            Race::Orc | Race::Troll => Some(TaxiNodeId(23)),
            Race::SkyborneAlliance | Race::SkyborneHorde => None,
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
}

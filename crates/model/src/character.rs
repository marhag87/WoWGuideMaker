//! Races, classes and factions.
//!
//! The Classic Era races plus Forever's Skyborne, which (like Pandaren in later expansions)
//! has one variant per faction.

use serde::Deserialize;
use serde::Serialize;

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

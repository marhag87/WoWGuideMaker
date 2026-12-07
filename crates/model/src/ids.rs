//! Typed ids. Each kind of game entity gets its own newtype so ids can't be mixed up.

use std::fmt;

use serde::Deserialize;
use serde::Serialize;

macro_rules! id_type {
    ($(#[$meta:meta])* $name:ident($inner:ty), $label:literal) => {
        $(#[$meta])*
        #[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
        #[serde(transparent)]
        pub struct $name(pub $inner);

        impl fmt::Display for $name {
            fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                write!(f, concat!($label, " {}"), self.0)
            }
        }
    };
}

id_type!(
    /// Quest id, as used by the game client (and QuestieDB / Wowhead).
    QuestId(u32),
    "quest"
);
id_type!(
    /// NPC (creature) id.
    NpcId(u32),
    "npc"
);
id_type!(
    /// Game object id (chests, herbs, signs, quest objects).
    ObjectId(u32),
    "object"
);
id_type!(
    /// Item id.
    ItemId(u32),
    "item"
);
id_type!(
    /// Continent or instance map id.
    MapId(u16),
    "map"
);
id_type!(
    /// Flight path node id.
    TaxiNodeId(u16),
    "taxi node"
);
id_type!(
    /// Spell id, as used by the game client.
    SpellId(u32),
    "spell"
);
id_type!(
    /// Skill id (professions, weapon skills): quests needing a profession say which.
    SkillId(u16),
    "skill"
);
id_type!(
    /// UiMap id: a map as the game's map UI knows it (zones, cities, continents).
    UiMapId(u32),
    "ui map"
);
id_type!(
    /// Dungeon id: QuestieDB's area id for it (718 for Wailing Caverns).
    DungeonId(u16),
    "dungeon"
);
id_type!(
    /// Faction id, as the game's `Faction.dbc` and QuestieDB's reputation rewards have it (576
    /// for Timbermaw Hold).
    FactionId(u32),
    "faction"
);

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn display_includes_kind() {
        assert_eq!(QuestId(783).to_string(), "quest 783");
        assert_eq!(TaxiNodeId(2).to_string(), "taxi node 2");
    }
}

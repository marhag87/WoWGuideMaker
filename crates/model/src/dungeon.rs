//! Dungeons: instances run with a group of five, with the quests QuestieDB sorts under them and
//! what is found only inside. See `docs/data-model.md` and `docs/planner.md` (dungeons).

use serde::Deserialize;
use serde::Serialize;

use crate::ids::DungeonId;
use crate::ids::NpcId;
use crate::ids::ObjectId;
use crate::ids::QuestId;
use crate::position::LevelRange;
use crate::position::Position;
use crate::source::Source;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Dungeon {
    /// QuestieDB's area id for it: 718 for Wailing Caverns.
    pub id: DungeonId,
    pub name: String,
    /// Where it is entered: its instance portal (OpenMap's, from the client's tables), else
    /// QuestieDB's entrance. A run starts and ends here, and spawns inside the instance are
    /// placed here (`Npc::spawns`, `GameObject::spawns`), since that is what travel to them
    /// depends on.
    pub entrances: Vec<Position>,
    /// Levels the group finder lists it for (OpenMap, from Forever's client tables).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub levels: Option<LevelRange>,
    /// Raids are never planned.
    #[serde(default)]
    pub raid: bool,
    /// Quests QuestieDB sorts under it, in id order. Their chains and follow-ups may be
    /// sorted elsewhere (In Nightmares, after The Glowing Shard, is a Barrens quest).
    #[serde(default)]
    pub quests: Vec<QuestId>,
    /// NPCs found inside, in id order. Their kills and drops come from a run. Some live
    /// outside too (the Deviate creatures of the outer cave), with spawns of their own there.
    #[serde(default)]
    pub npcs: Vec<NpcId>,
    /// Objects found inside, in id order (Serpentbloom).
    #[serde(default)]
    pub objects: Vec<ObjectId>,
    /// A full run, by hand (`data/forever/dungeons.ron`). Without it, it isn't planned.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub run: Option<DungeonRun>,
}

impl Dungeon {
    /// Whether this spawn of one of its NPCs or objects stands for one inside: placed at an
    /// entrance.
    pub fn is_inside(&self, spawn: &Position) -> bool {
        self.entrances.contains(spawn)
    }
}

/// What a full run kills: a group of five at the dungeon's level, clearing it for every quest
/// inside. How long it takes is the player's setting (`sim::DungeonRuns`), the same for every
/// dungeon.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct DungeonRun {
    /// Mobs killed, bosses included. Dungeon mobs are elites.
    pub kills: u16,
    /// Their levels.
    pub mob_levels: LevelRange,
    pub source: Source,
    #[serde(default)]
    pub note: String,
}

/// Hand-made data for a dungeon (`data/forever/dungeons.ron`), matched by id; the name is
/// there to read and is checked.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct DungeonCorrection {
    pub id: DungeonId,
    pub name: String,
    pub run: DungeonRun,
    /// A wing of a dungeon QuestieDB has as one, run on its own: then `id` and `name` are the
    /// wing's, and it is matched by the dungeon it is a wing of.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub wing_of: Option<WingOf>,
}

/// What makes a wing of a dungeon (Scarlet Monastery's four, the player: "very spread out in
/// level range but have quests that span all wings"). Each becomes a dungeon of its own, with
/// the wing's id and name (OpenMap's, for its levels), the dungeon's entrance, the NPCs and
/// objects listed here, those inside the dungeon listed for no wing (trash, found all over),
/// and the dungeon's quests done on its own: a quest whose targets, giver and ender are in no
/// wing's list goes with every wing. QuestieDB places everything inside in the one dungeon.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct WingOf {
    /// The dungeon as QuestieDB has it, and its name, checked.
    pub dungeon: DungeonId,
    pub name: String,
    /// Found in this wing only: the bosses, quest givers and objects quests need.
    pub npcs: Vec<NpcId>,
    #[serde(default)]
    pub objects: Vec<ObjectId>,
}

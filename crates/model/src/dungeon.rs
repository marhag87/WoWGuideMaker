//! Dungeons: instances run with a group of five, with the quests QuestieDB sorts under them and
//! what is found only inside. See `docs/data-model.md` and `docs/planner.md` (dungeons).

use serde::Deserialize;
use serde::Serialize;

use crate::ids::DungeonId;
use crate::ids::ItemId;
use crate::ids::NpcId;
use crate::ids::ObjectId;
use crate::ids::QuestId;
use crate::position::LevelRange;
use crate::position::Position;
use crate::source::DropChance;
use crate::source::Source;
use crate::source::Sourced;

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
    /// Its bosses summoned with an item, by hand (`data/forever/dungeons.ron`): Gahz'rilla.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub summons: Vec<Summon>,
}

impl Dungeon {
    /// Whether this spawn of one of its NPCs or objects stands for one inside: placed at an
    /// entrance.
    pub fn is_inside(&self, spawn: &Position) -> bool {
        self.entrances.contains(spawn)
    }

    /// Whether a run reaches a quest's spot: one within `radius` of an entrance, where spots
    /// inside are placed (Willix the Importer's escort ends at Razorfen Kraul's door, inside;
    /// Jail Break!'s spot is in Blackrock Depths' prison).
    pub fn reaches(&self, spot: &Position, radius: f32) -> bool {
        self.entrances
            .iter()
            .any(|entrance| entrance.distance(spot).is_some_and(|yards| yards <= radius))
    }

    /// The summoning of this boss of its, if it is summoned with an item.
    pub fn summon(&self, npc: NpcId) -> Option<&Summon> {
        self.summons.iter().find(|summon| summon.npc == npc)
    }
}

/// A boss called up with an item: Zul'Farrak's Gahz'rilla, at the gong by the Sacred Pool,
/// with the Mallet of Zul'Farrak (the player: "you need it to summon Gahz'rilla"). One in the
/// group needs the item, and it is kept after ("Only one person in the party needs to have
/// it. And you keep it after use"), so a run that has a quest's work to do on the boss gets it
/// first when nobody has one (`sim::Step::Fetch`). By hand (`data/forever/dungeons.ron`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Summon {
    /// The boss, one of the dungeon's NPCs.
    pub npc: NpcId,
    /// What summons it: the Mallet of Zul'Farrak.
    pub item: ItemId,
    /// What `item` is made from, by using it at `at`: the Sacred Mallet Qiaga the Keeper
    /// drops, used at the Altar of Zul she keeps atop Jintha'Alor.
    pub from: ItemId,
    pub at: Position,
    /// The place, for guides: "the Altar of Zul".
    pub place: String,
    /// How often `from` drops, where QuestieDB has no rate (Wowhead's, by the tooltip check).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub chance: Option<Sourced<DropChance>>,
    pub source: Source,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub note: String,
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
    /// Its bosses summoned with an item (Gahz'rilla, with the Mallet of Zul'Farrak).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub summons: Vec<Summon>,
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

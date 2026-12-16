//! NPCs, game objects and items.

use serde::Deserialize;
use serde::Serialize;

use crate::character::Class;
use crate::character::Faction;
use crate::ids::ItemId;
use crate::ids::NpcId;
use crate::ids::ObjectId;
use crate::ids::TaxiNodeId;
use crate::position::LevelRange;
use crate::position::Position;
use crate::source::DropChance;
use crate::source::Source;
use crate::source::Sourced;

/// The most spawn points a named mob has: one of it, seen at any of them. Owatanka and the
/// Barrens' other hunted beasts roam between four; a mob with more is a kind of mob (Lost
/// Watchers have 79).
pub const NAMED_SPAWNS: usize = 4;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Npc {
    pub id: NpcId,
    pub name: String,
    pub level: LevelRange,
    #[serde(default)]
    pub rank: Rank,
    pub spawns: Vec<Position>,
    /// Respawn time in seconds, when known.
    #[serde(default)]
    pub respawn: Option<Sourced<f32>>,
    #[serde(default)]
    pub services: Vec<Service>,
    /// Factions this NPC is friendly to. Empty when unknown or hostile to both, so services
    /// (trainers, innkeepers) are only filtered when it is known.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub friendly_to: Vec<Faction>,
    /// For a class trainer that stops short, the highest level whose spells it teaches: the
    /// starting areas' trainers teach up to level 6 (Jen'shan in the Valley of Trials), and
    /// later ranks are learned elsewhere. `None`: it teaches every level.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub trains_up_to: Option<Sourced<u8>>,
}

impl Npc {
    /// Whether players of `faction` can use this NPC's services, as far as we know.
    pub fn serves(&self, faction: Faction) -> bool {
        self.friendly_to.is_empty() || self.friendly_to.contains(&faction)
    }

    /// The highest level whose class spells this NPC teaches: [`Npc::trains_up_to`], or
    /// every level.
    pub fn teaches_up_to(&self) -> u8 {
        self.trains_up_to.map_or(u8::MAX, |level| level.value)
    }
}

/// A class trainer that teaches spells only up to a level, marked by hand
/// (`data/forever/trainers.ron`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct TrainerLimit {
    pub npc: NpcId,
    /// The trainer's name, checked against the dataset's on import.
    pub name: String,
    /// The highest level whose spells it teaches.
    pub level: u8,
    /// Why, for the next person to read the list.
    pub why: String,
}

#[derive(
    Debug, Clone, Copy, Default, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize,
)]
pub enum Rank {
    #[default]
    Normal,
    Elite,
    Rare,
    RareElite,
    Boss,
}

impl Rank {
    pub const fn is_elite(self) -> bool {
        matches!(self, Rank::Elite | Rank::RareElite | Rank::Boss)
    }
}

/// What an NPC offers besides quests.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub enum Service {
    Innkeeper,
    FlightMaster(TaxiNodeId),
    ClassTrainer(Class),
    Vendor,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct GameObject {
    pub id: ObjectId,
    pub name: String,
    pub spawns: Vec<Position>,
    /// Respawn time in seconds, when known.
    #[serde(default)]
    pub respawn: Option<Sourced<f32>>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Item {
    pub id: ItemId,
    pub name: String,
    /// Where the item can be looted. Empty for items that are only handed out by quests.
    #[serde(default)]
    pub sources: Vec<ItemSource>,
}

/// An item's loot chance from one NPC, set by hand in place of the imported one
/// (`data/forever/drop_rates.ron`): where the imported rate is known to be wrong.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct DropCorrection {
    pub item: ItemId,
    pub npc: NpcId,
    /// Probability in `0.0..=1.0`.
    pub chance: f32,
    /// Kills it was counted over, when counted.
    #[serde(default)]
    pub samples: Option<u32>,
    /// `Manual` for a guess, `Log` for a count in game.
    pub source: Source,
    /// Why the imported rate was wrong, for the next person to read the list.
    pub why: String,
}

/// An item any mob in a level range may drop, at a very low chance, marked by hand
/// (`data/forever/world_drops.ron`): it can't be farmed, so no guide counts on getting one.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct WorldDrop {
    pub item: ItemId,
    /// Why, for the next person to read the list.
    pub why: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub enum ItemSource {
    Drop {
        npc: NpcId,
        chance: Sourced<DropChance>,
    },
    Object {
        object: ObjectId,
        chance: Sourced<DropChance>,
    },
    /// Bought from a vendor.
    Vendor { npc: NpcId },
    /// Dropped by any mob in a level range at a very low chance, in place of the mobs
    /// QuestieDB lists (a [`WorldDrop`]): never farmed, nor counted on from a dungeon run. A
    /// quest it starts is planned only for a character already holding one (the player, of
    /// the Pendant of Myzrael: "It should not be used in any guide since there it can't be
    /// grinded").
    WorldDrop { source: Source },
}

impl ItemSource {
    /// Loot chance, or `None` for items that are bought, or world drops.
    pub const fn chance(&self) -> Option<&Sourced<DropChance>> {
        match self {
            ItemSource::Drop { chance, .. } | ItemSource::Object { chance, .. } => Some(chance),
            ItemSource::Vendor { .. } | ItemSource::WorldDrop { .. } => None,
        }
    }
}

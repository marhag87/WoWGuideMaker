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
}

impl Npc {
    /// Whether players of `faction` can use this NPC's services, as far as we know.
    pub fn serves(&self, faction: Faction) -> bool {
        self.friendly_to.is_empty() || self.friendly_to.contains(&faction)
    }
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
}

impl ItemSource {
    /// Loot chance, or `None` for items that are bought.
    pub const fn chance(&self) -> Option<&Sourced<DropChance>> {
        match self {
            ItemSource::Drop { chance, .. } | ItemSource::Object { chance, .. } => Some(chance),
            ItemSource::Vendor { .. } => None,
        }
    }
}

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
use crate::travel::is_false;

/// The most spawn points a named mob has: one of it, seen at any of them. Owatanka and the
/// Barrens' other hunted beasts roam between four; a mob with more is a kind of mob (Lost
/// Watchers have 79), unless a quest or item is named after it ([`named_after`]).
pub const NAMED_SPAWNS: usize = 4;

/// Whether `text`, a quest's or an item's name, is named after the mob `mob`: "WANTED:
/// Ghostmaw", "Ghostmaw's Fang", "Lord Sarthiss' Head", "Heart of Vek'zol", or the quest
/// "Master Feardred". Such a mob is a named one, one of it alive at a time, however many
/// places it is seen at: QuestieDB has Ghostmaw at 169 along the Riverglades' river (the
/// player: "Ghostmaw spawns anywhere along the river"). An item of a kind of mob is named for
/// the kind ("Arbor Tarantula Specimen"), not as its own.
pub fn named_after(text: &str, mob: &str) -> bool {
    if mob.is_empty() {
        return false;
    }
    if text == mob
        || text
            .strip_suffix(mob)
            .is_some_and(|start| start.ends_with(": "))
    {
        return true;
    }
    if text
        .strip_suffix(mob)
        .is_some_and(|start| start.ends_with(" of "))
    {
        return true;
    }
    // A possessive, as a word of its own: "Ghostmaw's Fang", "Lord Sarthiss' Head".
    text.match_indices(mob).any(|(at, _)| {
        let starts_word = text[..at].is_empty() || text[..at].ends_with(' ');
        let rest = &text[at + mob.len()..];
        let possessive = rest
            .strip_prefix("'s")
            .or_else(|| rest.strip_prefix('\''))
            .is_some_and(|after| after.is_empty() || after.starts_with(' '));
        starts_word && possessive
    })
}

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
    /// A creature friendly to both factions that is fought all the same: a neutral beast, which
    /// doesn't attack first (the Mottled Boar, the Young Nightsaber). QuestieDB has everyone
    /// not hostile friendly, so these are the ones a quest sends players to kill or loot.
    /// Grinding may use them; they aren't fought on the way. Forever's own mobs, which
    /// QuestieDB has no faction for, come in as these too. Critters (the Rabbit, the Deer) never
    /// are: they give no experience.
    #[serde(default, skip_serializing_if = "is_false")]
    pub neutral: bool,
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

    /// Whether players fight it for experience: hostile to both factions, or [`Npc::neutral`].
    pub fn attackable(&self) -> bool {
        self.friendly_to.is_empty() || self.neutral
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
    /// An Auction House's auctioneer: sells what other players put up
    /// ([`ItemSource::Auction`]).
    Auctioneer,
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
    /// Seconds it lasts once looted, in real time: the Undamaged Venom Sac is gone after 30
    /// minutes, and its quest has to be handed in before then (the player: "Keep in mind that
    /// the venom sac is timed"). `None` lasts for good.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub spoils: Option<Sourced<f32>>,
}

/// How long a quest item lasts once you have it (`data/forever/item_durations.ron`): one a
/// quest collects spoils ([`Item::spoils`]), and one a quest only delivers is the quest's time
/// limit ([`crate::Quest::time_limit`]).
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct ItemDuration {
    pub item: ItemId,
    pub seconds: f32,
    pub source: Source,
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
/// Those QuestieDB has rates for are found on import (Jade, the Green Hills of Stranglethorn
/// pages).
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
    /// grinded"; of Jade: "Jade is not something you can count on to drop").
    WorldDrop { source: Source },
    /// Put up for sale by other players at the Auction House, bought from any
    /// [`Service::Auctioneer`] of the faction: ordinary items that don't bind (gems, cloth,
    /// herbs, bars, potions).
    Auction { source: Source },
}

impl ItemSource {
    /// Loot chance, or `None` for items that are bought, or world drops.
    pub const fn chance(&self) -> Option<&Sourced<DropChance>> {
        match self {
            ItemSource::Drop { chance, .. } | ItemSource::Object { chance, .. } => Some(chance),
            ItemSource::Vendor { .. }
            | ItemSource::WorldDrop { .. }
            | ItemSource::Auction { .. } => None,
        }
    }
}

impl Item {
    /// Whether players sell it at the Auction House.
    pub fn auctioned(&self) -> bool {
        self.sources
            .iter()
            .any(|source| matches!(source, ItemSource::Auction { .. }))
    }

    /// Whether it can be had without the Auction House: farmed or gathered, or bought from a
    /// vendor.
    pub fn obtainable(&self) -> bool {
        self.sources.iter().any(|source| {
            matches!(
                source,
                ItemSource::Drop { .. } | ItemSource::Object { .. } | ItemSource::Vendor { .. }
            )
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn quests_and_items_named_after_a_mob() {
        for (text, mob) in [
            ("WANTED: Ghostmaw", "Ghostmaw"),
            ("Ghostmaw's Fang", "Ghostmaw"),
            ("Lord Sarthiss' Head", "Lord Sarthiss"),
            ("Heart of Vek'zol", "Vek'zol"),
            ("Master Feardred", "Master Feardred"),
            ("Bones of Frezzlie Popwhiz", "Frezzlie Popwhiz"),
            ("Head Scratcher's Scratchers", "Head Scratcher"),
        ] {
            assert!(named_after(text, mob), "{text} names {mob}");
        }
    }

    #[test]
    fn items_of_a_kind_of_mob_are_not_named_after_it() {
        for (text, mob) in [
            ("Arbor Tarantula Specimen", "Arbor Tarantula"),
            ("Reanimator's Amulet", "Scourge Reanimator"),
            ("Dust Devil Debris", "Dust Devil"),
            ("Intact Tallstrider Beak", "Roving Tallstrider"),
            // Another name that starts or ends the same.
            ("Ghostmawler's Fang", "Ghostmaw"),
            ("Big Ghostmaw's Fang", "Big Ghost"),
            ("Old Ghostmaw's Fang", "Ghostmaw's"),
            ("Heart of Vek'zol", ""),
        ] {
            assert!(!named_after(text, mob), "{text} doesn't name {mob}");
        }
    }
}

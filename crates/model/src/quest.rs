use serde::Deserialize;
use serde::Serialize;

use crate::character::Class;
use crate::character::Race;
use crate::ids::FactionId;
use crate::ids::ItemId;
use crate::ids::NpcId;
use crate::ids::ObjectId;
use crate::ids::QuestId;
use crate::ids::SkillId;
use crate::ids::SpellId;
use crate::position::Position;
use crate::source::Source;
use crate::source::Sourced;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Quest {
    pub id: QuestId,
    pub name: String,
    /// Quest level. Quest XP falls off based on the player's level relative to this.
    pub level: u8,
    /// Lowest player level that can accept the quest.
    pub min_level: u8,
    /// XP for turning the quest in at full value (before gray-level falloff).
    pub xp: Sourced<u32>,
    /// Where the quest can be picked up. Usually one entry.
    pub starts: Vec<Endpoint>,
    /// Where the quest can be turned in. Usually one entry.
    pub ends: Vec<Endpoint>,
    #[serde(default)]
    pub objectives: Vec<Objective>,
    #[serde(default)]
    pub requirements: Requirements,
    #[serde(default)]
    pub prerequisites: Prerequisites,
    /// The quest this one is a step of (QuestieDB's parent quest): it is offered only while
    /// that quest is in the log, and that quest's work and hand-in wait until it is handed in.
    /// Witch Doctor Unbagwa's Stranglethorn Fever takes the Gorilla Fangs he summons Mokk the
    /// Savage with, whose heart Fin Fizracket's Stranglethorn Fever asks for (the player:
    /// "Heart of Mokk needs fangs to summon").
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub parent: Option<QuestId>,
    /// Items handed to the player on accept (letters, ledgers), or looted as it, for a
    /// [`QuestTag::HandIn`]. They take bag space.
    #[serde(default)]
    pub provided_items: Vec<ItemId>,
    /// Items each character must get before the quest's work can be done, which it neither
    /// gives nor asks for: The Sacred Flame's Etched Phial, which the dryads at Raynewood
    /// Retreat carry and the Ashenvale Moonwell fills into the Filled Etched Phial it asks for
    /// (the player: "This one requires a drop before you can fill it"). QuestieDB's required
    /// source items, those the data has a source for.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub needs: Vec<ItemId>,
    #[serde(default)]
    pub rewards: Rewards,
    #[serde(default)]
    pub tags: Vec<QuestTag>,
    /// Suggested group size, `0` when not a group quest.
    #[serde(default)]
    pub suggested_group: u8,
    /// Timed quests: seconds from accepting to turning in before the quest fails.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub time_limit: Option<Sourced<f32>>,
}

impl Quest {
    pub fn has_tag(&self, tag: QuestTag) -> bool {
        self.tags.contains(&tag)
    }

    /// A quest only some classes can take.
    pub fn is_class_quest(&self) -> bool {
        !self.requirements.classes.is_empty()
    }
}

/// Something a quest is picked up from or turned in to.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub enum Endpoint {
    Npc(NpcId),
    Object(ObjectId),
    /// Quest started by an item, typically a drop. Only valid in `Quest::starts`.
    Item(ItemId),
}

/// Counts are `Sourced` because imported counts are often guessed from the quest text.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub enum Objective {
    /// Kill credit. Shared within a group.
    Kill { npc: NpcId, count: Sourced<u16> },
    /// Kill credit from any of several NPCs, e.g. one objective that several kinds of
    /// cultist count toward.
    KillAny {
        npcs: Vec<NpcId>,
        count: Sourced<u16>,
    },
    /// Collect items. Each group member needs their own.
    Collect { item: ItemId, count: Sourced<u16> },
    /// Use a game object directly (no item involved).
    Interact {
        object: ObjectId,
        count: Sourced<u16>,
    },
    /// Reach a location: an area to explore, or a hidden marker where something happens
    /// (Valuable Vantages' three peaks, Andorhal's watchtowers).
    Explore {
        position: Position,
        radius: f32,
        /// The quest's item to use there (the Apothecary Vials placed on each peak).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        item: Option<ItemId>,
    },
    /// Take someone somewhere, or stand by them through their event (Escorting Erland,
    /// Defend Shakes O'Breen): they set off from the quest giver once the quest is accepted,
    /// at their own pace and with their own script, and on a busy server someone else may
    /// have them first.
    Escort {
        /// Where it ends (QuestieDB's end trigger).
        to: Position,
        radius: f32,
        /// The quest log's line for it ("Erland must reach Rane Yorick").
        #[serde(default, skip_serializing_if = "Option::is_none")]
        text: Option<String>,
    },
    /// Speak with a friendly NPC.
    Talk { npc: NpcId },
    /// Use an item on a creature without killing it: tame a Swoop with the Taming Rod, and
    /// similar. No kill, so no kill XP. From QuestieDB creature objectives marked as
    /// interactions; the item is the one the quest provides, when it does.
    UseOn {
        npc: NpcId,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        item: Option<ItemId>,
        count: Sourced<u16>,
    },
    /// Cast a spell, wherever the character is: The Goddess Provides has a Night Elf cast
    /// Elune's Light and Shadowmeld. QuestieDB has the spell but not its name, so `text` is
    /// the quest's objective text, which names it ("Cast Elune's Light and Shadowmeld.").
    Cast {
        spell: SpellId,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        text: Option<String>,
    },
}

impl Objective {
    /// How many kills, items or uses are needed. `1` for exploring and talking.
    pub fn count(&self) -> u16 {
        match self {
            Objective::Kill { count, .. }
            | Objective::KillAny { count, .. }
            | Objective::Collect { count, .. }
            | Objective::Interact { count, .. }
            | Objective::UseOn { count, .. } => count.value,
            Objective::Explore { .. }
            | Objective::Escort { .. }
            | Objective::Talk { .. }
            | Objective::Cast { .. } => 1,
        }
    }

    /// Replace the count, for objectives that have one. Returns whether it did.
    pub fn set_count(&mut self, new: crate::source::Sourced<u16>) -> bool {
        match self {
            Objective::Kill { count, .. }
            | Objective::KillAny { count, .. }
            | Objective::Collect { count, .. }
            | Objective::Interact { count, .. }
            | Objective::UseOn { count, .. } => {
                *count = new;
                true
            }
            Objective::Explore { .. }
            | Objective::Escort { .. }
            | Objective::Talk { .. }
            | Objective::Cast { .. } => false,
        }
    }
}

/// An objective count read elsewhere, which replaces the count guessed from quest text
/// (`data/forever/objective_counts.ron`): the game's, from a character snapshot, or Wowhead's.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub struct ObservedCount {
    pub quest: QuestId,
    /// Index in the dataset's objectives.
    pub objective: usize,
    pub count: u16,
    /// Where it was read: `Log` (left out) for the game's, `Wowhead` for its quest tooltip.
    #[serde(default = "logged", skip_serializing_if = "is_logged")]
    pub source: Source,
}

const fn logged() -> Source {
    Source::Log
}

fn is_logged(source: &Source) -> bool {
    *source == Source::Log
}

/// A quest's XP from elsewhere, for a quest QuestieDB has none for, whose XP would otherwise be
/// guessed (`data/forever/quest_xp.ron`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct XpCorrection {
    pub quest: QuestId,
    pub xp: u32,
    /// Where it was read: `Wowhead` for its quest page, `Log` for the game's own.
    pub source: Source,
}

/// A quest kept out of the dataset by hand: Forever has it, but it can't be done as QuestieDB
/// describes it (`data/forever/hidden_quests.ron`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct HiddenQuest {
    pub quest: QuestId,
    /// Why, for the next person to read the list.
    pub why: String,
}

/// Who may take the quest. Empty lists mean "anyone".
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Requirements {
    #[serde(default)]
    pub races: Vec<Race>,
    #[serde(default)]
    pub classes: Vec<Class>,
    #[serde(default)]
    pub skill: Option<SkillRequirement>,
    /// At least this standing to take the quest (QuestieDB's `requiredMinRep`): Broken Tears
    /// asks for Friendly with the Magram.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub min_standing: Option<StandingNeed>,
    /// At most this standing to take it (`requiredMaxRep`): quests for those a faction doesn't
    /// like yet.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_standing: Option<StandingNeed>,
    /// A standing to reach before handing it in (a reputation objective): Magram Alliance's
    /// "Gain a Friendly reputation with the Magram, then speak with Warug".
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reach_standing: Option<StandingNeed>,
}

impl Requirements {
    /// Whether a character of this race and class meets the race and class requirements.
    /// Skill requirements are checked separately, since skill levels change while leveling.
    pub fn allows(&self, race: Race, class: Class) -> bool {
        (self.races.is_empty() || self.races.contains(&race))
            && (self.classes.is_empty() || self.classes.contains(&class))
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct SkillRequirement {
    pub skill: SkillId,
    pub min: u16,
}

/// A standing with a faction, in the game's reputation points: 0 is the bottom of Neutral, 3000
/// of Friendly, -3000 of Unfriendly (see [`crate::Standing`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct StandingNeed {
    pub faction: FactionId,
    pub value: i32,
}

/// Which quests must (or must not) be done before this one.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Prerequisites {
    /// Every one of these must be turned in.
    #[serde(default)]
    pub all_of: Vec<QuestId>,
    /// At least one of these must be turned in.
    #[serde(default)]
    pub any_of: Vec<QuestId>,
    /// Accepting or completing any of these makes this quest unavailable, e.g. two
    /// breadcrumbs leading to the same NPC.
    #[serde(default)]
    pub exclusive_with: Vec<QuestId>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Rewards {
    /// Copper.
    #[serde(default)]
    pub money: u32,
    /// Always given.
    #[serde(default)]
    pub items: Vec<ItemId>,
    /// Pick one.
    #[serde(default)]
    pub choice_items: Vec<ItemId>,
    /// Reputation given (QuestieDB's): with the factions whose standing opens a way
    /// ([`crate::Reputation`]) only, as the plan counts on those.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub reputation: Vec<(FactionId, i32)>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub enum QuestTag {
    Elite,
    Escort,
    Dungeon,
    Raid,
    Pvp,
    /// It asks for work the data doesn't list: one of Forever's own quests that QuestieDB
    /// gives no objectives, handed in where it is taken (Herbs of the Hollow: "Collect 10
    /// Dried Hanging Herbs"). Never planned; in a log, done only when the game says so.
    UnknownWork,
    /// Nothing to accept: a book looted from an object (its start) and handed in at its ender,
    /// who offers it only to whoever carries one (Season of Discovery's librarians' books: The
    /// Lessons of Ta'zo, from the Mural of Ta'zo). Its accept is the looting; the book is its
    /// provided item.
    HandIn,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn empty_requirements_allow_anyone() {
        let requirements = Requirements::default();
        assert!(requirements.allows(Race::Orc, Class::Shaman));
    }

    #[test]
    fn class_requirement() {
        let requirements = Requirements {
            classes: vec![Class::Warrior, Class::Paladin],
            ..Requirements::default()
        };
        assert!(requirements.allows(Race::Human, Class::Paladin));
        assert!(!requirements.allows(Race::Human, Class::Mage));
    }

    #[test]
    fn race_and_class_requirement() {
        let requirements = Requirements {
            races: vec![Race::Dwarf],
            classes: vec![Class::Hunter],
            ..Requirements::default()
        };
        assert!(requirements.allows(Race::Dwarf, Class::Hunter));
        assert!(!requirements.allows(Race::NightElf, Class::Hunter));
        assert!(!requirements.allows(Race::Dwarf, Class::Warrior));
    }

    #[test]
    fn counts_can_be_replaced_where_they_exist() {
        use crate::ids::NpcId;
        use crate::source::Source;
        use crate::source::Sourced;

        let mut kill = Objective::Kill {
            npc: NpcId(1),
            count: Sourced::new(8, Source::Heuristic),
        };
        assert!(kill.set_count(Sourced::new(10, Source::Log)));
        assert_eq!(kill.count(), 10);
        let mut talk = Objective::Talk { npc: NpcId(1) };
        assert!(!talk.set_count(Sourced::new(3, Source::Log)));
        assert_eq!(talk.count(), 1);
    }
}

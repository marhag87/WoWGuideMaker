use serde::Deserialize;
use serde::Serialize;

use crate::character::Class;
use crate::character::Race;
use crate::ids::ItemId;
use crate::ids::NpcId;
use crate::ids::ObjectId;
use crate::ids::QuestId;
use crate::ids::SkillId;
use crate::ids::SpellId;
use crate::position::Position;
use crate::profession::Profession;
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
    /// Items handed to the player on accept (letters, ledgers). They take bag space.
    #[serde(default)]
    pub provided_items: Vec<ItemId>,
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
    Collect {
        item: ItemId,
        count: Sourced<u16>,
        /// Materials for raising this profession (cloth for First Aid), from the quest
        /// corrections. Already done when the player has them on hand.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        materials_for: Option<Profession>,
    },
    /// Use a game object directly (no item involved).
    Interact {
        object: ObjectId,
        count: Sourced<u16>,
    },
    /// Reach a location.
    Explore { position: Position, radius: f32 },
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
    /// Raise a profession to a skill level (Camping 101: Fishing needs Fishing 20). QuestieDB
    /// doesn't have these; they come from the hand-made quest corrections.
    Skill { profession: Profession, level: u16 },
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
            | Objective::Skill { .. }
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
            | Objective::Skill { .. }
            | Objective::Cast { .. } => false,
        }
    }
}

/// An objective count the game reported (from a character snapshot), which replaces the
/// count guessed from quest text (`data/forever/objective_counts.ron`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub struct ObservedCount {
    pub quest: QuestId,
    /// Index in the dataset's objectives.
    pub objective: usize,
    pub count: u16,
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
    /// Pick one: books that teach a profession when used (A Humble Task's Mining for Dummies).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub profession_books: Vec<ProfessionBook>,
}

/// A quest reward item that teaches a profession when used.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProfessionBook {
    pub item: ItemId,
    pub name: String,
    pub profession: Profession,
}

/// Hand-made data for a quest that QuestieDB doesn't have (`data/forever/quest_corrections.ron`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct QuestCorrection {
    pub quest: QuestId,
    /// Reward books to pick from that teach a profession.
    #[serde(default)]
    pub profession_books: Vec<ProfessionBook>,
    /// An extra objective: raise this profession to this level.
    #[serde(default)]
    pub raise_skill: Option<(Profession, u16)>,
    /// Materials the skill-up needs (item, count), collected before it.
    #[serde(default)]
    pub materials: Vec<(ItemId, u16)>,
    pub source: crate::source::Source,
    #[serde(default)]
    pub note: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub enum QuestTag {
    Elite,
    Escort,
    Dungeon,
    Raid,
    Pvp,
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
            skill: None,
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

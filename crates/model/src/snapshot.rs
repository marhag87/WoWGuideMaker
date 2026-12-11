//! A character as the game reports it, from the `WoWGuideMaker` addon: the starting point for
//! re-planning (see `docs/replanning.md`).

use std::collections::BTreeMap;
use std::collections::BTreeSet;

use serde::Deserialize;
use serde::Serialize;

use crate::character::Class;
use crate::character::Faction;
use crate::character::Race;
use crate::ids::FactionId;
use crate::ids::ItemId;
use crate::ids::NpcId;
use crate::ids::QuestId;
use crate::ids::TaxiNodeId;
use crate::position::Position;

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Snapshot {
    /// `Realm/Name`.
    pub character: String,
    /// Unix time the snapshot was taken.
    pub time: i64,
    pub build: String,
    /// `None` when the game's race or class token isn't known here.
    pub race: Option<Race>,
    pub class: Option<Class>,
    /// From `UnitFactionGroup`: tells the two Skyborne races apart.
    #[serde(default)]
    pub faction: Option<Faction>,
    pub level: u8,
    /// XP into the current level, and the XP the level needs.
    pub xp: u32,
    pub xp_max: u32,
    pub rested: u32,
    /// Copper.
    pub money: u32,
    pub position: Option<Position>,
    /// The hearthstone's area name, and where it was set when the addon saw it happen.
    pub bind: Option<String>,
    pub bind_position: Option<Position>,
    /// Seconds until the hearthstone is ready.
    pub hearth_cooldown: f32,
    pub completed: BTreeSet<QuestId>,
    pub log: Vec<SnapshotQuest>,
    /// Flight points known, as far as the addon has seen (flight maps opened).
    pub flights: BTreeSet<TaxiNodeId>,
    /// Flight points known by name, from the OpenMap addon's own record of this character
    /// (its flight masters' maps opened before this addon was there too): "Sun Rock Retreat,
    /// Stonetalon Mountains". Planning adds them by id (`sim::restore::resolved`).
    #[serde(default, skip_serializing_if = "BTreeSet::is_empty")]
    pub flight_names: BTreeSet<String>,
    /// Flight masters that taught this character their flight point, as far as the addon has
    /// seen ("New flight path discovered!"). The first talk to a flight master teaches it and
    /// opens no map, so `flights` misses it until that continent's map is opened (five Orc
    /// warlocks were sent back for Undercity's and The Sepulcher's). Planning adds their flight
    /// points by id (`sim::restore::resolved`).
    #[serde(default, skip_serializing_if = "BTreeSet::is_empty")]
    pub flight_masters: BTreeSet<NpcId>,
    /// Seconds of /played when the snapshot was taken, when the addon knew it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub played: Option<u32>,
    /// What the addon logged while playing, oldest first.
    #[serde(default)]
    pub events: Vec<GameEvent>,
    /// The addon that made the character string, from its `.toc`: `1+dd3f8d07` from a release
    /// (`wgm release` stamps in its content), `1` from a copy of the repository. `None` from an
    /// addon before it said, and from its SavedVariables.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub addon: Option<String>,
    /// The guide RestedXP had the character on when the string was copied, for a tester's
    /// report.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub following: Option<Following>,
    /// The quests the guide this character imported last was planned without (its skip line,
    /// from the web app), handed back with the character string, so a page that lost its
    /// skipped quests (Reset, another browser) gets them back. Empty from an addon or a guide
    /// from before, and from SavedVariables.
    #[serde(default, skip_serializing_if = "BTreeSet::is_empty")]
    pub skipped: BTreeSet<QuestId>,
    /// What the bags hold (the keyring too), by item: how many. So a re-plan knows what the
    /// character has already, such as Gahz'rilla's Mallet of Zul'Farrak (the player: "Can we
    /// tell if it is already available for a player when planning?"). Empty from an addon
    /// before it said.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub bags: BTreeMap<ItemId, u32>,
    /// What the bank held when the character last had it open (the game shows the bank only
    /// then): as this addon saw it, else as the Syndicator addon kept it. Empty until it has
    /// been opened with either running.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub bank: BTreeMap<ItemId, u32>,
    /// Standing with the factions whose standing opens a way (Timbermaw Hold), in the game's
    /// reputation points (Hostile from -6000, Unfriendly from -3000, Neutral from 0), as the game
    /// reports it: kills beyond quests count too. Empty from an addon before it said (before
    /// 2026-12-07), and planning works the standing out from the quests then.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub reputation: BTreeMap<FactionId, i32>,
}

impl Snapshot {
    /// Whether the character has the item, in the bags or the bank.
    pub fn has_item(&self, item: ItemId) -> bool {
        self.bags.contains_key(&item) || self.bank.contains_key(&item)
    }
}

/// A guide in RestedXP and the step it is at (RestedXP's own saved `currentGuideName`,
/// `currentGuideGroup` and `currentStep`).
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Following {
    pub guide: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub group: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub step: Option<u32>,
}

/// Something that happened while playing, with its time: for comparing with the plan and
/// calibrating predictions.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct GameEvent {
    /// Unix time.
    pub time: i64,
    pub kind: EventKind,
    /// Character level at the time.
    pub level: u8,
    /// XP into the level at the time (before a turn-in's reward or a level-up is counted).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub xp: Option<u32>,
    /// A turn-in's XP reward.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub gained: Option<u32>,
    /// Seconds of /played at the time, when the addon knew it (addons from 2026-11-27 on).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub played: Option<u32>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum EventKind {
    Accept(QuestId),
    TurnIn(QuestId),
    LevelUp(u8),
    Bind,
}

/// A quest in the log.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SnapshotQuest {
    pub id: QuestId,
    pub title: String,
    /// Every objective is done.
    pub complete: bool,
    /// In the game's order, which may differ from the dataset's.
    pub objectives: Vec<SnapshotObjective>,
    /// Seconds left for a timed quest, when the game reported a timer.
    #[serde(default)]
    pub time_left: Option<f32>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct SnapshotObjective {
    /// As the game shows it: "Plainstrider Meat: 3/7".
    pub text: String,
    /// The game's type: "monster", "item", "object", "event", "log", ...
    pub kind: String,
    pub fulfilled: Option<u32>,
    pub required: Option<u32>,
    pub finished: bool,
}

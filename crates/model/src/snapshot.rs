//! A character as the game reports it, from the `WoWGuideMaker` addon: the starting point for
//! re-planning (see `docs/replanning.md`).

use std::collections::BTreeMap;
use std::collections::BTreeSet;

use serde::Deserialize;
use serde::Serialize;

use crate::character::Class;
use crate::character::Race;
use crate::ids::QuestId;
use crate::ids::TaxiNodeId;
use crate::position::Position;
use crate::profession::Profession;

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
    /// Professions known, with their skill.
    pub professions: BTreeMap<Profession, u16>,
    /// Flight points known, as far as the addon has seen (flight maps opened).
    pub flights: BTreeSet<TaxiNodeId>,
    /// What the addon logged while playing, oldest first.
    #[serde(default)]
    pub events: Vec<GameEvent>,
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

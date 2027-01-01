//! Plays out a route step by step.
//!
//! Values are expectations, not random rolls: a 25% drop needs 4 kills per item. The same
//! inputs always give the same result.

use std::borrow::Cow;
use std::cell::RefCell;
use std::cmp::Reverse;
use std::collections::BTreeMap;
use std::collections::BTreeSet;
use std::rc::Rc;

use model::DungeonId;
use model::Endpoint;
use model::Faction;
use model::FactionId;
use model::ItemId;
use model::ItemSource;
use model::MapId;
use model::Npc;
use model::NpcId;
use model::ObjectId;
use model::Objective;
use model::Pass;
use model::Position;
use model::Quest;
use model::QuestId;
use model::Race;
use model::Service;
use model::TaxiNodeId;
use serde::Deserialize;
use serde::Serialize;
use travel::FlightAccess;
use travel::Leg;
use travel::Network;
use travel::Route;
use travel::Traveller;

use crate::group::Member;
use crate::group::Members;
use crate::time_model::TimeModel;
use crate::world::CLUSTER_RADIUS;
use crate::world::DropCamps;
use crate::world::Hotspot;
use crate::world::World;
use crate::world::sure_drop;
use crate::xp;

pub const QUEST_LOG_SIZE: usize = 40;
/// A dungeon is run by a group of five: the characters planned for and others found for it.
pub const DUNGEON_GROUP: u8 = 5;
/// Progress this close to the target counts as done (expected values are fractional).
const DONE_EPSILON: f32 = 1e-3;
/// Yards between mobs assumed for the grinding baseline.
const GRIND_SPACING: f32 = 30.0;
/// Grinding ([`Step::Grind`]) is done at camps of at least this many spawns,
const GRIND_CAMP: u16 = 3;
/// and [`Simulator::grind_candidates`] estimates over the travel network this many mobs, the
/// quickest as the crow flies.
const GRIND_SHORTLIST: usize = 12;
/// A grind's kills come in rounds, each worked out from the XP still to go (it falls as levels
/// rise); at most this many.
const GRIND_ROUNDS: usize = 50;
/// Yards round each spot a roaming named mob is looked for in, for guide maps.
const ROAM_RADIUS: f32 = 40.0;
/// How many of an objective's camps [`Simulator::spare_work`] tries to find a way to.
const SPARE_TRIES: usize = 3;
/// A character off alone is back with the others ([`State::away`] ends) once a step of its own
/// ends this close to where they wait.
pub const REJOIN_YARDS: f32 = 5.0;

/// A drop is farmed from kinds of mob at most this many levels above the group's lowest
/// character (their top level: yellow at most), while another kind as low drops it too.
/// Orange and red mobs are slow and dangerous: the player, at 30, sent among level 34-35
/// Sparkleshell Snappers for Hardened Tortoise Shells that the 30-31 Sparkleshell Tortoises
/// drop as often: "I'm being told to kill mobs in a camp that has 34-35 when I'm 30".
pub const FARM_LEVELS_ABOVE: u8 = 2;
/// The most a mob fought for a quest may be above the group's lowest character (its top
/// level), whatever the settings: the planner works no quest past it (`planner::MAX_ABOVE`),
/// and a quest's mobs met on the way ([`Simulator::kill_along`]) aren't fought past it either.
/// The player: "+4 is a lot even for non-elite mobs. We should prefer -2, neutral 0, hard cap
/// +2".
pub const MAX_LEVELS_ABOVE: u8 = 2;
/// Mobs this many levels or less below the group's lowest character are fought on the way
/// ([`TimeModel::aggro_yards`]); further below, they are let be (the same as the planner
/// takes for hostile ground).
pub const FIGHT_LEVELS_BELOW: u8 = 2;
/// Mobs this many levels or more above the group's lowest character aren't fought on the way:
/// they hit too hard to fight through, and a way past many of them is too dangerous to plan
/// (`planner::journey`, the same levels). A level 2 Orc Warrior running alone from Durotar to
/// Mulgore once won its way through the Barrens' level 10s and arrived at level 3.
pub const DANGER_LEVELS: u8 = 5;
/// The flight points of a character that doesn't use flights.
static NO_FLIGHTS: BTreeSet<TaxiNodeId> = BTreeSet::new();

/// Who is leveling, and where.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Settings {
    /// The characters, the main first. Solo is a group of one.
    pub members: Members,
    /// Where the group starts.
    pub start: Position,
    /// How the group runs dungeons.
    #[serde(default, skip_serializing_if = "DungeonRuns::is_default")]
    pub dungeon_runs: DungeonRuns,
    /// What the group buys at the Auction House for its quests.
    #[serde(default, skip_serializing_if = "AuctionHouse::is_default")]
    pub auction_house: AuctionHouse,
}

/// What the group buys at the Auction House for its quests ([`Step::Auction`]). Prices and
/// what is up for sale aren't modelled.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum AuctionHouse {
    /// Nothing: quests asking for what can only be bought there aren't planned.
    Never,
    /// What can't be farmed or bought from a vendor: rare drops (Jade) and what professions
    /// make (a Frost Oil).
    #[default]
    Rare,
    /// Anything players sell there, when that is quicker than farming it.
    Quicker,
}

impl AuctionHouse {
    pub fn is_default(&self) -> bool {
        *self == Self::default()
    }
}

impl Settings {
    /// One character, leveling alone.
    pub fn solo(member: Member, start: Position) -> Self {
        Self {
            members: Members::solo(member),
            start,
            dungeon_runs: DungeonRuns::default(),
            auction_house: AuctionHouse::default(),
        }
    }

    /// The main character: the one played from.
    pub fn main(&self) -> &Member {
        self.members.main()
    }
}

/// How the group runs dungeons ([`Step::Dungeon`]): the same for every dungeon.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct DungeonRuns {
    /// Minutes at a dungeon, from reaching its entrance to coming out: getting a group
    /// together and the run. An hour unless a plan file sets it; the web page doesn't ask (the
    /// player: "If the exp you get differs from the plan we can just replan").
    pub minutes: f32,
}

impl DungeonRuns {
    /// An hour at the dungeon, run with a group of five.
    pub const DEFAULT_MINUTES: f32 = 60.0;

    pub fn is_default(&self) -> bool {
        *self == Self::default()
    }
}

impl Default for DungeonRuns {
    fn default() -> Self {
        Self {
            minutes: Self::DEFAULT_MINUTES,
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct ActiveQuest {
    pub id: QuestId,
    /// Progress per objective, in the quest's objective order.
    pub progress: Vec<f32>,
    /// When it was accepted, for timed quests.
    pub accepted_at: f32,
    /// The game said it is done: for a quest whose work the data doesn't list
    /// ([`model::QuestTag::UnknownWork`]), the only way it counts as done.
    pub finished: bool,
    /// In the character's log when the snapshot was taken ([`Simulator::restore`]), rather than
    /// taken on by a plan. The planner sees its own quests through; these have to be worth the
    /// trip like a new quest.
    pub found: bool,
}

/// Where a group is: shared by everyone, as it stays together, plus each character's own state.
#[derive(Debug, Clone, PartialEq)]
pub struct State {
    /// Seconds since the start.
    pub time: f32,
    pub position: Position,
    /// Spawns killed on the way, not yet respawned.
    pub cleared: Vec<Cleared>,
    /// One per character, in the settings' order: the main first.
    pub members: Vec<MemberState>,
    /// A character gone off alone (`Step::Alone`), until everyone hearths.
    pub away: Option<Away>,
    /// Quests in the log the route leaves alone: nothing is killed on the way for them. A
    /// guide for a dungeon alone leaves the log's other quests (a tester's Wailing Caverns
    /// guide killed plainstriders on the way for Plainstrider Menace, which it never hands
    /// in). Their objectives still count when their mobs die anyway.
    pub aside: BTreeSet<QuestId>,
}

/// A character apart from the group: a druid in Moonglade, say, before everyone hearths.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Away {
    pub member: usize,
    /// Where it is.
    pub position: Position,
}

impl State {
    /// The main character's state.
    pub fn main(&self) -> &MemberState {
        &self.members[0]
    }

    pub fn main_mut(&mut self) -> &mut MemberState {
        &mut self.members[0]
    }
}

/// One character's own state.
#[derive(Debug, Clone, PartialEq)]
pub struct MemberState {
    pub level: u8,
    /// XP into the current level.
    pub xp: u32,
    pub rested: u32,
    pub bind: Option<Position>,
    pub hearth_ready_at: f32,
    pub log: Vec<ActiveQuest>,
    pub completed: BTreeSet<QuestId>,
    /// Level at which class spells were last trained.
    pub trained_level: u8,
    /// Flight points known: flights only connect these. Learned from flight masters
    /// (`Step::FlightPath`), unless the settings know them all (`FlightAccess::All`).
    pub flights: BTreeSet<TaxiNodeId>,
    /// Dungeons run (`Step::Dungeon`) on this route: a dungeon planned is run once, quests
    /// for it or not. A snapshot doesn't say; the planner reads it off the quests then.
    pub ran: BTreeSet<DungeonId>,
    /// Items in the bags the plan counts on, not used yet. Quest starters a named mob drops at
    /// every kill ([`World::sure_starters`]): killed for another quest (Broodmother Valraxx,
    /// for The Broodmother), it leaves its starter (the Bloody Parchment) for its own quest,
    /// taken with no kill of its own. Items a quest's work needs first
    /// ([`model::Quest::needs`]), until the work uses them up. What a boss is summoned with
    /// ([`Step::Fetch`]), kept. A snapshot starts it with those its bags hold
    /// ([`crate::World::bag_items`]).
    pub held: BTreeSet<ItemId>,
    /// Standing with the factions whose standing opens a way ([`model::Reputation`]), in the
    /// game's points (Hostile 2500/3000 is -3500): from quests handed in and kills, expected
    /// kills counted in part.
    pub reputation: BTreeMap<FactionId, f32>,
    /// What spoils of the items looted for quests in the log ([`Spoiling`]), by quest.
    pub spoiling: BTreeMap<QuestId, Spoiling>,
}

/// A quest's item that spoils ([`model::Item::spoils`]), looted and not handed in yet: the
/// Undamaged Venom Sac, gone 30 minutes after it is looted. Of several, the first to go.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Spoiling {
    /// When it was looted.
    pub since: f32,
    /// Seconds it lasts.
    pub lasts: f32,
    /// When the step it was looted in ended: a hand-in that starts then goes straight there.
    pub noted: f32,
}

impl Spoiling {
    /// When it is gone.
    pub fn ends(&self) -> f32 {
        self.since + self.lasts
    }

    /// The latest hand-in with something else done first: half its time, as a fight or a trip
    /// may take longer than planned. Going straight there may take all of it.
    pub fn latest(&self) -> f32 {
        self.since + self.lasts / 2.0
    }
}

impl MemberState {
    /// The quest in the log, if it is there.
    pub fn active(&self, id: QuestId) -> Option<&ActiveQuest> {
        self.log.iter().find(|active| active.id == id)
    }

    pub fn has(&self, id: QuestId) -> bool {
        self.active(id).is_some()
    }

    /// Standing with a faction, in the game's points; 0 (Neutral) for one not followed.
    pub fn standing(&self, faction: FactionId) -> f32 {
        self.reputation.get(&faction).copied().unwrap_or(0.0)
    }
}

/// The faction whose standing keeps a character from taking a quest, if any: below the least it
/// asks for, or below what it asks to reach before handing it in (never earned for the quest),
/// or above the most.
fn standing_short(
    requirements: &model::Requirements,
    character: &MemberState,
) -> Option<FactionId> {
    let below = [requirements.min_standing, requirements.reach_standing]
        .into_iter()
        .flatten()
        .find(|need| character.standing(need.faction) < need.value as f32);
    let above = requirements
        .max_standing
        .filter(|need| character.standing(need.faction) > need.value as f32);
    below.or(above).map(|need| need.faction)
}

/// A spawn killed on the way: `spawn` indexes the NPC's spawn list; `at` is the kill time.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Cleared {
    pub npc: NpcId,
    pub spawn: usize,
    pub at: f32,
}

/// One route step.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub enum Step {
    /// Go to the quest giver and accept.
    Accept(QuestId),
    /// Do all remaining objectives.
    Complete(QuestId),
    /// Go to the turn-in NPC and turn in.
    TurnIn(QuestId),
    /// Go to this innkeeper and make it home.
    SetHearth(NpcId),
    Hearth,
    GoTo(Position),
    /// Drop a quest from the log. It can be accepted again later.
    Abandon(QuestId),
    /// Go to this class trainer and train the spells the current level unlocks.
    Train(NpcId),
    /// Go to this flight master and get its flight path, so flights can use it from now on.
    FlightPath(NpcId),
    /// Go to this auctioneer and buy, at the Auction House, what quests in the log still need
    /// ([`Simulator::to_buy`]): a Jade for Items of Power. Nothing to do when nothing is left
    /// to buy. The player: "This is a good time to add the AH step".
    Auction(NpcId),
    /// The character at this index does the step by itself, from wherever it is, while the
    /// others wait; it stays away until everyone hearths, or until a step of its own brings it
    /// back where they wait (a `GoTo` there). A druid's Moonglade errands, by its teleport,
    /// right before the group hearths; a mage's class quest in Orgrimmar, by teleport, then a
    /// flight back. Alone, the step as it is.
    Alone(usize, Box<Step>),
    /// Go to the dungeon's entrance, find a group of five and run it once, all the way: its
    /// kills' XP, every objective in the log found inside done, and the quests its drops
    /// start taken. A boss summoned with an item ([`model::Summon`]) only when someone has it.
    Dungeon(DungeonId),
    /// Get the item one of a dungeon's bosses is summoned with ([`model::Summon`]), before
    /// the run, in two steps (the player, of one: "This should be two steps"): what it is made
    /// from, by killing for it, and then it, made where it is made. The Sacred Mallet, from
    /// Qiaga the Keeper, and the Mallet of Zul'Farrak for Gahz'rilla, made of it at the Altar
    /// of Zul. The main character keeps it: one is enough for the group, and the summoning
    /// doesn't use it up. Whoever has what it is made from already (in the snapshot's bags)
    /// makes it, with no kill, and keeps it. With nobody having that, making it kills for it
    /// first.
    Fetch(ItemId),
    /// Kill this mob at its camps until everyone is at this level: where no quest is left
    /// worth doing. Nothing to do when everyone is there already.
    Grind(NpcId, u8),
    /// Kill this mob at its camps until everyone stands high enough with the faction to go
    /// through its walls ([`crate::World::gate`]): the Deadwood furbolgs, until Unfriendly
    /// with Timbermaw Hold, for its tunnels to Winterspring and Moonglade (the player: "I
    /// usually run the quest in south felwood, then one in north, then grind if I'm still
    /// missing rep"). Nothing to do when everyone is there already.
    Earn(NpcId, FactionId),
}

impl Step {
    /// The step itself, when one character does it alone.
    pub fn inner(&self) -> &Step {
        match self {
            Step::Alone(_, step) => step.inner(),
            step => step,
        }
    }
}

#[derive(Debug, Clone, PartialEq, thiserror::Error)]
pub enum StepError {
    #[error("{0} is not in the dataset")]
    UnknownQuest(QuestId),
    #[error("{0} is not in the dataset, or has no run to plan")]
    UnknownDungeon(DungeonId),
    #[error("{0} is already turned in")]
    AlreadyDone(QuestId),
    #[error("{0} asks for work the data doesn't list")]
    UnknownWork(QuestId),
    #[error("{0} is already in the quest log")]
    AlreadyActive(QuestId),
    #[error("{0} is not in the quest log")]
    NotActive(QuestId),
    #[error("the quest log is full")]
    LogFull,
    #[error("{quest} needs level {needed}")]
    LevelTooLow { quest: QuestId, needed: u8 },
    #[error("{0} is not available to this race or class")]
    NotAllowed(QuestId),
    #[error("{quest} needs {missing} first")]
    MissingPrerequisite { quest: QuestId, missing: QuestId },
    #[error("{quest} is excluded by {by}")]
    Excluded { quest: QuestId, by: QuestId },
    /// A step of another quest ([`model::Quest::parent`]) is offered only while that quest is
    /// in the log.
    #[error("{quest} is offered only while {parent} is in the quest log")]
    ParentNotActive { quest: QuestId, parent: QuestId },
    /// A quest's work waits for its steps: Mokk the Savage comes only once Witch Doctor
    /// Unbagwa has the fangs.
    #[error("{quest} waits until {step} is handed in")]
    StepPending { quest: QuestId, step: QuestId },
    #[error("{0} still has objectives to do")]
    ObjectivesIncomplete(QuestId),
    #[error("{0} can't be reached from here")]
    Unreachable(String),
    #[error("{0} is not an innkeeper")]
    NotInnkeeper(NpcId),
    #[error("{0} doesn't train this class")]
    NotTrainer(NpcId),
    #[error("{0} ran out of time")]
    TimeExpired(QuestId),
    #[error("{0} is not a flight master this character can use")]
    NotFlightMaster(NpcId),
    #[error("{0} is not an auctioneer this character can use")]
    NotAuctioneer(NpcId),
    #[error("{0}'s flight path is already known")]
    FlightPathKnown(NpcId),
    /// Professions aren't planned: they give little XP and are done on the side (the player:
    /// "they add barely any exp and can be completed as a side-thing that doesn't need a
    /// plan"), so a quest needing one never is.
    #[error("{quest} needs the {skill} profession")]
    MissingProfession {
        quest: QuestId,
        skill: model::SkillId,
    },
    /// A standing the quest asks for, to take it or to hand it in, that the character doesn't
    /// have ([`model::Requirements::min_standing`] and the others). Reputation isn't earned for
    /// a quest, so one is taken only once the standing is there: Magram Alliance never is
    /// (Friendly with the Magram, from a long grind). Factions not followed count as Neutral.
    #[error("{quest} needs another standing with faction {faction}")]
    Standing { quest: QuestId, faction: FactionId },
    #[error("no hearthstone location is set")]
    NoBindPoint,
    #[error("the hearthstone is ready in {0:.0} s")]
    HearthOnCooldown(f32),
    #[error("the group's hearthstones are set to different places")]
    BindsDiffer,
    #[error(
        "character {0} is away: only its own steps, or the hearth that brings everyone together"
    )]
    Apart(usize),
    #[error("{0} gives no XP")]
    NoXp(NpcId),
    #[error("{0} gives no reputation that opens a way")]
    NoReputation(NpcId),
    #[error("{0} summons no boss")]
    SummonsNothing(ItemId),
    #[error("someone has {0} already")]
    Held(ItemId),
}

/// What one step did.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct StepReport {
    pub step: Step,
    pub seconds: f32,
    pub kills: u32,
    pub xp_gained: u32,
    /// Time, level, XP and position after the step.
    pub time: f32,
    pub level: u8,
    pub xp: u32,
    pub position: Position,
    /// Mobs killed on the way for quests in the log, by NPC.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub en_route: Vec<EnRouteKills>,
    /// Time and the main character's XP of those kills, included in `seconds` and
    /// `xp_gained`. The kills are for
    /// other quests, so the planner leaves them out when judging this step.
    #[serde(default)]
    pub en_route_seconds: f32,
    #[serde(default)]
    pub en_route_xp: u32,
    /// Mobs that attack on sight fought on the way, by NPC, in id order: those within
    /// [`TimeModel::aggro_yards`] of a run. Their kills count for quests in the log too.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub fought: Vec<(NpcId, u32)>,
    /// The time those fights took, part of `seconds` (not of `en_route_seconds`: the trip
    /// costs it).
    #[serde(default)]
    pub fought_seconds: f32,
    /// The main character's XP from those fights, part of `xp_gained`.
    #[serde(default)]
    pub fought_xp: u32,
    /// Seconds spent travelling (running, flying, boats), part of `seconds`.
    #[serde(default)]
    pub travel_seconds: f32,
    /// The trip to where the step's work began, part of `travel_seconds`: to its giver or
    /// ender, or to the first place of a quest's work (none when it began where the group
    /// stood). What an order of steps changes is these trips, not the work.
    #[serde(default)]
    pub approach_seconds: f32,
    /// Where the step's work began: the end of that trip, or where the group stood when it
    /// began without one. `None` for a step that made no trip and began nowhere (a hearth,
    /// an abandon). Another step's trip goes to here, not to where this one ends: a quest's
    /// work can end camps away from where it began. For the planner's estimates; not saved.
    #[serde(skip)]
    pub began: Option<Position>,
    /// When kills roamed between camps: the camps, in the order visited.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub waypoints: Vec<Position>,
    /// The way run, for maps: every point the runs turned at or ended at, in order, each with
    /// how many of `rides` came before it.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub trail: Vec<(u32, Position)>,
    /// Elevators ridden on the way, in order: where boarded and where left, both points of
    /// `trail` (Undercity's, Thunder Bluff's). For guides to say "take the elevator".
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub elevators: Vec<(Position, Position)>,
    /// Locked doors gone through on the way with a key, in order: either side of the door,
    /// both points of `trail`, and the key (the Searing Gorge gate's). For guides to say to
    /// open it.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub doors: Vec<(Position, Position, ItemId)>,
    /// Runs on the way in a straight line where the map has a navigation graph
    /// (`travel::Route::straight`): from and to, both points of `trail`. A bug to fix
    /// wherever it shows ("There should never be straight paths").
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub straight: Vec<(Position, Position)>,
    /// Flights and boat or zeppelin rides taken during the step, in order.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub rides: Vec<Ride>,
    /// Where the step's work was done: the camps and spots its kills, uses and explores
    /// covered, for guide maps.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub areas: Vec<WorkArea>,
    /// A quest's work ([`Step::Complete`]), objective by objective: those worked, in the order
    /// worked, then those with nothing left when the step got to them. For guides to send the
    /// player to each place there is work, not only where the step ends.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub work: Vec<ObjectiveWork>,
    /// For a hearth: how long getting there without it (running, flying) would take, for
    /// guides to say what to do when it's on cooldown.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub run_instead_seconds: Option<f32>,
    /// A dungeon run: the objectives it did (quest, index in its objectives), in log order.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub done_inside: Vec<(QuestId, usize)>,
    /// Mobs the step's own work killed (not those on the way), each with the objectives it
    /// was doing then (none for a quest's starting item), in the order first hunted (at a camp of several kinds, the most
    /// numerous first): for a guide's list of mobs to kill, which for an item is the mobs the
    /// simulator chose to loot it from.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub hunted: Vec<(NpcId, Vec<(QuestId, usize)>)>,
    /// A dungeon run: the quests started inside (by its drops, or NPCs and objects found
    /// only there), taken on it.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub started: Vec<QuestId>,
    /// An accept: its starting item, when everyone taking it had it in the bags already
    /// ([`MemberState::held`]), looted at an earlier kill or in the snapshot's bags. A fetch
    /// ([`Step::Fetch`]): what the item is made from, when someone had it already. For guides
    /// to say to use it rather than get it.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub from_bags: Vec<ItemId>,
    /// Bought at the Auction House during the step, in the order bought: each item, and how
    /// many for the whole group.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub bought: Vec<(ItemId, u16)>,
    /// What the step did for each character, in the settings' order. `xp_gained`, `level` and
    /// `xp` above are the main character's.
    #[serde(default)]
    pub members: Vec<MemberReport>,
    /// A step alone (`Step::Alone`) that brought the one away back where the others wait: the
    /// group is together again.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub rejoined: bool,
}

/// What a step did for one character.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct MemberReport {
    /// Whether the step was this character's: it accepted or handed in the quest, had it to
    /// work on, trained, learned or got the flight path. Going somewhere and the hearthstone
    /// are everyone's.
    pub took_part: bool,
    pub xp_gained: u32,
    /// The part of `xp_gained` from kills on the way, for other quests.
    #[serde(default)]
    pub en_route_xp: u32,
    /// Level and XP after the step.
    pub level: u8,
    pub xp: u32,
    /// The objectives of the character's quests that were done by the end of the step and
    /// not before it, in quest and objective order: the step's own quest's, and those of
    /// others its kills and loot counted for too (Unfriendly Competition's Eastsea pirates,
    /// all killed while looting Smuggler's Paradise's goods from them). For guides to list
    /// them where they are done.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub finished: Vec<(QuestId, usize)>,
}

/// A round area worked during a step: a camp, or a spot to explore.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct WorkArea {
    pub center: Position,
    /// Yards.
    pub radius: f32,
}

impl WorkArea {
    /// Whether two areas worked are on the same ground: either's middle within the other (a
    /// camp's radius reaches its farthest spawn). Food for the Taking's Feed Satchels lie
    /// among A Message in Blood's farmhands, each within 17 yards of one.
    pub fn shares_ground(&self, other: &WorkArea) -> bool {
        self.center
            .distance(&other.center)
            .is_some_and(|yards| yards <= self.radius.max(other.radius))
    }
}

/// Where a step did one objective of its quest, or got what the quest's work needs first, or
/// where the objective can be finished.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ObjectiveWork {
    /// Its index in the quest's objectives; `None` for the items the work needs first
    /// ([`model::Quest::needs`]: The Sacred Flame's Etched Phial, from dryads far from the
    /// moonwell that fills it).
    pub objective: Option<usize>,
    /// Where the group stood for it, in the order visited: its camps, or the one spot.
    pub spots: Vec<Position>,
    /// The ground those cover.
    pub areas: Vec<WorkArea>,
    /// Nothing was left of it when the step got to it: kills on the way, or for the quest's
    /// other objectives, are expected to have done it all. They may come short, so `spots` is
    /// where to finish it: the nearest camp to where the step's work ended, or none when its
    /// mobs or objects are on ground the step worked (`areas` has it). The player, of It Takes
    /// Guts' 15 Beast Entrails, 5 of them looted on the way: "gets stuck in the mushroom cave
    /// if you have not gathered 15 entrails on the way. There are only mushrooms in that cave,
    /// no beasts".
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub spare: bool,
    /// For a spare one, the mobs to kill there, the most numerous first.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub mobs: Vec<NpcId>,
}

/// A flight, or a boat or zeppelin ride, on the way somewhere.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub enum Ride {
    /// From one flight master to another. Connecting flights are one ride: the game flies
    /// them in one go.
    Fly { from: TaxiNodeId, to: TaxiNodeId },
    /// A boat or zeppelin, boarded at `from`.
    Transport {
        route: String,
        from: Position,
        to: Position,
    },
    /// A teleport or portal (`spell`) to `to`.
    Teleport { spell: String, to: Position },
}

/// Mobs of one kind killed on the way during a step, because quests in the log need them.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct EnRouteKills {
    pub npc: NpcId,
    pub kills: u32,
    /// The objectives the kills counted for: quest and objective index.
    pub objectives: Vec<(QuestId, usize)>,
    /// Where each was killed (its spawn), with how many of the step's `rides` came before,
    /// as `StepReport::trail` has them: for a guide's step at the spot when nothing later
    /// comes back for them.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub spots: Vec<(u32, Position)>,
}

/// A travel network walking and one riding (index `usize::from(mounted)`), each built when
/// first needed.
type Networks = [Option<Rc<Network>>; 2];

/// Travel networks by the flight points they may use, then by the travel spells (indices in
/// `Dataset::travel_spells`) and the walls the group goes through ([`World::door_passes`]).
type NetworkCache = BTreeMap<BTreeSet<TaxiNodeId>, BTreeMap<(Vec<usize>, Vec<Pass>), Networks>>;

pub struct Simulator<'w> {
    world: &'w World<'w>,
    settings: Settings,
    model: TimeModel,
    /// Travel networks by the flight points they may use, walking and riding, built when
    /// first needed: a route learns flight points as it goes.
    networks: RefCell<NetworkCache>,
    /// A simulator for each character alone, for its steps away from the group, made when
    /// first needed.
    solos: RefCell<BTreeMap<usize, Rc<Simulator<'w>>>>,
}

/// Running totals within a step.
#[derive(Debug, Default)]
struct Tally {
    /// Expected kills, fractional.
    kills: f32,
    /// XP gained by each character.
    xp: Vec<u32>,
    /// Who the step was for, when not everyone: see [`MemberReport::took_part`].
    took_part: Option<Vec<bool>>,
    /// Kills on the way per NPC, with the objectives they counted for and where each was.
    en_route: BTreeMap<NpcId, EnRouteTally>,
    en_route_seconds: f32,
    /// XP each character gained from kills on the way.
    en_route_xp: Vec<u32>,
    /// Mobs that attack on sight fought on the way ([`StepReport::fought`]).
    fought: BTreeMap<NpcId, u32>,
    fought_seconds: f32,
    fought_xp: u32,
    /// The objective being worked. Mobs that count for it are left for its camp, so they
    /// aren't counted twice.
    busy: Option<(QuestId, usize)>,
    travel_seconds: f32,
    /// The first trip's seconds ([`StepReport::approach_seconds`]): set by the first `go`.
    approach: Option<f32>,
    /// Where the work began ([`StepReport::began`]): set with `approach`.
    began: Option<Position>,
    /// Camps visited in order when kills roamed between several.
    waypoints: Vec<Position>,
    trail: Vec<(u32, Position)>,
    elevators: Vec<(Position, Position)>,
    doors: Vec<(Position, Position, ItemId)>,
    straight: Vec<(Position, Position)>,
    rides: Vec<Ride>,
    areas: Vec<WorkArea>,
    /// Where the objective being worked was: spots and ground, taken into `work` once done.
    spots: Vec<Position>,
    ground: Vec<WorkArea>,
    work: Vec<ObjectiveWork>,
    run_instead_seconds: Option<f32>,
    done_inside: Vec<(QuestId, usize)>,
    started: Vec<QuestId>,
    from_bags: Vec<ItemId>,
    bought: Vec<(ItemId, u16)>,
    hunted: Vec<(NpcId, BTreeSet<(QuestId, usize)>)>,
}

impl Tally {
    /// Nothing counted yet, for a group of `members` characters.
    fn for_group(members: usize) -> Tally {
        Tally {
            xp: vec![0; members],
            en_route_xp: vec![0; members],
            ..Tally::default()
        }
    }

    /// Ground worked: a camp, or a spot to reach.
    fn cover(&mut self, area: WorkArea) {
        if !self.areas.contains(&area) {
            self.areas.push(area);
        }
        if !self.ground.contains(&area) {
            self.ground.push(area);
        }
    }

    /// The work on `objective` is done ([`ObjectiveWork::objective`]): what it covered since
    /// the last one, or just where the group stands, `at`.
    fn did(&mut self, objective: Option<usize>, at: Position) {
        let mut spots = std::mem::take(&mut self.spots);
        if spots.is_empty() {
            spots.push(at);
        }
        self.work.push(ObjectiveWork {
            objective,
            spots,
            areas: std::mem::take(&mut self.ground),
            spare: false,
            mobs: Vec::new(),
        });
    }

    /// Items bought at the Auction House ([`StepReport::bought`]).
    fn buy(&mut self, item: ItemId, amount: f32) {
        let amount = amount.ceil() as u16;
        match self.bought.iter_mut().find(|(bought, _)| *bought == item) {
            Some((_, count)) => *count += amount,
            None => self.bought.push((item, amount)),
        }
    }

    /// A mob hunted for the objective being worked on, or for a quest's starting item
    /// ([`StepReport::hunted`]).
    fn hunt(&mut self, npc: NpcId) {
        let at = match self.hunted.iter().position(|(hunted, _)| *hunted == npc) {
            Some(at) => at,
            None => {
                self.hunted.push((npc, BTreeSet::new()));
                self.hunted.len() - 1
            }
        };
        if let Some(busy) = self.busy {
            self.hunted[at].1.insert(busy);
        }
    }
}

/// One NPC's kills on the way in a step: [`EnRouteKills`] as it is counted.
#[derive(Debug, Default)]
struct EnRouteTally {
    kills: u32,
    objectives: BTreeSet<(QuestId, usize)>,
    spots: Vec<(u32, Position)>,
}

/// How many characters still need each item and each object to use: see
/// [`Simulator::needers`].
#[derive(Debug, Default)]
struct Needers {
    items: BTreeMap<ItemId, usize>,
    objects: BTreeMap<ObjectId, usize>,
}

/// Whether an objective's item drops for everyone in the group who needs it: an item a quest
/// needs only one of (a rare's head, a key, a note). Other quest items go to one character
/// each (the player, on Forever: "Regular drop quests are one only. Most rare (needing one)
/// drop for both").
fn shared_item(objective: &Objective) -> bool {
    matches!(objective, Objective::Collect { .. }) && objective.count() == 1
}

/// Split an expected amount into whole units plus a fraction: 2.4 → [1, 1, 0.4].
/// Camps to work for a number of kills or uses, from [`Simulator::camp_plan`].
#[derive(Debug, Clone)]
struct CampPlan {
    /// Camps in the order visited, with the kills or uses done at each.
    visits: Vec<(Hotspot, f32)>,
    /// The camp waited at for respawns, the kills or uses done there, and the wait per one.
    wait: Option<(Hotspot, f32, f32)>,
    /// Seconds of travel: to the first camp, between camps, and back to the one waited at.
    travel: f32,
}

/// Where to look for a named mob roaming between a few spawn points ([`World::roaming`]), from
/// [`Simulator::search`].
#[derive(Debug, Clone)]
struct Search {
    /// Its spots in the order looked at: the nearest, then the nearest not seen yet.
    spots: Vec<Position>,
    /// Seconds to the first.
    to_first: f32,
    /// Expected seconds walking on from the first until it is found, at any spot as likely.
    onward: f32,
}

fn weights(amount: f32) -> impl Iterator<Item = f32> {
    let whole = amount.max(0.0).floor();
    let fraction = amount - whole;
    std::iter::repeat_n(1.0, whole as usize).chain((fraction > 1e-3).then_some(fraction))
}

impl<'w> Simulator<'w> {
    pub fn new(world: &'w World<'w>, settings: Settings, model: TimeModel) -> Self {
        Self {
            world,
            settings,
            model,
            networks: RefCell::new(BTreeMap::new()),
            solos: RefCell::new(BTreeMap::new()),
        }
    }

    /// The characters with their states, the main first.
    fn members<'s>(
        &'s self,
        state: &'s State,
    ) -> impl Iterator<Item = (&'s Member, &'s MemberState)> + Clone {
        self.settings.members.iter().zip(&state.members)
    }

    /// How many characters there are.
    fn size(&self) -> u8 {
        u8::try_from(self.settings.members.len()).unwrap_or(u8::MAX)
    }

    /// The flight points a fresh character knows: all usable ones, none, or the given ones
    /// and its race's ([`model::Race::home_flight_points`]).
    fn starting_flights(&self, member: &Member) -> BTreeSet<TaxiNodeId> {
        match &member.flights {
            FlightAccess::All => self
                .world
                .data
                .taxi_nodes
                .values()
                .filter(|node| node.faction.is_none_or(|faction| faction == self.faction()))
                .map(|node| node.id)
                .collect(),
            FlightAccess::None => BTreeSet::new(),
            FlightAccess::Known(known) => {
                let mut known = known.clone();
                for home in member.race.home_flight_points() {
                    if let Some(node) = self.world.data.taxi_node(*home)
                        && node.faction.is_none_or(|faction| faction == self.faction())
                    {
                        known.insert(node.id);
                    }
                }
                known
            }
        }
    }

    /// Whether some character learns flight points as it goes (`FlightAccess::Known`).
    pub fn discovers_flights(&self) -> bool {
        self.settings
            .members
            .iter()
            .any(|member| matches!(member.flights, FlightAccess::Known(_)))
    }

    pub fn start(&self) -> State {
        State {
            time: 0.0,
            position: self.settings.start,
            cleared: Vec::new(),
            away: None,
            aside: BTreeSet::new(),
            members: self
                .settings
                .members
                .iter()
                .map(|member| MemberState {
                    level: member.start_level.max(1),
                    xp: 0,
                    rested: member.rested,
                    // A new character's hearthstone is set to its starting area.
                    bind: Some(self.settings.start),
                    hearth_ready_at: 0.0,
                    log: Vec::new(),
                    completed: BTreeSet::new(),
                    trained_level: member.start_level.max(1),
                    flights: self.starting_flights(member),
                    ran: BTreeSet::new(),
                    held: BTreeSet::new(),
                    spoiling: BTreeMap::new(),
                    reputation: self
                        .world
                        .data
                        .reputations
                        .iter()
                        .map(|reputation| (reputation.faction, reputation.start.value as f32))
                        .collect(),
                })
                .collect(),
        }
    }

    /// Run a whole route from the start. On failure, returns the index of the failing step and
    /// why.
    pub fn run(&self, steps: &[Step]) -> Result<(State, Vec<StepReport>), (usize, StepError)> {
        self.run_from(self.start(), steps)
    }

    /// Run a route from a given state, e.g. a character snapshot when re-planning.
    pub fn run_from(
        &self,
        mut state: State,
        steps: &[Step],
    ) -> Result<(State, Vec<StepReport>), (usize, StepError)> {
        let mut reports = Vec::with_capacity(steps.len());
        for (index, step) in steps.iter().enumerate() {
            reports.push(
                self.step(&mut state, step)
                    .map_err(|error| (index, error))?,
            );
        }
        Ok((state, reports))
    }

    /// Apply one step. On error the state is left unchanged.
    pub fn step(&self, state: &mut State, step: &Step) -> Result<StepReport, StepError> {
        // While someone is away alone, only its own steps go on, and the hearth that brings
        // everyone together.
        if let Some(away) = state.away {
            let theirs = matches!(step, Step::Alone(member, _) if *member == away.member);
            if !theirs && *step != Step::Hearth {
                return Err(StepError::Apart(away.member));
            }
        }
        if let Step::Alone(member, inner) = step {
            return self.alone(state, *member, inner);
        }
        let mut next = state.clone();
        let mut tally = Tally::for_group(next.members.len());
        match step {
            Step::Accept(id) => self.accept(&mut next, *id, &mut tally)?,
            Step::Complete(id) => self.complete(&mut next, *id, None, &mut tally)?,
            Step::TurnIn(id) => self.turn_in(&mut next, *id, &mut tally)?,
            Step::SetHearth(npc) => self.set_hearth(&mut next, *npc, &mut tally)?,
            Step::Hearth => self.hearth(&mut next, &mut tally)?,
            Step::GoTo(position) => self.go(&mut next, *position, &mut tally)?,
            Step::Train(npc) => self.train(&mut next, *npc, &mut tally)?,
            Step::FlightPath(npc) => self.flight_path(&mut next, *npc, &mut tally)?,
            Step::Auction(npc) => self.auction(&mut next, *npc, &mut tally)?,
            Step::Dungeon(id) => self.run_dungeon(&mut next, *id, &mut tally)?,
            Step::Fetch(item) => self.fetch(&mut next, *item, &mut tally)?,
            Step::Grind(npc, level) => self.grind(&mut next, *npc, *level, &mut tally)?,
            Step::Earn(npc, faction) => self.earn(&mut next, *npc, *faction, &mut tally)?,
            // Handled above.
            Step::Alone(..) => {}
            Step::Abandon(id) => {
                if !next.members.iter().any(|character| character.has(*id)) {
                    return Err(StepError::NotActive(*id));
                }
                tally.took_part = Some(next.members.iter().map(|c| c.has(*id)).collect());
                for character in &mut next.members {
                    character.log.retain(|active| active.id != *id);
                }
            }
        }
        self.report(state, next, step, tally)
    }

    /// Do only some of a quest's objectives (indices into [`model::Quest::objectives`]), those
    /// still to do, as a guide written by hand may split them over its steps: RestedXP's, timed
    /// by `wgm rxp`. The quest may stay incomplete. The report's step is the quest's
    /// [`Step::Complete`]. On error the state is left unchanged.
    pub fn complete_objectives(
        &self,
        state: &mut State,
        id: QuestId,
        objectives: &[usize],
    ) -> Result<StepReport, StepError> {
        if let Some(away) = state.away {
            return Err(StepError::Apart(away.member));
        }
        let mut next = state.clone();
        let mut tally = Tally::for_group(next.members.len());
        self.complete(&mut next, id, Some(objectives), &mut tally)?;
        self.report(state, next, &Step::Complete(id), tally)
    }

    /// The report of a step that took `state` to `next`, which becomes the state.
    fn report(
        &self,
        state: &mut State,
        mut next: State,
        step: &Step,
        tally: Tally,
    ) -> Result<StepReport, StepError> {
        let seconds = next.time - state.time;
        let finished: Vec<Vec<(QuestId, usize)>> = state
            .members
            .iter()
            .zip(&next.members)
            .map(|(before, after)| self.finished_between(before, after))
            .collect();
        let work_began = state.time + tally.approach.unwrap_or(0.0);
        self.note_spoiling(state.time, work_began, &mut next, step, &finished);
        // A timed quest fails when its clock runs out, and an item that spoils is gone when its
        // own does, so the step is not possible.
        if let Some(expired) = self.expired(&next) {
            return Err(StepError::TimeExpired(expired));
        }
        *state = next;
        let members = state
            .members
            .iter()
            .zip(finished)
            .enumerate()
            .map(|(index, (character, finished))| MemberReport {
                took_part: tally
                    .took_part
                    .as_ref()
                    .is_none_or(|took_part| took_part[index]),
                xp_gained: tally.xp[index],
                en_route_xp: tally.en_route_xp[index],
                level: character.level,
                xp: character.xp,
                finished,
            })
            .collect();
        Ok(StepReport {
            step: step.clone(),
            seconds,
            kills: tally.kills.round() as u32,
            xp_gained: tally.xp[0],
            time: state.time,
            level: state.main().level,
            xp: state.main().xp,
            position: state.position,
            en_route: tally
                .en_route
                .into_iter()
                .map(|(npc, tally)| EnRouteKills {
                    npc,
                    kills: tally.kills,
                    objectives: tally.objectives.into_iter().collect(),
                    spots: tally.spots,
                })
                .collect(),
            en_route_seconds: tally.en_route_seconds,
            en_route_xp: tally.en_route_xp[0],
            fought: tally.fought.into_iter().collect(),
            fought_seconds: tally.fought_seconds,
            fought_xp: tally.fought_xp,
            travel_seconds: tally.travel_seconds,
            approach_seconds: tally.approach.unwrap_or(0.0),
            began: tally.began,
            waypoints: tally.waypoints,
            trail: tally.trail,
            elevators: tally.elevators,
            doors: tally.doors,
            straight: tally.straight,
            rides: tally.rides,
            areas: tally.areas,
            work: tally.work,
            run_instead_seconds: tally.run_instead_seconds,
            done_inside: tally.done_inside,
            started: tally.started,
            from_bags: tally.from_bags,
            bought: tally.bought,
            hunted: tally
                .hunted
                .into_iter()
                .map(|(npc, objectives)| (npc, objectives.into_iter().collect()))
                .collect(),
            members,
            rejoined: false,
        })
    }

    /// `member` does `step` by itself, from wherever it is, with its own way of getting there
    /// (its teleports, its flight points), while the others wait where the group is. It stays
    /// away until everyone hearths, or until it is back where they wait (within
    /// `REJOIN_YARDS`). Alone, the step as it is.
    fn alone(
        &self,
        state: &mut State,
        member: usize,
        step: &Step,
    ) -> Result<StepReport, StepError> {
        if state.members.len() < 2 {
            return self.step(state, step);
        }
        let Some(character) = state.members.get(member) else {
            return Err(StepError::Apart(member));
        };
        // The hearth is everyone's, and nobody goes further alone from alone.
        if matches!(step, Step::Alone(..) | Step::Hearth) {
            return Err(StepError::Apart(member));
        }
        let solo = self.solo(member);
        let mut apart = State {
            time: state.time,
            position: state.away.map_or(state.position, |away| away.position),
            cleared: state.cleared.clone(),
            members: vec![character.clone()],
            away: None,
            aside: state.aside.clone(),
        };
        let report = solo.step(&mut apart, step)?;
        let mut next = state.clone();
        next.time = apart.time;
        next.cleared = apart.cleared;
        // Back where the others wait: together again.
        let rejoined = state.away.is_some();
        let back = apart
            .position
            .distance(&state.position)
            .is_some_and(|distance| distance <= REJOIN_YARDS);
        next.away = (!back).then_some(Away {
            member,
            position: apart.position,
        });
        if let Some(own) = apart.members.pop() {
            next.members[member] = own;
        }
        if let Some(expired) = self.expired(&next) {
            return Err(StepError::TimeExpired(expired));
        }
        *state = next;
        let took_part = report.members.first().is_none_or(|own| own.took_part);
        let members: Vec<MemberReport> = state
            .members
            .iter()
            .enumerate()
            .map(|(index, character)| {
                let own = index == member;
                MemberReport {
                    took_part: own && took_part,
                    xp_gained: if own { report.xp_gained } else { 0 },
                    en_route_xp: if own { report.en_route_xp } else { 0 },
                    level: character.level,
                    xp: character.xp,
                    finished: if own {
                        report
                            .members
                            .first()
                            .map(|alone| alone.finished.clone())
                            .unwrap_or_default()
                    } else {
                        Vec::new()
                    },
                }
            })
            .collect();
        Ok(StepReport {
            step: Step::Alone(member, Box::new(step.clone())),
            xp_gained: members[0].xp_gained,
            en_route_xp: members[0].en_route_xp,
            // The main character's: none when someone else went.
            fought_xp: if member == 0 { report.fought_xp } else { 0 },
            level: state.main().level,
            xp: state.main().xp,
            members,
            rejoined: rejoined && back,
            ..report
        })
    }

    /// A simulator for the character at `member` alone.
    fn solo(&self, member: usize) -> Rc<Simulator<'w>> {
        self.solos
            .borrow_mut()
            .entry(member)
            .or_insert_with(|| {
                Rc::new(Simulator::new(
                    self.world,
                    Settings {
                        dungeon_runs: self.settings.dungeon_runs,
                        auction_house: self.settings.auction_house,
                        ..Settings::solo(self.settings.members[member].clone(), self.settings.start)
                    },
                    self.model.clone(),
                ))
            })
            .clone()
    }

    /// Where the travel spells the character at `member` knows go: its own teleports and
    /// portals, whether or not the group can use them.
    pub fn own_teleports(&self, state: &State, member: usize) -> Vec<Position> {
        let (Some(own), Some(character)) =
            (self.settings.members.get(member), state.members.get(member))
        else {
            return Vec::new();
        };
        let data = self.world.data;
        let mut places: Vec<Position> = data
            .travel_spells
            .iter()
            .filter(|spell| spell.faction.is_none_or(|only| only == self.faction()))
            .filter(|spell| spell.class == own.class && character.level >= spell.min_level)
            .filter_map(|spell| {
                data.zones
                    .get(&spell.zone)
                    .map(|zone| zone.world(spell.at[0], spell.at[1]))
            })
            .collect();
        places.dedup();
        places
    }

    /// Whether the character at `index` has done every objective of a quest in its log.
    pub fn is_complete_for(&self, state: &State, index: usize, id: QuestId) -> bool {
        state
            .members
            .get(index)
            .is_some_and(|character| self.member_complete(character, id))
    }

    /// Seconds for characters to do things that take these, one after the other: one player
    /// drives every client, switching between them.
    fn one_after_another(&self, seconds: impl Iterator<Item = f32>) -> f32 {
        let (total, count) = seconds.fold((0.0, 0), |(total, count), seconds| {
            (total + seconds, count + 1)
        });
        if count == 0 {
            0.0
        } else {
            total + self.model.switch_seconds * (count - 1) as f32
        }
    }

    /// Seconds for `count` characters to each do something that takes `seconds`.
    fn each(&self, count: usize, seconds: f32) -> f32 {
        self.one_after_another(std::iter::repeat_n(seconds, count))
    }

    /// A quest in someone's log whose time is up: a timed one, or one whose item spoiled.
    fn expired(&self, state: &State) -> Option<QuestId> {
        state
            .members
            .iter()
            .flat_map(|character| &character.log)
            .find_map(|active| {
                let limit = self.world.data.quest(active.id)?.time_limit?.value;
                (state.time > active.accepted_at + limit).then_some(active.id)
            })
            .or_else(|| {
                state
                    .members
                    .iter()
                    .flat_map(|character| &character.spoiling)
                    .find(|(_, spoiling)| state.time > spoiling.ends())
                    .map(|(id, _)| *id)
            })
    }

    /// Start the clock of what spoils ([`model::Item::spoils`]) among the objectives a step
    /// `finished` (by character: quest and objective), and stop those of quests out of the log.
    ///
    /// The step began at `began` and its own work at `work_began`. The quest's own work, when
    /// that is all it asks for, ends with the last of them: of five, the first came after a
    /// fifth of it. Looted on the way, in a run or among other work, at any time in it: counted
    /// from its start, but for no more than half the item's time, so that the hand-in comes
    /// next ([`Spoiling::latest`]) and can.
    fn note_spoiling(
        &self,
        began: f32,
        work_began: f32,
        next: &mut State,
        step: &Step,
        finished: &[Vec<(QuestId, usize)>],
    ) {
        let end = next.time;
        for (character, finished) in next.members.iter_mut().zip(finished) {
            for &(id, index) in finished {
                let Some(quest) = self.world.data.quest(id) else {
                    continue;
                };
                let Some(Objective::Collect { item, count }) = quest.objectives.get(index) else {
                    continue;
                };
                let Some(lasts) = self.world.data.item(*item).and_then(|item| item.spoils) else {
                    continue;
                };
                let half_gone = end - lasts.value / 2.0;
                let since = match step.inner() {
                    Step::Complete(own) if *own == id && quest.objectives.len() == 1 => {
                        end - (end - work_began) * (1.0 - 1.0 / f32::from(count.value).max(1.0))
                    }
                    Step::Complete(own) if *own == id => work_began.max(half_gone),
                    _ => began.max(half_gone),
                };
                let spoiling = Spoiling {
                    since,
                    lasts: lasts.value,
                    noted: end,
                };
                let first = character.spoiling.entry(id).or_insert(spoiling);
                if spoiling.ends() < first.ends() {
                    *first = spoiling;
                }
            }
            let log = &character.log;
            character
                .spoiling
                .retain(|id, _| log.iter().any(|active| active.id == *id));
        }
    }

    /// Whether a timed quest is in someone's log.
    pub fn timed_active(&self, state: &State) -> bool {
        state
            .members
            .iter()
            .flat_map(|character| &character.log)
            .any(|active| {
                self.world
                    .data
                    .quest(active.id)
                    .is_some_and(|quest| quest.time_limit.is_some())
            })
    }

    /// The travel network for this state: walking, or riding once everyone has a mount, over
    /// the flight points everyone knows. The group goes at its slowest character's speed,
    /// through the locked doors anyone's keys open (whoever holds the key unlocks the gate and
    /// the rest follow; verify that it stays open for them), and through the tunnels whose
    /// faction everyone stands high enough with (Timbermaw Hold's furbolgs attack whoever is
    /// below Unfriendly).
    pub(crate) fn network(&self, state: &State) -> Rc<Network> {
        let mounted = self.riding(state);
        let flights = self.shared_flights(state);
        let spells = self.travel_spells(state);
        let passes: Vec<Pass> = self
            .world
            .door_passes()
            .iter()
            .filter(|pass| self.opens(state, **pass))
            .copied()
            .collect();
        let found = (spells, passes);
        let mut networks = self.networks.borrow_mut();
        if let Some(network) = networks
            .get(&*flights)
            .and_then(|by_spells| by_spells.get(&found))
            .and_then(|pair| pair[usize::from(mounted)].clone())
        {
            return network;
        }
        let (spells, passes) = found;
        let data = self.world.data;
        let teleports = spells
            .iter()
            .filter_map(|&index| {
                let spell = &data.travel_spells[index];
                let zone = data.zones.get(&spell.zone)?;
                Some(travel::Teleport {
                    name: spell.name.clone(),
                    to: zone.world(spell.at[0], spell.at[1]),
                    seconds: if spell.portal {
                        self.model.travel.portal_seconds
                    } else {
                        self.model.travel.teleport_seconds
                    },
                    zone: Some(spell.zone),
                })
            })
            .collect();
        let traveller = Traveller {
            faction: self.faction(),
            mounted,
            flights: FlightAccess::Known(flights.clone().into_owned()),
            // Plainsrunning, Forever's Tauren racial: only a group of Tauren keeps it up.
            // Assumed not to work mounted (verify).
            speed_ramp: !mounted
                && self
                    .settings
                    .members
                    .iter()
                    .all(|member| member.race == Race::Tauren),
            teleports,
            passes: passes.clone(),
        };
        let network = Rc::new(Network::new(self.world.data, self.model.travel, &traveller));
        networks
            .entry(flights.into_owned())
            .or_default()
            .entry((spells, passes))
            .or_default()[usize::from(mounted)] = Some(network.clone());
        network
    }

    /// The travel spells that take the group somewhere, by index in
    /// `Dataset::travel_spells`: a portal someone can open, or a teleport everyone has.
    fn travel_spells(&self, state: &State) -> Vec<usize> {
        let faction = self.faction();
        let knows = |spell: &model::TravelSpell, (member, character): (&Member, &MemberState)| {
            member.class == spell.class && character.level >= spell.min_level
        };
        self.world
            .data
            .travel_spells
            .iter()
            .enumerate()
            .filter(|(_, spell)| spell.faction.is_none_or(|only| only == faction))
            .filter(|(_, spell)| {
                if spell.portal {
                    self.members(state).any(|pair| knows(spell, pair))
                } else {
                    self.members(state).all(|pair| knows(spell, pair))
                }
            })
            .map(|(index, _)| index)
            .collect()
    }

    /// The flight points the group can fly between: the ones everyone knows. A character that
    /// doesn't use flights (`FlightAccess::None`) knows none.
    fn shared_flights<'s>(&self, state: &'s State) -> Cow<'s, BTreeSet<TaxiNodeId>> {
        let mut known =
            self.settings
                .members
                .iter()
                .zip(&state.members)
                .map(|(member, character)| {
                    if member.flights == FlightAccess::None {
                        &NO_FLIGHTS
                    } else {
                        &character.flights
                    }
                });
        let Some(first) = known.next() else {
            return Cow::Owned(BTreeSet::new());
        };
        let others: Vec<&BTreeSet<TaxiNodeId>> = known.collect();
        if others.is_empty() {
            Cow::Borrowed(first)
        } else {
            Cow::Owned(
                first
                    .iter()
                    .filter(|node| others.iter().all(|known| known.contains(node)))
                    .copied()
                    .collect(),
            )
        }
    }

    /// Whether everyone has a mount: the group rides.
    fn riding(&self, state: &State) -> bool {
        state
            .members
            .iter()
            .all(|character| character.level >= self.model.mount_level)
    }

    /// Travel there, killing mobs that quests in the log need along the running legs, and
    /// fighting the mobs that attack on sight right by them where there's no way round
    /// ([`Simulator::fight_through`]).
    fn go(&self, state: &mut State, to: Position, tally: &mut Tally) -> Result<(), StepError> {
        let route = self
            .network(state)
            .route(&state.position, &to)
            .ok_or_else(|| StepError::Unreachable(format!("{to:?}")))?;
        let along = self.spawns_along(state, &route);
        let ends = (state.position, to);
        let mut from = state.position;
        let mut flying = false;
        // Travel time is added as the trip goes, so kills on the way are stamped about when
        // they happen: each run leg's time before its kills, and all the rides' time at the
        // first ride. What is left at the end makes the total exactly `route.seconds`.
        let network = self.network(state);
        let mut travelled = 0.0;
        let mut advance = |state: &mut State, seconds: f32| {
            let seconds = seconds.clamp(0.0, (route.seconds - travelled).max(0.0));
            state.time += seconds;
            travelled += seconds;
        };
        let mut run_total = 0.0;
        let mut start = state.position;
        for leg in &route.legs {
            match leg {
                Leg::Run { to: end } => {
                    run_total += network.run_time(&start, end).unwrap_or(0.0);
                    start = *end;
                }
                Leg::Fly { to: node, .. } => {
                    if let Some(node) = self.world.data.taxi_node(*node) {
                        start = node.position;
                    }
                }
                Leg::Transport { to: end, .. } | Leg::Teleport { to: end, .. } => start = *end,
            }
        }
        let mut rides_counted = false;
        for leg in &route.legs {
            if !matches!(leg, Leg::Run { .. }) && !rides_counted {
                advance(state, route.seconds - run_total);
                rides_counted = true;
            }
            match leg {
                Leg::Run { to: end } => {
                    advance(state, network.run_time(&from, end).unwrap_or(0.0));
                    tally.trail.push((tally.rides.len() as u32, *end));
                    match network.ride(&from, end).map(|link| link.pass) {
                        Some(Some(Pass::Key(key))) => tally.doors.push((from, *end, key)),
                        // A tunnel's mouth: walked through.
                        Some(Some(Pass::Standing(..))) => {}
                        Some(None) => tally.elevators.push((from, *end)),
                        None => {}
                    }
                    if route.straight.contains(&(from, *end)) {
                        tally.straight.push((from, *end));
                    }
                    self.kill_along(state, from, *end, &along, tally);
                    self.fight_through(state, (from, *end), ends, tally);
                    from = *end;
                    flying = false;
                }
                Leg::Fly {
                    from: start,
                    to: node,
                } => {
                    match tally.rides.last_mut() {
                        Some(Ride::Fly { to, .. }) if flying => *to = *node,
                        _ => tally.rides.push(Ride::Fly {
                            from: *start,
                            to: *node,
                        }),
                    }
                    if let Some(node) = self.world.data.taxi_node(*node) {
                        from = node.position;
                    }
                    flying = true;
                }
                Leg::Transport { route, to: end } => {
                    tally.rides.push(Ride::Transport {
                        route: route.clone(),
                        from,
                        to: *end,
                    });
                    from = *end;
                    flying = false;
                }
                Leg::Teleport { spell, to: end } => {
                    tally.rides.push(Ride::Teleport {
                        spell: spell.clone(),
                        to: *end,
                    });
                    from = *end;
                    flying = false;
                }
            }
        }
        state.time += (route.seconds - travelled).max(0.0);
        tally.travel_seconds += route.seconds;
        tally.approach.get_or_insert(route.seconds);
        tally.began.get_or_insert(to);
        state.position = to;
        Ok(())
    }

    /// The spawns a trip's runs might kill on the way: mobs quests in the log still need (no
    /// elites alone, none more than [`MAX_LEVELS_ABOVE`] above, none inside a dungeon), on a map the trip runs on, inside the box round
    /// its points widened by `en_route_reach`. Worked out once a trip for [`Self::kill_along`]
    /// to check each leg against: a walk over the graph has about 20 legs, and going through
    /// every wanted mob's every spawn on each took half of a plan's time (9.8 million legs on a
    /// pair's 24-34). A mob whose objective finishes during the trip is still in, and skipped
    /// when it comes up ([`Self::advanced_by`]).
    fn spawns_along(&self, state: &State, route: &Route) -> Vec<(&'w Npc, usize)> {
        let reach = self.model.en_route_reach;
        if reach <= 0.0 {
            return Vec::new();
        }
        // Each map's box round the trip's points: where it starts, and where each leg ends (a
        // run starts at the trip's start or where the leg before it ended).
        let mut boxes: BTreeMap<MapId, [f32; 4]> = BTreeMap::new();
        let mut include = |at: &Position| {
            let bounds = boxes.entry(at.map).or_insert([at.x, at.y, at.x, at.y]);
            bounds[0] = bounds[0].min(at.x);
            bounds[1] = bounds[1].min(at.y);
            bounds[2] = bounds[2].max(at.x);
            bounds[3] = bounds[3].max(at.y);
        };
        include(&state.position);
        for leg in &route.legs {
            match leg {
                Leg::Run { to } | Leg::Transport { to, .. } | Leg::Teleport { to, .. } => {
                    include(to);
                }
                Leg::Fly { to: node, .. } => {
                    if let Some(node) = self.world.data.taxi_node(*node) {
                        include(&node.position);
                    }
                }
            }
        }
        let mut found = Vec::new();
        let lowest = state
            .members
            .iter()
            .map(|character| character.level)
            .min()
            .unwrap_or(1);
        for npc in self.wanted_npcs(state) {
            let Some(npc) = self.world.data.npc(npc) else {
                continue;
            };
            if npc.rank.is_elite() && self.settings.members.len() < 2 {
                continue;
            }
            // Not one past the cap ([`MAX_LEVELS_ABOVE`]): a Dwarf Paladin at 14, carrying
            // Banner of the Fallen, killed Headsplitter (15 to 17) on the way.
            if npc.level.max > lowest.saturating_add(MAX_LEVELS_ABOVE) {
                continue;
            }
            // A named mob roaming between its spots isn't met on the way: it is looked for
            // ([`Self::search`]).
            if self.world.roaming(npc.id).is_some() {
                continue;
            }
            for (index, spawn) in npc.spawns.iter().enumerate() {
                let Some(bounds) = boxes.get(&spawn.map) else {
                    continue;
                };
                let near = spawn.x >= bounds[0] - reach
                    && spawn.x <= bounds[2] + reach
                    && spawn.y >= bounds[1] - reach
                    && spawn.y <= bounds[3] + reach;
                // Inside a dungeon, not by its entrance.
                if near && !self.world.inside_spawn(npc.id, spawn) {
                    found.push((npc, index));
                }
            }
        }
        found
    }

    /// Kills on a running leg: mobs that quests in the log still need, at most
    /// `en_route_reach` yards off the path, nearest the path first, of the trip's spawns
    /// within reach (`along`, [`Self::spawns_along`]). Each costs its fight plus the detour
    /// there and back.
    fn kill_along(
        &self,
        state: &mut State,
        from: Position,
        to: Position,
        along: &[(&'w Npc, usize)],
        tally: &mut Tally,
    ) {
        let reach = self.model.en_route_reach;
        if reach <= 0.0 || from.map != to.map {
            return;
        }
        // Spawns killed earlier are back once their respawn time has passed.
        let now = state.time;
        state
            .cleared
            .retain(|cleared| cleared.at + self.respawn(cleared.npc) > now);
        let mut candidates: Vec<(f32, &'w Npc, usize)> = Vec::new();
        for &(npc, index) in along {
            let cleared = state
                .cleared
                .iter()
                .any(|cleared| cleared.npc == npc.id && cleared.spawn == index);
            if let Some(offset) = offset_from_segment(&from, &to, &npc.spawns[index])
                && offset <= reach
                && !cleared
            {
                candidates.push((offset, npc, index));
            }
        }
        candidates.sort_by(|a, b| {
            a.0.total_cmp(&b.0)
                .then(a.1.id.cmp(&b.1.id))
                .then(a.2.cmp(&b.2))
        });
        for (offset, npc, spawn) in candidates {
            let objectives = self.advanced_by(state, npc.id);
            let for_the_camp = tally.busy.is_some_and(|busy| objectives.contains(&busy));
            if objectives.is_empty() || for_the_camp {
                continue;
            }
            let detour = 2.0 * offset * self.model.travel.winding / self.model.travel.run_speed;
            let xp_before = tally.xp.clone();
            let fighting = self.fight(state, npc, 1.0, tally);
            state.time += fighting + detour;
            state.cleared.push(Cleared {
                npc: npc.id,
                spawn,
                at: state.time,
            });
            tally.en_route_seconds += fighting + detour;
            for ((en_route, now), before) in
                tally.en_route_xp.iter_mut().zip(&tally.xp).zip(&xp_before)
            {
                *en_route += now - before;
            }
            let entry = tally.en_route.entry(npc.id).or_default();
            entry.kills += 1;
            entry.objectives.extend(objectives);
            entry
                .spots
                .push((tally.rides.len() as u32, npc.spawns[spawn]));
        }
    }

    /// Fights on a running leg: mobs that attack on sight ([`World::hostile_near`]) within
    /// `aggro_yards` of it that can't be gone round, not killed lately, nearest its start
    /// first; none when the group rides. The player: "I avoid most mobs, unless they are part
    /// of a quest" (those are [`Simulator::kill_along`]'s). A mob can't be gone round where
    /// the ground leaves no room to pass outside its reach ([`World::no_way_round`]: Thunder
    /// Ridge in Durotar, dropped down to Fizzle Darkstorm, whose way out runs past seven
    /// Thunder Lizards), nor within reach of either of the run's `ends`, where you go or
    /// stand. Not those more than [`FIGHT_LEVELS_BELOW`] below the group's lowest character
    /// or [`DANGER_LEVELS`] or more above, nor those the step's own work is for or hunts (its
    /// camp kills them). Each costs its fight, no detour: they come to you. The kills give XP
    /// and count for quests in the log. Until 2026-12-15 every one within reach was fought:
    /// a Paladin and Mage's guide from 39 to 40 counted 328 fights on the way, 44% of its
    /// XP, and they made 61% of the kill XP it predicted; planned again with this rule, 75
    /// fights and 10%, and they made 89% of its kill XP.
    fn fight_through(
        &self,
        state: &mut State,
        (from, to): (Position, Position),
        ends: (Position, Position),
        tally: &mut Tally,
    ) {
        let reach = self.model.aggro_yards;
        if reach <= 0.0 || from.map != to.map || self.riding(state) {
            return;
        }
        let lowest = state
            .members
            .iter()
            .map(|character| character.level)
            .min()
            .unwrap_or(1);
        let now = state.time;
        state
            .cleared
            .retain(|cleared| cleared.at + self.respawn(cleared.npc) > now);
        let mut met: Vec<(f32, &'w Npc, usize)> = Vec::new();
        for (id, index) in self.world.hostile_near(&from, &to, reach) {
            let Some(npc) = self.world.data.npc(id) else {
                continue;
            };
            if npc.level.max.saturating_add(FIGHT_LEVELS_BELOW) < lowest
                || npc.level.min >= lowest.saturating_add(DANGER_LEVELS)
            {
                continue;
            }
            let spawn = &npc.spawns[index];
            let near = offset_from_segment(&from, &to, spawn).is_some_and(|offset| offset <= reach);
            let at_an_end = [ends.0, ends.1]
                .iter()
                .any(|end| end.distance(spawn).is_some_and(|yards| yards <= reach));
            if !at_an_end && !self.world.no_way_round(id, index) {
                continue;
            }
            let cleared = state
                .cleared
                .iter()
                .any(|cleared| cleared.npc == id && cleared.spawn == index);
            if near && !cleared {
                met.push((from.distance(spawn).unwrap_or(0.0), npc, index));
            }
        }
        met.sort_by(|a, b| {
            a.0.total_cmp(&b.0)
                .then(a.1.id.cmp(&b.1.id))
                .then(a.2.cmp(&b.2))
        });
        for (_, npc, spawn) in met {
            let hunted = tally.hunted.iter().any(|(hunted, _)| *hunted == npc.id);
            // A named mob dropping a quest's starter at every kill is left for that quest's
            // step, which says to kill it: killed here, its starter would be used from the
            // bags with no word of where it came from. (Those with a spawn or two roam, and
            // aren't in `hostile_near` at all.)
            if hunted
                || !self.world.sure_starters(npc.id).is_empty()
                || tally
                    .busy
                    .is_some_and(|busy| self.advanced_by(state, npc.id).contains(&busy))
            {
                continue;
            }
            let xp_before = tally.xp.first().copied().unwrap_or(0);
            let fighting = self.fight(state, npc, 1.0, tally);
            state.time += fighting;
            state.cleared.push(Cleared {
                npc: npc.id,
                spawn,
                at: state.time,
            });
            tally.fought_seconds += fighting;
            tally.fought_xp += tally.xp.first().copied().unwrap_or(0) - xp_before;
            *tally.fought.entry(npc.id).or_default() += 1;
        }
    }

    fn respawn(&self, npc: NpcId) -> f32 {
        self.world
            .data
            .npc(npc)
            .and_then(|npc| npc.respawn)
            .map_or(self.model.default_respawn, |respawn| respawn.value)
    }

    /// Class trainers for the group's classes that serve its faction.
    pub fn trainers(&self) -> Vec<NpcId> {
        let faction = self.faction();
        self.world
            .data
            .npcs
            .values()
            .filter(|npc| self.trains_here(npc, faction))
            .map(|npc| npc.id)
            .collect()
    }

    fn faction(&self) -> Faction {
        self.settings.members.faction()
    }

    /// Whether the NPC trains someone in the group.
    fn trains_here(&self, npc: &Npc, faction: Faction) -> bool {
        npc.serves(faction)
            && !npc.spawns.is_empty()
            && self
                .settings
                .members
                .iter()
                .any(|member| npc.services.contains(&Service::ClassTrainer(member.class)))
    }

    /// The flight point an NPC is the flight master of, when this character may use it.
    pub fn flight_point_of(&self, npc: &Npc) -> Option<TaxiNodeId> {
        if !npc.serves(self.faction()) || npc.spawns.is_empty() {
            return None;
        }
        npc.services.iter().find_map(|service| match service {
            Service::FlightMaster(node) => self
                .world
                .data
                .taxi_node(*node)
                .filter(|node| node.faction.is_none_or(|faction| faction == self.faction()))
                .map(|node| node.id),
            _ => None,
        })
    }

    /// Flight masters whose flight path someone who learns them as they go could learn and
    /// doesn't know yet, with their flight point.
    pub fn flight_masters(&self, state: &State) -> Vec<(NpcId, TaxiNodeId)> {
        if !self.discovers_flights() {
            return Vec::new();
        }
        self.world
            .data
            .npcs
            .values()
            .filter_map(|npc| Some((npc.id, self.flight_point_of(npc)?)))
            .filter(|(_, node)| {
                self.members(state).any(|(member, character)| {
                    matches!(member.flights, FlightAccess::Known(_))
                        && !character.flights.contains(node)
                })
            })
            .collect()
    }

    /// Everyone who doesn't know the flight path learns it.
    fn flight_path(
        &self,
        state: &mut State,
        npc: NpcId,
        tally: &mut Tally,
    ) -> Result<(), StepError> {
        let master = self
            .world
            .data
            .npc(npc)
            .ok_or(StepError::NotFlightMaster(npc))?;
        let node = self
            .flight_point_of(master)
            .ok_or(StepError::NotFlightMaster(npc))?;
        if state
            .members
            .iter()
            .all(|character| character.flights.contains(&node))
        {
            return Err(StepError::FlightPathKnown(npc));
        }
        let (position, _) = self
            .nearest(state, &master.spawns)
            .ok_or_else(|| StepError::Unreachable(master.name.clone()))?;
        self.go(state, position, tally)?;
        // Talking to the flight master learns the path, for each who doesn't know it.
        let learners: Vec<bool> = state
            .members
            .iter_mut()
            .map(|character| character.flights.insert(node))
            .collect();
        let count = learners.iter().filter(|learns| **learns).count();
        state.time += self.each(count, self.model.accept_seconds);
        tally.took_part = Some(learners);
        Ok(())
    }

    /// Whether the group gets this item at the Auction House, as the settings have it
    /// ([`AuctionHouse`]).
    pub fn auctioned(&self, item: &model::Item) -> bool {
        item.auctioned()
            && match self.settings.auction_house {
                AuctionHouse::Never => false,
                AuctionHouse::Rare => !item.obtainable(),
                AuctionHouse::Quicker => true,
            }
    }

    /// Auctioneers that serve the group's faction.
    pub fn auctioneers(&self) -> Vec<NpcId> {
        let faction = self.faction();
        self.world
            .auctioneers()
            .iter()
            .copied()
            .filter(|npc| {
                self.world
                    .data
                    .npc(*npc)
                    .is_some_and(|npc| npc.serves(faction))
            })
            .collect()
    }

    /// Where the group's auctioneers stand.
    fn auction_houses(&self) -> Vec<Position> {
        self.auctioneers()
            .into_iter()
            .filter_map(|npc| self.world.data.npc(npc))
            .flat_map(|npc| npc.spawns.iter().copied())
            .collect()
    }

    /// What quests in the logs still need from the Auction House: each character's items, by
    /// quest and objective. Not a quest waiting for its steps, nor one set aside.
    pub fn to_buy(&self, state: &State) -> Vec<(usize, QuestId, usize, ItemId)> {
        let mut wanted = Vec::new();
        for (member, character) in state.members.iter().enumerate() {
            for active in &character.log {
                let Some(quest) = self.world.data.quest(active.id) else {
                    continue;
                };
                if state.aside.contains(&active.id)
                    || self.world.waits(&character.completed, active.id)
                {
                    continue;
                }
                for (index, objective) in quest.objectives.iter().enumerate() {
                    if let Objective::Collect { item, .. } = objective
                        && self.left(character, active.id, index, objective) > DONE_EPSILON
                        && self
                            .world
                            .data
                            .item(*item)
                            .is_some_and(|item| self.auctioned(item))
                    {
                        wanted.push((member, active.id, index, *item));
                    }
                }
            }
        }
        wanted
    }

    /// Everyone buys what their quests still need at the Auction House ([`Step::Auction`]).
    fn auction(&self, state: &mut State, npc: NpcId, tally: &mut Tally) -> Result<(), StepError> {
        let auctioneer = self
            .world
            .data
            .npc(npc)
            .filter(|npc| npc.services.contains(&Service::Auctioneer) && npc.serves(self.faction()))
            .ok_or(StepError::NotAuctioneer(npc))?;
        let wanted = self.to_buy(state);
        if wanted.is_empty() {
            return Ok(());
        }
        let (position, _) = self
            .nearest(state, &auctioneer.spawns)
            .ok_or_else(|| StepError::Unreachable(auctioneer.name.clone()))?;
        self.go(state, position, tally)?;
        let mut kinds: Vec<BTreeSet<ItemId>> = vec![BTreeSet::new(); state.members.len()];
        for (member, quest, index, item) in wanted {
            let Some(objective) = self.quest(quest)?.objectives.get(index) else {
                continue;
            };
            let left = self.left(&state.members[member], quest, index, objective);
            add_progress(&mut state.members[member], quest, index, left);
            kinds[member].insert(item);
            tally.buy(item, left);
        }
        state.time += self.one_after_another(
            kinds
                .iter()
                .filter(|kinds| !kinds.is_empty())
                .map(|kinds| self.auction_visit(kinds.len())),
        );
        tally.took_part = Some(kinds.iter().map(|kinds| !kinds.is_empty()).collect());
        Ok(())
    }

    /// Seconds one character spends at the Auction House buying this many kinds of item.
    fn auction_visit(&self, kinds: usize) -> f32 {
        self.model.auction_seconds + self.model.buy_seconds * kinds as f32
    }

    /// Everyone the trainer trains learns the spells for their level, up to the level it
    /// teaches to: a starting area's trainer teaches a level 16 hunter its spells up to 6.
    fn train(&self, state: &mut State, npc: NpcId, tally: &mut Tally) -> Result<(), StepError> {
        let trainer = self
            .world
            .data
            .npc(npc)
            .filter(|trainer| self.trains_here(trainer, self.faction()))
            .ok_or(StepError::NotTrainer(npc))?;
        let (position, _) = self
            .nearest(state, &trainer.spawns)
            .ok_or_else(|| StepError::Unreachable(trainer.name.clone()))?;
        self.go(state, position, tally)?;
        let trained: Vec<bool> = self
            .settings
            .members
            .iter()
            .map(|member| {
                trainer
                    .services
                    .contains(&Service::ClassTrainer(member.class))
            })
            .collect();
        let up_to = trainer.teaches_up_to();
        for (character, trains) in state.members.iter_mut().zip(&trained) {
            if *trains {
                character.trained_level = character.trained_level.max(character.level.min(up_to));
            }
        }
        let count = trained.iter().filter(|trains| **trains).count();
        state.time += self.each(count, self.model.train_seconds);
        tally.took_part = Some(trained);
        Ok(())
    }

    /// NPCs that could advance an unfinished objective of a quest in the log. Not one waiting
    /// for its steps: Mokk the Savage isn't there before Witch Doctor Unbagwa has the fangs.
    /// Nor one set aside ([`State::aside`]).
    fn wanted_npcs(&self, state: &State) -> BTreeSet<NpcId> {
        let mut wanted = BTreeSet::new();
        for (character, active) in state
            .members
            .iter()
            .flat_map(|character| character.log.iter().map(move |active| (character, active)))
            .filter(|(_, active)| !state.aside.contains(&active.id))
        {
            let Some(quest) = self.world.data.quest(active.id) else {
                continue;
            };
            if self.world.waits(&character.completed, active.id) {
                continue;
            }
            for (index, objective) in quest.objectives.iter().enumerate() {
                if self.left(character, active.id, index, objective) <= DONE_EPSILON {
                    continue;
                }
                match objective {
                    Objective::Kill { npc, .. } => {
                        wanted.insert(*npc);
                    }
                    Objective::KillAny { npcs, .. } => wanted.extend(npcs.iter().copied()),
                    Objective::Collect { item, .. } => {
                        if let Some(item) = self.world.data.item(*item) {
                            wanted.extend(item.sources.iter().filter_map(|source| match source {
                                ItemSource::Drop { npc, chance }
                                    if self.world.fair_drop(
                                        item.id,
                                        crate::world::expected_chance(&chance.value),
                                    ) =>
                                {
                                    Some(*npc)
                                }
                                _ => None,
                            }));
                        }
                    }
                    _ => {}
                }
            }
        }
        wanted
    }

    /// Unfinished objectives, anyone's, that killing this NPC advances. Items a vendor sells
    /// don't count: buying them is quicker than hoping for drops. Nor items it drops far
    /// more seldom than another kind ([`World::fair_drop`]).
    fn advanced_by(&self, state: &State, npc: NpcId) -> Vec<(QuestId, usize)> {
        let drops = self.world.npc_drops(npc);
        let mut advanced = Vec::new();
        for (character, active) in state
            .members
            .iter()
            .flat_map(|character| character.log.iter().map(move |active| (character, active)))
        {
            let Some(quest) = self.world.data.quest(active.id) else {
                continue;
            };
            if self.world.waits(&character.completed, active.id) {
                continue;
            }
            for (index, objective) in quest.objectives.iter().enumerate() {
                if self.left(character, active.id, index, objective) <= DONE_EPSILON {
                    continue;
                }
                let advances = match objective {
                    Objective::Kill { npc: target, .. } => *target == npc,
                    Objective::KillAny { npcs, .. } => npcs.contains(&npc),
                    Objective::Collect { item, .. } => {
                        let sold = self.world.data.item(*item).is_some_and(|item| {
                            item.sources
                                .iter()
                                .any(|source| matches!(source, ItemSource::Vendor { .. }))
                        });
                        !sold
                            && drops
                                .iter()
                                .any(|(drop, chance)| drop == item && *chance > 0.0)
                    }
                    _ => false,
                };
                if advances && !advanced.contains(&(active.id, index)) {
                    advanced.push((active.id, index));
                }
            }
        }
        advanced
    }

    /// The reachable position with the shortest travel time, and that time.
    fn nearest(&self, state: &State, positions: &[Position]) -> Option<(Position, f32)> {
        let network = self.network(state);
        positions
            .iter()
            .filter_map(|p| Some((*p, network.time(&state.position, p)?)))
            .min_by(|a, b| a.1.total_cmp(&b.1))
    }

    fn quest(&self, id: QuestId) -> Result<&'w Quest, StepError> {
        self.world.data.quest(id).ok_or(StepError::UnknownQuest(id))
    }

    /// Everyone who can takes the quest.
    fn accept(&self, state: &mut State, id: QuestId, tally: &mut Tally) -> Result<(), StepError> {
        let quest = self.can_accept(state, id)?;
        let takers: Vec<usize> = self
            .members(state)
            .enumerate()
            .filter(|(_, (member, character))| {
                self.member_can_accept(member, character, id).is_ok()
            })
            .map(|(index, _)| index)
            .collect();
        let givers = self.endpoint_positions(&quest.starts);
        if givers.is_empty() {
            // Started by an item: get it first (usually a drop), then use it where it is. One
            // kill mostly gives everyone who can take the quest one; otherwise the others need
            // one more each (`TimeModel::starter_for_all`). A sure drop, a named mob's, drops
            // for everyone (the player: "All of those quest items have 100% and drop for
            // everyone in the party").
            let item = quest
                .starts
                .iter()
                .find_map(|start| match start {
                    Endpoint::Item(item) => self.world.data.item(*item),
                    _ => None,
                })
                .ok_or_else(|| StepError::Unreachable(quest.name.clone()))?;
            //
            // Looted already (a named mob killed for another quest: the player: "I got this
            // when killing the mob for "The Broodmother", the guide doesn't care about it"):
            // used where the group is.
            let in_bags = takers
                .iter()
                .all(|index| state.members[*index].held.contains(&item.id));
            if in_bags {
                tally.from_bags.push(item.id);
            } else {
                let for_all = if sure_drop(item) {
                    1.0
                } else {
                    self.model.starter_for_all
                };
                let amount = 1.0 + takers.len().saturating_sub(1) as f32 * (1.0 - for_all);
                self.obtain(state, item, amount, takers.len(), tally)?;
            }
            for index in &takers {
                state.members[*index].held.remove(&item.id);
            }
        } else {
            let (position, _) = self
                .nearest(state, &givers)
                .ok_or_else(|| StepError::Unreachable(quest.name.clone()))?;
            self.go(state, position, tally)?;
        }
        state.time += self.each(takers.len(), self.model.accept_seconds);
        tally.took_part = Some(
            (0..state.members.len())
                .map(|index| takers.contains(&index))
                .collect(),
        );
        // Taken from an item it also asks for (Mirage Mirror: "Find someone in the Badlands that
        // would be interested in this discovery"): each taker holds one already.
        let held = givers.is_empty().then(|| {
            quest.starts.iter().find_map(|start| match start {
                Endpoint::Item(item) => Some(*item),
                _ => None,
            })
        });
        let held = held.flatten();
        for index in takers {
            let progress = quest
                .objectives
                .iter()
                .map(|objective| match objective {
                    Objective::Collect { item, count } if Some(*item) == held => {
                        f32::from(count.value).min(1.0)
                    }
                    _ => 0.0,
                })
                .collect();
            state.members[index].log.push(ActiveQuest {
                id,
                accepted_at: state.time,
                finished: false,
                found: false,
                progress,
            });
        }
        Ok(())
    }

    /// Whether someone in the group can accept the quest in this state (ignoring travel), or
    /// else why the main character can't.
    pub fn can_accept(&self, state: &State, id: QuestId) -> Result<&'w Quest, StepError> {
        let mut why = None;
        for (member, character) in self.members(state) {
            match self.member_can_accept(member, character, id) {
                Ok(quest) => return Ok(quest),
                Err(error) => {
                    why.get_or_insert(error);
                }
            }
        }
        Err(why.unwrap_or(StepError::UnknownQuest(id)))
    }

    /// Whether the character at `index` can accept the quest in this state (ignoring travel).
    pub fn can_accept_for(&self, state: &State, index: usize, id: QuestId) -> bool {
        match (self.settings.members.get(index), state.members.get(index)) {
            (Some(member), Some(character)) => {
                self.member_can_accept(member, character, id).is_ok()
            }
            _ => false,
        }
    }

    /// Whether the class trainer `npc` trains the character at `index`.
    pub fn trains(&self, npc: NpcId, index: usize) -> bool {
        match (self.world.data.npc(npc), self.settings.members.get(index)) {
            (Some(trainer), Some(member)) => {
                trainer.serves(self.faction())
                    && trainer
                        .services
                        .contains(&Service::ClassTrainer(member.class))
            }
            _ => false,
        }
    }

    /// The group meets where the settings start: each character as its own route left it
    /// (`ends`, a state per character, alone or the main of its group), with the clock at 0.
    /// The way there isn't counted: the player brings the others along.
    pub fn meet(&self, ends: &[State]) -> State {
        let members = self
            .settings
            .members
            .iter()
            .zip(ends)
            .map(|(_, end)| {
                let mut character = end.main().clone();
                // Their own clocks: what was left of a cooldown or a quest timer is left now.
                character.hearth_ready_at -= end.time;
                for active in &mut character.log {
                    active.accepted_at -= end.time;
                }
                for spoiling in character.spoiling.values_mut() {
                    spoiling.since -= end.time;
                    spoiling.noted -= end.time;
                }
                character
            })
            .collect::<Vec<_>>();
        let fresh = self.start();
        State {
            time: 0.0,
            position: self.settings.start,
            cleared: Vec::new(),
            away: None,
            aside: BTreeSet::new(),
            // Anyone without a route of their own starts fresh.
            members: members
                .into_iter()
                .chain(fresh.members.into_iter().skip(ends.len()))
                .collect(),
        }
    }

    /// Whether this character can accept the quest (ignoring travel): not done or active, room
    /// in the log, level, race and class, prerequisites, exclusions.
    fn member_can_accept(
        &self,
        member: &Member,
        character: &MemberState,
        id: QuestId,
    ) -> Result<&'w Quest, StepError> {
        let quest = self.quest(id)?;
        if character.completed.contains(&id) {
            return Err(StepError::AlreadyDone(id));
        }
        if character.has(id) {
            return Err(StepError::AlreadyActive(id));
        }
        if quest.has_tag(model::QuestTag::UnknownWork) {
            return Err(StepError::UnknownWork(id));
        }
        if character.log.len() >= QUEST_LOG_SIZE {
            return Err(StepError::LogFull);
        }
        if character.level < quest.min_level {
            return Err(StepError::LevelTooLow {
                quest: id,
                needed: quest.min_level,
            });
        }
        if !quest.requirements.allows(member.race, member.class) {
            return Err(StepError::NotAllowed(id));
        }
        if let Some(skill) = &quest.requirements.skill {
            return Err(StepError::MissingProfession {
                quest: id,
                skill: skill.skill,
            });
        }
        if let Some(faction) = standing_short(&quest.requirements, character) {
            return Err(StepError::Standing { quest: id, faction });
        }
        let prerequisites = &quest.prerequisites;
        if let Some(&missing) = prerequisites
            .all_of
            .iter()
            .find(|quest| !character.completed.contains(quest))
        {
            return Err(StepError::MissingPrerequisite { quest: id, missing });
        }
        if !prerequisites.any_of.is_empty()
            && !prerequisites
                .any_of
                .iter()
                .any(|quest| character.completed.contains(quest))
        {
            return Err(StepError::MissingPrerequisite {
                quest: id,
                missing: prerequisites.any_of[0],
            });
        }
        if let Some(&by) = prerequisites
            .exclusive_with
            .iter()
            .find(|other| character.completed.contains(other) || character.has(**other))
        {
            return Err(StepError::Excluded { quest: id, by });
        }
        if let Some(parent) = quest.parent
            && !character.has(parent)
        {
            return Err(StepError::ParentNotActive { quest: id, parent });
        }
        Ok(quest)
    }

    /// The steps of a quest ([`model::Quest::parent`]) someone who has it hasn't handed in yet,
    /// in id order: its work waits for them.
    pub fn pending_steps(&self, state: &State, id: QuestId) -> Vec<QuestId> {
        self.world
            .children(id)
            .iter()
            .copied()
            .filter(|child| {
                state
                    .members
                    .iter()
                    .any(|character| character.has(id) && !character.completed.contains(child))
            })
            .collect()
    }

    /// Whether someone has the quest in their log, and everyone who has it has done all its
    /// objectives.
    pub fn is_complete(&self, state: &State, id: QuestId) -> bool {
        let mut holders = state
            .members
            .iter()
            .filter(|character| character.has(id))
            .peekable();
        holders.peek().is_some() && holders.all(|character| self.member_complete(character, id))
    }

    /// Whether every objective of a quest in this character's log is done, and its steps
    /// handed in.
    fn member_complete(&self, character: &MemberState, id: QuestId) -> bool {
        let (Some(quest), Some(active)) = (self.world.data.quest(id), character.active(id)) else {
            return false;
        };
        if self.world.waits(&character.completed, id) {
            return false;
        }
        if quest.has_tag(model::QuestTag::UnknownWork) {
            return active.finished;
        }
        // A standing to reach before handing it in: the game says when it is (a snapshot's
        // log), or the standing shows it.
        if let Some(need) = &quest.requirements.reach_standing
            && !active.finished
            && character.standing(need.faction) < need.value as f32
        {
            return false;
        }
        quest
            .objectives
            .iter()
            .zip(&active.progress)
            .all(|(objective, progress)| *progress >= f32::from(objective.count()) - DONE_EPSILON)
    }

    /// XP per second for each character from grinding same-level normal mobs, everyone at
    /// `level`: the baseline a quest has to beat.
    pub fn grind_rate(&self, level: u8) -> f32 {
        let size = self.size();
        let xp = xp::group_share(
            xp::mob_xp(level, level, false),
            size,
            level,
            u32::from(level) * u32::from(size),
        );
        let alone = self.settings.members.iter().map(|member| {
            self.model
                .kill_time(member.class, level, f32::from(level), false)
        });
        let seconds = self.model.group_kill_time(alone)
            + GRIND_SPACING * self.model.travel.winding / self.model.travel.run_speed;
        xp as f32 / seconds
    }

    pub fn world(&self) -> &'w World<'w> {
        self.world
    }

    pub fn settings(&self) -> &Settings {
        &self.settings
    }

    pub fn model(&self) -> &TimeModel {
        &self.model
    }

    /// The fastest route from the current position, with its legs.
    pub fn route(&self, state: &State, to: &Position) -> Option<travel::Route> {
        self.network(state).route(&state.position, to)
    }

    /// Travel time between two points, with the character's current mount.
    pub fn travel_time(&self, state: &State, from: &Position, to: &Position) -> Option<f32> {
        self.network(state).time(from, to)
    }

    fn endpoint_positions(&self, endpoints: &[Endpoint]) -> Vec<Position> {
        endpoints
            .iter()
            .flat_map(|endpoint| {
                self.world
                    .data
                    .endpoint_positions(*endpoint)
                    .iter()
                    .copied()
            })
            .collect()
    }

    /// The group works the quest's objectives until everyone who has it is done.
    /// Do a quest's objectives still to do: all of them, or of `only` (indices into its
    /// objectives), the rest left as they are.
    fn complete(
        &self,
        state: &mut State,
        id: QuestId,
        only: Option<&[usize]>,
        tally: &mut Tally,
    ) -> Result<(), StepError> {
        let quest = self.quest(id)?;
        if !state.members.iter().any(|character| character.has(id)) {
            return Err(StepError::NotActive(id));
        }
        if quest.has_tag(model::QuestTag::UnknownWork) {
            return Err(StepError::UnknownWork(id));
        }
        if let Some(&step) = self.pending_steps(state, id).first() {
            return Err(StepError::StepPending { quest: id, step });
        }
        // A standing to reach before the hand-in isn't the quest's work: it is never earned
        // for a quest (see `StepError::Standing`). Magram Alliance, taken before the planner
        // knew, was done over and over, each time doing nothing (the player's two characters
        // had it in their logs: "Something is very wrong").
        if let Some(need) = quest.requirements.reach_standing.filter(|need| {
            state.members.iter().any(|character| {
                character.active(id).is_some_and(|active| !active.finished)
                    && character.standing(need.faction) < need.value as f32
            })
        }) {
            return Err(StepError::Standing {
                quest: id,
                faction: need.faction,
            });
        }
        tally.took_part = Some(state.members.iter().map(|c| c.has(id)).collect());
        let pending: Vec<usize> = quest
            .objectives
            .iter()
            .enumerate()
            .filter(|(index, objective)| {
                only.is_none_or(|only| only.contains(index))
                    && self.remaining(state, id, *index, objective) > DONE_EPSILON
            })
            .map(|(index, _)| index)
            .collect();
        // People to talk to (Touring the Grounds' four, around the Bulwark) and spots to reach
        // (Valuable Vantages' peaks): nearest first.
        // What the work needs first, before any of it: The Sacred Flame's Etched Phial, from
        // the Raynewood dryads, before the moonwell fills it (the player: "This one requires a
        // drop before you can fill it").
        if !pending.is_empty() {
            self.get_needs(state, id, &quest.needs, tally)?;
            if !tally.spots.is_empty() {
                tally.did(None, state.position);
            }
        }
        let order: Vec<usize> = match visit_order(self.world.data, quest, state.position, &pending)
        {
            Some(visits) => visits.into_iter().map(|(index, _)| index).collect(),
            None => self.auction_first(state, quest, pending),
        };
        for index in order {
            let objective = &quest.objectives[index];
            let remaining = self.remaining(state, id, index, objective);
            if remaining <= DONE_EPSILON {
                continue;
            }
            self.work(state, id, index, objective, remaining, tally)?;
            // The expected work is done; close any rounding gap so the objective counts as
            // complete.
            self.finish_objective(state, id, index, objective);
            tally.did(Some(index), state.position);
        }
        if only.is_none() {
            for (index, objective) in quest.objectives.iter().enumerate() {
                if tally.work.iter().all(|work| work.objective != Some(index))
                    && let Some(spare) = self.spare_work(state, index, objective, &tally.work)
                {
                    tally.work.push(spare);
                }
            }
        }
        let complete = self.is_complete(state, id);
        // Done for everyone who has it, or the step fails: one that left it undone would be
        // taken again and again. Some of the objectives may leave the rest.
        if !complete && only.is_none() {
            return Err(StepError::ObjectivesIncomplete(id));
        }
        // The work used them up (the phial is filled).
        if complete {
            for character in &mut state.members {
                if character.has(id) {
                    for item in &quest.needs {
                        character.held.remove(item);
                    }
                }
            }
        }
        Ok(())
    }

    /// Where to finish an objective the step found done ([`ObjectiveWork::spare`]), should the
    /// kills counted on come short: on ground the step worked (`worked`) where its mobs or
    /// objects are, else at their camp nearest to where the work ended, bigger ones first as
    /// for any work ([`best_hotspot_by`]). Weighed as the crow flies, and the first of the
    /// best [`SPARE_TRIES`] that can be reached. `None` for one that isn't done by kills or
    /// uses, or only inside a dungeon.
    fn spare_work(
        &self,
        state: &State,
        index: usize,
        objective: &Objective,
        worked: &[ObjectiveWork],
    ) -> Option<ObjectiveWork> {
        let mut camps: Vec<(Hotspot, Vec<NpcId>)> = Vec::new();
        let mut add = |spot: &Hotspot, mobs: Vec<NpcId>| {
            if camps.iter().all(|(seen, _)| seen.center != spot.center) {
                camps.push((*spot, mobs));
            }
        };
        let of_npc = |npc: NpcId, add: &mut dyn FnMut(&Hotspot, Vec<NpcId>)| {
            if !self.world.only_inside(npc) {
                for spot in self.world.npc_hotspots(npc) {
                    add(spot, vec![npc]);
                }
            }
        };
        match objective {
            Objective::Kill { npc, .. } | Objective::UseOn { npc, .. } => of_npc(*npc, &mut add),
            Objective::KillAny { npcs, .. } => {
                for npc in npcs {
                    of_npc(*npc, &mut add);
                }
            }
            Objective::Interact { object, .. } => {
                for spot in self.world.object_hotspots(*object) {
                    add(spot, Vec::new());
                }
            }
            Objective::Collect { item, .. } => {
                let item = self.world.data.item(*item)?;
                let limit = self.farm_limit(state, item);
                let within = |npc: NpcId| {
                    let data = self.world.data.npc(npc);
                    data.is_some_and(|data| data.level.max <= limit)
                };
                for source in &item.sources {
                    match source {
                        ItemSource::Drop { npc, chance }
                            if within(*npc)
                                && self.world.fair_drop(
                                    item.id,
                                    crate::world::expected_chance(&chance.value),
                                ) =>
                        {
                            match self.world.item_camps(item.id, *npc) {
                                Some(camps) if !self.world.only_inside(*npc) => {
                                    let camps = camps.keeping(within);
                                    for (spot, kinds) in camps.spots.iter().zip(&camps.kinds) {
                                        let mut kinds = kinds.clone();
                                        kinds.sort_by_key(|&(npc, count, _)| (Reverse(count), npc));
                                        add(spot, kinds.iter().map(|(npc, ..)| *npc).collect());
                                    }
                                }
                                _ => of_npc(*npc, &mut add),
                            }
                        }
                        ItemSource::Object { object, .. } => {
                            for spot in self.world.object_hotspots(*object) {
                                add(spot, Vec::new());
                            }
                        }
                        _ => {}
                    }
                }
            }
            Objective::Explore { .. }
            | Objective::Escort { .. }
            | Objective::Talk { .. }
            | Objective::Cast { .. } => return None,
        }
        let area = |spot: &Hotspot| WorkArea {
            center: spot.center,
            radius: spot.radius,
        };
        let here = camps.iter().find(|(spot, _)| {
            worked
                .iter()
                .flat_map(|work| &work.areas)
                .any(|ground| ground.shares_ground(&area(spot)))
        });
        if let Some((spot, mobs)) = here {
            return Some(ObjectiveWork {
                objective: Some(index),
                spots: Vec::new(),
                areas: vec![area(spot)],
                spare: true,
                mobs: mobs.clone(),
            });
        }
        let network = self.network(state);
        let needed = f32::from(objective.count());
        for _ in 0..SPARE_TRIES {
            let spots: Vec<Hotspot> = camps.iter().map(|(spot, _)| *spot).collect();
            let (best, _) = best_hotspot_by(&state.position, &spots, needed, |from, to| {
                self.crow_seconds(state, from, to)
            })?;
            let at = spots.iter().position(|spot| spot.center == best.center)?;
            let (spot, mobs) = camps.swap_remove(at);
            if network.time(&state.position, &spot.at).is_some() {
                return Some(ObjectiveWork {
                    objective: Some(index),
                    spots: vec![spot.at],
                    areas: vec![area(&spot)],
                    spare: true,
                    mobs,
                });
            }
        }
        None
    }

    /// A quest's objectives left to do, those only the Auction House has either first, on the
    /// way out, or last, on the way back to hand it in: whichever end is nearer one. The Jade
    /// for Items of Power isn't bought half way through the work in Arathi.
    fn auction_first(&self, state: &State, quest: &Quest, pending: Vec<usize>) -> Vec<usize> {
        if self.settings.auction_house == AuctionHouse::Never {
            return pending;
        }
        let (bought, mut rest): (Vec<usize>, Vec<usize>) = pending.into_iter().partition(|index| {
            matches!(&quest.objectives[*index], Objective::Collect { item, .. }
            if self.world.data.item(*item).is_some_and(|item| {
                self.auctioned(item) && !item.obtainable()
            }))
        });
        if bought.is_empty() || rest.is_empty() {
            rest.extend(bought);
            return rest;
        }
        let houses = self.auction_houses();
        let nearest = |from: &Position| {
            houses
                .iter()
                .filter_map(|house| house.distance(from))
                .fold(f32::INFINITY, f32::min)
        };
        let back = self
            .endpoint_positions(&quest.ends)
            .iter()
            .map(nearest)
            .fold(f32::INFINITY, f32::min);
        if nearest(&state.position) <= back {
            bought.into_iter().chain(rest).collect()
        } else {
            rest.extend(bought);
            rest
        }
    }

    /// Get the items a quest's work needs first ([`model::Quest::needs`]): one each for those
    /// taking part who haven't one, from its quickest source, kept in the bags until the work
    /// uses them.
    fn get_needs(
        &self,
        state: &mut State,
        id: QuestId,
        needs: &[ItemId],
        tally: &mut Tally,
    ) -> Result<(), StepError> {
        for &need in needs {
            let lacking: Vec<usize> = state
                .members
                .iter()
                .enumerate()
                .filter(|(_, character)| character.has(id) && !character.held.contains(&need))
                .map(|(index, _)| index)
                .collect();
            if lacking.is_empty() {
                continue;
            }
            let item = self
                .world
                .data
                .item(need)
                .ok_or_else(|| StepError::Unreachable(need.to_string()))?;
            self.obtain(state, item, lacking.len() as f32, lacking.len(), tally)?;
            for index in lacking {
                state.members[index].held.insert(need);
            }
        }
        Ok(())
    }

    /// What the group still has to do for an objective. Everyone needs their own items, uses
    /// of objects and uses on creatures, so those add up; kill credit is shared, exploring a
    /// place counts for everyone there, and an item a quest needs one of drops for everyone
    /// who needs it ([`shared_item`]), so of the rest it is the most anyone still needs.
    fn remaining(&self, state: &State, id: QuestId, index: usize, objective: &Objective) -> f32 {
        let left = state
            .members
            .iter()
            .map(|character| self.left(character, id, index, objective));
        match objective {
            Objective::Collect { .. } if shared_item(objective) => left.fold(0.0, f32::max),
            Objective::Collect { .. } | Objective::Interact { .. } | Objective::UseOn { .. } => {
                left.sum()
            }
            _ => left.fold(0.0, f32::max),
        }
    }

    /// How many characters still have this objective to do.
    fn needing(&self, state: &State, id: QuestId, index: usize, objective: &Objective) -> usize {
        state
            .members
            .iter()
            .filter(|character| self.left(character, id, index, objective) > DONE_EPSILON)
            .count()
    }

    /// What this character still has to do for an objective (0 without the quest).
    fn left(
        &self,
        character: &MemberState,
        id: QuestId,
        index: usize,
        objective: &Objective,
    ) -> f32 {
        character.active(id).map_or(0.0, |active| {
            f32::from(objective.count()) - active.progress.get(index).copied().unwrap_or(0.0)
        })
    }

    /// Mark the objective done for everyone who has the quest.
    fn finish_objective(
        &self,
        state: &mut State,
        id: QuestId,
        index: usize,
        objective: &Objective,
    ) {
        for character in &mut state.members {
            let left = self.left(character, id, index, objective);
            if left > 0.0 {
                add_progress(character, id, index, left);
            }
        }
    }

    fn work(
        &self,
        state: &mut State,
        id: QuestId,
        index: usize,
        objective: &Objective,
        remaining: f32,
        tally: &mut Tally,
    ) -> Result<(), StepError> {
        let outer = tally.busy.replace((id, index));
        let result = self.work_on(state, id, index, objective, remaining, tally);
        tally.busy = outer;
        result
    }

    fn work_on(
        &self,
        state: &mut State,
        id: QuestId,
        index: usize,
        objective: &Objective,
        remaining: f32,
        tally: &mut Tally,
    ) -> Result<(), StepError> {
        match objective {
            Objective::Kill { npc, .. } => self.kill(state, *npc, remaining, tally),
            Objective::KillAny { npcs, .. } => {
                let npc = npcs
                    .iter()
                    .copied()
                    .map(|npc| (npc, self.kill_estimate(state, npc, remaining)))
                    .min_by(|a, b| a.1.total_cmp(&b.1))
                    .map(|(npc, _)| npc)
                    .ok_or_else(|| StepError::Unreachable(format!("objective {index} of {id}")))?;
                self.kill(state, npc, remaining, tally)
            }
            Objective::Collect { item, .. } => {
                let item = self
                    .world
                    .data
                    .item(*item)
                    .ok_or_else(|| StepError::Unreachable(item.to_string()))?;
                let buyers = self.needing(state, id, index, objective);
                self.obtain(state, item, remaining, buyers, tally)
            }
            Objective::Interact { object, .. } => self.use_object(state, *object, remaining, tally),
            Objective::UseOn { npc, .. } => {
                self.use_on(state, *npc, remaining, tally)?;
                self.finish_objective(state, id, index, objective);
                Ok(())
            }
            Objective::Explore {
                position,
                radius,
                item,
            } => {
                self.go(state, *position, tally)?;
                // Using the quest's item there (placing a vial), like using one on a creature.
                if item.is_some() {
                    state.time += self.model.use_on_seconds;
                }
                tally.cover(WorkArea {
                    center: *position,
                    radius: *radius,
                });
                self.finish_objective(state, id, index, objective);
                Ok(())
            }
            Objective::Escort { to, radius, .. } => {
                // To where they start (the quest giver's spot nearest the end), wait for them to
                // be free, then their walk at their pace and their script. Everyone in the group
                // escorts together.
                let quest = self.quest(id)?;
                let start = self
                    .endpoint_positions(&quest.starts)
                    .into_iter()
                    .filter_map(|from| Some((from.distance(to)?, from)))
                    .min_by(|a, b| a.0.total_cmp(&b.0))
                    .map(|(_, from)| from);
                if let Some(start) = start {
                    self.go(state, start, tally)?;
                }
                let (length, waiting) = self
                    .network(state)
                    .run_way(&state.position, to)
                    .ok_or_else(|| StepError::Unreachable(format!("{to:?}")))?;
                state.time += self.model.escort_wait_seconds
                    + length / self.model.escort_speed.max(0.1)
                    + waiting
                    + self.model.escort_script_seconds;
                state.position = *to;
                tally.trail.push((tally.rides.len() as u32, *to));
                tally.cover(WorkArea {
                    center: *to,
                    radius: *radius,
                });
                self.finish_objective(state, id, index, objective);
                Ok(())
            }
            Objective::Talk { npc } => {
                // Someone found only inside a dungeon is talked to on a run.
                if self.world.only_inside(*npc) {
                    return Err(StepError::Unreachable(npc.to_string()));
                }
                let spawns = self.world.data.npc(*npc).map(|npc| npc.spawns.clone());
                let (position, _) = spawns
                    .and_then(|spawns| self.nearest(state, &spawns))
                    .ok_or_else(|| StepError::Unreachable(npc.to_string()))?;
                self.go(state, position, tally)?;
                let talkers = self.needing(state, id, index, objective);
                state.time += self.each(talkers, self.model.accept_seconds);
                self.finish_objective(state, id, index, objective);
                Ok(())
            }
            Objective::Cast { .. } => {
                // Right where the group is: each casts, with the global cooldown.
                let casters = self.needing(state, id, index, objective);
                state.time += self.each(casters, self.model.cast_seconds);
                self.finish_objective(state, id, index, objective);
                Ok(())
            }
        }
    }

    /// The highest a kind of mob may be (its top level) to be farmed for an item's drops: a
    /// few levels above the group's lowest character ([`FARM_LEVELS_ABOVE`]), or as high as
    /// its easiest dropper when that is higher.
    fn farm_limit(&self, state: &State, item: &model::Item) -> u8 {
        let lowest = state
            .members
            .iter()
            .map(|character| character.level)
            .min()
            .unwrap_or(1);
        let easiest = item
            .sources
            .iter()
            .filter_map(|source| match source {
                ItemSource::Drop { npc, .. } => {
                    self.world.data.npc(*npc).map(|data| data.level.max)
                }
                _ => None,
            })
            .min()
            .unwrap_or(0);
        lowest.saturating_add(FARM_LEVELS_ABOVE).max(easiest)
    }

    /// Get `amount` of an item (expected, for the whole group) from its quickest source: kills
    /// for a drop (with the other kinds dropping it at the same camps), uses for an object, or
    /// a trip to a vendor or the Auction House ([`Simulator::auctioned`]), where each of the
    /// `buyers` buys their own. Kills and uses credit every active quest as usual.
    fn obtain(
        &self,
        state: &mut State,
        item: &model::Item,
        amount: f32,
        buyers: usize,
        tally: &mut Tally,
    ) -> Result<(), StepError> {
        let buying = self.each(buyers, self.model.buy_seconds);
        let bidding = self.each(buyers, self.auction_visit(1));
        let houses = if self.auctioned(item) {
            self.auction_houses()
        } else {
            Vec::new()
        };
        // Kinds far above the group aren't farmed while one nearer its level drops it too
        // ([`FARM_LEVELS_ABOVE`]); when nothing within that can be reached, any kind is.
        let within = |npc: NpcId, limit: Option<u8>| {
            limit.is_none_or(|limit| {
                self.world
                    .data
                    .npc(npc)
                    .is_none_or(|data| data.level.max <= limit)
            })
        };
        let camps_for = |npc: NpcId, limit: Option<u8>| {
            self.world
                .item_camps(item.id, npc)
                .map(|camps| match limit {
                    Some(_) => Cow::Owned(camps.keeping(|kind| within(kind, limit))),
                    None => Cow::Borrowed(camps),
                })
        };
        // Each source on its own; take the one expected to be quickest. A dropper whose camps
        // other kinds dropping it share is worked with them.
        let mut chosen: Option<(&ItemSource, Option<u8>)> = None;
        for limit in [Some(self.farm_limit(state, item)), None] {
            let mut best: Option<(f32, &ItemSource)> = None;
            for source in &item.sources {
                let cost = match source {
                    ItemSource::Drop { npc, .. } if !within(*npc, limit) => f32::INFINITY,
                    ItemSource::Drop { chance, .. }
                        if !self
                            .world
                            .fair_drop(item.id, crate::world::expected_chance(&chance.value)) =>
                    {
                        f32::INFINITY
                    }
                    ItemSource::Drop { npc, chance } => match camps_for(*npc, limit) {
                        Some(camps) => self.farm_estimate(state, &camps, amount),
                        None => {
                            let kills = amount / crate::world::expected_chance(&chance.value);
                            self.kill_estimate(state, *npc, kills)
                        }
                    },
                    ItemSource::Object { object, chance } => {
                        let uses = amount / crate::world::expected_chance(&chance.value);
                        self.use_estimate(state, *object, uses)
                    }
                    ItemSource::Vendor { npc } => self
                        .world
                        .data
                        .npc(*npc)
                        .and_then(|npc| self.nearest(state, &npc.spawns))
                        .map_or(f32::INFINITY, |(_, seconds)| seconds + buying),
                    // There and back: a city isn't where the work goes on, as a camp is.
                    ItemSource::Auction { .. } => {
                        self.nearest(state, &houses)
                            .map_or(f32::INFINITY, |(house, seconds)| {
                                let back = self.network(state).time(&house, &state.position);
                                seconds + bidding + back.unwrap_or(seconds)
                            })
                    }
                    // Can't be farmed: never a way to get one.
                    ItemSource::WorldDrop { .. } => f32::INFINITY,
                };
                if cost.is_finite() && best.is_none_or(|(current, _)| cost < current) {
                    best = Some((cost, source));
                }
            }
            if let Some((_, source)) = best {
                chosen = Some((source, limit));
                break;
            }
        }
        let (source, limit) = chosen.ok_or_else(|| StepError::Unreachable(item.name.clone()))?;
        match source {
            ItemSource::Drop { npc, chance } => match camps_for(*npc, limit) {
                Some(camps) => self.farm(state, &camps, amount, &item.name, tally),
                None => {
                    let kills = amount / crate::world::expected_chance(&chance.value);
                    self.kill(state, *npc, kills, tally)
                }
            },
            ItemSource::Object { object, chance } => {
                let uses = amount / crate::world::expected_chance(&chance.value);
                self.use_object(state, *object, uses, tally)
            }
            ItemSource::Vendor { npc } => {
                let spawns = self.world.data.npc(*npc).map(|npc| npc.spawns.clone());
                let (position, _) = spawns
                    .and_then(|spawns| self.nearest(state, &spawns))
                    .ok_or_else(|| StepError::Unreachable(npc.to_string()))?;
                self.go(state, position, tally)?;
                state.time += buying;
                Ok(())
            }
            ItemSource::Auction { .. } => {
                let (position, _) = self
                    .nearest(state, &houses)
                    .ok_or_else(|| StepError::Unreachable(item.name.clone()))?;
                self.go(state, position, tally)?;
                state.time += bidding;
                tally.buy(item.id, amount.max(buyers as f32));
                Ok(())
            }
            ItemSource::WorldDrop { .. } => Err(StepError::Unreachable(item.name.clone())),
        }
    }

    /// Prefers big hotspots: travel time minus a minute per spawn beyond the first, so a
    /// nearby single spawn doesn't win over a camp a little further away. Only spawns there
    /// is work for count (and at most 10): one kill doesn't send you to a far camp.
    fn best_hotspot(
        &self,
        state: &State,
        hotspots: &[Hotspot],
        needed: f32,
    ) -> Option<(Hotspot, f32)> {
        let network = self.network(state);
        best_hotspot_by(&state.position, hotspots, needed, |from, to| {
            network.time(from, to)
        })
    }

    /// Where to do `amount` kills or uses (or get drops) at these hotspots, starting at the
    /// best one. Clear a camp, then walk to the nearest camp not visited yet when that costs
    /// less per unit than waiting for respawns at the biggest camp visited so far; otherwise
    /// wait there. Spread-out mobs and objects mean roaming, not waiting. `alive` gives what a
    /// camp holds now: its spawns that are up, or the drops they carry; `full` what it holds
    /// with every spawn up, the pace its respawns come back at.
    fn camp_plan(
        &self,
        state: &State,
        spots: &[Hotspot],
        amount: f32,
        respawn: f32,
        alive: impl Fn(&Hotspot) -> f32,
        full: impl Fn(&Hotspot) -> f32,
    ) -> Option<CampPlan> {
        let network = self.network(state);
        camp_plan_by(
            &state.position,
            spots,
            amount,
            respawn,
            alive,
            full,
            |from, to| network.time(from, to),
        )
    }

    /// Seconds from one place to another as the crow flies, at the group's running (or
    /// riding) speed and the usual winding: a quick stand-in for the travel network where
    /// many places are weighed against each other. `None` between maps.
    fn crow_seconds(&self, state: &State, from: &Position, to: &Position) -> Option<f32> {
        let travel = &self.model.travel;
        let speed = travel.run_speed
            * if self.riding(state) {
                1.0 + travel.mount_bonus
            } else {
                1.0
            };
        Some(from.distance(to)? * travel.winding / speed)
    }
}

/// [`Simulator::best_hotspot`] from `at`, with `time` the seconds between two places.
fn best_hotspot_by(
    at: &Position,
    hotspots: &[Hotspot],
    needed: f32,
    time: impl Fn(&Position, &Position) -> Option<f32>,
) -> Option<(Hotspot, f32)> {
    let useful = (needed.max(1.0).ceil() as u16).saturating_sub(1).min(10);
    hotspots
        .iter()
        .filter_map(|spot| Some((*spot, time(at, &spot.at)?)))
        .min_by(|a, b| {
            let score = |(spot, seconds): &(Hotspot, f32)| {
                seconds - 60.0 * f32::from(spot.count.saturating_sub(1).min(useful))
            };
            score(a).total_cmp(&score(b))
        })
}

/// [`Simulator::camp_plan`] from `at`, with `time` the seconds between two places.
fn camp_plan_by(
    at: &Position,
    spots: &[Hotspot],
    amount: f32,
    respawn: f32,
    alive: impl Fn(&Hotspot) -> f32,
    full: impl Fn(&Hotspot) -> f32,
    time: impl Fn(&Position, &Position) -> Option<f32>,
) -> Option<CampPlan> {
    let (first, to_first) = best_hotspot_by(at, spots, amount, &time)?;
    let size = |spot: &Hotspot| alive(spot).max(f32::EPSILON);
    // Waiting, a camp's spawns all come back once a respawn: one just cleared is as good to
    // wait at as one untouched.
    let capacity = |spot: &Hotspot| full(spot).max(size(spot));
    let mut plan = CampPlan {
        visits: Vec::new(),
        wait: None,
        travel: to_first,
    };
    let mut current = first;
    let mut biggest = first;
    let mut remaining = amount;
    loop {
        let here = remaining.min(size(&current));
        plan.visits.push((current, here));
        remaining -= here;
        if remaining <= DONE_EPSILON {
            return Some(plan);
        }
        if capacity(&current) > capacity(&biggest) {
            biggest = current;
        }
        let waiting = respawn / capacity(&biggest);
        let next = spots
            .iter()
            .filter(|other| {
                !plan
                    .visits
                    .iter()
                    .any(|(seen, _)| seen.center == other.center)
            })
            .filter_map(|other| Some((*other, time(&current.at, &other.at)?)))
            .min_by(|a, b| a.1.total_cmp(&b.1));
        match next {
            Some((next, travel)) if travel / size(&next).min(remaining) < waiting => {
                plan.travel += travel;
                current = next;
            }
            _ => {
                // Kills beyond the camps are limited by respawns: wait at the biggest.
                let back = if biggest.center == current.center {
                    Some(0.0)
                } else {
                    time(&current.at, &biggest.at)
                };
                let (spot, back) = match back {
                    Some(back) => (biggest, back),
                    None => (current, 0.0),
                };
                plan.travel += back;
                plan.wait = Some((spot, remaining, respawn / capacity(&spot)));
                return Some(plan);
            }
        }
    }
}

impl<'w> Simulator<'w> {
    /// Expected seconds for a camp plan, with `per_unit` seconds per kill or use at a spot.
    fn plan_seconds(plan: &CampPlan, per_unit: impl Fn(&Hotspot) -> f32) -> f32 {
        let working: f32 = plan
            .visits
            .iter()
            .map(|(spot, units)| units * per_unit(spot))
            .sum();
        let waiting = plan.wait.map_or(0.0, |(spot, units, wait)| {
            (units * per_unit(&spot)).max(units * wait)
        });
        plan.travel + working + waiting
    }

    /// Seconds to walk from one spawn to the next inside a hotspot.
    fn walk(&self, spot: &Hotspot) -> f32 {
        spot.spacing * self.model.travel.winding / self.model.travel.run_speed
    }

    /// Expected fighting seconds per kill of this NPC for the group at its levels, without
    /// walking.
    fn fight_seconds(&self, state: &State, npc: &Npc) -> f32 {
        let mob_level = (f32::from(npc.level.min) + f32::from(npc.level.max)) / 2.0;
        let elite = npc.rank.is_elite();
        let alone = self.members(state).map(|(member, character)| {
            self.model
                .kill_time(member.class, character.level, mob_level, elite)
                * self.model.untrained_factor(self.ranks_due(character))
        });
        self.model.group_kill_time(alone) * self.npc_factor(npc.id)
    }

    /// Class spell ranks a character has reached but not trained.
    pub fn ranks_due(&self, character: &MemberState) -> u8 {
        self.model
            .ranks_due(character.level, character.trained_level)
    }

    /// Class spell ranks the trainer `npc` would teach the character at `index` now: those
    /// due, up to the level it teaches to (the starting areas' trainers stop at 6). 0 when it
    /// doesn't train the character's class.
    pub fn ranks_taught(&self, state: &State, npc: NpcId, index: usize) -> u8 {
        match (self.world.data.npc(npc), state.members.get(index)) {
            (Some(trainer), Some(character)) if self.trains(npc, index) => self.model.ranks_due(
                character.level.min(trainer.teaches_up_to()),
                character.trained_level,
            ),
            _ => 0,
        }
    }

    /// [`Simulator::kill_estimate`] at its camps, every trip as the crow flies
    /// ([`Simulator::crow_seconds`]): cheap enough to weigh every mob of a level against the
    /// others. Infinite with no camp on this map.
    fn crow_estimate(&self, state: &State, npc: &Npc, kills: f32) -> f32 {
        let fight = self.fight_seconds(state, npc);
        camp_plan_by(
            &state.position,
            self.world.npc_hotspots(npc.id),
            kills,
            self.respawn(npc.id),
            |spot| f32::from(self.alive_at(state, npc, spot)),
            |spot| f32::from(spot.count.max(1)),
            |from, to| self.crow_seconds(state, from, to),
        )
        .map_or(f32::INFINITY, |plan| {
            Self::plan_seconds(&plan, |spot| fight + self.walk(spot))
        })
    }

    /// Expected seconds for `kills` kills of an NPC, travel included; infinite when it can't be
    /// reached.
    fn kill_estimate(&self, state: &State, npc: NpcId, kills: f32) -> f32 {
        let Some(data) = self.world.data.npc(npc) else {
            return f32::INFINITY;
        };
        let fight = self.fight_seconds(state, data);
        if let Some(search) = self.search(state, npc) {
            return search.to_first
                + search.onward
                + kills * fight
                + (kills - 1.0).max(0.0) * self.respawn(npc);
        }
        self.camp_plan(
            state,
            self.world.npc_hotspots(npc),
            kills,
            self.respawn(npc),
            |spot| f32::from(self.alive_at(state, data, spot)),
            |spot| f32::from(spot.count.max(1)),
        )
        .map_or(f32::INFINITY, |plan| {
            Self::plan_seconds(&plan, |spot| fight + self.walk(spot))
        })
    }

    /// Where to look for a named mob roaming between a few spawn points, one alive at a time
    /// (the player: "Owatanka can spawn in many places"), and the walk expected: round its
    /// spots, nearest first, until it is found. `None` for any other mob, or when none of its
    /// spots can be reached.
    fn search(&self, state: &State, npc: NpcId) -> Option<Search> {
        let mut left = self.world.roaming(npc)?.to_vec();
        let network = self.network(state);
        let mut spots = Vec::new();
        let mut legs = Vec::new();
        let mut at = state.position;
        while let Some((index, seconds)) = left
            .iter()
            .enumerate()
            .filter_map(|(index, spot)| Some((index, network.time(&at, spot)?)))
            .min_by(|a, b| a.1.total_cmp(&b.1))
        {
            at = left.remove(index);
            spots.push(at);
            legs.push(seconds);
        }
        let to_first = *legs.first()?;
        // The leg to the spot after the i-th is walked unless it was at one of the first i.
        let count = legs.len() as f32;
        let onward = legs
            .iter()
            .enumerate()
            .skip(1)
            .map(|(seen, seconds)| seconds * (count - seen as f32) / count)
            .sum();
        Some(Search {
            spots,
            to_first,
            onward,
        })
    }

    /// Kills of a roaming named mob: looked for round its spots, nearest first, then fought
    /// where found; kills beyond the first wait for it to come back. It is up at none of its
    /// spots until it does. Guides walk the spots in a loop.
    fn kill_roaming(
        &self,
        state: &mut State,
        npc: &Npc,
        search: &Search,
        kills: f32,
        tally: &mut Tally,
    ) -> Result<(), StepError> {
        tally.hunt(npc.id);
        if let Some(first) = search.spots.first() {
            self.go_unless_here(state, *first, tally)?;
        }
        state.time += search.onward;
        state.time += self.fight_many(state, npc, kills, 0.0, tally);
        state.time += (kills - 1.0).max(0.0) * self.respawn(npc.id);
        let now = state.time;
        for spawn in 0..npc.spawns.len() {
            match state
                .cleared
                .iter_mut()
                .find(|cleared| cleared.npc == npc.id && cleared.spawn == spawn)
            {
                Some(cleared) => cleared.at = now,
                None => state.cleared.push(Cleared {
                    npc: npc.id,
                    spawn,
                    at: now,
                }),
            }
        }
        for spot in &search.spots {
            tally.cover(WorkArea {
                center: *spot,
                radius: ROAM_RADIUS,
            });
        }
        tally.spots.extend(&search.spots);
        if search.spots.len() > 1 {
            tally.waypoints.extend(&search.spots);
        }
        Ok(())
    }

    /// Expected seconds for `uses` uses of an object, travel included.
    fn use_estimate(&self, state: &State, object: ObjectId, uses: f32) -> f32 {
        self.camp_plan(
            state,
            self.world.object_hotspots(object),
            uses,
            self.object_respawn(object),
            |spot| f32::from(spot.count.max(1)),
            |spot| f32::from(spot.count.max(1)),
        )
        .map_or(f32::INFINITY, |plan| {
            Self::plan_seconds(&plan, |spot| self.model.interact_seconds + self.walk(spot))
        })
    }

    fn object_respawn(&self, object: ObjectId) -> f32 {
        self.world
            .data
            .object(object)
            .and_then(|object| object.respawn)
            .map_or(self.model.default_respawn, |r| r.value)
    }

    /// Spawns of a camp that are up: its count less the ones killed recently within reach of
    /// its center (at least 1).
    fn alive_at(&self, state: &State, npc: &Npc, spot: &Hotspot) -> u16 {
        self.alive_of(state, npc, &spot.center, spot.count).max(1)
    }

    /// Of `count` spawns of an NPC around `center`, those up: less the ones killed recently
    /// within reach.
    fn alive_of(&self, state: &State, npc: &Npc, center: &Position, count: u16) -> u16 {
        let respawn = self.respawn(npc.id);
        let dead = state
            .cleared
            .iter()
            .filter(|cleared| {
                cleared.npc == npc.id
                    && cleared.at + respawn > state.time
                    && npc.spawns.get(cleared.spawn).is_some_and(|spawn| {
                        spawn.distance(center).is_some_and(|d| d <= CLUSTER_RADIUS)
                    })
            })
            .count();
        count.saturating_sub(u16::try_from(dead).unwrap_or(u16::MAX))
    }

    /// The drops a camp of several kinds holds now: each kind's spawns up there times its
    /// chance; at least one kill's worth.
    fn camp_drops(&self, state: &State, camps: &DropCamps, spot: &Hotspot) -> f32 {
        let kinds = camps.kinds_at(spot);
        let up: f32 = kinds
            .iter()
            .map(|&(npc, count, chance)| {
                self.world.data.npc(npc).map_or(0.0, |data| {
                    f32::from(self.alive_of(state, data, &spot.center, count)) * chance
                })
            })
            .sum();
        let one = kinds
            .iter()
            .map(|&(_, _, chance)| chance)
            .fold(0.0, f32::max);
        up.max(one)
    }

    /// The drops a camp of several kinds holds with every spawn up: each kind's spawns times
    /// its chance.
    fn full_drops(camps: &DropCamps, spot: &Hotspot) -> f32 {
        camps
            .kinds_at(spot)
            .iter()
            .map(|&(_, count, chance)| f32::from(count) * chance)
            .sum()
    }

    /// Seconds per drop at a camp of several kinds: their kills, fought and walked, in
    /// proportion to their spawns, over the drops those give.
    fn drop_seconds(&self, state: &State, camps: &DropCamps, spot: &Hotspot) -> f32 {
        let walk = self.walk(spot);
        let (mut seconds, mut drops) = (0.0, 0.0);
        for &(npc, count, chance) in camps.kinds_at(spot) {
            if let Some(data) = self.world.data.npc(npc) {
                let count = f32::from(count);
                seconds += count * (self.fight_seconds(state, data) + walk);
                drops += count * chance;
            }
        }
        if drops > 0.0 {
            seconds / drops
        } else {
            f32::INFINITY
        }
    }

    /// The respawn time of camps of several kinds: theirs, by their spawns.
    fn camps_respawn(&self, camps: &DropCamps) -> f32 {
        let (mut sum, mut spawns) = (0.0, 0.0);
        for &(npc, count, _) in camps.kinds.iter().flatten() {
            sum += f32::from(count) * self.respawn(npc);
            spawns += f32::from(count);
        }
        if spawns > 0.0 {
            sum / spawns
        } else {
            self.model.default_respawn
        }
    }

    /// Expected seconds for `amount` drops of an item at the camps where its droppers stand
    /// together, travel included; infinite when they can't be reached.
    fn farm_estimate(&self, state: &State, camps: &DropCamps, amount: f32) -> f32 {
        self.camp_plan(
            state,
            &camps.spots,
            amount,
            self.camps_respawn(camps),
            |spot| self.camp_drops(state, camps, spot),
            |spot| Self::full_drops(camps, spot),
        )
        .map_or(f32::INFINITY, |plan| {
            Self::plan_seconds(&plan, |spot| self.drop_seconds(state, camps, spot))
        })
    }

    /// `amount` expected drops of an item at the camps where its droppers stand together:
    /// every kind there killed, in proportion to its spawns up (the player, of Satyr Horns:
    /// "they drop from many different satyrs").
    fn farm(
        &self,
        state: &mut State,
        camps: &DropCamps,
        amount: f32,
        item: &str,
        tally: &mut Tally,
    ) -> Result<(), StepError> {
        let plan = self
            .camp_plan(
                state,
                &camps.spots,
                amount,
                self.camps_respawn(camps),
                |spot| self.camp_drops(state, camps, spot),
                |spot| Self::full_drops(camps, spot),
            )
            .ok_or_else(|| StepError::Unreachable(item.to_owned()))?;
        for (spot, units) in &plan.visits {
            self.go_unless_here(state, spot.at, tally)?;
            state.time += self.farm_camp(state, camps, spot, *units, tally);
        }
        if let Some((spot, units, wait)) = plan.wait {
            self.go_unless_here(state, spot.at, tally)?;
            let fighting = self.farm_camp(state, camps, &spot, units, tally);
            state.time += fighting.max(units * wait);
        }
        self.camp_waypoints(&plan, tally);
        Ok(())
    }

    /// `drops` expected drops at one camp: the kills they take, shared between its kinds by
    /// their spawns up (by their spawns, when all were killed lately). The seconds fighting
    /// and walking.
    fn farm_camp(
        &self,
        state: &mut State,
        camps: &DropCamps,
        spot: &Hotspot,
        drops: f32,
        tally: &mut Tally,
    ) -> f32 {
        let found: Vec<(&Npc, u16, u16, f32)> = camps
            .kinds_at(spot)
            .iter()
            .filter_map(|&(npc, count, chance)| {
                let data = self.world.data.npc(npc)?;
                let up = self.alive_of(state, data, &spot.center, count);
                Some((data, up, count, chance))
            })
            .collect();
        let none_up = found.iter().all(|&(_, up, _, _)| up == 0);
        let kinds: Vec<(&Npc, f32, f32)> = found
            .into_iter()
            .map(|(data, up, count, chance)| {
                (data, f32::from(if none_up { count } else { up }), chance)
            })
            .collect();
        let total: f32 = kinds.iter().map(|&(_, weight, _)| weight).sum();
        let per_kill: f32 = kinds
            .iter()
            .map(|&(_, weight, chance)| weight * chance)
            .sum::<f32>()
            / total.max(f32::EPSILON);
        let kills = drops / per_kill.max(0.01);
        let walk = self.walk(spot);
        let mut seconds = 0.0;
        // The most numerous first, for the guide's list of mobs.
        let mut kinds = kinds;
        kinds.sort_by(|a, b| b.1.total_cmp(&a.1));
        for (data, weight, _) in kinds {
            let share = kills * weight / total.max(f32::EPSILON);
            if share <= 0.0 {
                continue;
            }
            tally.hunt(data.id);
            seconds += self.fight_many(state, data, share, walk, tally);
            self.clear_camp(state, data, spot, share);
        }
        seconds
    }

    /// The adjustment for kills of this NPC (1 without one).
    fn npc_factor(&self, npc: NpcId) -> f32 {
        self.model.npc_factor.get(&npc).copied().unwrap_or(1.0)
    }

    /// Kill `npc` at its camps until everyone is at least at `level` ([`Step::Grind`]). The
    /// kills come in rounds worked out from the XP still to go, each camp by camp with waits
    /// for respawns, as for a kill objective; they credit quests in the log as usual.
    fn grind(
        &self,
        state: &mut State,
        npc: NpcId,
        level: u8,
        tally: &mut Tally,
    ) -> Result<(), StepError> {
        let data = self
            .world
            .data
            .npc(npc)
            .ok_or_else(|| StepError::Unreachable(npc.to_string()))?;
        for _ in 0..GRIND_ROUNDS {
            let Some(kills) = self.grind_kills(state, data, level) else {
                return Ok(());
            };
            if !kills.is_finite() {
                return Err(StepError::NoXp(npc));
            }
            self.kill(state, npc, kills, tally)?;
        }
        match self.grind_kills(state, data, level) {
            None => Ok(()),
            Some(_) => Err(StepError::NoXp(npc)),
        }
    }

    /// Kills the Deadwood furbolgs until everyone stands high enough with Timbermaw Hold for
    /// its tunnels ([`Step::Earn`]).
    fn earn(
        &self,
        state: &mut State,
        npc: NpcId,
        faction: FactionId,
        tally: &mut Tally,
    ) -> Result<(), StepError> {
        let per_kill = self
            .world
            .kill_reputation(npc)
            .iter()
            .find(|(of, _)| *of == faction)
            .map(|(_, value)| *value)
            .filter(|value| *value > 0.0)
            .ok_or(StepError::NoReputation(npc))?;
        for _ in 0..GRIND_ROUNDS {
            let Some(short) = self.short_of_gate(state, faction) else {
                return Ok(());
            };
            self.kill(state, npc, (short / per_kill).ceil().max(1.0), tally)?;
        }
        match self.short_of_gate(state, faction) {
            None => Ok(()),
            Some(_) => Err(StepError::NoReputation(npc)),
        }
    }

    /// How much reputation the one furthest from the faction's walls ([`World::gate`]) still
    /// needs to go through; `None` when everyone can, or no wall needs it.
    pub fn short_of_gate(&self, state: &State, faction: FactionId) -> Option<f32> {
        let needed = self.world.gate(faction)?.bottom() as f32;
        let short = state
            .members
            .iter()
            .map(|character| needed - character.standing(faction))
            .fold(0.0, f32::max);
        (short > 0.0).then_some(short)
    }

    /// Whether the group goes through walls that `pass` lets through: someone holds the key,
    /// or everyone stands high enough with the faction.
    pub fn opens(&self, state: &State, pass: Pass) -> bool {
        match pass {
            Pass::Key(key) => state
                .members
                .iter()
                .any(|character| character.held.contains(&key)),
            Pass::Standing(faction, standing) => state
                .members
                .iter()
                .all(|character| character.standing(faction) >= standing.bottom() as f32),
        }
    }

    /// Kills of `npc` for everyone to reach `level` at the XP a kill gives now, rested XP
    /// counted (at least one); infinite when it gives someone no XP, `None` when everyone is
    /// there.
    fn grind_kills(&self, state: &State, npc: &Npc, level: u8) -> Option<f32> {
        let highest = state
            .members
            .iter()
            .map(|character| character.level)
            .max()
            .unwrap_or(1);
        let level_sum: u32 = state
            .members
            .iter()
            .map(|character| u32::from(character.level))
            .sum();
        let expected = xp::mob_xp_expected(highest, npc.level.min, npc.level.max, false);
        let size = self.size();
        let mut kills: Option<f32> = None;
        for character in &state.members {
            if character.level >= level {
                continue;
            }
            let needed = (character.level..level)
                .filter_map(xp::to_next_level)
                .map(|xp| xp as f32)
                .sum::<f32>()
                - character.xp as f32;
            let per_kill = xp::group_share_expected(expected, size, character.level, level_sum);
            let own = if per_kill <= 0.0 {
                f32::INFINITY
            } else {
                // Rested XP doubles a kill's while it lasts.
                let rested = (character.rested as f32 / per_kill).min(needed / (2.0 * per_kill));
                rested + (needed - 2.0 * per_kill * rested) / per_kill
            };
            kills = Some(kills.map_or(own, |most| most.max(own)));
        }
        kills.map(|kills| kills.max(1.0))
    }

    /// Mobs to grind to `level` from here ([`Step::Grind`]), with the seconds each is expected
    /// to take, the trip there counted, quickest first (on a tie, the lowest id). Normal mobs
    /// players fight (hostile to both factions, or neutral beasts: [`model::Npc::attackable`])
    /// offering no services, from one level above gray to one above the group's lowest
    /// character, with a camp of at least `GRIND_CAMP` spawns on this map. Every such mob is
    /// weighed as the crow flies ([`Simulator::crow_estimate`]), and the `GRIND_SHORTLIST`
    /// quickest are estimated over the travel network: the nearest camps alone missed better
    /// ones a little further off. For a planner with no quest left worth doing.
    pub fn grind_candidates(&self, state: &State, level: u8) -> Vec<(NpcId, f32)> {
        let lowest = state
            .members
            .iter()
            .map(|character| character.level)
            .min()
            .unwrap_or(1);
        let highest = state
            .members
            .iter()
            .map(|character| character.level)
            .max()
            .unwrap_or(1);
        // Kill XP is worked out at the highest level: mobs gray to it give nothing.
        let gray = xp::gray_level(highest);
        let top = lowest.saturating_add(1);
        let here = state.position;
        let mut shortlist: Vec<(f32, NpcId, f32)> = self
            .world
            .data
            .npcs
            .values()
            .filter(|npc| {
                npc.rank == model::Rank::Normal
                    && npc.attackable()
                    && npc.services.is_empty()
                    && npc.level.min > gray
                    && npc.level.max <= top
                    && self.world.npc_hotspots(npc.id).iter().any(|spot| {
                        spot.count >= GRIND_CAMP && spot.center.distance(&here).is_some()
                    })
            })
            .filter_map(|npc| {
                let kills = self.grind_kills(state, npc, level)?;
                let seconds = self.crow_estimate(state, npc, kills);
                seconds.is_finite().then_some((seconds, npc.id, kills))
            })
            .collect();
        shortlist.sort_by(|a, b| a.0.total_cmp(&b.0).then(a.1.cmp(&b.1)));
        shortlist.truncate(GRIND_SHORTLIST);
        let mut rated: Vec<(NpcId, f32)> = shortlist
            .into_iter()
            .filter_map(|(_, npc, kills)| {
                let seconds = self.kill_estimate(state, npc, kills);
                seconds.is_finite().then_some((npc, seconds))
            })
            .collect();
        rated.sort_by(|a, b| a.1.total_cmp(&b.1).then(a.0.cmp(&b.0)));
        rated
    }

    /// `kills` is an expected number and can be fractional (1.03 kills for a 97% drop).
    fn kill(
        &self,
        state: &mut State,
        npc: NpcId,
        kills: f32,
        tally: &mut Tally,
    ) -> Result<(), StepError> {
        let data = self
            .world
            .data
            .npc(npc)
            .ok_or_else(|| StepError::Unreachable(npc.to_string()))?;
        if let Some(search) = self.search(state, npc) {
            return self.kill_roaming(state, data, &search, kills, tally);
        }
        let plan = self
            .camp_plan(
                state,
                self.world.npc_hotspots(npc),
                kills,
                self.respawn(npc),
                |spot| f32::from(self.alive_at(state, data, spot)),
                |spot| f32::from(spot.count.max(1)),
            )
            .ok_or_else(|| StepError::Unreachable(data.name.clone()))?;
        tally.hunt(npc);
        for (spot, units) in &plan.visits {
            self.go_unless_here(state, spot.at, tally)?;
            state.time += self.fight_many(state, data, *units, self.walk(spot), tally);
            self.clear_camp(state, data, spot, *units);
        }
        if let Some((spot, units, wait)) = plan.wait {
            self.go_unless_here(state, spot.at, tally)?;
            let fighting = self.fight_many(state, data, units, self.walk(&spot), tally);
            state.time += fighting.max(units * wait);
            self.clear_camp(state, data, &spot, units);
        }
        self.camp_waypoints(&plan, tally);
        Ok(())
    }

    /// Travel there, unless already there: a trip of no length would still look for mobs to
    /// kill on the way.
    fn go_unless_here(
        &self,
        state: &mut State,
        to: Position,
        tally: &mut Tally,
    ) -> Result<(), StepError> {
        if state.position == to {
            // The work begins here: no trip to it.
            tally.approach.get_or_insert(0.0);
            tally.began.get_or_insert(to);
            Ok(())
        } else {
            self.go(state, to, tally)
        }
    }

    /// Marks `kills` of a camp's spawns as killed now, so kills on the way and later work there
    /// don't count them again until they respawn: those up first, then those killed longest
    /// ago (kills beyond the camp's spawns were of respawns). A few kills leave the rest of the
    /// camp up: four kills for one quest don't empty a camp for the next.
    fn clear_camp(&self, state: &mut State, npc: &Npc, spot: &Hotspot, kills: f32) {
        let now = state.time;
        let killed = if kills > 0.0 {
            (kills.round() as usize).max(1)
        } else {
            0
        };
        let mut in_camp: Vec<(f32, usize)> = npc
            .spawns
            .iter()
            .enumerate()
            .filter(|(_, spawn)| {
                spawn
                    .distance(&spot.center)
                    .is_some_and(|d| d <= CLUSTER_RADIUS)
            })
            .map(|(index, _)| {
                let last = state
                    .cleared
                    .iter()
                    .find(|cleared| cleared.npc == npc.id && cleared.spawn == index)
                    .map_or(f32::NEG_INFINITY, |cleared| cleared.at);
                (last, index)
            })
            .collect();
        in_camp.sort_by(|a, b| a.0.total_cmp(&b.0).then(a.1.cmp(&b.1)));
        for (_, index) in in_camp.into_iter().take(killed) {
            match state
                .cleared
                .iter_mut()
                .find(|cleared| cleared.npc == npc.id && cleared.spawn == index)
            {
                Some(cleared) => cleared.at = now,
                None => state.cleared.push(Cleared {
                    npc: npc.id,
                    spawn: index,
                    at: now,
                }),
            }
        }
    }

    /// The camps visited, for guides: as areas always, and as waypoints when there was more
    /// than one.
    fn camp_waypoints(&self, plan: &CampPlan, tally: &mut Tally) {
        for spot in plan
            .visits
            .iter()
            .map(|(spot, _)| spot)
            .chain(plan.wait.as_ref().map(|(spot, _, _)| spot))
        {
            tally.cover(WorkArea {
                center: spot.center,
                radius: spot.radius,
            });
        }
        // Where the walks between them end.
        let mut camps: Vec<Position> = plan.visits.iter().map(|(spot, _)| spot.at).collect();
        if let Some((spot, _, _)) = plan.wait
            && camps.last() != Some(&spot.at)
        {
            camps.push(spot.at);
        }
        tally.spots.extend(&camps);
        if camps.len() > 1 {
            tally.waypoints.extend(camps);
        }
    }

    /// `kills` expected kills of one NPC, with `walk` seconds between mobs: the time taken.
    fn fight_many(
        &self,
        state: &mut State,
        npc: &Npc,
        kills: f32,
        walk: f32,
        tally: &mut Tally,
    ) -> f32 {
        weights(kills)
            .map(|weight| self.fight(state, npc, weight, tally) + weight * walk)
            .sum()
    }

    /// One kill (or `weight` of an expected one): XP, rested XP and quest credit. Returns the
    /// fighting time, without walking.
    fn fight(&self, state: &mut State, npc: &Npc, weight: f32, tally: &mut Tally) -> f32 {
        let seconds = weight * self.fight_seconds(state, npc);
        let elite = npc.rank.is_elite();
        // Worked out at the group's highest level, then shared by level.
        let highest = state
            .members
            .iter()
            .map(|character| character.level)
            .max()
            .unwrap_or(1);
        let level_sum: u32 = state
            .members
            .iter()
            .map(|character| u32::from(character.level))
            .sum();
        let expected = xp::mob_xp_expected(highest, npc.level.min, npc.level.max, elite);
        let size = self.size();
        for (index, character) in state.members.iter_mut().enumerate() {
            let share = xp::group_share_expected(expected, size, character.level, level_sum);
            let base = (share * weight).round() as u32;
            let rested = base.min(character.rested);
            character.rested -= rested;
            gain_xp(character, base + rested);
            tally.xp[index] += base + rested;
        }
        tally.kills += weight;
        self.credit_kill(state, npc.id, weight);
        // Reputation a kill gives everyone: the Deadwood furbolgs, with Timbermaw Hold.
        for (faction, value) in self.world.kill_reputation(npc.id) {
            for character in &mut state.members {
                if let Some(standing) = character.reputation.get_mut(faction) {
                    *standing += value * weight;
                }
            }
        }
        // A named mob's quest starter: everyone loots one, kept for its quest.
        if weight >= 1.0 {
            for item in self.world.sure_starters(npc.id) {
                for character in &mut state.members {
                    character.held.insert(*item);
                }
            }
        }
        seconds
    }

    /// `uses` is an expected number and can be fractional. Objects spread over several camps
    /// are worked camp by camp, like kills.
    fn use_object(
        &self,
        state: &mut State,
        object: ObjectId,
        uses: f32,
        tally: &mut Tally,
    ) -> Result<(), StepError> {
        let plan = self
            .camp_plan(
                state,
                self.world.object_hotspots(object),
                uses,
                self.object_respawn(object),
                |spot| f32::from(spot.count.max(1)),
                |spot| f32::from(spot.count.max(1)),
            )
            .ok_or_else(|| StepError::Unreachable(object.to_string()))?;
        let per_use = |spot: &Hotspot| self.model.interact_seconds + self.walk(spot);
        for (spot, units) in &plan.visits {
            self.go_unless_here(state, spot.at, tally)?;
            state.time += units * per_use(spot);
            for weight in weights(*units) {
                self.credit_object(state, object, weight);
            }
        }
        if let Some((spot, units, wait)) = plan.wait {
            self.go_unless_here(state, spot.at, tally)?;
            state.time += (units * per_use(&spot)).max(units * wait);
            for weight in weights(units) {
                self.credit_object(state, object, weight);
            }
        }
        self.camp_waypoints(&plan, tally);
        Ok(())
    }

    /// Use an item on `uses` creatures where they are densest, without killing them.
    fn use_on(
        &self,
        state: &mut State,
        npc: NpcId,
        uses: f32,
        tally: &mut Tally,
    ) -> Result<(), StepError> {
        let (spot, _) = self
            .best_hotspot(state, self.world.npc_hotspots(npc), uses)
            .ok_or_else(|| StepError::Unreachable(npc.to_string()))?;
        self.go(state, spot.at, tally)?;
        state.time += uses * (self.model.use_on_seconds + self.walk(&spot));
        tally.cover(WorkArea {
            center: spot.center,
            radius: spot.radius,
        });
        tally.spots.push(spot.at);
        Ok(())
    }

    /// The objectives of a character's quests done in `after` and not in `before`, in quest
    /// and objective order ([`MemberReport::finished`]).
    fn finished_between(&self, before: &MemberState, after: &MemberState) -> Vec<(QuestId, usize)> {
        let mut finished = Vec::new();
        for active in &after.log {
            let Some(quest) = self.world.data.quest(active.id) else {
                continue;
            };
            let earlier = before.active(active.id);
            for (index, (objective, progress)) in
                quest.objectives.iter().zip(&active.progress).enumerate()
            {
                let done = f32::from(objective.count()) - DONE_EPSILON;
                let was = earlier
                    .and_then(|earlier| earlier.progress.get(index))
                    .copied()
                    .unwrap_or(0.0);
                if *progress >= done && was < done {
                    finished.push((active.id, index));
                }
            }
        }
        finished.sort_unstable();
        finished
    }

    /// A kill (or `weight` of an expected one) counts for every active quest that wants the
    /// NPC or its drops.
    fn credit_kill(&self, state: &mut State, npc: NpcId, weight: f32) {
        // Drops are shared out between the characters who still need them.
        let needers = self.needers(state);
        let share = |item: &ItemId| needers.items.get(item).copied().unwrap_or(1) as f32;
        let drops = self.world.npc_drops(npc);
        let logs = state.members.iter_mut().flat_map(|character| {
            character
                .log
                .iter_mut()
                .map(|active| (&character.completed, active))
        });
        for (completed, active) in logs {
            let Some(quest) = self.world.data.quest(active.id) else {
                continue;
            };
            // Mokk the Savage isn't there until the fangs are handed in.
            if self.world.waits(completed, active.id) {
                continue;
            }
            for (objective, progress) in quest.objectives.iter().zip(active.progress.iter_mut()) {
                let gained = match objective {
                    Objective::Kill { npc: target, .. } if *target == npc => 1.0,
                    Objective::KillAny { npcs, .. } if npcs.contains(&npc) => 1.0,
                    Objective::Collect { item, .. } => drops
                        .iter()
                        .find(|(drop, _)| drop == item)
                        .map_or(0.0, |(_, chance)| chance / share(item)),
                    _ => 0.0,
                };
                *progress = (*progress + gained * weight).min(f32::from(objective.count()));
            }
        }
    }

    /// A use (or `weight` of an expected one) counts for one character who still needs to use
    /// the object, and its loot goes to one who needs it: shared out evenly.
    /// How many characters still need each item, and each object to use, for their quests.
    /// Alone, the lists are empty: the one character is the only one.
    fn needers(&self, state: &State) -> Needers {
        let mut needers = Needers::default();
        if state.members.len() < 2 {
            return needers;
        }
        for character in &state.members {
            let mut items = BTreeSet::new();
            let mut objects = BTreeSet::new();
            for active in &character.log {
                let Some(quest) = self.world.data.quest(active.id) else {
                    continue;
                };
                if self.world.waits(&character.completed, active.id) {
                    continue;
                }
                for (objective, progress) in quest.objectives.iter().zip(&active.progress) {
                    if *progress >= f32::from(objective.count()) - DONE_EPSILON {
                        continue;
                    }
                    match objective {
                        // One drop serves everyone who needs it: no sharing out.
                        Objective::Collect { .. } if shared_item(objective) => {}
                        Objective::Collect { item, .. } => {
                            items.insert(*item);
                        }
                        Objective::Interact { object, .. } => {
                            objects.insert(*object);
                        }
                        _ => {}
                    }
                }
            }
            for item in items {
                *needers.items.entry(item).or_default() += 1;
            }
            for object in objects {
                *needers.objects.entry(object).or_default() += 1;
            }
        }
        needers
    }

    fn credit_object(&self, state: &mut State, object: ObjectId, weight: f32) {
        let needers = self.needers(state);
        let share = |item: &ItemId| needers.items.get(item).copied().unwrap_or(1) as f32;
        let users = needers.objects.get(&object).copied().unwrap_or(1) as f32;
        let drops = self.world.object_drops(object);
        let logs = state.members.iter_mut().flat_map(|character| {
            character
                .log
                .iter_mut()
                .map(|active| (&character.completed, active))
        });
        for (completed, active) in logs {
            let Some(quest) = self.world.data.quest(active.id) else {
                continue;
            };
            if self.world.waits(completed, active.id) {
                continue;
            }
            for (objective, progress) in quest.objectives.iter().zip(active.progress.iter_mut()) {
                let gained = match objective {
                    Objective::Interact { object: target, .. } if *target == object => 1.0 / users,
                    Objective::Collect { item, .. } => drops
                        .iter()
                        .find(|(drop, _)| drop == item)
                        .map_or(0.0, |(_, chance)| chance / share(item)),
                    _ => 0.0,
                };
                *progress = (*progress + gained * weight).min(f32::from(objective.count()));
            }
        }
    }

    /// A dungeon run: to the entrance, then the settings' time there ([`DungeonRuns`]). Its
    /// kills give XP as shared by a group of five, at the group's highest level (the others
    /// found for it taken to be that level); the quests started inside (by its drops, or by
    /// NPCs and objects found only there) are taken, by everyone who can; and every objective
    /// of quests in the log found inside is done ([`World::done_inside`]: not an item that
    /// hardly drops there and is found elsewhere). The run ends back at the entrance.
    fn run_dungeon(
        &self,
        state: &mut State,
        id: DungeonId,
        tally: &mut Tally,
    ) -> Result<(), StepError> {
        let dungeon = self
            .world
            .data
            .dungeon(id)
            .filter(|dungeon| !dungeon.raid)
            .ok_or(StepError::UnknownDungeon(id))?;
        let run = dungeon.run.as_ref().ok_or(StepError::UnknownDungeon(id))?;
        let (entrance, _) = self
            .nearest(state, &dungeon.entrances)
            .ok_or_else(|| StepError::Unreachable(dungeon.name.clone()))?;
        self.go(state, entrance, tally)?;
        let runs = self.settings.dungeon_runs;
        state.time += runs.minutes.max(0.0) * 60.0;
        let others = DUNGEON_GROUP.saturating_sub(u8::try_from(state.members.len()).unwrap_or(0));
        for _ in 0..run.kills {
            let highest = state
                .members
                .iter()
                .map(|character| character.level)
                .max()
                .unwrap_or(1);
            let level_sum: u32 = state
                .members
                .iter()
                .map(|character| u32::from(character.level))
                .sum::<u32>()
                + u32::from(others) * u32::from(highest);
            let expected =
                xp::mob_xp_expected(highest, run.mob_levels.min, run.mob_levels.max, true);
            for (index, character) in state.members.iter_mut().enumerate() {
                let share =
                    xp::group_share_expected(expected, DUNGEON_GROUP, character.level, level_sum);
                let base = share.round() as u32;
                let rested = base.min(character.rested);
                character.rested -= rested;
                gain_xp(character, base + rested);
                tally.xp[index] += base + rested;
            }
        }
        tally.kills += f32::from(run.kills);
        // Taken on the way, their work done on the same run: Willix the Importer's escort
        // starts after the last boss and ends at the door.
        for &quest in self.world.dungeon_starts(id) {
            for index in 0..state.members.len() {
                let member = &self.settings.members[index];
                if self
                    .member_can_accept(member, &state.members[index], quest)
                    .is_ok()
                {
                    let objectives = self
                        .world
                        .data
                        .quest(quest)
                        .map_or(0, |q| q.objectives.len());
                    state.members[index].log.push(ActiveQuest {
                        id: quest,
                        accepted_at: state.time,
                        finished: false,
                        found: false,
                        progress: vec![0.0; objectives],
                    });
                    if !tally.started.contains(&quest) {
                        tally.started.push(quest);
                    }
                }
            }
        }
        let held: BTreeSet<ItemId> = state
            .members
            .iter()
            .flat_map(|character| character.held.iter().copied())
            .collect();
        for character in &mut state.members {
            for active in &mut character.log {
                let Some(quest) = self.world.data.quest(active.id) else {
                    continue;
                };
                if self.world.waits(&character.completed, active.id) {
                    continue;
                }
                let objectives = quest.objectives.iter().zip(&mut active.progress);
                for (index, (objective, progress)) in objectives.enumerate() {
                    let count = f32::from(objective.count());
                    // A boss summoned with an item comes only when someone has it.
                    let summoned = self
                        .world
                        .summoned(dungeon, objective)
                        .is_none_or(|summon| held.contains(&summon.item));
                    if *progress < count && summoned && self.world.done_inside(dungeon, objective) {
                        *progress = count;
                        if !tally.done_inside.contains(&(active.id, index)) {
                            tally.done_inside.push((active.id, index));
                        }
                    }
                }
            }
        }
        for character in &mut state.members {
            character.ran.insert(id);
        }
        state.position = entrance;
        Ok(())
    }

    /// Get the item a boss is summoned with, or first what it is made from ([`Step::Fetch`]).
    fn fetch(&self, state: &mut State, id: ItemId, tally: &mut Tally) -> Result<(), StepError> {
        let held = |state: &State, id: ItemId| {
            state
                .members
                .iter()
                .position(|character| character.held.contains(&id))
        };
        // What it is made from: the Sacred Mallet, which the main loots and keeps until then.
        if let Some(summon) = self.world.summon_from(id) {
            if let Some(got) = [summon.item, id]
                .into_iter()
                .find(|item| held(state, *item).is_some())
            {
                return Err(StepError::Held(got));
            }
            self.loot_part(state, id, tally)?;
            state.main_mut().held.insert(id);
            return Ok(());
        }
        let summon = self
            .world
            .summon_by(id)
            .ok_or(StepError::SummonsNothing(id))?;
        if held(state, id).is_some() {
            return Err(StepError::Held(id));
        }
        // Made by whoever has what it's made from (looted in the step before, or in the bags
        // from the start), else the main, who gets that first: a route from before these were
        // two steps.
        let maker = held(state, summon.from);
        if let Some(maker) = maker {
            tally.from_bags.push(summon.from);
            state.members[maker].held.remove(&summon.from);
        } else {
            self.loot_part(state, summon.from, tally)?;
        }
        self.go(state, summon.at, tally)?;
        state.time += self.model.interact_seconds;
        state.members[maker.unwrap_or(0)].held.insert(id);
        Ok(())
    }

    /// Kill for what a summoning item is made from ([`model::Summon::from`]), one for the
    /// group.
    fn loot_part(&self, state: &mut State, id: ItemId, tally: &mut Tally) -> Result<(), StepError> {
        let item = self
            .world
            .data
            .item(id)
            .ok_or_else(|| StepError::Unreachable(id.to_string()))?;
        self.obtain(state, item, 1.0, 1, tally)
    }

    /// Everyone who has done the quest hands it in; the others keep it.
    fn turn_in(&self, state: &mut State, id: QuestId, tally: &mut Tally) -> Result<(), StepError> {
        let quest = self.quest(id)?;
        if !state.members.iter().any(|character| character.has(id)) {
            return Err(StepError::NotActive(id));
        }
        if let Some(&step) = self.pending_steps(state, id).first() {
            return Err(StepError::StepPending { quest: id, step });
        }
        let done: Vec<usize> = (0..state.members.len())
            .filter(|&index| self.member_complete(&state.members[index], id))
            .collect();
        if done.is_empty() {
            return Err(StepError::ObjectivesIncomplete(id));
        }
        let enders = self.endpoint_positions(&quest.ends);
        let (position, _) = self
            .nearest(state, &enders)
            .ok_or_else(|| StepError::Unreachable(quest.name.clone()))?;
        self.go(state, position, tally)?;
        state.time += self.each(done.len(), self.model.turn_in_seconds);
        tally.took_part = Some(
            (0..state.members.len())
                .map(|index| done.contains(&index))
                .collect(),
        );
        let (base, _) = self.world.quest_xp(id);
        for index in done {
            let character = &mut state.members[index];
            let Some(at) = character.log.iter().position(|active| active.id == id) else {
                continue;
            };
            // The quest leaves the log here, so check its clock before it does.
            if let Some(limit) = quest.time_limit
                && state.time > character.log[at].accepted_at + limit.value
            {
                return Err(StepError::TimeExpired(id));
            }
            // Its item spoiled on the way.
            if character
                .spoiling
                .get(&id)
                .is_some_and(|spoiling| state.time > spoiling.ends())
            {
                return Err(StepError::TimeExpired(id));
            }
            let gained = xp::quest_xp(base, character.level, quest.level);
            gain_xp(character, gained);
            tally.xp[index] += gained;
            character.log.remove(at);
            character.completed.insert(id);
            // Reputation with a faction that opens a way: Timbermaw Hold's.
            for (faction, value) in &quest.rewards.reputation {
                if let Some(standing) = character.reputation.get_mut(faction) {
                    *standing += *value as f32;
                }
            }
            // A door's key (At Last!'s, to the Searing Gorge gate): the way through is open.
            for item in &quest.rewards.items {
                if self.world.door_keys().contains(item) {
                    character.held.insert(*item);
                }
            }
        }
        Ok(())
    }

    fn set_hearth(
        &self,
        state: &mut State,
        npc: NpcId,
        tally: &mut Tally,
    ) -> Result<(), StepError> {
        let innkeeper = self
            .world
            .data
            .npc(npc)
            .filter(|npc| npc.services.contains(&Service::Innkeeper))
            .ok_or(StepError::NotInnkeeper(npc))?;
        let (position, _) = self
            .nearest(state, &innkeeper.spawns)
            .ok_or_else(|| StepError::Unreachable(innkeeper.name.clone()))?;
        self.go(state, position, tally)?;
        state.time += self.each(state.members.len(), self.model.accept_seconds);
        for character in &mut state.members {
            character.bind = Some(position);
        }
        Ok(())
    }

    /// Everyone hearths home: only to one shared place, once every hearthstone is ready.
    /// When the last is ready within [`TimeModel::hearth_wait_seconds`], they wait for it.
    fn hearth(&self, state: &mut State, tally: &mut Tally) -> Result<(), StepError> {
        let bind = state.main().bind.ok_or(StepError::NoBindPoint)?;
        if state
            .members
            .iter()
            .any(|character| character.bind != Some(bind))
        {
            return Err(StepError::BindsDiffer);
        }
        let ready_at = state
            .members
            .iter()
            .map(|character| character.hearth_ready_at)
            .fold(f32::NEG_INFINITY, f32::max);
        if state.time < ready_at {
            if ready_at - state.time > self.model.hearth_wait_seconds {
                return Err(StepError::HearthOnCooldown(ready_at - state.time));
            }
            state.time = ready_at;
        }
        let network = self.network(state);
        let group_run = network.time(&state.position, &bind);
        // Someone off alone hearths back. The others, waiting at the inn or no further from it
        // than a hearth takes, walk over and keep their hearthstones (the player, a paladin
        // told to hearth five yards from the inn: "It was a split with the mage, who should
        // teleport and then hearth back").
        let only_away = state
            .away
            .filter(|_| group_run.is_some_and(|seconds| seconds <= self.model.hearth_seconds));
        // The way back without it, for whoever hearths: from where the one away is.
        let from = state.away.map_or(state.position, |away| away.position);
        tally.run_instead_seconds = network.time(&from, &bind);
        let hearths: Vec<bool> = (0..state.members.len())
            .map(|member| only_away.is_none_or(|away| away.member == member))
            .collect();
        let casters = hearths.iter().filter(|&&hearths| hearths).count();
        // Everyone hearthing casts at once, a switch between windows apart.
        state.time += self.model.hearth_seconds
            + self.model.switch_seconds * casters.saturating_sub(1) as f32;
        // Everyone home together, whoever was away.
        state.position = bind;
        state.away = None;
        let ready_at = state.time + self.model.hearth_cooldown;
        for (character, hearthed) in state.members.iter_mut().zip(&hearths) {
            if *hearthed {
                character.hearth_ready_at = ready_at;
            }
        }
        if only_away.is_some() {
            tally.took_part = Some(hearths);
        }
        Ok(())
    }
}

/// Add XP to a character, levelling up as it fills.
fn gain_xp(character: &mut MemberState, amount: u32) {
    character.xp += amount;
    while let Some(needed) = xp::to_next_level(character.level) {
        if character.xp < needed {
            return;
        }
        character.xp -= needed;
        character.level += 1;
    }
    character.xp = 0;
}

/// When every objective of `quest` in `pending` (by index) is a place to go, a word with
/// someone or a spot to reach, and there are at least two: the order to go round them from
/// `from`, nearest first and each from the one before, with the spot (straight lines: they
/// stand around one camp). Touring the Grounds lists Hilda the Breaker, Jorin Croge, Ander
/// Solliden and Danitha Morr, Ander 230 yards across the Bulwark from the others; Valuable
/// Vantages' three peaks are listed out of the order you'd climb them. `None` otherwise:
/// those go in the quest's order. Guides write the visits in this order too.
pub fn visit_order(
    data: &model::Dataset,
    quest: &Quest,
    from: Position,
    pending: &[usize],
) -> Option<Vec<(usize, Position)>> {
    let mut left: Vec<(usize, &[Position])> = pending
        .iter()
        .map(|&index| match quest.objectives.get(index) {
            Some(Objective::Talk { npc }) => data
                .npc(*npc)
                .map(|npc| (index, npc.spawns.as_slice()))
                .filter(|(_, spawns)| !spawns.is_empty()),
            Some(Objective::Explore { position, .. }) => {
                Some((index, std::slice::from_ref(position)))
            }
            _ => None,
        })
        .collect::<Option<_>>()?;
    if left.len() < 2 {
        return None;
    }
    let mut at = from;
    let mut order = Vec::with_capacity(left.len());
    while !left.is_empty() {
        let (which, spot) = left
            .iter()
            .enumerate()
            .flat_map(|(which, (_, spawns))| spawns.iter().map(move |spawn| (which, *spawn)))
            .min_by(|a, b| {
                let far = |spot: &Position| at.distance(spot).unwrap_or(f32::INFINITY);
                far(&a.1).total_cmp(&far(&b.1)).then(a.0.cmp(&b.0))
            })?;
        let (index, _) = left.remove(which);
        order.push((index, spot));
        at = spot;
    }
    Some(order)
}

fn add_progress(character: &mut MemberState, id: QuestId, index: usize, amount: f32) {
    if let Some(active) = character.log.iter_mut().find(|active| active.id == id)
        && let Some(progress) = active.progress.get_mut(index)
    {
        *progress += amount;
    }
}

/// Distance from a point to the segment `from`–`to`, or `None` on another map.
pub(crate) fn offset_from_segment(from: &Position, to: &Position, point: &Position) -> Option<f32> {
    if point.map != from.map {
        return None;
    }
    let along = [to.x - from.x, to.y - from.y];
    let length_squared = along[0] * along[0] + along[1] * along[1];
    let t = if length_squared < 1.0 {
        0.0
    } else {
        (((point.x - from.x) * along[0] + (point.y - from.y) * along[1]) / length_squared)
            .clamp(0.0, 1.0)
    };
    let nearest = Position::new(from.map, from.x + t * along[0], from.y + t * along[1]);
    nearest.distance(point)
}

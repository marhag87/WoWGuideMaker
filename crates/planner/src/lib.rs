//! Builds leveling routes.
//!
//! The first planner (milestone 4) is a greedy, deterministic constructive heuristic that
//! works like a human guide writer. It repeats cycles of:
//!
//! 1. **Pick up** quests right here.
//! 2. **Work** the nearby objectives of active quests, shortest first, turning in finished
//!    quests that are close along the way.
//! 3. **Turn in** finished quests nearby.
//! 4. **Pick up** quests a short walk away.
//!
//! A quest is worth picking up when it beats `min_efficiency` × the grinding XP rate, on its
//! own or as a detour from the route (see `docs/planner.md`).
//!
//! When a cycle finds nothing nearby, the planner **moves on**. First it finishes the zone it
//! is working in, nearest first: hand-ins, objectives and quests worth doing there, up to a
//! level above the window. Then it judges each zone by everything worth doing there, the trip
//! in counted once, and goes to the best step in the best zone (a new quest, an active
//! quest's objectives, or a turn-in). Quests whose objectives are far away stay in the log
//! until the route passes by, so cross-zone batching falls out of the loop.
//!
//! Efficiency is XP per second, judged by simulating the quest's remaining steps from the
//! current state. The planner starts from any state, so re-planning from a character snapshot
//! uses the same code. Better search (segments, beam, ALNS) comes in milestone 5.

pub mod dungeon;
mod group;
mod improve;
pub mod journey;
pub mod reference;
mod sweep;
mod travel_cost;

use std::cell::RefCell;
use std::collections::BTreeMap;
use std::collections::BTreeSet;

pub use dungeon::DungeonPlan;
pub use improve::camp_returns;
use model::DungeonId;
use model::ItemId;
use model::NpcId;
use model::Position;
use model::Quest;
use model::QuestId;
use model::QuestTag;
use model::UiMapId;
use serde::Deserialize;
use serde::Serialize;
use sim::Simulator;
use sim::State;
use sim::Step;
use sim::StepError;
use sim::StepReport;
use sim::simulator::QUEST_LOG_SIZE;
pub use sweep::Strategy;
pub use sweep::Sweep;
pub use sweep::WorkStay;
pub use sweep::work_stays;
pub use travel_cost::TravelCost;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct PlanOptions {
    /// Stop when this level is reached.
    pub target_level: u8,
    /// Highest quest level accepted, relative to the character, while there is anything to
    /// do within it (by [`sim::World::quest_difficulty`]: the quest's mobs count too). When
    /// there isn't, the planner allows one level more at a time before it grinds, never past
    /// [`MAX_ABOVE`], which caps this too ([`PlanOptions::max_above`]).
    pub max_levels_above: u8,
    /// Quests above the character's level count as worth this much less per level (×0.8 at
    /// +1, ×0.64 at +2), so same-level and lower quests come first and higher ones wait until
    /// the character has caught up. Those below count for a little more, half as much per
    /// level, up to [`PREFERRED_BELOW`] levels (×1.1 at -1, ×1.2 at -2): the player, "We should
    /// prefer -2, neutral 0, hard cap +2". 1 turns the preference off.
    pub above_level_factor: f32,
    /// Quests with items still to collect (dropped or looted, not bought) count as worth this
    /// much: below 1 prefers kill quests. The simulation already costs collecting for a group
    /// (everyone needs their own items, while kill credit is shared); this is for what it can't
    /// see: drop rates that are guesses (thousands are), bad luck, a contested camp. 1, the
    /// default, leaves it to the simulation.
    pub collect_factor: f32,
    /// Group quests (elite ones): by default (`None`) planned for groups of 2 or more;
    /// `Some(true)` plans them alone too, `Some(false)` never.
    pub group_quests: Option<bool>,
    /// Quests never to plan (re-planning adjustments).
    pub skip: BTreeSet<QuestId>,
    /// A quest is worth doing when its XP per second is at least this fraction of grinding.
    pub min_efficiency: f32,
    /// Quest givers within this many seconds count as nearby.
    pub pickup_seconds: f32,
    /// Quest givers within this many seconds count as right here: accepting costs next to
    /// nothing, so their quests only need `carry_efficiency` and are carried until the route
    /// passes their objectives and turn-in.
    pub here_seconds: f32,
    pub carry_efficiency: f32,
    /// Active quests whose remaining objectives need at most this much travel count as nearby
    /// work, however long the fighting takes.
    pub work_travel_seconds: f32,
    /// Turn-ins within this many seconds count as nearby.
    pub turn_in_seconds: f32,
    /// Quest givers at most this many yards off a path about to be run are picked up on the
    /// way, when worth it as a detour.
    pub on_the_way_yards: f32,
    /// Stop picking up quests when this many of those the plan took are unfinished. Quests in
    /// the log when planning began don't count ([`Planner::room`]). Forever's log holds 40.
    pub max_unfinished: usize,
    /// Safety limit on route length.
    pub max_steps: usize,
    /// Train class spells when new ranks unlock (the time model's `first_rank_level` and
    /// `rank_every`).
    pub train: bool,
    /// Class training is a trip of its own once someone has this many ranks due: the route
    /// hasn't passed a trainer of their class for that long. Before, it happens only when the
    /// route passes a trainer, or a step ends next to one. 0: never a trip.
    pub train_trip_ranks: u8,
    /// Hearth first when that gets a trip done at least this much sooner (and the hearthstone
    /// is ready): a hearth used now may not be ready for a bigger saving later.
    pub hearth_min_saving_seconds: f32,
    /// Set the hearthstone at an inn when this many unfinished quests in the log are turned in
    /// near it, and it isn't set near there already: a hub the route will come back to. On the
    /// way or right here only, never as a trip of its own.
    pub bind_hub_quests: usize,
    /// Flight paths not yet known are got as an errand when a flight master is this close
    /// (besides on the way and right here). Only when the character learns flight points as it
    /// goes (`FlightAccess::Known`).
    pub flight_detour_seconds: f32,
    /// What quests in the log need from the Auction House ([`sim::Simulator::to_buy`]) is bought
    /// as an errand when an auctioneer is this close (besides on the way and right here): about
    /// across a city. Further, it is part of the quest's own work, and judged with it.
    pub auction_detour_seconds: f32,
    /// Class quests (for one class only, like the druid's bear form chain) are always worth
    /// doing, for the abilities they teach rather than their XP.
    pub class_quests: bool,
    /// Improvement passes over the finished route (see `improve.rs`); 0 turns them off.
    pub improve_passes: u8,
    /// How many places a step or block may move in one improvement.
    pub improve_window: usize,
    /// Passes of rebuilding visits after the improvement passes (see `improve/rebuild.rs`): the
    /// quests worked on one visit to a zone the route works in more than once are taken out of
    /// the route together, each step is put back where it adds the least travel, and the new
    /// route is kept when it reaches the target sooner. A trip back to a zone for leftover work
    /// can go that way, which moving a few steps at a time never finds. 0 turns it off; it needs
    /// `improve_passes`. One pass by default: the six 1-60s 1.6% faster (two: 1.8%, but one of
    /// them slower than with none).
    pub rebuild_passes: u8,
    /// Rebuilding visits takes apart visits to a town the route comes back to as well as
    /// visits to zones (see `improve/rebuild.rs`): a walk back to town for a hand-in or two,
    /// whose quests can go into another visit there.
    pub rebuild_towns: bool,
    /// And visits to a camp the route comes back to work at: one quest done among its mobs, a
    /// walk to town, and back to the same mobs for another.
    pub rebuild_camps: bool,
    /// When the improvement pass judges a route, each return to a camp it worked and left
    /// (work within 150 yards of it, after a step ended more than 300 yards away) counts
    /// this many seconds more: a route coming back fewer times is kept even when it is up
    /// to this much slower for each. The player, of Thunder Ridge: "I was asked to kill
    /// Halicore and Frizzle, going in and out of this place kills a lot of lizards. A couple
    /// of steps later I get the quest to kill lizards again for thunder organs. This is
    /// higly inefficient". Simulated times don't change; 0 turns it off.
    pub revisit_seconds: f32,
    /// Plan in segments of this many levels (1-10, 10-20, ...), each from where the last one
    /// ended, with its own improvement pass, then long moves over the whole route (accepts
    /// back across segment ends); 0 plans the whole route at once. Segments plan better routes
    /// as well as faster ones: each segment's greedy planning starts from the improved route
    /// before it (Night Elf Hunter 1-60: 112:45 in 3 minutes, against 119:49 in 8½ at once,
    /// measured with event quests still in the dataset).
    pub segment_levels: u8,
    /// Dungeons to run, now (alone) or along the way, each with every quest for it and the
    /// chains leading there (see [`DungeonPlan`]).
    pub dungeons: Vec<DungeonPlan>,
    /// Travel as the planner weighs it when judging quests and trips by XP per second, beyond
    /// the time it takes (see [`TravelCost`]). Simulated times don't change.
    pub travel_cost: TravelCost,
    /// Before moving on to another zone, finish this one, nearest first: hand in the plan's
    /// quests that end here, work its quests here, and take the quests here worth doing, up to
    /// `zone_stretch` levels above the level window. Each would otherwise be a trip back.
    pub finish_zone: bool,
    /// How many levels above the level window a zone's quests may be when finishing it
    /// (`finish_zone`): one or two above is what a player does before leaving, rather than
    /// come back a level later.
    pub zone_stretch: u8,
    /// Moving on, judge each zone by everything worth doing there, the trip in shared, and go
    /// to the best step in the best, rather than take the best single step anywhere: one
    /// delivery across the world no longer beats a zone full of quests.
    pub batch_zones: bool,
    /// How the route is built: zone by zone (`ZoneSweep`, the default since 2026-12-16), or the
    /// best work from where it stands (`Greedy`), see [`Strategy`].
    pub strategy: Strategy,
    /// The zone sweep's own settings ([`Strategy::ZoneSweep`]).
    pub sweep: Sweep,
}

impl PlanOptions {
    /// [`PlanOptions::max_levels_above`], never past [`MAX_ABOVE`].
    pub fn max_above(&self) -> u8 {
        self.max_levels_above.min(MAX_ABOVE)
    }
}

impl Default for PlanOptions {
    fn default() -> Self {
        Self {
            target_level: 60,
            max_levels_above: 0,
            above_level_factor: 0.8,
            collect_factor: 1.0,
            group_quests: None,
            skip: BTreeSet::new(),
            min_efficiency: 0.6,
            pickup_seconds: 90.0,
            here_seconds: 20.0,
            carry_efficiency: 0.3,
            work_travel_seconds: 120.0,
            turn_in_seconds: 150.0,
            on_the_way_yards: 40.0,
            max_unfinished: 35,
            max_steps: 20_000,
            train: true,
            train_trip_ranks: 2,
            flight_detour_seconds: 60.0,
            auction_detour_seconds: 90.0,
            hearth_min_saving_seconds: 180.0,
            bind_hub_quests: 2,
            class_quests: true,
            improve_passes: 3,
            improve_window: 12,
            rebuild_passes: 1,
            rebuild_towns: true,
            rebuild_camps: true,
            revisit_seconds: 120.0,
            segment_levels: 10,
            dungeons: Vec::new(),
            travel_cost: TravelCost::default(),
            finish_zone: true,
            zone_stretch: 1,
            batch_zones: true,
            strategy: Strategy::ZoneSweep,
            sweep: Sweep::default(),
        }
    }
}

/// A plan request: who is leveling and how to plan. Stored as RON; see `plans/`.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PlanFile {
    pub name: String,
    /// For a group whose characters have each levelled alone first: a plan file per character,
    /// the main first, whose route it starts from (see [`start_state`]). The group meets at the
    /// settings' start. Empty: everyone starts fresh.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub after: Vec<String>,
    /// For a group whose characters start apart, each in its own starting area: where, and the
    /// levels to try meeting at (see [`journey::plan_journey`]). The settings' start is unused.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub split: Option<journey::Split>,
    pub settings: sim::Settings,
    #[serde(default)]
    pub options: PlanOptions,
}

/// Why a plan file's starting state can't be worked out.
#[derive(Debug, Clone, PartialEq, thiserror::Error)]
pub enum StartError {
    #[error("can't read {file}: {reason}")]
    Load { file: String, reason: String },
    #[error("`after` names {named} plans for {characters} characters")]
    Count { named: usize, characters: usize },
    #[error("{file} plans a {planned}, but character {number} is a {wanted}")]
    Mismatch {
        file: String,
        number: usize,
        planned: String,
        wanted: String,
    },
    #[error("{file} starts after other plans itself: only one level of `after` is supported")]
    Nested { file: String },
}

/// The state a plan file starts from: fresh, or, with `after`, each character where its own
/// plan ends (planned here first), the group meeting at the settings' start. `load` reads a
/// plan file named in `after`.
pub fn start_state(
    world: &sim::World<'_>,
    model: &sim::TimeModel,
    request: &PlanFile,
    load: &mut dyn FnMut(&str) -> Result<PlanFile, String>,
) -> Result<State, StartError> {
    let simulator = Simulator::new(world, request.settings.clone(), model.clone());
    if request.after.is_empty() {
        return Ok(simulator.start());
    }
    let members = &request.settings.members;
    if request.after.len() != members.len() {
        return Err(StartError::Count {
            named: request.after.len(),
            characters: members.len(),
        });
    }
    let mut ends = Vec::with_capacity(members.len());
    for (number, (file, member)) in request.after.iter().zip(members.iter()).enumerate() {
        let earlier = load(file).map_err(|reason| StartError::Load {
            file: file.clone(),
            reason,
        })?;
        if !earlier.after.is_empty() {
            return Err(StartError::Nested { file: file.clone() });
        }
        let planned = earlier.settings.main();
        if (planned.race, planned.class) != (member.race, member.class) {
            return Err(StartError::Mismatch {
                file: file.clone(),
                number: number + 1,
                planned: format!("{:?} {:?}", planned.race, planned.class),
                wanted: format!("{:?} {:?}", member.race, member.class),
            });
        }
        let alone = Simulator::new(world, earlier.settings.clone(), model.clone());
        ends.push(plan(&alone, alone.start(), &earlier.options).state);
    }
    Ok(simulator.meet(&ends))
}

/// What the player changed when re-planning (see `docs/replanning.md`). Kept per character and
/// applied to every later re-plan. Stored as RON.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Adjustments {
    /// Quests never to plan again.
    pub skip: BTreeSet<QuestId>,
    /// Kill time multipliers per NPC, e.g. 2.0 for a crowded camp.
    pub slower: std::collections::BTreeMap<model::NpcId, f32>,
}

impl Adjustments {
    /// Apply to plan options and a time model.
    pub fn apply(&self, options: &mut PlanOptions, model: &mut sim::TimeModel) {
        options.skip.extend(self.skip.iter().copied());
        model
            .npc_factor
            .extend(self.slower.iter().map(|(npc, factor)| (*npc, *factor)));
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum StopReason {
    TargetLevel,
    /// No quest is available or worth doing, and no camp to grind at.
    NothingToDo,
    StepLimit,
    /// A guide for dungeons alone ("now") is done.
    DungeonsDone,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Plan {
    pub steps: Vec<Step>,
    pub reports: Vec<StepReport>,
    pub state: State,
    pub stop: StopReason,
    /// Seconds the improvement pass saved over the greedy route; `None` when it was off, or
    /// when its route didn't replay and the greedy one was kept (a bug worth reporting).
    pub improved_by: Option<f32>,
}

/// How far planning has got, for a progress display. Reported as the planner goes; it doesn't
/// change the plan.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct Progress {
    /// The levels being planned now: the segment's, or the whole route's.
    pub from_level: u8,
    pub to_level: u8,
    /// The level the planned route has reached.
    pub level: u8,
    pub stage: Stage,
    /// Overall, from 0 to 1: an estimate, by levels.
    pub done: f32,
}

/// What the planner is doing.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub enum Stage {
    /// The greedy planner, level by level.
    Planning,
    /// The improvement pass over the route: `pass` of up to `passes`.
    Improving { pass: u8, passes: u8 },
    /// Long moves over the whole route, after the segments.
    LongMoves,
    /// A split group's meetings: `tried` of `of` (level and host) planned so far.
    Meetings { tried: u8, of: u8 },
}

/// Share of a segment's time taken by greedy planning when the improvement pass runs.
const PLANNING_SHARE: f32 = 0.1;
/// Share of the whole time taken by long moves over the whole route after segments.
const LONG_MOVES_SHARE: f32 = 0.05;

/// Plan from `start` until the target level, or until nothing worthwhile is left: in
/// segments of `segment_levels` when set, each from the state the last one ended in.
pub fn plan(simulator: &Simulator<'_>, start: State, options: &PlanOptions) -> Plan {
    plan_with_progress(simulator, start, options, &mut |_| {})
}

/// [`plan`], telling `progress` how far it has got as it goes.
pub fn plan_with_progress(
    simulator: &Simulator<'_>,
    start: State,
    options: &PlanOptions,
    progress: &mut dyn FnMut(Progress),
) -> Plan {
    // A guide for a dungeon alone: no target level, one segment, ended by the block, and no
    // class training ("Skip training spells in these as well").
    let alone = PlanOptions {
        target_level: MAX_LEVEL,
        segment_levels: 0,
        train: false,
        ..options.clone()
    };
    let options = if dungeon::alone(&options.dungeons) {
        &alone
    } else {
        options
    };
    let start = plan_start(simulator, options, start);
    let mut plan = match options.strategy {
        Strategy::Greedy => plan_route(simulator, start.clone(), options, progress),
        Strategy::ZoneSweep => sweep::plan_route(simulator, &start, options, progress),
    };
    // A dungeon block carries on past the target, but improving cuts the steps after it: its
    // hand-ins, when the run reached the target. Finish it from where the route ends.
    if plan.stop == StopReason::TargetLevel && !options.dungeons.is_empty() {
        let rest = PlanOptions {
            target_level: group::lowest_level(&plan.state),
            improve_passes: 0,
            ..options.clone()
        };
        let tail = plan_segment(
            simulator,
            plan.state.clone(),
            &rest,
            &plan.reports,
            false,
            &mut |_| {},
        );
        plan.steps.extend(tail.steps);
        plan.reports.extend(tail.reports);
        plan.state = tail.state;
    }
    fold_errands_alone(simulator, &start, &mut plan, options.target_level);
    drop_unused_accepts(simulator, &start, &mut plan, options.target_level);
    let mut steps = plan.steps.clone();
    let binds = drop_unused_binds(&mut steps);
    let purchases = drop_unused_purchases(simulator, &start, &mut steps);
    if (binds || purchases)
        && let Ok((state, reports)) = simulator.run_from(start.clone(), &steps)
        && over_the_cap(simulator, &start, &reports)
            <= over_the_cap(simulator, &start, &plan.reports)
    {
        plan.steps = steps;
        plan.reports = reports;
        plan.state = state;
    }
    move_done_work(simulator, &start, &mut plan);
    plan
}

/// How many of a route's steps work a quest more than [`MAX_ABOVE`] levels above the highest
/// of those doing it, by the levels of its replay from `start` (`reports`): steps with work
/// left ([`works`]). The planner never takes such a step, but the passes after it (folding
/// errands, dropping accepts and binds, moving finished work) change the XP a little, and with
/// it the level a later step comes at: a Dwarf Paladin's What the Flux? (level 50), planned at
/// 48, came at 47 once a pass had dropped an accept. Those passes keep no change that adds one.
fn over_the_cap(simulator: &Simulator<'_>, start: &State, reports: &[StepReport]) -> usize {
    let world = simulator.world();
    let mut levels: Vec<u8> = start.members.iter().map(|member| member.level).collect();
    let mut over = 0;
    for report in reports {
        if let Step::Complete(id) = report.step.inner()
            && works(report)
        {
            let doing = report
                .members
                .iter()
                .zip(&levels)
                .filter(|(member, _)| member.took_part)
                .map(|(_, level)| *level)
                .max()
                .or_else(|| levels.iter().copied().max())
                .unwrap_or(1);
            if world.quest_difficulty(*id) > doing.saturating_add(MAX_ABOVE) {
                over += 1;
            }
        }
        for (level, member) in levels.iter_mut().zip(&report.members) {
            *level = member.level;
        }
    }
    over
}

/// Whether a route step did something: time, a camp or kills on the way. A quest's work step
/// with nothing left (earlier steps' kills and loot did it all) does none.
fn works(report: &StepReport) -> bool {
    report.seconds > 0.0 || !report.areas.is_empty() || !report.en_route.is_empty()
}

/// Move each step of a quest's work that earlier steps' kills and loot did all of (nothing
/// left: no time, no camp, no kills on the way) to right after the step that finished the last
/// of it, where the work was done. Costing nothing anywhere, the improvement pass may leave it
/// anywhere before the hand-in: the player, of Unfriendly Competition's Eastsea pirates, all
/// killed while looting Smuggler's Paradise's goods from them, its step five steps on, after
/// the hand-ins: "it's super strange to do one quest in a camp, go hand something in, then go
/// back to the same camp even though you had the other quest in the log already". Kept only
/// when the route still replays from `start`, no slower and to no lower level. Returns
/// whether any moved.
fn move_done_work(simulator: &Simulator<'_>, start: &State, plan: &mut Plan) -> bool {
    // The steps moved, by the step each goes right after.
    let mut after: BTreeMap<usize, Vec<usize>> = BTreeMap::new();
    let mut moved: BTreeSet<usize> = BTreeSet::new();
    for (index, report) in plan.reports.iter().enumerate() {
        let Step::Complete(id) = report.step else {
            continue;
        };
        if works(report) {
            continue;
        }
        let finisher = plan.reports[..index].iter().rposition(|earlier| {
            earlier
                .members
                .iter()
                .any(|member| member.finished.iter().any(|(quest, _)| *quest == id))
        });
        if let Some(finisher) = finisher.filter(|&at| at + 1 < index && !moved.contains(&at)) {
            after.entry(finisher).or_default().push(index);
            moved.insert(index);
        }
    }
    if moved.is_empty() {
        return false;
    }
    let mut steps = Vec::with_capacity(plan.steps.len());
    for (index, step) in plan.steps.iter().enumerate() {
        if !moved.contains(&index) {
            steps.push(step.clone());
        }
        for &later in after.get(&index).into_iter().flatten() {
            steps.push(plan.steps[later].clone());
        }
    }
    let Ok((state, reports)) = simulator.run_from(start.clone(), &steps) else {
        return false;
    };
    let end = |reports: &[StepReport]| reports.last().map_or(0.0, |report| report.time);
    if end(&reports) > end(&plan.reports) + 0.5
        || group::lowest_level(&state) < group::lowest_level(&plan.state)
        || over_the_cap(simulator, start, &reports) > over_the_cap(simulator, start, &plan.reports)
    {
        return false;
    }
    plan.steps = steps;
    plan.reports = reports;
    plan.state = state;
    true
}

/// Drop the accepts of quests the route never hands in, with their work and abandoning after
/// the accept. The player, of five Orc Warlocks' guide to 20 that took Southsea Freebooters at
/// Ratchet and reached 20 before its work: "This guide picks up quests you never do". A quest
/// is picked up early for later ([`improve`]'s pick-ups when passing, or carried), and the
/// route can reach the target before that later comes. Each quest's steps go only when the
/// route still replays from `start` and, if it reached `target`, still does: an accept a later
/// step needs (a quest whose steps are offered only while it is in the log) stays, and so does
/// work whose kills the route needs for the level. Returns whether any went.
fn drop_unused_accepts(
    simulator: &Simulator<'_>,
    start: &State,
    plan: &mut Plan,
    target: u8,
) -> bool {
    let unused = unused_accepts(&plan.steps);
    if unused.is_empty() {
        return false;
    }
    let reached = group::lowest_level(&plan.state) >= target;
    let over = over_the_cap(simulator, start, &plan.reports);
    let replayed = |steps: &[Step]| {
        simulator
            .run_from(start.clone(), steps)
            .ok()
            .filter(|(state, _)| !reached || group::lowest_level(state) >= target)
            .filter(|(_, reports)| over_the_cap(simulator, start, reports) <= over)
    };
    let without = |steps: &[Step], dropped: &BTreeSet<usize>| -> Vec<Step> {
        steps
            .iter()
            .enumerate()
            .filter(|(index, _)| !dropped.contains(index))
            .map(|(_, step)| step.clone())
            .collect()
    };
    // All at once, as nearly always none is needed; else one quest at a time. The indices
    // are the route's as planned.
    let planned = plan.steps.clone();
    let all: BTreeSet<usize> = unused.iter().flatten().copied().collect();
    let tries = std::iter::once(all).chain(
        unused
            .iter()
            .map(|indices| indices.iter().copied().collect::<BTreeSet<usize>>()),
    );
    let mut dropped: BTreeSet<usize> = BTreeSet::new();
    for (round, indices) in tries.enumerate() {
        let mut trying = dropped.clone();
        trying.extend(indices);
        if trying.len() == dropped.len() {
            continue;
        }
        let steps = without(&planned, &trying);
        if let Some((state, reports)) = replayed(&steps) {
            plan.steps = steps;
            plan.reports = reports;
            plan.state = state;
            dropped = trying;
            if round == 0 {
                break;
            }
        }
    }
    !dropped.is_empty()
}

/// Errands done alone where the group's next work is, done with the group there instead. The
/// player, of a mage sent by teleport to Undercity to hand in Test of Lore and then home by
/// hearth with the paladin, before both rode to Undercity: "The mage is told to hearth to
/// Grom'gol, to get back to UC, after handing in a quest that is in UC". An errand alone is
/// judged against going together and back ([`Planner::errand_alone`]), and errands a teleport
/// reaches are done before a hearth ([`Planner::detour_before_hearth`]), neither knowing
/// where the group goes next. For each run of one character's steps alone: its hand-ins,
/// pick-ups, training and flight paths within `DETOUR_YARDS` of where the group's next work
/// begins (past its trips and hearths) move there, done together right before that work, and
/// its way back goes when nothing else was done away. Kept when the route still replays from
/// `start`, ends no later, and reaches `target` if it did. Returns whether any moved.
fn fold_errands_alone(
    simulator: &Simulator<'_>,
    start: &State,
    plan: &mut Plan,
    target: u8,
) -> bool {
    let reached = group::lowest_level(&plan.state) >= target;
    let mut folded = false;
    let mut from = 0;
    while let Some(begin) =
        (from..plan.steps.len()).find(|index| matches!(plan.steps[*index], Step::Alone(..)))
    {
        let steps = &plan.steps;
        let Step::Alone(member, _) = steps[begin] else {
            break;
        };
        let end = (begin..steps.len())
            .find(|index| !matches!(&steps[*index], Step::Alone(other, _) if *other == member))
            .unwrap_or(steps.len());
        from = end;
        let Some(visit) = (end..steps.len())
            .find(|index| !matches!(steps[*index], Step::Hearth | Step::GoTo(_)))
            .filter(|index| !matches!(steps[*index], Step::Alone(..)))
        else {
            continue;
        };
        let began = |index: usize| {
            let report = &plan.reports[index];
            report.began.unwrap_or(report.position)
        };
        let there = began(visit);
        let moved: Vec<usize> = (begin..end)
            .filter(|index| {
                matches!(
                    steps[*index].inner(),
                    Step::Accept(_) | Step::TurnIn(_) | Step::Train(_) | Step::FlightPath(_)
                ) && began(*index)
                    .distance(&there)
                    .is_some_and(|distance| distance <= DETOUR_YARDS)
            })
            .collect();
        if moved.is_empty() {
            continue;
        }
        // With nothing else done away, the way back is a step from where the character is.
        let stays = (begin..end)
            .any(|index| !moved.contains(&index) && !matches!(steps[index].inner(), Step::GoTo(_)));
        let mut trying = Vec::with_capacity(steps.len());
        for (index, step) in steps.iter().enumerate() {
            if index == visit {
                trying.extend(moved.iter().map(|moved| steps[*moved].inner().clone()));
            }
            let away = (begin..end).contains(&index);
            if !moved.contains(&index) && (stays || !away) {
                trying.push(step.clone());
            }
        }
        let Ok((state, reports)) = simulator.run_from(start.clone(), &trying) else {
            continue;
        };
        if state.time > plan.state.time
            || (reached && group::lowest_level(&state) < target)
            || over_the_cap(simulator, start, &reports)
                > over_the_cap(simulator, start, &plan.reports)
        {
            continue;
        }
        from = trying.len() - (steps.len() - visit);
        plan.steps = trying;
        plan.reports = reports;
        plan.state = state;
        folded = true;
    }
    folded
}

/// For each accept of a quest not handed in before the route ends or takes it again: the
/// accept's index, and those of the quest's steps after it to then (its work, abandoning it).
/// In route order.
fn unused_accepts(steps: &[Step]) -> Vec<Vec<usize>> {
    let mut unused = Vec::new();
    for (index, step) in steps.iter().enumerate() {
        let Step::Accept(id) = step.inner() else {
            continue;
        };
        let rest = &steps[index + 1..];
        let until = rest
            .iter()
            .position(|later| later.inner() == &Step::Accept(*id))
            .unwrap_or(rest.len());
        let mut indices = vec![index];
        let mut handed_in = false;
        for (offset, later) in rest[..until].iter().enumerate() {
            match later.inner() {
                Step::TurnIn(other) if other == id => handed_in = true,
                Step::Complete(other) | Step::Abandon(other) if other == id => {
                    indices.push(index + 1 + offset);
                }
                _ => {}
            }
        }
        if !handed_in {
            unused.push(indices);
        }
    }
    unused
}

/// The state a plan starts from: `start`, but in a guide for dungeons alone, the quests in
/// the log that are neither the dungeons' nor on their chains are set aside ([`State::aside`]).
/// The guide never works them, so nothing is killed on the way for them (the player, of a
/// Wailing Caverns guide that killed plainstriders for Plainstrider Menace: "Why is the
/// Wailing Caverns guide telling me to do unrelated quests?"). A route replayed from where it
/// was planned from starts here too.
pub fn plan_start(simulator: &Simulator<'_>, options: &PlanOptions, mut start: State) -> State {
    if dungeon::alone(&options.dungeons) {
        let related = dungeon::related(simulator, &options.dungeons, &options.skip, &start);
        let aside: Vec<QuestId> = start
            .members
            .iter()
            .flat_map(|character| &character.log)
            .map(|active| active.id)
            .filter(|id| !related.contains(id))
            .collect();
        start.aside.extend(aside);
    }
    start
}

/// Drop hearthstone binds the route never hearths back to before it binds again or ends: the
/// player's rule, "Hearthstone should only be set if we plan to use it to that place in the
/// future". The planner binds at hubs it passes, in case. Returns whether any went.
fn drop_unused_binds(steps: &mut Vec<Step>) -> bool {
    let mut unused = Vec::new();
    // The bind set last, while no hearth has used it.
    let mut pending: Option<usize> = None;
    for (index, step) in steps.iter().enumerate() {
        match step.inner() {
            Step::SetHearth(_) => unused.extend(pending.replace(index)),
            Step::Hearth => pending = None,
            _ => {}
        }
    }
    unused.extend(pending);
    for index in unused.iter().rev() {
        steps.remove(*index);
    }
    !unused.is_empty()
}

/// Drop visits to the Auction House with nothing to buy, or only for quests the route never
/// hands in after. Returns whether any went.
fn drop_unused_purchases(simulator: &Simulator<'_>, start: &State, steps: &mut Vec<Step>) -> bool {
    if !steps
        .iter()
        .any(|step| matches!(step.inner(), Step::Auction(_)))
    {
        return false;
    }
    let before = improve::states_before(simulator, start, steps);
    let unused: Vec<usize> = steps
        .iter()
        .enumerate()
        .filter(|(_, step)| matches!(step.inner(), Step::Auction(_)))
        .filter(|(index, _)| {
            before.get(*index).is_some_and(|state| {
                !simulator.to_buy(state).iter().any(|(_, quest, ..)| {
                    steps[index + 1..]
                        .iter()
                        .any(|later| later.inner() == &Step::TurnIn(*quest))
                })
            })
        })
        .map(|(index, _)| index)
        .collect();
    for index in unused.iter().rev() {
        steps.remove(*index);
    }
    !unused.is_empty()
}

/// [`plan_with_progress`] before the binds it doesn't use are dropped.
fn plan_route(
    simulator: &Simulator<'_>,
    start: State,
    options: &PlanOptions,
    progress: &mut dyn FnMut(Progress),
) -> Plan {
    let size = options.segment_levels;
    let first = group::lowest_level(&start);
    let target = options.target_level.max(first);
    let span = f32::from(target.saturating_sub(first)).max(1.0);
    let segmented = size > 0 && target.saturating_sub(first) > size.saturating_sub(first % size);
    let long_share = if segmented && options.improve_passes > 0 {
        LONG_MOVES_SHARE
    } else {
        0.0
    };
    // A segment's share of the whole, and where it starts in it, by levels.
    let share = |from: u8, to: u8| {
        let offset = f32::from(from.saturating_sub(first)) / span * (1.0 - long_share);
        let width = f32::from(to.saturating_sub(from)).max(1.0) / span * (1.0 - long_share);
        (offset, width)
    };
    if size == 0 {
        let (offset, width) = share(first, target);
        return plan_segment(
            simulator,
            start,
            options,
            &[],
            false,
            &mut |inner: Progress| {
                progress(Progress {
                    done: offset + inner.done * width,
                    ..inner
                });
            },
        );
    }
    let mut whole = Plan {
        steps: Vec::new(),
        reports: Vec::new(),
        state: start.clone(),
        stop: StopReason::TargetLevel,
        improved_by: Some(0.0),
    };
    while group::lowest_level(&whole.state) < options.target_level {
        // Segments end at multiples of the size: 1-10, 10-20, or 13-20 from level 13.
        let end = (group::lowest_level(&whole.state) / size)
            .saturating_add(1)
            .saturating_mul(size)
            .min(options.target_level);
        let segment = PlanOptions {
            target_level: end,
            ..options.clone()
        };
        let (offset, width) = share(group::lowest_level(&whole.state), end);
        let part = plan_segment(
            simulator,
            whole.state.clone(),
            &segment,
            &whole.reports,
            end < options.target_level,
            &mut |inner: Progress| {
                progress(Progress {
                    done: offset + inner.done * width,
                    ..inner
                });
            },
        );
        let reached = group::lowest_level(&part.state) >= end;
        whole.steps.extend(part.steps);
        whole.reports.extend(part.reports);
        whole.state = part.state;
        whole.stop = part.stop;
        whole.improved_by = whole.improved_by.zip(part.improved_by).map(|(a, b)| a + b);
        if !reached || whole.stop != StopReason::TargetLevel {
            break;
        }
    }
    if options.improve_passes == 0 {
        return whole;
    }
    // Segments can't reach back across their ends: long moves over the whole route can take
    // an accept back to a giver passed in an earlier segment.
    let level = group::lowest_level(&whole.state);
    let mut steps = improve::improve(
        simulator,
        &start,
        whole.steps.clone(),
        options,
        improve::Moves::Long,
        &mut |_, scanned| {
            progress(Progress {
                from_level: first,
                to_level: target,
                level,
                stage: Stage::LongMoves,
                done: 1.0 - long_share + scanned * long_share,
            });
        },
    );
    if steps.iter().any(|step| {
        matches!(
            step,
            Step::Grind(..) | Step::Earn(..) | Step::Alone(..) | Step::Auction(_)
        )
    }) {
        let before = improve::states_before(simulator, &start, &steps);
        improve::drop_idle_steps(simulator, &mut steps, &before);
    }
    if let Ok((state, reports)) = simulator.run_from(start, &steps) {
        whole.improved_by = whole
            .improved_by
            .map(|saved| saved + whole.state.time - state.time);
        whole.steps = steps;
        whole.reports = reports;
        whole.state = state;
    }
    whole
}

/// The zone a route was working in when its `reports` end ([`Planner::working`]): where its
/// last quest step was. A segment goes on with it: the Tauren Druid and Orc Rogue's 6-10
/// ended with the druid's training in Mulgore, their quests left in Tirisfal Glades.
fn work_zone(simulator: &Simulator<'_>, reports: &[StepReport]) -> Option<UiMapId> {
    let data = simulator.world().data;
    reports
        .iter()
        .rev()
        .filter(|report| {
            matches!(
                report.step,
                Step::Accept(_) | Step::Complete(_) | Step::TurnIn(_) | Step::Grind(..)
            )
        })
        .find_map(|report| travel_cost::zone(data, &report.position))
}

/// Plan one segment: the greedy route to the target, then the improvement pass over it.
/// `progress.done` runs from 0 to 1 over the segment. `earlier`: the route before it, whose
/// working zone it goes on with ([`work_zone`]) and whose zones the zone sweep counts as left
/// ([`sweep::zones_left`]). `followed`: another segment comes after this one.
fn plan_segment(
    simulator: &Simulator<'_>,
    start: State,
    options: &PlanOptions,
    earlier: &[StepReport],
    followed: bool,
    progress: &mut dyn FnMut(Progress),
) -> Plan {
    let working = work_zone(simulator, earlier);
    let (left, last_zone) = match options.strategy {
        Strategy::ZoneSweep => sweep::zones_left(simulator.world().data, earlier),
        Strategy::Greedy => (BTreeMap::new(), None),
    };
    let from_level = group::lowest_level(&start);
    let to_level = options.target_level;
    let passes = improve::passes(options);
    let planning_share = if passes == 0 { 1.0 } else { PLANNING_SHARE };
    let span = f32::from(to_level.saturating_sub(from_level)).max(1.0);
    let mut on_level = |level: u8| {
        progress(Progress {
            from_level,
            to_level,
            level,
            stage: Stage::Planning,
            done: (f32::from(level.saturating_sub(from_level)) / span).min(1.0) * planning_share,
        });
    };
    let mut planner = Planner {
        simulator,
        options,
        state: start.clone(),
        steps: Vec::new(),
        reports: Vec::new(),
        unusable: BTreeSet::new(),
        on_the_way: false,
        handing_in: false,
        stretch: (0, 0),
        on_level: Some(&mut on_level),
        dungeons: Dungeons::new(simulator, options, &start),
        working,
        left,
        last_zone,
        wholes: RefCell::default(),
        follow_ups: RefCell::default(),
    };
    planner.drop_unwanted();
    planner.settle_timed();
    let stop = planner.run();
    let greedy = Plan {
        steps: planner.steps,
        reports: planner.reports,
        state: planner.state,
        stop,
        improved_by: None,
    };
    if options.improve_passes == 0 {
        return greedy;
    }
    let level = group::lowest_level(&greedy.state);
    let mut steps = improve::improve_segment(
        simulator,
        &start,
        greedy.steps.clone(),
        options,
        improve::Moves::All,
        followed,
        &mut |pass, scanned| {
            progress(Progress {
                from_level,
                to_level,
                level,
                stage: Stage::Improving { pass, passes },
                done: PLANNING_SHARE
                    + (1.0 - PLANNING_SHARE) * (f32::from(pass - 1) + scanned)
                        / f32::from(passes.max(1)),
            });
        },
    );
    // Moves can reach the target level sooner: drop the steps after it, but not the training
    // done right at the level-up.
    let mut before = Vec::with_capacity(steps.len() + 1);
    let mut state = start.clone();
    before.push(state.clone());
    for step in &steps {
        if simulator.step(&mut state, step).is_err() {
            break;
        }
        before.push(state.clone());
    }
    improve::cut_after_target(&mut steps, &before, options.target_level);
    improve::drop_idle_steps(simulator, &mut steps, &before);
    match simulator.run_from(start, &steps) {
        Ok((state, reports)) => Plan {
            improved_by: Some(greedy.state.time - state.time),
            steps,
            reports,
            state,
            stop,
        },
        Err(_) => greedy,
    }
}

struct Planner<'a, 'w> {
    simulator: &'a Simulator<'w>,
    options: &'a PlanOptions,
    state: State,
    steps: Vec<Step>,
    reports: Vec<StepReport>,
    /// Quests that failed to simulate (unreachable targets and similar).
    unusable: BTreeSet<QuestId>,
    /// Set while picking up quests on the way, so those accepts don't look again.
    on_the_way: bool,
    /// Set while going straight to hand in what spoils ([`Planner::hand_in_spoiling`]).
    handing_in: bool,
    /// Extra levels above `max_levels_above` allowed because nothing within it was left,
    /// and the character level that was at: (extra, level). Back to none on a level-up.
    stretch: (u8, u8),
    /// Told the route's level as it rises, for a progress display.
    on_level: Option<&'a mut dyn FnMut(u8)>,
    dungeons: Dungeons,
    /// The zone the route is working in, finished before it moves on to another
    /// ([`PlanOptions::finish_zone`]): where it last moved on to on purpose. Errands and the
    /// quests picked up next to them don't change it: a training trip to Mulgore, with quests
    /// left in Tirisfal Glades, goes back to them.
    working: Option<UiMapId>,
    /// In the zone sweep, how many times the route has left each zone it worked in, earlier
    /// segments included ([`sweep::zones_left`]): going back weighs ([`Sweep::return_seconds`]).
    left: BTreeMap<UiMapId, u16>,
    /// In the zone sweep, the zone the route last worked in.
    last_zone: Option<UiMapId>,
    /// Trials of whole quests from the current state ([`Planner::whole`]), emptied whenever a
    /// step changes it.
    wholes: RefCell<BTreeMap<QuestId, Option<Trial>>>,
    /// In the zone sweep, what the follow-ups a quest opens give once it is handed in
    /// ([`Planner::opened`]), by quest, how far above the character they may be and the
    /// group's level: kept while the route moves on, as they begin where the quest ends.
    follow_ups: RefCell<BTreeMap<(QuestId, u8, u8), Option<Trial>>>,
}

/// The dungeons planned, and where the planner is with them.
#[derive(Debug, Default)]
struct Dungeons {
    blocks: Vec<dungeon::Block>,
    /// Quests a block gave up on: nothing for them could be done from where it was.
    dropped: BTreeSet<QuestId>,
    /// Dungeons whose run failed. Those run are in the state (`MemberState::ran`).
    no_run: BTreeSet<DungeonId>,
    /// Summoning items that couldn't be got (`Step::Fetch` failed): runs go without their
    /// bosses.
    no_fetch: BTreeSet<ItemId>,
    /// Along the way: the quests of dungeons whose level isn't reached yet, and the chains to
    /// them, taken when passed ([`dungeon::Block::gather`]). Worked out each round.
    along: BTreeSet<QuestId>,
    /// While a block is on: the only quests to take, do and hand in, and those carried to the
    /// run, not worked before it.
    focus: Option<Focus>,
    /// A guide for dungeons alone: done when the blocks are.
    alone: bool,
}

#[derive(Debug, Clone)]
struct Focus {
    quests: BTreeSet<QuestId>,
    for_the_run: BTreeSet<QuestId>,
}

impl Dungeons {
    fn new(simulator: &Simulator<'_>, options: &PlanOptions, start: &State) -> Self {
        Self {
            blocks: dungeon::blocks(simulator, &options.dungeons, &options.skip, start),
            alone: dungeon::alone(&options.dungeons),
            ..Self::default()
        }
    }
}

/// The highest a quest's mobs may be above the character ([`sim::World::quest_difficulty`]),
/// however little is left to do, whatever the settings: the player, "+4 is a lot even for
/// non-elite mobs. We should prefer -2, neutral 0, hard cap +2".
pub const MAX_ABOVE: u8 = sim::simulator::MAX_LEVELS_ABOVE;

/// Quests up to this many levels below those they are for count for a little more
/// ([`PlanOptions::above_level_factor`]): -2 is preferred.
pub const PREFERRED_BELOW: u8 = 2;

/// The level cap.
const MAX_LEVEL: u8 = 60;

/// Camps simulated when the route grinds ([`Planner::grind`]): the quickest this many by the
/// simulator's estimate.
const GRIND_TRIALS: usize = 3;

/// The most kills the route makes for a standing its quests left short ([`Planner::
/// earn_standing`]): 150 with Timbermaw Hold at 5 a kill. Further short, it isn't done.
const MAX_EARN_KILLS: f32 = 30.0;

/// The longest walk to a camp the route kills at for a standing ([`Planner::earn_standing`]):
/// the camp where the last quest's kills were, or the next one along.
const EARN_APPROACH_SECONDS: f32 = 90.0;

/// How near, in a straight line, a spawn of a mob whose kills give the standing must be for
/// its camp to be simulated ([`Planner::earn_standing`]): 90 seconds' run and some.
const EARN_YARDS: f32 = 700.0;

/// Simulated outcome of some steps.
#[derive(Debug, Clone, Copy)]
struct Trial {
    seconds: f32,
    /// The XP gained, as the planner weighs it ([`group::xp_value`]).
    xp: f32,
    /// Part of `seconds` spent travelling.
    travel: f32,
    /// The first step's trip to where its work began ([`sim::StepReport::approach_seconds`]).
    approach: f32,
    /// What the travel counts for beyond its time ([`PlanOptions::travel_cost`]): judged, not
    /// spent.
    penalty: f32,
    /// Where the steps end.
    end: Position,
    /// Where the first step ends: the giver of a quest to take, the last place of its work,
    /// the ender of one to hand in.
    first_end: Position,
}

impl Trial {
    fn efficiency(&self) -> f32 {
        self.xp / (self.seconds + self.penalty).max(1.0)
    }

    /// These steps, then those of `after`, which begin where these end.
    fn then(&self, after: &Trial) -> Trial {
        Trial {
            seconds: self.seconds + after.seconds,
            xp: self.xp + after.xp,
            travel: self.travel + after.travel,
            approach: self.approach,
            penalty: self.penalty + after.penalty,
            end: after.end,
            first_end: self.first_end,
        }
    }
}

impl<'w> Planner<'_, 'w> {
    fn run(&mut self) -> StopReason {
        let mut reported = 0;
        loop {
            if group::lowest_level(&self.state) != reported {
                reported = group::lowest_level(&self.state);
                if let Some(on_level) = self.on_level.as_mut() {
                    on_level(reported);
                }
            }
            // A dungeon block first, once its level is reached: carried on past the target, so
            // its hand-ins come with it.
            self.dungeons.focus = None;
            match self.next_block() {
                Some(dungeon::Next::Run(id)) => {
                    if self.steps.len() >= self.options.max_steps {
                        return StopReason::StepLimit;
                    }
                    // Nothing picked up on the way there either.
                    self.dungeons.focus = Some(Focus {
                        quests: BTreeSet::new(),
                        for_the_run: BTreeSet::new(),
                    });
                    if !self.go_do(Step::Dungeon(id)) {
                        self.dungeons.no_run.insert(id);
                    }
                    self.dungeons.focus = None;
                    continue;
                }
                // A boss's summoning item, right before the run (Gahz'rilla's mallet).
                Some(dungeon::Next::Fetch(item)) => {
                    if self.steps.len() >= self.options.max_steps {
                        return StopReason::StepLimit;
                    }
                    self.dungeons.focus = Some(Focus {
                        quests: BTreeSet::new(),
                        for_the_run: BTreeSet::new(),
                    });
                    if !self.go_do(Step::Fetch(item)) {
                        self.dungeons.no_fetch.insert(item);
                    }
                    self.dungeons.focus = None;
                    continue;
                }
                Some(dungeon::Next::Quests {
                    quests,
                    for_the_run,
                }) => {
                    self.dungeons.focus = Some(Focus {
                        quests,
                        for_the_run,
                    });
                }
                None if self.dungeons.alone => return StopReason::DungeonsDone,
                None => {}
            }
            self.dungeons.along = self.along_the_way();
            if group::lowest_level(&self.state) >= self.options.target_level
                && self.dungeons.focus.is_none()
            {
                return StopReason::TargetLevel;
            }
            if self.stretch.0 > 0 && self.stretch.1 != group::lowest_level(&self.state) {
                self.stretch = (0, group::lowest_level(&self.state));
            }
            if self.steps.len() >= self.options.max_steps {
                return StopReason::StepLimit;
            }
            // Local work first: quests a short walk away come after, so their givers don't
            // pull the route away from work that is still nearby.
            let here = self.pick_up(self.options.here_seconds, usize::MAX);
            let worked = self.work_nearby();
            let turned_in = self.turn_in_nearby();
            // One at a time: the next cycle works the new quest before walking off for another.
            let picked = self.pick_up(self.options.pickup_seconds, 1);
            // Errands once local work is done: flight paths to get a short walk away, and a
            // training trip when one is due.
            let learned = !(here || worked || turned_in || picked)
                && (self.get_flight_paths(self.options.flight_detour_seconds)
                    || self.buy_at_auction(self.options.auction_detour_seconds)
                    || self.train_trip());
            if self.dungeons.focus.is_some() {
                if !(here || worked || turned_in || picked || learned) && !self.move_on_focus() {
                    // Nothing for the block can be done from here: leave those quests out.
                    if let Some(focus) = self.dungeons.focus.take() {
                        self.dungeons.dropped.extend(focus.quests);
                    }
                }
                continue;
            }
            if !(here || worked || turned_in || picked || learned) && !self.move_on() {
                // The last steps may have reached the target on their own.
                if group::lowest_level(&self.state) >= self.options.target_level {
                    return StopReason::TargetLevel;
                }
                // Nothing left within the level window: look one level higher.
                if self.levels_above() < MAX_ABOVE {
                    self.stretch = (self.stretch.0 + 1, group::lowest_level(&self.state));
                    continue;
                }
                // Nothing worth a trip from here, even higher: move on to the best quest
                // within the level window, wherever it is.
                if self.travel_on() {
                    continue;
                }
                // Nothing anywhere: grind to the next level, which opens quests.
                if self.grind() {
                    continue;
                }
                return StopReason::NothingToDo;
            }
        }
    }

    /// When no quest is worth it from here: accept the best one within the level window
    /// wherever it is, its trip there counted, so the route moves on to a new area rather
    /// than stop. A zone's flight point isn't known before the first visit, so the first trip
    /// there is a long run, which no quest is worth on its own; the quests after it are close.
    ///
    /// The log's quests count here too, on what they are worth like any other, gray ones as
    /// well: quest XP on Forever falls to half, never below.
    fn travel_on(&mut self) -> bool {
        let stretched = self.stretch;
        self.stretch = (0, group::lowest_level(&self.state));
        let mut options: Vec<(f32, Step)> = self
            .worth(0.0)
            .into_iter()
            .map(|(id, efficiency)| (efficiency, Step::Accept(id)))
            .collect();
        options.extend(self.log_trips());
        options.retain(|(efficiency, _)| *efficiency > 0.0);
        let moved = match best_option(options) {
            Some(step @ Step::Accept(_)) => self.apply(step) && self.move_to_here(),
            Some(step) => self.move_to(step),
            None => false,
        };
        if !moved {
            self.stretch = stretched;
        }
        moved
    }

    /// Target level (for everyone, with no dungeon block on) or step limit reached: stop
    /// adding steps.
    fn done(&self) -> bool {
        (group::lowest_level(&self.state) >= self.options.target_level
            && self.dungeons.focus.is_none())
            || self.steps.len() >= self.options.max_steps
    }

    /// What the first dungeon block whose level is reached wants next. Blocks go in order: a
    /// later one waits until the one before is done. Several dungeons now go together
    /// ([`Planner::next_together`]).
    fn next_block(&self) -> Option<dungeon::Next> {
        if self.dungeons.alone && self.dungeons.blocks.len() > 1 {
            return self.next_together();
        }
        let level = group::lowest_level(&self.state);
        for block in &self.dungeons.blocks {
            if level < block.level {
                return None;
            }
            let elsewhere = self.carried_elsewhere(block.dungeon);
            if let Some(next) = block.next(&self.block_view(block, &elsewhere)) {
                return Some(next);
            }
        }
        None
    }

    /// Several dungeons now, as a player does a dungeon evening (the player chose "Gather
    /// all, run back to back" over one dungeon at a time, which hearthed back to Undercity
    /// between Scarlet Monastery's wings): every quest and chain for the runs still to come
    /// first, then the runs one after another, in the order planned, then the hand-ins and
    /// what follows on. A chain through another run still to come waits for it, and that
    /// dungeon is run first: its quest is handed in between the runs.
    fn next_together(&self) -> Option<dungeon::Next> {
        let blocks = &self.dungeons.blocks;
        let elsewhere: Vec<BTreeSet<QuestId>> = blocks
            .iter()
            .map(|block| self.carried_elsewhere(block.dungeon))
            .collect();
        let views: Vec<dungeon::View<'_, '_>> = blocks
            .iter()
            .zip(&elsewhere)
            .map(|(block, elsewhere)| self.block_view(block, elsewhere))
            .collect();
        let pending: Vec<bool> = blocks
            .iter()
            .zip(&views)
            .map(|(block, view)| block.pending(view))
            .collect();
        // What the other runs still to come do, for each block.
        let waiting = |index: usize| -> BTreeSet<QuestId> {
            blocks
                .iter()
                .enumerate()
                .filter(|(other, _)| *other != index && pending[*other])
                .flat_map(|(_, block)| block.inside.iter().chain(&block.starts).copied())
                .collect()
        };
        // Every quest and chain for the runs to come.
        let mut quests = BTreeSet::new();
        let mut for_the_run = BTreeSet::new();
        for (index, block) in blocks.iter().enumerate() {
            if pending[index] {
                quests.extend(block.gather_before(&views[index], &waiting(index)));
                for_the_run.extend(block.inside.iter().copied());
            }
        }
        if !quests.is_empty() {
            return Some(dungeon::Next::Quests {
                quests,
                for_the_run,
            });
        }
        // The next run: the first in order whose chains wait for no other run, else the first.
        let due: Vec<usize> = (0..blocks.len()).filter(|&index| pending[index]).collect();
        let first = due
            .iter()
            .copied()
            .find(|&index| !blocks[index].waits_for(&views[index], &waiting(index)))
            .or_else(|| due.first().copied());
        if let Some(next) = first.and_then(|index| blocks[index].run_next(&views[index])) {
            return Some(next);
        }
        // Then every hand-in, and what follows on.
        let mut quests = BTreeSet::new();
        let mut for_the_run = BTreeSet::new();
        for (block, view) in blocks.iter().zip(&views) {
            let gather = block.gather(view);
            if !gather.is_empty() {
                for_the_run.extend(block.inside.iter().copied());
            }
            quests.extend(gather);
            quests.extend(block.after(view));
        }
        (!quests.is_empty()).then_some(dungeon::Next::Quests {
            quests,
            for_the_run,
        })
    }

    /// What `block` sees of the plan, with the quests carried to other runs (`elsewhere`,
    /// [`Planner::carried_elsewhere`]).
    fn block_view<'v>(
        &'v self,
        block: &dungeon::Block,
        elsewhere: &'v BTreeSet<QuestId>,
    ) -> dungeon::View<'v, 'w> {
        dungeon::View {
            simulator: self.simulator,
            state: &self.state,
            skip: &self.options.skip,
            dropped: &self.dungeons.dropped,
            no_run: self.dungeons.no_run.contains(&block.dungeon),
            no_fetch: &self.dungeons.no_fetch,
            elsewhere,
        }
    }

    /// The quests of the dungeons ahead (their level not reached yet) and the chains to them:
    /// taken when passed, "pick up quests while we do other stuff".
    fn along_the_way(&self) -> BTreeSet<QuestId> {
        let level = group::lowest_level(&self.state);
        let mut along = BTreeSet::new();
        for block in &self.dungeons.blocks {
            if level >= block.level {
                continue;
            }
            let elsewhere = self.carried_elsewhere(block.dungeon);
            along.extend(block.gather(&self.block_view(block, &elsewhere)));
        }
        along
    }

    /// The quests in the log with objectives still to do on the runs to come of dungeons other
    /// than `dungeon`: Into the Scarlet Monastery, after the Library, still needs the Armory's
    /// Herod. Hearts of Zeal, done in the first wing, needs no other.
    fn carried_elsewhere(&self, dungeon: DungeonId) -> BTreeSet<QuestId> {
        let world = self.simulator.world();
        let mut carried = BTreeSet::new();
        for block in &self.dungeons.blocks {
            if block.dungeon == dungeon
                || dungeon::ran(&self.state, block.dungeon)
                || self.dungeons.no_run.contains(&block.dungeon)
            {
                continue;
            }
            let Some(found) = world.data.dungeon(block.dungeon) else {
                continue;
            };
            for active in self
                .state
                .members
                .iter()
                .flat_map(|character| &character.log)
            {
                let left_inside = block.inside.contains(&active.id)
                    && world.data.quest(active.id).is_some_and(|quest| {
                        quest.objectives.iter().zip(&active.progress).any(
                            |(objective, progress)| {
                                world.done_inside(found, objective)
                                    && *progress + 1e-3 < f32::from(objective.count())
                            },
                        )
                    });
                if left_inside {
                    carried.insert(active.id);
                }
            }
        }
        carried
    }

    /// Carried to a dungeon's run, not worked before it: one of its quests with objectives
    /// done inside, while the run is still to come.
    fn carried(&self, id: QuestId) -> bool {
        self.dungeons.blocks.iter().any(|block| {
            block.inside.contains(&id)
                && !dungeon::ran(&self.state, block.dungeon)
                && !self.dungeons.no_run.contains(&block.dungeon)
        })
    }

    /// Whether a dungeon block is on and wants this quest.
    fn in_focus(&self, id: QuestId) -> bool {
        self.dungeons
            .focus
            .as_ref()
            .is_some_and(|focus| focus.quests.contains(&id))
    }

    /// An elite quest the group isn't levelled for yet ([`group::elite_above`]): not taken, and
    /// in the log not worked. A ticked dungeon's quests, taken along the way or in its block,
    /// are the player's choice.
    fn elite_held(&self, state: &State, id: QuestId) -> bool {
        !self.in_focus(id)
            && !self.dungeons.along.contains(&id)
            && group::elite_above(self.simulator, self.options, state, id)
    }

    /// Apply `step`, after the steps of its quest it waits for ([`Planner::steps_first`]).
    fn apply(&mut self, step: Step) -> bool {
        for first in self.steps_first(&self.state, &step) {
            if !self.apply_one(first) {
                return false;
            }
        }
        self.apply_one(step)
    }

    /// What working a quest waits for, in `state`: each of its steps not handed in yet
    /// ([`model::Quest::parent`]) taken, worked and handed in. Mokk the Savage, whose heart Fin
    /// Fizracket's Stranglethorn Fever asks for, comes only once Witch Doctor Unbagwa has the
    /// Gorilla Fangs his own Stranglethorn Fever asks for.
    fn steps_first(&self, state: &State, step: &Step) -> Vec<Step> {
        let Step::Complete(id) = step else {
            return Vec::new();
        };
        let data = self.simulator.world().data;
        let mut steps = Vec::new();
        for child in self.simulator.pending_steps(state, *id) {
            if !state.members.iter().any(|character| character.has(child)) {
                steps.push(Step::Accept(child));
            }
            let work = data
                .quest(child)
                .is_some_and(|quest| !quest.objectives.is_empty());
            if work && !self.simulator.is_complete(state, child) {
                steps.push(Step::Complete(child));
            }
            steps.push(Step::TurnIn(child));
        }
        steps
    }

    fn apply_one(&mut self, step: Step) -> bool {
        // What an item that spoils leaves no time for: passed by on the way, else done after
        // handing it in.
        if !self.spoils_during(&step).is_empty() {
            if self.on_the_way {
                return false;
            }
            self.hand_in_spoiling(&step);
        }
        // One character's errand some way off, done alone when that is quicker.
        if !self.handing_in
            && let Some(steps) = self.errand_alone(&step)
        {
            return steps.into_iter().all(|step| self.apply_one(step));
        }
        // Nothing on the way of a step done alone, or while someone is away, or of a hand-in
        // that can't wait.
        let apart = matches!(step, Step::Alone(..)) || self.state.away.is_some() || self.handing_in;
        if !apart {
            self.errands_on_the_way(&step);
            self.pick_up_for_the_kills(&step);
            self.pick_up_on_the_way(&step);
            self.hand_in_spoiling(&step);
        }
        self.wholes.get_mut().clear();
        match self.simulator.step(&mut self.state, &step) {
            Ok(report) => {
                let training = matches!(
                    step,
                    Step::Train(_) | Step::FlightPath(_) | Step::SetHearth(_) | Step::Auction(_)
                );
                let accepted = match step {
                    Step::Accept(id) => Some(id),
                    _ => None,
                };
                let earning = matches!(step, Step::Earn(..));
                self.note_zone(&step, &report.position);
                self.steps.push(step);
                self.reports.push(report);
                if let Some(id) = accepted {
                    self.rush(id);
                }
                // New ranks may have unlocked with this step's XP. Not while picking up quests
                // on the way to another step: that step may be the training itself.
                if !training && !self.on_the_way && self.state.away.is_none() {
                    self.train();
                    self.get_flight_paths(self.options.here_seconds);
                    self.buy_at_auction(self.options.here_seconds);
                    self.bind_here();
                    if !earning {
                        self.earn_standing();
                    }
                }
                true
            }
            Err(_) => {
                if let Step::Accept(id) | Step::Complete(id) | Step::TurnIn(id) = step {
                    self.unusable.insert(id);
                }
                false
            }
        }
    }

    /// The quests holding an item that spoils ([`sim::Spoiling`]: the Undamaged Venom Sac, 30
    /// minutes) that couldn't be handed in by its [`sim::Spoiling::latest`] after `step`. Before
    /// someone leaves on an errand alone, all of them: nobody hands in until everyone is back.
    fn spoils_during(&self, step: &Step) -> Vec<QuestId> {
        if self.handing_in || self.state.away.is_some() {
            return Vec::new();
        }
        let own = quest_of(step.inner());
        let mut latest: BTreeMap<QuestId, f32> = BTreeMap::new();
        for character in &self.state.members {
            for (id, spoiling) in &character.spoiling {
                if Some(*id) != own {
                    let at = latest.entry(*id).or_insert(f32::INFINITY);
                    *at = at.min(spoiling.latest());
                }
            }
        }
        if latest.is_empty() {
            return Vec::new();
        }
        let mut after = self.state.clone();
        match self.simulator.step(&mut after, step) {
            Ok(_) => {}
            Err(StepError::TimeExpired(_)) => return latest.into_keys().collect(),
            // It fails on its own account.
            Err(_) => return Vec::new(),
        }
        latest
            .into_iter()
            .filter(|(id, latest)| {
                let mut state = after.clone();
                let handed_in = self
                    .hand_in_steps(&state, *id)
                    .iter()
                    .all(|step| self.simulator.step(&mut state, step).is_ok());
                !(handed_in && state.time <= *latest)
            })
            .map(|(id, _)| id)
            .collect()
    }

    /// Hand in first what would spoil during `step` ([`Planner::spoils_during`]), going
    /// straight there. Too far to make it: the quest is dropped, so its clock can't block the
    /// plan, as a timed one's.
    fn hand_in_spoiling(&mut self, step: &Step) {
        for id in self.spoils_during(step) {
            self.handing_in = true;
            let handed_in = self
                .hand_in_steps(&self.state, id)
                .into_iter()
                .all(|step| self.apply_one(step));
            if !handed_in {
                self.apply_one(Step::Abandon(id));
            }
            self.handing_in = false;
        }
    }

    /// What is left of a quest in the log: its work, unless it is done, and the hand-in.
    fn hand_in_steps(&self, state: &State, id: QuestId) -> Vec<Step> {
        let mut steps = Vec::new();
        if !self.simulator.is_complete(state, id) {
            steps.push(Step::Complete(id));
        }
        steps.push(Step::TurnIn(id));
        steps
    }

    /// Time and XP of some steps from the current state. Kills on the way are left out: they
    /// are work for other quests, done a little earlier.
    /// The trial of quest `id` whole, accepted, worked and handed in, from the current state:
    /// picking up, finishing a zone and moving on judge the same quests again from where the
    /// route stands (in the zone sweep, again for each level the window widens).
    fn whole(&self, id: QuestId) -> Option<Trial> {
        if let Some(trial) = self.wholes.borrow().get(&id) {
            return *trial;
        }
        let trial = self.trial(&[Step::Accept(id), Step::Complete(id), Step::TurnIn(id)]);
        self.wholes.borrow_mut().insert(id, trial);
        trial
    }

    fn trial(&self, steps: &[Step]) -> Option<Trial> {
        self.trial_from(self.state.clone(), steps)
            .map(|(trial, _)| trial)
    }

    /// [`Planner::trial`] from `state`, with the state the steps leave.
    fn trial_from(&self, mut state: State, steps: &[Step]) -> Option<(Trial, State)> {
        let weights = self.xp_weights();
        let data = self.simulator.world().data;
        let cost = &self.options.travel_cost;
        let mut seconds = 0.0;
        let mut xp = 0.0;
        let mut travel = 0.0;
        let mut approach = None;
        let mut penalty = 0.0;
        let mut first_end = None;
        for step in steps {
            let first = self.steps_first(&state, step);
            for step in first.iter().chain([step]) {
                let from = state.position;
                let report = self.simulator.step(&mut state, step).ok()?;
                approach.get_or_insert(report.approach_seconds);
                seconds += report.seconds - report.en_route_seconds;
                xp += group::xp_value(&report, &weights);
                travel += report.travel_seconds;
                penalty += cost.extra(data, &from, &report);
            }
            first_end.get_or_insert(state.position);
        }
        let trial = Trial {
            seconds,
            xp,
            travel,
            approach: approach.unwrap_or(0.0),
            penalty,
            end: state.position,
            first_end: first_end.unwrap_or(state.position),
        };
        Some((trial, state))
    }

    /// Turning in `id`, then the other finished quests a short walk from there, nearest first,
    /// as `turn_in_nearby` does on arrival: one trip counts for all of them. Four quests to
    /// hand in at Thunder Bluff are worth the flight together, though none is alone.
    /// With the state the trip leaves.
    fn turn_in_trip(&self, id: QuestId) -> Option<(Trial, State)> {
        let weights = self.xp_weights();
        let data = self.simulator.world().data;
        let cost = &self.options.travel_cost;
        let mut state = self.state.clone();
        let from = state.position;
        let first = self.simulator.step(&mut state, &Step::TurnIn(id)).ok()?;
        let mut trip = Trial {
            seconds: 0.0,
            xp: 0.0,
            travel: 0.0,
            approach: first.approach_seconds,
            penalty: 0.0,
            end: state.position,
            first_end: state.position,
        };
        let mut add = |from: &Position, report: &StepReport| {
            trip.seconds += report.seconds - report.en_route_seconds;
            trip.xp += group::xp_value(report, &weights);
            trip.travel += report.travel_seconds;
            trip.penalty += cost.extra(data, from, report);
        };
        add(&from, &first);
        let mut left: Vec<QuestId> = self
            .finished()
            .into_iter()
            .filter(|other| *other != id)
            .collect();
        loop {
            let nearest = left
                .iter()
                .enumerate()
                .filter_map(|(index, other)| {
                    let mut after = state.clone();
                    let report = self
                        .simulator
                        .step(&mut after, &Step::TurnIn(*other))
                        .ok()?;
                    (report.travel_seconds <= self.options.turn_in_seconds)
                        .then_some((index, after, report))
                })
                .min_by(|a, b| a.2.seconds.total_cmp(&b.2.seconds));
            let Some((index, after, report)) = nearest else {
                break;
            };
            add(&state.position, &report);
            state = after;
            left.remove(index);
        }
        trip.end = state.position;
        Some((trip, state))
    }

    /// Efficiency of a quest as a detour from the current route: the trip to the giver there
    /// and back, the objectives as simulated, and the turn-in as a detour (there and back)
    /// from the nearest place another quest in the log is turned in.
    /// `None` for timed quests, which go straight to the turn-in anyway.
    fn marginal_efficiency(&self, id: QuestId) -> Option<f32> {
        self.detour_efficiency(id, self.state.clone(), 0.0, true)
    }

    /// Like [`Planner::marginal_efficiency`], from `state` plus `extra` seconds; the trip to the
    /// giver counts there and back when `both_ways`.
    fn detour_efficiency(
        &self,
        id: QuestId,
        mut state: State,
        extra: f32,
        both_ways: bool,
    ) -> Option<f32> {
        let data = self.simulator.world().data;
        let quest = data.quest(id)?;
        if quest.time_limit.is_some() {
            return None;
        }
        let weights = self.xp_weights();
        let cost = &self.options.travel_cost;
        let mut seconds = extra;
        let mut penalty = cost.extra_travel(extra);
        let mut xp = 0.0;
        let accept = Step::Accept(id);
        let first = if self.simulator.world().children(id).is_empty() {
            Vec::new()
        } else {
            let mut accepted = state.clone();
            self.simulator.step(&mut accepted, &accept).ok()?;
            self.steps_first(&accepted, &Step::Complete(id))
        };
        for step in [accept.clone()]
            .into_iter()
            .chain(first)
            .chain([Step::Complete(id)])
        {
            let from = state.position;
            let report = self.simulator.step(&mut state, &step).ok()?;
            let own = report.seconds - report.en_route_seconds;
            // A detour to the giver: there and back, since the route continues from here.
            let ways = if both_ways && step == accept {
                2.0
            } else {
                1.0
            };
            seconds += ways * own;
            penalty += ways * cost.extra(data, &from, &report);
            xp += group::xp_value(&report, &weights);
        }
        let enders: Vec<_> = quest
            .ends
            .iter()
            .flat_map(|end| data.endpoint_positions(*end).iter().copied())
            .collect();
        let others: Vec<_> = group::logged(&state)
            .into_iter()
            .filter(|other| *other != id)
            .filter_map(|other| data.quest(other))
            .flat_map(|other| {
                other
                    .ends
                    .iter()
                    .flat_map(|end| data.endpoint_positions(*end).iter().copied())
            })
            .collect();
        let detour = others
            .iter()
            .flat_map(|from| {
                enders
                    .iter()
                    .filter_map(|to| self.simulator.travel_time(&state, from, to))
            })
            .min_by(f32::total_cmp)?;
        let from = state.position;
        let report = self.simulator.step(&mut state, &Step::TurnIn(id)).ok()?;
        let as_detour = 2.0 * detour + self.simulator.model().turn_in_seconds;
        if report.seconds <= as_detour {
            seconds += report.seconds;
            penalty += cost.extra(data, &from, &report);
        } else {
            seconds += as_detour;
            penalty += cost.extra_travel(2.0 * detour);
        }
        xp += group::xp_value(&report, &weights);
        Some(xp / (seconds + penalty).max(1.0))
    }

    /// Before a trip: accept quests whose giver is next to the path, when worth it as a detour
    /// (or worth carrying), nearest the start of the path first.
    fn pick_up_on_the_way(&mut self, step: &Step) {
        if self.on_the_way
            || self.done()
            || self.simulator.timed_active(&self.state)
            || !self.room()
        {
            return;
        }
        // Where the step goes, and the path there.
        let Some(segments) = self.run_segments(step) else {
            return;
        };
        let data = self.simulator.world().data;
        let reach = self.options.on_the_way_yards;
        let mut near: Vec<(usize, f32, QuestId, Position, f32)> = Vec::new();
        // The trip's own quest is done by the step itself: picking it up "on the way" would
        // make the step fail.
        let own = quest_of(step);
        for id in self.available() {
            if Some(id) == own {
                continue;
            }
            let Some(quest) = data.quest(id) else {
                continue;
            };
            if quest.time_limit.is_some() {
                continue;
            }
            for start in &quest.starts {
                for giver in data.endpoint_positions(*start) {
                    for (index, (from, to)) in segments.iter().enumerate() {
                        if let Some((offset, along)) = offset_along(from, to, giver)
                            && offset <= reach
                        {
                            near.push((index, along, id, *giver, offset));
                        }
                    }
                }
            }
        }
        near.sort_by(|a, b| a.0.cmp(&b.0).then(a.1.total_cmp(&b.1)).then(a.2.cmp(&b.2)));
        let params = self.simulator.model().travel;
        let threshold = self.threshold();
        let carry = self.carry();
        let mut seen = BTreeSet::new();
        self.on_the_way = true;
        for (_, _, id, giver, offset) in near {
            if !seen.insert(id) || !self.room() {
                continue;
            }
            let mut there = self.state.clone();
            there.position = giver;
            let detour = 2.0 * offset * params.winding / params.run_speed;
            let alone = self
                .trial(&[Step::Accept(id), Step::Complete(id), Step::TurnIn(id)])
                .is_some_and(|trial| self.judged(id, trial.efficiency()) >= carry);
            // A dungeon's quest or its chain, along the way: taken when passed.
            let worth = self.dungeons.along.contains(&id)
                || alone
                || self
                    .detour_efficiency(id, there, detour, false)
                    .is_some_and(|efficiency| self.judged(id, efficiency) >= threshold);
            if worth {
                self.apply(Step::Accept(id));
            }
        }
        self.on_the_way = false;
    }

    /// Before working a quest: accept the others that want the mobs it kills (those fought on
    /// the way too), so one visit to the camp does for all of them. Two rules keep this to
    /// quests worth fetching first:
    /// - The step and the quest together take less time with the quest taken first.
    /// - Its giver is a short walk away (`pickup_seconds`), or going by it costs less than the
    ///   fighting it saves.
    ///
    /// Pirate Hats Ahoy!, 26 s off in Steamwheedle Port, was left for after Southsea Shakedown's
    /// forty pirates, as nearby work comes before givers more than `here_seconds` away.
    fn pick_up_for_the_kills(&mut self, step: &Step) {
        let Step::Complete(own) = *step else {
            return;
        };
        if self.on_the_way || self.done() || self.simulator.timed_active(&self.state) {
            return;
        }
        let mut seen = BTreeSet::from([own]);
        while self.room()
            && let Some(id) = self.wants_the_kills(step, &seen)
        {
            seen.insert(id);
            if !self.apply(Step::Accept(id)) {
                break;
            }
        }
    }

    /// The nearest quest to take before `step` for the mobs it kills
    /// ([`Planner::pick_up_for_the_kills`]), none of `seen`.
    fn wants_the_kills(&self, step: &Step, seen: &BTreeSet<QuestId>) -> Option<QuestId> {
        let data = self.simulator.world().data;
        let run = |steps: &[Step]| {
            let mut state = self.state.clone();
            let reports: Option<Vec<StepReport>> = steps
                .iter()
                .map(|step| self.simulator.step(&mut state, step).ok())
                .collect();
            reports
        };
        let alone = run(std::slice::from_ref(step))?;
        let killed = killed(&alone);
        if killed.is_empty() {
            return None;
        }
        let seconds = |reports: &[StepReport]| reports.iter().map(|r| r.seconds).sum::<f32>();
        let travel = |reports: &[StepReport]| reports.iter().map(|r| r.travel_seconds).sum::<f32>();
        self.available()
            .into_iter()
            .filter(|id| !seen.contains(id))
            .filter(|&id| {
                data.quest(id).is_some_and(|quest| {
                    quest.time_limit.is_none() && self.simulator.world().wants_any(quest, &killed)
                })
            })
            .filter_map(|id| {
                let accept = self.trial(&[Step::Accept(id)])?;
                if !self.keeps_to_zone(&accept.end) || !self.worth_taking(id) {
                    return None;
                }
                let first = run(&[Step::Accept(id), step.clone(), Step::Complete(id)])?;
                let after = run(&[step.clone(), Step::Accept(id), Step::Complete(id)])?;
                let fighting = |reports: &[StepReport]| seconds(reports) - travel(reports);
                let way_round =
                    first[0].travel_seconds + first[1].approach_seconds - alone[0].approach_seconds;
                let close = accept.seconds <= self.options.pickup_seconds;
                (seconds(&first) < seconds(&after)
                    && (close || way_round < fighting(&after) - fighting(&first)))
                .then_some((accept.seconds, id))
            })
            .min_by(|a, b| a.0.total_cmp(&b.0).then(a.1.cmp(&b.1)))
            .map(|(_, id)| id)
    }

    /// Whether quest `id` is worth doing by itself: to the zone sweep
    /// ([`Planner::sweep_takes`]) or against grinding; a planned dungeon's always is.
    fn worth_taking(&self, id: QuestId) -> bool {
        self.in_focus(id)
            || self.dungeons.along.contains(&id)
            || (self.sweeping() && self.sweep_takes(id))
            || self
                .whole(id)
                .is_some_and(|trial| self.judged(id, trial.efficiency()) >= self.threshold())
    }

    /// A timed quest goes straight to its objectives and turn-in, with nothing in between.
    /// It was only accepted because a trial of exactly that fits the limit.
    /// Timed quests already in the log (re-planning from a snapshot): finish them now if there
    /// is still time, otherwise abandon them, so the clock running out can't block the plan.
    fn settle_timed(&mut self) {
        let timed: Vec<QuestId> = group::logged(&self.state)
            .into_iter()
            .filter(|id| {
                self.simulator
                    .world()
                    .data
                    .quest(*id)
                    .is_some_and(|quest| quest.time_limit.is_some())
            })
            .collect();
        for id in timed {
            self.rush(id);
        }
    }

    fn rush(&mut self, id: QuestId) {
        let timed = self
            .simulator
            .world()
            .data
            .quest(id)
            .is_some_and(|quest| quest.time_limit.is_some());
        if !timed {
            return;
        }
        let done = self.simulator.is_complete(&self.state, id) || self.apply(Step::Complete(id));
        if !(done && self.apply(Step::TurnIn(id))) {
            self.apply(Step::Abandon(id));
        }
    }

    /// Get the flight paths of flight masters within `reach_seconds`, nearest first. Returns
    /// whether any was got.
    fn get_flight_paths(&mut self, reach_seconds: f32) -> bool {
        let mut got = false;
        if self.simulator.timed_active(&self.state) {
            return false;
        }
        loop {
            // Only flight masters a run of the detour could reach are worth a trial.
            let reach = reach_seconds * self.simulator.model().travel.run_speed * 2.0;
            let data = self.simulator.world().data;
            let best = self
                .simulator
                .flight_masters(&self.state)
                .into_iter()
                .filter(|(npc, _)| {
                    data.npc(*npc).is_some_and(|npc| {
                        npc.spawns.iter().any(|spawn| {
                            spawn
                                .distance(&self.state.position)
                                .is_some_and(|distance| distance <= reach)
                        })
                    })
                })
                .filter_map(|(npc, _)| Some((npc, self.trial(&[Step::FlightPath(npc)])?.seconds)))
                .filter(|(_, seconds)| *seconds <= reach_seconds)
                .min_by(|a, b| a.1.total_cmp(&b.1).then(a.0.cmp(&b.0)));
            match best {
                Some((npc, _)) if self.apply(Step::FlightPath(npc)) => got = true,
                _ => return got,
            }
        }
    }

    /// Buy what quests in the log need from the Auction House at the nearest auctioneer, when
    /// one is within `reach_seconds`. Returns whether anything was bought.
    fn buy_at_auction(&mut self, reach_seconds: f32) -> bool {
        if self.simulator.timed_active(&self.state) || !self.shopping(&self.state) {
            return false;
        }
        // Only auctioneers a run of the detour could reach are worth a trial.
        let reach = reach_seconds * self.simulator.model().travel.run_speed * 2.0;
        let data = self.simulator.world().data;
        let best = self
            .simulator
            .auctioneers()
            .into_iter()
            .filter(|npc| {
                data.npc(*npc).is_some_and(|npc| {
                    npc.spawns.iter().any(|spawn| {
                        spawn
                            .distance(&self.state.position)
                            .is_some_and(|distance| distance <= reach)
                    })
                })
            })
            .filter_map(|npc| Some((npc, self.trial(&[Step::Auction(npc)])?.travel)))
            .filter(|(_, travel)| *travel <= reach_seconds)
            .min_by(|a, b| a.1.total_cmp(&b.1).then(a.0.cmp(&b.0)));
        best.is_some_and(|(npc, _)| self.apply(Step::Auction(npc)))
    }

    /// Whether quests in the log that the plan may still do need something from the Auction
    /// House.
    fn shopping(&self, state: &State) -> bool {
        self.simulator.to_buy(state).iter().any(|(_, quest, ..)| {
            !self.options.skip.contains(quest) && !self.unusable.contains(quest)
        })
    }

    /// Train when new ranks are due and a class trainer is right here (`here_seconds`), each
    /// class at its own: in a group, the next class's trainer too when it is also right here
    /// (Cain Firesong and Shari Stilwell, the mage's and the paladin's, 40 yards apart in
    /// Brill). On the way it is an errand (`errands_on_the_way`), and when overdue a trip of
    /// its own ([`Planner::train_trip`]).
    fn train(&mut self) {
        // Each trainer trains every character of its class: at most one per character.
        for _ in 0..self.state.members.len() {
            if !group::training_due(self.simulator, self.options, &self.state)
                || self.simulator.timed_active(&self.state)
            {
                return;
            }
            let limit = self.options.here_seconds;
            // Only trainers a short run away are worth a trial.
            let reach = limit * self.simulator.model().travel.run_speed * 2.0;
            let data = self.simulator.world().data;
            let best = self
                .simulator
                .trainers()
                .into_iter()
                .filter(|npc| {
                    group::trains_someone_due(self.simulator, self.options, &self.state, *npc, &[])
                })
                .filter(|npc| {
                    data.npc(*npc).is_some_and(|npc| {
                        npc.spawns.iter().any(|spawn| {
                            spawn
                                .distance(&self.state.position)
                                .is_some_and(|distance| distance <= reach)
                        })
                    })
                })
                .filter_map(|npc| Some((npc, self.trial(&[Step::Train(npc)])?.seconds)))
                .filter(|(_, seconds)| *seconds <= limit)
                .min_by(|a, b| a.1.total_cmp(&b.1).then(a.0.cmp(&b.0)));
            let Some((npc, _)) = best else {
                return;
            };
            if !self.apply(Step::Train(npc)) {
                return;
            }
        }
    }

    /// A trip of its own to a class trainer, once someone's training is overdue
    /// (`train_trip_ranks` ranks due): the nearest trainer that teaches them that many, not a
    /// starting area's that stops short, hearthing first when that gets there sooner.
    /// Returns whether it went.
    fn train_trip(&mut self) -> bool {
        let wanted = self.options.train_trip_ranks;
        if wanted == 0 || self.simulator.timed_active(&self.state) {
            return false;
        }
        let overdue: Vec<bool> = self
            .state
            .members
            .iter()
            .map(|character| group::ranks_due(self.simulator, self.options, character) >= wanted)
            .collect();
        if !overdue.contains(&true) {
            return false;
        }
        let best = self
            .simulator
            .trainers()
            .into_iter()
            .filter(|npc| {
                overdue.iter().enumerate().any(|(index, due)| {
                    *due && self.simulator.ranks_taught(&self.state, *npc, index) >= wanted
                })
            })
            .filter_map(|npc| Some((npc, self.trial(&[Step::Train(npc)])?.seconds)))
            .min_by(|a, b| a.1.total_cmp(&b.1).then(a.0.cmp(&b.0)));
        let Some((npc, _)) = best else {
            return false;
        };
        let step = Step::Train(npc);
        if self.hearth_first(&step) {
            self.detour_before_hearth();
            self.apply(Step::Hearth);
        }
        self.apply(step)
    }

    /// Right before hearthing: errands a character's own teleport reaches (a druid's
    /// Moonglade, a mage's cities), done there first, alone while the others wait at the inn,
    /// then everyone hearths home together: the way back costs nothing more. Worth it when it
    /// trains, does a pinned quest (a class quest), or its XP beats the threshold.
    fn detour_before_hearth(&mut self) {
        if let Some(steps) = self.pending_detour() {
            for step in steps {
                if !self.apply(step) {
                    break;
                }
            }
        }
    }

    /// The first worthwhile errands someone's own teleport reaches (see
    /// [`Planner::detour_before_hearth`]), as steps.
    fn pending_detour(&self) -> Option<Vec<Step>> {
        if self.simulator.timed_active(&self.state) || self.state.away.is_some() {
            return None;
        }
        (0..self.state.members.len()).find_map(|member| {
            self.simulator
                .own_teleports(&self.state, member)
                .into_iter()
                .find_map(|place| self.detour(member, place))
        })
    }

    /// `member`'s errands near `place`, quickest next first, when worth it.
    fn detour(&self, member: usize, place: Position) -> Option<Vec<Step>> {
        let mut state = self.state.clone();
        let mut steps = Vec::new();
        let worth = self.errands_there(&mut state, member, &place, &mut steps);
        if steps.is_empty() {
            return None;
        }
        let trial = self.trial(&steps)?;
        (worth || trial.efficiency() >= self.threshold()).then_some(steps)
    }

    /// Adds to `steps` what `member` has to do near `place` ([`Planner::detour_errands`]),
    /// the quickest next each time, up to `DETOUR_STEPS` in all, alone in a group, with
    /// `state` after them. Turn-ins in `steps` already count for what goes on from them.
    /// Returns whether one trains or does a pinned quest.
    fn errands_there(
        &self,
        state: &mut State,
        member: usize,
        place: &Position,
        steps: &mut Vec<Step>,
    ) -> bool {
        let group = self.state.members.len() > 1;
        let alone = |step: Step| {
            if group {
                Step::Alone(member, Box::new(step))
            } else {
                step
            }
        };
        let mut handed_in: BTreeSet<QuestId> = steps
            .iter()
            .filter_map(|step| match step.inner() {
                Step::TurnIn(id) => Some(*id),
                _ => None,
            })
            .collect();
        let mut worth = false;
        while steps.len() < DETOUR_STEPS {
            let best = self
                .detour_errands(state, member, place, &handed_in)
                .into_iter()
                .enumerate()
                .filter_map(|(order, step)| {
                    let mut after = state.clone();
                    let report = self.simulator.step(&mut after, &alone(step.clone())).ok()?;
                    Some((report.seconds, order, step, after))
                })
                .min_by(|a, b| a.0.total_cmp(&b.0).then(a.1.cmp(&b.1)));
            let Some((_, _, step, after)) = best else {
                break;
            };
            match step {
                Step::Train(_) => worth = true,
                Step::Accept(id) | Step::Complete(id) | Step::TurnIn(id) => {
                    worth |= self.pinned(id);
                    if matches!(step, Step::TurnIn(_)) {
                        handed_in.insert(id);
                    }
                }
                _ => {}
            }
            steps.push(alone(step));
            *state = after;
        }
        worth
    }

    /// One character's errand some way off, a mage's class quest in Orgrimmar while the group
    /// works Ashenvale: when its own way there and back (its teleports, its flight points)
    /// beats everyone going and coming back by at least `ALONE_MIN_SAVING_SECONDS`, it goes
    /// alone, does what else it has there ([`Planner::errands_there`]) and comes back to
    /// where the others wait (the player: "Mage is told to fly on a mage-only side-step even
    /// though they have teleport"). Only for steps no one else takes part in, nobody away
    /// already, and no timed quest running. The steps, the way back last.
    fn errand_alone(&self, step: &Step) -> Option<Vec<Step>> {
        let timed = |id: &QuestId| {
            self.simulator
                .world()
                .data
                .quest(*id)
                .is_some_and(|quest| quest.time_limit.is_some())
        };
        if self.state.members.len() < 2
            || self.state.away.is_some()
            || self.on_the_way
            || !matches!(step, Step::Accept(_) | Step::TurnIn(_) | Step::Train(_))
            || matches!(step, Step::Accept(id) if timed(id))
            || self.simulator.timed_active(&self.state)
        {
            return None;
        }
        let here = self.state.position;
        let mut together = self.state.clone();
        let there = self.simulator.step(&mut together, step).ok()?;
        // Only the way there can be quicker alone.
        if there.travel_seconds < ALONE_MIN_SAVING_SECONDS {
            return None;
        }
        let mut takers = there
            .members
            .iter()
            .enumerate()
            .filter(|(_, member)| member.took_part)
            .map(|(index, _)| index);
        let (Some(member), None) = (takers.next(), takers.next()) else {
            return None;
        };
        let back = self.simulator.step(&mut together, &Step::GoTo(here)).ok()?;
        let alone = |step: Step| Step::Alone(member, Box::new(step));
        let mut state = self.state.clone();
        let gone = self.simulator.step(&mut state, &alone(step.clone())).ok()?;
        let returned = self
            .simulator
            .step(&mut state.clone(), &alone(Step::GoTo(here)))
            .ok()?;
        if gone.seconds + returned.seconds + ALONE_MIN_SAVING_SECONDS > there.seconds + back.seconds
        {
            return None;
        }
        let mut steps = vec![alone(step.clone())];
        self.errands_there(&mut state, member, &gone.position, &mut steps);
        let home = alone(Step::GoTo(here));
        self.simulator
            .step(&mut state, &home)
            .ok()
            .filter(|report| report.rejoined)?;
        steps.push(home);
        Some(steps)
    }

    /// What `member` has to do near `place`: training due at a trainer of its class there, its
    /// quests to hand in there or whose objectives are all there, and quests to take there that
    /// go on from one just handed in, or are done there, within its level window. In a group,
    /// only what is its own: nothing another trains at, has in its log or could take too, which
    /// done alone would leave the others a trip of their own later (the paladin flew to
    /// Undercity for Battle of Hillsbrad after the mage handed in its own there by teleport).
    fn detour_errands(
        &self,
        state: &State,
        member: usize,
        place: &Position,
        handed_in: &BTreeSet<QuestId>,
    ) -> Vec<Step> {
        let data = self.simulator.world().data;
        let near = |positions: &[Position]| {
            positions.iter().any(|at| {
                at.distance(place)
                    .is_some_and(|distance| distance <= DETOUR_YARDS)
            })
        };
        let ends = |endpoints: &[model::Endpoint]| {
            endpoints
                .iter()
                .flat_map(|end| data.endpoint_positions(*end).iter().copied())
                .collect::<Vec<_>>()
        };
        let Some(character) = state.members.get(member) else {
            return Vec::new();
        };
        let others = || (0..state.members.len()).filter(move |other| *other != member);
        let others_have = |id: QuestId| others().any(|other| state.members[other].has(id));
        let others_take =
            |id: QuestId| others().any(|other| self.simulator.can_accept_for(state, other, id));
        let world = self.simulator.world();
        let group_quests = self
            .options
            .group_quests
            .unwrap_or(state.members.len() >= 2);
        let in_window = |quest: &model::Quest| {
            world.quest_difficulty(quest.id) <= character.level.saturating_add(self.levels_above())
                && !left_behind(quest.level, character.level)
                && !quest.has_tag(QuestTag::Dungeon)
                && !quest.has_tag(QuestTag::Raid)
                && (!quest.has_tag(QuestTag::Elite) || group_quests)
                && !group::elite_above(self.simulator, self.options, state, quest.id)
        };
        // While a dungeon block is on, only its quests: a dungeon now has no others (the mage
        // went off to Orgrimmar for Meal Appeal in the middle of Blackfathom Deeps).
        let wanted = |id: QuestId| {
            self.dungeons
                .focus
                .as_ref()
                .is_none_or(|focus| focus.quests.contains(&id))
        };
        let mut errands = Vec::new();
        if group::ranks_due(self.simulator, self.options, character) > 0 {
            errands.extend(
                self.simulator
                    .trainers()
                    .into_iter()
                    .filter(|npc| {
                        self.simulator.ranks_taught(state, *npc, member) > 0
                            && !others().any(|other| self.simulator.trains(*npc, other))
                            && data.npc(*npc).is_some_and(|npc| near(&npc.spawns))
                    })
                    .map(Step::Train),
            );
        }
        for active in &character.log {
            let Some(quest) = data
                .quest(active.id)
                .filter(|_| wanted(active.id) && !others_have(active.id))
            else {
                continue;
            };
            if self.simulator.is_complete_for(state, member, active.id) {
                if near(&ends(&quest.ends)) {
                    errands.push(Step::TurnIn(active.id));
                }
            } else if !self.elite_held(state, active.id) && self.objectives_near(quest, &near) {
                errands.push(Step::Complete(active.id));
            }
        }
        for quest in data.quests.values() {
            if self.options.skip.contains(&quest.id)
                || !wanted(quest.id)
                || self.unusable.contains(&quest.id)
                || (group::done_by_someone(state, quest) && !self.in_focus(quest.id))
                || quest.time_limit.is_some()
                || quest.parent.is_some()
                || !near(&ends(&quest.starts))
                || !self.simulator.can_accept_for(state, member, quest.id)
                || !(self.in_focus(quest.id) || in_window(quest))
                || others_take(quest.id)
            {
                continue;
            }
            let prerequisites = &quest.prerequisites;
            let goes_on = prerequisites
                .all_of
                .iter()
                .chain(&prerequisites.any_of)
                .any(|before| handed_in.contains(before));
            let done_here = near(&ends(&quest.ends)) && self.objectives_near(quest, &near);
            if goes_on || done_here {
                errands.push(Step::Accept(quest.id));
            }
        }
        errands
    }

    /// Whether every objective of a quest can be done where `near` says: its creatures,
    /// objects, items' sources and places. Casts go anywhere.
    fn objectives_near(&self, quest: &model::Quest, near: &dyn Fn(&[Position]) -> bool) -> bool {
        let world = self.simulator.world();
        let data = world.data;
        let npc_near = |npc: model::NpcId| data.npc(npc).is_some_and(|npc| near(&npc.spawns));
        let object_near = |object: model::ObjectId| {
            data.object(object)
                .is_some_and(|object| near(&object.spawns))
        };
        quest.objectives.iter().all(|objective| match objective {
            model::Objective::Kill { npc, .. }
            | model::Objective::UseOn { npc, .. }
            | model::Objective::Talk { npc } => npc_near(*npc),
            model::Objective::KillAny { npcs, .. } => npcs.iter().any(|npc| npc_near(*npc)),
            model::Objective::Interact { object, .. } => object_near(*object),
            model::Objective::Explore { position, .. }
            | model::Objective::Escort { to: position, .. } => near(std::slice::from_ref(position)),
            model::Objective::Collect { item, .. } => data.item(*item).is_some_and(|item| {
                item.sources.iter().any(|source| match source {
                    // Not a kind that hardly drops it: Elder Mottled Boars, all over Durotar,
                    // for Fizzle's Claw.
                    model::ItemSource::Drop { npc, chance } => {
                        world.fair_drop(item.id, sim::world::expected_chance(&chance.value))
                            && npc_near(*npc)
                    }
                    model::ItemSource::Vendor { npc } => npc_near(*npc),
                    model::ItemSource::Object { object, .. } => object_near(*object),
                    model::ItemSource::Auction { .. } => {
                        self.simulator.auctioned(item)
                            && self.simulator.auctioneers().into_iter().any(npc_near)
                    }
                    model::ItemSource::WorldDrop { .. } => false,
                })
            }),
            model::Objective::Cast { .. } => true,
        })
    }

    /// Before a trip: errands whose NPC the run there passes (at most `on_the_way_yards` off
    /// the path) are done on the way, the first along the path first: buying what quests in the
    /// log need from the Auction House, class training when new
    /// ranks are due, and flight paths not yet known.
    fn errands_on_the_way(&mut self, step: &Step) {
        if self.on_the_way || self.done() || self.simulator.timed_active(&self.state) {
            return;
        }
        let data = self.simulator.world().data;
        let reach = self.options.on_the_way_yards;
        // The step's own trainer trains its characters there.
        let trained_there: Vec<bool> = (0..self.state.members.len())
            .map(|index| matches!(step, Step::Train(npc) if self.simulator.trains(*npc, index)))
            .collect();
        loop {
            let mut wanted: Vec<Step> = Vec::new();
            wanted.extend(
                self.simulator
                    .trainers()
                    .into_iter()
                    .filter(|npc| {
                        group::trains_someone_due(
                            self.simulator,
                            self.options,
                            &self.state,
                            *npc,
                            &trained_there,
                        )
                    })
                    .map(Step::Train),
            );
            wanted.extend(
                self.simulator
                    .flight_masters(&self.state)
                    .into_iter()
                    .filter(|(npc, _)| *step != Step::FlightPath(*npc))
                    .map(|(npc, _)| Step::FlightPath(npc)),
            );
            if !matches!(step, Step::Auction(_)) && self.shopping(&self.state) {
                wanted.extend(self.simulator.auctioneers().into_iter().map(Step::Auction));
            }
            wanted.extend(
                self.hub_innkeepers()
                    .into_iter()
                    .filter(|npc| *step != Step::SetHearth(*npc))
                    .map(Step::SetHearth),
            );
            if wanted.is_empty() {
                return;
            }
            let Some(segments) = self.run_segments(step) else {
                return;
            };
            let mut passed: Vec<(usize, f32, Step)> = Vec::new();
            for errand in wanted {
                let Some(npc) = errand_npc(&errand) else {
                    continue;
                };
                let Some(npc) = data.npc(npc) else {
                    continue;
                };
                for spawn in &npc.spawns {
                    for (index, (from, to)) in segments.iter().enumerate() {
                        if let Some((offset, along)) = offset_along(from, to, spawn)
                            && offset <= reach
                        {
                            passed.push((index, along, errand.clone()));
                        }
                    }
                }
            }
            passed.sort_by(|a, b| {
                a.0.cmp(&b.0)
                    .then(a.1.total_cmp(&b.1))
                    .then(errand_npc(&a.2).cmp(&errand_npc(&b.2)))
            });
            let Some((_, _, errand)) = passed.into_iter().next() else {
                return;
            };
            self.on_the_way = true;
            let done = self.apply(errand);
            self.on_the_way = false;
            if !done {
                return;
            }
        }
    }

    /// The running segments of the trip a step makes (start and end of each run leg), or
    /// `None` when it can't be simulated. No stopping on a flight or a ride, but the runs to
    /// the flight master and from where it lands are walked like any other: flying in for
    /// Marukai's quest, Karang Amakkar is beside the way from Zoram'gar's flight master.
    fn run_segments(&self, step: &Step) -> Option<Vec<(Position, Position)>> {
        // Hearthing runs nowhere.
        if *step == Step::Hearth {
            return None;
        }
        let mut after = self.state.clone();
        let report = self.simulator.step(&mut after, step).ok()?;
        let route = self.simulator.route(&self.state, &report.position)?;
        let data = self.simulator.world().data;
        let mut segments = Vec::new();
        let mut at = self.state.position;
        for leg in &route.legs {
            match leg {
                travel::Leg::Run { to } => {
                    segments.push((at, *to));
                    at = *to;
                }
                travel::Leg::Fly { to, .. } => {
                    if let Some(node) = data.taxi_node(*to) {
                        at = node.position;
                    }
                }
                travel::Leg::Transport { to, .. } | travel::Leg::Teleport { to, .. } => at = *to,
            }
        }
        Some(segments)
    }

    /// Quests must beat this XP per second: `min_efficiency` × grinding at the group's level.
    fn threshold(&self) -> f32 {
        self.options.min_efficiency * self.simulator.grind_rate(group::lowest_level(&self.state))
    }

    /// Quests right here need only this to be worth carrying.
    fn carry(&self) -> f32 {
        self.options.carry_efficiency * self.simulator.grind_rate(group::lowest_level(&self.state))
    }

    /// What each character's XP is worth from here: see [`group::xp_weights`].
    fn xp_weights(&self) -> Vec<f32> {
        group::xp_weights(self.simulator, &self.state, self.options.target_level)
    }

    /// How far above the character a quest may be right now: never past [`MAX_ABOVE`].
    fn levels_above(&self) -> u8 {
        self.options
            .max_levels_above
            .saturating_add(self.stretch.0)
            .min(MAX_ABOVE)
    }

    /// Quests that could be accepted now and fit the options, before judging their value. The
    /// level window and the half-XP cutoff hold for someone who can take the quest.
    fn available(&self) -> Vec<QuestId> {
        self.available_above(self.levels_above())
    }

    /// Whether `quest` could be accepted in `state` and fits the options, up to `above` levels
    /// above someone who can take it: [`Planner::available_above`] outside a dungeon block.
    fn offers(&self, state: &State, quest: &Quest, above: u8) -> bool {
        let world = self.simulator.world();
        let difficulty = world.quest_difficulty(quest.id);
        let group = self.simulator.settings().members.len();
        // A dungeon's quests along the way, elite or not, within the level window.
        let along = &self.dungeons.along;
        let fits = |level: u8| {
            difficulty <= level.saturating_add(above) && !left_behind(quest.level, level)
        };
        !self.options.skip.contains(&quest.id)
            && !self.unusable.contains(&quest.id)
            && !group::done_by_someone(state, quest)
            // Quick first: for someone in the group's range of levels.
            && difficulty <= group::highest_level(state).saturating_add(above)
            && !left_behind(quest.level, group::lowest_level(state))
            && (!quest.has_tag(QuestTag::Dungeon) || along.contains(&quest.id))
            && !quest.has_tag(QuestTag::Raid)
            // A step of another quest comes with that quest's work.
            && quest.parent.is_none()
            && (!quest.has_tag(QuestTag::Elite)
                || along.contains(&quest.id)
                || self.options.group_quests.unwrap_or(group >= 2))
            && !self.elite_held(state, quest.id)
            && (0..state.members.len()).any(|index| {
                self.simulator.can_accept_for(state, index, quest.id)
                    && fits(state.members[index].level)
            })
    }

    /// [`Planner::available`] with quests up to `above` levels above the character.
    fn available_above(&self, above: u8) -> Vec<QuestId> {
        // In a dungeon block, its quests whatever their level or tags.
        if let Some(focus) = &self.dungeons.focus {
            return focus
                .quests
                .iter()
                .copied()
                .filter(|id| !self.options.skip.contains(id) && !self.unusable.contains(id))
                .filter(|&id| {
                    (0..self.state.members.len())
                        .any(|index| self.simulator.can_accept_for(&self.state, index, id))
                })
                .collect();
        }
        self.simulator
            .world()
            .data
            .quests
            .values()
            .filter(|quest| self.offers(&self.state, quest, above))
            .map(|quest| quest.id)
            .collect()
    }

    /// Available quests worth doing, with the efficiency of doing each on its own.
    fn worthwhile(&self) -> Vec<(QuestId, f32)> {
        self.worth(self.threshold())
    }

    /// Available quests whose efficiency on their own is at least `threshold`.
    fn worth(&self, threshold: f32) -> Vec<(QuestId, f32)> {
        self.worth_trials(threshold)
            .into_iter()
            .map(|(id, efficiency, _)| (id, efficiency))
            .collect()
    }

    /// [`Planner::worth`], with each quest's trial: taking it, its work and the hand-in.
    fn worth_trials(&self, threshold: f32) -> Vec<(QuestId, f32, Trial)> {
        self.available()
            .into_iter()
            .filter_map(|id| {
                let trial =
                    self.trial(&[Step::Accept(id), Step::Complete(id), Step::TurnIn(id)])?;
                let efficiency = self.judged(id, trial.efficiency());
                (efficiency >= threshold).then_some((id, efficiency, trial))
            })
            .collect()
    }

    /// Quests in the log the player skipped, or that ask for a standing nothing in the data
    /// gives (Magram Alliance's Friendly with the Magram, taken from an older guide): abandon
    /// them, so the route doesn't work on them. A guide for dungeons alone leaves the quests it
    /// set aside ([`plan_start`]), skipped or not, and abandons only skipped quests of the
    /// dungeons or their chains (the player: "Should not abandon unrelated skipped quests").
    fn drop_unwanted(&mut self) {
        let data = self.simulator.world().data;
        let tied = if dungeon::alone(&self.options.dungeons) {
            dungeon::related(
                self.simulator,
                &self.options.dungeons,
                &BTreeSet::new(),
                &self.state,
            )
        } else {
            BTreeSet::new()
        };
        let left_alone = |id: &QuestId| self.state.aside.contains(id) && !tied.contains(id);
        let out_of_reach = |id: &QuestId| {
            data.quest(*id)
                .and_then(|quest| quest.requirements.reach_standing)
                .filter(|need| {
                    !data
                        .reputations
                        .iter()
                        .any(|reputation| reputation.faction == need.faction)
                })
                .is_some_and(|need| {
                    self.state.members.iter().any(|character| {
                        character.active(*id).is_some_and(|active| !active.finished)
                            && character.standing(need.faction) < need.value as f32
                    })
                })
        };
        let unwanted: Vec<QuestId> = group::logged(&self.state)
            .into_iter()
            .filter(|id| !left_alone(id))
            .filter(|id| self.options.skip.contains(id) || out_of_reach(id))
            .collect();
        for id in unwanted {
            if self.apply(Step::Abandon(id)) {
                self.unusable.insert(id);
            }
        }
    }

    /// Quests the player wants regardless of XP: class quests (`class_quests`) for someone in
    /// the group. A breadcrumb, with nothing to do and no item to give, is wanted for the
    /// quests it opens: only once one of them is within the level window of someone of its
    /// class. Until then its XP is all it is worth. Journey to the Marsh only sends a mage to
    /// Dustwallow Marsh for the level 38 to 40 Mage's Wand quests; a mage at 31 was sent there
    /// alone for its 285 XP (the player: "is that really worth it? Just to hand in a
    /// breadcrumb?").
    fn pinned(&self, id: QuestId) -> bool {
        if !self.options.class_quests {
            return false;
        }
        let world = self.simulator.world();
        let Some(quest) = world.data.quest(id) else {
            return false;
        };
        let [class] = quest.requirements.classes.as_slice() else {
            return false;
        };
        let mut takers = self
            .simulator
            .settings()
            .members
            .iter()
            .zip(&self.state.members)
            .filter(|(member, _)| member.class == *class)
            .map(|(_, character)| character.level)
            .peekable();
        if takers.peek().is_none() {
            return false;
        }
        let opens = world.follow_ups(id);
        let breadcrumb = quest.objectives.is_empty()
            && quest.rewards.items.is_empty()
            && quest.rewards.choice_items.is_empty()
            && !opens.is_empty();
        if !breadcrumb {
            return true;
        }
        let window = self.levels_above();
        takers.any(|level| {
            opens
                .iter()
                .filter_map(|next| world.data.quest(*next))
                .any(|next| {
                    next.min_level <= level
                        && world.quest_difficulty(next.id) <= level.saturating_add(window)
                })
        })
    }

    /// A quest's efficiency for planning: pinned quests always count as worth doing.
    /// A quest's efficiency as the planner weighs it: lowered for quests above the level of
    /// those it is for ([`group::quest_level`]), raised a little for those up to
    /// [`PREFERRED_BELOW`] below, and never below the threshold for pinned quests.
    fn judged(&self, id: QuestId, efficiency: f32) -> f32 {
        if self.in_focus(id) {
            return efficiency.max(self.threshold());
        }
        let difficulty = self.simulator.world().quest_difficulty(id);
        let level = group::quest_level(self.simulator, &self.state, id);
        let factor = self.options.above_level_factor;
        let preference = if difficulty >= level {
            factor.powi(i32::from(difficulty - level))
        } else {
            let below = (level - difficulty).min(PREFERRED_BELOW);
            1.0 + (1.0 - factor) / 2.0 * f32::from(below)
        };
        let mut weighed = efficiency * preference;
        if self.options.collect_factor < 1.0 && self.collects(id) {
            weighed *= self.options.collect_factor;
        }
        if self.pinned(id) {
            weighed.max(self.threshold())
        } else {
            weighed
        }
    }

    /// Whether someone still has items to collect for a quest that can't be bought: dropped by
    /// creatures or looted from objects (`collect_factor`). Those who haven't taken it yet have
    /// all of its objectives to do.
    fn collects(&self, id: QuestId) -> bool {
        let data = self.simulator.world().data;
        let Some(quest) = data.quest(id) else {
            return false;
        };
        quest
            .objectives
            .iter()
            .enumerate()
            .any(|(index, objective)| {
                let model::Objective::Collect { item, count } = objective else {
                    return false;
                };
                let bought = data.item(*item).is_some_and(|item| {
                    item.sources
                        .iter()
                        .any(|source| matches!(source, model::ItemSource::Vendor { .. }))
                        || !item.obtainable() && self.simulator.auctioned(item)
                });
                !bought
                    && self.state.members.iter().any(|character| {
                        match character.log.iter().find(|active| active.id == id) {
                            Some(active) => active
                                .progress
                                .get(index)
                                .is_some_and(|done| *done < f32::from(count.value)),
                            None => !character.completed.contains(&id),
                        }
                    })
            })
    }

    /// Quests in anyone's log with objectives left for someone, but those carried to a
    /// dungeon's run. In a dungeon block, only its own.
    fn unfinished(&self) -> Vec<QuestId> {
        group::logged(&self.state)
            .into_iter()
            .filter(|id| match &self.dungeons.focus {
                Some(focus) => focus.quests.contains(id) && !focus.for_the_run.contains(id),
                None => !self.carried(*id),
            })
            .filter(|id| !self.simulator.is_complete(&self.state, *id))
            .collect()
    }

    /// Whether the plan may take another quest: fewer than `max_unfinished` of those it took are
    /// unfinished, and everyone has a slot free in their own log of 40 (with one full, a quest
    /// would be taken by the others alone). What the log held when planning began
    /// ([`Planner::found`]) doesn't count towards `max_unfinished`: a pair at 47 had 22 old
    /// quests between them, over the limit of 20 there was, and their guide took next to nothing
    /// new until some were done: Pirate Hats Ahoy! only after killing forty of its pirates for
    /// another quest (the player: "Huge waste of time").
    fn room(&self) -> bool {
        let taken = self.unfinished().into_iter().filter(|id| !self.found(*id));
        taken.count() < self.options.max_unfinished
            && self
                .state
                .members
                .iter()
                .all(|character| character.log.len() < QUEST_LOG_SIZE)
    }

    /// [`Planner::unfinished`] to work now: less the elite quests the group isn't levelled for
    /// ([`Planner::elite_held`]), which wait in the log.
    fn workable(&self) -> Vec<QuestId> {
        self.unfinished()
            .into_iter()
            .filter(|id| !self.elite_held(&self.state, *id))
            .collect()
    }

    /// Quests in someone's log that everyone who has them has done. In a dungeon block, only
    /// its own.
    fn finished(&self) -> Vec<QuestId> {
        group::logged(&self.state)
            .into_iter()
            .filter(|id| {
                self.dungeons
                    .focus
                    .as_ref()
                    .is_none_or(|focus| focus.quests.contains(id))
            })
            .filter(|id| self.simulator.is_complete(&self.state, *id))
            .collect()
    }

    /// The step among `ids` whose trial takes the least time, if within `limit` seconds (in the
    /// zone sweep, keeping to its zone).
    fn nearest(&self, ids: &[QuestId], step: fn(QuestId) -> Step, limit: f32) -> Option<QuestId> {
        ids.iter()
            .filter_map(|&id| {
                let trial = self.trial(&[step(id)])?;
                self.keeps_to_zone(&trial.end)
                    .then_some((id, trial.seconds))
            })
            .filter(|(_, seconds)| *seconds <= limit)
            .min_by(|a, b| a.1.total_cmp(&b.1).then(a.0.cmp(&b.0)))
            .map(|(id, _)| id)
    }

    /// Accept up to `limit` quests within `reach` seconds worth doing: on their own, or as a detour alongside quests already
    /// in the log (see [`Planner::marginal_efficiency`]). Quests right here also qualify when
    /// they are worth carrying.
    fn pick_up(&mut self, reach: f32, limit: usize) -> bool {
        let mut picked = 0;
        let mut declined = BTreeSet::new();
        while !self.done() && picked < limit && self.room() {
            let threshold = self.threshold();
            let carry = self.carry();
            // Nearest first; the cheap accept trial comes before judging the quest.
            let mut near: Vec<(QuestId, f32)> = self
                .available()
                .into_iter()
                .filter(|id| !declined.contains(id))
                .filter_map(|id| {
                    let trial = self.trial(&[Step::Accept(id)])?;
                    // Right here, anything; further, the zone sweep keeps to its zone.
                    (reach <= self.options.here_seconds || self.keeps_to_zone(&trial.end))
                        .then_some((id, trial.seconds))
                })
                .filter(|(_, seconds)| *seconds <= reach)
                .collect();
            near.sort_by(|a, b| a.1.total_cmp(&b.1).then(a.0.cmp(&b.0)));
            let chosen = near.into_iter().find(|&(id, seconds)| {
                // A dungeon block's quests are taken whatever they are worth on their own, and
                // along the way, a dungeon's quests and chains when this near. The zone sweep
                // takes every quest it can do.
                let worth = self.in_focus(id)
                    || self.dungeons.along.contains(&id)
                    || self.whole(id).is_some_and(|trial| {
                        let efficiency = self.judged(id, trial.efficiency());
                        (self.sweeping() && self.sweep_takes(id))
                            || efficiency >= threshold
                            || (seconds <= self.options.here_seconds && efficiency >= carry)
                    })
                    || self
                        .marginal_efficiency(id)
                        .is_some_and(|marginal| self.judged(id, marginal) >= threshold);
                if !worth {
                    declined.insert(id);
                }
                worth
            });
            let Some((id, _)) = chosen else {
                break;
            };
            if self.apply(Step::Accept(id)) {
                picked += 1;
            }
            declined.insert(id);
        }
        picked > 0
    }

    fn work_nearby(&mut self) -> bool {
        let mut worked = false;
        while !self.done()
            && let Some(id) = self
                .workable()
                .into_iter()
                .filter_map(|id| {
                    let trial = self.trial(&[Step::Complete(id)])?;
                    self.keeps_to_zone(&trial.end).then_some((id, trial.travel))
                })
                .filter(|(_, travel)| *travel <= self.options.work_travel_seconds)
                .min_by(|a, b| a.1.total_cmp(&b.1).then(a.0.cmp(&b.0)))
                .map(|(id, _)| id)
        {
            if !self.apply(Step::Complete(id)) {
                break;
            }
            worked = true;
            // Camps often hold quest starters (dropped maps, notes): take them while here.
            self.pick_up(self.options.here_seconds, usize::MAX);
            self.turn_in_nearby();
        }
        worked
    }

    fn turn_in_nearby(&mut self) -> bool {
        let mut turned_in = false;
        while !self.done()
            && let Some(id) = self.nearest(
                &self
                    .finished()
                    .into_iter()
                    .filter(|&id| self.hands_in_now(id))
                    .collect::<Vec<_>>(),
                Step::TurnIn,
                self.options.turn_in_seconds,
            )
        {
            if !self.apply(Step::TurnIn(id)) {
                break;
            }
            turned_in = true;
            // A turn-in often unlocks the next quest from the same NPC: take it while here.
            self.pick_up(self.options.here_seconds, usize::MAX);
        }
        turned_in
    }

    /// Whether to hearth before `step`: the hearthstone is set and ready, and hearthing first
    /// gets the step done at least `hearth_min_saving_seconds` sooner.
    fn hearth_first(&self, step: &Step) -> bool {
        self.hearth_saves(step, self.options.hearth_min_saving_seconds)
    }

    /// Whether the group stands among hostile mobs it would fight its way out through: within
    /// `ESCAPE_YARDS` of `ESCAPE_SPAWNS` or more spawns of mobs no more than 2 levels below its
    /// lowest character, or of an elite one. From there the hearthstone is worth using whenever
    /// it is no slower than running (see [`Planner::move_on`]): "It's good for getting out of
    /// caves and elite areas", said of a second visit to Pyrewood Village. Running times don't
    /// count fighting through what respawned. Mobs are the NPCs friendly to no faction that
    /// offer no services.
    fn on_hostile_ground(&self) -> bool {
        let data = self.simulator.world().data;
        let level = group::lowest_level(&self.state);
        let here = &self.state.position;
        let mut spawns = 0;
        for npc in data.npcs.values() {
            if !npc.friendly_to.is_empty()
                || !npc.services.is_empty()
                || npc.level.max.saturating_add(2) < level
            {
                continue;
            }
            let near = npc
                .spawns
                .iter()
                .filter(|spawn| {
                    spawn
                        .distance(here)
                        .is_some_and(|distance| distance <= ESCAPE_YARDS)
                })
                .count();
            if near > 0 && npc.rank != model::Rank::Normal && npc.rank != model::Rank::Rare {
                return true;
            }
            spawns += near;
            if spawns >= ESCAPE_SPAWNS {
                return true;
            }
        }
        false
    }

    /// Whether everyone's hearthstone is set and ready, with no timed quest running.
    fn hearth_ready(&self) -> bool {
        let ready_at = self
            .state
            .members
            .iter()
            .map(|character| character.hearth_ready_at)
            .fold(f32::NEG_INFINITY, f32::max);
        self.state.main().bind.is_some()
            && self.state.time >= ready_at
            && !self.simulator.timed_active(&self.state)
    }

    /// Whether hearthing first gets `step` done at least `saving` seconds sooner (a negative
    /// saving: at most that much later).
    fn hearth_saves(&self, step: &Step, saving: f32) -> bool {
        if !self.hearth_ready() {
            return false;
        }
        let (Some(plain), Some(hearthed)) = (
            self.trial(std::slice::from_ref(step)),
            self.trial(&[Step::Hearth, step.clone()]),
        ) else {
            return false;
        };
        hearthed.seconds + saving <= plain.seconds
    }

    /// Innkeepers worth setting the hearthstone with: at a hub where at least
    /// `bind_hub_quests` unfinished quests in the log are turned in (within `HUB_YARDS`), when
    /// it isn't set near there already.
    fn hub_innkeepers(&self) -> Vec<NpcId> {
        let data = self.simulator.world().data;
        let faction = self.simulator.settings().members.faction();
        let ends: Vec<Vec<Position>> = self
            .unfinished()
            .into_iter()
            .filter_map(|id| data.quest(id))
            .map(|quest| {
                quest
                    .ends
                    .iter()
                    .flat_map(|end| data.endpoint_positions(*end).iter().copied())
                    .collect()
            })
            .collect();
        if ends.len() < self.options.bind_hub_quests {
            return Vec::new();
        }
        let near = |a: &Position, b: &Position, yards: f32| {
            a.distance(b).is_some_and(|distance| distance <= yards)
        };
        let turned_in_at = |place: &Position| {
            ends.iter()
                .filter(|quest_ends| quest_ends.iter().any(|end| near(end, place, HUB_YARDS)))
                .count()
        };
        // A new bind replaces the current one only for a hub with more of the log's quests to
        // hand in: Brill's two took the Undead pair's bind from the Sepulcher, where they were
        // headed back to with more, and had to run.
        let at_bind = self.state.main().bind.map_or(0, |bind| turned_in_at(&bind));
        data.npcs
            .values()
            .filter(|npc| npc.services.contains(&model::Service::Innkeeper) && npc.serves(faction))
            .filter(|npc| {
                npc.spawns.iter().any(|inn| {
                    let bound = self.state.members.iter().all(|character| {
                        character
                            .bind
                            .is_some_and(|bind| near(&bind, inn, BOUND_YARDS))
                    });
                    let turned_in_here = turned_in_at(inn);
                    !bound
                        && turned_in_here >= self.options.bind_hub_quests
                        && turned_in_here > at_bind
                })
            })
            .map(|npc| npc.id)
            .collect()
    }

    /// The last of the standing a faction's walls need, earned on its kills once its quests
    /// have given what they give (the player: "I usually run the quest in south felwood, then
    /// one in north, then grind if I'm still missing rep"). Only when the group is at most
    /// [`MAX_EARN_KILLS`] kills short, no quest in the log still gives that faction any, and a
    /// camp of its kills is close ([`EARN_APPROACH_SECONDS`]): the nearest. Timbermaw Ally and
    /// Deadwood of the North, with Speak to Nafien between, give Timbermaw Hold 505 of the 500
    /// its tunnels need, so this rarely runs; fewer than those quests leaves the tunnels shut.
    fn earn_standing(&mut self) {
        let simulator = self.simulator;
        let world = simulator.world();
        if self.dungeons.focus.is_some() || simulator.timed_active(&self.state) {
            return;
        }
        for reputation in &world.data.reputations {
            let faction = reputation.faction;
            let Some(short) = simulator.short_of_gate(&self.state, faction) else {
                continue;
            };
            let per_kill = reputation.kill.value as f32;
            if per_kill <= 0.0 || short / per_kill > MAX_EARN_KILLS {
                continue;
            }
            // Quests first: one still to hand in gives the faction more.
            let quests_left = self.state.members.iter().any(|character| {
                character.log.iter().any(|active| {
                    world.data.quest(active.id).is_some_and(|quest| {
                        quest
                            .rewards
                            .reputation
                            .iter()
                            .any(|(of, value)| *of == faction && *value > 0)
                    })
                })
            });
            if quests_left {
                continue;
            }
            // Only camps a straight line puts near are simulated.
            let here = self.state.position;
            let best = reputation
                .killed
                .iter()
                .filter(|npc| {
                    world.data.npc(**npc).is_some_and(|npc| {
                        npc.spawns.iter().any(|spawn| {
                            spawn
                                .distance(&here)
                                .is_some_and(|yards| yards <= EARN_YARDS)
                        })
                    })
                })
                .filter_map(|npc| {
                    let trial = self.trial(&[Step::Earn(*npc, faction)])?;
                    (trial.approach <= EARN_APPROACH_SECONDS).then_some((trial.seconds, *npc))
                })
                .min_by(|a, b| a.0.total_cmp(&b.0).then(a.1.cmp(&b.1)));
            if let Some((_, npc)) = best {
                self.apply(Step::Earn(npc, faction));
            }
        }
    }

    /// Set the hearthstone with a hub's innkeeper right here (`here_seconds`), when there is
    /// one (see [`Planner::hub_innkeepers`]).
    fn bind_here(&mut self) {
        if self.simulator.timed_active(&self.state) {
            return;
        }
        let limit = self.options.here_seconds;
        let best = self
            .hub_innkeepers()
            .into_iter()
            .filter_map(|npc| Some((npc, self.trial(&[Step::SetHearth(npc)])?.seconds)))
            .filter(|(_, seconds)| *seconds <= limit)
            .min_by(|a, b| a.1.total_cmp(&b.1).then(a.0.cmp(&b.0)));
        if let Some((npc, _)) = best {
            self.apply(Step::SetHearth(npc));
        }
    }

    /// Nothing nearby: the most efficient trip anywhere, to a new quest, to a quest's
    /// objectives in the log or to hand quests in. New quests have to beat the threshold. The
    /// plan sees the quests it took on through, whatever the trip is worth, so the guide never
    /// has one taken and left. The quests found in the log when planning began
    /// ([`Planner::found`]) were never judged, so they have to beat the threshold too. Before
    /// 2026-12-02 they needed only to be worth something. An Undead pair at 29, with nothing
    /// else worth a trip from Undercity, spent an hour on the level 11 to 22 quests they had
    /// carried for levels (The Family Crypt, level 13: 460 XP for 12 minutes). Those wait until
    /// the route passes them, or until nothing anywhere is worth a trip
    /// ([`Planner::travel_on`]).
    fn move_on(&mut self) -> bool {
        // Zone by zone: everything left in this zone first, nearest first, then the next zone.
        if self.sweeping() {
            if let Some(first) = self.left_in_zone()
                && self.go_do(first)
            {
                return true;
            }
            return self.next_zone().is_some_and(|step| self.move_to(step));
        }
        let next = if self.options.batch_zones {
            self.best_zone()
        } else {
            let threshold = self.threshold();
            let mut options: Vec<(f32, Step)> = self
                .worthwhile()
                .into_iter()
                .map(|(id, efficiency)| (efficiency, Step::Accept(id)))
                .collect();
            options.extend(self.log_trips().into_iter().filter(|(efficiency, step)| {
                *efficiency >= threshold || !quest_of(step).is_some_and(|id| self.found(id))
            }));
            options.retain(|(efficiency, _)| *efficiency > 0.0);
            best_option(options)
        };
        let Some(step) = next else {
            return false;
        };
        if let Some(first) = self.before_leaving(&step)
            && self.go_do(first)
        {
            return true;
        }
        self.move_to(step)
    }

    /// Where to move on to, by zones (`batch_zones`): every quest on offer and every trip
    /// for one in the log, grouped by the zone each begins in, and each zone judged by what is
    /// worth doing once there (a quest's XP per second of its own work, without the trip in,
    /// beats the threshold, and the plan's own quests, which are seen through anyway), the
    /// trip in counted once: the nearest of them. A zone whose whole isn't worth the trip
    /// offers what is on its own, as moving on did before: a quest worth the trip alone, or one
    /// of the plan's own. The step: the best in the best zone. A Human Warrior's route flew from
    /// Ashenvale to Stormwind for one quest, to Stonetalon for its item and hearthed back to
    /// hand it in, then changed zone 11 times in 2½ hours at level 33 for single steps, each
    /// worth more on its own than a zone of quests.
    fn best_zone(&self) -> Option<Step> {
        let data = self.simulator.world().data;
        let choice = |efficiency: f32, step: Step, trial: &Trial, own: bool| Choice {
            step,
            efficiency,
            cost: (trial.seconds + trial.penalty).max(1.0),
            approach: trial.approach,
            zone: travel_cost::zone(data, &trial.first_end),
            own,
            at: trial.first_end,
        };
        let mut options: Vec<Choice> = self
            .worth_trials(0.0)
            .into_iter()
            .map(|(id, efficiency, trial)| choice(efficiency, Step::Accept(id), &trial, false))
            .collect();
        for (efficiency, step, trial) in self.log_trip_trials() {
            let own = !quest_of(&step).is_some_and(|id| self.found(id));
            options.push(choice(efficiency, step, &trial, own));
        }
        options.retain(|option| option.efficiency > 0.0);
        choose_zone(&options, self.threshold())
    }

    /// Work where the route is now (see [`Planner::move_to`]). Always true.
    fn move_to_here(&mut self) -> bool {
        let data = self.simulator.world().data;
        if let Some(zone) = travel_cost::zone(data, &self.state.position) {
            self.working = Some(zone);
        }
        true
    }

    /// Go and do `step` ([`Planner::go_do`]), moving on to work where it ends.
    fn move_to(&mut self, step: Step) -> bool {
        if !self.go_do(step) {
            return false;
        }
        let data = self.simulator.world().data;
        if let Some(zone) = self
            .reports
            .last()
            .and_then(|report| travel_cost::zone(data, &report.position))
        {
            self.working = Some(zone);
        }
        true
    }

    /// When `next` is in another zone than the one the route works in ([`Planner::working`]):
    /// what to do in that one first (`finish_zone`), the
    /// nearest of the plan's quests to hand in or work here and the quests here worth doing,
    /// up to `zone_stretch` levels above the window. Each would otherwise wait for a trip back:
    /// a Human Warrior's route to 60 came back to a zone 97 times for work it could have done
    /// before leaving (57 hand-ins, 62 quests a level or two above it), about 19 hours of
    /// trips in and out.
    fn before_leaving(&self, next: &Step) -> Option<Step> {
        if !self.options.finish_zone {
            return None;
        }
        let data = self.simulator.world().data;
        let here = self
            .working
            .or_else(|| travel_cost::zone(data, &self.state.position))?;
        let ends_here = self
            .trial(std::slice::from_ref(next))
            .is_some_and(|trial| travel_cost::zone(data, &trial.end) == Some(here));
        if ends_here {
            return None;
        }
        self.left_in_zone()
    }

    /// What is left to do in the zone the route works in ([`Planner::before_leaving`]), the
    /// nearest first: the plan's quests to hand in or work here, and the quests here worth
    /// doing (in the zone sweep, every one it can do), up to `zone_stretch` levels above the
    /// window.
    fn left_in_zone(&self) -> Option<Step> {
        let data = self.simulator.world().data;
        let here = self
            .working
            .or_else(|| travel_cost::zone(data, &self.state.position))?;
        let in_zone = |step: &Step| {
            self.trial(std::slice::from_ref(step))
                .filter(|trial| travel_cost::zone(data, &trial.end) == Some(here))
        };
        // A quick look first: a giver or ender with no spot in this zone isn't met here (one
        // with no spot at all, an item, might be).
        let may_be_here = |ends: &[model::Endpoint]| {
            let mut spots = ends
                .iter()
                .flat_map(|end| data.endpoint_positions(*end))
                .peekable();
            spots.peek().is_none() || spots.any(|spot| travel_cost::zone(data, spot) == Some(here))
        };
        let quest = |id: QuestId| data.quest(id);
        let threshold = self.threshold();
        let above = self.zone_above();
        let level = group::lowest_level(&self.state);
        let mut options: Vec<(f32, Step)> = Vec::new();
        for id in self.finished() {
            if !self.found(id)
                && quest(id).is_some_and(|quest| may_be_here(&quest.ends))
                && self.hands_in_now(id)
                && let Some(trial) = in_zone(&Step::TurnIn(id))
            {
                options.push((trial.approach, Step::TurnIn(id)));
            }
        }
        for id in self.workable() {
            if !self.found(id)
                && self.simulator.world().quest_difficulty(id) <= level.saturating_add(above)
                && let Some(trial) = in_zone(&Step::Complete(id))
            {
                options.push((trial.approach, Step::Complete(id)));
            }
        }
        if self.room() {
            for id in self.available_above(above) {
                if !quest(id).is_some_and(|quest| may_be_here(&quest.starts)) {
                    continue;
                }
                let Some(trial) = in_zone(&Step::Accept(id)) else {
                    continue;
                };
                let worth = self.whole(id).is_some_and(|whole| {
                    if self.sweeping() {
                        self.sweep_takes(id)
                    } else {
                        self.judged(id, whole.efficiency()) >= threshold
                    }
                });
                if worth {
                    options.push((trial.approach, Step::Accept(id)));
                }
            }
        }
        options
            .into_iter()
            .min_by(|a, b| {
                a.0.total_cmp(&b.0)
                    .then_with(|| quest_of(&a.1).cmp(&quest_of(&b.1)))
            })
            .map(|(_, step)| step)
    }

    /// Trips for the quests in the log, each with what it is worth: working one's objectives
    /// (judged as [`Planner::judged`] does) and handing it in, or handing in a finished one
    /// with the others a short walk from there ([`Planner::turn_in_trip`]). Class quests
    /// (`class_quests`) are always worth it.
    fn log_trips(&self) -> Vec<(f32, Step)> {
        self.log_trip_trials()
            .into_iter()
            .map(|(efficiency, step, _)| (efficiency, step))
            .collect()
    }

    /// [`Planner::log_trips`], with each trip's trial.
    fn log_trip_trials(&self) -> Vec<(f32, Step, Trial)> {
        let threshold = self.threshold();
        let mut trips = Vec::new();
        for id in self.workable() {
            let steps = [Step::Complete(id), Step::TurnIn(id)];
            if let Some(trip) = self.trial_from(self.state.clone(), &steps) {
                let trial = self.with_chain(id, trip, threshold);
                trips.push((
                    self.judged(id, trial.efficiency()),
                    Step::Complete(id),
                    trial,
                ));
            }
        }
        for id in self.finished() {
            if let Some(trip) = self.turn_in_trip(id) {
                let trial = self.with_chain(id, trip, threshold);
                let efficiency = if self.pinned(id) {
                    trial.efficiency().max(threshold)
                } else {
                    trial.efficiency()
                };
                trips.push((efficiency, Step::TurnIn(id), trial));
            }
        }
        trips
    }

    /// Whether everyone with `id` in the log had it when planning began, from their snapshot
    /// ([`sim::ActiveQuest::found`]): no plan took it on. A plan in segments, or a group's
    /// plan from its meeting, carries the quests it took on with the mark off.
    fn found(&self, id: QuestId) -> bool {
        self.state
            .members
            .iter()
            .flat_map(|character| &character.log)
            .filter(|active| active.id == id)
            .all(|active| active.found)
    }

    /// In a dungeon block, when nothing is nearby: its nearest step, whatever it is worth. Every
    /// one of them is done before the run, so their work takes as long in any order: what the
    /// order changes is the trips between them. Nearest is the shortest trip to where a step's
    /// work begins (`Trial::approach`), not the step's whole time, which would put off a quest
    /// just taken whose work is right there, ride off for the block's next pickup and come
    /// back for it later (a tester: "they are told to take Strange Pylons which is out of their
    /// way, then go do other quests before coming back to do Strange Pylons together with
    /// other quests in the area").
    fn move_on_focus(&mut self) -> bool {
        let mut options: Vec<(f32, Step)> = Vec::new();
        let steps = self
            .available()
            .into_iter()
            .map(Step::Accept)
            .chain(self.unfinished().into_iter().map(Step::Complete))
            .chain(self.finished().into_iter().map(Step::TurnIn))
            .chain(self.summons_ahead().into_iter().map(Step::Fetch));
        for step in steps {
            if let Some(trial) = self.trial(std::slice::from_ref(&step)) {
                options.push((trial.approach, step));
            }
        }
        let nearest = options.into_iter().min_by(|a, b| {
            a.0.total_cmp(&b.0)
                .then_with(|| quest_of(&a.1).cmp(&quest_of(&b.1)))
        });
        match nearest {
            Some((_, Step::Fetch(item))) => self.move_to(Step::Fetch(item)) && self.make(item),
            Some((_, step)) => self.move_to(step),
            None => false,
        }
    }

    /// With what a summoning item is made from just looted (the Sacred Mallet), make it while
    /// here, before anything nearby leads the route away. True when there is nothing to make,
    /// or it can't be.
    fn make(&mut self, looted: ItemId) -> bool {
        if let Some(summon) = self.simulator.world().summon_from(looted)
            && !self.go_do(Step::Fetch(summon.item))
        {
            self.dungeons.no_fetch.insert(summon.item);
        }
        true
    }

    /// The summoning items the runs still to come want ([`dungeon::Block::summons_ahead`]), from
    /// their level on.
    fn summons_ahead(&self) -> BTreeSet<ItemId> {
        let level = group::lowest_level(&self.state);
        self.dungeons
            .blocks
            .iter()
            .filter(|block| self.dungeons.alone || level >= block.level)
            .flat_map(|block| {
                let elsewhere = self.carried_elsewhere(block.dungeon);
                block.summons_ahead(&self.block_view(block, &elsewhere))
            })
            .collect()
    }

    /// When no quest is left worth doing, even for the new-area move: grind until the lowest
    /// character's next level, at the camp with the most XP per second (its trip and travel
    /// cost counted) of the `GRIND_TRIALS` the simulator estimates quickest; on a tie, the
    /// lowest NPC id. Each level opens quests (min levels, the level window), so the planner
    /// looks again after it. Routes that never run dry don't grind.
    fn grind(&mut self) -> bool {
        let lowest = group::lowest_level(&self.state);
        if lowest >= MAX_LEVEL || lowest >= self.options.target_level {
            return false;
        }
        let level = lowest + 1;
        let best = self
            .simulator
            .grind_candidates(&self.state, level)
            .into_iter()
            .take(GRIND_TRIALS)
            .filter_map(|(npc, _)| {
                let trial = self.trial(&[Step::Grind(npc, level)])?;
                Some((trial.efficiency(), npc))
            })
            .max_by(|a, b| a.0.total_cmp(&b.0).then(b.1.cmp(&a.1)));
        match best {
            Some((_, npc)) => self.move_to(Step::Grind(npc, level)),
            None => false,
        }
    }

    /// Go and do `step`, from wherever the route is: back to a hub, hearth there when that
    /// saves enough, after any errands a character's own teleport reaches first. With such
    /// errands waiting (a druid's Moonglade), hearth even when it costs the step a little.
    fn go_do(&mut self, step: Step) -> bool {
        self.hand_in_spoiling(&step);
        let detour = if self.hearth_ready() {
            self.pending_detour()
        } else {
            None
        };
        let hearth = self.hearth_first(&step)
            || (detour.is_some() && self.hearth_saves(&step, -DETOUR_HEARTH_SECONDS))
            // Out of a camp or a cave whenever hearthing is no slower than running.
            || (self.on_hostile_ground() && self.hearth_saves(&step, 0.0));
        if hearth {
            for errand in detour.into_iter().flatten() {
                if !self.apply(errand) {
                    break;
                }
            }
            self.apply(Step::Hearth);
        }
        self.apply(step)
    }
}

/// The mobs these steps kill: for their own quests, for others on the way, and those that attack.
fn killed(reports: &[StepReport]) -> BTreeSet<NpcId> {
    reports
        .iter()
        .flat_map(|report| {
            let hunted = report.hunted.iter().map(|(npc, _)| *npc);
            let passed = report.en_route.iter().map(|kills| kills.npc);
            let fought = report.fought.iter().map(|(npc, _)| *npc);
            hunted.chain(passed).chain(fought)
        })
        .collect()
}

/// A step to move on to ([`Planner::best_zone`]), with what it is worth.
#[derive(Debug, Clone)]
struct Choice {
    step: Step,
    /// XP per second on its own, its trip there counted, as the planner judges it
    /// ([`Planner::judged`]: pinned quests count as worth the threshold).
    efficiency: f32,
    /// Its seconds, travel cost included ([`PlanOptions::travel_cost`]).
    cost: f32,
    /// The trip to where it begins, part of `cost`.
    approach: f32,
    /// The zone it begins in.
    zone: Option<UiMapId>,
    /// One of the plan's own quests, seen through whatever it is worth.
    own: bool,
    /// Where it begins: the giver, the last place of its work, the ender.
    at: Position,
}

impl Choice {
    /// Its XP as judged.
    fn value(&self) -> f32 {
        self.efficiency * self.cost
    }

    /// Its own work, without the trip there.
    fn work(&self) -> f32 {
        (self.cost - self.approach).max(1.0)
    }

    /// Worth moving on to by itself: worth the trip, or one of the plan's own.
    fn alone(&self, threshold: f32) -> bool {
        self.own || self.efficiency >= threshold
    }
}

/// The step to move on to among `options`, by zones: each zone is judged by what is worth
/// doing once there (its XP per second of its own work beats `threshold`, or it is one of the
/// plan's own), the trip in counted once, the nearest of them. A zone whose whole isn't worth
/// the trip offers what is on its own. The best step of the best zone.
fn choose_zone(options: &[Choice], threshold: f32) -> Option<Step> {
    let mut zones: BTreeMap<UiMapId, Vec<&Choice>> = BTreeMap::new();
    let mut candidates: Vec<(f32, Vec<&Choice>)> = Vec::new();
    for option in options {
        match option.zone {
            Some(zone) => zones.entry(zone).or_default().push(option),
            None if option.alone(threshold) => candidates.push((option.efficiency, vec![option])),
            None => {}
        }
    }
    for members in zones.into_values() {
        let there: Vec<&Choice> = members
            .iter()
            .copied()
            .filter(|option| option.own || option.value() / option.work() >= threshold)
            .collect();
        let nearest = there
            .iter()
            .map(|option| option.approach)
            .fold(f32::INFINITY, f32::min);
        let judged = there.iter().map(|option| option.value()).sum::<f32>()
            / (there.iter().map(|option| option.work()).sum::<f32>() + nearest).max(1.0);
        if !there.is_empty() && (judged >= threshold || there.iter().any(|option| option.own)) {
            candidates.push((judged, there));
        } else {
            candidates.extend(
                members
                    .into_iter()
                    .filter(|option| option.alone(threshold))
                    .map(|option| (option.efficiency, vec![option])),
            );
        }
    }
    let (_, best) = candidates.into_iter().max_by(|a, b| a.0.total_cmp(&b.0))?;
    best_option(
        best.into_iter()
            .map(|option| (option.efficiency, option.step.clone()))
            .collect(),
    )
}

/// Distance from `point` to the segment `from`–`to`, and how far along it (0–1) the nearest
/// point is. `None` on another map.
pub(crate) fn offset_along(from: &Position, to: &Position, point: &Position) -> Option<(f32, f32)> {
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
    Some((nearest.distance(point)?, t))
}

/// The NPC of an errand done on the way, to order errands passed at the same spot.
fn errand_npc(step: &Step) -> Option<NpcId> {
    match step {
        Step::Train(npc) | Step::FlightPath(npc) | Step::SetHearth(npc) | Step::Auction(npc) => {
            Some(*npc)
        }
        _ => None,
    }
}

/// Errands before hearthing are at most this many yards from where a teleport lands (Moonglade's
/// Great Bear Spirit is 370 from the druid's landing spot).
const DETOUR_YARDS: f32 = 500.0;
/// At most this many errands on one teleport before hearthing.
const DETOUR_STEPS: usize = 8;
/// With errands a teleport reaches waiting, the group hearths when that costs the next step at
/// most this many seconds more.
const DETOUR_HEARTH_SECONDS: f32 = 60.0;
/// One character goes alone on an errand of its own ([`Planner::errand_alone`]) when that
/// saves at least this many seconds: the others wait idle, and the player switches over.
const ALONE_MIN_SAVING_SECONDS: f32 = 60.0;

/// Hostile ground (see [`Planner::on_hostile_ground`]): this many mob spawns within this many
/// yards **(verify)**: a camp you would fight your way out of.
const ESCAPE_SPAWNS: usize = 8;
const ESCAPE_YARDS: f32 = 60.0;

/// A quest turned in at most this many yards from an inn is turned in at its hub.
const HUB_YARDS: f32 = 150.0;
/// The hearthstone set within this many yards of an inn is set there already.
const BOUND_YARDS: f32 = 300.0;

fn quest_of(step: &Step) -> Option<QuestId> {
    match step {
        Step::Accept(id) | Step::Complete(id) | Step::TurnIn(id) | Step::Abandon(id) => Some(*id),
        _ => None,
    }
}

/// The most efficient of `options`; on a tie, the step for the lowest quest.
fn best_option(options: Vec<(f32, Step)>) -> Option<Step> {
    options
        .into_iter()
        .max_by(|a, b| {
            a.0.total_cmp(&b.0)
                .then_with(|| quest_of(&b.1).cmp(&quest_of(&a.1)))
        })
        .map(|(_, step)| step)
}

/// A quest this many levels or more below a character gives half XP on Forever, in a zone the
/// character has left behind: not worth the search.
const LEFT_BEHIND_LEVELS: u16 = 10;

/// Whether a quest of `quest_level` is from a zone a character at `level` has left behind.
fn left_behind(quest_level: u8, level: u8) -> bool {
    u16::from(quest_level) + LEFT_BEHIND_LEVELS <= u16::from(level)
}

#[cfg(test)]
mod tests {
    use model::Class;
    use model::MapId;
    use model::Position;
    use model::Race;
    use sim::Member;
    use sim::Members;
    use sim::Settings;
    use sim::TimeModel;
    use sim::World;
    use travel::FlightAccess;

    use testresult::TestResult;

    use super::*;

    /// The Hollow Barrow's quests, its pre-quest and the locket's follow-up.
    fn barrow_quest(id: QuestId) -> bool {
        (90029..=90033).contains(&id.0) || id.0 == 90047
    }

    /// A Human of this class at level 1, who knows every flight point.
    fn member(class: Class) -> Member {
        Member {
            race: Race::Human,
            class,
            flights: FlightAccess::All,
            start_level: 1,
            rested: 0,
        }
    }

    /// Alone at the abbey.
    fn settings(class: Class) -> Settings {
        Settings::solo(member(class), Position::new(MapId(0), 400.0, 400.0))
    }

    /// A Warrior at this level, alone at the abbey.
    fn at_level(start_level: u8) -> Settings {
        Settings::solo(
            Member {
                start_level,
                ..member(Class::Warrior)
            },
            Position::new(MapId(0), 400.0, 400.0),
        )
    }

    fn options() -> PlanOptions {
        PlanOptions {
            target_level: 7,
            ..PlanOptions::default()
        }
    }

    /// A Warrior (the main) and a Mage at the abbey, at these levels.
    fn pair(warrior: u8, mage: u8) -> Settings {
        Settings {
            members: Members::new(vec![
                Member {
                    start_level: warrior,
                    ..member(Class::Warrior)
                },
                Member {
                    start_level: mage,
                    ..member(Class::Mage)
                },
            ])
            .expect("one faction"),
            start: Position::new(MapId(0), 400.0, 400.0),
            dungeon_runs: Default::default(),
            auction_house: Default::default(),
        }
    }

    #[test]
    fn a_class_breadcrumb_is_worth_a_trip_once_what_it_opens_is_in_reach() {
        let data = model::fixture::thornvale();
        let world = World::new(&data);
        let summons = QuestId(90042);
        assert_eq!(world.follow_ups(summons), [QuestId(90043)]);
        // A Warrior and a Mage at 10 at the abbey; the mage has had Summons to Highport in its
        // log since before the plan: a breadcrumb to a level 14 quest in Highport.
        let simulator = Simulator::new(&world, pair(10, 10), TimeModel::default());
        let options = options();
        let mut state = simulator.start();
        state.members[1].log.push(sim::ActiveQuest {
            id: summons,
            progress: Vec::new(),
            accepted_at: 0.0,
            finished: false,
            found: true,
        });
        let planner = |state: State| Planner {
            simulator: &simulator,
            options: &options,
            state,
            steps: Vec::new(),
            reports: Vec::new(),
            unusable: BTreeSet::new(),
            on_the_way: false,
            handing_in: false,
            stretch: (0, 0),
            on_level: None,
            dungeons: Dungeons::default(),
            working: None,
            left: BTreeMap::new(),
            last_zone: None,
            wholes: RefCell::default(),
            follow_ups: RefCell::default(),
        };
        let at_ten = planner(state.clone());
        assert!(!at_ten.pinned(summons));
        // A class quest with work or a reward of its own is still wanted whatever it gives.
        assert!(at_ten.pinned(QuestId(90010)));
        // Its hand-in is worth its XP, not a trip to Highport on its own (Journey to the
        // Marsh: "is that really worth it? Just to hand in a breadcrumb?").
        let threshold = at_ten.threshold();
        let trip = at_ten
            .log_trips()
            .into_iter()
            .find(|(_, step)| *step == Step::TurnIn(summons));
        assert!(
            trip.as_ref()
                .is_some_and(|(efficiency, _)| *efficiency < threshold),
            "{trip:?} against {threshold}"
        );
        // Once the mage could take what it opens, it is a class quest like any other.
        state.members[1].level = 14;
        assert!(planner(state).pinned(summons));
    }

    /// Once a split group met at Bloodhoof, the rogue was sent round the Mulgore quests the
    /// druid had done alone: a quest someone has handed in isn't planned for the others.
    #[test]
    fn a_quest_someone_has_handed_in_is_not_for_the_others() {
        let data = model::fixture::thornvale();
        let world = World::new(&data);
        let mage = Member {
            start_level: 4,
            ..member(Class::Mage)
        };
        let settings = Settings {
            members: Members::new(vec![mage.clone(), mage]).expect("one faction"),
            ..pair(4, 4)
        };
        let simulator = Simulator::new(&world, settings, TimeModel::default());
        let options = options();
        let planner = |state: State| Planner {
            simulator: &simulator,
            options: &options,
            state,
            steps: Vec::new(),
            reports: Vec::new(),
            unusable: BTreeSet::new(),
            on_the_way: false,
            handing_in: false,
            stretch: (0, 0),
            on_level: None,
            dungeons: Dungeons::default(),
            working: None,
            left: BTreeMap::new(),
            last_zone: None,
            wholes: RefCell::default(),
            follow_ups: RefCell::default(),
        };
        let (grain, study) = (QuestId(90003), QuestId(90010));
        let mut state = simulator.start();
        let available = planner(state.clone()).available();
        assert!(available.contains(&grain) && available.contains(&study));
        // The first mage did both on its own. Pilfered Grain isn't for the other; Arcane Study,
        // a mage's class quest, is each mage's own.
        state.members[0].completed.extend([grain, study]);
        let available = planner(state).available();
        assert!(!available.contains(&grain));
        assert!(available.contains(&study));
    }

    #[test]
    fn hostile_ground_is_a_camp_or_an_elite_near() {
        let data = model::fixture::thornvale();
        let world = World::new(&data);
        let options = options();
        let on_hostile_ground = |level, at: Position| {
            let simulator = Simulator::new(
                &world,
                Settings {
                    start: at,
                    ..at_level(level)
                },
                TimeModel::default(),
            );
            let planner = Planner {
                simulator: &simulator,
                options: &options,
                state: simulator.start(),
                steps: Vec::new(),
                reports: Vec::new(),
                unusable: BTreeSet::new(),
                on_the_way: false,
                handing_in: false,
                stretch: (0, 0),
                on_level: None,
                dungeons: Dungeons::default(),
                working: None,
                left: BTreeMap::new(),
                last_zone: None,
                wholes: RefCell::default(),
                follow_ups: RefCell::default(),
            };
            planner.on_hostile_ground()
        };
        // The kobold camp, with Gruk the Breaker (elite, 7) 40 yards off.
        let kobolds = Position::new(MapId(0), 130.0, 180.0);
        assert!(on_hostile_ground(6, kobolds));
        // Far above him and the kobolds: nothing to fear.
        assert!(!on_hostile_ground(12, kobolds));
        // The bandits' camp: five of them, not enough. The abbey: no mobs.
        assert!(!on_hostile_ground(
            5,
            Position::new(MapId(0), 1200.0, 710.0)
        ));
        assert!(!on_hostile_ground(1, Position::new(MapId(0), 400.0, 400.0)));
    }

    #[test]
    fn grinds_to_the_next_level_where_no_quest_is_left() {
        let data = model::fixture::thornvale();
        let world = World::new(&data);
        let simulator = Simulator::new(&world, at_level(3), TimeModel::default());
        let options = options();
        let mut planner = Planner {
            simulator: &simulator,
            options: &options,
            state: simulator.start(),
            steps: Vec::new(),
            reports: Vec::new(),
            unusable: BTreeSet::new(),
            on_the_way: false,
            handing_in: false,
            stretch: (0, 0),
            on_level: None,
            dungeons: Dungeons::default(),
            working: None,
            left: BTreeMap::new(),
            last_zone: None,
            wholes: RefCell::default(),
            follow_ups: RefCell::default(),
        };
        assert!(planner.grind());
        assert!(
            matches!(planner.steps.last(), Some(Step::Grind(_, 4))),
            "{:?}",
            planner.steps
        );
        assert_eq!(group::lowest_level(&planner.state), 4);
        // Never past the target.
        planner.state.members[0].level = options.target_level;
        let steps = planner.steps.len();
        assert!(!planner.grind());
        assert_eq!(planner.steps.len(), steps);
    }

    #[test]
    fn a_blocks_quest_with_its_work_here_is_done_before_riding_off_for_another() -> TestResult {
        // A dungeon block's quests, as Strange Pylons and Twisted Evils were for Maraudon (a
        // tester: "they are told to take Strange Pylons which is out of their way, then go do
        // other quests before coming back"): Wolves at the Fence is in the log with its wolves
        // right here, and Farmer Edda's Pilfered Grain a ride away, nearer than all the wolves
        // take to kill. Both are done before the run, so the wolves come first.
        let data = model::fixture::thornvale();
        let world = World::new(&data);
        let simulator = Simulator::new(&world, at_level(2), TimeModel::default());
        let options = options();
        let mut state = simulator.start();
        for step in [
            Step::Accept(QuestId(90001)),
            Step::TurnIn(QuestId(90001)),
            Step::Accept(QuestId(90002)),
        ] {
            simulator.step(&mut state, &step)?;
        }
        state.position = Position::new(MapId(0), 300.0, 600.0);
        let wolves = Step::Complete(QuestId(90002));
        let grain = Step::Accept(QuestId(90003));
        let mut planner = Planner {
            simulator: &simulator,
            options: &options,
            state,
            steps: Vec::new(),
            reports: Vec::new(),
            unusable: BTreeSet::new(),
            on_the_way: false,
            handing_in: false,
            stretch: (0, 0),
            on_level: None,
            dungeons: Dungeons::default(),
            working: None,
            left: BTreeMap::new(),
            last_zone: None,
            wholes: RefCell::default(),
            follow_ups: RefCell::default(),
        };
        planner.dungeons.focus = Some(Focus {
            quests: [QuestId(90002), QuestId(90003)].into(),
            for_the_run: BTreeSet::new(),
        });
        let work = planner
            .trial(std::slice::from_ref(&wolves))
            .ok_or("the wolves")?;
        let ride = planner
            .trial(std::slice::from_ref(&grain))
            .ok_or("the grain")?;
        // By their whole time, the ride to Edda would come first.
        assert!(
            ride.seconds < work.seconds,
            "ride {} s, wolves {} s",
            ride.seconds,
            work.seconds
        );
        assert!(work.approach < ride.approach);
        assert!(planner.move_on_focus());
        assert_eq!(planner.steps.first(), Some(&wolves), "{:?}", planner.steps);
        Ok(())
    }

    /// A planner at `state`, as the main loop has it between cycles.
    pub(crate) fn planner_at<'a, 'w>(
        simulator: &'a Simulator<'w>,
        options: &'a PlanOptions,
        state: State,
    ) -> Planner<'a, 'w> {
        Planner {
            simulator,
            options,
            state,
            steps: Vec::new(),
            reports: Vec::new(),
            unusable: BTreeSet::new(),
            on_the_way: false,
            handing_in: false,
            stretch: (0, 0),
            on_level: None,
            dungeons: Dungeons::default(),
            working: None,
            left: BTreeMap::new(),
            last_zone: None,
            wholes: RefCell::default(),
            follow_ups: RefCell::default(),
        }
    }

    /// A graph with nothing but a tunnel the Thornvale Diggers let through from Unfriendly
    /// (as Timbermaw Hold's), on a map of its own: the world sees the gate.
    fn diggers_tunnel() -> model::navigation::NavGraph {
        use model::navigation::NavGraph;
        use model::navigation::NavLink;
        use model::navigation::NavNode;
        let pass = model::Pass::Standing(model::FactionId(9001), model::Standing::Unfriendly);
        let link = |from, to| NavLink {
            from,
            to,
            seconds: 3.0,
            pass: Some(pass),
        };
        let node = |x| NavNode { x, y: 0.0, z: 0.0 };
        let links = vec![link(0, 1), link(1, 0)];
        NavGraph {
            map: MapId(5),
            cluster_size: 100.0,
            clusters_per_side: 4,
            samples_per_side: 2,
            nodes: vec![node(0.0), node(10.0)],
            edge_start: vec![0, 1, 2],
            edges: links.iter().map(NavLink::edge).collect(),
            clusters: BTreeMap::new(),
            shape_start: Vec::new(),
            shape_points: Vec::new(),
            links,
            blocking: Vec::new(),
            cache: model::navigation::NavCache::default(),
        }
    }

    #[test]
    fn the_last_standing_a_tunnel_needs_is_earned_on_kills_after_the_quests() -> TestResult {
        // The player's routine for Timbermaw Hold: "I usually run the quest in south felwood,
        // then one in north, then grind if I'm still missing rep". The Kobold Camp's kills and
        // hand-in leave the diggers' standing 100 short of Unfriendly: four kobolds more.
        let mut data = model::fixture::thornvale();
        data.navigation.push(std::rc::Rc::new(diggers_tunnel()));
        let world = World::new(&data);
        let simulator = Simulator::new(&world, at_level(3), TimeModel::default());
        let options = options();
        let diggers = model::FactionId(9001);
        let mut state = simulator.start();
        state.members[0]
            .completed
            .extend([QuestId(90001), QuestId(90002)]);
        let mut planner = planner_at(&simulator, &options, state);
        assert!(planner.apply(Step::Accept(QuestId(90005))));
        assert!(planner.apply(Step::Complete(QuestId(90005))));
        // Its hand-in gives more: no kills for the standing before it.
        assert!(
            !planner
                .steps
                .iter()
                .any(|step| matches!(step, Step::Earn(..)))
        );
        assert!(planner.apply(Step::TurnIn(QuestId(90005))));
        assert_eq!(
            planner.steps.last(),
            Some(&Step::Earn(model::NpcId(90121), diggers)),
            "{:?}",
            planner.steps
        );
        assert_eq!(simulator.short_of_gate(&planner.state, diggers), None);
        // Far short, the kills aren't made: 1500 is 60 kobolds.
        planner.state.members[0].reputation.insert(diggers, -4500.0);
        let steps = planner.steps.len();
        planner.earn_standing();
        assert_eq!(planner.steps.len(), steps);
        Ok(())
    }

    /// Every quest of the fixture but `keep`, to skip.
    fn all_but(data: &model::Dataset, keep: &[u32]) -> BTreeSet<QuestId> {
        data.quests
            .keys()
            .copied()
            .filter(|id| !keep.contains(&id.0))
            .collect()
    }

    #[test]
    fn a_zones_hand_ins_come_before_moving_on_to_another() -> TestResult {
        // Wolves at the Fence done, and Shipment to Highport taken in Brookmere: its hand-in is
        // in Highport, another zone, the wolves' back at the abbey in this one.
        let data = model::fixture::thornvale();
        let world = World::new(&data);
        let simulator = Simulator::new(&world, at_level(5), TimeModel::default());
        let mut options = PlanOptions {
            skip: all_but(&data, &[90001, 90002, 90014]),
            ..options()
        };
        let mut state = simulator.start();
        for step in [
            Step::Accept(QuestId(90001)),
            Step::TurnIn(QuestId(90001)),
            Step::Accept(QuestId(90002)),
            Step::Complete(QuestId(90002)),
            Step::Accept(QuestId(90014)),
        ] {
            simulator.step(&mut state, &step)?;
        }
        let wolves = Step::TurnIn(QuestId(90002));
        let shipment = Step::TurnIn(QuestId(90014));
        let planner = planner_at(&simulator, &options, state.clone());
        assert_eq!(planner.before_leaving(&shipment), Some(wolves.clone()));
        // Not when the next step is in this zone.
        assert_eq!(planner.before_leaving(&wolves), None);
        options.finish_zone = false;
        let planner = planner_at(&simulator, &options, state);
        assert_eq!(planner.before_leaving(&shipment), None);
        Ok(())
    }

    #[test]
    fn a_zones_quest_a_level_above_is_done_before_moving_on() -> TestResult {
        // At 5, with Brookmere Bounty done: Thin the Murk Fins (6) is on offer in Brookmere,
        // where Shipment to Highport is taken for another zone.
        let data = model::fixture::thornvale();
        let world = World::new(&data);
        let simulator = Simulator::new(&world, at_level(5), TimeModel::default());
        // The greedy planner's stretch (`zone_stretch`); the zone sweep has its own
        // (`Sweep::above`).
        let mut options = PlanOptions {
            skip: all_but(&data, &[90014, 90022]),
            zone_stretch: 0,
            strategy: Strategy::Greedy,
            ..options()
        };
        let mut state = simulator.start();
        state.main_mut().completed.insert(QuestId(90008));
        simulator.step(&mut state, &Step::Accept(QuestId(90014)))?;
        assert_eq!(world.quest_difficulty(QuestId(90022)), 6);
        let shipment = Step::TurnIn(QuestId(90014));
        let planner = planner_at(&simulator, &options, state.clone());
        assert_eq!(planner.before_leaving(&shipment), None);
        options.zone_stretch = 1;
        let planner = planner_at(&simulator, &options, state);
        assert_eq!(
            planner.before_leaving(&shipment),
            Some(Step::Accept(QuestId(90022)))
        );
        Ok(())
    }

    #[test]
    fn moving_on_goes_to_the_zone_worth_most_not_the_best_single_step() {
        // A delivery in Highport worth 1 XP a second, its trip counted, against three quests in
        // Thornvale worth 0.8 each, most of that the trip there: once there, the three share it.
        let choice = |step: Step, efficiency: f32, cost: f32, approach: f32, zone: u32| Choice {
            step,
            efficiency,
            cost,
            approach,
            zone: Some(UiMapId(zone)),
            own: false,
            at: Position::new(MapId(0), 0.0, 0.0),
        };
        let delivery = choice(Step::TurnIn(QuestId(90014)), 1.0, 320.0, 300.0, 9002);
        let quests = [90003, 90011, 90020]
            .map(|id| choice(Step::Accept(QuestId(id)), 0.8, 400.0, 250.0, 9001));
        let mut options = vec![delivery.clone()];
        options.extend(quests.iter().cloned());
        assert_eq!(
            best_option(
                options
                    .iter()
                    .map(|option| (option.efficiency, option.step.clone()))
                    .collect()
            ),
            Some(delivery.step.clone())
        );
        // Thornvale: 3 x 320 XP over 3 x 150 s of work and one 250 s trip, 1.37 a second.
        assert_eq!(
            choose_zone(&options, 1.0),
            Some(Step::Accept(QuestId(90003)))
        );
        // Worth less than the threshold as a whole: each on its own, the delivery the best.
        assert_eq!(choose_zone(&options, 1.5), None);
        let own = Choice {
            own: true,
            ..delivery
        };
        options[0] = own;
        assert_eq!(
            choose_zone(&options, 1.5),
            Some(Step::TurnIn(QuestId(90014)))
        );
    }

    #[test]
    fn idle_grinds_are_dropped() {
        let data = model::fixture::thornvale();
        let world = World::new(&data);
        let simulator = Simulator::new(&world, at_level(3), TimeModel::default());
        let kobolds = model::NpcId(90121);
        // The second grind has nothing left to do once the first is done.
        let mut steps = vec![Step::Grind(kobolds, 4), Step::Grind(kobolds, 4)];
        let before = improve::states_before(&simulator, &simulator.start(), &steps);
        improve::drop_idle_steps(&simulator, &mut steps, &before);
        assert_eq!(steps, [Step::Grind(kobolds, 4)]);
    }

    #[test]
    fn a_way_back_after_the_hearth_is_dropped() {
        let data = model::fixture::thornvale();
        let world = World::new(&data);
        let simulator = Simulator::new(&world, pair(5, 5), TimeModel::default());
        let abbey = simulator.start().position;
        let highport = Position::new(MapId(0), 6000.0, 2000.0);
        // Moves put the hearth before the mage's way back from Highport: it hearths back with
        // everyone, and the way back has nothing left to do.
        let mut steps = vec![
            Step::Alone(1, Box::new(Step::GoTo(highport))),
            Step::Hearth,
            Step::Alone(1, Box::new(Step::GoTo(abbey))),
        ];
        let before = improve::states_before(&simulator, &simulator.start(), &steps);
        improve::drop_idle_steps(&simulator, &mut steps, &before);
        assert_eq!(
            steps,
            [Step::Alone(1, Box::new(Step::GoTo(highport))), Step::Hearth]
        );
    }

    #[test]
    fn binds_never_hearthed_to_are_dropped() {
        let bind = |npc| Step::SetHearth(model::NpcId(npc));
        let quest = Step::Accept(QuestId(90001));
        // Bound at 1 and hearthed to; bound at 2, then at 3 before any hearth; bound at 4 and
        // never used before the end.
        let mut steps = vec![
            bind(1),
            quest.clone(),
            Step::Hearth,
            bind(2),
            bind(3),
            Step::Hearth,
            bind(4),
            quest.clone(),
        ];
        assert!(drop_unused_binds(&mut steps));
        assert_eq!(
            steps,
            [
                bind(1),
                quest.clone(),
                Step::Hearth,
                bind(3),
                Step::Hearth,
                quest
            ]
        );
        assert!(!drop_unused_binds(&mut steps));
    }

    #[test]
    fn accepts_never_handed_in_are_found_with_their_work() {
        let (a, b) = (QuestId(1), QuestId(2));
        // `a` taken, given up and taken again, then handed in; `b` taken and worked, never
        // handed in.
        let steps = [
            Step::Accept(a),
            Step::Abandon(a),
            Step::Alone(0, Box::new(Step::Accept(b))),
            Step::Accept(a),
            Step::Complete(b),
            Step::TurnIn(a),
        ];
        assert_eq!(unused_accepts(&steps), [vec![0, 1], vec![2, 4]]);
    }

    #[test]
    fn work_done_by_an_earlier_step_comes_right_after_it() -> TestResult {
        let data = model::fixture::thornvale();
        let world = World::new(&data);
        let simulator = Simulator::new(&world, at_level(1), TimeModel::default());
        let (welcome, wolves, pelts) = (QuestId(90001), QuestId(90002), QuestId(90020));
        // Wolf Pelts' 6 pelts take 10 wolves, Wolves at the Fence's 8 among them; its step
        // after the pelts' hand-in, as Unfriendly Competition's came after Smuggler's
        // Paradise's (the player: "it's super strange to do one quest in a camp, go hand
        // something in, then go back to the same camp").
        let steps = vec![
            Step::Accept(welcome),
            Step::TurnIn(welcome),
            Step::Accept(wolves),
            Step::Accept(pelts),
            Step::Complete(pelts),
            Step::TurnIn(pelts),
            Step::Complete(wolves),
            Step::TurnIn(wolves),
        ];
        let (state, reports) = simulator
            .run_from(simulator.start(), &steps)
            .map_err(|(at, error)| format!("step {at}: {error}"))?;
        let end = reports.last().map(|report| report.time);
        let mut plan = Plan {
            steps,
            reports,
            state,
            stop: StopReason::TargetLevel,
            improved_by: None,
        };
        assert!(move_done_work(&simulator, &simulator.start(), &mut plan));
        assert_eq!(
            plan.steps[4..7],
            [
                Step::Complete(pelts),
                Step::Complete(wolves),
                Step::TurnIn(pelts)
            ]
        );
        assert_eq!(plan.reports[5].seconds, 0.0);
        assert_eq!(plan.reports.last().map(|report| report.time), end);
        // Where it is, nothing moves.
        assert!(!move_done_work(&simulator, &simulator.start(), &mut plan));
        Ok(())
    }

    #[test]
    fn quests_never_handed_in_are_not_picked_up() -> TestResult {
        let data = model::fixture::thornvale();
        let world = World::new(&data);
        let simulator = Simulator::new(&world, at_level(1), TimeModel::default());
        let (welcome, wolves, grain) = (QuestId(90001), QuestId(90002), QuestId(90003));
        let handed_in = vec![
            Step::Accept(welcome),
            Step::TurnIn(welcome),
            Step::Accept(wolves),
            Step::Complete(wolves),
            Step::TurnIn(wolves),
        ];
        let planned = |steps: &[Step]| -> Result<Plan, String> {
            let (state, reports) = simulator
                .run_from(simulator.start(), steps)
                .map_err(|(at, error)| format!("step {at}: {error}"))?;
            Ok(Plan {
                steps: steps.to_vec(),
                reports,
                state,
                stop: StopReason::TargetLevel,
                improved_by: None,
            })
        };
        // Pilfered Grain picked up with the wolves, its grain collected, never handed in.
        let mut steps = handed_in.clone();
        steps.insert(3, Step::Accept(grain));
        steps.push(Step::Complete(grain));
        let mut plan = planned(&steps)?;
        assert!(drop_unused_accepts(
            &simulator,
            &simulator.start(),
            &mut plan,
            60
        ));
        assert_eq!(plan.steps, handed_in);
        assert_eq!(plan.state, planned(&handed_in)?.state);
        // Kobold Camp's and Kobold Candles' kills, never handed in, take the route to 3:
        // without the camp's it still gets there, without both it doesn't.
        let (camp, candles) = (QuestId(90005), QuestId(90004));
        let mut steps = handed_in.clone();
        steps.extend([
            Step::Accept(camp),
            Step::Accept(candles),
            Step::Complete(camp),
            Step::Complete(candles),
        ]);
        let mut plan = planned(&steps)?;
        assert_eq!(group::lowest_level(&plan.state), 3);
        assert_eq!(group::lowest_level(&planned(&handed_in)?.state), 2);
        assert!(drop_unused_accepts(
            &simulator,
            &simulator.start(),
            &mut plan,
            3
        ));
        let mut kept = handed_in;
        kept.extend([Step::Accept(candles), Step::Complete(candles)]);
        assert_eq!(plan.steps, kept);
        assert_eq!(group::lowest_level(&plan.state), 3);
        Ok(())
    }

    #[test]
    fn a_pair_trains_at_both_trainers_right_here() {
        let data = model::fixture::thornvale();
        let world = World::new(&data);
        let simulator = Simulator::new(&world, pair(6, 6), TimeModel::default());
        let options = options();
        let mut state = simulator.start();
        // Both last trained at 4: the rank at 6 is due for each.
        for character in &mut state.members {
            character.trained_level = 4;
        }
        let mut planner = Planner {
            simulator: &simulator,
            options: &options,
            state,
            steps: Vec::new(),
            reports: Vec::new(),
            unusable: BTreeSet::new(),
            on_the_way: false,
            handing_in: false,
            stretch: (0, 0),
            on_level: None,
            dungeons: Dungeons::default(),
            working: None,
            left: BTreeMap::new(),
            last_zone: None,
            wholes: RefCell::default(),
            follow_ups: RefCell::default(),
        };
        planner.train();
        // Brother Tomas and Lyra Ashwick stand 20 yards apart at the abbey: each trains its own,
        // once.
        for trainer in [90105, 90106] {
            let step = Step::Train(model::NpcId(trainer));
            assert_eq!(
                planner.steps.iter().filter(|done| **done == step).count(),
                1,
                "{:?}",
                planner.steps
            );
        }
    }

    #[test]
    fn plans_a_mixed_pair_until_both_reach_the_target() {
        let data = model::fixture::thornvale();
        let world = World::new(&data);
        let simulator = Simulator::new(&world, pair(3, 2), TimeModel::default());
        let options = PlanOptions {
            target_level: 5,
            ..options()
        };
        let plan = plan(&simulator, simulator.start(), &options);
        assert_eq!(plan.stop, StopReason::TargetLevel);
        let levels: Vec<u8> = plan.state.members.iter().map(|c| c.level).collect();
        assert!(levels.iter().all(|level| *level >= 5), "{levels:?}");
        let (replayed, _) = simulator.run(&plan.steps).expect("plan replays");
        assert_eq!(replayed, plan.state);
        // Each class quest for its own class: the Mage's Arcane Study is the Mage's alone.
        if let Some(index) = plan
            .steps
            .iter()
            .position(|step| *step == Step::Accept(QuestId(90010)))
        {
            let took_part: Vec<bool> = plan.reports[index]
                .members
                .iter()
                .map(|member| member.took_part)
                .collect();
            assert_eq!(took_part, [false, true]);
        }
        // Both trained at their own trainer once ranks were due at 4.
        let trained: Vec<u8> = plan.state.members.iter().map(|c| c.trained_level).collect();
        assert!(trained.iter().all(|level| *level >= 4), "{trained:?}");
    }

    #[test]
    fn errands_a_teleport_reaches_come_before_the_hearth() {
        let data = model::fixture::thornvale();
        let world = World::new(&data);
        // A Warrior and a Mage at the abbey, bound there; the mage has Shipment to Highport
        // done and teleports to Highport from level 4.
        let simulator = Simulator::new(&world, pair(5, 5), TimeModel::default());
        // Worth it on its time alone: the trip into Highport's zone, counted 2 minutes more,
        // leaves the hand-in just short of the bar.
        let options = PlanOptions {
            travel_cost: TravelCost::none(),
            ..options()
        };
        let mut state = simulator.start();
        state.members[1].log.push(sim::ActiveQuest {
            id: QuestId(90014),
            progress: Vec::new(),
            accepted_at: 0.0,
            finished: false,
            found: false,
        });
        let mut planner = Planner {
            simulator: &simulator,
            options: &options,
            state,
            steps: Vec::new(),
            reports: Vec::new(),
            unusable: BTreeSet::new(),
            on_the_way: false,
            handing_in: false,
            stretch: (0, 0),
            on_level: None,
            dungeons: Dungeons::default(),
            working: None,
            left: BTreeMap::new(),
            last_zone: None,
            wholes: RefCell::default(),
            follow_ups: RefCell::default(),
        };
        // While a dungeon block is on, nothing but its quests: no errand (the mage off to
        // Orgrimmar for Meal Appeal in the middle of Blackfathom Deeps now).
        planner.dungeons.focus = Some(Focus {
            quests: BTreeSet::from([QuestId(90030)]),
            for_the_run: BTreeSet::new(),
        });
        planner.detour_before_hearth();
        assert!(planner.steps.is_empty(), "{:?}", planner.steps);
        planner.dungeons.focus = None;
        // Nor when the warrior has it to hand in too: it would need a trip of its own later.
        let mut shared = planner.state.clone();
        let quest = shared.members[1].log[0].clone();
        shared.members[0].log.push(quest);
        let both = Planner {
            simulator: &simulator,
            options: &options,
            state: shared,
            steps: Vec::new(),
            reports: Vec::new(),
            unusable: BTreeSet::new(),
            on_the_way: false,
            handing_in: false,
            stretch: (0, 0),
            on_level: None,
            dungeons: Dungeons::default(),
            working: None,
            left: BTreeMap::new(),
            last_zone: None,
            wholes: RefCell::default(),
            follow_ups: RefCell::default(),
        };
        assert_eq!(both.pending_detour(), None);
        planner.detour_before_hearth();
        assert_eq!(
            planner.steps,
            [Step::Alone(1, Box::new(Step::TurnIn(QuestId(90014))))],
            "handed in by teleport, the warrior waiting"
        );
        assert_eq!(planner.state.away.map(|away| away.member), Some(1));
        assert!(planner.state.members[1].completed.contains(&QuestId(90014)));
        // Then everyone hearths home together.
        assert!(planner.apply(Step::Hearth));
        assert_eq!(planner.state.away, None);
        // Nothing there for a warrior alone.
        let alone = Simulator::new(&world, at_level(5), TimeModel::default());
        let mut warrior = Planner {
            simulator: &alone,
            state: alone.start(),
            ..planner
        };
        warrior.steps.clear();
        warrior.detour_before_hearth();
        assert!(warrior.steps.is_empty());
    }

    #[test]
    fn an_errand_alone_where_the_group_goes_next_is_done_together() -> TestResult {
        let data = model::fixture::thornvale();
        let world = World::new(&data);
        // A Warrior and a Mage at the abbey; the mage hands in Shipment to Highport by
        // teleport and comes back, then both go to Highport to set their hearthstones there.
        let simulator = Simulator::new(&world, pair(5, 5), TimeModel::default());
        let mut start = simulator.start();
        start.members[1].log.push(sim::ActiveQuest {
            id: QuestId(90014),
            progress: Vec::new(),
            accepted_at: 0.0,
            finished: false,
            found: false,
        });
        let abbey = start.position;
        let alone = vec![
            Step::Alone(1, Box::new(Step::TurnIn(QuestId(90014)))),
            Step::Alone(1, Box::new(Step::GoTo(abbey))),
            Step::SetHearth(NpcId(90112)),
        ];
        let (state, reports) = simulator
            .run_from(start.clone(), &alone)
            .map_err(|(index, error)| format!("step {index}: {error}"))?;
        let mut plan = Plan {
            steps: alone,
            reports,
            state,
            stop: StopReason::TargetLevel,
            improved_by: None,
        };
        let before = plan.state.time;
        assert!(fold_errands_alone(&simulator, &start, &mut plan, 5));
        // Handed in when everyone is there, with no trip back and forth.
        assert_eq!(
            plan.steps,
            [Step::TurnIn(QuestId(90014)), Step::SetHearth(NpcId(90112))]
        );
        assert!(plan.state.time < before, "{} {before}", plan.state.time);
        assert!(plan.state.members[1].completed.contains(&QuestId(90014)));
        // Where the group goes on nearby, the errand stays alone.
        let (state, reports) = simulator
            .run_from(
                start.clone(),
                &[
                    Step::Alone(1, Box::new(Step::TurnIn(QuestId(90014)))),
                    Step::Alone(1, Box::new(Step::GoTo(abbey))),
                ],
            )
            .map_err(|(index, error)| format!("step {index}: {error}"))?;
        let mut stays = Plan {
            steps: reports.iter().map(|report| report.step.clone()).collect(),
            reports,
            state,
            stop: StopReason::TargetLevel,
            improved_by: None,
        };
        assert!(!fold_errands_alone(&simulator, &start, &mut stays, 5));
        Ok(())
    }

    #[test]
    fn a_far_errand_of_ones_own_is_done_alone_by_teleport() {
        let data = model::fixture::thornvale();
        let world = World::new(&data);
        // A Warrior and a Mage at the abbey; only the mage has Shipment to Highport to hand in,
        // far east, and it teleports to Highport from level 4.
        let simulator = Simulator::new(&world, pair(5, 5), TimeModel::default());
        let options = options();
        let mut state = simulator.start();
        state.members[1].log.push(sim::ActiveQuest {
            id: QuestId(90014),
            progress: Vec::new(),
            accepted_at: 0.0,
            finished: false,
            found: false,
        });
        let abbey = state.position;
        let mut planner = Planner {
            simulator: &simulator,
            options: &options,
            state: state.clone(),
            steps: Vec::new(),
            reports: Vec::new(),
            unusable: BTreeSet::new(),
            on_the_way: false,
            handing_in: false,
            stretch: (0, 0),
            on_level: None,
            dungeons: Dungeons::default(),
            working: None,
            left: BTreeMap::new(),
            last_zone: None,
            wholes: RefCell::default(),
            follow_ups: RefCell::default(),
        };
        assert!(planner.apply(Step::TurnIn(QuestId(90014))));
        // The mage teleports there and comes back by its own way while the warrior waits,
        // rather than everyone flying there and back.
        assert_eq!(
            planner.steps.first(),
            Some(&Step::Alone(1, Box::new(Step::TurnIn(QuestId(90014))))),
            "{:?}",
            planner.steps
        );
        assert_eq!(
            planner.steps.last(),
            Some(&Step::Alone(1, Box::new(Step::GoTo(abbey)))),
            "{:?}",
            planner.steps
        );
        assert!(
            planner.reports[0]
                .rides
                .iter()
                .any(|ride| matches!(ride, sim::Ride::Teleport { .. })),
            "{:?}",
            planner.reports[0].rides
        );
        assert!(planner.reports.last().is_some_and(|report| report.rejoined));
        assert_eq!(planner.state.away, None);
        assert_eq!(planner.state.position, abbey);
        assert!(planner.state.members[1].completed.contains(&QuestId(90014)));
        let (replayed, _) = simulator
            .run_from(state.clone(), &planner.steps)
            .expect("replays");
        assert_eq!(replayed, planner.state);
        let alone = planner.state.time;
        let (together, _) = simulator
            .run_from(state, &[Step::TurnIn(QuestId(90014)), Step::GoTo(abbey)])
            .expect("together");
        assert!(alone + 60.0 < together.time, "{alone} {}", together.time);
        // Alone, the mage just hands it in, by its teleport.
        let mage = Simulator::new(&world, settings(Class::Mage), TimeModel::default());
        let mut state = mage.start();
        state.members[0].level = 5;
        state.members[0].log.push(sim::ActiveQuest {
            id: QuestId(90014),
            progress: Vec::new(),
            accepted_at: 0.0,
            finished: false,
            found: false,
        });
        let mut solo = Planner {
            simulator: &mage,
            state,
            ..planner
        };
        solo.steps.clear();
        assert!(solo.apply(Step::TurnIn(QuestId(90014))));
        assert_eq!(solo.steps.last(), Some(&Step::TurnIn(QuestId(90014))));
        assert!(
            !solo
                .steps
                .iter()
                .any(|step| matches!(step, Step::Alone(..))),
            "{:?}",
            solo.steps
        );
    }

    #[test]
    fn the_target_reached_alone_keeps_the_way_back() -> TestResult {
        let data = model::fixture::thornvale();
        let world = World::new(&data);
        // The warrior is 6; the mage's Shipment to Highport, handed in alone by teleport,
        // brings it to 6 too: the target, reached far from where the warrior waits.
        let simulator = Simulator::new(&world, pair(6, 5), TimeModel::default());
        let mut state = simulator.start();
        state.members[1].xp = sim::xp::to_next_level(5).ok_or("no level 6")? - 1;
        state.members[1].log.push(sim::ActiveQuest {
            id: QuestId(90014),
            progress: Vec::new(),
            accepted_at: 0.0,
            finished: false,
            found: false,
        });
        let abbey = state.position;
        let mut steps = vec![
            Step::Alone(1, Box::new(Step::TurnIn(QuestId(90014)))),
            Step::Alone(1, Box::new(Step::GoTo(abbey))),
            Step::GoTo(Position::new(MapId(0), 300.0, 300.0)),
        ];
        let before = improve::states_before(&simulator, &state, &steps);
        assert_eq!(before.len(), 4, "every step runs");
        assert_eq!(group::lowest_level(&before[1]), 6);
        assert!(before[1].away.is_some());
        assert!(improve::cut_after_target(&mut steps, &before, 6));
        // Cut after the mage is back, not where it reached the target.
        assert_eq!(steps.len(), 2, "{steps:?}");
        let (after, _) = simulator
            .run_from(state, &steps)
            .map_err(|e| format!("{e:?}"))?;
        assert_eq!(after.away, None);
        Ok(())
    }

    #[test]
    fn a_group_can_start_where_each_ones_own_plan_ends() -> TestResult {
        let data = model::fixture::thornvale();
        let world = World::new(&data);
        let model = TimeModel::default();
        let alone = |class: Class| PlanFile {
            name: format!("{class:?} 1-3"),
            after: Vec::new(),
            split: None,
            settings: settings(class),
            options: PlanOptions {
                target_level: 3,
                class_quests: false,
                ..options()
            },
        };
        let brookmere = Position::new(MapId(0), 1405.0, 310.0);
        let together = PlanFile {
            name: "Warrior and Mage 3-5".to_owned(),
            after: vec!["warrior".to_owned(), "mage".to_owned()],
            split: None,
            settings: Settings {
                start: brookmere,
                ..pair(1, 1)
            },
            options: PlanOptions {
                target_level: 5,
                class_quests: false,
                ..options()
            },
        };
        let mut load = |file: &str| match file {
            "warrior" => Ok(alone(Class::Warrior)),
            "mage" => Ok(alone(Class::Mage)),
            _ => Err(format!("no {file}")),
        };
        let start = start_state(&world, &model, &together, &mut load)?;
        // Each as its own plan left it, at the meeting place, the clock at 0.
        assert_eq!(start.time, 0.0);
        assert_eq!(start.position, brookmere);
        for character in &start.members {
            assert!(character.level >= 3, "level {}", character.level);
            assert!(!character.completed.is_empty());
        }
        let simulator = Simulator::new(&world, together.settings.clone(), model.clone());
        let plan = plan(&simulator, start, &together.options);
        assert!(plan.state.members.iter().all(|c| c.level >= 5));

        // The plans named must be of the same characters, one each.
        let swapped = PlanFile {
            after: vec!["mage".to_owned(), "warrior".to_owned()],
            ..together.clone()
        };
        assert!(matches!(
            start_state(&world, &model, &swapped, &mut load),
            Err(StartError::Mismatch { number: 1, .. })
        ));
        let short = PlanFile {
            after: vec!["warrior".to_owned()],
            ..together
        };
        assert!(matches!(
            start_state(&world, &model, &short, &mut load),
            Err(StartError::Count {
                named: 1,
                characters: 2
            })
        ));
        Ok(())
    }

    #[test]
    fn plans_a_valid_route() {
        let data = model::fixture::thornvale();
        let world = World::new(&data);
        let simulator = Simulator::new(&world, settings(Class::Warrior), TimeModel::default());
        let plan = plan(&simulator, simulator.start(), &options());

        assert!(!plan.steps.is_empty());
        assert!(
            plan.state.main().level >= 4,
            "level {}",
            plan.state.main().level
        );
        assert!(
            plan.state.main().completed.len() >= 8,
            "{:?}",
            plan.state.main().completed
        );
        // The route replays exactly in the simulator.
        let (replayed, _) = simulator.run(&plan.steps).expect("plan replays");
        assert_eq!(replayed, plan.state);
        // Mage-only quest never planned for a Warrior.
        assert!(!plan.steps.contains(&Step::Accept(QuestId(90010))));
        // Elite quest not planned solo.
        assert!(!plan.steps.contains(&Step::Accept(QuestId(90012))));
    }

    #[test]
    fn a_starter_looted_on_the_way_is_used_then() {
        // A pair at Brookmere for The Old Mine: Gruk's kill leaves the Bloodied Orders, so
        // Gruk's Orders is taken from the bags, not with a second kill later (the player: "I
        // got this when killing the mob for "The Broodmother", the guide doesn't care about
        // it"). Using them costs the same anywhere, so it may come a little later; or, polished,
        // Gruk is killed for the orders and that kill does The Old Mine's.
        let data = model::fixture::thornvale();
        let world = World::new(&data);
        let simulator = Simulator::new(
            &world,
            Settings {
                start: Position::new(MapId(0), 1400.0, 300.0),
                ..pair(7, 7)
            },
            TimeModel::default(),
        );
        let options = PlanOptions {
            target_level: 9,
            ..PlanOptions::default()
        };
        let plan = plan(&simulator, simulator.start(), &options);
        let (mine, orders) = (QuestId(90012), QuestId(90040));
        let killed = index_of(&plan.steps, &Step::Complete(mine));
        let taken = index_of(&plan.steps, &Step::Accept(orders));
        if taken > killed {
            let report = &plan.reports[taken];
            assert_eq!(report.kills, 0, "{report:?}");
            assert_eq!(report.from_bags, vec![model::ItemId(90321)]);
        } else {
            let report = &plan.reports[killed];
            assert_eq!(report.kills, 0, "Gruk killed twice: {report:?}");
        }
    }

    /// Where each of these steps is in `steps`.
    fn index_of(steps: &[Step], step: &Step) -> usize {
        steps
            .iter()
            .position(|found| found == step)
            .unwrap_or_else(|| panic!("{step:?} missing from {steps:#?}"))
    }

    #[test]
    fn a_dungeon_now_does_its_chain_then_the_run_then_every_hand_in() {
        let data = model::fixture::thornvale();
        let world = World::new(&data);
        let simulator = Simulator::new(&world, at_level(5), TimeModel::default());
        let barrow = DungeonId(9101);
        // Level 6 comes during the hand-ins: the block still finishes them.
        for (target_level, improve_passes) in [(7, 0), (7, 3), (6, 3)] {
            let options = PlanOptions {
                target_level,
                improve_passes,
                // Right away, at the dungeon's lowest.
                dungeons: vec![DungeonPlan {
                    dungeon: barrow,
                    level: Some(5),
                    alone: false,
                }],
                ..PlanOptions::default()
            };
            let plan = plan(&simulator, simulator.start(), &options);
            let steps = &plan.steps;
            let run = index_of(steps, &Step::Dungeon(barrow));
            assert_eq!(
                steps
                    .iter()
                    .filter(|step| **step == Step::Dungeon(barrow))
                    .count(),
                1
            );
            // The pre-quest and the quests for the run first...
            for before in [
                Step::Accept(QuestId(90029)),
                Step::TurnIn(QuestId(90029)),
                Step::Accept(QuestId(90030)),
                Step::Accept(QuestId(90031)),
            ] {
                assert!(index_of(steps, &before) < run, "{before:?} after the run");
            }
            // ...nothing done outside that the run does...
            assert!(!steps.contains(&Step::Complete(QuestId(90030))));
            assert!(!steps.contains(&Step::Complete(QuestId(90031))));
            // ...then every hand-in, the locket's quest from the boss and what follows it, and
            // the captive's, given and done inside (never taken before the run).
            assert!(!steps.contains(&Step::Accept(QuestId(90047))));
            for after in [
                Step::TurnIn(QuestId(90030)),
                Step::TurnIn(QuestId(90031)),
                Step::TurnIn(QuestId(90047)),
                Step::TurnIn(QuestId(90032)),
                Step::Accept(QuestId(90033)),
                Step::TurnIn(QuestId(90033)),
            ] {
                assert!(index_of(steps, &after) > run, "{after:?} before the run");
            }
            if improve_passes == 0 {
                // Nothing else in between, the first quests of the valley neither.
                let first = index_of(steps, &Step::Accept(QuestId(90029)));
                let last = index_of(steps, &Step::TurnIn(QuestId(90033)));
                let others: Vec<&Step> = steps[first..=last]
                    .iter()
                    .filter(|step| quest_of(step).is_some_and(|id| !barrow_quest(id)))
                    .collect();
                assert!(others.is_empty(), "{others:?}");
            }
            let (replayed, _) = simulator.run(steps).expect("plan replays");
            assert_eq!(replayed, plan.state);
        }
    }

    #[test]
    fn along_the_way_a_dungeon_is_run_at_its_quests_level() {
        let data = model::fixture::thornvale();
        let world = World::new(&data);
        let simulator = Simulator::new(&world, at_level(6), TimeModel::default());
        // At 6, the starting area's quests (levels 1 to 3) done: left, they would come first,
        // 2 or more below counting for a little more, and the route pass the Hollow Barrow's
        // givers only at 8.
        let mut start = simulator.start();
        start.main_mut().completed.extend(
            [
                90001, 90002, 90003, 90004, 90005, 90006, 90011, 90013, 90020,
            ]
            .map(QuestId),
        );
        let barrow = DungeonId(9101);
        let options = PlanOptions {
            target_level: 9,
            improve_passes: 0,
            dungeons: vec![DungeonPlan {
                dungeon: barrow,
                level: Some(8),
                alone: false,
            }],
            // Moving on by single steps, which pass the Hollow Barrow's givers before level 8:
            // by zones, the valley is one zone, done in another order. Single steps are the
            // greedy planner's.
            batch_zones: false,
            strategy: Strategy::Greedy,
            ..PlanOptions::default()
        };
        let plan = plan(&simulator, start.clone(), &options);
        let steps = &plan.steps;
        let level_at = |index: usize| plan.reports[index].level;
        let run = index_of(steps, &Step::Dungeon(barrow));
        // The run once the group is at its level...
        assert!(level_at(run - 1) >= 8, "run at level {}", level_at(run - 1));
        // ...its quests and the pre-quest taken before, along the way: the Warden's Word at the
        // abbey with the first quests there, the others when near, with other quests between.
        for quest in [90029, 90030, 90031] {
            let accepted = index_of(steps, &Step::Accept(QuestId(quest)));
            assert!(
                accepted < run && level_at(accepted) < 8,
                "{quest} at {accepted}"
            );
        }
        let first = index_of(steps, &Step::Accept(QuestId(90029)));
        assert!(
            steps[first..run]
                .iter()
                .filter_map(quest_of)
                .any(|id| !(90029..=90033).contains(&id.0)),
            "a block, not along the way"
        );
        // Carried to the run, not worked outside; handed in after it.
        assert!(!steps.contains(&Step::Complete(QuestId(90030))));
        assert!(!steps.contains(&Step::Complete(QuestId(90031))));
        for after in [90030, 90031, 90032, 90033] {
            assert!(index_of(steps, &Step::TurnIn(QuestId(after))) > run);
        }
        let (replayed, _) = simulator.run_from(start, steps).expect("plan replays");
        assert_eq!(replayed, plan.state);
    }

    /// A tester's group (2026-12-07): "One has The Stone Circle and the other is not told to do
    /// the chain". Into the Barrow takes either side's Warden's Word, the Horde's listed first:
    /// the warrior has done the Alliance's, the mage must too before the run.
    #[test]
    fn a_dungeon_chain_one_has_done_is_planned_for_the_other() {
        let data = model::fixture::thornvale();
        let world = World::new(&data);
        let simulator = Simulator::new(&world, pair(5, 5), TimeModel::default());
        let (barrow, word, into) = (DungeonId(9101), QuestId(90029), QuestId(90030));
        let mut start = simulator.start();
        start.members[0].completed.insert(word);
        let options = PlanOptions {
            target_level: 7,
            improve_passes: 0,
            dungeons: vec![DungeonPlan {
                dungeon: barrow,
                level: Some(5),
                alone: true,
            }],
            ..PlanOptions::default()
        };
        let plan = plan(&simulator, start.clone(), &options);
        let steps = &plan.steps;
        let run = index_of(steps, &Step::Dungeon(barrow));
        assert!(index_of(steps, &Step::TurnIn(word)) < run, "{steps:?}");
        assert!(index_of(steps, &Step::Accept(into)) < run, "{steps:?}");
        for character in &plan.state.members {
            assert!(character.completed.contains(&into), "{steps:?}");
        }
        let (replayed, _) = simulator.run_from(start, steps).expect("plan replays");
        assert_eq!(replayed, plan.state);
    }

    #[test]
    fn a_dungeons_quests_come_with_their_chains_xp_and_time() {
        let data = model::fixture::thornvale();
        let world = World::new(&data);
        let simulator = Simulator::new(&world, at_level(5), TimeModel::default());
        let barrow = DungeonId(9101);
        let plans = [DungeonPlan {
            dungeon: barrow,
            level: None,
            alone: true,
        }];
        let start = simulator.start();
        let [choices] = dungeon::choices(&simulator, &start, &plans, &BTreeSet::new())
            .try_into()
            .expect("one dungeon");
        assert_eq!(choices.level, 0, "now");
        assert_eq!(choices.xp_level, 5);
        let ids: Vec<u32> = choices.quests.iter().map(|choice| choice.quest.0).collect();
        assert_eq!(ids, [90030, 90031, 90032, 90047]);
        let [into, dust, locket, pell] = &choices.quests[..] else {
            panic!("{choices:?}");
        };
        // Into the Barrow after the Warden's Word; the locket's quest started on the run, with
        // its follow-up; the captive's escort out given and done on it.
        assert_eq!(into.chain, [QuestId(90029)]);
        assert!(into.inside && !into.started_inside);
        assert!(dust.chain.is_empty() && dust.inside);
        assert!(locket.started_inside);
        assert_eq!(locket.follow_ups, [QuestId(90033)]);
        assert!(pell.started_inside && pell.inside && pell.chain.is_empty());
        let xp = |id| sim::xp::quest_xp(world.quest_xp(QuestId(id)).0, 5, 7);
        assert_eq!(
            into.xp,
            sim::xp::quest_xp(world.quest_xp(QuestId(90029)).0, 5, 6) + xp(90030)
        );
        assert_eq!(locket.xp, xp(90032) + xp(90033));

        // Skipped: still listed, and not planned.
        let skip = BTreeSet::from([QuestId(90031)]);
        let listed = dungeon::choices(&simulator, &start, &plans, &skip);
        assert_eq!(listed[0].quests.len(), 4);
        let options = PlanOptions {
            skip: skip.clone(),
            dungeons: plans.to_vec(),
            ..PlanOptions::default()
        };
        let plan = plan(&simulator, start.clone(), &options);
        assert!(!plan.steps.contains(&Step::Accept(QuestId(90031))));
        // The captive is met inside: not taken before the run (the player, of Willix the
        // Importer: "It is from inside the dungeon after the last boss"), handed in after it.
        let at = |step: &Step| plan.steps.iter().position(|planned| planned == step);
        assert_eq!(at(&Step::Accept(QuestId(90047))), None, "{:#?}", plan.steps);
        assert!(
            at(&Step::Dungeon(barrow)) < at(&Step::TurnIn(QuestId(90047))),
            "{:#?}",
            plan.steps
        );

        // What each chain took in the plan, and the run.
        let times = dungeon::times(&data, &plan.reports, &choices);
        let run = times.run.expect("a run");
        assert!(run.seconds >= 3600.0, "{run:?}");
        let quests: Vec<u32> = times.quests.iter().map(|(id, _)| id.0).collect();
        assert_eq!(quests, [90030, 90032, 90047], "Ghoul Dust skipped");
        for (id, spent) in &times.quests {
            assert!(spent.seconds > 0.0 && spent.xp > 0, "{id}: {spent:?}");
        }
        assert!(times.total.seconds >= run.seconds + times.quests[0].1.seconds);
        assert!(times.total.xp_per_hour().is_some());
    }

    #[test]
    fn a_quest_on_two_dungeons_is_carried_from_one_run_to_the_next() {
        let data = model::fixture::thornvale();
        let world = World::new(&data);
        let simulator = Simulator::new(&world, at_level(6), TimeModel::default());
        let (barrow, crypt) = (DungeonId(9101), DungeonId(9102));
        let plan_of = |dungeon, level| DungeonPlan {
            dungeon,
            level: Some(level),
            alone: false,
        };
        let lords = QuestId(90034);
        let options = PlanOptions {
            target_level: 9,
            improve_passes: 0,
            dungeons: vec![plan_of(barrow, 7), plan_of(crypt, 8)],
            ..PlanOptions::default()
        };
        let plan = plan(&simulator, simulator.start(), &options);
        let steps = &plan.steps;
        let first = index_of(steps, &Step::Dungeon(barrow));
        let second = index_of(steps, &Step::Dungeon(crypt));
        assert!(index_of(steps, &Step::Accept(lords)) < first);
        assert!(first < second);
        // Old Grimtusk on the first, Vexx on the second: handed in after both, not given up.
        assert!(index_of(steps, &Step::TurnIn(lords)) > second);
        assert!(!steps.contains(&Step::Complete(lords)));
        let (replayed, _) = simulator.run(steps).expect("plan replays");
        assert_eq!(replayed, plan.state);

        // The barrow alone: the quest needs the crypt too, so it is left out.
        let alone = PlanOptions {
            dungeons: vec![DungeonPlan {
                alone: true,
                ..plan_of(barrow, 7)
            }],
            ..options.clone()
        };
        let only = super::plan(&simulator, simulator.start(), &alone);
        assert!(!only.steps.contains(&Step::Accept(lords)));
        let listed = dungeon::choices(
            &simulator,
            &simulator.start(),
            &alone.dungeons,
            &BTreeSet::new(),
        );
        assert!(listed[0].quests.iter().all(|choice| choice.quest != lords));
    }

    /// Several dungeons now (the player chose "Gather all, run back to back"): every quest and
    /// chain first, the runs one after another, the hand-ins after. The crypt's Down to the
    /// Crypt follows the barrow's Into the Barrow, so that one is handed in between the runs.
    fn together(first: DungeonId, second: DungeonId) -> (Plan, Settings) {
        let data = model::fixture::thornvale();
        let world = World::new(&data);
        let settings = at_level(7);
        let simulator = Simulator::new(&world, settings.clone(), TimeModel::default());
        let now = |dungeon| DungeonPlan {
            dungeon,
            level: None,
            alone: true,
        };
        let options = PlanOptions {
            improve_passes: 0,
            dungeons: vec![now(first), now(second)],
            ..PlanOptions::default()
        };
        let plan = plan(&simulator, simulator.start(), &options);
        let (replayed, _) = simulator.run(&plan.steps).expect("plan replays");
        assert_eq!(replayed, plan.state);
        (plan, settings)
    }

    #[test]
    fn several_dungeons_now_gather_everything_then_run_back_to_back() {
        let (barrow, crypt) = (DungeonId(9101), DungeonId(9102));
        let (plan, _) = together(barrow, crypt);
        let steps = &plan.steps;
        assert_eq!(plan.stop, StopReason::DungeonsDone);
        let runs = |dungeon| {
            steps
                .iter()
                .filter(|step| **step == Step::Dungeon(dungeon))
                .count()
        };
        assert_eq!((runs(barrow), runs(crypt)), (1, 1), "{steps:#?}");
        let (first, second) = (
            index_of(steps, &Step::Dungeon(barrow)),
            index_of(steps, &Step::Dungeon(crypt)),
        );
        assert!(first < second);
        // Everything for both before the first run: Into the Barrow's chain, Ghoul Dust, the
        // lords on both.
        for quest in [90029, 90030, 90031, 90034] {
            assert!(
                index_of(steps, &Step::Accept(QuestId(quest))) < first,
                "{quest}: {steps:#?}"
            );
        }
        // Between the runs only what the crypt's chain needs.
        let into = index_of(steps, &Step::TurnIn(QuestId(90030)));
        let down = index_of(steps, &Step::Accept(QuestId(90045)));
        assert!(first < into && into < down && down < second, "{steps:#?}");
        // The rest handed in after both.
        for quest in [90031, 90034, 90045] {
            assert!(
                index_of(steps, &Step::TurnIn(QuestId(quest))) > second,
                "{quest}: {steps:#?}"
            );
        }
    }

    /// A rare drop a quest asks for is bought at the Auction House, in a visit on the way
    /// where the route passes one, and the quest left out where nothing is bought there (the
    /// player, of Items of Power's Jade: "Jade is not something you can count on to drop").
    #[test]
    fn a_rare_drop_is_bought_at_the_auction_house_or_its_quest_left_out() {
        let data = model::fixture::thornvale();
        let world = World::new(&data);
        let stones = QuestId(90050);
        let settings = |auction_house| Settings {
            auction_house,
            ..Settings::solo(
                Member {
                    start_level: 22,
                    ..member(Class::Mage)
                },
                Position::new(MapId(0), 400.0, 400.0),
            )
        };
        let options = PlanOptions {
            target_level: 23,
            ..PlanOptions::default()
        };
        let planned = |auction_house| {
            let simulator = Simulator::new(&world, settings(auction_house), TimeModel::default());
            let plan = plan(&simulator, simulator.start(), &options);
            let bought: u32 = plan
                .reports
                .iter()
                .flat_map(|report| &report.bought)
                .map(|(_, count)| u32::from(*count))
                .sum();
            (plan.steps.contains(&Step::TurnIn(stones)), bought)
        };
        assert_eq!(planned(sim::AuctionHouse::Rare), (true, 1));
        assert_eq!(planned(sim::AuctionHouse::Never), (false, 0));

        // Passing the auctioneer with the quest in the log: bought on the way, once.
        let simulator = Simulator::new(
            &world,
            settings(sim::AuctionHouse::Rare),
            TimeModel::default(),
        );
        let accepted = simulator
            .run(&[Step::Accept(stones)])
            .expect("accepted in Highport")
            .0;
        let visit = Step::Auction(NpcId(90137));
        let mut passing = accepted.clone();
        passing.position = Position::new(MapId(0), 6000.0, 1800.0);
        let mut planner = planner_at(&simulator, &options, passing);
        let past = Step::GoTo(Position::new(MapId(0), 6080.0, 2300.0));
        assert!(planner.apply(past.clone()));
        assert_eq!(planner.steps, [visit.clone(), past.clone()]);
        // At the abbey there's no auctioneer to go to for it.
        let mut away = accepted.clone();
        away.position = Position::new(MapId(0), 400.0, 400.0);
        let mut planner = planner_at(&simulator, &options, away);
        assert!(!planner.buy_at_auction(options.auction_detour_seconds));

        // A visit for a quest never handed in, and one with nothing left to buy, are dropped.
        let mut steps = vec![past, visit.clone()];
        assert!(drop_unused_purchases(&simulator, &accepted, &mut steps));
        assert_eq!(steps.len(), 1);
        let mut steps = vec![
            visit.clone(),
            visit.clone(),
            Step::Complete(stones),
            Step::TurnIn(stones),
        ];
        assert!(drop_unused_purchases(&simulator, &accepted, &mut steps));
        assert_eq!(steps, [visit, Step::Complete(stones), Step::TurnIn(stones)]);
    }

    /// A quest started by a world drop (any mob, a very low chance) isn't planned: the drop
    /// can't be farmed (the player, of the Pendant of Myzrael: "It should not be used in any
    /// guide since there it can't be grinded"). With one in the bags it is.
    #[test]
    fn a_world_drops_quest_is_planned_only_with_it_in_the_bags() {
        let data = model::fixture::thornvale();
        let world = World::new(&data);
        let simulator = Simulator::new(&world, at_level(4), TimeModel::default());
        let options = PlanOptions {
            target_level: 7,
            improve_passes: 0,
            ..PlanOptions::default()
        };
        let locket = QuestId(90046);
        let without = plan(&simulator, simulator.start(), &options);
        assert!(
            !without.steps.contains(&Step::Accept(locket)),
            "{:#?}",
            without.steps
        );
        let mut start = simulator.start();
        start.members[0].held.insert(ItemId(90326));
        let with = plan(&simulator, start, &options);
        assert!(
            index_of(&with.steps, &Step::Accept(locket))
                < index_of(&with.steps, &Step::TurnIn(locket))
        );
    }

    #[test]
    fn a_dungeon_whose_chain_goes_through_another_run_waits_for_it() {
        let (barrow, crypt) = (DungeonId(9101), DungeonId(9102));
        // The crypt asked for first: its Down to the Crypt needs the barrow's run.
        let (plan, _) = together(crypt, barrow);
        let steps = &plan.steps;
        let first = index_of(steps, &Step::Dungeon(barrow));
        let second = index_of(steps, &Step::Dungeon(crypt));
        assert!(first < second, "{steps:#?}");
        assert!(index_of(steps, &Step::Accept(QuestId(90045))) < second);
        assert_eq!(
            steps
                .iter()
                .filter(|step| matches!(step, Step::Dungeon(_)))
                .count(),
            2,
            "one run each: {steps:#?}"
        );
        assert!(index_of(steps, &Step::TurnIn(QuestId(90045))) > second);
    }

    #[test]
    fn a_boss_summoned_with_an_item_has_it_got_first_once() {
        let data = model::fixture::thornvale();
        let world = World::new(&data);
        let simulator = Simulator::new(&world, at_level(6), TimeModel::default());
        let (barrow, crypt) = (DungeonId(9101), DungeonId(9102));
        let plan_of = |dungeon, level| DungeonPlan {
            dungeon,
            level: Some(level),
            alone: false,
        };
        let (lords, horn) = (QuestId(90034), ItemId(90324));
        let options = PlanOptions {
            target_level: 9,
            improve_passes: 0,
            dungeons: vec![plan_of(barrow, 7), plan_of(crypt, 8)],
            ..PlanOptions::default()
        };
        // The Barrow Lords needs Crypt Lord Vexx, summoned with the Barrow Horn: listed with it.
        let listed = dungeon::choices(
            &simulator,
            &simulator.start(),
            &options.dungeons,
            &BTreeSet::new(),
        );
        let choice = |dungeon: DungeonId| {
            listed
                .iter()
                .find(|choices| choices.dungeon == dungeon)
                .and_then(|choices| choices.quests.iter().find(|choice| choice.quest == lords))
                .cloned()
        };
        assert_eq!(choice(crypt).map(|choice| choice.summons), Some(vec![horn]));
        // The Hollow Barrow's boss comes without.
        assert_eq!(
            choice(barrow).map(|choice| choice.summons),
            Some(Vec::new())
        );
        // Got once, after the barrow's run and before the crypt's, in two steps: the Cracked
        // Horn from Gruk, and the horn made of it.
        let cracked = ItemId(90325);
        let plan = plan(&simulator, simulator.start(), &options);
        let steps = &plan.steps;
        for item in [cracked, horn] {
            let fetches = steps.iter().filter(|step| **step == Step::Fetch(item));
            assert_eq!(fetches.count(), 1, "{steps:?}");
        }
        let looted = index_of(steps, &Step::Fetch(cracked));
        let fetch = index_of(steps, &Step::Fetch(horn));
        assert!(index_of(steps, &Step::Dungeon(barrow)) < looted);
        assert!(looted < fetch);
        assert!(fetch < index_of(steps, &Step::Dungeon(crypt)));
        assert!(steps.contains(&Step::TurnIn(lords)), "{steps:?}");
        // Both steps' time is the quest's on the page.
        let (_, reports) = simulator.run(steps).expect("plan replays");
        let crypt_choices = listed
            .iter()
            .find(|choices| choices.dungeon == crypt)
            .expect("the crypt's quests");
        let times = dungeon::times(&data, &reports, crypt_choices);
        let fetched = reports[looted].seconds + reports[fetch].seconds;
        let spent = times
            .quests
            .iter()
            .find(|(quest, _)| *quest == lords)
            .map(|(_, spent)| spent.seconds)
            .unwrap_or_default();
        assert!(fetched > 0.0 && spent >= fetched, "{spent} for {fetched}");

        // Had already: none got.
        let mut held = simulator.start();
        held.members[0].held.insert(horn);
        let again = super::plan(&simulator, held, &options);
        assert!(
            !again
                .steps
                .iter()
                .any(|step| matches!(step, Step::Fetch(_))),
            "{:?}",
            again.steps
        );
        assert!(again.steps.contains(&Step::TurnIn(lords)));
        // What it is made from had: only made.
        let mut part = simulator.start();
        part.members[0].held.insert(cracked);
        let made = super::plan(&simulator, part, &options);
        assert!(!made.steps.contains(&Step::Fetch(cracked)));
        assert!(made.steps.contains(&Step::Fetch(horn)));
    }

    /// The player, sent to the Hinterlands for a quest and again for Gahz'rilla's mallet: "Why
    /// didn't we do the mallet when we were already in hinterlands?"
    #[test]
    fn a_summoning_item_is_got_where_it_is_near_before_the_quests_further_off() {
        let data = model::fixture::thornvale();
        let world = World::new(&data);
        let (cracked, horn) = (ItemId(90325), ItemId(90324));
        // Out past the Old Cairn: the horn is nearer than the abbey, where the run's quests are
        // still to take.
        let settings = Settings {
            start: Position::new(MapId(0), -500.0, -300.0),
            ..at_level(8)
        };
        let simulator = Simulator::new(&world, settings, TimeModel::default());
        for alone in [true, false] {
            // Its quest wants a boss of each.
            let plan_of = |dungeon| DungeonPlan {
                dungeon: DungeonId(dungeon),
                level: Some(8),
                alone,
            };
            let options = PlanOptions {
                target_level: 9,
                improve_passes: 0,
                dungeons: vec![plan_of(9102), plan_of(9101)],
                ..PlanOptions::default()
            };
            let plan = plan(&simulator, simulator.start(), &options);
            let steps = &plan.steps;
            let fetch = index_of(steps, &Step::Fetch(horn));
            assert!(
                fetch < index_of(steps, &Step::Accept(QuestId(90034))),
                "before its quest: {steps:?}"
            );
            assert!(fetch < index_of(steps, &Step::Dungeon(DungeonId(9102))));
            assert_eq!(index_of(steps, &Step::Fetch(cracked)) + 1, fetch);
            let fetches = steps.iter().filter(|step| matches!(step, Step::Fetch(_)));
            assert_eq!(fetches.count(), 2, "{steps:?}");
        }
    }

    /// Fresh from the Reef's gland spoils ten minutes after it is looted, as the Undamaged
    /// Venom Sac in thirty (the player: "Keep in mind that the venom sac is timed").
    #[test]
    fn what_spoils_is_handed_in_before_anything_that_takes_long() {
        let data = model::fixture::thornvale();
        let world = World::new(&data);
        let settings = Settings::solo(
            Member {
                start_level: 22,
                ..member(Class::Rogue)
            },
            Position::new(MapId(0), 6000.0, 2000.0),
        );
        let simulator = Simulator::new(&world, settings, TimeModel::default());
        let options = PlanOptions {
            target_level: 23,
            ..PlanOptions::default()
        };
        let fresh = QuestId(90051);
        let looted = simulator
            .run(&[Step::Accept(fresh), Step::Complete(fresh)])
            .expect("the gland is looted")
            .0;
        // A few steps away: no hurry.
        let beside = Step::GoTo(Position::new(MapId(0), 6770.0, 2870.0));
        let mut planner = planner_at(&simulator, &options, looted.clone());
        assert!(planner.apply(beside.clone()));
        assert_eq!(planner.steps, [beside]);
        // Too far to be back with half its time left: handed in first, straight there.
        let far = Step::GoTo(Position::new(MapId(0), 8300.0, 2900.0));
        let mut planner = planner_at(&simulator, &options, looted.clone());
        assert!(planner.apply(far.clone()));
        assert_eq!(planner.steps, [Step::TurnIn(fresh), far.clone()]);
        // Passed by, a detour that long is left for later.
        let mut planner = planner_at(&simulator, &options, looted.clone());
        planner.on_the_way = true;
        assert!(!planner.apply(far.clone()));
        assert!(planner.steps.is_empty());
        // With someone off on an errand alone nobody hands in: what spoils was handed in before
        // they left, and is never given up for it.
        let mut apart = looted.clone();
        apart.away = Some(sim::Away {
            member: 0,
            position: apart.position,
        });
        let planner = planner_at(&simulator, &options, apart);
        assert!(
            planner
                .spoils_during(&Step::Alone(0, Box::new(far.clone())))
                .is_empty()
        );
        // No time left to hand it in: given up, and the plan goes on.
        let mut late = looted;
        late.time += 590.0;
        let mut planner = planner_at(&simulator, &options, late);
        assert!(planner.apply(far.clone()));
        assert_eq!(planner.steps, [Step::Abandon(fresh), far]);

        // A whole plan, improved: looted and handed in well within its time.
        let plan = plan(&simulator, simulator.start(), &options);
        let steps = &plan.steps;
        let handed_in = index_of(steps, &Step::TurnIn(fresh));
        let states = (0..=handed_in)
            .map(|count| simulator.run(&steps[..count]).expect("plan replays").0)
            .collect::<Vec<State>>();
        let spoiling = states[handed_in].main().spoiling[&fresh];
        let after = simulator
            .run(&steps[..=handed_in])
            .expect("plan replays")
            .0
            .time;
        assert!(
            after <= spoiling.latest() || states[handed_in].time <= spoiling.noted,
            "{after} for {spoiling:?}: {steps:?}"
        );
    }

    #[test]
    fn a_dungeon_is_run_at_the_level_of_its_quests_unless_set() {
        let data = model::fixture::thornvale();
        let world = World::new(&data);
        let simulator = Simulator::new(&world, at_level(5), TimeModel::default());
        let plan = |level| DungeonPlan {
            dungeon: DungeonId(9101),
            level,
            alone: false,
        };
        let level = |plans: &[DungeonPlan]| {
            dungeon::blocks(&simulator, plans, &BTreeSet::new(), &simulator.start())
                .first()
                .map(|block| block.level)
        };
        // Into the Barrow and Ghoul Dust are level 7; the locket's quest, started inside, and
        // the follow-up don't count.
        assert_eq!(level(&[plan(None)]), Some(7));
        assert_eq!(level(&[plan(Some(9))]), Some(9));
        assert_eq!(
            level(&[DungeonPlan {
                alone: true,
                ..plan(Some(9))
            }]),
            Some(0),
            "now: right away"
        );
    }

    #[test]
    fn a_dungeon_now_alone_is_the_whole_guide() {
        let data = model::fixture::thornvale();
        let world = World::new(&data);
        let simulator = Simulator::new(&world, at_level(5), TimeModel::default());
        let barrow = DungeonId(9101);
        let options = PlanOptions {
            // Ignored: the guide ends with the dungeon.
            target_level: 20,
            dungeons: vec![DungeonPlan {
                dungeon: barrow,
                level: Some(30),
                alone: true,
            }],
            ..PlanOptions::default()
        };
        let plan = plan(&simulator, simulator.start(), &options);
        assert_eq!(plan.stop, StopReason::DungeonsDone);
        let steps = &plan.steps;
        let run = index_of(steps, &Step::Dungeon(barrow));
        assert!(index_of(steps, &Step::Accept(QuestId(90030))) < run);
        // No other quest, the abbey's first ones at level 5 neither, and the guide ends with
        // the locket's follow-up handed in.
        let others: Vec<&Step> = steps
            .iter()
            .filter(|step| quest_of(step).is_some_and(|id| !barrow_quest(id)))
            .collect();
        assert!(others.is_empty(), "{others:?}");
        let last = steps
            .iter()
            .rposition(|step| quest_of(step).is_some())
            .unwrap_or_default();
        assert_eq!(steps[last], Step::TurnIn(QuestId(90033)));
        // No class training either.
        assert!(!steps.iter().any(|step| matches!(step, Step::Train(_))));
        let (replayed, _) = simulator.run(steps).expect("plan replays");
        assert_eq!(replayed, plan.state);
    }

    #[test]
    fn a_dungeon_now_leaves_the_logs_other_quests_alone() -> TestResult {
        let data = model::fixture::thornvale();
        let world = World::new(&data);
        let simulator = Simulator::new(&world, at_level(5), TimeModel::default());
        // Wolves at the Fence in the log, nothing to do with the barrow.
        let (start, _) = simulator
            .run(&[
                Step::Accept(QuestId(90001)),
                Step::TurnIn(QuestId(90001)),
                Step::Accept(QuestId(90002)),
            ])
            .map_err(|(_, error)| error)?;
        let options = PlanOptions {
            dungeons: vec![DungeonPlan {
                dungeon: DungeonId(9101),
                level: None,
                alone: true,
            }],
            ..PlanOptions::default()
        };
        let prepared = plan_start(&simulator, &options, start.clone());
        assert_eq!(prepared.aside, BTreeSet::from([QuestId(90002)]));
        // Along the way, the log is worked as ever.
        let along = PlanOptions {
            dungeons: vec![DungeonPlan {
                alone: false,
                ..options.dungeons[0].clone()
            }],
            ..options.clone()
        };
        assert!(
            plan_start(&simulator, &along, start.clone())
                .aside
                .is_empty()
        );
        // The guide kills nothing on the way for it, and replays from the same start.
        let for_wolves = |reports: &[StepReport]| {
            reports
                .iter()
                .flat_map(|report| &report.en_route)
                .filter(|kills| {
                    kills
                        .objectives
                        .iter()
                        .any(|(quest, _)| *quest == QuestId(90002))
                })
                .count()
        };
        let plan = plan(&simulator, start.clone(), &options);
        assert_eq!(for_wolves(&plan.reports), 0);
        let (replayed, _) = simulator
            .run_from(prepared, &plan.steps)
            .map_err(|(_, error)| error)?;
        assert_eq!(replayed, plan.state);
        // Not set aside, the same route kills wolves for it on the way.
        let (_, reports) = simulator
            .run_from(start, &plan.steps)
            .map_err(|(_, error)| error)?;
        assert!(for_wolves(&reports) > 0);
        Ok(())
    }

    /// A guide for dungeons alone leaves a skipped quest unrelated to them in the log, and
    /// abandons a skipped quest of theirs (the player: "Should not abandon unrelated skipped
    /// quests").
    #[test]
    fn a_dungeon_guide_abandons_only_its_own_skipped_quests() -> TestResult {
        let data = model::fixture::thornvale();
        let world = World::new(&data);
        let simulator = Simulator::new(&world, at_level(5), TimeModel::default());
        // Wolves at the Fence, nothing to do with the barrow, and Ghoul Dust, one of its quests.
        let (start, _) = simulator
            .run(&[
                Step::Accept(QuestId(90001)),
                Step::TurnIn(QuestId(90001)),
                Step::Accept(QuestId(90002)),
                Step::Accept(QuestId(90031)),
            ])
            .map_err(|(_, error)| error)?;
        let options = PlanOptions {
            dungeons: vec![DungeonPlan {
                dungeon: DungeonId(9101),
                level: None,
                alone: true,
            }],
            skip: BTreeSet::from([QuestId(90002), QuestId(90031)]),
            ..PlanOptions::default()
        };
        let dungeons = plan(&simulator, start.clone(), &options);
        assert!(!dungeons.steps.contains(&Step::Abandon(QuestId(90002))));
        assert!(dungeons.state.main().active(QuestId(90002)).is_some());
        assert!(dungeons.steps.contains(&Step::Abandon(QuestId(90031))));
        let (replayed, _) = simulator
            .run_from(plan_start(&simulator, &options, start), &dungeons.steps)
            .map_err(|(_, error)| error)?;
        assert_eq!(replayed, dungeons.state);
        // In a leveling guide, both go.
        let leveling = PlanOptions {
            dungeons: Vec::new(),
            target_level: 6,
            ..options.clone()
        };
        let (start, _) = simulator
            .run(&[
                Step::Accept(QuestId(90001)),
                Step::TurnIn(QuestId(90001)),
                Step::Accept(QuestId(90002)),
                Step::Accept(QuestId(90031)),
            ])
            .map_err(|(_, error)| error)?;
        let leveled = plan(&simulator, start, &leveling);
        assert!(leveled.steps.contains(&Step::Abandon(QuestId(90002))));
        assert!(leveled.steps.contains(&Step::Abandon(QuestId(90031))));
        Ok(())
    }

    #[test]
    fn a_dungeon_ticked_is_run_once_quests_or_not() -> TestResult {
        let data = model::fixture::thornvale();
        let world = World::new(&data);
        let simulator = Simulator::new(&world, at_level(7), TimeModel::default());
        let (barrow, crypt) = (DungeonId(9101), DungeonId(9102));
        let runs = |steps: &[Step], id| {
            steps
                .iter()
                .filter(|step| **step == Step::Dungeon(id))
                .count()
        };
        // The crypt alone: its one quest, The Barrow Lords, needs the barrow too, so no quest
        // is for it. Run all the same ("If a dungeon is ticked, it means the user wants to run
        // it"), once, and that is the guide.
        let now = |dungeon| PlanOptions {
            dungeons: vec![DungeonPlan {
                dungeon,
                level: None,
                alone: true,
            }],
            ..PlanOptions::default()
        };
        let plan = plan(&simulator, simulator.start(), &now(crypt));
        assert_eq!(runs(&plan.steps, crypt), 1, "{:?}", plan.steps);
        assert_eq!(plan.stop, StopReason::DungeonsDone);
        assert!(
            plan.steps.iter().all(|step| quest_of(step).is_none()),
            "{:?}",
            plan.steps
        );
        // Along the way, with its quest skipped: run once, at the dungeon's lowest level.
        let along = PlanOptions {
            target_level: 9,
            improve_passes: 0,
            skip: BTreeSet::from([QuestId(90034)]),
            dungeons: vec![DungeonPlan {
                dungeon: crypt,
                level: None,
                alone: false,
            }],
            ..PlanOptions::default()
        };
        let plan = super::plan(&simulator, simulator.start(), &along);
        assert_eq!(runs(&plan.steps, crypt), 1, "{:?}", plan.steps);
        // Re-planned from a snapshot after the barrow's run, which doesn't say it was run: its
        // quests in the log show it, so the hand-ins and no second run.
        let whole = super::plan(&simulator, simulator.start(), &now(barrow));
        let run = index_of(&whole.steps, &Step::Dungeon(barrow));
        let (mut after, _) = simulator
            .run(&whole.steps[..=run])
            .map_err(|(at, error)| format!("step {at}: {error:?}"))?;
        for character in &mut after.members {
            character.ran.clear();
        }
        let rest = super::plan(&simulator, after.clone(), &now(barrow));
        assert_eq!(runs(&rest.steps, barrow), 0, "{:?}", rest.steps);
        assert!(
            rest.steps.contains(&Step::TurnIn(QuestId(90030))),
            "{:?}",
            rest.steps
        );
        // Once its quests are all handed in, nothing shows it: ticked again, it is run again.
        let (mut done, _) = simulator
            .run(&whole.steps)
            .map_err(|(at, error)| format!("step {at}: {error:?}"))?;
        for character in &mut done.members {
            character.ran.clear();
        }
        let again = super::plan(&simulator, done, &now(barrow));
        assert_eq!(runs(&again.steps, barrow), 1, "{:?}", again.steps);
        Ok(())
    }

    #[test]
    fn dungeon_quests_wait_for_a_dungeon_plan() {
        let data = model::fixture::thornvale();
        let world = World::new(&data);
        let simulator = Simulator::new(&world, at_level(5), TimeModel::default());
        let plan = plan(&simulator, simulator.start(), &options());
        assert!(
            !plan
                .steps
                .iter()
                .any(|step| matches!(step, Step::Dungeon(_))
                    || *step == Step::Accept(QuestId(90030)))
        );
        // Below the dungeon's level, its block waits.
        let simulator = Simulator::new(&world, at_level(1), TimeModel::default());
        let options = PlanOptions {
            target_level: 3,
            dungeons: vec![DungeonPlan {
                dungeon: DungeonId(9101),
                level: None,
                alone: false,
            }],
            ..PlanOptions::default()
        };
        let low = super::plan(&simulator, simulator.start(), &options);
        assert!(
            !low.steps
                .iter()
                .any(|step| matches!(step, Step::Dungeon(_)))
        );
    }

    #[test]
    fn plans_in_segments_from_where_the_last_ended() {
        let data = model::fixture::thornvale();
        let world = World::new(&data);
        let simulator = Simulator::new(&world, settings(Class::Warrior), TimeModel::default());
        let segmented = PlanOptions {
            segment_levels: 3,
            ..options()
        };
        let plan = plan(&simulator, simulator.start(), &segmented);
        // Thornvale runs out of quests before 7: as far as the whole route at once gets.
        let whole = super::plan(&simulator, simulator.start(), &options());
        assert_eq!(plan.stop, whole.stop);
        assert!(
            plan.state.main().level >= whole.state.main().level,
            "{} < {}",
            plan.state.main().level,
            whole.state.main().level
        );
        // One route: it replays exactly, and no quest is done twice.
        let (replayed, _) = simulator.run(&plan.steps).expect("plan replays");
        assert_eq!(replayed, plan.state);
        let accepts: Vec<QuestId> = plan
            .steps
            .iter()
            .filter_map(|step| match step {
                Step::Accept(id) => Some(*id),
                _ => None,
            })
            .collect();
        let unique: BTreeSet<_> = accepts.iter().collect();
        assert_eq!(accepts.len(), unique.len());
        assert_eq!(plan.reports.len(), plan.steps.len());
        // Deterministic too.
        let again = super::plan(&simulator, simulator.start(), &segmented);
        assert_eq!(again.steps, plan.steps);
    }

    #[test]
    fn progress_rises_through_every_stage_and_changes_nothing() {
        let data = model::fixture::thornvale();
        let world = World::new(&data);
        let simulator = Simulator::new(&world, settings(Class::Warrior), TimeModel::default());
        // Segments of 3 levels, so the long moves over the whole route run too.
        let options = PlanOptions {
            segment_levels: 3,
            ..options()
        };
        let mut seen: Vec<Progress> = Vec::new();
        let reported = plan_with_progress(&simulator, simulator.start(), &options, &mut |p| {
            seen.push(p)
        });
        assert_eq!(
            reported.steps,
            plan(&simulator, simulator.start(), &options).steps
        );
        assert!(!seen.is_empty());
        for pair in seen.windows(2) {
            assert!(pair[1].done + 1e-6 >= pair[0].done, "{pair:?}");
        }
        assert!(seen.iter().all(|p| (0.0..=1.0 + 1e-6).contains(&p.done)));
        let stages = |wanted: fn(&Stage) -> bool| seen.iter().any(|p| wanted(&p.stage));
        assert!(stages(|stage| *stage == Stage::Planning));
        assert!(stages(|stage| matches!(
            stage,
            Stage::Improving { pass: 1, passes: 4 }
        )));
        assert!(stages(|stage| *stage == Stage::LongMoves));
        // Segments report their own levels: 1-3, then 3-6.
        assert_eq!((seen[0].from_level, seen[0].to_level), (1, 3));
    }

    #[test]
    fn hearths_back_when_it_saves_minutes_and_binds_at_hubs() {
        let data = model::fixture::thornvale();
        let world = World::new(&data);
        let abbey = Position::new(MapId(0), 400.0, 400.0);
        let simulator = Simulator::new(&world, at_level(5), TimeModel::default());
        let options = options();
        let planner_at = |position: Position, bind: Position| {
            let mut state = simulator.start();
            state.position = position;
            state.main_mut().bind = Some(bind);
            Planner {
                simulator: &simulator,
                options: &options,
                state,
                steps: Vec::new(),
                reports: Vec::new(),
                unusable: BTreeSet::new(),
                on_the_way: false,
                handing_in: false,
                stretch: (0, 0),
                on_level: None,
                dungeons: Dungeons::default(),
                working: None,
                left: BTreeMap::new(),
                last_zone: None,
                wholes: RefCell::default(),
                follow_ups: RefCell::default(),
            }
        };
        // Highport to the abbey: thousands of yards. Hearthing there saves far more than 3
        // minutes; not when it's on cooldown, nor when it's set somewhere else.
        let highport = Position::new(MapId(0), 5980.0, 2020.0);
        let home = Step::GoTo(abbey);
        assert!(planner_at(highport, abbey).hearth_first(&home));
        let mut cooling = planner_at(highport, abbey);
        cooling.state.main_mut().hearth_ready_at = cooling.state.time + 600.0;
        assert!(!cooling.hearth_first(&home));
        assert!(!planner_at(highport, highport).hearth_first(&home));
        // Brookmere: two quests in the log turned in to Magistrate Corwin, next to Innkeeper
        // Bess. A hub: set the hearth there, right here.
        let brookmere = Position::new(MapId(0), 1405.0, 310.0);
        let mut hub = planner_at(brookmere, abbey);
        for id in [QuestId(90008), QuestId(90017)] {
            let objectives = data.quest(id).map_or(0, |quest| quest.objectives.len());
            hub.state.main_mut().log.push(sim::ActiveQuest {
                id,
                progress: vec![0.0; objectives],
                accepted_at: 0.0,
                finished: false,
                found: false,
            });
        }
        assert_eq!(hub.hub_innkeepers(), [model::NpcId(90108)]);
        hub.bind_here();
        // (A quest picked up on the way to the inn may come first.)
        assert_eq!(
            hub.steps.last(),
            Some(&Step::SetHearth(model::NpcId(90108)))
        );
        // Set there now: no more.
        assert!(hub.hub_innkeepers().is_empty());
        // Not while it's set where as many are handed in: The Old Watchtower and Moonlit Rite go
        // to Marshal Hale at the abbey.
        let mut settled = planner_at(brookmere, abbey);
        for id in [90008, 90017, 90021, 90026].map(QuestId) {
            let objectives = data.quest(id).map_or(0, |quest| quest.objectives.len());
            settled.state.main_mut().log.push(sim::ActiveQuest {
                id,
                progress: vec![0.0; objectives],
                accepted_at: 0.0,
                finished: false,
                found: false,
            });
        }
        assert!(settled.hub_innkeepers().is_empty());
    }

    #[test]
    fn honours_skips_and_is_deterministic() {
        let data = model::fixture::thornvale();
        let world = World::new(&data);
        let simulator = Simulator::new(&world, settings(Class::Warrior), TimeModel::default());
        let mut options = options();
        options.skip.insert(QuestId(90003));
        let first = plan(&simulator, simulator.start(), &options);
        let second = plan(&simulator, simulator.start(), &options);
        assert_eq!(first.steps, second.steps);
        assert!(!first.steps.contains(&Step::Accept(QuestId(90003))));
    }

    #[test]
    fn skipped_quests_in_the_log_are_abandoned() {
        let data = model::fixture::thornvale();
        let world = World::new(&data);
        let simulator = Simulator::new(&world, at_level(3), TimeModel::default());
        let mut options = options();
        options.skip.insert(QuestId(90017));
        let mut state = simulator.start();
        state.main_mut().log.push(sim::ActiveQuest {
            id: QuestId(90017),
            progress: vec![2.0],
            accepted_at: 0.0,
            finished: false,
            found: false,
        });
        let planned = plan(&simulator, state, &options);
        assert!(planned.steps.contains(&Step::Abandon(QuestId(90017))));
        assert!(
            planned
                .steps
                .iter()
                .filter(|step| matches!(step, Step::Complete(id) | Step::TurnIn(id) if *id == QuestId(90017)))
                .count()
                == 0
        );
    }

    /// A quest in the log asking for a standing nothing in the data gives is abandoned, not
    /// done over and over. An Undead Paladin and Mage still had Magram Alliance (Friendly with
    /// the Magram) from a guide made before such quests were left out, and the plan to 37 was
    /// 20,000 steps of doing it, each taking no time (the player: "Something is very wrong").
    #[test]
    fn a_logged_quest_asking_for_a_standing_out_of_reach_is_abandoned() -> testresult::TestResult {
        let mut data = model::fixture::thornvale();
        data.quests
            .get_mut(&QuestId(90017))
            .ok_or("a quest")?
            .requirements
            .reach_standing = Some(model::StandingNeed {
            faction: model::FactionId(93),
            value: 3000,
        });
        let world = World::new(&data);
        let simulator = Simulator::new(&world, at_level(3), TimeModel::default());
        let options = options();
        let mut state = simulator.start();
        state.main_mut().log.push(sim::ActiveQuest {
            id: QuestId(90017),
            progress: vec![2.0],
            accepted_at: 0.0,
            finished: false,
            found: true,
        });
        let planned = plan(&simulator, state, &options);
        assert!(planned.steps.contains(&Step::Abandon(QuestId(90017))));
        assert!(
            !planned.steps.iter().any(
                |step| matches!(step, Step::Complete(id) | Step::TurnIn(id) if *id == QuestId(90017))
            ),
            "{:?}",
            planned.steps
        );
        assert_ne!(planned.stop, StopReason::StepLimit);
        Ok(())
    }

    /// A quest found in the snapshot's log is no reason to move on to it when the trip isn't
    /// worth it: Kobold Camp (level 3) at 18, from Highport. Before 2026-12-02 the log's quests
    /// needed only to be worth something, and an Undead pair at 29 went back to Tirisfal for
    /// The Family Crypt. With nothing anywhere worth more, it is still better than stopping:
    /// gray quests give half their XP on Forever.
    #[test]
    fn a_quest_found_in_the_log_has_to_be_worth_a_trip() {
        let data = model::fixture::thornvale();
        let world = World::new(&data);
        let highport = Position::new(MapId(0), 6000.0, 2000.0);
        let simulator = Simulator::new(
            &world,
            Settings::solo(
                Member {
                    start_level: 18,
                    ..member(Class::Warrior)
                },
                highport,
            ),
            TimeModel::default(),
        );
        // The greedy planner's moving on: the zone sweep goes to no zone below the quest bar,
        // and Thornvale is gray at 18.
        let options = PlanOptions {
            target_level: 20,
            strategy: Strategy::Greedy,
            ..PlanOptions::default()
        };
        let worked = |found: bool, fallback: bool| {
            let mut state = simulator.start();
            state.main_mut().log.push(sim::ActiveQuest {
                id: QuestId(90005),
                progress: vec![0.0],
                accepted_at: 0.0,
                finished: false,
                found,
            });
            let mut planner = Planner {
                simulator: &simulator,
                options: &options,
                state,
                steps: Vec::new(),
                reports: Vec::new(),
                unusable: BTreeSet::new(),
                on_the_way: false,
                handing_in: false,
                stretch: (0, 0),
                on_level: None,
                dungeons: Dungeons::default(),
                working: None,
                left: BTreeMap::new(),
                last_zone: None,
                wholes: RefCell::default(),
                follow_ups: RefCell::default(),
            };
            if fallback {
                planner.travel_on();
            } else {
                planner.move_on();
            }
            planner.steps.contains(&Step::Complete(QuestId(90005)))
        };
        // Moving on: found in the snapshot's log, left; taken on by the plan (an earlier
        // segment), seen through whatever the trip is worth.
        assert!(!worked(true, false));
        assert!(worked(false, false));
        // Nothing else anywhere: the found one too.
        assert!(worked(true, true));
    }

    #[test]
    fn elites_are_considered_for_groups_unless_told_otherwise() {
        let data = model::fixture::thornvale();
        let world = World::new(&data);
        let considers_elite = |group_size, group_quests| {
            let simulator = Simulator::new(
                &world,
                Settings {
                    // The Old Mine is level 6, Gruk the Breaker 7.
                    members: Members::copies(
                        Member {
                            start_level: 7,
                            ..member(Class::Warrior)
                        },
                        group_size,
                    ),
                    start: Position::new(MapId(0), 400.0, 400.0),
                    dungeon_runs: Default::default(),
                    auction_house: Default::default(),
                },
                TimeModel::default(),
            );
            let options = PlanOptions {
                group_quests,
                ..options()
            };
            let planner = Planner {
                simulator: &simulator,
                options: &options,
                state: simulator.start(),
                steps: Vec::new(),
                reports: Vec::new(),
                unusable: BTreeSet::new(),
                on_the_way: false,
                handing_in: false,
                stretch: (0, 0),
                on_level: None,
                dungeons: Dungeons::default(),
                working: None,
                left: BTreeMap::new(),
                last_zone: None,
                wholes: RefCell::default(),
                follow_ups: RefCell::default(),
            };
            planner.available().contains(&QuestId(90012))
        };
        assert!(!considers_elite(1, None));
        // Considered, though the planner may still find it not worth the walk.
        assert!(considers_elite(2, None));
        // Asked for: alone too. Turned off: not even for a group.
        assert!(considers_elite(1, Some(true)));
        assert!(!considers_elite(2, Some(false)));
    }

    /// A replayed route's work more than 2 levels above, which the passes after planning keep
    /// from growing: The Bandit Captain (Vex, the captain, made level 8, then 7) at level 5.
    #[test]
    fn work_over_the_cap_is_counted_by_the_replay() -> TestResult {
        for (vex, over) in [(8, 1), (7, 0)] {
            let mut data = model::fixture::thornvale();
            let captain = data
                .npcs
                .get_mut(&model::NpcId(90125))
                .ok_or("Bandit Captain Vex")?;
            captain.level.min = vex;
            captain.level.max = vex;
            let world = World::new(&data);
            let simulator = Simulator::new(&world, at_level(5), TimeModel::default());
            let mut start = simulator.start();
            start.main_mut().completed.insert(QuestId(90017));
            let quest = QuestId(90018);
            let route = [Step::Accept(quest), Step::Complete(quest)];
            let (_, reports) = simulator
                .run_from(start.clone(), &route)
                .map_err(|(index, error)| format!("step {index}: {error}"))?;
            assert_eq!(
                over_the_cap(&simulator, &start, &reports),
                over,
                "Vex at {vex}"
            );
        }
        Ok(())
    }

    /// The player: "+4 is a lot even for non-elite mobs. We should prefer -2, neutral 0, hard
    /// cap +2".
    #[test]
    fn lower_quests_count_for_a_little_more_and_none_is_over_two_above() {
        let data = model::fixture::thornvale();
        let world = World::new(&data);
        let simulator = Simulator::new(&world, at_level(5), TimeModel::default());
        let options = PlanOptions {
            max_levels_above: 4,
            ..options()
        };
        let mut planner = planner_at(&simulator, &options, simulator.start());
        // At 5: Wolves at the Fence (its wolves 2), Kobold Camp (its kobolds 4), Shipment to
        // Highport (5), Bandit Trouble (its bandits 6).
        for (quest, weight) in [(90002, 1.2), (90005, 1.1), (90014, 1.0), (90017, 0.8)] {
            let judged = planner.judged(QuestId(quest), 1.0);
            assert!((judged - weight).abs() < 1e-5, "{quest}: {judged}");
        }
        // Asked for 4 above, stretched or not: 2.
        assert_eq!(options.max_above(), 2);
        assert_eq!(planner.levels_above(), 2);
        planner.stretch = (3, 5);
        assert_eq!(planner.levels_above(), 2);
    }

    /// A group quest waits for everyone to be at its level, whatever the window's stretch: The
    /// Old Mine is level 6, Gruk the Breaker 7. A tester's pair at 43 were sent to Gorlash, a
    /// level 47 elite giant, for The Captain's Chest, taken through the stretched window.
    #[test]
    fn group_quests_wait_for_everyone_at_their_level() -> TestResult {
        let data = model::fixture::thornvale();
        let world = World::new(&data);
        let options = options();
        let mine = QuestId(90012);
        let pair = |level: u8| {
            Simulator::new(
                &world,
                Settings {
                    members: Members::copies(
                        Member {
                            start_level: level,
                            ..member(Class::Warrior)
                        },
                        2,
                    ),
                    start: Position::new(MapId(0), 400.0, 400.0),
                    dungeon_runs: Default::default(),
                    auction_house: Default::default(),
                },
                TimeModel::default(),
            )
        };
        // At 6, the window stretched a level: Gruk's 7 is in it, but not for a group quest.
        let simulator = pair(6);
        let mut planner = planner_at(&simulator, &options, simulator.start());
        planner.stretch = (1, 6);
        assert!(!planner.available().contains(&mine));
        // In the log already, from an older guide: carried, not worked.
        simulator.step(&mut planner.state, &Step::Accept(mine))?;
        assert!(planner.unfinished().contains(&mine));
        assert!(!planner.workable().contains(&mine));
        let worked = |planner: &Planner<'_, '_>| {
            planner
                .log_trips()
                .iter()
                .any(|(_, step)| *step == Step::Complete(mine))
        };
        assert!(!worked(&planner));
        // At 7, both.
        let simulator = pair(7);
        let mut planner = planner_at(&simulator, &options, simulator.start());
        assert!(planner.available().contains(&mine));
        simulator.step(&mut planner.state, &Step::Accept(mine))?;
        assert!(planner.workable().contains(&mine));
        assert!(worked(&planner));
        Ok(())
    }

    #[test]
    fn replans_from_a_midway_state() {
        let data = model::fixture::thornvale();
        let world = World::new(&data);
        let simulator = Simulator::new(&world, settings(Class::Warrior), TimeModel::default());
        let full = plan(&simulator, simulator.start(), &options());
        // Stop halfway, as if loading a snapshot, and plan the rest.
        let half = full.steps.len() / 2;
        let (midway, _) = simulator.run(&full.steps[..half]).expect("prefix replays");
        let rest = plan(&simulator, midway.clone(), &options());
        assert!(rest.state.main().level >= midway.main().level);
        for done in &midway.main().completed {
            assert!(
                !rest.steps.contains(&Step::Accept(*done)),
                "{done} planned again"
            );
        }
    }

    #[test]
    fn trains_when_new_ranks_unlock() {
        let data = model::fixture::thornvale();
        let world = World::new(&data);
        let simulator = Simulator::new(&world, settings(Class::Warrior), TimeModel::default());
        let trained_plan = plan(&simulator, simulator.start(), &options());
        let trained: Vec<(usize, u8)> = trained_plan
            .reports
            .iter()
            .enumerate()
            .filter(|(_, report)| report.step == Step::Train(model::NpcId(90105)))
            .map(|(index, report)| (index, report.level))
            .collect();
        assert!(!trained.is_empty(), "the Warrior trainer is visited");
        for (index, level) in &trained {
            assert!(*level >= 4, "trained at level {level}");
            let before = if *index == 0 {
                1
            } else {
                trained_plan.reports[index - 1].level
            };
            assert!(before >= 4, "training only once a rank level is reached");
        }
        // The Mage trainer next door is never used by a Warrior.
        assert!(
            !trained_plan
                .steps
                .contains(&Step::Train(model::NpcId(90106)))
        );

        let untrained = plan(
            &simulator,
            simulator.start(),
            &PlanOptions {
                train: false,
                ..options()
            },
        );
        assert!(
            !untrained
                .steps
                .iter()
                .any(|step| matches!(step, Step::Train(_)))
        );
    }

    #[test]
    fn the_improved_route_trains_every_rank_due() {
        let data = model::fixture::thornvale();
        let world = World::new(&data);
        let simulator = Simulator::new(&world, settings(Class::Warrior), TimeModel::default());
        let options = options();
        let planned = plan(&simulator, simulator.start(), &options);
        assert!(planned.improved_by.is_some(), "the improved route replays");
        let greedy = plan(
            &simulator,
            simulator.start(),
            &PlanOptions {
                improve_passes: 0,
                ..options.clone()
            },
        );
        assert!(
            greedy.state.main().trained_level >= 4,
            "the greedy route trains"
        );
        assert!(
            planned.state.main().trained_level >= greedy.state.main().trained_level,
            "improved trains at {}, greedy at {}",
            planned.state.main().trained_level,
            greedy.state.main().trained_level
        );
    }

    #[test]
    fn timed_quests_already_in_the_log_are_settled_first() {
        let data = model::fixture::thornvale();
        let world = World::new(&data);
        let simulator = Simulator::new(&world, at_level(3), TimeModel::default());
        let bread = QuestId(90023);
        let with_bread = |accepted_at: f32| {
            let mut state = simulator.start();
            state.time = 1000.0;
            state.main_mut().log.push(sim::ActiveQuest {
                id: bread,
                progress: Vec::new(),
                accepted_at,
                finished: false,
                found: false,
            });
            plan(&simulator, state, &options())
        };
        // Accepted just now: delivered first.
        let fresh = with_bread(1000.0);
        assert_eq!(fresh.steps.first(), Some(&Step::TurnIn(bread)));
        // Out of time already: abandoned, and the plan goes on.
        let late = with_bread(0.0);
        assert_eq!(late.steps.first(), Some(&Step::Abandon(bread)));
        assert!(late.steps.len() > 5, "the plan goes on: {:?}", late.steps);
    }

    #[test]
    fn quests_with_items_to_collect_can_count_for_less() {
        let data = model::fixture::thornvale();
        let world = World::new(&data);
        let simulator = Simulator::new(&world, settings(Class::Warrior), TimeModel::default());
        let options = PlanOptions {
            collect_factor: 0.7,
            above_level_factor: 1.0,
            ..options()
        };
        let start = simulator.start();
        let mut planner = Planner {
            simulator: &simulator,
            options: &options,
            state: start.clone(),
            steps: Vec::new(),
            reports: Vec::new(),
            unusable: BTreeSet::new(),
            on_the_way: false,
            handing_in: false,
            stretch: (0, 0),
            on_level: None,
            dungeons: Dungeons::new(&simulator, &options, &start),
            working: None,
            left: BTreeMap::new(),
            last_zone: None,
            wholes: RefCell::default(),
            follow_ups: RefCell::default(),
        };
        // Pilfered Grain: six sacks to collect. Wolves at the Fence: kills only.
        let grain = QuestId(90003);
        let wolves = QuestId(90002);
        assert!((planner.judged(grain, 1.0) - 0.7).abs() < 1e-6);
        assert!((planner.judged(wolves, 1.0) - 1.0).abs() < 1e-6);
        // Once everyone has the sacks, nothing is left to collect: it counts in full.
        planner.state.members[0].log.push(sim::ActiveQuest {
            id: grain,
            progress: vec![6.0],
            accepted_at: 0.0,
            finished: false,
            found: false,
        });
        assert!((planner.judged(grain, 1.0) - 1.0).abs() < 1e-6);
    }

    #[test]
    fn training_happens_on_the_way_or_as_a_trip_when_overdue() {
        let data = model::fixture::thornvale();
        let world = World::new(&data);
        let simulator = Simulator::new(
            &world,
            // Level 6, never trained: two ranks due. Far west of Brother Tomas (410, 440).
            Settings {
                start: Position::new(MapId(0), 410.0, -400.0),
                ..at_level(6)
            },
            TimeModel::default(),
        );
        let options = options();
        let planner_at = |position: Position| {
            let mut state = simulator.start();
            state.position = position;
            state.main_mut().trained_level = 1;
            Planner {
                simulator: &simulator,
                options: &options,
                state,
                steps: Vec::new(),
                reports: Vec::new(),
                unusable: BTreeSet::new(),
                on_the_way: false,
                handing_in: false,
                stretch: (0, 0),
                on_level: None,
                dungeons: Dungeons::default(),
                working: None,
                left: BTreeMap::new(),
                last_zone: None,
                wholes: RefCell::default(),
                follow_ups: RefCell::default(),
            }
        };
        // Far from a trainer: no training right here.
        let mut far = planner_at(Position::new(MapId(0), 410.0, -400.0));
        far.train();
        assert!(far.steps.is_empty(), "{:?}", far.steps);
        // One rank due can wait for a trainer on the way; two are overdue: a trip of its own.
        let mut one_due = planner_at(Position::new(MapId(0), 410.0, -400.0));
        one_due.state.main_mut().trained_level = 4;
        assert!(!one_due.train_trip());
        assert!(one_due.steps.is_empty());
        assert!(far.train_trip());
        assert_eq!(far.steps.last(), Some(&Step::Train(model::NpcId(90105))));
        assert_eq!(far.state.main().trained_level, 6);
        // A trip past the trainer: trained on the way, then on to where the trip goes.
        let mut passing = planner_at(Position::new(MapId(0), 410.0, -400.0));
        let east = Position::new(MapId(0), 410.0, 1300.0);
        assert!(passing.apply(Step::GoTo(east)));
        // (Quests picked up from the trainer on the way may come in between.)
        assert_eq!(
            passing.steps.first(),
            Some(&Step::Train(model::NpcId(90105)))
        );
        assert_eq!(passing.steps.last(), Some(&Step::GoTo(east)));
        // A trip elsewhere: no training.
        let mut elsewhere = planner_at(Position::new(MapId(0), 410.0, -400.0));
        assert!(elsewhere.apply(Step::GoTo(Position::new(MapId(0), 1400.0, -400.0))));
        assert!(
            !elsewhere
                .steps
                .iter()
                .any(|step| matches!(step, Step::Train(_)))
        );
    }

    #[test]
    fn a_starting_areas_trainer_is_not_visited_for_ranks_past_its_level() {
        // Brother Tomas teaches up to 6, like Jen'shan in the Valley of Trials.
        let mut data = model::fixture::thornvale();
        if let Some(tomas) = data.npcs.get_mut(&model::NpcId(90105)) {
            tomas.trains_up_to = Some(model::Sourced::new(6, model::Source::Fixture));
        }
        let world = World::new(&data);
        // Level 10 at his door.
        let simulator = Simulator::new(
            &world,
            Settings {
                start: Position::new(MapId(0), 410.0, 445.0),
                ..at_level(10)
            },
            TimeModel::default(),
        );
        let options = options();
        let planner_trained_to = |level: u8| {
            let mut state = simulator.start();
            state.main_mut().trained_level = level;
            Planner {
                simulator: &simulator,
                options: &options,
                state,
                steps: Vec::new(),
                reports: Vec::new(),
                unusable: BTreeSet::new(),
                on_the_way: false,
                handing_in: false,
                stretch: (0, 0),
                on_level: None,
                dungeons: Dungeons::default(),
                working: None,
                left: BTreeMap::new(),
                last_zone: None,
                wholes: RefCell::default(),
                follow_ups: RefCell::default(),
            }
        };
        // Untrained: he teaches what he can, right here.
        let mut untrained = planner_trained_to(1);
        untrained.train();
        assert_eq!(
            untrained.steps,
            vec![Step::Train(model::NpcId(90105))],
            "{:?}",
            untrained.steps
        );
        assert_eq!(untrained.state.main().trained_level, 6);
        // Trained to 6: ranks are due, but none he teaches, so neither here nor a trip.
        let mut trained = planner_trained_to(6);
        assert!(group::ranks_due(&simulator, &options, trained.state.main()) >= 2);
        trained.train();
        assert!(!trained.train_trip());
        assert!(trained.steps.is_empty(), "{:?}", trained.steps);
    }

    #[test]
    fn flight_paths_are_got_on_the_way_right_here_and_as_errands() {
        let data = model::fixture::thornvale();
        let world = World::new(&data);
        let simulator = Simulator::new(
            &world,
            Settings::solo(
                Member {
                    flights: FlightAccess::Known(BTreeSet::new()),
                    start_level: 5,
                    ..member(Class::Warrior)
                },
                Position::new(MapId(0), 400.0, 400.0),
            ),
            TimeModel::default(),
        );
        let options = PlanOptions {
            train: false,
            ..options()
        };
        let planner_at = |x: f32, y: f32| {
            let mut state = simulator.start();
            state.position = Position::new(MapId(0), x, y);
            Planner {
                simulator: &simulator,
                options: &options,
                state,
                steps: Vec::new(),
                reports: Vec::new(),
                unusable: BTreeSet::new(),
                on_the_way: false,
                handing_in: false,
                stretch: (0, 0),
                on_level: None,
                dungeons: Dungeons::default(),
                working: None,
                left: BTreeMap::new(),
                last_zone: None,
                wholes: RefCell::default(),
                follow_ups: RefCell::default(),
            }
        };
        // Wend the Gryphon Master, Brookmere's flight master, is at (1380, 280).
        let wend = Step::FlightPath(model::NpcId(90109));
        // A trip past him: got on the way, then on to where the trip goes.
        let mut passing = planner_at(1380.0, -400.0);
        let north = Step::GoTo(Position::new(MapId(0), 1380.0, 1000.0));
        assert!(passing.apply(north.clone()));
        assert_eq!(passing.steps.first(), Some(&wend));
        assert_eq!(passing.steps.last(), Some(&north));
        assert!(
            passing
                .state
                .main()
                .flights
                .contains(&model::TaxiNodeId(901))
        );
        // A step ending next to him (64 yards, beyond the on-the-way reach): got right here.
        let mut next_to = planner_at(1300.0, 700.0);
        let near = Step::GoTo(Position::new(MapId(0), 1420.0, 330.0));
        assert!(next_to.apply(near.clone()));
        // (Quests picked up on the way may come first.)
        let arrived = next_to.steps.iter().position(|step| *step == near);
        let got = next_to.steps.iter().position(|step| *step == wend);
        assert!(arrived < got && arrived.is_some(), "{:?}", next_to.steps);
        // A short walk away: an errand. Far away: no trip.
        let mut short = planner_at(1380.0, 500.0);
        assert!(short.get_flight_paths(options.flight_detour_seconds));
        assert_eq!(short.steps.last(), Some(&wend));
        let mut far = planner_at(1380.0, 1400.0);
        assert!(!far.get_flight_paths(options.flight_detour_seconds));
        assert!(far.steps.is_empty());
        // Known already: never again.
        assert!(!short.get_flight_paths(options.flight_detour_seconds));
        // A whole plan replays, and its flight paths are steps of their own.
        let planned = plan(&simulator, simulator.start(), &options);
        let (replayed, _) = simulator.run(&planned.steps).expect("plan replays");
        assert_eq!(replayed, planned.state);
    }

    #[test]
    fn timed_quests_go_straight_to_the_turn_in() {
        let mut data = model::fixture::thornvale();
        // Worth taking whatever grinding pays at level 2: the test is about how a timed quest
        // is done. (At 300 XP it is left once the grind rate counts camps refilling.)
        if let Some(bread) = data.quests.get_mut(&QuestId(90023)) {
            bread.xp = model::Sourced::new(1200, model::Source::Fixture);
        }
        let world = World::new(&data);
        let simulator = Simulator::new(&world, settings(Class::Warrior), TimeModel::default());
        let timed = plan(&simulator, simulator.start(), &options());
        let accepted = timed
            .steps
            .iter()
            .position(|step| *step == Step::Accept(QuestId(90023)))
            .expect("the bread delivery fits its time limit");
        assert_eq!(timed.steps[accepted + 1], Step::TurnIn(QuestId(90023)));
        assert!(
            !timed.steps.contains(&Step::Accept(QuestId(90024))),
            "a minute is too short for the snow delivery"
        );
    }

    #[test]
    fn a_quests_steps_come_with_its_work_and_never_alone() {
        let data = model::fixture::thornvale();
        let world = World::new(&data);
        let simulator = Simulator::new(&world, at_level(6), TimeModel::default());
        let options = options();
        let mut planner = Planner {
            simulator: &simulator,
            options: &options,
            state: simulator.start(),
            steps: Vec::new(),
            reports: Vec::new(),
            unusable: BTreeSet::new(),
            on_the_way: false,
            handing_in: false,
            stretch: (0, 0),
            on_level: None,
            dungeons: Dungeons::default(),
            working: None,
            left: BTreeMap::new(),
            last_zone: None,
            wholes: RefCell::default(),
            follow_ups: RefCell::default(),
        };
        let (horror, morwen) = (QuestId(90038), QuestId(90039));
        // The magistrate's quest is judged with Hedge Witch Morwen's step, done first.
        let whole = [
            Step::Accept(horror),
            Step::Complete(horror),
            Step::TurnIn(horror),
        ];
        assert!(planner.trial(&whole).is_some());
        assert!(planner.apply(Step::Accept(horror)));
        // Hers is never offered on its own, even with the magistrate's in the log.
        assert!(!planner.available().contains(&morwen));
        assert!(planner.apply(Step::Complete(horror)));
        let theirs: Vec<&Step> = planner
            .steps
            .iter()
            .filter(|step| quest_of(step).is_some_and(|id| id == horror || id == morwen))
            .collect();
        assert_eq!(
            theirs,
            [
                &Step::Accept(horror),
                &Step::Accept(morwen),
                &Step::Complete(morwen),
                &Step::TurnIn(morwen),
                &Step::Complete(horror),
            ]
        );
    }

    #[test]
    fn a_turn_in_next_to_another_counts_as_a_detour() {
        let data = model::fixture::thornvale();
        let world = World::new(&data);
        let simulator = Simulator::new(&world, at_level(3), TimeModel::default());
        let options = options();
        // At the abbey, with Bandit Trouble in the log: it is turned in to Magistrate Corwin
        // in Brookmere, the same NPC that takes Word from Brookmere.
        let mut state = simulator.start();
        state.main_mut().log.push(sim::ActiveQuest {
            id: QuestId(90017),
            progress: vec![8.0],
            accepted_at: 0.0,
            finished: false,
            found: false,
        });
        let planner = Planner {
            simulator: &simulator,
            options: &options,
            state,
            steps: Vec::new(),
            reports: Vec::new(),
            unusable: BTreeSet::new(),
            on_the_way: false,
            handing_in: false,
            stretch: (0, 0),
            on_level: None,
            dungeons: Dungeons::default(),
            working: None,
            left: BTreeMap::new(),
            last_zone: None,
            wholes: RefCell::default(),
            follow_ups: RefCell::default(),
        };
        let word = QuestId(90015);
        let alone = planner
            .trial(&[Step::Accept(word), Step::Complete(word), Step::TurnIn(word)])
            .expect("runs")
            .efficiency();
        let detour = planner.marginal_efficiency(word).expect("another turn-in");
        assert!(detour > 2.0 * alone, "detour {detour}, alone {alone}");
    }

    /// The quests in the log when planning began don't use up `max_unfinished`; those the plan
    /// took do.
    #[test]
    fn old_quests_in_the_log_leave_room_for_new_ones() {
        let data = model::fixture::thornvale();
        let world = World::new(&data);
        let simulator = Simulator::new(&world, at_level(3), TimeModel::default());
        let options = PlanOptions {
            max_unfinished: 2,
            ..options()
        };
        let takes_more = |found: bool| {
            let mut state = simulator.start();
            for id in [90003, 90011].map(QuestId) {
                state.main_mut().log.push(sim::ActiveQuest {
                    id,
                    progress: vec![0.0],
                    accepted_at: 0.0,
                    finished: false,
                    found,
                });
            }
            let mut planner = Planner {
                simulator: &simulator,
                options: &options,
                state,
                steps: Vec::new(),
                reports: Vec::new(),
                unusable: BTreeSet::new(),
                on_the_way: false,
                handing_in: false,
                stretch: (0, 0),
                on_level: None,
                dungeons: Dungeons::default(),
                working: None,
                left: BTreeMap::new(),
                last_zone: None,
                wholes: RefCell::default(),
                follow_ups: RefCell::default(),
            };
            (planner.room(), planner.pick_up(90.0, 1))
        };
        assert_eq!(takes_more(true), (true, true));
        assert_eq!(takes_more(false), (false, false));
    }

    /// With one character's log full, the group takes nothing: the other would go on alone.
    #[test]
    fn a_full_log_stops_pick_ups_for_the_whole_group() {
        let data = model::fixture::thornvale();
        let world = World::new(&data);
        let simulator = Simulator::new(&world, pair(3, 3), TimeModel::default());
        let options = options();
        let room = |quests: u32| {
            let mut state = simulator.start();
            for id in 0..quests {
                state.members[1].log.push(sim::ActiveQuest {
                    id: QuestId(id + 1),
                    progress: Vec::new(),
                    accepted_at: 0.0,
                    finished: false,
                    found: true,
                });
            }
            let planner = Planner {
                simulator: &simulator,
                options: &options,
                state,
                steps: Vec::new(),
                reports: Vec::new(),
                unusable: BTreeSet::new(),
                on_the_way: false,
                handing_in: false,
                stretch: (0, 0),
                on_level: None,
                dungeons: Dungeons::default(),
                working: None,
                left: BTreeMap::new(),
                last_zone: None,
                wholes: RefCell::default(),
                follow_ups: RefCell::default(),
            };
            planner.room()
        };
        assert!(room(39));
        assert!(!room(40));
    }

    /// Wolf Pelts, from Farmer Edda 220 yards away, is taken before Wolves at the Fence's wolves
    /// are killed: one visit to them does for both. From a giver too far off for the wolves it
    /// would save, it isn't.
    #[test]
    fn quests_for_the_same_mobs_are_taken_before_the_killing() {
        let (wolves, pelts) = (QuestId(90002), QuestId(90020));
        let steps = |edda: Option<Position>| {
            let mut data = model::fixture::thornvale();
            if let (Some(at), Some(npc)) = (edda, data.npcs.get_mut(&NpcId(90103))) {
                npc.spawns = vec![at];
            }
            let world = World::new(&data);
            let simulator = Simulator::new(&world, at_level(2), TimeModel::default());
            let options = options();
            let mut state = simulator.start();
            state.main_mut().completed.insert(QuestId(90001));
            let mut planner = Planner {
                simulator: &simulator,
                options: &options,
                state,
                steps: Vec::new(),
                reports: Vec::new(),
                unusable: BTreeSet::new(),
                on_the_way: false,
                handing_in: false,
                stretch: (0, 0),
                on_level: None,
                dungeons: Dungeons::default(),
                working: None,
                left: BTreeMap::new(),
                last_zone: None,
                wholes: RefCell::default(),
                follow_ups: RefCell::default(),
            };
            assert!(planner.apply(Step::Accept(wolves)));
            assert!(planner.apply(Step::Complete(wolves)));
            planner.steps
        };
        let near = steps(None);
        assert!(near.contains(&Step::Accept(pelts)), "{near:?}");
        assert!(
            index_of(&near, &Step::Accept(pelts)) < index_of(&near, &Step::Complete(wolves)),
            "{near:?}"
        );
        let far = steps(Some(Position::new(MapId(0), 6000.0, 2000.0)));
        assert!(!far.contains(&Step::Accept(pelts)), "{far:?}");
    }

    #[test]
    fn quests_next_to_the_path_are_picked_up_on_the_way() {
        let data = model::fixture::thornvale();
        let world = World::new(&data);
        let simulator = Simulator::new(&world, at_level(3), TimeModel::default());
        // Farmer Edda's farm is about 80 yards off the road from the abbey to Brookmere.
        let options = PlanOptions {
            on_the_way_yards: 100.0,
            ..options()
        };
        let mut planner = Planner {
            simulator: &simulator,
            options: &options,
            state: simulator.start(),
            steps: Vec::new(),
            reports: Vec::new(),
            unusable: BTreeSet::new(),
            on_the_way: false,
            handing_in: false,
            stretch: (0, 0),
            on_level: None,
            dungeons: Dungeons::default(),
            working: None,
            left: BTreeMap::new(),
            last_zone: None,
            wholes: RefCell::default(),
            follow_ups: RefCell::default(),
        };
        assert!(planner.apply(Step::GoTo(Position::new(MapId(0), 1400.0, 300.0))));
        let edda = [QuestId(90003), QuestId(90011), QuestId(90020)];
        assert!(
            planner.steps[..planner.steps.len() - 1]
                .iter()
                .any(|step| matches!(step, Step::Accept(id) if edda.contains(id))),
            "{:?}",
            planner.steps
        );
        assert!(matches!(planner.steps.last(), Some(Step::GoTo(_))));
    }

    #[test]
    fn quests_are_picked_up_on_the_way_from_where_a_flight_lands() {
        let data = model::fixture::thornvale();
        let world = World::new(&data);
        let simulator = Simulator::new(&world, at_level(5), TimeModel::default());
        let options = options();
        let mut state = simulator.start();
        // At Highport's flight master: the murlocs past Brookmere are a flight away.
        state.position = Position::new(MapId(0), 5980.0, 2020.0);
        let mut planner = Planner {
            simulator: &simulator,
            options: &options,
            state,
            steps: Vec::new(),
            reports: Vec::new(),
            unusable: BTreeSet::new(),
            on_the_way: false,
            handing_in: false,
            stretch: (0, 0),
            on_level: None,
            dungeons: Dungeons::default(),
            working: None,
            left: BTreeMap::new(),
            last_zone: None,
            wholes: RefCell::default(),
            follow_ups: RefCell::default(),
        };
        let murlocs = Step::GoTo(Position::new(MapId(0), 1600.0, 500.0));
        let segments = planner.run_segments(&murlocs).expect("a trip");
        assert!(
            segments
                .iter()
                .any(|(from, _)| *from == Position::new(MapId(0), 1380.0, 280.0)),
            "the run from where the flight lands at Brookmere: {segments:?}"
        );
        // Magistrate Corwin stands beside that run, 28 yards from the flight master.
        assert!(planner.apply(murlocs.clone()));
        let corwin = [90008, 90012, 90014, 90016, 90017, 90018, 90022, 90024].map(QuestId);
        let at = planner.steps.iter().position(|step| *step == murlocs);
        assert!(
            planner.steps[..at.unwrap_or(0)]
                .iter()
                .any(|step| matches!(step, Step::Accept(id) if corwin.contains(id))),
            "{:?}",
            planner.steps
        );
    }
}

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
//! When a cycle finds nothing nearby, the planner **moves on**: it takes the single most
//! efficient action anywhere in the world (a new quest, an active quest's objectives, or a
//! turn-in). Quests whose objectives are far away stay in the log until the route passes by,
//! so cross-zone batching falls out of the loop.
//!
//! Efficiency is XP per second, judged by simulating the quest's remaining steps from the
//! current state. The planner starts from any state, so re-planning from a character snapshot
//! uses the same code. Better search (segments, beam, ALNS) comes in milestone 5.

mod improve;

use std::collections::BTreeSet;

use model::Position;
use model::QuestId;
use model::QuestTag;
use serde::Deserialize;
use serde::Serialize;
use sim::Simulator;
use sim::State;
use sim::Step;
use sim::StepReport;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct PlanOptions {
    /// Stop when this level is reached.
    pub target_level: u8,
    /// Highest quest level accepted, relative to the character, while there is anything to
    /// do within it (by [`sim::World::quest_difficulty`]: the quest's mobs count too). When
    /// there isn't, the planner allows one level more at a time, up to
    /// `MAX_STRETCH` above, rather than stop (grinding isn't planned yet).
    pub max_levels_above: u8,
    /// Quests above the character's level count as worth this much less per level (×0.8 at
    /// +1, ×0.64 at +2), so same-level and lower quests come first and higher ones wait until
    /// the character has caught up. 1 turns the preference off.
    pub above_level_factor: f32,
    /// Elite quests are planned for groups of 2 or more; this allows them solo too.
    pub solo_elites: bool,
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
    /// Stop picking up quests when this many active quests are unfinished.
    pub max_unfinished: usize,
    /// Safety limit on route length.
    pub max_steps: usize,
    /// Train class spells when new ranks unlock.
    pub train: bool,
    /// New ranks unlock at this level and every `train_every` levels after (Classic: 4, 6,
    /// 8, ...).
    pub first_train_level: u8,
    pub train_every: u8,
    /// Train as soon as a trainer is this close; once two rank levels have passed untrained,
    /// go to the nearest trainer however far.
    pub train_detour_seconds: f32,
    /// Professions whose Camping 101 quest to do for its recipe, skill-up included, even when
    /// the XP isn't worth the time: such quests are always worth doing.
    pub camping_recipes: BTreeSet<model::Profession>,
    /// Improvement passes over the finished route (see `improve.rs`); 0 turns them off.
    pub improve_passes: u8,
    /// How many places a step or block may move in one improvement.
    pub improve_window: usize,
}

impl Default for PlanOptions {
    fn default() -> Self {
        Self {
            target_level: 60,
            max_levels_above: 0,
            above_level_factor: 0.8,
            solo_elites: false,
            skip: BTreeSet::new(),
            min_efficiency: 0.6,
            pickup_seconds: 90.0,
            here_seconds: 20.0,
            carry_efficiency: 0.3,
            work_travel_seconds: 120.0,
            turn_in_seconds: 150.0,
            on_the_way_yards: 40.0,
            max_unfinished: 20,
            max_steps: 20_000,
            train: true,
            first_train_level: 4,
            train_every: 2,
            train_detour_seconds: 120.0,
            camping_recipes: BTreeSet::new(),
            improve_passes: 3,
            improve_window: 12,
        }
    }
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
    /// No quest is available or worth doing (grinding is not planned yet).
    NothingToDo,
    StepLimit,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Plan {
    pub steps: Vec<Step>,
    pub reports: Vec<StepReport>,
    pub state: State,
    pub stop: StopReason,
}

/// Plan from `start` until the target level, or until nothing worthwhile is left.
pub fn plan(simulator: &Simulator<'_>, start: State, options: &PlanOptions) -> Plan {
    let mut planner = Planner {
        simulator,
        options,
        state: start.clone(),
        steps: Vec::new(),
        reports: Vec::new(),
        unusable: BTreeSet::new(),
        on_the_way: false,
        stretch: (0, 0),
    };
    planner.drop_unwanted();
    let stop = planner.run();
    let greedy = Plan {
        steps: planner.steps,
        reports: planner.reports,
        state: planner.state,
        stop,
    };
    if options.improve_passes == 0 {
        return greedy;
    }
    let mut steps = improve::improve(simulator, &start, greedy.steps.clone(), options);
    let Ok((_, reports)) = simulator.run_from(start.clone(), &steps) else {
        return greedy;
    };
    // Moves can reach the target level sooner: drop the steps after it.
    if let Some(reached) = reports
        .iter()
        .position(|report| report.level >= options.target_level)
    {
        steps.truncate(reached + 1);
    }
    match simulator.run_from(start, &steps) {
        Ok((state, reports)) => Plan {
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
    /// Extra levels above `max_levels_above` allowed because nothing within it was left,
    /// and the character level that was at: (extra, level). Back to none on a level-up.
    stretch: (u8, u8),
}

/// The highest a quest may be above the character, however little is left to do: red quests
/// (5 or more above) are too dangerous.
pub const MAX_STRETCH: u8 = 4;

/// Simulated outcome of some steps.
#[derive(Debug, Clone, Copy)]
struct Trial {
    seconds: f32,
    xp: u32,
    /// Part of `seconds` spent travelling.
    travel: f32,
}

impl Trial {
    fn efficiency(&self) -> f32 {
        self.xp as f32 / self.seconds.max(1.0)
    }
}

impl Planner<'_, '_> {
    fn run(&mut self) -> StopReason {
        loop {
            if self.state.level >= self.options.target_level {
                return StopReason::TargetLevel;
            }
            if self.stretch.0 > 0 && self.stretch.1 != self.state.level {
                self.stretch = (0, self.state.level);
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
            // Errands once local work is done: professions to learn a short walk away.
            let learned = !(here || worked || turned_in || picked)
                && self.learn_professions(self.options.train_detour_seconds);
            if !(here || worked || turned_in || picked || learned) && !self.move_on() {
                // The last steps may have reached the target on their own.
                if self.state.level >= self.options.target_level {
                    return StopReason::TargetLevel;
                }
                // Nothing left within the level window: look one level higher.
                if self.levels_above() < MAX_STRETCH {
                    self.stretch = (self.stretch.0 + 1, self.state.level);
                    continue;
                }
                return StopReason::NothingToDo;
            }
        }
    }

    /// Target level or step limit reached: stop adding steps.
    fn done(&self) -> bool {
        self.state.level >= self.options.target_level || self.steps.len() >= self.options.max_steps
    }

    fn apply(&mut self, step: Step) -> bool {
        self.pick_up_on_the_way(&step);
        match self.simulator.step(&mut self.state, &step) {
            Ok(report) => {
                let training = matches!(step, Step::Train(_));
                let accepted = match step {
                    Step::Accept(id) => Some(id),
                    _ => None,
                };
                self.steps.push(step);
                self.reports.push(report);
                if let Some(id) = accepted {
                    self.rush(id);
                }
                // New ranks may have unlocked with this step's XP. Not while picking up quests
                // on the way to another step: that step may be the training itself.
                if !training && !self.on_the_way {
                    self.train();
                    // Only trainers right here: a profession is learned as an errand once
                    // local work is done, so quests that need the trainer come first.
                    self.learn_professions(self.options.here_seconds);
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

    /// Time and XP of some steps from the current state. Kills on the way are left out: they
    /// are work for other quests, done a little earlier.
    fn trial(&self, steps: &[Step]) -> Option<Trial> {
        let mut state = self.state.clone();
        let mut seconds = 0.0;
        let mut xp = 0;
        let mut travel = 0.0;
        for step in steps {
            let report = self.simulator.step(&mut state, step).ok()?;
            seconds += report.seconds - report.en_route_seconds;
            xp += report.xp_gained - report.en_route_xp;
            travel += report.travel_seconds;
        }
        Some(Trial {
            seconds,
            xp,
            travel,
        })
    }

    /// Turning in `id`, then the other finished quests a short walk from there, nearest first,
    /// as `turn_in_nearby` does on arrival: one trip counts for all of them. Four quests to
    /// hand in at Thunder Bluff are worth the flight together, though none is alone.
    fn turn_in_trip(&self, id: QuestId) -> Option<Trial> {
        let mut state = self.state.clone();
        let mut trip = Trial {
            seconds: 0.0,
            xp: 0,
            travel: 0.0,
        };
        let mut add = |report: &StepReport| {
            trip.seconds += report.seconds - report.en_route_seconds;
            trip.xp += report.xp_gained - report.en_route_xp;
            trip.travel += report.travel_seconds;
        };
        add(&self.simulator.step(&mut state, &Step::TurnIn(id)).ok()?);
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
            add(&report);
            state = after;
            left.remove(index);
        }
        Some(trip)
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
        let mut seconds = extra;
        let mut xp = 0;
        for step in [Step::Accept(id), Step::Complete(id)] {
            let report = self.simulator.step(&mut state, &step).ok()?;
            let own = report.seconds - report.en_route_seconds;
            // A detour to the giver: there and back, since the route continues from here.
            seconds += if both_ways && matches!(step, Step::Accept(_)) {
                2.0 * own
            } else {
                own
            };
            xp += report.xp_gained - report.en_route_xp;
        }
        let enders: Vec<_> = quest
            .ends
            .iter()
            .flat_map(|end| data.endpoint_positions(*end).iter().copied())
            .collect();
        let others: Vec<_> = state
            .log
            .iter()
            .filter(|active| active.id != id)
            .filter_map(|active| data.quest(active.id))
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
        let report = self.simulator.step(&mut state, &Step::TurnIn(id)).ok()?;
        let turn_in = report
            .seconds
            .min(2.0 * detour + self.simulator.model().turn_in_seconds);
        seconds += turn_in;
        xp += report.xp_gained - report.en_route_xp;
        Some(xp as f32 / seconds.max(1.0))
    }

    /// Before a trip: accept quests whose giver is next to the path, when worth it as a detour
    /// (or worth carrying), nearest the start of the path first.
    fn pick_up_on_the_way(&mut self, step: &Step) {
        if self.on_the_way
            || self.done()
            || self.simulator.timed_active(&self.state)
            || self.unfinished().len() >= self.options.max_unfinished
        {
            return;
        }
        // Where the step goes, and the path there.
        let mut after = self.state.clone();
        let Ok(report) = self.simulator.step(&mut after, step) else {
            return;
        };
        let Some(route) = self.simulator.route(&self.state, &report.position) else {
            return;
        };
        let mut segments = Vec::new();
        let mut at = self.state.position;
        for leg in &route.legs {
            match leg {
                travel::Leg::Run { to } => {
                    segments.push((at, *to));
                    at = *to;
                }
                travel::Leg::Fly { .. } => return,
                travel::Leg::Transport { to, .. } => at = *to,
            }
        }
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
        let carry = self.options.carry_efficiency * self.simulator.grind_rate(self.state.level);
        let mut seen = BTreeSet::new();
        self.on_the_way = true;
        for (_, _, id, giver, offset) in near {
            if !seen.insert(id) || self.unfinished().len() >= self.options.max_unfinished {
                continue;
            }
            let mut there = self.state.clone();
            there.position = giver;
            let detour = 2.0 * offset * params.winding / params.run_speed;
            let alone = self
                .trial(&[Step::Accept(id), Step::Complete(id), Step::TurnIn(id)])
                .is_some_and(|trial| self.judged(id, trial.efficiency()) >= carry);
            let worth = alone
                || self
                    .detour_efficiency(id, there, detour, false)
                    .is_some_and(|efficiency| self.judged(id, efficiency) >= threshold);
            if worth {
                self.apply(Step::Accept(id));
            }
        }
        self.on_the_way = false;
    }

    /// A timed quest goes straight to its objectives and turn-in, with nothing in between.
    /// It was only accepted because a trial of exactly that fits the limit.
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

    /// Learn the chosen professions still to learn whose trainer is within `reach_seconds`.
    fn learn_professions(&mut self, reach_seconds: f32) -> bool {
        let mut learned = false;
        if self.simulator.timed_active(&self.state) {
            return false;
        }
        loop {
            // Only trainers a run of the detour could reach are worth a trial.
            let params = self.simulator.model().travel;
            let reach = reach_seconds * params.run_speed * 2.0;
            let data = self.simulator.world().data;
            let best = self
                .simulator
                .profession_trainers(&self.state)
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
                .filter_map(|npc| Some((npc, self.trial(&[Step::Learn(npc)])?.seconds)))
                .filter(|(_, seconds)| *seconds <= reach_seconds)
                .min_by(|a, b| a.1.total_cmp(&b.1).then(a.0.cmp(&b.0)));
            match best {
                Some((npc, _)) if self.apply(Step::Learn(npc)) => learned = true,
                _ => return learned,
            }
        }
    }

    /// Train when ranks are due and a trainer is close, or when two rank levels are overdue.
    fn train(&mut self) {
        let due = ranks_due(self.options, &self.state);
        if due == 0 || self.simulator.timed_active(&self.state) {
            return;
        }
        let limit = if due >= 2 {
            f32::INFINITY
        } else {
            self.options.train_detour_seconds
        };
        let best = self
            .simulator
            .trainers()
            .into_iter()
            .filter_map(|npc| Some((npc, self.trial(&[Step::Train(npc)])?.seconds)))
            .filter(|(_, seconds)| *seconds <= limit)
            .min_by(|a, b| a.1.total_cmp(&b.1).then(a.0.cmp(&b.0)));
        if let Some((npc, _)) = best {
            self.apply(Step::Train(npc));
        }
    }

    fn threshold(&self) -> f32 {
        self.options.min_efficiency * self.simulator.grind_rate(self.state.level)
    }

    /// How far above the character a quest may be right now.
    fn levels_above(&self) -> u8 {
        self.options
            .max_levels_above
            .saturating_add(self.stretch.0)
            .min(MAX_STRETCH.max(self.options.max_levels_above))
    }

    /// Quests that could be accepted now and fit the options, before judging their value.
    fn available(&self) -> Vec<QuestId> {
        let data = self.simulator.world().data;
        let level = self.state.level;
        let group = self.simulator.settings().group_size;
        data.quests
            .values()
            .filter(|quest| {
                !self.options.skip.contains(&quest.id)
                    && !self.unusable.contains(&quest.id)
                    && self.simulator.world().quest_difficulty(quest.id)
                        <= level.saturating_add(self.levels_above())
                    // 10 or more levels below gives 10% XP: never worth it.
                    && u16::from(quest.level) + 10 > u16::from(level)
                    && !quest.has_tag(QuestTag::Dungeon)
                    && !quest.has_tag(QuestTag::Raid)
                    && (!quest.has_tag(QuestTag::Elite) || group >= 2 || self.options.solo_elites)
                    && self.skill_up_needed(quest.id).is_none_or(|profession| {
                        self.options.camping_recipes.contains(&profession)
                    })
            })
            .filter(|quest| self.simulator.can_accept(&self.state, quest.id).is_ok())
            .map(|quest| quest.id)
            .collect()
    }

    /// Available quests worth doing, with the efficiency of doing each on its own.
    fn worthwhile(&self) -> Vec<(QuestId, f32)> {
        self.worth(self.threshold())
    }

    /// Available quests whose efficiency on their own is at least `threshold`.
    fn worth(&self, threshold: f32) -> Vec<(QuestId, f32)> {
        self.available()
            .into_iter()
            .filter_map(|id| {
                let trial =
                    self.trial(&[Step::Accept(id), Step::Complete(id), Step::TurnIn(id)])?;
                let efficiency = self.judged(id, trial.efficiency());
                (efficiency >= threshold).then_some((id, efficiency))
            })
            .collect()
    }

    /// The profession a quest still needs raised (a Camping 101 skill objective above the
    /// current skill), if any.
    fn skill_up_needed(&self, id: QuestId) -> Option<model::Profession> {
        let quest = self.simulator.world().data.quest(id)?;
        quest
            .objectives
            .iter()
            .find_map(|objective| match objective {
                model::Objective::Skill { profession, level }
                    if self.state.skills.get(profession).copied().unwrap_or(0) < *level =>
                {
                    Some(*profession)
                }
                _ => None,
            })
    }

    /// Quests in the log the player skipped, or that need a skill-up for a recipe they didn't
    /// choose: abandon them, so the route doesn't work on them.
    fn drop_unwanted(&mut self) {
        let unwanted: Vec<QuestId> = self
            .state
            .log
            .iter()
            .map(|active| active.id)
            .filter(|id| {
                self.options.skip.contains(id)
                    || self.skill_up_needed(*id).is_some_and(|profession| {
                        !self.options.camping_recipes.contains(&profession)
                    })
            })
            .collect();
        for id in unwanted {
            if self.apply(Step::Abandon(id)) {
                self.unusable.insert(id);
            }
        }
    }

    /// Quests the player wants regardless of XP: Camping 101 quests for recipes they chose.
    fn pinned(&self, id: QuestId) -> bool {
        self.simulator.world().data.quest(id).is_some_and(|quest| {
            quest.objectives.iter().any(|objective| {
                matches!(objective, model::Objective::Skill { profession, .. }
                    if self.options.camping_recipes.contains(profession))
            })
        })
    }

    /// A quest's efficiency for planning: pinned quests always count as worth doing.
    /// A quest's efficiency as the planner weighs it: lowered for quests above the
    /// character's level, and never below the threshold for pinned quests.
    fn judged(&self, id: QuestId, efficiency: f32) -> f32 {
        let above = self
            .simulator
            .world()
            .quest_difficulty(id)
            .saturating_sub(self.state.level);
        let weighed = efficiency * self.options.above_level_factor.powi(i32::from(above));
        if self.pinned(id) {
            weighed.max(self.threshold())
        } else {
            weighed
        }
    }

    fn unfinished(&self) -> Vec<QuestId> {
        self.state
            .log
            .iter()
            .map(|active| active.id)
            .filter(|id| !self.simulator.is_complete(&self.state, *id))
            .collect()
    }

    fn finished(&self) -> Vec<QuestId> {
        self.state
            .log
            .iter()
            .map(|active| active.id)
            .filter(|id| self.simulator.is_complete(&self.state, *id))
            .collect()
    }

    /// The step among `ids` whose trial takes the least time, if within `limit` seconds.
    fn nearest(&self, ids: &[QuestId], step: fn(QuestId) -> Step, limit: f32) -> Option<QuestId> {
        ids.iter()
            .filter_map(|&id| Some((id, self.trial(&[step(id)])?.seconds)))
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
        while !self.done()
            && picked < limit
            && self.unfinished().len() < self.options.max_unfinished
        {
            let threshold = self.threshold();
            let carry = self.options.carry_efficiency * self.simulator.grind_rate(self.state.level);
            // Nearest first; the cheap accept trial comes before judging the quest.
            let mut near: Vec<(QuestId, f32)> = self
                .available()
                .into_iter()
                .filter(|id| !declined.contains(id))
                .filter_map(|id| Some((id, self.trial(&[Step::Accept(id)])?.seconds)))
                .filter(|(_, seconds)| *seconds <= reach)
                .collect();
            near.sort_by(|a, b| a.1.total_cmp(&b.1).then(a.0.cmp(&b.0)));
            let chosen = near.into_iter().find(|&(id, seconds)| {
                let worth = self
                    .trial(&[Step::Accept(id), Step::Complete(id), Step::TurnIn(id)])
                    .map(|trial| self.judged(id, trial.efficiency()))
                    .is_some_and(|efficiency| {
                        efficiency >= threshold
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
                .unfinished()
                .into_iter()
                .filter_map(|id| Some((id, self.trial(&[Step::Complete(id)])?.travel)))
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
            && let Some(id) =
                self.nearest(&self.finished(), Step::TurnIn, self.options.turn_in_seconds)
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

    /// Nothing nearby: take the most efficient action anywhere. Below-threshold actions are
    /// still better than stopping, so they count when nothing else is left.
    fn move_on(&mut self) -> bool {
        let mut options: Vec<(f32, Step)> = Vec::new();
        for (id, efficiency) in self.worthwhile() {
            options.push((efficiency, Step::Accept(id)));
        }
        for id in self.unfinished() {
            if let Some(trial) = self.trial(&[Step::Complete(id), Step::TurnIn(id)]) {
                options.push((self.judged(id, trial.efficiency()), Step::Complete(id)));
            }
        }
        for id in self.finished() {
            if let Some(trial) = self.turn_in_trip(id) {
                options.push((trial.efficiency(), Step::TurnIn(id)));
            }
        }
        options.retain(|(efficiency, _)| *efficiency > 0.0);
        let best = options.into_iter().max_by(|a, b| {
            a.0.total_cmp(&b.0)
                .then_with(|| quest_of(&b.1).cmp(&quest_of(&a.1)))
        });
        match best {
            Some((_, step)) => self.apply(step),
            None => false,
        }
    }
}

/// Distance from `point` to the segment `from`–`to`, and how far along it (0–1) the nearest
/// point is. `None` on another map.
fn offset_along(from: &Position, to: &Position, point: &Position) -> Option<(f32, f32)> {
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

/// Rank levels reached since the last training.
fn ranks_due(options: &PlanOptions, state: &State) -> u8 {
    if !options.train || options.train_every == 0 {
        return 0;
    }
    let ranks = |level: u8| {
        if level < options.first_train_level {
            0
        } else {
            (level - options.first_train_level) / options.train_every + 1
        }
    };
    ranks(state.level).saturating_sub(ranks(state.trained_level))
}

fn quest_of(step: &Step) -> Option<QuestId> {
    match step {
        Step::Accept(id) | Step::Complete(id) | Step::TurnIn(id) | Step::Abandon(id) => Some(*id),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use model::Class;
    use model::MapId;
    use model::Position;
    use model::Race;
    use sim::Settings;
    use sim::TimeModel;
    use sim::World;
    use travel::FlightAccess;

    use super::*;

    fn settings(class: Class) -> Settings {
        Settings {
            race: Race::Human,
            class,
            group_size: 1,
            flights: FlightAccess::All,
            start: Position::new(MapId(0), 400.0, 400.0),
            start_level: 1,
            rested: 0,
            professions: Default::default(),
            materials_on_hand: Default::default(),
        }
    }

    fn options() -> PlanOptions {
        PlanOptions {
            target_level: 7,
            ..PlanOptions::default()
        }
    }

    #[test]
    fn plans_a_valid_route() {
        let data = model::fixture::thornvale();
        let world = World::new(&data);
        let simulator = Simulator::new(&world, settings(Class::Warrior), TimeModel::default());
        let plan = plan(&simulator, simulator.start(), &options());

        assert!(!plan.steps.is_empty());
        assert!(plan.state.level >= 4, "level {}", plan.state.level);
        assert!(
            plan.state.completed.len() >= 8,
            "{:?}",
            plan.state.completed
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
        let simulator = Simulator::new(
            &world,
            Settings {
                start_level: 3,
                ..settings(Class::Warrior)
            },
            TimeModel::default(),
        );
        let mut options = options();
        options.skip.insert(QuestId(90017));
        let mut state = simulator.start();
        state.log.push(sim::ActiveQuest {
            id: QuestId(90017),
            progress: vec![2.0],
            accepted_at: 0.0,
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

    #[test]
    fn elites_are_considered_for_groups_only() {
        let data = model::fixture::thornvale();
        let world = World::new(&data);
        let considers_elite = |group_size| {
            let simulator = Simulator::new(
                &world,
                Settings {
                    group_size,
                    // The Old Mine is level 6, Gruk the Breaker 7.
                    start_level: 7,
                    ..settings(Class::Warrior)
                },
                TimeModel::default(),
            );
            let options = options();
            let planner = Planner {
                simulator: &simulator,
                options: &options,
                state: simulator.start(),
                steps: Vec::new(),
                reports: Vec::new(),
                unusable: BTreeSet::new(),
                on_the_way: false,
                stretch: (0, 0),
            };
            planner.available().contains(&QuestId(90012))
        };
        assert!(!considers_elite(1));
        // Considered, though the planner may still find it not worth the walk.
        assert!(considers_elite(2));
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
        assert!(rest.state.level >= midway.level);
        for done in &midway.completed {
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
    fn timed_quests_go_straight_to_the_turn_in() {
        let data = model::fixture::thornvale();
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
    fn a_turn_in_next_to_another_counts_as_a_detour() {
        let data = model::fixture::thornvale();
        let world = World::new(&data);
        let simulator = Simulator::new(
            &world,
            Settings {
                start_level: 3,
                ..settings(Class::Warrior)
            },
            TimeModel::default(),
        );
        let options = options();
        // At the abbey, with Bandit Trouble in the log: it is turned in to Magistrate Corwin
        // in Brookmere, the same NPC that takes Word from Brookmere.
        let mut state = simulator.start();
        state.log.push(sim::ActiveQuest {
            id: QuestId(90017),
            progress: vec![8.0],
            accepted_at: 0.0,
        });
        let planner = Planner {
            simulator: &simulator,
            options: &options,
            state,
            steps: Vec::new(),
            reports: Vec::new(),
            unusable: BTreeSet::new(),
            on_the_way: false,
            stretch: (0, 0),
        };
        let word = QuestId(90015);
        let alone = planner
            .trial(&[Step::Accept(word), Step::Complete(word), Step::TurnIn(word)])
            .expect("runs")
            .efficiency();
        let detour = planner.marginal_efficiency(word).expect("another turn-in");
        assert!(detour > 2.0 * alone, "detour {detour}, alone {alone}");
    }

    #[test]
    fn quests_next_to_the_path_are_picked_up_on_the_way() {
        let data = model::fixture::thornvale();
        let world = World::new(&data);
        let simulator = Simulator::new(
            &world,
            Settings {
                start_level: 3,
                ..settings(Class::Warrior)
            },
            TimeModel::default(),
        );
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
            stretch: (0, 0),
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
}

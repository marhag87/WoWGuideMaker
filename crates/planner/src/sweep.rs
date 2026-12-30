//! Zone by zone ([`Strategy::ZoneSweep`]). The player: "My target is that you get to a hub,
//! pick up most if not all quests, do an efficient route through the zone, hand in all the
//! quests, pick up and do followups until there are no more, then move to the next zone", "a
//! zone at most once or twice", and "if you go above the exp target, you can start cutting
//! inefficient quests".
//!
//! The route is built by the same rounds as the greedy planner's (pick up right here, work and
//! hand in nearby, a short walk), with these changes:
//!
//! - **Every quest counts.** Any quest the route can take and do is worth doing, the trip to
//!   its giver left out, unless its work gives less than [`Sweep::least`] of grinding's XP per
//!   second ([`Planner::sweep_takes`]): hours of kills of mobs far above. A quest short of that
//!   counts the follow-ups it opens ([`Planner::sweep_trial`]): a delivery is mostly its walk.
//! - **One zone at a time.** The rounds keep to the zone the route works in
//!   ([`Planner::keeps_to_zone`]): work, hand-ins and pickups over the border wait for a stay
//!   there. What is in the zone is done before leaving it, nearest first, up to
//!   [`Sweep::above`] levels above the window ([`Planner::left_in_zone`]).
//! - **The next zone** ([`Planner::next_zone`]) is the one with the most XP per second over
//!   everything there is to do in it, the trip in counted once, and a zone the route has worked
//!   in before counted [`Sweep::return_seconds`] longer for each time it left, and
//!   [`Sweep::third_seconds`] more for each stay past the second. The route goes to its hub:
//!   the giver with the most others around. A zone worth less than the threshold isn't one:
//!   the window widens first.
//! - **Too much XP** ([`plan_route`]): every quest gives more than a route needs to reach the
//!   target, so the quests that give the least XP for their time on the route are cut, and
//!   the route is planned again without them, kept when it reaches the target sooner.
//! - **Polishing** counts each return to a zone [`Sweep::polish_seconds`] more, and the
//!   polished route is kept only when it beats the one it started from.
//!
//! A stay ([`work_stays`]) is a run of quest work in one zone: a training trip to the city and
//! back doesn't leave the zone.

use std::collections::BTreeMap;
use std::collections::BTreeSet;

use model::Dataset;
use model::Position;
use model::QuestId;
use model::QuestTag;
use model::UiMapId;
use serde::Deserialize;
use serde::Serialize;
use sim::Simulator;
use sim::State;
use sim::Step;
use sim::StepReport;

use crate::Choice;
use crate::HUB_YARDS;
use crate::MAX_ABOVE;
use crate::Plan;
use crate::PlanOptions;
use crate::Planner;
use crate::Progress;
use crate::StopReason;
use crate::Trial;
use crate::dungeon;
use crate::group;
use crate::improve;
use crate::quest_of;
use crate::travel_cost;

/// How the route is built.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum Strategy {
    /// One step at a time, the work worth the most XP per second from where the route stands,
    /// each quest judged against grinding (`min_efficiency`); finishing the zone before moving
    /// on to the zone worth the most. The default until 2026-12-16, kept for comparing
    /// (`crates/planner/tests/travel_costs.rs`).
    Greedy,
    /// Zone by zone, the default since 2026-12-16: every quest the route can take, a zone's all
    /// in one stay where their levels allow, the next zone by what all of its quests are worth
    /// together, then the least efficient quests cut while that is faster (see this module).
    #[default]
    ZoneSweep,
}

/// The zone sweep's settings ([`Strategy::ZoneSweep`]).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Sweep {
    /// How many levels above the level window a zone's quests may be, finishing a zone and
    /// choosing the next (`zone_stretch` for the greedy planner): a player does the yellow
    /// quests of a zone while there.
    pub above: u8,
    /// Choosing the next zone, one the route has left before counts this many seconds more for
    /// each time it left: it comes back only for enough work to be worth it.
    pub return_seconds: f32,
    /// And this many more for each stay past the second: "a zone at most once or twice".
    pub third_seconds: f32,
    /// The least a quest's work may give, as a share of grinding's XP per second, for the
    /// sweep to take it: the trip to its giver left out, as the route is there anyway. A quest
    /// of a few kills of mobs far above, hours of it, is no part of a zone's work.
    pub least: f32,
    /// Each return to a zone the route worked in and left counts this many seconds more (0:
    /// off), polishing the route (as `revisit_seconds` does for camps: polishing orders steps
    /// for time and may otherwise undo the stays) and choosing between the rounds' routes.
    pub polish_seconds: f32,
    /// The bars for cutting quests, tried in turn, each a share of the route's own XP per second
    /// around the quest's level. A quest whose XP per second on the route (its work, and the
    /// walking it adds) is below the bar is cut, unless its follow-ups make up for it; then the
    /// route is planned again, and kept when it reaches the target sooner. The next bar cuts
    /// from the route kept. A third bar, 0.9, was dropped on 2026-12-16: on the six 1-60s it
    /// never gave a faster route, and took a fifth of the planning time.
    pub cut_bars: Vec<f32>,
    /// Hold a finished quest's hand-in while the nearest work left in the zone is nearer than
    /// its ender and going by the ender first costs more than [`HOLD_DETOUR_SECONDS`]; not when
    /// the ender is right here (`here_seconds`) or handing it in opens follow-ups
    /// ([`Planner::hands_in_now`]). RestedXP's guides take what a town has, do the work around
    /// it, and hand everything in on the way back; a route handing in as soon as the ender is a
    /// short walk away goes back and forth.
    pub hold_hand_ins: bool,
}

impl Default for Sweep {
    fn default() -> Self {
        Self {
            above: 2,
            least: 0.25,
            return_seconds: 600.0,
            third_seconds: 3600.0,
            polish_seconds: 600.0,
            cut_bars: vec![0.5, 0.75],
            hold_hand_ins: false,
        }
    }
}

/// The most follow-ups a chain's trial simulates ([`Planner::opened`]), over all its branches:
/// from Aid from Moonglade, ten reach the summit's first quests worth thousands of XP (The
/// Pact, the third, and Stolen Life, the ninth).
const CHAIN_QUESTS: usize = 10;

/// A hand-in held ([`Sweep::hold_hand_ins`]) is handed in on the way to the next work when that
/// takes at most this many seconds longer than going straight there.
const HOLD_DETOUR_SECONDS: f32 = 20.0;

/// Share of the progress estimate given to the planning rounds before the last.
const ROUNDS_SHARE: f32 = 0.3;

/// The stays past each zone's first on a route ([`work_stays`]).
fn zone_returns(data: &Dataset, reports: &[StepReport]) -> usize {
    let stays = work_stays(data, reports);
    let zones: BTreeSet<UiMapId> = stays.iter().map(|stay| stay.zone).collect();
    stays.len() - zones.len()
}

/// The zone sweep's route: planned with every quest, then again without the least efficient
/// ones, bar after bar ([`Sweep::cut_bars`]), each round kept when the route reaches the target
/// sooner ([`sooner`]). The rounds plan without the improvement pass; the route kept is planned
/// once more with it, and that is the route unless it comes out slower: polishing works one
/// ten-level segment at a time, and the next segment is planned from where the polished one
/// ends.
pub(crate) fn plan_route(
    simulator: &Simulator<'_>,
    start: &State,
    options: &PlanOptions,
    progress: &mut dyn FnMut(Progress),
) -> Plan {
    let bars = &options.sweep.cut_bars;
    let rounds = bars.len() + 1;
    let quick = PlanOptions {
        improve_passes: 0,
        ..options.clone()
    };
    let mut round_progress = |round: usize, inner: Progress| {
        progress(Progress {
            done: (round as f32 + inner.done) / rounds as f32 * ROUNDS_SHARE,
            ..inner
        });
    };
    let mut best = crate::plan_route(simulator, start.clone(), &quick, &mut |inner| {
        round_progress(0, inner);
    });
    let mut skip = options.skip.clone();
    for (round, bar) in bars.iter().enumerate() {
        let cut = cut(simulator, start, &best, options, *bar);
        let mut trying = skip.clone();
        trying.extend(cut);
        if trying.len() == skip.len() {
            continue;
        }
        let without = PlanOptions {
            skip: trying.clone(),
            ..quick.clone()
        };
        let plan = crate::plan_route(simulator, start.clone(), &without, &mut |inner| {
            round_progress(round + 1, inner);
        });
        if sooner(simulator.world().data, &plan, &best, options) {
            best = plan;
            skip = trying;
        }
    }
    if options.improve_passes == 0 {
        return best;
    }
    let last = PlanOptions {
        skip,
        ..options.clone()
    };
    let done = crate::plan_route(simulator, start.clone(), &last, &mut |inner| {
        progress(Progress {
            done: ROUNDS_SHARE + inner.done * (1.0 - ROUNDS_SHARE),
            ..inner
        });
    });
    if sooner(simulator.world().data, &done, &best, options) {
        done
    } else {
        best
    }
}

/// Whether `plan` gets to its goal sooner than `than`: it reaches it and `than` doesn't, or both
/// do and it is quicker, each return to a zone counted [`Sweep::polish_seconds`] more. The goal
/// is the target level, or for dungeons alone the dungeons done (their guide has no target
/// level: `MAX_LEVEL`). Short of it, the higher level, then the quicker.
fn sooner(data: &Dataset, plan: &Plan, than: &Plan, options: &PlanOptions) -> bool {
    let target = options.target_level;
    let reached = |plan: &Plan| {
        group::lowest_level(&plan.state) >= target || plan.stop == StopReason::DungeonsDone
    };
    let weighed = |plan: &Plan| {
        let per_return = options.zone_return_seconds();
        if per_return <= 0.0 {
            return plan.state.time;
        }
        plan.state.time + per_return * zone_returns(data, &plan.reports) as f32
    };
    match (reached(plan), reached(than)) {
        (true, false) => true,
        (false, true) => false,
        (true, true) => weighed(plan) < weighed(than),
        (false, false) => {
            let (level, other) = (
                group::lowest_level(&plan.state),
                group::lowest_level(&than.state),
            );
            level > other
                || (level == other
                    && plan.stop == StopReason::TargetLevel
                    && plan.state.time < than.state.time)
        }
    }
}

/// What a quest gave on a route, and what the route's own work would have given in its time.
#[derive(Debug, Clone, Copy, Default)]
struct Spent {
    xp: f32,
    /// Its seconds, each weighed by the route's XP per second around the level it was spent
    /// at.
    par: f32,
}

impl Spent {
    fn add(&mut self, other: Spent) {
        self.xp += other.xp;
        self.par += other.par;
    }

    /// Its XP per second as a share of the route's.
    fn share(&self) -> f32 {
        self.xp / self.par.max(1.0)
    }
}

/// The quests of `plan` (from `start`) below `bar`: their XP over what the route's own work
/// gives in the time they cost (around their level), under `bar`, on their own and with their
/// follow-ups on the route. A route with every quest has more XP than it needs: the time a cut
/// quest leaves goes to the route's next work. What a quest costs: the time of its steps but
/// their trips, plus the walking each step adds (its trip, and the next step's, less the way
/// from the step before it to where the next one begins), plus a share of each stay in a zone
/// it has steps in: the way into the zone and out of it, less the way past it, shared by the
/// quests' work there. Quests in the log at the start, class quests and dungeon quests are
/// never cut.
fn cut(
    simulator: &Simulator<'_>,
    start: &State,
    plan: &Plan,
    options: &PlanOptions,
    bar: f32,
) -> BTreeSet<QuestId> {
    let world = simulator.world();
    let data = world.data;
    let reports = &plan.reports;
    if reports.is_empty() {
        return BTreeSet::new();
    }
    let states = improve::states_before(simulator, start, &plan.steps);
    let members = start.members.len().max(1);
    let weights = vec![1.0 / members as f32; members];
    let ended = |index: usize| -> Position {
        if index == 0 {
            start.position
        } else {
            reports[index - 1].position
        }
    };
    let began = |index: usize| -> Position {
        let report = &reports[index];
        report.began.unwrap_or(report.position)
    };
    let way = |index: usize, from: &Position, to: &Position| -> f32 {
        states
            .get(index)
            .and_then(|state| simulator.travel_time(state, from, to))
            .unwrap_or(0.0)
    };
    // The route's own XP and seconds at each level, for its XP per second around a level.
    let mut by_level: BTreeMap<u8, (f32, f32)> = BTreeMap::new();
    for report in reports {
        let entry = by_level.entry(report.level).or_default();
        entry.0 += group::xp_value(report, &weights);
        entry.1 += report.seconds;
    }
    let rate = |report: &StepReport| {
        let (mut xp, mut seconds) = (0.0, 0.0);
        for level in report.level.saturating_sub(1)..=report.level.saturating_add(1) {
            if let Some((more_xp, more_seconds)) = by_level.get(&level) {
                xp += more_xp;
                seconds += more_seconds;
            }
        }
        (xp / f32::max(seconds, 1.0)).max(1e-3)
    };
    // Each step's own time (its trip left out) and XP, and the walking it adds.
    let mut spent: BTreeMap<QuestId, Spent> = BTreeMap::new();
    let mut work: Vec<f32> = Vec::with_capacity(reports.len());
    for (index, report) in reports.iter().enumerate() {
        let own = (report.seconds - report.en_route_seconds - report.approach_seconds).max(0.0);
        let next = reports
            .get(index + 1)
            .map_or(0.0, |next| next.approach_seconds);
        let past = if index + 1 < reports.len() {
            way(index, &ended(index), &began(index + 1))
        } else {
            0.0
        };
        let added = (report.approach_seconds + next - past).max(0.0);
        work.push(own);
        if let Some(id) = quest_work(report.step.inner()) {
            spent.entry(id).or_default().add(Spent {
                xp: group::xp_value(report, &weights),
                par: (own + added) * rate(report),
            });
        }
    }
    // Each stay in a zone: the way in and out, less the way past, shared by its quests' work.
    let zone = |index: usize| travel_cost::zone(data, &reports[index].position);
    let mut first = 0;
    while first < reports.len() {
        let here = zone(first);
        let mut last = first;
        while last + 1 < reports.len() && zone(last + 1) == here {
            last += 1;
        }
        if last > first && first > 0 && last + 1 < reports.len() {
            let detour = reports[first].approach_seconds + reports[last + 1].approach_seconds
                - way(first, &ended(first), &began(last + 1));
            let quests: Vec<(QuestId, f32)> = (first..=last)
                .filter_map(|index| Some((quest_work(reports[index].step.inner())?, work[index])))
                .collect();
            let total: f32 = quests.iter().map(|(_, work)| work).sum();
            if detour > 0.0 && total > 0.0 {
                let level_rate = rate(&reports[first]);
                for (id, own) in quests {
                    spent.entry(id).or_default().add(Spent {
                        xp: 0.0,
                        par: detour * own / total * level_rate,
                    });
                }
            }
        }
        first = last + 1;
    }
    // Follow-ups on the route count with the quest that opens them.
    let mut chains: BTreeMap<QuestId, Spent> = BTreeMap::new();
    for id in spent.keys() {
        let mut total = Spent::default();
        let mut seen = BTreeSet::new();
        let mut todo = vec![*id];
        while let Some(quest) = todo.pop() {
            if !seen.insert(quest) {
                continue;
            }
            if let Some(cost) = spent.get(&quest) {
                total.add(*cost);
                todo.extend(world.follow_ups(quest).iter().copied());
            }
        }
        chains.insert(*id, total);
    }
    let kept = kept(simulator, start, options);
    spent
        .iter()
        .filter(|(id, cost)| {
            !kept.contains(id)
                && cost.share() < bar
                && chains.get(id).is_none_or(|chain| chain.share() < bar)
        })
        .map(|(id, _)| *id)
        .collect()
}

/// Quests never cut: those in someone's log at the start, class quests for someone in the
/// group (`class_quests`), dungeon quests, and those of the dungeons planned and their chains.
fn kept(simulator: &Simulator<'_>, start: &State, options: &PlanOptions) -> BTreeSet<QuestId> {
    let data = simulator.world().data;
    let classes: Vec<model::Class> = simulator
        .settings()
        .members
        .iter()
        .map(|member| member.class)
        .collect();
    let mut kept: BTreeSet<QuestId> = group::logged(start).into_iter().collect();
    kept.extend(data.quests.values().filter_map(|quest| {
        let class = options.class_quests
            && quest
                .requirements
                .classes
                .iter()
                .any(|class| classes.contains(class));
        (class || quest.has_tag(QuestTag::Dungeon)).then_some(quest.id)
    }));
    if !options.dungeons.is_empty() {
        kept.extend(dungeon::related(
            simulator,
            &options.dungeons,
            &options.skip,
            start,
        ));
    }
    kept
}

/// A stay in a zone to work there ([`work_stays`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct WorkStay {
    pub zone: UiMapId,
    /// The route's first and last work steps there (indices into its reports).
    pub first: usize,
    pub last: usize,
}

/// Where the route in `reports` stayed to work quests, in order: a run of quest work in one zone
/// is one stay. Only objectives, hand-ins and grinding count: travel, training, taking quests
/// and learning flight points don't make a stay (a training trip to the city and back doesn't
/// leave the zone).
pub fn work_stays(data: &Dataset, reports: &[StepReport]) -> Vec<WorkStay> {
    let mut stays: Vec<WorkStay> = Vec::new();
    for (index, report) in reports.iter().enumerate() {
        let Some(zone) = work_zone(data, report.step.inner(), &report.position) else {
            continue;
        };
        match stays.last_mut() {
            Some(stay) if stay.zone == zone => stay.last = index,
            _ => stays.push(WorkStay {
                zone,
                first: index,
                last: index,
            }),
        }
    }
    stays
}

/// How many times the route in `reports` left each zone it worked in ([`work_stays`]), and
/// the zone it last worked in.
pub(crate) fn zones_left(
    data: &Dataset,
    reports: &[StepReport],
) -> (BTreeMap<UiMapId, u16>, Option<UiMapId>) {
    let stays = work_stays(data, reports);
    let mut left: BTreeMap<UiMapId, u16> = BTreeMap::new();
    for pair in stays.windows(2) {
        *left.entry(pair[0].zone).or_default() += 1;
    }
    (left, stays.last().map(|stay| stay.zone))
}

/// The zone `step`, ending at `position`, works a quest in ([`work_stays`]).
fn work_zone(data: &Dataset, step: &Step, position: &Position) -> Option<UiMapId> {
    matches!(step, Step::Complete(_) | Step::TurnIn(_) | Step::Grind(..))
        .then(|| travel_cost::zone(data, position))
        .flatten()
}

impl PlanOptions {
    /// What polishing counts each return to a zone as: [`Sweep::polish_seconds`] in the zone
    /// sweep, nothing otherwise.
    pub(crate) fn zone_return_seconds(&self) -> f32 {
        match self.strategy {
            Strategy::ZoneSweep => self.sweep.polish_seconds,
            Strategy::Greedy => 0.0,
        }
    }
}

impl Planner<'_, '_> {
    /// Whether the route is built zone by zone ([`Strategy::ZoneSweep`]).
    pub(crate) fn sweeping(&self) -> bool {
        self.options.strategy == Strategy::ZoneSweep
    }

    /// How far above the character the quests of a zone may be when finishing it or choosing
    /// the next: `zone_stretch` above the level window, or in the zone sweep
    /// [`Sweep::above`]; never past [`MAX_ABOVE`].
    pub(crate) fn zone_above(&self) -> u8 {
        let stretch = if self.sweeping() {
            self.options.sweep.above
        } else {
            self.options.zone_stretch
        };
        self.levels_above().saturating_add(stretch).min(MAX_ABOVE)
    }

    /// Count `step`, ending at `position`, in the zones the route has left ([`zones_left`]).
    pub(crate) fn note_zone(&mut self, step: &Step, position: &Position) {
        if !self.sweeping() {
            return;
        }
        let Some(zone) = work_zone(self.simulator.world().data, step.inner(), position) else {
            return;
        };
        if let Some(before) = self.last_zone
            && before != zone
        {
            *self.left.entry(before).or_default() += 1;
        }
        self.last_zone = Some(zone);
    }

    /// In the zone sweep, whether a step ending at `end` keeps to the zone the route works in
    /// (or is in no zone): the rounds nearby don't wander over a border, which would make
    /// another stay there. In the greedy planner, any does, and so does a dungeon block's,
    /// which takes its nearest step wherever it is ([`Planner::move_on_focus`]): after Ruins
    /// of Lordaeron, whose door is on Undercity's map, its hand-ins down in Undercity came
    /// before The Wrath of Rath'mael's at the door, and the route went back up for it.
    pub(crate) fn keeps_to_zone(&self, end: &Position) -> bool {
        if !self.sweeping() || self.dungeons.focus.is_some() {
            return true;
        }
        let data = self.simulator.world().data;
        let Some(here) = self
            .working
            .or_else(|| travel_cost::zone(data, &self.state.position))
        else {
            return true;
        };
        travel_cost::zone(data, end).is_none_or(|zone| zone == here)
    }

    /// Whether to hand in finished quest `id` now ([`Sweep::hold_hand_ins`]): always, unless
    /// the zone sweep holds hand-ins; then when its ender is right here, when handing it in
    /// opens follow-ups, when no work is left in the zone ([`Planner::next_work`]), or when the
    /// ender is on the way to the nearest of it.
    pub(crate) fn hands_in_now(&self, id: QuestId) -> bool {
        if !self.sweeping() || !self.options.sweep.hold_hand_ins || self.dungeons.focus.is_some() {
            return true;
        }
        if !self.simulator.world().follow_ups(id).is_empty() {
            return true;
        }
        let Some(turn_in) = self.trial(&[Step::TurnIn(id)]) else {
            return true;
        };
        if turn_in.travel <= self.options.here_seconds {
            return true;
        }
        let Some(next) = self.next_work() else {
            return true;
        };
        let (Some(straight), Some(by_way_of)) = (
            self.trial(std::slice::from_ref(&next)),
            self.trial(&[Step::TurnIn(id), next]),
        ) else {
            return true;
        };
        // Held only out where the work is: the next work nearer than the ender.
        straight.approach >= turn_in.travel
            || by_way_of.travel - straight.travel <= HOLD_DETOUR_SECONDS
    }

    /// The nearest work left in the zone the route works in, as [`Planner::left_in_zone`] sees
    /// it: the objectives of a quest in the log, up to [`Planner::zone_above`] levels above.
    fn next_work(&self) -> Option<Step> {
        let data = self.simulator.world().data;
        let here = self
            .working
            .or_else(|| travel_cost::zone(data, &self.state.position))?;
        let level = group::lowest_level(&self.state);
        let above = self.zone_above();
        self.workable()
            .into_iter()
            .filter(|&id| {
                !self.found(id)
                    && self.simulator.world().quest_difficulty(id) <= level.saturating_add(above)
            })
            .filter_map(|id| {
                let trial = self.trial(&[Step::Complete(id)])?;
                (travel_cost::zone(data, &trial.end) == Some(here)).then_some((trial.approach, id))
            })
            .min_by(|a, b| a.0.total_cmp(&b.0).then(a.1.cmp(&b.1)))
            .map(|(_, id)| Step::Complete(id))
    }

    /// The least XP per second of its own work a quest must give for the zone sweep to take it:
    /// [`Sweep::least`] of grinding's at the group's level.
    fn sweep_bar(&self) -> f32 {
        self.options.sweep.least * self.simulator.grind_rate(group::lowest_level(&self.state))
    }

    /// The XP per second of the work in `trial`, for quest `id`, as the planner judges it: the
    /// trip to where it begins left out, as the route is there anyway.
    fn work_rate(&self, id: QuestId, trial: &Trial) -> f32 {
        let work = (trial.seconds + trial.penalty - trial.approach).max(1.0);
        self.judged(id, trial.xp / work)
    }

    /// Whether the zone sweep takes quest `id` ([`Planner::sweep_trial`]).
    pub(crate) fn sweep_takes(&self, id: QuestId) -> bool {
        self.sweep_trial(id).is_some()
    }

    /// What the zone sweep takes quest `id` on: its trial, taken, worked and handed in, when its
    /// work gives [`Planner::sweep_bar`] by itself; else, when the follow-ups it opens make it
    /// worth that, its trial with them ([`Planner::chain`]). None: not taken. A delivery is
    /// mostly the trip, and the trip to the next giver is part of a chain's work: Aid from
    /// Moonglade (620 XP), a flight from Mount Hyjal to Moonglade, opens the summit's quests,
    /// over 40,000 XP; RestedXP's guide does them, the sweep took none before 2026-12-20.
    pub(crate) fn sweep_trial(&self, id: QuestId) -> Option<Trial> {
        let whole = self.whole(id)?;
        let bar = self.sweep_bar();
        if self.work_rate(id, &whole) >= bar {
            return Some(whole);
        }
        self.chain(id)
            .filter(|chain| self.work_rate(id, chain) >= bar)
    }

    /// Quest `id` taken, worked and handed in, then the follow-ups that opens worth doing
    /// ([`Planner::follow_ups_after`]); None when it opens none.
    fn chain(&self, id: QuestId) -> Option<Trial> {
        if self.simulator.world().follow_ups(id).is_empty() {
            return None;
        }
        let whole = self.whole(id)?;
        let steps = [Step::Accept(id), Step::Complete(id), Step::TurnIn(id)];
        let rest = self.follow_ups_after(id, || {
            self.trial_from(self.state.clone(), &steps)
                .map(|(_, after)| after)
        })?;
        Some(whole.then(&rest))
    }

    /// A trip for quest `id` in the log (`trip`, with the state it leaves), as the planner
    /// weighs it: in the zone sweep, when it isn't worth `threshold` by itself, with the
    /// follow-ups that handing the quest in opens ([`Planner::follow_ups_after`]), when they
    /// make it worth more. Once a chain's delivery is in the log, the trip to hand it in is
    /// worth the chain.
    pub(crate) fn with_chain(
        &self,
        id: QuestId,
        (trip, after): (Trial, State),
        threshold: f32,
    ) -> Trial {
        if !self.sweeping()
            || trip.efficiency() >= threshold
            || self.simulator.world().follow_ups(id).is_empty()
        {
            return trip;
        }
        self.follow_ups_after(id, || Some(after))
            .map(|rest| trip.then(&rest))
            .filter(|chain| chain.efficiency() > trip.efficiency())
            .unwrap_or(trip)
    }

    /// What the follow-ups of quest `id` worth doing give once it is handed in
    /// ([`Planner::opened`], from the state `handed_in` gives), up to [`Planner::zone_above`]
    /// levels above. Worked out once for each level of the group's: they begin where the quest
    /// ends, wherever the route stands, so the route moving on changes little. Worked out after
    /// every step, as first written, the six 1-60s planned a third slower.
    fn follow_ups_after(
        &self,
        id: QuestId,
        handed_in: impl FnOnce() -> Option<State>,
    ) -> Option<Trial> {
        let above = self.zone_above();
        let key = (id, above, group::lowest_level(&self.state));
        if let Some(rest) = self.follow_ups.borrow().get(&key) {
            return *rest;
        }
        let rest = handed_in().and_then(|after| {
            let mut budget = CHAIN_QUESTS;
            self.opened(after, id, above, &mut budget).0
        });
        self.follow_ups.borrow_mut().insert(key, rest);
        rest
    }

    /// The follow-ups of quest `id` worth doing once it is handed in, in `state`: each offered
    /// there ([`Planner::offers`], up to `above` levels above) and not where the route stands,
    /// taken, worked and handed in, then
    /// what it opens in turn, kept when all of that gives [`Planner::sweep_bar`] for its time,
    /// the trips between counted; lowest quest first, at most `budget` of them simulated
    /// ([`CHAIN_QUESTS`]). With the state they leave.
    fn opened(
        &self,
        mut state: State,
        id: QuestId,
        above: u8,
        budget: &mut usize,
    ) -> (Option<Trial>, State) {
        let world = self.simulator.world();
        let bar = self.sweep_bar();
        let mut total: Option<Trial> = None;
        let mut next_ups = world.follow_ups(id).to_vec();
        next_ups.sort_unstable();
        for next in next_ups {
            if *budget == 0 {
                break;
            }
            let Some(quest) = world.data.quest(next) else {
                continue;
            };
            // On offer already (its prerequisites any of several): not this quest's to count.
            if !self.offers(&state, quest, above) || self.offers(&self.state, quest, above) {
                continue;
            }
            *budget -= 1;
            let steps = [Step::Accept(next), Step::Complete(next), Step::TurnIn(next)];
            let Some((whole, after)) = self.trial_from(state.clone(), &steps) else {
                continue;
            };
            let (rest, after) = self.opened(after, next, above, budget);
            let branch = rest.map_or(whole, |rest| whole.then(&rest));
            if self.judged(next, branch.efficiency()) >= bar {
                total = Some(total.map_or(branch, |total| total.then(&branch)));
                state = after;
            }
        }
        (total, state)
    }

    /// The zone sweep's next zone, once nothing is left in this one: of every quest on offer
    /// (up to [`Sweep::above`] levels above the window, as a zone is finished) and every trip
    /// for one in the log, grouped by the zone each begins in, the zone with the most XP per
    /// second over all of them (as the planner judges a quest's XP: less above the character's
    /// level), the trip in counted once, the nearest of them, with the weights for going back
    /// ([`choose_zone`]). The step: its hub's, the giver with the most others on offer within
    /// `HUB_YARDS`, nearest first; with none on offer, the nearest trip. Only quests the sweep
    /// takes ([`Planner::sweep_takes`]).
    pub(crate) fn next_zone(&self) -> Option<Step> {
        let data = self.simulator.world().data;
        let choice = |efficiency: f32, step: Step, trial: &Trial| Choice {
            step,
            efficiency,
            cost: (trial.seconds + trial.penalty).max(1.0),
            approach: trial.approach,
            zone: travel_cost::zone(data, &trial.first_end),
            own: true,
            at: trial.first_end,
        };
        let above = self.zone_above();
        let mut options: Vec<Choice> = self
            .available_above(above)
            .into_iter()
            .filter_map(|id| {
                let trial = self.sweep_trial(id)?;
                let efficiency = self.judged(id, trial.efficiency());
                Some(choice(efficiency, Step::Accept(id), &trial))
            })
            .collect();
        for (efficiency, step, trial) in self.log_trip_trials() {
            options.push(choice(efficiency, step, &trial));
        }
        options.retain(|option| option.efficiency > 0.0);
        choose_zone(
            &options,
            &self.left,
            self.last_zone,
            &self.options.sweep,
            self.threshold(),
        )
        .map(|option| option.step.clone())
    }
}

/// The zone sweep's choice of the next zone among `options` (everything there is to do, each
/// with the zone it begins in): the zone with the most XP per second over all of its options,
/// the trip in (the nearest of them) counted once, plus [`Sweep::return_seconds`] for each time
/// the route has left it (`left`) and [`Sweep::third_seconds`] for each stay past the second,
/// but for the zone it is in (`here`). Then that zone's hub ([`hub`]). None when the best is
/// under `floor` (the threshold): rather than a tour of the world for single quests left in the
/// log, the window widens a level, to the next zones' quests.
fn choose_zone<'c>(
    options: &'c [Choice],
    left: &BTreeMap<UiMapId, u16>,
    here: Option<UiMapId>,
    sweep: &Sweep,
    floor: f32,
) -> Option<&'c Choice> {
    let mut zones: BTreeMap<Option<UiMapId>, Vec<&Choice>> = BTreeMap::new();
    for option in options {
        zones.entry(option.zone).or_default().push(option);
    }
    let (_, best) = zones
        .into_iter()
        .map(|(zone, members)| {
            let nearest = members
                .iter()
                .map(|option| option.approach)
                .fold(f32::INFINITY, f32::min);
            let back = match zone {
                Some(zone) if Some(zone) != here => {
                    let times = left.get(&zone).copied().unwrap_or(0);
                    sweep.return_seconds * f32::from(times)
                        + sweep.third_seconds * f32::from(times.saturating_sub(1))
                }
                _ => 0.0,
            };
            let value: f32 = members.iter().map(|option| option.value()).sum();
            let work: f32 = members.iter().map(|option| option.work()).sum();
            (value / (work + nearest + back).max(1.0), members)
        })
        .max_by(|a, b| a.0.total_cmp(&b.0))
        .filter(|(score, _)| *score >= floor)?;
    hub(&best)
}

/// Where to go in a zone ([`Planner::next_zone`]): the quest giver with the most others on offer
/// within `HUB_YARDS`, then the nearest; with no quest on offer, the nearest trip. Ties go to
/// the lowest quest.
fn hub<'c>(options: &[&'c Choice]) -> Option<&'c Choice> {
    let accepts: Vec<&Choice> = options
        .iter()
        .copied()
        .filter(|option| matches!(option.step, Step::Accept(_)))
        .collect();
    let around = |option: &Choice| {
        accepts
            .iter()
            .filter(|other| {
                other
                    .at
                    .distance(&option.at)
                    .is_some_and(|yards| yards <= HUB_YARDS)
            })
            .count()
    };
    let pool = if accepts.is_empty() {
        options.to_vec()
    } else {
        accepts.clone()
    };
    pool.into_iter().max_by(|a, b| {
        around(a)
            .cmp(&around(b))
            .then(b.approach.total_cmp(&a.approach))
            .then(quest_of(&b.step).cmp(&quest_of(&a.step)))
    })
}

/// The quest a step takes, works or hands in.
fn quest_work(step: &Step) -> Option<QuestId> {
    match step {
        Step::Accept(id) | Step::Complete(id) | Step::TurnIn(id) => Some(*id),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use model::Class;
    use model::MapId;
    use model::Race;
    use sim::Member;
    use sim::Members;
    use sim::Settings;
    use sim::TimeModel;
    use sim::World;
    use testresult::TestResult;
    use travel::FlightAccess;

    use super::*;
    use crate::MAX_LEVEL;

    /// A Human of this class at level 1, alone at the abbey.
    fn solo(class: Class) -> Settings {
        Settings::solo(
            Member {
                race: Race::Human,
                class,
                flights: FlightAccess::All,
                start_level: 1,
                rested: 0,
            },
            Position::new(MapId(0), 400.0, 400.0),
        )
    }

    /// A Warrior and a Mage at level 1, at the abbey.
    fn pair() -> TestResult<Settings> {
        let member = |class| Member {
            race: Race::Human,
            class,
            flights: FlightAccess::All,
            start_level: 1,
            rested: 0,
        };
        Ok(Settings {
            members: Members::new(vec![member(Class::Warrior), member(Class::Mage)])?,
            start: Position::new(MapId(0), 400.0, 400.0),
            dungeon_runs: Default::default(),
            auction_house: Default::default(),
        })
    }

    /// The zone sweep to `target_level`, cutting at these bars.
    fn sweep_to(target_level: u8, cut_bars: Vec<f32>) -> PlanOptions {
        PlanOptions {
            target_level,
            strategy: Strategy::ZoneSweep,
            sweep: Sweep {
                cut_bars,
                ..Sweep::default()
            },
            ..PlanOptions::default()
        }
    }

    /// Something to do in `zone`, beginning at `x`: worth `value` XP, `work` seconds of it
    /// and `approach` seconds to get there.
    fn choice(quest: u32, zone: u32, x: f32, value: f32, work: f32, approach: f32) -> Choice {
        let cost = work + approach;
        Choice {
            step: Step::Accept(QuestId(quest)),
            efficiency: value / cost,
            cost,
            approach,
            zone: Some(UiMapId(zone)),
            own: false,
            at: Position::new(MapId(0), x, 0.0),
        }
    }

    #[test]
    fn a_zone_sweep_replays_reaches_its_target_and_is_deterministic() -> TestResult {
        let data = model::fixture::thornvale();
        let world = World::new(&data);
        let simulator = Simulator::new(&world, solo(Class::Warrior), TimeModel::default());
        let options = sweep_to(7, Sweep::default().cut_bars);
        let first = crate::plan(&simulator, simulator.start(), &options);
        let second = crate::plan(&simulator, simulator.start(), &options);
        assert_eq!(first.steps, second.steps);
        assert!(
            first.state.main().level >= 7,
            "{}",
            first.state.main().level
        );
        let (replayed, _) = simulator
            .run(&first.steps)
            .map_err(|(index, error)| format!("step {index}: {error:?}"))?;
        assert_eq!(replayed, first.state);
        // The Mage's quest and the elite one are left out, as by the greedy planner.
        assert!(!first.steps.contains(&Step::Accept(QuestId(90010))));
        assert!(!first.steps.contains(&Step::Accept(QuestId(90012))));
        Ok(())
    }

    #[test]
    fn a_delivery_is_taken_for_the_quest_it_opens() -> TestResult {
        // Word for the Lighthouse: a walk from Highport to the lighthouse for 120 XP, under the
        // sweep's bar by itself, opens Lights Out on the Reef there, 2,400 XP of kills (Aid
        // from Moonglade, and the summit of Mount Hyjal).
        let data = model::fixture::thornvale();
        let world = World::new(&data);
        let settings = Settings::solo(
            Member {
                race: Race::Human,
                class: Class::Warrior,
                flights: FlightAccess::All,
                start_level: 21,
                rested: 0,
            },
            Position::new(MapId(0), 6000.0, 2000.0),
        );
        let simulator = Simulator::new(&world, settings, TimeModel::default());
        // The rounds' route: polished, or with quests cut, the reef's seven spawns ground from
        // the start reach 23 sooner.
        let options = PlanOptions {
            improve_passes: 0,
            ..sweep_to(23, Vec::new())
        };
        let (word, reef) = (QuestId(90048), QuestId(90049));
        let planner = crate::tests::planner_at(&simulator, &options, simulator.start());
        let whole = planner.whole(word).ok_or("the delivery's trial")?;
        assert!(planner.work_rate(word, &whole) < planner.sweep_bar());
        let chain = planner
            .sweep_trial(word)
            .ok_or("not taken for its follow-up")?;
        assert!(chain.xp > whole.xp * 10.0, "{chain:?}");
        let plan = crate::plan(&simulator, simulator.start(), &options);
        assert_eq!(
            plan.steps[..5],
            [
                Step::Accept(word),
                Step::TurnIn(word),
                Step::Accept(reef),
                Step::Complete(reef),
                Step::TurnIn(reef),
            ]
        );
        let (replayed, _) = simulator
            .run(&plan.steps)
            .map_err(|(index, error)| format!("step {index}: {error:?}"))?;
        assert_eq!(replayed, plan.state);
        Ok(())
    }

    #[test]
    fn a_pair_sweeps_together() -> TestResult {
        let data = model::fixture::thornvale();
        let world = World::new(&data);
        let simulator = Simulator::new(&world, pair()?, TimeModel::default());
        let plan = crate::plan(
            &simulator,
            simulator.start(),
            &sweep_to(6, Sweep::default().cut_bars),
        );
        assert!(group::lowest_level(&plan.state) >= 6);
        let (replayed, _) = simulator
            .run(&plan.steps)
            .map_err(|(index, error)| format!("step {index}: {error:?}"))?;
        assert_eq!(replayed, plan.state);
        // The Mage's class quest is the Mage's own, and kept.
        assert!(plan.steps.iter().any(|step| matches!(
            step.inner(),
            Step::TurnIn(id) if *id == QuestId(90010)
        )));
        Ok(())
    }

    /// The Warden's Word is a walk from the abbey to the barrow's warden for 150 XP, worth less
    /// than grinding in that time: the greedy route to 7 leaves it, the sweep does it while in
    /// Thornvale.
    #[test]
    fn the_sweep_does_quests_the_greedy_planner_leaves() {
        let data = model::fixture::thornvale();
        let world = World::new(&data);
        let simulator = Simulator::new(&world, solo(Class::Warrior), TimeModel::default());
        let warden = QuestId(90029);
        let greedy = crate::plan(
            &simulator,
            simulator.start(),
            &PlanOptions {
                target_level: 7,
                strategy: Strategy::Greedy,
                ..PlanOptions::default()
            },
        );
        let sweep = crate::plan(&simulator, simulator.start(), &sweep_to(7, Vec::new()));
        assert!(!greedy.state.main().completed.contains(&warden));
        assert!(sweep.state.main().completed.contains(&warden));
    }

    /// A quest whose work gives less than `Sweep::least` of grinding isn't taken: The Warden's
    /// Word, a walk for 150 XP, is above a quarter of grinding but not at grinding's own rate.
    #[test]
    fn the_sweep_leaves_quests_far_below_grinding() {
        let data = model::fixture::thornvale();
        let world = World::new(&data);
        let simulator = Simulator::new(&world, solo(Class::Warrior), TimeModel::default());
        let mut options = sweep_to(7, Vec::new());
        options.sweep.least = 1.0;
        let plan = crate::plan(&simulator, simulator.start(), &options);
        assert!(!plan.state.main().completed.contains(&QuestId(90029)));
    }

    #[test]
    fn the_cut_spares_class_quests_and_the_log() {
        let data = model::fixture::thornvale();
        let world = World::new(&data);
        let simulator = Simulator::new(&world, solo(Class::Warrior), TimeModel::default());
        let options = sweep_to(7, Vec::new());
        let plan = crate::plan(&simulator, simulator.start(), &options);
        // Steel and Resolve is the Warrior's.
        let class = QuestId(90009);
        assert!(plan.steps.contains(&Step::TurnIn(class)));
        assert!(cut(&simulator, &simulator.start(), &plan, &options, 0.0).is_empty());
        let all = cut(&simulator, &simulator.start(), &plan, &options, f32::MAX);
        assert!(!all.is_empty());
        assert!(!all.contains(&class));
        // Taken before the route starts: never cut.
        let logged = *all.first().expect("something to cut");
        let mut state = simulator.start();
        state.main_mut().log.push(sim::ActiveQuest {
            id: logged,
            progress: Vec::new(),
            accepted_at: 0.0,
            finished: false,
            found: false,
        });
        let again = cut(&simulator, &state, &plan, &options, f32::MAX);
        assert!(!again.contains(&logged));
    }

    #[test]
    fn going_back_to_a_zone_left_before_costs_the_return() {
        // Two zones worth about the same, 600 XP for 300 seconds of work a minute away, the
        // first a little more.
        let options = [
            choice(1, 10, 0.0, 610.0, 300.0, 60.0),
            choice(2, 20, 5000.0, 600.0, 300.0, 60.0),
        ];
        let mut left = BTreeMap::new();
        left.insert(UiMapId(10), 1);
        let pick = |left: &BTreeMap<UiMapId, u16>, here| {
            choose_zone(&options, left, here, &Sweep::default(), 0.0).and_then(|option| option.zone)
        };
        assert_eq!(pick(&BTreeMap::new(), None), Some(UiMapId(10)));
        assert_eq!(pick(&left, None), Some(UiMapId(20)));
        // Still in it: no return.
        assert_eq!(pick(&left, Some(UiMapId(10))), Some(UiMapId(10)));
    }

    #[test]
    fn a_third_stay_needs_far_more_work() {
        // Zone 10 has four times zone 20's work: worth a second stay, not a third.
        let options = [
            choice(1, 10, 0.0, 2400.0, 300.0, 60.0),
            choice(2, 20, 5000.0, 600.0, 300.0, 60.0),
        ];
        let pick = |times: u16| {
            let left = BTreeMap::from([(UiMapId(10), times)]);
            choose_zone(&options, &left, None, &Sweep::default(), 0.0)
                .and_then(|option| option.zone)
        };
        assert_eq!(pick(1), Some(UiMapId(10)));
        assert_eq!(pick(2), Some(UiMapId(20)));
    }

    #[test]
    fn the_zone_is_judged_on_everything_in_it() {
        // Zone 10 has the best quest by itself, zone 20 more worth doing in all, the trip in
        // counted once.
        let options = [
            choice(1, 10, 0.0, 500.0, 100.0, 200.0),
            choice(2, 20, 5000.0, 400.0, 100.0, 250.0),
            choice(3, 20, 5050.0, 400.0, 100.0, 260.0),
            choice(4, 20, 5100.0, 400.0, 100.0, 270.0),
        ];
        let best = choose_zone(&options, &BTreeMap::new(), None, &Sweep::default(), 0.0);
        assert_eq!(best.and_then(|option| option.zone), Some(UiMapId(20)));
        // Zone 20: 1200 XP over 300 s of work and 250 s in, 2.2 XP/s; under a floor of 3, none.
        let none = choose_zone(&options, &BTreeMap::new(), None, &Sweep::default(), 3.0);
        assert!(none.is_none());
    }

    #[test]
    fn the_hub_is_where_the_givers_are() {
        // The nearest giver stands alone; two others stand together further on.
        let options = [
            choice(1, 10, 0.0, 100.0, 100.0, 30.0),
            choice(2, 10, 1000.0, 100.0, 100.0, 90.0),
            choice(3, 10, 1080.0, 100.0, 100.0, 95.0),
        ];
        let all: Vec<&Choice> = options.iter().collect();
        let hub = hub(&all).map(|option| option.step.clone());
        assert_eq!(hub, Some(Step::Accept(QuestId(2))));
    }

    /// The zone sweep's rounds keep to their zone; a dungeon block's don't, as it takes its
    /// nearest step wherever it is. After Ruins of Lordaeron, whose door is on Undercity's map,
    /// The Wrath of Rath'mael's ender at the door is over the border, in Tirisfal Glades: kept
    /// out, it came after the hand-ins down in Undercity, and the route went back up for it.
    #[test]
    fn a_dungeon_block_goes_over_the_border() {
        let data = model::fixture::thornvale();
        let world = World::new(&data);
        let simulator = Simulator::new(&world, solo(Class::Warrior), TimeModel::default());
        let options = sweep_to(7, Vec::new());
        let mut state = simulator.start();
        state.position = Position::new(MapId(0), 400.0, 400.0);
        let mut planner = crate::tests::planner_at(&simulator, &options, state);
        let highport = Position::new(MapId(0), 6000.0, 2000.0);
        assert!(!planner.keeps_to_zone(&highport));
        planner.dungeons.focus = Some(crate::Focus {
            quests: BTreeSet::new(),
            for_the_run: BTreeSet::new(),
        });
        assert!(planner.keeps_to_zone(&highport));
    }

    #[test]
    fn zones_left_counts_each_time_the_work_leaves() {
        let data = model::fixture::thornvale();
        let world = World::new(&data);
        let simulator = Simulator::new(&world, solo(Class::Warrior), TimeModel::default());
        let plan = crate::plan(&simulator, simulator.start(), &sweep_to(3, Vec::new()));
        let report = plan.reports.first().expect("a step").clone();
        let at = |step: Step, x, y| StepReport {
            step,
            position: Position::new(MapId(0), x, y),
            ..report.clone()
        };
        let work = Step::TurnIn(QuestId(90001));
        let thornvale = at(work.clone(), 400.0, 400.0);
        let highport = at(work, 6000.0, 2000.0);
        // Taking a quest or training in Highport isn't a stay there.
        let errand = at(Step::Accept(QuestId(90042)), 6000.0, 2000.0);
        let reports = [
            thornvale.clone(),
            errand,
            thornvale.clone(),
            highport.clone(),
            thornvale,
            highport,
        ];
        let zones: Vec<UiMapId> = work_stays(&data, &reports)
            .iter()
            .map(|stay| stay.zone)
            .collect();
        assert_eq!(
            zones,
            vec![UiMapId(9001), UiMapId(9002), UiMapId(9001), UiMapId(9002)]
        );
        let (left, last) = zones_left(&data, &reports);
        assert_eq!(left.get(&UiMapId(9001)), Some(&2));
        assert_eq!(left.get(&UiMapId(9002)), Some(&1));
        assert_eq!(last, Some(UiMapId(9002)));
    }

    #[test]
    fn sooner_is_reaching_the_target_then_less_time() {
        let data = model::fixture::thornvale();
        let world = World::new(&data);
        let simulator = Simulator::new(&world, solo(Class::Warrior), TimeModel::default());
        let options = sweep_to(7, Vec::new());
        let sooner = |plan: &Plan, than: &Plan| sooner(&data, plan, than, &options);
        let ended = |level: u8, time: f32, stop: StopReason| {
            let mut state = simulator.start();
            state.main_mut().level = level;
            state.time = time;
            Plan {
                steps: Vec::new(),
                reports: Vec::new(),
                state,
                stop,
                improved_by: None,
            }
        };
        let at = |level: u8, time: f32| ended(level, time, StopReason::TargetLevel);
        assert!(sooner(&at(7, 900.0), &at(7, 1000.0)));
        assert!(!sooner(&at(7, 1000.0), &at(7, 900.0)));
        assert!(sooner(&at(7, 5000.0), &at(6, 900.0)));
        assert!(sooner(&at(6, 5000.0), &at(5, 900.0)));
        assert!(!sooner(&at(5, 900.0), &at(6, 5000.0)));
        // Dungeons alone: done is the goal, whatever the level; then the quicker. The polished
        // route of a Ruins of Lordaeron guide, 2:07 quicker, was never kept.
        let alone = PlanOptions {
            target_level: MAX_LEVEL,
            ..options.clone()
        };
        let sooner = |plan: &Plan, than: &Plan| super::sooner(&data, plan, than, &alone);
        let done = |level: u8, time: f32| ended(level, time, StopReason::DungeonsDone);
        assert!(sooner(&done(18, 900.0), &done(18, 1000.0)));
        assert!(!sooner(&done(18, 1000.0), &done(18, 900.0)));
        assert!(sooner(&done(18, 900.0), &done(19, 1000.0)));
        assert!(sooner(
            &done(17, 5000.0),
            &ended(18, 900.0, StopReason::NothingToDo)
        ));
    }
}

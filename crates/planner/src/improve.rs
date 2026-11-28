//! Improvement pass over a finished route ("trip move" from the design): move single steps and
//! short blocks of steps to other places in the route, and keep any move after which the route
//! reaches the target level sooner.
//!
//! The greedy planner never revisits a choice. This catches what it gets wrong locally, such
//! as walking to the next village and back again for turn-ins that could have been done before
//! leaving. Long moves take an accept back to an earlier visit to its giver, so a quest that
//! was above the character on the first visit is carried instead of fetched later. Every
//! candidate route is replayed in the simulator, so kept moves are valid routes.

use std::collections::BTreeMap;
use std::collections::BTreeSet;

use model::Position;
use model::Profession;
use model::QuestId;
use model::TaxiNodeId;
use sim::Simulator;
use sim::State;
use sim::Step;

use crate::PlanOptions;
use crate::ranks_due;

/// Longest block of consecutive steps moved at once.
const MAX_BLOCK: usize = 3;
/// A move must save at least this many seconds to be kept.
const MIN_GAIN: f32 = 1.0;
/// Past the moved steps, a candidate is dropped as soon as it is this many seconds behind the
/// current route at the same step. Most moves are clearly worse; this keeps them cheap.
const BEHIND_SLACK: f32 = 30.0;
/// Long moves are tried for accepts whose step takes at least this long: the trip to the
/// giver is what they can save.
const LONG_MOVE_SECONDS: f32 = 30.0;
/// Earlier visits to a giver tried per accept, earliest first.
const LONG_MOVE_VISITS: usize = 3;
/// Later steps tried per accept, earliest first. More than earlier visits: around a town, many
/// runs pass the same giver (down a ramp to one quest giver and another) before the one the
/// accept belongs on.
const LONG_MOVE_LATER: usize = 12;

/// Which moves an improvement pass tries.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Moves {
    /// Short moves and long moves.
    All,
    /// Long moves only: cheap enough for a whole 1-60 route, after it was planned and improved
    /// in segments, to reach across the segments' ends.
    Long,
}

/// Improve `steps` (planned from `start`) by moving blocks of up to `MAX_BLOCK` steps by at
/// most `options.improve_window` places, and accepts back to earlier visits to their givers.
/// Runs up to `options.improve_passes` passes, telling `progress` the pass (from 1) and how
/// much of the route it has scanned (0 to 1) as it goes.
pub(crate) fn improve(
    simulator: &Simulator<'_>,
    start: &State,
    steps: Vec<Step>,
    options: &PlanOptions,
    moves: Moves,
    progress: &mut dyn FnMut(u8, f32),
) -> Vec<Step> {
    // The level the planner accepted each quest at: moves may not do its objectives at a
    // lower level when the quest is above the level window there. Accepts may move: a quest
    // accepted early is only carried.
    let before = states_before(simulator, start, &steps);
    let worked_at: BTreeMap<QuestId, u8> = steps
        .iter()
        .zip(&before)
        .filter_map(|(step, state)| match step {
            Step::Accept(id) => Some((*id, state.level)),
            _ => None,
        })
        .collect();
    let unbounded = Bounds {
        best: f32::INFINITY,
        offset: 0,
        region_end: usize::MAX,
        reference: &[],
        must_reach: false,
        worked_at: &worked_at,
    };
    let Some(first) = finish(simulator, start.clone(), &steps, options, &unbounded) else {
        return steps;
    };
    let mut search = Search {
        simulator,
        options,
        // A route that reaches the target must keep reaching it.
        must_reach: before
            .last()
            .is_some_and(|end| end.level >= options.target_level),
        // Training and professions learned by the time the route reaches the target: moves may
        // not push them past it. They give no XP, so the time to the target alone would always
        // prefer that, and the steps after the target are cut.
        errands: Errands::at_target(&before, options.target_level),
        worked_at: &worked_at,
        best: first.time,
        steps,
        before,
    };
    for pass in 1..=options.improve_passes {
        // Short moves take nearly all the time when they run; long moves are reported only
        // when they run alone.
        let short =
            moves == Moves::All && search.short_moves(&mut |scanned| progress(pass, scanned));
        let long = search.long_moves(&mut |scanned| {
            if moves == Moves::Long {
                progress(pass, scanned);
            }
        });
        if !(short || long) {
            break;
        }
    }
    search.steps
}

/// The route being improved, and what every candidate is checked against.
struct Search<'a, 's> {
    simulator: &'a Simulator<'s>,
    options: &'a PlanOptions,
    must_reach: bool,
    errands: Errands,
    worked_at: &'a BTreeMap<QuestId, u8>,
    /// Time to the target of the current route.
    best: f32,
    steps: Vec<Step>,
    /// States before each step of the current route.
    before: Vec<State>,
}

impl Search<'_, '_> {
    /// Keep `moved` (the current route with steps moved; nothing before `changed` differs, and
    /// from `region_end` on the steps are the current route's) if it reaches the target sooner.
    fn attempt(&mut self, moved: Vec<Step>, changed: usize, region_end: usize) -> bool {
        let Some(state) = self.before.get(changed) else {
            return false;
        };
        let bounds = Bounds {
            best: self.best - MIN_GAIN,
            offset: changed,
            region_end,
            reference: &self.before,
            must_reach: self.must_reach,
            worked_at: self.worked_at,
        };
        let Some(done) = finish(
            self.simulator,
            state.clone(),
            &moved[changed..],
            self.options,
            &bounds,
        ) else {
            return false;
        };
        if done.time >= bounds.best || !self.errands.kept(&moved, changed, &done) {
            return false;
        }
        self.steps = moved;
        self.best = done.time;
        // Nothing before `changed` moved: replay from there only.
        self.before.truncate(changed + 1);
        let from = self.before[changed].clone();
        self.before.extend(
            states_before(self.simulator, &from, &self.steps[changed..])
                .into_iter()
                .skip(1),
        );
        // Steps after the target are no longer checked by `finish`: cut them, so the route
        // always replays to the end.
        if cut_after_target(&mut self.steps, &self.before, self.options.target_level) {
            self.before.truncate(self.steps.len() + 1);
        }
        true
    }

    /// Move each step, or block of up to `MAX_BLOCK`, up to `improve_window` places earlier
    /// or later. Returns whether any move was kept.
    fn short_moves(&mut self, report: &mut dyn FnMut(f32)) -> bool {
        let window = self.options.improve_window;
        let mut improved = false;
        let mut from = 0;
        let mut reported = usize::MAX;
        'scan: while from < self.steps.len() {
            reported = scanned(report, reported, from, self.steps.len());
            for len in 1..=MAX_BLOCK.min(self.steps.len() - from) {
                let rest = self.steps.len() - len;
                let lowest = from.saturating_sub(window);
                let highest = (from + window).min(rest);
                for to in lowest..=highest {
                    if to == from {
                        continue;
                    }
                    let mut moved = self.steps.clone();
                    let block: Vec<Step> = moved.drain(from..from + len).collect();
                    moved.splice(to..to, block);
                    if self.attempt(moved, from.min(to), from.max(to) + len) {
                        improved = true;
                        continue 'scan;
                    }
                }
            }
            from += 1;
        }
        improved
    }

    /// Move accepts back to earlier visits to their givers, beyond the reach of short moves:
    /// a quest above the character on the first visit is carried from there instead of
    /// fetched with a trip later. Or later, onto a run that passes the giver anyway. Returns
    /// whether any move was kept.
    fn long_moves(&mut self, report: &mut dyn FnMut(f32)) -> bool {
        let data = self.simulator.world().data;
        let reach = self.options.here_seconds * self.simulator.model().travel.run_speed;
        let mut improved = false;
        let mut index = 0;
        let mut reported = usize::MAX;
        while index < self.steps.len() {
            reported = scanned(report, reported, index, self.steps.len());
            let Step::Accept(id) = self.steps[index] else {
                index += 1;
                continue;
            };
            let took = match (self.before.get(index), self.before.get(index + 1)) {
                (Some(at), Some(after)) => after.time - at.time,
                _ => 0.0,
            };
            let quest = data.quest(id);
            if took < LONG_MOVE_SECONDS || quest.is_none() {
                index += 1;
                continue;
            }
            let givers: Vec<_> = quest
                .into_iter()
                .flat_map(|quest| quest.starts.iter())
                .flat_map(|start| data.endpoint_positions(*start).iter().copied())
                .collect();
            let min_level = quest.map_or(1, |quest| quest.min_level);
            let near = |state: &State| {
                state.level >= min_level
                    && givers.iter().any(|giver| {
                        giver
                            .distance(&state.position)
                            .is_some_and(|distance| distance <= reach)
                    })
            };
            // The first step of each earlier stay near a giver, out of short moves' reach.
            let last = index.saturating_sub(self.options.improve_window + 1);
            let mut visits = Vec::new();
            let mut was_near = false;
            for (at, state) in self.before[..last].iter().enumerate() {
                let is_near = near(state);
                if is_near && !was_near {
                    visits.push(at);
                    if visits.len() == LONG_MOVE_VISITS {
                        break;
                    }
                }
                was_near = is_near;
            }
            // Later: the first steps beyond short moves' reach that start near a giver, or whose
            // run passes one (at most `on_the_way_yards` off it). An accept pulled back onto a
            // detour by an earlier move can go back onto the run that passes its giver.
            let passes = |from: &State, to: &State| {
                from.level >= min_level
                    && givers.iter().any(|giver| {
                        passes_by(
                            self.simulator,
                            from,
                            &to.position,
                            giver,
                            self.options.on_the_way_yards,
                        )
                    })
            };
            let first_later = index + self.options.improve_window + 1;
            let later: Vec<usize> = (first_later..self.steps.len())
                .filter(|&at| {
                    self.before.get(at).is_some_and(|state| {
                        near(state)
                            || self
                                .before
                                .get(at + 1)
                                .is_some_and(|next| passes(state, next))
                    })
                })
                .take(LONG_MOVE_LATER)
                .collect();
            let mut moved_earlier = false;
            for to in visits {
                let mut moved = self.steps.clone();
                let accept = moved.remove(index);
                moved.insert(to, accept);
                if self.attempt(moved, to, index + 1) {
                    improved = true;
                    moved_earlier = true;
                    break;
                }
            }
            if !moved_earlier {
                let mut moved_later = false;
                for to in later {
                    // Before step `to`: one place earlier once the accept is taken out.
                    let mut moved = self.steps.clone();
                    let accept = moved.remove(index);
                    moved.insert(to - 1, accept);
                    if self.attempt(moved, index, to) {
                        improved = true;
                        moved_later = true;
                        break;
                    }
                }
                // The next step has taken this one's place: look at it too.
                if moved_later {
                    continue;
                }
            }
            index += 1;
        }
        improved
    }
}

/// The state before each step, as far as the route replays.
fn states_before(simulator: &Simulator<'_>, start: &State, steps: &[Step]) -> Vec<State> {
    let mut states = Vec::with_capacity(steps.len() + 1);
    let mut state = start.clone();
    states.push(state.clone());
    for step in steps {
        if simulator.step(&mut state, step).is_err() {
            break;
        }
        states.push(state.clone());
    }
    states
}

/// Steps that give no XP but must happen before the target, so moves can't push them past it.
fn is_errand(step: &Step) -> bool {
    matches!(
        step,
        Step::Train(_) | Step::Learn(_) | Step::FlightPath(_) | Step::Abandon(_)
    )
}

/// Errands done at the level-up that reaches the target (training for the new level) stay
/// with the route: the first steps after the target, as long as they are training, learning
/// or getting flight paths.
fn trailing_errands(steps: &[Step]) -> usize {
    steps
        .iter()
        .take_while(|step| matches!(step, Step::Train(_) | Step::Learn(_) | Step::FlightPath(_)))
        .count()
}

/// Drop the steps after the one that reaches `target`, except the training right there.
/// `before` holds the states before each step. Returns whether anything was dropped.
pub(crate) fn cut_after_target(steps: &mut Vec<Step>, before: &[State], target: u8) -> bool {
    let Some(reached) = before.iter().position(|state| state.level >= target) else {
        return false;
    };
    let keep = (reached + trailing_errands(&steps[reached.min(steps.len())..])).min(steps.len());
    let cut = keep < steps.len();
    steps.truncate(keep);
    cut
}

/// What the current route has done by the time it reaches the target level.
struct Errands {
    trained_level: u8,
    professions: BTreeSet<Profession>,
    flights: BTreeSet<TaxiNodeId>,
}

impl Errands {
    fn at_target(before: &[State], target: u8) -> Self {
        before.iter().find(|state| state.level >= target).map_or(
            Self {
                trained_level: 0,
                professions: BTreeSet::new(),
                flights: BTreeSet::new(),
            },
            |state| Self {
                trained_level: state.trained_level,
                professions: state.professions.clone(),
                flights: state.flights.clone(),
            },
        )
    }

    /// Whether a candidate (`moved`, replayed from `offset`) still trains, learns and gets as
    /// many flight paths before the target, and leaves no errand behind it but the training right there.
    fn kept(&self, moved: &[Step], offset: usize, done: &Finished) -> bool {
        let Some(reached) = &done.reached else {
            return true;
        };
        let tail = &moved[(offset + reached.index).min(moved.len())..];
        let left_behind = tail.iter().skip(trailing_errands(tail)).any(is_errand);
        !left_behind
            && reached.trained_level >= self.trained_level
            && reached.professions.is_superset(&self.professions)
            && reached.flights.is_superset(&self.flights)
    }
}

/// A replayed candidate: its time to the target, and where and how it got there.
struct Finished {
    time: f32,
    reached: Option<Reached>,
}

/// The step index (in the replayed steps) at which the target level was reached, with the
/// training, professions and flight paths done by then.
struct Reached {
    index: usize,
    trained_level: u8,
    professions: BTreeSet<Profession>,
    flights: BTreeSet<TaxiNodeId>,
}

/// Limits for replaying a candidate route.
struct Bounds<'a> {
    /// Give up once the time reaches this.
    best: f32,
    /// Index in the route of the first replayed step.
    offset: usize,
    /// Index just past the moved steps; from there on, compare with `reference`.
    region_end: usize,
    /// States before each step of the current route.
    reference: &'a [State],
    /// Reject routes that end below the target level.
    must_reach: bool,
    /// The character level the planner accepted each quest at: its objectives may not be done
    /// at a lower level when the quest is above the level window.
    worked_at: &'a BTreeMap<QuestId, u8>,
}

/// When the route from `state` reaches the target level, or `None` when it is invalid, trains
/// before a new rank, does a quest's objectives too far above the character, or can't beat the
/// bounds.
/// A route that ends below the target is charged the missing XP at the grinding rate.
fn finish(
    simulator: &Simulator<'_>,
    mut state: State,
    steps: &[Step],
    options: &PlanOptions,
    bounds: &Bounds<'_>,
) -> Option<Finished> {
    let mut reached = None;
    for (index, step) in steps.iter().enumerate() {
        if state.level >= options.target_level {
            reached = Some(Reached {
                index,
                trained_level: state.trained_level,
                professions: state.professions.clone(),
                flights: state.flights.clone(),
            });
            break;
        }
        if matches!(step, Step::Train(_)) && ranks_due(options, &state) == 0 {
            return None;
        }
        // Moving a quest's objectives earlier mustn't take them before the character is
        // levelled enough: above the level window, not at a lower level than the planner
        // accepted it at. Accepting early is fine: the quest is carried until then.
        if let Step::Complete(id) = step
            && simulator.world().quest_difficulty(*id)
                > state.level.saturating_add(options.max_levels_above)
            && state.level < bounds.worked_at.get(id).copied().unwrap_or(0)
        {
            return None;
        }
        // A timed quest goes straight to its turn-in: nothing else in between. Abandoning it
        // (when it can't be done in time) ends it too.
        if simulator.timed_active(&state)
            && !matches!(step, Step::Complete(id) | Step::TurnIn(id) | Step::Abandon(id)
                if is_timed(simulator, *id))
        {
            return None;
        }
        simulator.step(&mut state, step).ok()?;
        if state.time >= bounds.best {
            return None;
        }
        let after = bounds.offset + index + 1;
        if after >= bounds.region_end
            && let Some(reference) = bounds.reference.get(after)
            && (state.time > reference.time + BEHIND_SLACK
                // Back on the current route, and not ahead: the rest plays out the same,
                // shifted by the difference, so the move can't win. Respawn timers may differ,
                // which makes this an estimate: it only ever rejects. A move that looks better
                // replays to the end.
                || (state.time > reference.time - MIN_GAIN && rejoined(&state, reference)))
        {
            return None;
        }
    }
    if reached.is_none() && state.level >= options.target_level {
        reached = Some(Reached {
            index: steps.len(),
            trained_level: state.trained_level,
            professions: state.professions.clone(),
            flights: state.flights.clone(),
        });
    }
    if bounds.must_reach && state.level < options.target_level {
        return None;
    }
    let missing = sim::xp::total_to_reach(options.target_level)
        .saturating_sub(sim::xp::total_to_reach(state.level) + u64::from(state.xp));
    let rate = simulator.grind_rate(state.level).max(0.1);
    Some(Finished {
        time: state.time + missing as f32 / rate,
        reached,
    })
}

/// Whether the run from `from` to `to` passes within `yards` of `point`, along the route the
/// simulator takes (out of a mesa by its ramp, say, which a straight line misses). A point
/// further off than the route could reach is ruled out first, without asking for the route.
fn passes_by(
    simulator: &Simulator<'_>,
    from: &State,
    to: &Position,
    point: &Position,
    yards: f32,
) -> bool {
    let (Some(there), Some(on)) = (from.position.distance(point), point.distance(to)) else {
        return false;
    };
    // A route passing within `yards` of the point is at least `there + on - 2 * yards` long, and
    // at most its time at the fastest running there is. Not the straight line: down Camp
    // Narache's ramp to Bloodhoof is 2.6 times as long.
    let Some(seconds) = simulator.travel_time(from, &from.position, to) else {
        return false;
    };
    let travel = simulator.model().travel;
    let fastest =
        travel.run_speed * (1.0 + travel.mount_bonus) * (1.0 + travel.plainsrunning.max_bonus);
    if there + on > seconds * fastest + 2.0 * yards {
        return false;
    }
    let Some(route) = simulator.route(from, to) else {
        return false;
    };
    let mut at = from.position;
    for leg in &route.legs {
        match leg {
            travel::Leg::Run { to } => {
                if crate::offset_along(&at, to, point).is_some_and(|(offset, _)| offset <= yards) {
                    return true;
                }
                at = *to;
            }
            travel::Leg::Fly { .. } => return false,
            travel::Leg::Transport { to, .. } => at = *to,
        }
    }
    false
}

/// Tell `report` how far a scan has got (`at` of `len` steps) when it has moved on a percent
/// since `reported`, the percent last told. Returns the percent told now.
fn scanned(report: &mut dyn FnMut(f32), reported: usize, at: usize, len: usize) -> usize {
    let percent = at * 100 / len.max(1);
    if percent != reported {
        report(at as f32 / len.max(1) as f32);
    }
    percent
}

/// Whether a replayed state is back on the current route: the same place, level, XP, quests,
/// progress, training, professions and flight points, whatever the time. Killed spawns aren't
/// compared (they only matter until they respawn).
fn rejoined(state: &State, reference: &State) -> bool {
    const CLOSE: f32 = 1.0;
    let same_log = state.log.len() == reference.log.len()
        && state.log.iter().zip(&reference.log).all(|(a, b)| {
            a.id == b.id
                && a.progress.len() == b.progress.len()
                && a.progress
                    .iter()
                    .zip(&b.progress)
                    .all(|(a, b)| (a - b).abs() < 1e-3)
        });
    let hearth_wait = |state: &State| (state.hearth_ready_at - state.time).max(0.0);
    state.level == reference.level
        && state.xp == reference.xp
        && state.rested == reference.rested
        && state.position.map == reference.position.map
        && (state.position.x - reference.position.x).abs() < CLOSE
        && (state.position.y - reference.position.y).abs() < CLOSE
        && state.bind == reference.bind
        && (hearth_wait(state) - hearth_wait(reference)).abs() < CLOSE
        && same_log
        && state.completed == reference.completed
        && state.trained_level == reference.trained_level
        && state.professions == reference.professions
        && state.skills == reference.skills
        && state.flights == reference.flights
}

fn is_timed(simulator: &Simulator<'_>, id: model::QuestId) -> bool {
    simulator
        .world()
        .data
        .quest(id)
        .is_some_and(|quest| quest.time_limit.is_some())
}

#[cfg(test)]
mod tests {
    use model::Class;
    use model::MapId;
    use model::Position;
    use model::QuestId;
    use model::Race;
    use sim::Settings;
    use sim::TimeModel;
    use sim::World;
    use travel::FlightAccess;

    use super::*;

    #[test]
    fn does_objectives_within_the_level_window() {
        let data = model::fixture::thornvale();
        let world = World::new(&data);
        let simulator = Simulator::new(
            &world,
            Settings {
                race: Race::Human,
                class: Class::Warrior,
                group_size: 1,
                flights: FlightAccess::None,
                start: Position::new(MapId(0), 400.0, 400.0),
                start_level: 5,
                rested: 0,
                professions: Default::default(),
                materials_on_hand: Default::default(),
            },
            TimeModel::default(),
        );
        let mut start = simulator.start();
        // The Bandit Captain (level 7) after Bandit Trouble.
        start.completed.insert(QuestId(90017));
        let captain = QuestId(90018);
        let finish_with = |steps: &[Step], max_levels_above, planned_at| {
            let worked_at = BTreeMap::from([(captain, planned_at)]);
            let bounds = Bounds {
                best: f32::INFINITY,
                offset: 0,
                region_end: usize::MAX,
                reference: &[],
                must_reach: false,
                worked_at: &worked_at,
            };
            let options = PlanOptions {
                target_level: 10,
                max_levels_above,
                ..PlanOptions::default()
            };
            finish(&simulator, start.clone(), steps, &options, &bounds).map(|done| done.time)
        };
        let doing = [Step::Accept(captain), Step::Complete(captain)];
        assert!(
            finish_with(&doing, 1, 6).is_none(),
            "level 7 at level 5 is 2 above, and the planner waited for level 6"
        );
        assert!(finish_with(&doing, 2, 6).is_some(), "within the window");
        assert!(
            finish_with(&doing, 1, 5).is_some(),
            "the planner did it at 5 too: nothing closer was left"
        );
        assert!(
            finish_with(&[Step::Accept(captain)], 1, 6).is_some(),
            "accepting early is fine: the quest is only carried"
        );
    }

    #[test]
    fn long_moves_take_an_accept_back_to_an_earlier_visit() {
        let data = model::fixture::thornvale();
        let world = World::new(&data);
        let abbey = Position::new(MapId(0), 400.0, 400.0);
        let simulator = Simulator::new(
            &world,
            Settings {
                race: Race::Human,
                class: Class::Warrior,
                group_size: 1,
                flights: FlightAccess::None,
                start: abbey,
                start_level: 3,
                rested: 0,
                professions: Default::default(),
                materials_on_hand: Default::default(),
            },
            TimeModel::default(),
        );
        // Word from Brookmere: Marshal Hale at the abbey sends you to Brookmere. This route
        // went to Brookmere, came back to the abbey for it, and went to Brookmere again.
        let word = QuestId(90015);
        let brookmere = Position::new(MapId(0), 1400.0, 300.0);
        let steps = vec![
            Step::GoTo(Position::new(MapId(0), 410.0, 410.0)),
            Step::GoTo(brookmere),
            Step::Accept(word),
            Step::TurnIn(word),
        ];
        // No short moves at all: only a long move can fix it.
        let options = PlanOptions {
            target_level: 10,
            improve_window: 0,
            ..PlanOptions::default()
        };
        let improved = improve(
            &simulator,
            &simulator.start(),
            steps.clone(),
            &options,
            Moves::All,
            &mut |_, _| {},
        );
        assert_eq!(
            improved,
            [
                Step::Accept(word),
                steps[0].clone(),
                steps[1].clone(),
                Step::TurnIn(word),
            ]
        );
    }

    #[test]
    fn long_moves_take_an_accept_onto_a_later_run_past_its_giver() {
        let data = model::fixture::thornvale();
        let world = World::new(&data);
        let brookmere = Position::new(MapId(0), 1400.0, 300.0);
        let simulator = Simulator::new(
            &world,
            Settings {
                race: Race::Human,
                class: Class::Warrior,
                group_size: 1,
                flights: FlightAccess::None,
                start: brookmere,
                start_level: 3,
                rested: 0,
                professions: Default::default(),
                materials_on_hand: Default::default(),
            },
            TimeModel::default(),
        );
        // Word from Brookmere, from Marshal Hale at the abbey (400, 400): accepted on a detour
        // a thousand yards out of the way, though a later run (north to south through 400, x)
        // goes right past him.
        let word = QuestId(90015);
        let at = |x, y| Step::GoTo(Position::new(MapId(0), x, y));
        let steps = vec![
            at(1400.0, 800.0),
            Step::Accept(word),
            at(1400.0, 900.0),
            at(400.0, 900.0),
            at(400.0, 0.0),
            Step::TurnIn(word),
        ];
        let options = PlanOptions {
            target_level: 10,
            improve_window: 0,
            ..PlanOptions::default()
        };
        let improved = improve(
            &simulator,
            &simulator.start(),
            steps.clone(),
            &options,
            Moves::All,
            &mut |_, _| {},
        );
        assert_eq!(
            improved,
            [
                steps[0].clone(),
                steps[2].clone(),
                steps[3].clone(),
                Step::Accept(word),
                steps[4].clone(),
                Step::TurnIn(word),
            ]
        );
    }

    #[test]
    fn a_later_run_counts_along_its_route_not_a_straight_line() {
        let mut data = model::fixture::thornvale();
        // A mesa around the abbey, left by a ramp whose foot is where Farmer Edda stands
        // (600, 300), as Antur Fallow stands at the foot of Camp Narache's ramp.
        data.enclosures.push(model::Enclosure {
            name: "Abbey mesa".to_owned(),
            zone: model::UiMapId(9001),
            outline: vec![[15.0, 30.0], [25.0, 30.0], [25.0, 50.0], [15.0, 50.0]],
            exits: vec![[30.0, 30.0]],
            exit_seconds: 0.0,
            source: model::Source::Fixture,
            note: String::new(),
        });
        let world = World::new(&data);
        let simulator = Simulator::new(
            &world,
            Settings {
                race: Race::Human,
                class: Class::Warrior,
                group_size: 1,
                flights: FlightAccess::None,
                start: Position::new(MapId(0), 400.0, 400.0),
                start_level: 2,
                rested: 0,
                professions: Default::default(),
                materials_on_hand: Default::default(),
            },
            TimeModel::default(),
        );
        // Pilfered Grain, from Edda, accepted on a trip down the ramp and back up, though the
        // route leaves the mesa past her later: from (400, 480) to just past its far side, at
        // (250, 520). The straight line misses her by hundreds of yards, and the way down the
        // ramp and round is over four times as long, yet goes right by her.
        let grain = QuestId(90003);
        let at = |x, y| Step::GoTo(Position::new(MapId(0), x, y));
        let steps = vec![
            at(420.0, 420.0),
            Step::Accept(grain),
            at(450.0, 450.0),
            at(400.0, 480.0),
            at(250.0, 520.0),
        ];
        let options = PlanOptions {
            target_level: 10,
            improve_window: 0,
            ..PlanOptions::default()
        };
        let improved = improve(
            &simulator,
            &simulator.start(),
            steps.clone(),
            &options,
            Moves::All,
            &mut |_, _| {},
        );
        assert_eq!(
            improved,
            [
                steps[0].clone(),
                steps[2].clone(),
                steps[3].clone(),
                Step::Accept(grain),
                steps[4].clone(),
            ]
        );
    }

    #[test]
    fn moves_a_pointless_trip_out_of_the_way() {
        let data = model::fixture::thornvale();
        let world = World::new(&data);
        let abbey = Position::new(MapId(0), 400.0, 400.0);
        let simulator = Simulator::new(
            &world,
            Settings {
                race: Race::Human,
                class: Class::Warrior,
                group_size: 1,
                flights: FlightAccess::None,
                start: abbey,
                start_level: 1,
                rested: 0,
                professions: Default::default(),
                materials_on_hand: Default::default(),
            },
            TimeModel::default(),
        );
        let q = QuestId;
        // A walk to Brookmere and back in the middle of the abbey's quests.
        let steps = vec![
            Step::Accept(q(90001)),
            Step::GoTo(Position::new(MapId(0), 1400.0, 300.0)),
            Step::TurnIn(q(90001)),
            Step::Accept(q(90002)),
            Step::Complete(q(90002)),
            Step::TurnIn(q(90002)),
        ];
        let options = PlanOptions {
            target_level: 2,
            ..PlanOptions::default()
        };
        let start = simulator.start();
        let time = |steps: &[Step]| {
            let none = BTreeMap::new();
            let unbounded = Bounds {
                best: f32::INFINITY,
                offset: 0,
                region_end: usize::MAX,
                reference: &[],
                must_reach: false,
                worked_at: &none,
            };
            finish(&simulator, start.clone(), steps, &options, &unbounded)
                .expect("valid")
                .time
        };
        let improved = improve(
            &simulator,
            &start,
            steps.clone(),
            &options,
            Moves::All,
            &mut |_, _| {},
        );
        assert!(
            time(&improved) + 200.0 < time(&steps),
            "{improved:?} takes {} vs {}",
            time(&improved),
            time(&steps)
        );
        assert!(
            improved.iter().all(|step| steps.contains(step)),
            "moves, and steps cut after the target, only: {improved:?}"
        );
    }
}

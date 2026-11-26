//! Improvement pass over a finished route ("trip move" from the design): move single steps and
//! short blocks of steps to other places in the route, and keep any move after which the route
//! reaches the target level sooner.
//!
//! The greedy planner never revisits a choice. This catches what it gets wrong locally, such
//! as walking to the next village and back again for turn-ins that could have been done before
//! leaving. Every candidate route is replayed in the simulator, so kept moves are valid routes.

use std::collections::BTreeMap;

use model::QuestId;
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

/// Improve `steps` (planned from `start`) by moving blocks of up to `MAX_BLOCK` steps by at
/// most `options.improve_window` places. Runs up to `options.improve_passes` passes.
pub(crate) fn improve(
    simulator: &Simulator<'_>,
    start: &State,
    mut steps: Vec<Step>,
    options: &PlanOptions,
) -> Vec<Step> {
    let window = options.improve_window;
    // The level each quest was accepted at: moves may not take an accept to a lower level when
    // the quest is above the level window there.
    let accepted_at: BTreeMap<QuestId, u8> = steps
        .iter()
        .zip(states_before(simulator, start, &steps))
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
        accepted_at: &accepted_at,
    };
    let Some(mut best) = finish(simulator, start.clone(), &steps, options, &unbounded) else {
        return steps;
    };
    // A route that reaches the target must keep reaching it.
    let must_reach = states_before(simulator, start, &steps)
        .last()
        .is_some_and(|end| end.level >= options.target_level);
    let mut before = states_before(simulator, start, &steps);
    for _ in 0..options.improve_passes {
        let mut improved = false;
        let mut from = 0;
        'scan: while from < steps.len() {
            for len in 1..=MAX_BLOCK.min(steps.len() - from) {
                let rest = steps.len() - len;
                let lowest = from.saturating_sub(window);
                let highest = (from + window).min(rest);
                for to in lowest..=highest {
                    if to == from {
                        continue;
                    }
                    let mut moved = steps.clone();
                    let block: Vec<Step> = moved.drain(from..from + len).collect();
                    moved.splice(to..to, block);
                    let changed = from.min(to);
                    let Some(state) = before.get(changed) else {
                        continue;
                    };
                    let bounds = Bounds {
                        best: best - MIN_GAIN,
                        offset: changed,
                        region_end: from.max(to) + len,
                        reference: &before,
                        must_reach,
                        accepted_at: &accepted_at,
                    };
                    if let Some(time) = finish(
                        simulator,
                        state.clone(),
                        &moved[changed..],
                        options,
                        &bounds,
                    ) && time < bounds.best
                    {
                        steps = moved;
                        best = time;
                        before = states_before(simulator, start, &steps);
                        improved = true;
                        continue 'scan;
                    }
                }
            }
            from += 1;
        }
        if !improved {
            break;
        }
    }
    steps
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
    /// The character level each quest was accepted at in the planned route.
    accepted_at: &'a BTreeMap<QuestId, u8>,
}

/// When the route from `state` reaches the target level, or `None` when it is invalid, trains
/// before a new rank, accepts a quest too far above the character, or can't beat the bounds. A route that ends below the target is charged
/// the missing XP at the grinding rate.
fn finish(
    simulator: &Simulator<'_>,
    mut state: State,
    steps: &[Step],
    options: &PlanOptions,
    bounds: &Bounds<'_>,
) -> Option<f32> {
    for (index, step) in steps.iter().enumerate() {
        if state.level >= options.target_level {
            break;
        }
        if matches!(step, Step::Train(_)) && ranks_due(options, &state) == 0 {
            return None;
        }
        // Moving an accept earlier mustn't take it before the character is levelled enough:
        // above the level window, not at a lower level than the planner took it.
        if let Step::Accept(id) = step
            && simulator.world().quest_difficulty(*id)
                > state.level.saturating_add(options.max_levels_above)
            && state.level < bounds.accepted_at.get(id).copied().unwrap_or(0)
        {
            return None;
        }
        // A timed quest goes straight to its turn-in: nothing else in between.
        if simulator.timed_active(&state)
            && !matches!(step, Step::Complete(id) | Step::TurnIn(id) if is_timed(simulator, *id))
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
            && state.time > reference.time + BEHIND_SLACK
        {
            return None;
        }
    }
    if bounds.must_reach && state.level < options.target_level {
        return None;
    }
    let missing = sim::xp::total_to_reach(options.target_level)
        .saturating_sub(sim::xp::total_to_reach(state.level) + u64::from(state.xp));
    let rate = simulator.grind_rate(state.level).max(0.1);
    Some(state.time + missing as f32 / rate)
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
    fn keeps_accepts_within_the_level_window() {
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
        let steps = [Step::Accept(QuestId(90018))];
        let finish_with = |max_levels_above, planned_at| {
            let accepted_at = BTreeMap::from([(QuestId(90018), planned_at)]);
            let bounds = Bounds {
                best: f32::INFINITY,
                offset: 0,
                region_end: usize::MAX,
                reference: &[],
                must_reach: false,
                accepted_at: &accepted_at,
            };
            let options = PlanOptions {
                target_level: 10,
                max_levels_above,
                ..PlanOptions::default()
            };
            finish(&simulator, start.clone(), &steps, &options, &bounds)
        };
        assert!(
            finish_with(1, 6).is_none(),
            "level 7 at level 5 is 2 above, and the planner waited for level 6"
        );
        assert!(finish_with(2, 6).is_some(), "within the window");
        assert!(
            finish_with(1, 5).is_some(),
            "the planner took it at 5 too: nothing closer was left"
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
                accepted_at: &none,
            };
            finish(&simulator, start.clone(), steps, &options, &unbounded).expect("valid")
        };
        let improved = improve(&simulator, &start, steps.clone(), &options);
        assert!(
            time(&improved) + 200.0 < time(&steps),
            "{improved:?} takes {} vs {}",
            time(&improved),
            time(&steps)
        );
        assert_eq!(improved.len(), steps.len(), "moves only, nothing dropped");
    }
}

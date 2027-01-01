//! Improvement pass over a finished route ("trip move" from the design): move single steps and
//! short blocks of steps to other places in the route, and keep any move after which the route
//! reaches the target level sooner.
//!
//! The greedy planner never revisits a choice. This catches what it gets wrong locally, such
//! as walking to the next village and back again for turn-ins that could have been done before
//! leaving. Long moves take an accept back to an earlier visit to its giver, so a quest that
//! was above the character on the first visit is carried instead of fetched later. Last, every
//! finished quest is handed in, and every quest picked up, the first time the route stands at
//! its ender or giver (see [`Search::hand_in_early`] and [`Search::pick_up_early`]), even when
//! that saves no time. Before that, visits to zones the route comes back to are rebuilt (see
//! [`rebuild`]): what moves of a few steps can't reach. Every candidate route is replayed in
//! the simulator, so kept moves are valid routes.

use std::collections::BTreeMap;
use std::collections::BTreeSet;

use model::DungeonId;
use model::Position;
use model::QuestId;
use model::TaxiNodeId;
use sim::ActiveQuest;
use sim::MemberState;
use sim::Simulator;
use sim::State;
use sim::Step;
use sim::WorkArea;

use crate::MAX_ABOVE;
use crate::PlanOptions;
use crate::group;

mod rebuild;
mod revisits;

use revisits::Places;
pub use revisits::camp_returns;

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
/// Handing a quest in or picking one up when passing may make the route reach the target at most
/// this much later: not far out of the way.
const PICK_UP_SLACK: f32 = 10.0;
/// A hand-in or pickup moves to where the route stands this close to the ender or giver: right
/// there, not a walk over and back.
const PASSING_YARDS: f32 = 60.0;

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
    improve_segment(simulator, start, steps, options, moves, false, progress)
}

/// [`improve`], for a segment that another follows when `followed`: rebuilding visits then
/// puts no work past the target, where it would be cut and left to the next segment. At the
/// end of the route, work past the target isn't needed.
pub(crate) fn improve_segment(
    simulator: &Simulator<'_>,
    start: &State,
    steps: Vec<Step>,
    options: &PlanOptions,
    moves: Moves,
    followed: bool,
    progress: &mut dyn FnMut(u8, f32),
) -> Vec<Step> {
    // The level the planner accepted each quest at: moves may not do its objectives at a
    // lower level when the quest is above the level window there. Accepts may move: a quest
    // accepted early is only carried.
    let Replayed {
        states: before,
        began,
        areas,
    } = replay(simulator, start, &steps);
    let places = places(simulator, options, &steps, &before, &areas);
    let revisits = places.revisits(&steps);
    let zone_returns = places.zone_returns(&steps);
    let worked_at: BTreeMap<QuestId, u8> = steps
        .iter()
        .zip(&before)
        .filter_map(|(step, state)| match step {
            Step::Accept(id) => Some((*id, group::quest_level(simulator, state, *id))),
            _ => None,
        })
        .collect();
    let runs = runs(simulator, &steps, &before);
    let unbounded = Bounds {
        best: f32::INFINITY,
        offset: 0,
        region_end: usize::MAX,
        shift: 0,
        reference: &[],
        must_reach: false,
        worked_at: &worked_at,
        runs: &runs,
        rejoin: None,
        allowance: 0.0,
    };
    let Some(first) = finish(simulator, start.clone(), &steps, options, &unbounded) else {
        return steps;
    };
    let mut search = Search {
        simulator,
        options,
        followed,
        // A route that reaches the target must keep reaching it.
        must_reach: before
            .last()
            .is_some_and(|end| group::lowest_level(end) >= options.target_level),
        // Training and flight paths got by the time the route reaches the target: moves may
        // not push them past it. They give no XP, so the time to the target alone would always
        // prefer that, and the steps after the target are cut.
        errands: Errands::at_target(&before, options.target_level),
        worked_at: &worked_at,
        runs: &runs,
        best: first.time,
        steps,
        before,
        began,
        areas,
        places,
        revisits,
        zone_returns,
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
    // Visits rebuilt (see `rebuild.rs`): what moves of a few steps can't reach. Then the moves
    // once more, over the steps put back. Reported as one more pass (see [`passes`]): the
    // rebuilding its first half, the moves the second.
    if moves == Moves::All && passes(options) > options.improve_passes {
        let pass = passes(options);
        let rounds = f32::from(options.rebuild_passes);
        let mut rebuilt = false;
        for round in 0..options.rebuild_passes {
            let kept = search.rebuild_visits(&mut |scanned| {
                progress(pass, (f32::from(round) + scanned) / rounds / 2.0);
            });
            if !kept {
                break;
            }
            rebuilt = true;
        }
        if rebuilt {
            search.short_moves(&mut |scanned| progress(pass, 0.5 + scanned / 2.0));
            search.long_moves(&mut |_| {});
        }
    }
    // Hand-ins first: one moved earlier can put its follow-up on offer there.
    search.hand_in_early();
    search.pick_up_early();
    search.steps
}

/// Where the steps of a route ended and worked ([`Places`]), with their zones when returns to
/// zones are weighed ([`PlanOptions::zone_return_seconds`]).
fn places(
    simulator: &Simulator<'_>,
    options: &PlanOptions,
    steps: &[Step],
    before: &[State],
    areas: &[Vec<WorkArea>],
) -> Places {
    let places = Places::new(steps, before, areas);
    if options.zone_return_seconds() > 0.0 {
        places.with_zones(simulator.world().data)
    } else {
        places
    }
}

/// The passes [`improve`] reports with [`Moves::All`]: `improve_passes`, and one more for
/// rebuilding visits when that is on.
pub(crate) fn passes(options: &PlanOptions) -> u8 {
    let rebuilding = options.improve_passes > 0 && options.rebuild_passes > 0;
    options.improve_passes.saturating_add(u8::from(rebuilding))
}

/// The route being improved, and what every candidate is checked against.
struct Search<'a, 's> {
    simulator: &'a Simulator<'s>,
    options: &'a PlanOptions,
    /// Another segment follows this one (see [`improve_segment`]).
    followed: bool,
    must_reach: bool,
    errands: Errands,
    worked_at: &'a BTreeMap<QuestId, u8>,
    runs: &'a BTreeMap<DungeonId, BTreeSet<QuestId>>,
    /// Time to the target of the current route.
    best: f32,
    steps: Vec<Step>,
    /// States before each step of the current route.
    before: Vec<State>,
    /// Where each step of the current route began its work, as far as it replays (see
    /// [`replay`]).
    began: Vec<Position>,
    /// The camps each step of the current route worked, as far as it replays.
    areas: Vec<Vec<WorkArea>>,
    /// Where the current route's steps ended and worked, to count a candidate's returns to
    /// camps with ([`revisits`]).
    places: Places,
    /// The current route's returns to camps it left.
    revisits: usize,
    /// The current route's returns to zones it worked in and left, when weighed
    /// ([`PlanOptions::zone_return_seconds`]).
    zone_returns: usize,
}

impl Search<'_, '_> {
    /// Keep `moved` (the current route with steps moved; nothing before `changed` differs, and
    /// from `region_end` on the steps are the current route's) if it reaches the target sooner.
    fn attempt(&mut self, moved: Vec<Step>, changed: usize, region_end: usize) -> bool {
        self.attempt_within(moved, changed, region_end, None)
    }

    /// [`Search::attempt`], or with `slack`, keep `moved` even when it reaches the target up to
    /// `slack` seconds later.
    fn attempt_within(
        &mut self,
        moved: Vec<Step>,
        changed: usize,
        region_end: usize,
        slack: Option<f32>,
    ) -> bool {
        let Some(time) = self.judge(&moved, changed, region_end, slack) else {
            return false;
        };
        self.keep(moved, changed, time, slack)
    }

    /// The time to the target of `moved`, as [`Search::attempt_within`] judges it, when it
    /// would be kept.
    fn judge(
        &self,
        moved: &[Step],
        changed: usize,
        region_end: usize,
        slack: Option<f32>,
    ) -> Option<f32> {
        let state = self.before.get(changed)?;
        // Each return to a camp the route left counts `revisit_seconds` more: a route
        // coming back fewer times may be that much slower, one coming back more must be
        // that much faster.
        let fewer = self.revisits as f32 - self.places.revisits(moved) as f32;
        // And in the zone sweep, each return to a zone it left.
        let fewer_zones = self.zone_returns as f32 - self.places.zone_returns(moved) as f32;
        let allowance =
            self.options.revisit_seconds * fewer + self.options.zone_return_seconds() * fewer_zones;
        let limit = allowance
            + match slack {
                Some(slack) => self.best + slack,
                None => self.best - MIN_GAIN,
            };
        let bounds = Bounds {
            // Over the limit (by any amount, with slack) is too late.
            best: if slack.is_some() {
                limit + MIN_GAIN
            } else {
                limit
            },
            offset: changed,
            region_end,
            shift: self.steps.len().saturating_sub(moved.len()),
            reference: &self.before,
            must_reach: self.must_reach,
            worked_at: self.worked_at,
            runs: self.runs,
            rejoin: slack.map(|slack| Rejoin {
                slack,
                current: self.best,
            }),
            allowance,
        };
        let done = finish(
            self.simulator,
            state.clone(),
            &moved[changed..],
            self.options,
            &bounds,
        )?;
        let late = match slack {
            Some(_) => done.time > limit,
            None => done.time >= limit,
        };
        (!late && self.errands.kept(moved, changed, &done)).then_some(done.time)
    }

    /// The current route's score: its time to the target, `revisit_seconds` for each return to
    /// a camp it left, and in the zone sweep the weight on each return to a zone.
    fn score(&self) -> f32 {
        self.best
            + self.options.revisit_seconds * self.revisits as f32
            + self.options.zone_return_seconds() * self.zone_returns as f32
    }

    /// Make `moved` the current route, reaching the target in `time`; nothing before `changed`
    /// differs. Kept only when its returns to camps, counted on it as replayed, leave its score
    /// lower by [`MIN_GAIN`], or with `slack`, no more than that higher: [`Search::judge`]
    /// counts them from where the current route's steps ended, which a move can change. Moves
    /// kept on a count that was off once undid each other for ever. Returns whether it was
    /// kept; if not, the route is as before.
    fn keep(&mut self, moved: Vec<Step>, changed: usize, time: f32, slack: Option<f32>) -> bool {
        let score = self.score();
        let steps = std::mem::replace(&mut self.steps, moved);
        let best = std::mem::replace(&mut self.best, time);
        // Nothing before `changed` moved: replay from there only.
        let began_from = changed.min(self.began.len());
        let areas_from = changed.min(self.areas.len());
        let before = self.before.split_off(changed + 1);
        let began = self.began.split_off(began_from);
        let areas = self.areas.split_off(areas_from);
        let from = self.before[changed].clone();
        let replayed = replay(self.simulator, &from, &self.steps[changed..]);
        self.before.extend(replayed.states.into_iter().skip(1));
        self.began.extend(replayed.began);
        self.areas.extend(replayed.areas);
        // Steps after the target are no longer checked by `finish`: cut them, so the route
        // always replays to the end.
        if cut_after_target(&mut self.steps, &self.before, self.options.target_level) {
            self.before.truncate(self.steps.len() + 1);
            self.began.truncate(self.steps.len());
            self.areas.truncate(self.steps.len());
        }
        let places = places(
            self.simulator,
            self.options,
            &self.steps,
            &self.before,
            &self.areas,
        );
        let revisits = places.revisits(&self.steps);
        let zone_returns = places.zone_returns(&self.steps);
        let kept = time
            + self.options.revisit_seconds * revisits as f32
            + self.options.zone_return_seconds() * zone_returns as f32;
        let better = match slack {
            Some(slack) => kept <= score + slack,
            None => kept < score - MIN_GAIN,
        };
        if better {
            self.places = places;
            self.revisits = revisits;
            self.zone_returns = zone_returns;
        } else {
            self.steps = steps;
            self.best = best;
            self.before.truncate(changed + 1);
            self.before.extend(before);
            self.began.truncate(began_from);
            self.began.extend(began);
            self.areas.truncate(areas_from);
            self.areas.extend(areas);
        }
        better
    }

    /// Move the step at `index` back to whichever of `places` (each before that step of the
    /// current route) reaches the target soonest, when it is no more than `slack` later than
    /// now. The first of `places` wins a tie. Returns whether it moved.
    fn move_to_best(&mut self, index: usize, places: &[usize], slack: f32) -> bool {
        let mut best: Option<(f32, usize, Vec<Step>)> = None;
        for &to in places {
            let mut moved = self.steps.clone();
            let step = moved.remove(index);
            moved.insert(to, step);
            if let Some(time) = self.judge(&moved, to, index + 1, Some(slack))
                && best.as_ref().is_none_or(|(fastest, ..)| time < *fastest)
            {
                best = Some((time, to, moved));
            }
        }
        let Some((time, to, moved)) = best else {
            return false;
        };
        self.keep(moved, to, time, Some(slack))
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
                group::highest_level(state) >= min_level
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
                group::highest_level(from) >= min_level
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

    /// A finished quest is handed in the first time the route stands at its ender, as a player
    /// does, rather than kept for a later visit (Dalar's Analysis, held 23 minutes though Dalar
    /// stood a few yards from its giver). Each hand-in goes back to the earliest such stay, of
    /// the first `LONG_MOVE_VISITS`, where everyone who hands it in there has it done, at the
    /// stay's fastest place for it (see [`stay_places`]); it stays
    /// when the route is still valid and reaches the target at most `PICK_UP_SLACK` later.
    /// Returns whether any hand-in moved.
    fn hand_in_early(&mut self) -> bool {
        let data = self.simulator.world().data;
        let reach = PASSING_YARDS;
        let mut moved_any = false;
        let mut index = 0;
        while index < self.steps.len() {
            let Step::TurnIn(id) = self.steps[index] else {
                index += 1;
                continue;
            };
            let (Some(at), Some(after)) = (self.before.get(index), self.before.get(index + 1))
            else {
                break;
            };
            // Who hands it in here.
            let handing: Vec<usize> = (0..after.members.len())
                .filter(|&member| at.members[member].has(id) && !after.members[member].has(id))
                .collect();
            let enders: Vec<Position> = data
                .quest(id)
                .into_iter()
                .flat_map(|quest| quest.ends.iter())
                .flat_map(|end| data.endpoint_positions(*end).iter().copied())
                .collect();
            let at_ender = |state: &State| {
                state.away.is_none()
                    && enders.iter().any(|ender| {
                        ender
                            .distance(&state.position)
                            .is_some_and(|distance| distance <= reach)
                    })
            };
            let ready = |state: &State| {
                handing.iter().all(|&member| {
                    state.members[member].has(id)
                        && self.simulator.is_complete_for(state, member, id)
                })
            };
            let done = |state: &State| at_ender(state) && ready(state);
            let visits = if handing.is_empty() {
                Vec::new()
            } else {
                first_stays(&self.before[..index], done, |to| {
                    !self.before[to..=index].iter().all(at_ender)
                })
            };
            for to in visits {
                let places = stay_places(&self.before, to, index, done, ready);
                if self.move_to_best(index, &places, PICK_UP_SLACK) {
                    moved_any = true;
                    break;
                }
            }
            index += 1;
        }
        moved_any
    }

    /// The player's rule: a quest the route takes anyway is picked up the first time the route
    /// stands at its giver with it on offer, rather than fetched later (The Decrepit Ferry, on
    /// offer when The Dead Fields was handed in at its giver). Each accept goes back to the
    /// earliest such stay, of the first `LONG_MOVE_VISITS`, at its fastest place for it (see
    /// [`stay_places`]), where everyone who takes it there
    /// could already, with room in their quest logs (`sim::simulator::QUEST_LOG_SIZE`) all the way to where
    /// it was; it stays when the route is still valid and reaches the target at most
    /// `PICK_UP_SLACK` later. Returns whether any accept moved.
    fn pick_up_early(&mut self) -> bool {
        let data = self.simulator.world().data;
        let reach = PASSING_YARDS;
        let mut moved_any = false;
        let mut index = 0;
        while index < self.steps.len() {
            let Step::Accept(id) = self.steps[index] else {
                index += 1;
                continue;
            };
            let (Some(at), Some(after)) = (self.before.get(index), self.before.get(index + 1))
            else {
                break;
            };
            // Who takes it here.
            let takers: Vec<usize> = (0..after.members.len())
                .filter(|&member| after.members[member].has(id) && !at.members[member].has(id))
                .collect();
            let givers: Vec<Position> = data
                .quest(id)
                .into_iter()
                .flat_map(|quest| quest.starts.iter())
                .flat_map(|start| data.endpoint_positions(*start).iter().copied())
                .collect();
            let at_giver = |state: &State| {
                state.away.is_none()
                    && givers.iter().any(|giver| {
                        giver
                            .distance(&state.position)
                            .is_some_and(|distance| distance <= reach)
                    })
            };
            let offered = |state: &State| {
                takers
                    .iter()
                    .all(|&member| self.simulator.can_accept_for(state, member, id))
            };
            let on_offer = |state: &State| at_giver(state) && offered(state);
            let room = |state: &State| {
                takers
                    .iter()
                    .all(|&member| state.members[member].log.len() < sim::simulator::QUEST_LOG_SIZE)
            };
            // Not the stay the accept is in already.
            let visits = if takers.is_empty() {
                Vec::new()
            } else {
                first_stays(&self.before[..index], on_offer, |to| {
                    !self.before[to..=index].iter().all(at_giver)
                })
            };
            for to in visits {
                let mut places = stay_places(&self.before, to, index, on_offer, offered);
                places.retain(|&place| self.before[place..=index].iter().all(room));
                if self.move_to_best(index, &places, PICK_UP_SLACK) {
                    moved_any = true;
                    break;
                }
            }
            index += 1;
        }
        moved_any
    }
}

/// Where a step moved back to the stay that starts at `to` (from `index`, later) may go: before
/// any step of the stay (while `here` holds), and before the step that arrives there when
/// `ready` holds before it, so the way in passes the NPC first. Not just the stay's first step:
/// two accepts moved back to Zoram'gar each went first, whichever moved last ahead of the
/// other, and the route went from Marukai on the platform down to Karang Amakkar and back up to
/// Mitsuwa, after flying in past Karang. The first place the route stands there comes first, so
/// it wins a tie (see [`Search::move_to_best`]).
fn stay_places(
    states: &[State],
    to: usize,
    index: usize,
    here: impl Fn(&State) -> bool,
    ready: impl Fn(&State) -> bool,
) -> Vec<usize> {
    let mut places: Vec<usize> = (to..index).take_while(|&at| here(&states[at])).collect();
    if let Some(arrival) = to.checked_sub(1)
        && ready(&states[arrival])
    {
        places.push(arrival);
    }
    places
}

/// The first step of each stay (consecutive states where `here` holds) in `states`, the first
/// `LONG_MOVE_VISITS` of them that `other` allows, earliest first.
fn first_stays(
    states: &[State],
    here: impl Fn(&State) -> bool,
    other: impl Fn(usize) -> bool,
) -> Vec<usize> {
    let mut stays = Vec::new();
    let mut was = false;
    for (at, state) in states.iter().enumerate() {
        let is = here(state);
        if is && !was && other(at) {
            stays.push(at);
            if stays.len() == LONG_MOVE_VISITS {
                break;
            }
        }
        was = is;
    }
    stays
}

/// The state before each step, as far as the route replays.
pub(crate) fn states_before(
    simulator: &Simulator<'_>,
    start: &State,
    steps: &[Step],
) -> Vec<State> {
    replay(simulator, start, steps).states
}

/// A route replayed, as far as it goes ([`replay`]).
pub(crate) struct Replayed {
    /// The state before each step that replayed, and after the last.
    pub(crate) states: Vec<State>,
    /// Where each step began its work ([`sim::StepReport::began`]; where it ended, for one
    /// that began nowhere).
    pub(crate) began: Vec<Position>,
    /// The camps each step worked ([`sim::StepReport::areas`]).
    pub(crate) areas: Vec<Vec<WorkArea>>,
}

/// [`states_before`], with where each step that replayed began its work and the camps it
/// worked.
pub(crate) fn replay(simulator: &Simulator<'_>, start: &State, steps: &[Step]) -> Replayed {
    let mut states = Vec::with_capacity(steps.len() + 1);
    let mut began = Vec::with_capacity(steps.len());
    let mut areas = Vec::with_capacity(steps.len());
    let mut state = start.clone();
    states.push(state.clone());
    for step in steps {
        let Ok(report) = simulator.step(&mut state, step) else {
            break;
        };
        began.push(report.began.unwrap_or(report.position));
        areas.push(report.areas);
        states.push(state.clone());
    }
    Replayed {
        states,
        began,
        areas,
    }
}

/// Steps that give no XP but must happen before the target, so moves can't push them past it.
/// The quests in the log at each dungeon run with objectives done on it.
fn runs(
    simulator: &Simulator<'_>,
    steps: &[Step],
    before: &[State],
) -> BTreeMap<DungeonId, BTreeSet<QuestId>> {
    let world = simulator.world();
    steps
        .iter()
        .zip(before)
        .filter_map(|(step, state)| {
            let Step::Dungeon(id) = step else {
                return None;
            };
            let dungeon = world.data.dungeon(*id)?;
            let quests = group::logged(state)
                .into_iter()
                .filter(|quest| {
                    world.data.quest(*quest).is_some_and(|quest| {
                        quest
                            .objectives
                            .iter()
                            .any(|objective| world.done_inside(dungeon, objective))
                    })
                })
                .collect();
            Some((*id, quests))
        })
        .collect()
}

fn is_errand(step: &Step) -> bool {
    matches!(
        step,
        Step::Train(_) | Step::FlightPath(_) | Step::Abandon(_)
    )
}

/// Drop the steps that moves have left with nothing to do: grinds (`Step::Grind`) once
/// everyone is at their level, kills for a standing (`Step::Earn`) once everyone has it, visits
/// to the Auction House (`Step::Auction`) with nothing to buy, and
/// the way back from an errand alone (`Step::Alone` with a `GoTo` where the group is) once
/// nobody is away: a hearth moved in before it brought the character back. `before` holds the
/// states before each step.
pub(crate) fn drop_idle_steps(simulator: &Simulator<'_>, steps: &mut Vec<Step>, before: &[State]) {
    let mut index = 0;
    steps.retain(|step| {
        let idle = match (step, before.get(index)) {
            (Step::Grind(_, level), Some(state)) => group::lowest_level(state) >= *level,
            (Step::Earn(_, faction), Some(state)) => {
                simulator.short_of_gate(state, *faction).is_none()
            }
            (Step::Auction(_), Some(state)) => simulator.to_buy(state).is_empty(),
            (Step::Alone(_, inner), Some(state)) => match **inner {
                Step::GoTo(to) => {
                    state.away.is_none()
                        && to
                            .distance(&state.position)
                            .is_some_and(|distance| distance <= sim::REJOIN_YARDS)
                }
                _ => false,
            },
            _ => false,
        };
        index += 1;
        !idle
    });
}

/// Errands done at the level-up that reaches the target (training for the new level) stay
/// with the route: the first steps after the target, as long as they are training, learning
/// or getting flight paths.
pub(crate) fn trailing_errands(steps: &[Step]) -> usize {
    steps
        .iter()
        .take_while(|step| matches!(step, Step::Train(_) | Step::FlightPath(_)))
        .count()
}

/// Drop the steps after the one that reaches `target`, except the training right there and
/// the way back of an errand alone the target came on: a route never ends with someone away,
/// where nothing but their own steps or a hearth could follow (a druid's hand-in in Darnassus
/// reached 50 alone, the 40-50 segment was cut there, and the 50-60 one found nothing to do).
/// `before` holds the states before each step. Returns whether anything was dropped.
pub(crate) fn cut_after_target(steps: &mut Vec<Step>, before: &[State], target: u8) -> bool {
    let Some(reached) = before
        .iter()
        .position(|state| group::lowest_level(state) >= target)
    else {
        return false;
    };
    let mut keep =
        (reached + trailing_errands(&steps[reached.min(steps.len())..])).min(steps.len());
    while keep < steps.len() && before.get(keep).is_some_and(|state| state.away.is_some()) {
        keep += 1;
    }
    let cut = keep < steps.len();
    steps.truncate(keep);
    cut
}

/// What each character has done by some point: trained, learned, flight paths got.
#[derive(Debug, Clone)]
struct Done {
    trained_level: u8,
    flights: BTreeSet<TaxiNodeId>,
}

impl Done {
    fn of(state: &State) -> Vec<Self> {
        state
            .members
            .iter()
            .map(|character| Self {
                trained_level: character.trained_level,
                flights: character.flights.clone(),
            })
            .collect()
    }

    /// Whether this has done at least what `then` had.
    fn covers(&self, then: &Self) -> bool {
        self.trained_level >= then.trained_level && self.flights.is_superset(&then.flights)
    }
}

/// What the current route has done by the time it reaches the target level, for each
/// character (nothing when it doesn't reach it).
struct Errands(Vec<Done>);

impl Errands {
    fn at_target(before: &[State], target: u8) -> Self {
        Self(
            before
                .iter()
                .find(|state| group::lowest_level(state) >= target)
                .map_or_else(Vec::new, Done::of),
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
            && self
                .0
                .iter()
                .zip(&reached.done)
                .all(|(then, now)| now.covers(then))
    }
}

/// A replayed candidate: its time to the target, and where and how it got there.
struct Finished {
    time: f32,
    reached: Option<Reached>,
}

/// The step index (in the replayed steps) at which the target level was reached, with the
/// training and flight paths each character had done by then.
struct Reached {
    index: usize,
    done: Vec<Done>,
}

/// Limits for replaying a candidate route.
struct Bounds<'a> {
    /// Give up once the time reaches this.
    best: f32,
    /// Index in the route of the first replayed step.
    offset: usize,
    /// Index just past the moved steps; from there on, compare with `reference`.
    region_end: usize,
    /// How many steps fewer the replayed route has than the current one (a rebuild drops
    /// hearths), all before `region_end`: past it, step `i` of the replay is step
    /// `i + shift` of the current route.
    shift: usize,
    /// States before each step of the current route.
    reference: &'a [State],
    /// Reject routes that end below the target level.
    must_reach: bool,
    /// The character level the planner accepted each quest at: its objectives may not be done
    /// at a lower level when the quest is above the level window.
    worked_at: &'a BTreeMap<QuestId, u8>,
    /// The quests in the log for each dungeon run, with objectives done on it: a move may not
    /// leave one out (the run would miss it, and its hand-in may come after the target).
    runs: &'a BTreeMap<DungeonId, BTreeSet<QuestId>>,
    /// For moves that needn't save time: a replay back on the current route at most this many
    /// seconds behind it is done, the rest playing out the same, shifted. `None` for moves that
    /// must be faster, which a replay back on the route can't be.
    rejoin: Option<Rejoin>,
    /// How much later than the current route the replay may be for its fewer returns to
    /// camps ([`PlanOptions::revisit_seconds`]; less than nothing for more): added to the
    /// cut-offs against `reference`.
    allowance: f32,
}

/// See [`Bounds::rejoin`].
#[derive(Debug, Clone, Copy)]
struct Rejoin {
    slack: f32,
    /// The current route's time to the target.
    current: f32,
}

/// When the route from `state` reaches the target level, or `None` when it is invalid, trains
/// before a new rank, does a quest's objectives too far above the character, can't beat the
/// bounds, or ends with someone away alone.
/// A route that ends below the target is charged the missing XP at the grinding rate.
///
/// The target counts once everyone is together again: reached on an errand alone, it waits
/// for the way back. A move once took a druid's two hand-ins in Darnassus, alone, to the end
/// of the 40-50 segment, past its way back (then dropped as idle); the route reached 50 with
/// the druid away and was kept, and the 50-60 segment, where only the druid's own steps or a
/// hearth could run, found nothing to do.
fn finish(
    simulator: &Simulator<'_>,
    mut state: State,
    steps: &[Step],
    options: &PlanOptions,
    bounds: &Bounds<'_>,
) -> Option<Finished> {
    let mut reached = None;
    for (index, step) in steps.iter().enumerate() {
        if group::lowest_level(&state) >= options.target_level && state.away.is_none() {
            reached = Some(Reached {
                index,
                done: Done::of(&state),
            });
            break;
        }
        if let Step::Train(npc) = step
            && !group::trains_someone_due(simulator, options, &state, *npc, &[])
        {
            return None;
        }
        // Moving a quest's objectives earlier mustn't take them before the character is
        // levelled enough: above the level window, not at a lower level than the planner
        // accepted it at, and never past [`MAX_ABOVE`]. Accepting early is fine: the quest is
        // carried until then. (An accept moved earlier lowers the level it was accepted at for
        // the next pass: without the cap, A Donation of Silk, level 60, was worked at 50.)
        if let Step::Complete(id) = step {
            let level = group::quest_level(simulator, &state, *id);
            let difficulty = simulator.world().quest_difficulty(*id);
            if difficulty > level.saturating_add(MAX_ABOVE)
                || (difficulty > level.saturating_add(options.max_above())
                    && level < bounds.worked_at.get(id).copied().unwrap_or(0))
            {
                return None;
            }
            // A group quest, never before everyone is at its level.
            if group::elite_above(simulator, options, &state, *id) {
                return None;
            }
        }
        if let Step::Dungeon(id) = step
            && let Some(quests) = bounds.runs.get(id)
        {
            let logged = group::logged(&state);
            if !quests.iter().all(|quest| logged.contains(quest)) {
                return None;
            }
        }
        // A timed quest goes straight to its turn-in: nothing else in between. Abandoning it
        // (when it can't be done in time) ends it too.
        if simulator.timed_active(&state)
            && !matches!(step, Step::Complete(id) | Step::TurnIn(id) | Step::Abandon(id)
                if is_timed(simulator, *id))
        {
            return None;
        }
        let latest = latest_hand_in(&state, step);
        simulator.step(&mut state, step).ok()?;
        if state.time >= bounds.best || latest.is_some_and(|latest| state.time > latest) {
            return None;
        }
        let after = bounds.offset + index + 1;
        if after >= bounds.region_end
            && let Some(reference) = bounds.reference.get(after + bounds.shift)
        {
            if state.time > reference.time + BEHIND_SLACK + bounds.allowance {
                return None;
            }
            match bounds.rejoin {
                // Back on the current route, and not ahead: the rest plays out the same,
                // shifted by the difference, so the move can't win. Respawn timers may differ,
                // which makes this an estimate: it only ever rejects. A move that looks better
                // replays to the end.
                None => {
                    if state.time > reference.time + bounds.allowance - MIN_GAIN
                        && rejoined(&state, reference, false)
                    {
                        return None;
                    }
                }
                // A move that needn't save time is done once back on the route within the
                // slack. The quests in the log may be in another order: an accept moved.
                Some(rejoin) => {
                    if rejoined(&state, reference, true) {
                        let within = reference.time + rejoin.slack + bounds.allowance;
                        return (state.time <= within).then_some(Finished {
                            time: rejoin.current + (state.time - reference.time),
                            reached: None,
                        });
                    }
                }
            }
        }
    }
    // Nothing could follow a route left with someone away but their steps or a hearth.
    if state.away.is_some() {
        return None;
    }
    if reached.is_none() && group::lowest_level(&state) >= options.target_level {
        reached = Some(Reached {
            index: steps.len(),
            done: Done::of(&state),
        });
    }
    if bounds.must_reach && group::lowest_level(&state) < options.target_level {
        return None;
    }
    // Everyone grinds the rest together: as long as the one furthest behind takes.
    let grinding = state
        .members
        .iter()
        .map(|character| {
            let missing = sim::xp::total_to_reach(options.target_level)
                .saturating_sub(sim::xp::total_to_reach(character.level) + u64::from(character.xp));
            missing as f32 / simulator.grind_rate(character.level).max(0.1)
        })
        .fold(0.0, f32::max);
    Some(Finished {
        time: state.time + grinding,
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
            travel::Leg::Transport { to, .. } | travel::Leg::Teleport { to, .. } => at = *to,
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

/// A log's quests, by id when `any_order`.
fn in_order(log: &[ActiveQuest], any_order: bool) -> Vec<&ActiveQuest> {
    let mut quests: Vec<&ActiveQuest> = log.iter().collect();
    if any_order {
        quests.sort_by_key(|quest| quest.id);
    }
    quests
}

/// Whether a replayed state is back on the current route: the same place, and for everyone the
/// same level, XP, quests, progress, training and flight points, whatever the time.
/// With `any_order`, the quests in the logs may be in another order. Killed spawns aren't
/// compared (they only matter until they respawn).
fn rejoined(state: &State, reference: &State, any_order: bool) -> bool {
    const CLOSE: f32 = 1.0;
    let hearth_wait =
        |state: &State, character: &MemberState| (character.hearth_ready_at - state.time).max(0.0);
    // What spoils has as long left in both.
    let spoils_alike = |character: &MemberState, other: &MemberState| {
        character.spoiling.len() == other.spoiling.len()
            && character.spoiling.iter().all(|(id, spoiling)| {
                other.spoiling.get(id).is_some_and(|other| {
                    let left = spoiling.ends() - state.time;
                    (left - (other.ends() - reference.time)).abs() < CLOSE
                })
            })
    };
    let same = |character: &MemberState, other: &MemberState| {
        let same_log = character.log.len() == other.log.len()
            && in_order(&character.log, any_order)
                .iter()
                .zip(in_order(&other.log, any_order))
                .all(|(a, b)| {
                    a.id == b.id
                        && a.progress.len() == b.progress.len()
                        && a.progress
                            .iter()
                            .zip(&b.progress)
                            .all(|(a, b)| (a - b).abs() < 1e-3)
                });
        character.level == other.level
            && character.xp == other.xp
            && character.rested == other.rested
            && character.bind == other.bind
            && (hearth_wait(state, character) - hearth_wait(reference, other)).abs() < CLOSE
            && same_log
            && character.completed == other.completed
            && character.trained_level == other.trained_level
            && character.flights == other.flights
            && spoils_alike(character, other)
    };
    state.away.map(|away| away.member) == reference.away.map(|away| away.member)
        && state.position.map == reference.position.map
        && (state.position.x - reference.position.x).abs() < CLOSE
        && (state.position.y - reference.position.y).abs() < CLOSE
        && state.members.len() == reference.members.len()
        && state
            .members
            .iter()
            .zip(&reference.members)
            .all(|(character, other)| same(character, other))
}

/// For a hand-in of something that spoils ([`sim::Spoiling`]) after other steps since it was
/// looted: the latest it may be. None when it goes straight there, which may take all its time.
fn latest_hand_in(state: &State, step: &Step) -> Option<f32> {
    let Step::TurnIn(id) = step.inner() else {
        return None;
    };
    state
        .members
        .iter()
        .filter_map(|character| character.spoiling.get(id))
        .filter(|spoiling| state.time > spoiling.noted)
        .map(sim::Spoiling::latest)
        .min_by(f32::total_cmp)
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
    use sim::Member;
    use sim::Settings;
    use sim::TimeModel;
    use sim::World;
    use travel::FlightAccess;

    use super::*;

    /// Fresh from the Reef's gland spoils ten minutes after it is looted: a move that puts
    /// something before its hand-in may use half of them.
    #[test]
    fn nothing_long_moves_between_looting_what_spoils_and_handing_it_in() {
        let data = model::fixture::thornvale();
        let world = World::new(&data);
        let simulator = Simulator::new(
            &world,
            Settings::solo(
                Member {
                    race: Race::Human,
                    class: Class::Rogue,
                    flights: FlightAccess::None,
                    start_level: 22,
                    rested: 0,
                },
                Position::new(MapId(0), 6000.0, 2000.0),
            ),
            TimeModel::default(),
        );
        let fresh = QuestId(90051);
        let start = simulator
            .run(&[Step::Accept(fresh)])
            .expect("taken where they start")
            .0;
        let options = PlanOptions {
            target_level: 60,
            ..PlanOptions::default()
        };
        let allowed = |steps: &[Step]| {
            let bounds = Bounds {
                best: f32::INFINITY,
                offset: 0,
                region_end: usize::MAX,
                shift: 0,
                reference: &[],
                must_reach: false,
                worked_at: &BTreeMap::new(),
                runs: &BTreeMap::new(),
                rejoin: None,
                allowance: 0.0,
            };
            finish(&simulator, start.clone(), steps, &options, &bounds).is_some()
        };
        let straight = [Step::Complete(fresh), Step::TurnIn(fresh)];
        assert!(allowed(&straight));
        // Off along the coast with the gland: back in time, with too little to spare.
        let between = [
            Step::Complete(fresh),
            Step::GoTo(Position::new(MapId(0), 7700.0, 2900.0)),
            Step::TurnIn(fresh),
        ];
        assert!(
            simulator.run_from(start.clone(), &between).is_ok(),
            "possible"
        );
        assert!(!allowed(&between));
        let beside = [
            Step::Complete(fresh),
            Step::GoTo(Position::new(MapId(0), 6770.0, 2870.0)),
            Step::TurnIn(fresh),
        ];
        assert!(allowed(&beside));
    }

    #[test]
    fn does_objectives_within_the_level_window() {
        let data = model::fixture::thornvale();
        let world = World::new(&data);
        let simulator = Simulator::new(
            &world,
            Settings::solo(
                Member {
                    race: Race::Human,
                    class: Class::Warrior,
                    flights: FlightAccess::None,
                    start_level: 5,
                    rested: 0,
                },
                Position::new(MapId(0), 400.0, 400.0),
            ),
            TimeModel::default(),
        );
        let mut start = simulator.start();
        // The Bandit Captain (level 7) after Bandit Trouble.
        start.main_mut().completed.insert(QuestId(90017));
        let captain = QuestId(90018);
        let finish_with = |steps: &[Step], max_levels_above, planned_at| {
            let worked_at = BTreeMap::from([(captain, planned_at)]);
            let bounds = Bounds {
                best: f32::INFINITY,
                offset: 0,
                region_end: usize::MAX,
                shift: 0,
                reference: &[],
                must_reach: false,
                worked_at: &worked_at,
                runs: &BTreeMap::new(),
                rejoin: None,
                allowance: 0.0,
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

    /// The player: "hard cap +2". However the passes before moved its accept, nothing is worked
    /// more than 2 levels above.
    #[test]
    fn never_does_objectives_more_than_two_above() {
        let mut data = model::fixture::thornvale();
        // Bandit Captain Vex made level 8: The Bandit Captain is 3 above a level 5 character.
        let vex = data
            .npcs
            .get_mut(&model::NpcId(90125))
            .expect("Bandit Captain Vex");
        vex.level.min = 8;
        vex.level.max = 8;
        let world = World::new(&data);
        let simulator = Simulator::new(
            &world,
            Settings::solo(
                Member {
                    race: Race::Human,
                    class: Class::Warrior,
                    flights: FlightAccess::None,
                    start_level: 5,
                    rested: 0,
                },
                Position::new(MapId(0), 400.0, 400.0),
            ),
            TimeModel::default(),
        );
        let mut start = simulator.start();
        start.main_mut().completed.insert(QuestId(90017));
        let captain = QuestId(90018);
        assert_eq!(world.quest_difficulty(captain), 8);
        let finish_with = |steps: &[Step], max_levels_above| {
            // Accepted at 5 by an earlier pass.
            let worked_at = BTreeMap::from([(captain, 5)]);
            let bounds = Bounds {
                best: f32::INFINITY,
                offset: 0,
                region_end: usize::MAX,
                shift: 0,
                reference: &[],
                must_reach: false,
                worked_at: &worked_at,
                runs: &BTreeMap::new(),
                rejoin: None,
                allowance: 0.0,
            };
            let options = PlanOptions {
                target_level: 10,
                max_levels_above,
                ..PlanOptions::default()
            };
            finish(&simulator, start.clone(), steps, &options, &bounds).map(|done| done.time)
        };
        let doing = [Step::Accept(captain), Step::Complete(captain)];
        assert!(finish_with(&doing, 0).is_none());
        assert!(finish_with(&doing, 4).is_none(), "4 above asked for: 2");
        assert!(finish_with(&[Step::Accept(captain)], 0).is_some());
    }

    #[test]
    fn the_target_counts_once_everyone_is_back() -> testresult::TestResult {
        let data = model::fixture::thornvale();
        let world = World::new(&data);
        let abbey = Position::new(MapId(0), 400.0, 400.0);
        let member = |class, start_level| Member {
            race: Race::Human,
            class,
            flights: FlightAccess::None,
            start_level,
            rested: 0,
        };
        let settings = Settings {
            members: sim::Members::new(vec![member(Class::Warrior, 6), member(Class::Mage, 5)])?,
            start: abbey,
            dungeon_runs: Default::default(),
            auction_house: Default::default(),
        };
        let simulator = Simulator::new(&world, settings, TimeModel::default());
        // The mage's Shipment to Highport, handed in alone by teleport, brings it to 6: the
        // target, reached far from where the warrior waits.
        let mut start = simulator.start();
        start.members[1].xp = sim::xp::to_next_level(5).ok_or("no level 6")? - 1;
        start.members[1].log.push(sim::ActiveQuest {
            id: QuestId(90014),
            progress: Vec::new(),
            accepted_at: 0.0,
            finished: false,
            found: false,
        });
        let options = PlanOptions {
            target_level: 6,
            ..PlanOptions::default()
        };
        let finish_with = |steps: &[Step]| {
            let bounds = Bounds {
                best: f32::INFINITY,
                offset: 0,
                region_end: usize::MAX,
                shift: 0,
                reference: &[],
                must_reach: false,
                worked_at: &BTreeMap::new(),
                runs: &BTreeMap::new(),
                rejoin: None,
                allowance: 0.0,
            };
            finish(&simulator, start.clone(), steps, &options, &bounds)
        };
        let handed_in = Step::Alone(1, Box::new(Step::TurnIn(QuestId(90014))));
        let back = Step::Alone(1, Box::new(Step::GoTo(abbey)));
        assert!(
            finish_with(std::slice::from_ref(&handed_in)).is_none(),
            "a route can't end with the mage away"
        );
        let done = finish_with(&[handed_in.clone(), back.clone()]).ok_or("with the way back")?;
        let reached = done.reached.ok_or("reaches 6")?;
        assert_eq!(reached.index, 2, "once the mage is back");
        let (together, _) = simulator
            .run_from(start.clone(), &[handed_in, back])
            .map_err(|error| format!("{error:?}"))?;
        assert_eq!(done.time, together.time, "the way back counts");
        Ok(())
    }

    #[test]
    fn long_moves_take_an_accept_back_to_an_earlier_visit() {
        let data = model::fixture::thornvale();
        let world = World::new(&data);
        let abbey = Position::new(MapId(0), 400.0, 400.0);
        let simulator = Simulator::new(
            &world,
            Settings::solo(
                Member {
                    race: Race::Human,
                    class: Class::Warrior,
                    flights: FlightAccess::None,
                    start_level: 3,
                    rested: 0,
                },
                abbey,
            ),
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
            Settings::solo(
                Member {
                    race: Race::Human,
                    class: Class::Warrior,
                    flights: FlightAccess::None,
                    start_level: 3,
                    rested: 0,
                },
                brookmere,
            ),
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
    fn a_quest_is_picked_up_the_first_time_its_giver_is_passed() {
        let data = model::fixture::thornvale();
        let world = World::new(&data);
        let abbey = Position::new(MapId(0), 400.0, 400.0);
        let simulator = Simulator::new(
            &world,
            Settings::solo(
                Member {
                    race: Race::Human,
                    class: Class::Warrior,
                    flights: FlightAccess::None,
                    start_level: 3,
                    rested: 0,
                },
                abbey,
            ),
            TimeModel::default(),
        );
        // Word from Brookmere, from Marshal Hale at the abbey, is on offer from the start, but
        // the route takes it only after a walk out and back. Taking it at the start saves no
        // time, yet the player would: it is picked up there.
        let word = QuestId(90015);
        let at = |x, y| Step::GoTo(Position::new(MapId(0), x, y));
        let steps = vec![
            at(400.0, 900.0),
            at(400.0, 400.0),
            Step::Accept(word),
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
                Step::Accept(word),
                steps[0].clone(),
                steps[1].clone(),
                Step::TurnIn(word),
            ]
        );
    }

    #[test]
    fn a_quest_picked_up_when_passing_goes_where_the_walk_is_shortest() {
        let data = model::fixture::thornvale();
        let world = World::new(&data);
        let simulator = Simulator::new(
            &world,
            Settings::solo(
                Member {
                    race: Race::Human,
                    class: Class::Warrior,
                    flights: FlightAccess::None,
                    start_level: 3,
                    rested: 0,
                },
                Position::new(MapId(0), 400.0, 400.0),
            ),
            TimeModel::default(),
        );
        let mut start = simulator.start();
        start.position = Position::new(MapId(0), 400.0, 1000.0);
        // From the south, the way in passes Marshal Hale (400, 400) and stops 50 yards past
        // him, then goes on north. Word from Brookmere, taken from him on a later visit, goes
        // back to the first: on the way in, not 50 yards back after arriving and out again
        // (as Karang Amakkar, passed coming up from Zoram'gar's flight master, came after
        // Marukai on the platform).
        let word = QuestId(90015);
        let at = |x, y| Step::GoTo(Position::new(MapId(0), x, y));
        let steps = vec![
            at(400.0, 350.0),
            at(400.0, 0.0),
            at(400.0, 400.0),
            Step::Accept(word),
            Step::TurnIn(word),
        ];
        let options = PlanOptions {
            target_level: 10,
            improve_window: 0,
            ..PlanOptions::default()
        };
        let improved = improve(
            &simulator,
            &start,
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
                steps[2].clone(),
                Step::TurnIn(word),
            ]
        );
    }

    #[test]
    fn a_finished_quest_is_handed_in_the_first_time_its_ender_is_passed() {
        let data = model::fixture::thornvale();
        let world = World::new(&data);
        let simulator = Simulator::new(
            &world,
            Settings::solo(
                Member {
                    race: Race::Human,
                    class: Class::Warrior,
                    flights: FlightAccess::None,
                    start_level: 3,
                    rested: 0,
                },
                Position::new(MapId(0), 400.0, 400.0),
            ),
            TimeModel::default(),
        );
        // Word from Brookmere goes to Magistrate Corwin in Brookmere (1400, 300). The route
        // passes him, walks on and comes back to hand it in: it is handed in the first time.
        let word = QuestId(90015);
        let at = |x, y| Step::GoTo(Position::new(MapId(0), x, y));
        let steps = vec![
            Step::Accept(word),
            at(1400.0, 300.0),
            at(1400.0, 800.0),
            at(1400.0, 300.0),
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
                Step::Accept(word),
                steps[1].clone(),
                Step::TurnIn(word),
                steps[2].clone(),
                steps[3].clone(),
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
            Settings::solo(
                Member {
                    race: Race::Human,
                    class: Class::Warrior,
                    flights: FlightAccess::None,
                    start_level: 2,
                    rested: 0,
                },
                Position::new(MapId(0), 400.0, 400.0),
            ),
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
            Settings::solo(
                Member {
                    race: Race::Human,
                    class: Class::Warrior,
                    flights: FlightAccess::None,
                    start_level: 1,
                    rested: 0,
                },
                abbey,
            ),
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
                shift: 0,
                reference: &[],
                must_reach: false,
                worked_at: &none,
                runs: &BTreeMap::new(),
                rejoin: None,
                allowance: 0.0,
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

    #[test]
    fn a_route_a_step_shorter_is_compared_step_for_step() -> testresult::TestResult {
        let data = model::fixture::thornvale();
        let world = World::new(&data);
        // A new character's hearthstone is set to where it starts: Brookmere's inn.
        let brookmere = Position::new(MapId(0), 1400.0, 300.0);
        let simulator = Simulator::new(
            &world,
            Settings::solo(
                Member {
                    race: Race::Human,
                    class: Class::Warrior,
                    flights: FlightAccess::None,
                    start_level: 1,
                    rested: 0,
                },
                brookmere,
            ),
            TimeModel::default(),
        );
        let q = QuestId;
        // A hearth to where the character stands, then the walk to the abbey's quests.
        let steps = vec![
            Step::Hearth,
            Step::Accept(q(90001)),
            Step::TurnIn(q(90001)),
            Step::Accept(q(90002)),
            Step::Complete(q(90002)),
            Step::TurnIn(q(90002)),
        ];
        let options = PlanOptions {
            target_level: 10,
            ..PlanOptions::default()
        };
        let start = simulator.start();
        let Replayed {
            states: before,
            began,
            areas,
        } = replay(&simulator, &start, &steps);
        let places = Places::new(&steps, &before, &areas);
        let revisits = places.revisits(&steps);
        let worked_at = BTreeMap::new();
        let runs = BTreeMap::new();
        let unbounded = Bounds {
            best: f32::INFINITY,
            offset: 0,
            region_end: usize::MAX,
            shift: 0,
            reference: &[],
            must_reach: false,
            worked_at: &worked_at,
            runs: &runs,
            rejoin: None,
            allowance: 0.0,
        };
        let best = finish(&simulator, start.clone(), &steps, &options, &unbounded)
            .ok_or("the route replays")?
            .time;
        let search = Search {
            simulator: &simulator,
            options: &options,
            followed: false,
            must_reach: false,
            errands: Errands::at_target(&before, options.target_level),
            worked_at: &worked_at,
            runs: &runs,
            best,
            steps: steps.clone(),
            before,
            began,
            areas,
            places,
            revisits,
            zone_returns: 0,
        };
        // Without the hearth (as a rebuild drops one), every step comes a hearth sooner. Each
        // is compared with the same step of the current route, not the one before it, which
        // the walk to the abbey would leave far behind.
        let moved = steps[1..].to_vec();
        let time = search.judge(&moved, 0, 0, None);
        assert!(time.is_some_and(|time| time < best), "{time:?} vs {best}");
        Ok(())
    }
}

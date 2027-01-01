//! Rebuilding visits: a large neighbourhood search over a finished route (see
//! docs/planner.md#rebuilding-visits).
//!
//! Moves change a step or a few at a time, so a trip back to a zone for work left there stays:
//! taking any one of its quests elsewhere still leaves the others needing the trip, and the
//! route is no faster. A rebuild takes every quest worked on one visit out of the route at once
//! (the "destroy" of a large neighbourhood search), puts each step back where it adds the least
//! travel (the "repair", by cheapest insertion), and keeps the new route when the simulator
//! says it reaches the target sooner. The travel added is only an estimate, from where the
//! steps before end to where the steps after begin; the replay decides.

use std::collections::BTreeMap;
use std::collections::BTreeSet;

use model::Position;
use model::Quest;
use model::QuestId;
use model::UiMapId;
use sim::MemberState;
use sim::State;
use sim::Step;
use sim::WorkArea;
use sim::simulator::QUEST_LOG_SIZE;
use sim::simulator::StepError;
use sim::xp::MAX_LEVEL;
use sim::xp::total_to_reach;

use super::Search;
use super::is_timed;
use super::revisits::CAMP_YARDS;
use super::revisits::LEAVE_YARDS;
use crate::HUB_YARDS;
use crate::MAX_ABOVE;
use crate::group;
use crate::travel_cost;

/// A step goes back only next to a step that ends in the zone it ends in, or within this many
/// yards of it (across a border), or where its visit was: with the route's other work there.
const NEAR_YARDS: f32 = 500.0;

/// A step of the route being rebuilt.
#[derive(Debug, Clone)]
struct Node {
    step: Step,
    /// Where the step ends, and in which zone.
    end: Position,
    zone: Option<UiMapId>,
    /// Where its work begins: the trip from the step before goes there, not to `end` (a
    /// quest's work can end camps away from where it began).
    start: Position,
    /// The state before this step in the current route, as an index into its states; for a
    /// step put back, the one before the step it went in front of. Its level, mount and flight
    /// paths judge travel and levels there.
    at: usize,
    /// Put back by the rebuild, not kept where the route had it.
    put_back: bool,
    /// For a step put back: the XP each character gained on it in the current route.
    gained: Vec<u64>,
}

/// What a rebuild works out once from the current route, to put each quest back by.
struct Repair {
    /// How many of the current route's states before each have someone's quest log full.
    full: Vec<usize>,
    /// The XP each character gained on each step of the current route, `members` to a step.
    gains: Vec<u64>,
    members: usize,
    /// The total XP each level starts at, from level 1.
    thresholds: Vec<u64>,
    /// For a taken quest: the step of the current route its hand-in must come before. The
    /// first accept that needs it, or that needs a taken quest needing it (down a chain: a
    /// quest put back late would leave its follow-up no place between).
    due: BTreeMap<QuestId, usize>,
    /// For a taken quest with no objectives step of its own: the step of the current route
    /// after which its work was done (another quest's kills, or ones on the way). It is
    /// accepted before that step and handed in after it.
    done_by: BTreeMap<QuestId, usize>,
    /// The quests taken out.
    taken: BTreeSet<QuestId>,
}

impl Repair {
    /// The level a character with `total` XP is at.
    fn level_of(&self, total: u64) -> u8 {
        let reached = self.thresholds.partition_point(|&start| start <= total);
        u8::try_from(reached)
            .unwrap_or(MAX_LEVEL)
            .clamp(1, MAX_LEVEL)
    }
}

/// A character's XP since level 1.
fn total_xp(character: &MemberState) -> u64 {
    total_to_reach(character.level) + u64::from(character.xp)
}

/// A run of consecutive steps that end in one zone, or a visit to a town or a camp (see
/// [`Search::town_visits`] and [`Search::camp_visits`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Visit {
    zone: UiMapId,
    /// The visit's steps in the current route, `start..end`.
    start: usize,
    end: usize,
}

/// The quest a step works on: its accept, its objectives or its hand-in, everyone together.
fn quest_step(step: &Step) -> Option<QuestId> {
    match step {
        Step::Accept(id) | Step::Complete(id) | Step::TurnIn(id) => Some(*id),
        _ => None,
    }
}

/// Whether `step` does anything with quest `id`, alone or together.
fn mentions(step: &Step, id: QuestId) -> bool {
    matches!(step.inner(), Step::Accept(quest) | Step::Complete(quest) | Step::TurnIn(quest)
        | Step::Abandon(quest) if *quest == id)
}

/// Whether `quest` needs `id` turned in first.
fn needs(quest: &Quest, id: QuestId) -> bool {
    quest.prerequisites.all_of.contains(&id) || quest.prerequisites.any_of.contains(&id)
}

impl Search<'_, '_> {
    /// One pass over the visits worth rebuilding (see [`Search::visits`]), earliest first,
    /// telling `report` how much of it is done (0 to 1). Returns whether any rebuild was kept.
    pub(super) fn rebuild_visits(&mut self, report: &mut dyn FnMut(f32)) -> bool {
        let mut improved = false;
        let mut visits = self.visits();
        // Counted again after each kept rebuild, but reported against the first count.
        let total = visits.len().max(1);
        let mut number = 0;
        while let Some(visit) = visits.get(number).copied() {
            report(number.min(total) as f32 / total as f32);
            if self.rebuild(visit) {
                improved = true;
                // The route changed: count its visits again, and go on with the next one.
                visits = self.visits();
            }
            number += 1;
        }
        improved
    }

    /// The visits worth rebuilding: runs of consecutive steps that end in one zone, with quest
    /// work, in a zone the route works in on more than one such run; and visits to a town or a
    /// camp the route comes back to ([`Search::town_visits`], [`Search::camp_visits`]). Earliest
    /// first.
    fn visits(&self) -> Vec<Visit> {
        let data = self.simulator.world().data;
        let reached = self.reached().unwrap_or(self.steps.len());
        let mut visits: Vec<Visit> = Vec::new();
        for index in 0..reached {
            let Some(after) = self.before.get(index + 1) else {
                break;
            };
            let Some(zone) = travel_cost::zone(data, &after.position) else {
                continue;
            };
            match visits.last_mut() {
                Some(last) if last.zone == zone && last.end == index => last.end = index + 1,
                _ => visits.push(Visit {
                    zone,
                    start: index,
                    end: index + 1,
                }),
            }
        }
        visits.retain(|visit| {
            self.steps[visit.start..visit.end]
                .iter()
                .any(|step| quest_step(step).is_some())
        });
        let mut count: BTreeMap<UiMapId, usize> = BTreeMap::new();
        for visit in &visits {
            *count.entry(visit.zone).or_default() += 1;
        }
        visits.retain(|visit| count.get(&visit.zone).is_some_and(|&there| there > 1));
        let towns = if self.options.rebuild_towns {
            self.town_visits(reached)
        } else {
            Vec::new()
        };
        let camps = if self.options.rebuild_camps {
            self.camp_visits(reached)
        } else {
            Vec::new()
        };
        for visit in towns.into_iter().chain(camps) {
            if !visits.contains(&visit) {
                visits.push(visit);
            }
        }
        visits.sort_by_key(|visit| (visit.start, visit.end));
        visits
    }

    /// Visits to a town the route comes back to: runs of consecutive accepts and hand-ins, each
    /// ending within [`HUB_YARDS`] of where the run's first ends, where another such run ends a
    /// step within `HUB_YARDS` of one of these, with the route gone (a step ended more than
    /// [`LEAVE_YARDS`] away) in between. Before `reached`. Rebuilding one takes out what it
    /// hands in and takes, and the repair can put that into the other visit: RestedXP's guides
    /// take and hand in what there is at a town in one visit, and come back once the work
    /// around it is done; a route that walks back for one hand-in, or out for one quest, makes
    /// the trip each time.
    fn town_visits(&self, reached: usize) -> Vec<Visit> {
        let data = self.simulator.world().data;
        let end = |index: usize| self.before[index + 1].position;
        let near =
            |a: &Position, b: &Position| a.distance(b).is_some_and(|yards| yards <= HUB_YARDS);
        let mut runs: Vec<(usize, usize)> = Vec::new();
        for index in 0..reached.min(self.before.len().saturating_sub(1)) {
            if !matches!(self.steps[index], Step::Accept(_) | Step::TurnIn(_)) {
                continue;
            }
            match runs.last_mut() {
                Some((start, last)) if *last == index && near(&end(*start), &end(index)) => {
                    *last = index + 1;
                }
                _ => runs.push((index, index + 1)),
            }
        }
        // Whether the route stands at `first`'s town again on `second`, a later run, after
        // leaving it.
        let back = |first: (usize, usize), second: (usize, usize)| {
            let anchor = end(first.0);
            (first.0..first.1).any(|at| (second.0..second.1).any(|then| near(&end(at), &end(then))))
                && (first.1..second.0).any(|between| {
                    end(between)
                        .distance(&anchor)
                        .is_none_or(|yards| yards > LEAVE_YARDS)
                })
        };
        runs.iter()
            .enumerate()
            .filter(|&(number, &run)| {
                runs[..number].iter().any(|&before| back(before, run))
                    || runs[number + 1..].iter().any(|&after| back(run, after))
            })
            .filter_map(|(_, &(start, last))| {
                Some(Visit {
                    zone: travel_cost::zone(data, &end(start))?,
                    start,
                    end: last,
                })
            })
            .collect()
    }

    /// Visits to a camp the route comes back to: runs of consecutive objectives steps, each
    /// working within [`CAMP_YARDS`] of a camp the run works, where another such run works
    /// within `CAMP_YARDS` of one of its camps, with the route gone (a step ended more than
    /// [`LEAVE_YARDS`] away) in between: the returns [`super::revisits`] counts. Before
    /// `reached`. Moving a quest's work to the other visit alone leaves its hand-in, and the walk
    /// for it, behind; a rebuild moves both. Stoley's Shipment lies in the Southsea Pirates'
    /// camp: it was fetched and handed in first, then the route went back for their hats.
    fn camp_visits(&self, reached: usize) -> Vec<Visit> {
        let data = self.simulator.world().data;
        let end = |index: usize| self.before[index + 1].position;
        let near = |a: &[WorkArea], b: &[WorkArea]| {
            a.iter().any(|a| {
                b.iter().any(|b| {
                    a.center
                        .distance(&b.center)
                        .is_some_and(|yards| yards <= CAMP_YARDS)
                })
            })
        };
        let mut runs: Vec<(usize, usize, Vec<WorkArea>)> = Vec::new();
        for index in 0..reached.min(self.before.len().saturating_sub(1)) {
            let Some(areas) = self.areas.get(index).filter(|areas| !areas.is_empty()) else {
                continue;
            };
            if !matches!(self.steps[index], Step::Complete(_)) {
                continue;
            }
            match runs.last_mut() {
                Some((_, last, camps)) if *last == index && near(camps, areas) => {
                    *last = index + 1;
                    camps.extend_from_slice(areas);
                }
                _ => runs.push((index, index + 1, areas.clone())),
            }
        }
        // Whether the route works at one of `first`'s camps again on `second`, a later run,
        // after leaving it.
        let back = |first: &(usize, usize, Vec<WorkArea>),
                    second: &(usize, usize, Vec<WorkArea>)| {
            first.2.iter().any(|camp| {
                near(std::slice::from_ref(camp), &second.2)
                    && (first.1 - 1..second.0).any(|between| {
                        end(between)
                            .distance(&camp.center)
                            .is_none_or(|yards| yards > LEAVE_YARDS)
                    })
            })
        };
        runs.iter()
            .enumerate()
            .filter(|&(number, run)| {
                runs[..number].iter().any(|before| back(before, run))
                    || runs[number + 1..].iter().any(|after| back(run, after))
            })
            .filter_map(|(_, &(start, last, _))| {
                Some(Visit {
                    zone: travel_cost::zone(data, &end(start))?,
                    start,
                    end: last,
                })
            })
            .collect()
    }

    /// The state of the current route at which it reaches the target, as an index into its
    /// states: the steps from there on don't count (see [`super::finish`]).
    fn reached(&self) -> Option<usize> {
        self.before
            .iter()
            .take(self.steps.len() + 1)
            .position(|state| {
                group::lowest_level(state) >= self.options.target_level && state.away.is_none()
            })
    }

    /// The quests worked on `visit` that can be taken out and put back, in the order the route
    /// first has them, each with the places of all its steps in the route. Not quests done
    /// alone or abandoned, timed quests, quests done in a dungeon run, or a quest's steps
    /// offered only while another is in the log ([`Quest::parent`]).
    fn movable(&self, visit: Visit) -> Vec<(QuestId, Vec<usize>)> {
        let data = self.simulator.world().data;
        let mut worked: Vec<QuestId> = Vec::new();
        for step in &self.steps[visit.start..visit.end] {
            if let Some(id) = quest_step(step)
                && !worked.contains(&id)
            {
                worked.push(id);
            }
        }
        let mut quests: Vec<(QuestId, Vec<usize>)> = worked
            .into_iter()
            .filter_map(|id| {
                let quest = data.quest(id)?;
                if quest.parent.is_some()
                    || is_timed(self.simulator, id)
                    || self.runs.values().any(|run| run.contains(&id))
                {
                    return None;
                }
                let mut places = Vec::new();
                for (index, step) in self.steps.iter().enumerate() {
                    if quest_step(step) == Some(id) {
                        places.push(index);
                    } else if mentions(step, id) {
                        return None;
                    }
                }
                Some((id, places))
            })
            .collect();
        quests.sort_by_key(|(_, places)| places.first().copied());
        quests
    }

    /// Take the quests worked on `visit` out of the route, put them back one by one (see
    /// [`Search::put_back`]), and keep the new route when it reaches the target sooner.
    fn rebuild(&mut self, visit: Visit) -> bool {
        // Only over a route that replays to its end: every step has a state after it.
        if self.before.len() <= self.steps.len() {
            return false;
        }
        let quests = self.movable(visit);
        if quests.is_empty() {
            return false;
        }
        let taken: BTreeSet<QuestId> = quests.iter().map(|(id, _)| *id).collect();
        let repair = self.repair(&quests, &taken);
        let mut nodes = self.nodes_without(&taken);
        for (id, places) in &quests {
            if !self.put_back(&mut nodes, *id, places, visit, &repair) {
                return false;
            }
        }
        let mut moved: Vec<Step> = nodes.into_iter().map(|node| node.step).collect();
        let changed = moved
            .iter()
            .zip(&self.steps)
            .take_while(|(new, old)| new == old)
            .count();
        if changed == moved.len() {
            return false;
        }
        let same_end = moved
            .iter()
            .rev()
            .zip(self.steps.iter().rev())
            .take_while(|(new, old)| new == old)
            .count();
        let rebuilt_to = moved.len() - same_end;
        self.drop_early_hearths(&mut moved, changed, rebuilt_to, &repair.taken);
        // Replayed to the end, without the moves' shortcut past the steps that changed (a
        // candidate behind the current route there is dropped). A rebuild moves XP and levels,
        // which play out over the rest of the route: of the rebuilds that shortcut dropped over
        // three 1-60s, one in eleven reached the target sooner after all.
        let Some(time) = self.judge(&moved, changed, usize::MAX, None) else {
            return false;
        };
        self.keep(moved, changed, time, None)
    }

    /// The route's steps but those of the `taken` quests, each with where it ends.
    fn nodes_without(&self, taken: &BTreeSet<QuestId>) -> Vec<Node> {
        let data = self.simulator.world().data;
        let mut nodes: Vec<Node> = Vec::with_capacity(self.steps.len());
        for (index, step) in self.steps.iter().enumerate() {
            if quest_step(step).is_some_and(|id| taken.contains(&id)) {
                continue;
            }
            let end = self.before[index + 1].position;
            nodes.push(Node {
                step: step.clone(),
                end,
                zone: travel_cost::zone(data, &end),
                start: self.began.get(index).copied().unwrap_or(end),
                at: index,
                put_back: false,
                gained: Vec::new(),
            });
        }
        nodes
    }

    /// What putting `quests` (all `taken`) back goes by: see [`Repair`].
    fn repair(&self, quests: &[(QuestId, Vec<usize>)], taken: &BTreeSet<QuestId>) -> Repair {
        let data = self.simulator.world().data;
        let mut full = Vec::with_capacity(self.before.len() + 1);
        full.push(0);
        for state in &self.before {
            let is_full = state
                .members
                .iter()
                .any(|character| character.log.len() >= QUEST_LOG_SIZE);
            full.push(full.last().copied().unwrap_or(0) + usize::from(is_full));
        }
        let members = self.before[0].members.len();
        let mut gains = Vec::with_capacity(self.steps.len() * members);
        for index in 0..self.steps.len() {
            for member in 0..members {
                gains.push(
                    total_xp(&self.before[index + 1].members[member])
                        .saturating_sub(total_xp(&self.before[index].members[member])),
                );
            }
        }
        let thresholds = (1..=MAX_LEVEL).map(total_to_reach).collect();
        let mut due: BTreeMap<QuestId, usize> = BTreeMap::new();
        for (index, step) in self.steps.iter().enumerate() {
            let Step::Accept(other) = step else {
                continue;
            };
            let Some(other) = data
                .quest(*other)
                .filter(|other| !taken.contains(&other.id))
            else {
                continue;
            };
            for id in taken {
                if needs(other, *id) {
                    let at = due.entry(*id).or_insert(index);
                    *at = (*at).min(index);
                }
            }
        }
        // Down the chains among the taken quests.
        loop {
            let mut moved = false;
            for id in taken {
                for other in taken {
                    let Some(&later) = due.get(other) else {
                        continue;
                    };
                    if data.quest(*other).is_some_and(|other| needs(other, *id))
                        && due.get(id).is_none_or(|&at| later < at)
                    {
                        due.insert(*id, later);
                        moved = true;
                    }
                }
            }
            if !moved {
                break;
            }
        }
        let mut done_by = BTreeMap::new();
        for (id, places) in quests {
            let has = |kind: fn(QuestId) -> Step| {
                places
                    .iter()
                    .find(|&&at| self.steps[at] == kind(*id))
                    .copied()
            };
            if has(Step::Complete).is_some() {
                continue;
            }
            let (Some(accept), Some(turn_in)) = (has(Step::Accept), has(Step::TurnIn)) else {
                continue;
            };
            let holders: Vec<usize> = (0..members)
                .filter(|&member| self.before[turn_in].members[member].has(*id))
                .collect();
            let done = |state: &State| {
                holders
                    .iter()
                    .all(|&member| self.simulator.is_complete_for(state, member, *id))
            };
            if let Some(at) = (accept + 1..turn_in).find(|&at| done(&self.before[at + 1])) {
                done_by.insert(*id, at);
            }
        }
        Repair {
            full,
            gains,
            members,
            thresholds,
            due,
            done_by,
            taken: taken.clone(),
        }
    }

    /// Drop the hearths the rebuilt route (`moved`, the same as the current one before
    /// `changed` and from `rebuilt_to` on) would take before the hearthstone is ready: taking
    /// work out between two hearths brings the second one sooner. The route walks instead. Up
    /// to the first hearth past the rebuilt part that is ready: the ones after it are as far
    /// apart as before.
    fn drop_early_hearths(
        &self,
        moved: &mut Vec<Step>,
        changed: usize,
        rebuilt_to: usize,
        taken: &BTreeSet<QuestId>,
    ) {
        // Taking work out shortens the route by about what its steps took: a hearth that had
        // that long to spare can't come too soon. Rebuilding keeps the hearths in order: replay
        // up to the last one that might.
        let shrink: f32 = self
            .steps
            .iter()
            .enumerate()
            .filter(|(_, step)| quest_step(step).is_some_and(|id| taken.contains(&id)))
            .map(|(index, _)| self.before[index + 1].time - self.before[index].time)
            .sum();
        let tight: Vec<bool> = self
            .steps
            .iter()
            .enumerate()
            .skip(changed)
            .filter(|(_, step)| **step == Step::Hearth)
            .map(|(index, _)| {
                let state = &self.before[index];
                let ready_at = state
                    .members
                    .iter()
                    .map(|character| character.hearth_ready_at)
                    .fold(f32::NEG_INFINITY, f32::max);
                state.time - ready_at < shrink
            })
            .collect();
        let Some(last_tight) = tight.iter().rposition(|&tight| tight) else {
            return;
        };
        let Some(mut state) = self.before.get(changed).cloned() else {
            return;
        };
        let mut index = changed;
        let mut hearths = 0;
        while index < moved.len() && hearths <= last_tight {
            let hearth = moved[index] == Step::Hearth;
            match self.simulator.step(&mut state, &moved[index]) {
                Ok(_) => {
                    if hearth && index >= rebuilt_to {
                        break;
                    }
                    index += 1;
                }
                Err(StepError::HearthOnCooldown(_)) => {
                    moved.remove(index);
                }
                Err(_) => break,
            }
            if hearth {
                hearths += 1;
            }
        }
    }

    /// Put quest `id`'s steps (at `places` in the current route, in order) back into `nodes`,
    /// in the same order: each into a gap between two steps that end near where it ends, or
    /// into the gap `visit` left. Of all such ways, the one adding the least travel (each
    /// step's detour from the gap, added up). Steps keep to what the route allows: the accept
    /// after the hand-ins it needs, at the quest's level and with room in the log, the
    /// objectives within the level window, and the hand-in before the accepts that need it.
    /// Levels are the current route's, with the XP of the quests put back already where they
    /// are now and this one's taken out. A step that brings XP goes no later past a step that
    /// needs it, and when another segment follows, nothing goes past where the route reaches the
    /// target. Returns false when a step has nowhere to go.
    fn put_back(
        &self,
        nodes: &mut Vec<Node>,
        id: QuestId,
        places: &[usize],
        visit: Visit,
        repair: &Repair,
    ) -> bool {
        let data = self.simulator.world().data;
        let Some(quest) = data.quest(id) else {
            return false;
        };
        let count = nodes.len();
        let last_state = self.steps.len();
        let state_at = |gap: usize| &self.before[nodes.get(gap).map_or(last_state, |node| node.at)];
        // Where the visit was: before the first step kept from after it.
        let junction = nodes
            .iter()
            .position(|node| !node.put_back && node.at >= visit.start)
            .unwrap_or(count);
        // The first step kept from the current route at or after its step `index`.
        let kept_from = |index: usize| {
            nodes
                .iter()
                .position(|node| !node.put_back && node.at >= index)
                .unwrap_or(count)
        };
        // Where the step that did a quest's work without a step of its own is now, when it is.
        let done_by = repair.done_by.get(&id).and_then(|&index| {
            if quest_step(&self.steps[index]).is_some_and(|other| repair.taken.contains(&other)) {
                nodes
                    .iter()
                    .position(|node| node.put_back && node.step == self.steps[index])
            } else {
                nodes
                    .iter()
                    .position(|node| !node.put_back && node.at == index)
            }
        });
        let earliest = self.earliest_accept(nodes, quest);
        // The hand-in comes before any accept that needs it, down the chain.
        let mut latest = nodes
            .iter()
            .position(|node| {
                matches!(&node.step, Step::Accept(other)
                    if data.quest(*other).is_some_and(|other| needs(other, id)))
            })
            .unwrap_or(count);
        if let Some(&due) = repair.due.get(&id) {
            latest = latest.min(kept_from(due));
        }
        // Accepted before the step that does its work, and handed in after it.
        let accept_by = done_by.unwrap_or(count);
        let hand_in_from = done_by.map_or(0, |at| at + 1);
        // Where another segment follows, only before the route reaches the target: a step put
        // after that is cut, and the next segment would have to come back for it.
        let counted = match self.reached() {
            Some(at) if self.followed => kept_from(at),
            _ => count + 1,
        };
        // Room in everyone's log at every state from `from` to `to`.
        let room = |from: usize, to: usize| repair.full[to + 1] == repair.full[from];
        let members = repair.members;
        // The XP the quests put back already, and this one, gained before each state of the
        // current route, `members` to a state: the route has it elsewhere now. The quests not put
        // back yet count where the current route has them.
        let moved_quests: BTreeSet<QuestId> = nodes
            .iter()
            .filter(|node| node.put_back)
            .filter_map(|node| quest_step(&node.step))
            .collect();
        let states = self.before.len();
        let mut others = vec![0u64; states * members];
        let mut own = vec![0u64; states * members];
        for (index, step) in self.steps.iter().enumerate() {
            let here = quest_step(step);
            let other = here.is_some_and(|quest| moved_quests.contains(&quest));
            let mine = here == Some(id);
            for member in 0..members {
                let gained = repair.gains[index * members + member];
                let (from, to) = (index * members + member, (index + 1) * members + member);
                others[to] = others[from] + if other { gained } else { 0 };
                own[to] = own[from] + if mine { gained } else { 0 };
            }
        }
        // The XP the steps put back give, before each gap, `members` to a gap.
        let mut placed = vec![0u64; (count + 1) * members];
        for (gap, node) in nodes.iter().enumerate() {
            for member in 0..members {
                placed[(gap + 1) * members + member] =
                    placed[gap * members + member] + node.gained.get(member).copied().unwrap_or(0);
            }
        }
        // Each character's XP at each gap in the route as it is now, with this quest where the
        // current route has it, `members` to a gap.
        let mut totals = Vec::with_capacity((count + 1) * members);
        for gap in 0..=count {
            let state_index = nodes.get(gap).map_or(last_state, |node| node.at);
            for (member, character) in self.before[state_index].members.iter().enumerate() {
                totals.push(
                    (total_xp(character) + placed[gap * members + member])
                        .saturating_sub(others[state_index * members + member]),
                );
            }
        }
        // Each character's level at a gap, without this quest.
        let levels_at = |gap: usize| -> Vec<u8> {
            let state_index = nodes.get(gap).map_or(last_state, |node| node.at);
            (0..members)
                .map(|member| {
                    repair.level_of(
                        totals[gap * members + member]
                            .saturating_sub(own[state_index * members + member]),
                    )
                })
                .collect()
        };
        // Whether the step at `gap` still has the level it needs with `loss` XP less: an accept
        // its quest's minimum, objectives the level window (as moves keep to), training a level
        // reached.
        let fits = |gap: usize, loss: &[u64]| -> bool {
            let node = &nodes[gap];
            let level = |member: usize| {
                repair.level_of(
                    totals[gap * members + member]
                        .saturating_sub(loss.get(member).copied().unwrap_or(0)),
                )
            };
            match &node.step {
                Step::Accept(other) => data.quest(*other).is_none_or(|other| {
                    (0..members).all(|member| level(member) >= other.min_level)
                }),
                // A group quest, only with everyone at its level.
                Step::Complete(other) if group::group_quest(self.simulator, *other) => {
                    let need = group::elite_level(self.simulator, self.options, *other);
                    (0..members).all(|member| level(member) >= need)
                }
                Step::Complete(other) => {
                    let difficulty = self.simulator.world().quest_difficulty(*other);
                    let need = self.worked_at.get(other).map_or(0, |&worked| {
                        difficulty
                            .saturating_sub(self.options.max_above())
                            .min(worked)
                    });
                    let need = need.max(difficulty.saturating_sub(MAX_ABOVE));
                    (0..members).any(|member| level(member) >= need)
                }
                Step::Train(_) => {
                    let state = &self.before[node.at];
                    (0..members).any(|member| level(member) >= state.members[member].level)
                }
                _ => true,
            }
        };
        let nothing = vec![0u64; members];
        // Travel from the step before each gap to where the step after it begins, as the
        // route has it.
        let mut through: Vec<Option<Option<f32>>> = vec![None; count + 1];
        // For each step, the least added travel with it in each gap and the steps before it
        // in that gap or earlier ones, and the gap the step before went in.
        let mut totals: Vec<Vec<f32>> = Vec::with_capacity(places.len());
        let mut came_from: Vec<Vec<usize>> = Vec::with_capacity(places.len());
        let start = self.before[0].position;
        let start_zone = travel_cost::zone(data, &start);
        for (number, &index) in places.iter().enumerate() {
            let step = &self.steps[index];
            let end = self.before[index + 1].position;
            let begins = self.began.get(index).copied().unwrap_or(end);
            let zone = travel_cost::zone(data, &end);
            // Where the quest's step before this one ends: in the same gap, this one goes on
            // from there.
            let after = number
                .checked_sub(1)
                .map(|previous| self.before[places[previous] + 1].position);
            // The XP it brings, and the first gap that had it in the current route: put later,
            // the steps between go without it, so none of them may need it.
            let gain = &repair.gains[index * members..(index + 1) * members];
            let brings = gain.iter().any(|&xp| xp > 0);
            let had_from = nodes
                .iter()
                .position(|node| node.at > index)
                .unwrap_or(count);
            // Where the step was: in front of the first step kept from after it. It may
            // always go back there, with nothing left near it: Halikor's Hoof, handed in
            // at Orgrimmar with two quests taken out with it, had no step left there and
            // went back at the start, its kill with it.
            let was = kept_from(index + 1);
            let mut needed_between = false;
            let near = |position: &Position, there: Option<UiMapId>| {
                (zone.is_some() && there == zone)
                    || position
                        .distance(&end)
                        .is_some_and(|distance| distance <= NEAR_YARDS)
            };
            // The least total of the steps before, all in gaps before this one.
            let mut earlier_best = f32::INFINITY;
            let mut earlier_gap = 0;
            let mut total = vec![f32::INFINITY; count + 1];
            let mut from = vec![0; count + 1];
            for gap in 0..=count {
                if brings
                    && !needed_between
                    && gap > had_from
                    && fits(gap - 1, &nothing)
                    && !fits(gap - 1, gain)
                {
                    needed_between = true;
                }
                if number == 0 {
                    earlier_best = 0.0;
                    earlier_gap = gap;
                } else if let Some(previous) = gap.checked_sub(1)
                    && totals[number - 1][previous] < earlier_best
                {
                    earlier_best = totals[number - 1][previous];
                    earlier_gap = previous;
                }
                // The steps before with the one before this in this gap too.
                let same = match number.checked_sub(1) {
                    Some(previous) => totals[previous][gap],
                    None => f32::INFINITY,
                };
                if !earlier_best.is_finite() && !same.is_finite() {
                    continue;
                }
                let (previous, previous_zone) = match gap.checked_sub(1) {
                    Some(previous) => (nodes[previous].end, nodes[previous].zone),
                    None => (start, start_zone),
                };
                let next = nodes.get(gap);
                if needed_between || gap >= counted {
                    continue;
                }
                if gap != junction
                    && gap != was
                    && !near(&previous, previous_zone)
                    && !next.is_some_and(|node| near(&node.end, node.zone))
                {
                    continue;
                }
                let state = state_at(gap);
                if state.away.is_some() || self.simulator.timed_active(state) {
                    continue;
                }
                let state_index = next.map_or(last_state, |node| node.at);
                let allowed = match step {
                    Step::Accept(_) => {
                        gap >= earliest
                            && gap <= accept_by
                            && levels_at(gap).into_iter().min().unwrap_or(1) >= quest.min_level
                            && (state_index >= index || room(state_index, index))
                    }
                    // A group quest, only with everyone at its level.
                    Step::Complete(_) if group::group_quest(self.simulator, id) => {
                        levels_at(gap).into_iter().min().unwrap_or(1)
                            >= group::elite_level(self.simulator, self.options, id)
                    }
                    Step::Complete(_) => {
                        let level = levels_at(gap).into_iter().max().unwrap_or(1);
                        let difficulty = self.simulator.world().quest_difficulty(id);
                        difficulty <= level.saturating_add(MAX_ABOVE)
                            && (difficulty <= level.saturating_add(self.options.max_above())
                                || level >= self.worked_at.get(&id).copied().unwrap_or(0))
                    }
                    Step::TurnIn(_) => {
                        gap <= latest
                            && gap >= hand_in_from
                            && (state_index <= index + 1 || room(index + 1, state_index))
                    }
                    _ => false,
                };
                if !allowed {
                    continue;
                }
                let travel =
                    |from: &Position, to: &Position| self.simulator.travel_time(state, from, to);
                // Where the step after the gap begins: the trip there is what changes. A hearth
                // goes from anywhere: nothing to come back to.
                let next_begins = next
                    .filter(|node| node.step != Step::Hearth)
                    .map(|node| node.start);
                // From the step before the gap, to where this one begins, and on from where it
                // ends to where the step after begins, less the way between those two.
                if earlier_best.is_finite()
                    && let Some(there) = travel(&previous, &begins)
                {
                    let back = match next_begins {
                        Some(next_begins) => {
                            let direct = *through[gap]
                                .get_or_insert_with(|| travel(&previous, &next_begins));
                            travel(&end, &next_begins)
                                .zip(direct)
                                .map(|(on, direct)| on - direct)
                        }
                        None => Some(0.0),
                    };
                    if let Some(back) = back {
                        total[gap] = earlier_best + there + back;
                        from[gap] = earlier_gap;
                    }
                }
                // Or straight on from the quest's step before, put in this gap too: a quest's
                // work can end camps away from where it began, and that is where it goes on from.
                if same.is_finite()
                    && let Some(after) = after
                    && let Some(there) = travel(&after, &begins)
                {
                    let back = match next_begins {
                        Some(next_begins) => travel(&end, &next_begins)
                            .zip(travel(&after, &next_begins))
                            .map(|(on, direct)| on - direct),
                        None => Some(0.0),
                    };
                    if let Some(back) = back
                        && same + there + back < total[gap]
                    {
                        total[gap] = same + there + back;
                        from[gap] = gap;
                    }
                }
            }
            totals.push(total);
            came_from.push(from);
        }
        // The cheapest gap for the last step (the first of equals), then back through the rest.
        let Some(last) = totals.last() else {
            return false;
        };
        let mut best: Option<(f32, usize)> = None;
        for (gap, &total) in last.iter().enumerate() {
            if total.is_finite() && best.is_none_or(|(least, _)| total < least) {
                best = Some((total, gap));
            }
        }
        let Some((_, mut gap)) = best else {
            return false;
        };
        let mut gaps = vec![0; places.len()];
        for number in (0..places.len()).rev() {
            gaps[number] = gap;
            gap = came_from[number][gap];
        }
        // Last first: each goes in front of the ones after it in the same gap.
        for (number, &index) in places.iter().enumerate().rev() {
            let gap = gaps[number];
            let at = nodes.get(gap).map_or(last_state, |node| node.at);
            let end = self.before[index + 1].position;
            let gained = repair.gains[index * members..(index + 1) * members].to_vec();
            nodes.insert(
                gap,
                Node {
                    step: self.steps[index].clone(),
                    end,
                    zone: travel_cost::zone(data, &end),
                    start: self.began.get(index).copied().unwrap_or(end),
                    at,
                    put_back: true,
                    gained,
                },
            );
        }
        true
    }

    /// The first gap in `nodes` the quest's accept may go in: after the hand-ins it needs that
    /// the route has. One of several it needs any of ([`model::Prerequisites::any_of`]) done
    /// before the route starts needs nothing.
    fn earliest_accept(&self, nodes: &[Node], quest: &Quest) -> usize {
        let turned_in = |needed: &QuestId| {
            nodes
                .iter()
                .position(|node| node.step == Step::TurnIn(*needed))
                .map(|at| at + 1)
        };
        let all = quest
            .prerequisites
            .all_of
            .iter()
            .filter_map(turned_in)
            .max()
            .unwrap_or(0);
        let start: &State = &self.before[0];
        let any_done = quest.prerequisites.any_of.is_empty()
            || quest.prerequisites.any_of.iter().any(|needed| {
                start
                    .members
                    .iter()
                    .all(|character| character.completed.contains(needed))
            });
        let any = if any_done {
            0
        } else {
            quest
                .prerequisites
                .any_of
                .iter()
                .filter_map(turned_in)
                .min()
                .unwrap_or(0)
        };
        all.max(any)
    }
}

#[cfg(test)]
mod tests {
    use model::Class;
    use model::MapId;
    use model::Race;
    use sim::Member;
    use sim::Settings;
    use sim::Simulator;
    use sim::TimeModel;
    use sim::World;
    use testresult::TestResult;
    use travel::FlightAccess;

    use super::super::Moves;
    use super::super::improve;
    use super::*;
    use crate::PlanOptions;

    #[test]
    fn a_trip_back_for_work_left_in_a_zone_goes() -> TestResult {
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
                    start_level: 5,
                    rested: 0,
                },
                brookmere,
            ),
            TimeModel::default(),
        );
        // Shipment to Highport, handed in at Highport in another zone, then back to Brookmere
        // for Bandit Trouble, which was on offer before leaving.
        let shipment = QuestId(90014);
        let bandits = QuestId(90017);
        let steps = vec![
            Step::Accept(shipment),
            Step::TurnIn(shipment),
            Step::Accept(bandits),
            Step::Complete(bandits),
            Step::TurnIn(bandits),
        ];
        // No moves: only the rebuild can fix it.
        let options = PlanOptions {
            target_level: 10,
            improve_window: 0,
            improve_passes: 1,
            rebuild_passes: 1,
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
            improved.last(),
            Some(&Step::TurnIn(shipment)),
            "Bandit Trouble before leaving for Highport: {improved:?}"
        );
        let time = |steps: &[Step]| {
            simulator
                .run_from(simulator.start(), steps)
                .map(|(state, _)| state.time)
                .map_err(|error| format!("{error:?}"))
        };
        assert!(time(&improved)? < time(&steps)?);
        let off = PlanOptions {
            rebuild_passes: 0,
            ..options
        };
        let without = improve(
            &simulator,
            &simulator.start(),
            steps.clone(),
            &off,
            Moves::All,
            &mut |_, _| {},
        );
        assert_eq!(
            without.last(),
            Some(&Step::TurnIn(bandits)),
            "without it, the route still comes back: {without:?}"
        );
        Ok(())
    }

    /// A route that walks back to town to hand in one quest, then out again for the next one
    /// taken there with it: the hand-in waits for the visit after both quests' work, as
    /// RestedXP's guides have it. Bandit Trouble's bandits are south of Brookmere, the Murk Fin
    /// oracles south-east, and Magistrate Corwin gives both. All in one zone: only a visit to
    /// the town can be rebuilt.
    #[test]
    fn a_walk_back_to_town_for_one_hand_in_goes() -> TestResult {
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
                    start_level: 5,
                    rested: 0,
                },
                brookmere,
            ),
            TimeModel::default(),
        );
        // The oracles are on offer once Brookmere Bounty is handed in.
        let mut start = simulator.start();
        start.members[0].completed.insert(QuestId(90008));
        let bandits = QuestId(90017);
        let oracles = QuestId(90016);
        let steps = vec![
            Step::Accept(bandits),
            Step::Accept(oracles),
            Step::Complete(bandits),
            Step::TurnIn(bandits),
            Step::Complete(oracles),
            Step::TurnIn(oracles),
        ];
        // No moves: only the rebuild can fix it.
        let options = PlanOptions {
            target_level: 10,
            improve_window: 0,
            improve_passes: 1,
            rebuild_passes: 1,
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
        let at = |step: Step| improved.iter().position(|other| *other == step);
        assert!(
            at(Step::TurnIn(bandits)) > at(Step::Complete(oracles)),
            "Bandit Trouble handed in with the oracles: {improved:?}"
        );
        let time = |steps: &[Step]| {
            simulator
                .run_from(start.clone(), steps)
                .map(|(state, _)| state.time)
                .map_err(|error| format!("{error:?}"))
        };
        assert!(time(&improved)? < time(&steps)?);
        let off = PlanOptions {
            rebuild_passes: 0,
            ..options
        };
        let without = improve(
            &simulator,
            &start,
            steps.clone(),
            &off,
            Moves::All,
            &mut |_, _| {},
        );
        assert_eq!(without, steps, "without it, the route walks back");
        Ok(())
    }

    /// Wolves at the Fence done and handed in, then back to the same wolves for Wolf Pelts: both
    /// are worked on one visit. Moving the work alone leaves the hand-in where it was.
    #[test]
    fn a_trip_back_to_the_same_camp_goes() -> TestResult {
        let (wolves, pelts) = (QuestId(90002), QuestId(90020));
        let mut data = model::fixture::thornvale();
        // Enough to reach the target with the pelts handed in, whatever the wolves give.
        data.quests.get_mut(&pelts).ok_or("no Wolf Pelts")?.xp =
            model::Sourced::new(900, model::Source::Fixture);
        let world = World::new(&data);
        let abbey = Position::new(MapId(0), 400.0, 400.0);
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
                abbey,
            ),
            TimeModel::default(),
        );
        let mut start = simulator.start();
        start.members[0].completed.insert(QuestId(90001));
        let steps = vec![
            Step::Accept(wolves),
            Step::Complete(wolves),
            Step::TurnIn(wolves),
            Step::Accept(pelts),
            Step::Complete(pelts),
            Step::TurnIn(pelts),
        ];
        // No moves: only the rebuild can fix it.
        let options = PlanOptions {
            target_level: 3,
            improve_window: 0,
            improve_passes: 1,
            rebuild_passes: 1,
            ..PlanOptions::default()
        };
        let improved = |options: &PlanOptions| {
            improve(
                &simulator,
                &start,
                steps.clone(),
                options,
                Moves::All,
                &mut |_, _| {},
            )
        };
        let together = improved(&options);
        let at = |step: Step| together.iter().position(|other| *other == step);
        assert!(
            at(Step::Accept(pelts)) < at(Step::Complete(wolves)),
            "both taken before the wolves are killed: {together:?}"
        );
        let time = |steps: &[Step]| {
            simulator
                .run_from(start.clone(), steps)
                .map(|(state, _)| state.time)
                .map_err(|error| format!("{error:?}"))
        };
        assert!(time(&together)? < time(&steps)?);
        let off = PlanOptions {
            rebuild_camps: false,
            ..options
        };
        assert_eq!(improved(&off), steps, "without it, the route goes back");
        Ok(())
    }

    /// A hand-in put back later would take its XP from the steps between: none of them may
    /// need it. Pilfered Grain's hand-in takes the character to level 3, which The Old
    /// Watchtower needs; Wolf Pelts, from the same farmer later on, would be the cheapest place
    /// for it.
    #[test]
    fn a_hand_in_stays_before_an_accept_that_needs_its_xp() -> TestResult {
        let data = model::fixture::thornvale();
        let world = World::new(&data);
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
                Position::new(MapId(0), 400.0, 400.0),
            ),
            TimeModel::default(),
        );
        let welcome = QuestId(90001);
        let wolves = QuestId(90002);
        let grain = QuestId(90003);
        let supplies = QuestId(90011);
        let herbs = QuestId(90013);
        let pelts = QuestId(90020);
        let watchtower = QuestId(90021);
        let mut steps = vec![Step::Accept(welcome), Step::TurnIn(welcome)];
        for id in [wolves, supplies, herbs, grain, watchtower, pelts] {
            steps.extend([Step::Accept(id), Step::Complete(id), Step::TurnIn(id)]);
        }
        let options = PlanOptions {
            target_level: 10,
            ..PlanOptions::default()
        };
        let start = simulator.start();
        let super::super::Replayed {
            states: before,
            began,
            areas,
        } = super::super::replay(&simulator, &start, &steps);
        let places = super::super::Places::new(&steps, &before, &areas);
        let revisits = places.revisits(&steps);
        assert!(before.len() > steps.len(), "the route replays");
        let levels: Vec<u8> = before.iter().map(|state| state.members[0].level).collect();
        assert_eq!(
            levels[13..15],
            [2, 3],
            "level 3 at Pilfered Grain's hand-in: {levels:?}"
        );
        let worked_at = BTreeMap::new();
        let runs = BTreeMap::new();
        let search = Search {
            simulator: &simulator,
            options: &options,
            followed: false,
            must_reach: false,
            errands: super::super::Errands::at_target(&before, options.target_level),
            worked_at: &worked_at,
            runs: &runs,
            best: f32::INFINITY,
            steps,
            before,
            began,
            areas,
            places,
            revisits,
            zone_returns: 0,
        };
        let places = vec![11, 12, 13];
        let quests = vec![(grain, places.clone())];
        let taken = BTreeSet::from([grain]);
        let repair = search.repair(&quests, &taken);
        let zone = travel_cost::zone(&data, &search.before[12].position).ok_or("a zone")?;
        let visit = Visit {
            zone,
            start: 11,
            end: 14,
        };
        let mut nodes = search.nodes_without(&taken);
        assert!(search.put_back(&mut nodes, grain, &places, visit, &repair));
        let at = |step: Step| nodes.iter().position(|node| node.step == step);
        assert!(
            at(Step::TurnIn(grain)) < at(Step::Accept(watchtower)),
            "the hand-in before The Old Watchtower: {:?}",
            nodes.iter().map(|node| &node.step).collect::<Vec<_>>()
        );
        Ok(())
    }

    /// The trip to a step goes to where its work begins, not to where it ends. Fizzwick's
    /// escort begins at the abbey and ends at the farm, 480 yards east. A gnome at the farm
    /// walks to the abbey and back: the escort goes while at the abbey, and walks them back.
    /// Measured from where it ends, it looked free at the farm, before the first walk, and
    /// went there: to the abbey for it, escorted back, then to the abbey and back again.
    #[test]
    fn an_escort_goes_back_where_it_begins() -> TestResult {
        let data = model::fixture::thornvale();
        let world = World::new(&data);
        let farm = Position::new(MapId(0), 900.0, 420.0);
        let simulator = Simulator::new(
            &world,
            Settings::solo(
                Member {
                    race: Race::Gnome,
                    class: Class::Warrior,
                    flights: FlightAccess::None,
                    start_level: 1,
                    rested: 0,
                },
                farm,
            ),
            TimeModel::default(),
        );
        let escort = QuestId(90027);
        let abbey = Step::GoTo(Position::new(MapId(0), 420.0, 440.0));
        let back = Step::GoTo(Position::new(MapId(0), 900.0, 440.0));
        // As planned: there and back first, then the escort from the farm.
        let steps = vec![
            abbey.clone(),
            back.clone(),
            Step::Accept(escort),
            Step::Complete(escort),
        ];
        let options = PlanOptions {
            target_level: 10,
            ..PlanOptions::default()
        };
        let start = simulator.start();
        let super::super::Replayed {
            states: before,
            began,
            areas,
        } = super::super::replay(&simulator, &start, &steps);
        let places = super::super::Places::new(&steps, &before, &areas);
        let revisits = places.revisits(&steps);
        assert!(before.len() > steps.len(), "the route replays");
        assert_eq!(before[4].position, farm, "the escort ends at the farm");
        let worked_at = BTreeMap::new();
        let runs = BTreeMap::new();
        let search = Search {
            simulator: &simulator,
            options: &options,
            followed: false,
            must_reach: false,
            errands: super::super::Errands::at_target(&before, options.target_level),
            worked_at: &worked_at,
            runs: &runs,
            best: f32::INFINITY,
            steps,
            before,
            began,
            areas,
            places,
            revisits,
            zone_returns: 0,
        };
        let places = vec![2, 3];
        let quests = vec![(escort, places.clone())];
        let taken = BTreeSet::from([escort]);
        let repair = search.repair(&quests, &taken);
        let zone = travel_cost::zone(&data, &farm).ok_or("a zone")?;
        let visit = Visit {
            zone,
            start: 2,
            end: 4,
        };
        let mut nodes = search.nodes_without(&taken);
        assert!(search.put_back(&mut nodes, escort, &places, visit, &repair));
        let order: Vec<Step> = nodes.into_iter().map(|node| node.step).collect();
        assert_eq!(
            order,
            [abbey, Step::Accept(escort), Step::Complete(escort), back]
        );
        Ok(())
    }
}

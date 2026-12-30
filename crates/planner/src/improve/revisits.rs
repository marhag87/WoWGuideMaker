//! Camps the route comes back to work at after it left them, for the improvement pass to weigh
//! ([`PlanOptions::revisit_seconds`](crate::PlanOptions::revisit_seconds)). The player, of Thunder
//! Ridge: "I was asked to kill Halicore and Frizzle, going in and out of this place kills a lot
//! of lizards. A couple of steps later I get the quest to kill lizards again for thunder
//! organs. This is higly inefficient".
//!
//! A candidate route's returns are counted from where each of its steps ended and which camps
//! it worked on the current route ([`Places`]): moving steps around changes little of either,
//! and the count is needed before the candidate is replayed, to know how much slower it may be.

use std::collections::BTreeMap;
use std::collections::BTreeSet;

use model::Dataset;
use model::DungeonId;
use model::FactionId;
use model::ItemId;
use model::MapId;
use model::NpcId;
use model::Position;
use model::QuestId;
use model::UiMapId;
use sim::State;
use sim::Step;
use sim::StepReport;
use sim::WorkArea;

/// Work this close to a camp worked before is at the same place: on Thunder Ridge, Fizzle
/// Darkstorm stands 120 and 145 yards from Halikor's two spawns, among the Thunder Lizards.
pub(crate) const CAMP_YARDS: f32 = 150.0;
/// A step ending this far from a camp has left it: twice [`CAMP_YARDS`], so walking from one
/// end of Thunder Ridge to the other doesn't.
pub(crate) const LEAVE_YARDS: f32 = 300.0;

/// A step, as far as where it ends and what it works on go: the same for every place in the
/// route it may move to.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Key {
    Accept(QuestId),
    Complete(QuestId),
    TurnIn(QuestId),
    Abandon(QuestId),
    SetHearth(NpcId),
    Train(NpcId),
    FlightPath(NpcId),
    Auction(NpcId),
    Dungeon(DungeonId),
    Fetch(ItemId),
    Grind(NpcId, u8),
    Earn(NpcId, FactionId),
}

fn key(step: &Step) -> Option<Key> {
    Some(match step {
        Step::Accept(id) => Key::Accept(*id),
        Step::Complete(id) => Key::Complete(*id),
        Step::TurnIn(id) => Key::TurnIn(*id),
        Step::Abandon(id) => Key::Abandon(*id),
        Step::SetHearth(npc) => Key::SetHearth(*npc),
        Step::Train(npc) => Key::Train(*npc),
        Step::FlightPath(npc) => Key::FlightPath(*npc),
        Step::Auction(npc) => Key::Auction(*npc),
        Step::Dungeon(id) => Key::Dungeon(*id),
        Step::Fetch(item) => Key::Fetch(*item),
        Step::Grind(npc, level) => Key::Grind(*npc, *level),
        Step::Earn(npc, faction) => Key::Earn(*npc, *faction),
        Step::Hearth | Step::GoTo(_) | Step::Alone(..) => return None,
    })
}

/// Where a step ended on the current route, and the centres of the camps it worked.
#[derive(Debug, Clone)]
struct Place {
    end: Position,
    camps: Vec<Position>,
}

/// Where each step of the current route ended and worked, by step, to count a candidate's
/// returns with ([`Places::revisits`]).
#[derive(Debug, Clone, Default)]
pub(crate) struct Places {
    by_step: BTreeMap<Key, Place>,
    /// Where the hearthstone was set when the route began.
    bind: Option<Position>,
    /// The zone each work step (objectives, hand-in, grinding) ended in, when returns to zones
    /// are weighed ([`Places::with_zones`]).
    zones: BTreeMap<Key, UiMapId>,
}

impl Places {
    /// From a route replayed: the states before each step (and after the last), and the
    /// camps each step worked ([`sim::StepReport::areas`]). Steps that didn't replay are left
    /// out.
    pub(crate) fn new(steps: &[Step], states: &[State], areas: &[Vec<WorkArea>]) -> Self {
        let mut by_step = BTreeMap::new();
        for (index, step) in steps.iter().enumerate() {
            let (Some(key), Some(after)) = (key(step), states.get(index + 1)) else {
                continue;
            };
            let camps = areas
                .get(index)
                .map(|areas| areas.iter().map(|area| area.center).collect())
                .unwrap_or_default();
            by_step.entry(key).or_insert(Place {
                end: after.position,
                camps,
            });
        }
        Self {
            by_step,
            bind: states.first().and_then(|state| state.main().bind),
            zones: BTreeMap::new(),
        }
    }

    /// With the zone each work step ended in, for [`Places::zone_returns`].
    pub(crate) fn with_zones(mut self, data: &Dataset) -> Self {
        self.zones = self
            .by_step
            .iter()
            .filter(|(key, _)| matches!(key, Key::Complete(_) | Key::TurnIn(_) | Key::Grind(..)))
            .filter_map(|(key, place)| Some((*key, crate::travel_cost::zone(data, &place.end)?)))
            .collect();
        self
    }

    /// How many times `steps` come back to work in a zone they worked in and left: their
    /// stays in a zone past the first ([`crate::work_stays`]). None without
    /// [`Places::with_zones`].
    pub(crate) fn zone_returns(&self, steps: &[Step]) -> usize {
        if self.zones.is_empty() {
            return 0;
        }
        let mut seen = BTreeSet::new();
        let mut last = None;
        let mut returns = 0;
        for step in steps {
            let Some(zone) = key(step.inner()).and_then(|key| self.zones.get(&key)) else {
                continue;
            };
            if last != Some(*zone) {
                returns += usize::from(!seen.insert(*zone));
                last = Some(*zone);
            }
        }
        returns
    }

    /// How many steps of `steps` work at a camp (within [`CAMP_YARDS`]) the route worked at
    /// before and has left since (a step ended more than [`LEAVE_YARDS`] from it). Each return
    /// counts once: the steps after it, at the same camps, are the same visit.
    pub(crate) fn revisits(&self, steps: &[Step]) -> usize {
        let mut bind = self.bind;
        let mut tracker = Tracker::default();
        for step in steps {
            let (end, camps): (Option<Position>, &[Position]) = match step {
                // Someone away alone: the group stays where it is.
                Step::Alone(..) => continue,
                Step::Hearth => (bind, &[]),
                Step::GoTo(to) => (Some(*to), &[]),
                step => match key(step).and_then(|key| self.by_step.get(&key)) {
                    Some(place) => (Some(place.end), place.camps.as_slice()),
                    None => (None, &[]),
                },
            };
            if matches!(step, Step::SetHearth(_)) && end.is_some() {
                bind = end;
            }
            tracker.step(end, camps);
        }
        tracker.returns
    }
}

/// How many times a planned route comes back to work at a camp it worked at and left
/// ([`Places::revisits`]), from its reports.
pub fn camp_returns(reports: &[StepReport]) -> usize {
    let mut tracker = Tracker::default();
    for report in reports {
        if matches!(report.step, Step::Alone(..)) {
            continue;
        }
        let camps: Vec<Position> = report.areas.iter().map(|area| area.center).collect();
        tracker.step(Some(report.position), &camps);
    }
    tracker.returns
}

/// The camps a route worked at as it goes, and its returns to them.
#[derive(Debug, Default)]
struct Tracker {
    /// Camps worked, and not left since.
    here: Vec<Position>,
    /// Camps worked and left since, by cell.
    left: Grid,
    returns: usize,
}

impl Tracker {
    /// A step that worked at `camps` and ended at `end` (unknown: it stays where it was).
    fn step(&mut self, end: Option<Position>, camps: &[Position]) {
        if !camps.is_empty() {
            let mut back = false;
            for camp in camps {
                back |= self.left.take_near(camp);
            }
            self.returns += usize::from(back);
            self.here.extend_from_slice(camps);
        }
        if let Some(end) = end {
            let left = &mut self.left;
            self.here.retain(|camp| {
                let gone = camp.distance(&end).is_none_or(|yards| yards > LEAVE_YARDS);
                if gone {
                    left.insert(*camp);
                }
                !gone
            });
        }
    }
}

/// Camps by [`CAMP_YARDS`] cell.
#[derive(Debug, Default)]
struct Grid {
    cells: BTreeMap<(MapId, i32, i32), Vec<Position>>,
}

impl Grid {
    fn cell(at: &Position) -> (MapId, i32, i32) {
        (
            at.map,
            (at.x / CAMP_YARDS).floor() as i32,
            (at.y / CAMP_YARDS).floor() as i32,
        )
    }

    fn insert(&mut self, camp: Position) {
        self.cells.entry(Self::cell(&camp)).or_default().push(camp);
    }

    /// Take out the camps within [`CAMP_YARDS`] of `at`; whether there were any.
    fn take_near(&mut self, at: &Position) -> bool {
        let (map, x, y) = Self::cell(at);
        let mut found = false;
        for dx in -1..=1 {
            for dy in -1..=1 {
                if let Some(camps) = self.cells.get_mut(&(map, x + dx, y + dy)) {
                    let before = camps.len();
                    camps.retain(|camp| camp.distance(at).is_none_or(|yards| yards > CAMP_YARDS));
                    found |= camps.len() < before;
                }
            }
        }
        found
    }
}

#[cfg(test)]
mod tests {
    use model::Class;
    use model::MapId;
    use model::Position;
    use model::Race;
    use sim::Member;
    use sim::Settings;
    use sim::Simulator;
    use sim::TimeModel;
    use sim::World;
    use testresult::TestResult;
    use travel::FlightAccess;

    use super::*;

    #[test]
    fn a_camp_worked_again_after_leaving_counts_once() -> TestResult {
        // Wolves at the Fence's wolves and Wolf Pelts' are one camp, south of the abbey;
        // Brookmere is a thousand yards east.
        let data = model::fixture::thornvale();
        let world = World::new(&data);
        let abbey = Position::new(MapId(0), 400.0, 400.0);
        let brookmere = Position::new(MapId(0), 1400.0, 300.0);
        let member = Member {
            race: Race::Human,
            class: Class::Warrior,
            flights: FlightAccess::None,
            start_level: 3,
            rested: 0,
        };
        let simulator = Simulator::new(&world, Settings::solo(member, abbey), TimeModel::default());
        let (welcome, wolves, pelts) = (QuestId(90001), QuestId(90002), QuestId(90020));
        let first = [
            Step::Accept(welcome),
            Step::TurnIn(welcome),
            Step::Accept(wolves),
        ];
        // The pelts taken after the wolves are done: back to the wolves for them.
        let apart: Vec<Step> = first
            .iter()
            .cloned()
            .chain([
                Step::Complete(wolves),
                Step::GoTo(brookmere),
                Step::Accept(pelts),
                Step::Complete(pelts),
            ])
            .collect();
        let start = simulator.start();
        let replayed = crate::improve::replay(&simulator, &start, &apart);
        assert_eq!(replayed.states.len(), apart.len() + 1, "the route replays");
        let places = Places::new(&apart, &replayed.states, &replayed.areas);
        assert_eq!(places.revisits(&apart), 1, "back for the pelts");
        // Both taken first, worked on one visit.
        let together: Vec<Step> = first
            .iter()
            .cloned()
            .chain([
                Step::Accept(pelts),
                Step::Complete(wolves),
                Step::Complete(pelts),
                Step::GoTo(brookmere),
            ])
            .collect();
        assert_eq!(places.revisits(&together), 0);
        // Brookmere and back for the hand-in, at the abbey: no camp worked.
        let hand_in: Vec<Step> = together
            .iter()
            .cloned()
            .chain([Step::TurnIn(wolves)])
            .collect();
        assert_eq!(places.revisits(&hand_in), 0);
        Ok(())
    }
}

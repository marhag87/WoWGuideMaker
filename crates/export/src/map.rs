//! A guide drawn on a map: for every step, the way there (running, flying, sailing,
//! hearthing), the areas its work covered, and where it ends; plus the outlines of the zones
//! the route passes through. Positions are world yards, as everywhere; the web app draws them
//! north-up (`x` is north, `y` is west in WoW's world coordinates).
//!
//! Made for checking a generated guide at a glance, without loading it in the game.

use model::Position;
use model::UiMapId;
use serde::Deserialize;
use serde::Serialize;
use sim::Ride;
use sim::Step;
use sim::WorkArea;

use crate::Guide;
use crate::Tag;

/// The route as lines and areas, step by step.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct GuideMap {
    /// Where the route starts.
    pub start: Position,
    pub steps: Vec<MapStep>,
    /// The zone maps of every continent or map the route visits: the ones with steps first
    /// (`has_steps`), in the order reached, then the rest, largest first.
    pub zones: Vec<MapZone>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct MapStep {
    /// The guide's step number, as in [`crate::Row::number`].
    pub number: usize,
    pub kind: MarkKind,
    /// What to do, as plain text.
    pub label: String,
    /// Where the step ends.
    pub at: Position,
    /// The way from the previous step (or the start), in order.
    pub path: Vec<MapLeg>,
    /// Camps and spots worked.
    pub areas: Vec<WorkArea>,
    /// The zone the step ends in (as the guide's zone percentages name it).
    pub zone: Option<UiMapId>,
    /// The characters the step is for, as in [`crate::Row::members`].
    #[serde(default)]
    pub members: Vec<usize>,
    /// As in [`crate::Row::tags`]: a dungeon quest's mark is a diamond, a class quest's has a
    /// ring in the class's colour.
    #[serde(default)]
    pub tags: Vec<Tag>,
}

/// What a step is, for its marker.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum MarkKind {
    Accept,
    Complete,
    TurnIn,
    /// Class training, a flight path, setting the hearthstone.
    Service,
    /// Hearthing, abandoning, going somewhere.
    Other,
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct MapLeg {
    pub from: Position,
    pub to: Position,
    pub kind: LegKind,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum LegKind {
    Run,
    Fly,
    /// A boat, zeppelin or airship.
    Sail,
    /// The hearthstone, or a teleport or portal (a mage's, or one in the world): a jump.
    Hearth,
}

/// A zone map's rectangle in world yards: the corners at map (0, 0), (1, 0), (1, 1), (0, 1).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct MapZone {
    pub id: UiMapId,
    pub name: String,
    pub corners: [Position; 4],
    /// Whether the guide has steps in it: a step ends there or works an area there.
    pub has_steps: bool,
}

impl Guide<'_> {
    /// The route drawn as a map.
    pub fn map(&self) -> GuideMap {
        let mut from = self.settings.start;
        let mut steps = Vec::with_capacity(self.reports.len());
        let dungeon_quests = self.dungeon_quests();
        for (index, report) in self.reports.iter().enumerate() {
            let mut path = Vec::new();
            let mut leg = |to: Position, kind: LegKind, from: &mut Position| {
                if *from != to {
                    path.push(MapLeg {
                        from: *from,
                        to,
                        kind,
                    });
                }
                *from = to;
            };
            // The runs as they went, where the report has them; otherwise straight to each ride
            // and on to the camps.
            let mut trail = report.trail.iter().peekable();
            for (index, ride) in report.rides.iter().enumerate() {
                while let Some((_, at)) = trail.next_if(|(before, _)| *before as usize <= index) {
                    leg(*at, LegKind::Run, &mut from);
                }
                match ride {
                    Ride::Fly { from: start, to } => {
                        let node = |id| self.dataset.taxi_node(id).map(|node| node.position);
                        if let (Some(start), Some(end)) = (node(*start), node(*to)) {
                            leg(start, LegKind::Run, &mut from);
                            leg(end, LegKind::Fly, &mut from);
                        }
                    }
                    Ride::Transport {
                        route,
                        from: start,
                        to,
                    } => {
                        leg(*start, LegKind::Run, &mut from);
                        let kind = if self.transport_kind(route) == model::TransportKind::Portal {
                            LegKind::Hearth
                        } else {
                            LegKind::Sail
                        };
                        leg(*to, kind, &mut from);
                    }
                    // A teleport jumps, like the hearthstone, from wherever the group is.
                    Ride::Teleport { to, .. } => leg(*to, LegKind::Hearth, &mut from),
                }
            }
            if *report.step.inner() == Step::Hearth {
                leg(report.position, LegKind::Hearth, &mut from);
            } else {
                let camps = if report.trail.is_empty() {
                    &report.waypoints[..]
                } else {
                    &[]
                };
                for (_, at) in trail {
                    leg(*at, LegKind::Run, &mut from);
                }
                for waypoint in camps {
                    leg(*waypoint, LegKind::Run, &mut from);
                }
                leg(report.position, LegKind::Run, &mut from);
            }
            steps.push(MapStep {
                number: index + 1,
                kind: match *report.step.inner() {
                    // A book's: picked up, nothing to accept.
                    Step::Accept(id)
                        if self
                            .dataset
                            .quest(id)
                            .is_some_and(|quest| quest.has_tag(model::QuestTag::HandIn)) =>
                    {
                        MarkKind::Complete
                    }
                    Step::Accept(_) => MarkKind::Accept,
                    Step::Complete(_)
                    | Step::Dungeon(_)
                    | Step::Grind(..)
                    | Step::Earn(..)
                    | Step::Fetch(_) => MarkKind::Complete,
                    Step::TurnIn(_) => MarkKind::TurnIn,
                    Step::Train(_)
                    | Step::FlightPath(_)
                    | Step::SetHearth(_)
                    | Step::Auction(_) => MarkKind::Service,
                    // (`inner` has unwrapped steps done alone.)
                    Step::Hearth | Step::GoTo(_) | Step::Abandon(_) | Step::Alone(..) => {
                        MarkKind::Other
                    }
                },
                label: self.describe(index).replace("**", ""),
                at: report.position,
                path,
                areas: report.areas.clone(),
                zone: self
                    .dataset
                    .zone_at(&report.position)
                    .map(|(zone, ..)| zone.id),
                members: self.members_of(report),
                tags: self.tags(report, &dungeon_quests),
            });
        }
        GuideMap {
            start: self.settings.start,
            zones: self.zones_passed(&steps),
            steps,
        }
    }

    pub(crate) fn zones_passed(&self, steps: &[MapStep]) -> Vec<MapZone> {
        let mut zones: Vec<MapZone> = Vec::new();
        let zone_of = |zone: &model::Zone, has_steps: bool| {
            let at = |[x, y]: [f32; 2]| Position::new(zone.map, x, y);
            let far = [
                zone.right[0] + zone.down[0] - zone.origin[0],
                zone.right[1] + zone.down[1] - zone.origin[1],
            ];
            MapZone {
                id: zone.id,
                name: zone.name.clone(),
                corners: [at(zone.origin), at(zone.right), at(far), at(zone.down)],
                has_steps,
            }
        };
        // Zones with steps: where a step ends or works. Zones only run or flown through
        // don't count.
        let points = std::iter::once(self.settings.start).chain(steps.iter().flat_map(|step| {
            step.areas
                .iter()
                .map(|area| area.center)
                .chain(std::iter::once(step.at))
        }));
        for point in points {
            let Some((zone, ..)) = self.dataset.zone_at(&point) else {
                continue;
            };
            if zones.iter().any(|known| known.id == zone.id) {
                continue;
            }
            zones.push(zone_of(zone, true));
        }
        // The neighbours, for the map's background: largest first, so cities draw on top.
        let maps: Vec<model::MapId> = zones.iter().map(|zone| zone.corners[0].map).collect();
        let mut others: Vec<&model::Zone> = self
            .dataset
            .zones
            .values()
            .filter(|zone| {
                maps.contains(&zone.map) && !zones.iter().any(|known| known.id == zone.id)
            })
            .collect();
        let size = |zone: &model::Zone| {
            ((zone.right[1] - zone.origin[1]) * (zone.down[0] - zone.origin[0])).abs()
        };
        others.sort_by(|a, b| size(b).total_cmp(&size(a)).then(a.id.cmp(&b.id)));
        zones.extend(others.into_iter().map(|zone| zone_of(zone, false)));
        zones
    }
}

#[cfg(test)]
mod tests {
    use model::Class;
    use model::MapId;
    use model::QuestId;
    use model::Race;
    use sim::Member;
    use sim::Settings;
    use sim::Simulator;
    use sim::TimeModel;
    use sim::World;
    use travel::FlightAccess;

    use super::*;

    #[test]
    fn steps_become_lines_areas_and_marks() {
        let data = model::fixture::thornvale();
        let settings = Settings::solo(
            Member {
                race: Race::Human,
                class: Class::Warrior,
                flights: FlightAccess::All, // Level 5 for the long turn-in.
                start_level: 5,
                rested: 0,
            },
            Position::new(MapId(0), 400.0, 400.0),
        );
        let world = World::new(&data);
        let simulator = Simulator::new(&world, settings.clone(), TimeModel::default());
        let (_, reports) = simulator
            .run(&[
                Step::Accept(QuestId(90001)),
                Step::TurnIn(QuestId(90001)),
                Step::Accept(QuestId(90002)),
                Step::Complete(QuestId(90002)),
                Step::TurnIn(QuestId(90002)),
                // Brookmere's flight to Highport.
                Step::Accept(QuestId(90014)),
                Step::TurnIn(QuestId(90014)),
            ])
            .expect("route runs");
        let guide = Guide {
            dataset: &data,
            name: "Map",
            settings: &settings,
            reports: &reports,
            version: 1,
            label: None,
            member: 0,
            title: None,
        };
        let map = guide.map();
        assert_eq!(map.steps.len(), reports.len());
        assert_eq!(map.steps[0].kind, MarkKind::Accept);
        assert_eq!(map.steps[0].label, "Accept Welcome to Thornvale");
        assert_eq!(map.steps[3].kind, MarkKind::Complete);
        assert!(!map.steps[3].areas.is_empty(), "the wolf camp is an area");
        // Every step's path ends where the step does, and starts where the last one ended.
        let mut at = map.start;
        for step in &map.steps {
            if let Some(first) = step.path.first() {
                assert_eq!(first.from, at, "step {}", step.number);
            }
            if let Some(last) = step.path.last() {
                assert_eq!(last.to, step.at, "step {}", step.number);
            }
            at = step.at;
        }
        assert!(
            map.steps
                .iter()
                .flat_map(|step| &step.path)
                .any(|leg| leg.kind == LegKind::Fly),
            "the long turn-in flies"
        );
        assert_eq!(
            map.zones.first().map(|zone| zone.name.as_str()),
            Some("Thornvale")
        );
        assert!(map.zones[0].has_steps);
    }
}

//! Travel times between world positions: running, flights, boats and zeppelins.
//!
//! A [`Network`] is built once per traveller situation (faction, mounted or not, which flight
//! points are known). It precomputes the fastest time between every pair of hubs (flight
//! nodes and transport docks), so a query is: run to a nearby hub, take the best hub-to-hub
//! connection, run to the target, or simply run the whole way.
//!
//! Running uses the dataset's navigation graph where it has one (the way on foot over the
//! real terrain, see `docs/pathfinding.md`), and otherwise a straight line stretched by a
//! winding factor, through the exits of hand-made enclosures.
//!
//! Pure and deterministic; builds for `wasm32-unknown-unknown`.

mod nav;

pub use nav::Reach;
pub use nav::Walk;
pub use nav::describe as walk_describe;
pub use nav::length as walk_length;
pub use nav::prepare as prepare_graph;
pub use nav::reach as walk_reach;
pub use nav::way as walk_way;
pub use nav::way_cost as walk_cost;

use std::cell::RefCell;
use std::collections::BTreeSet;
use std::collections::HashMap;
use std::rc::Rc;

use model::Dataset;
use model::Faction;
use model::MapId;
use model::Pass;
use model::Position;
use model::TaxiNodeId;
use model::UiMapId;
use model::Zone;
use model::ZoneHints;
use model::enclosure::inside;
use model::navigation::NavGraph;
use model::navigation::NavLink;
use serde::Deserialize;
use serde::Serialize;

/// Speeds and fixed costs. All values are **(verify)** estimates until calibrated from logs,
/// except the flight speed, which comes from measured flights (see `docs/data-sources.md`).
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct TravelParams {
    /// Running speed, yards per second.
    pub run_speed: f32,
    /// Extra speed when mounted, e.g. `0.6` for +60%.
    pub mount_bonus: f32,
    /// Real paths are longer than straight lines (terrain, roads, obstacles).
    pub winding: f32,
    /// Flight speed, yards per second, for legs without a measured time.
    pub flight_speed: f32,
    /// Talking to the flight master, take-off and landing, per flight.
    pub flight_overhead: f32,
    /// Average wait at a dock for a boat or zeppelin.
    pub transport_wait: f32,
    /// Crossing time for a transport through a loading screen (`Transport::loading_screen`):
    /// between different maps, or Grom'gol's zeppelin to Undercity. No distance to measure.
    pub transport_crossing: f32,
    /// Transport speed for crossings on one map in sight all the way, yards per second.
    pub transport_speed: f32,
    /// Forever's Tauren racial Plainsrunning, for travellers with `speed_ramp`.
    #[serde(default)]
    pub plainsrunning: SpeedRamp,
    /// A teleport: its 10 s cast and the loading screen.
    #[serde(default = "default_teleport_seconds")]
    pub teleport_seconds: f32,
    /// A portal: as a teleport, and everyone clicking it.
    #[serde(default = "default_portal_seconds")]
    pub portal_seconds: f32,
    /// Stepping through an in-world portal (Rut'theran Village's up to Darnassus): no cast,
    /// no waiting, only the loading screen.
    #[serde(default = "default_world_portal_seconds")]
    pub world_portal_seconds: f32,
}

fn default_teleport_seconds() -> f32 {
    25.0
}

fn default_portal_seconds() -> f32 {
    30.0
}

/// Rut'theran Village's portal and Darnassus': about a second of loading screen, timed in game.
fn default_world_portal_seconds() -> f32 {
    1.0
}

/// Speed that builds up while moving: `step_bonus` more every `step_seconds`, up to
/// `max_bonus`. Every run leg starts from no bonus (fighting and stopping reset it).
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct SpeedRamp {
    pub step_bonus: f32,
    pub step_seconds: f32,
    pub max_bonus: f32,
}

impl Default for SpeedRamp {
    /// Plainsrunning: +2% every 5 s, up to +60% (reached after 150 s).
    fn default() -> Self {
        Self {
            step_bonus: 0.02,
            step_seconds: 5.0,
            max_bonus: 0.6,
        }
    }
}

impl Default for TravelParams {
    fn default() -> Self {
        Self {
            run_speed: 7.0,
            mount_bonus: 0.6,
            winding: 1.3,
            flight_speed: 29.7,
            flight_overhead: 15.0,
            transport_wait: 150.0,
            transport_crossing: 90.0,
            transport_speed: 20.0,
            plainsrunning: SpeedRamp::default(),
            teleport_seconds: default_teleport_seconds(),
            portal_seconds: default_portal_seconds(),
            world_portal_seconds: default_world_portal_seconds(),
        }
    }
}

/// Which flight points the traveller can use.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum FlightAccess {
    /// Every node of the traveller's faction (and neutral ones).
    All,
    /// None: run and take boats only.
    None,
    /// These nodes only.
    Known(BTreeSet<TaxiNodeId>),
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Traveller {
    pub faction: Faction,
    pub mounted: bool,
    pub flights: FlightAccess,
    /// Running speed builds up with `TravelParams::plainsrunning` (Tauren on foot).
    #[serde(default)]
    pub speed_ramp: bool,
    /// Spells that go straight somewhere from anywhere: a mage's teleports or portals, the
    /// druid's Teleport: Moonglade.
    #[serde(default)]
    pub teleports: Vec<Teleport>,
    /// What lets the traveller through walls in the graphs: keys held (the Searing Gorge
    /// gate, [`model::LockedDoor`]) and standings everyone has (Timbermaw Hold's tunnels).
    /// The others stay shut.
    #[serde(default)]
    pub passes: Vec<Pass>,
}

/// A spell that goes straight to `to` from anywhere but its own zone.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Teleport {
    /// The spell, as the game names it: "Teleport: Moonglade".
    pub name: String,
    pub to: Position,
    /// The cast, the loading screen and, through a portal, everyone stepping in.
    pub seconds: f32,
    /// The zone it lands in (its city): not cast from inside it, as a shortcut across town. A
    /// mage cast Teleport: Orgrimmar in Orgrimmar's Cleft of Shadow on its way to the flight
    /// master, a rune spent to skip a short walk.
    #[serde(default)]
    pub zone: Option<UiMapId>,
}

/// One part of a route.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub enum Leg {
    Run {
        to: Position,
    },
    Fly {
        from: TaxiNodeId,
        to: TaxiNodeId,
    },
    Transport {
        route: String,
        to: Position,
    },
    /// A teleport or portal (`spell`), from wherever the route is.
    Teleport {
        spell: String,
        to: Position,
    },
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Route {
    pub seconds: f32,
    pub legs: Vec<Leg>,
    /// Runs in a straight line on a map with a navigation graph: the graph gave no way (or
    /// wasn't searched), so the line may cross mountains or water. Each is two ends of
    /// consecutive run legs. The player: "There should never be straight paths, if there is I
    /// would consider it a bug".
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub straight: Vec<(Position, Position)>,
}

#[derive(Debug, Clone, PartialEq)]
enum HubKind {
    Flight(TaxiNodeId),
    Dock,
    /// Where a teleport lands: the traveller's `teleports[index]`.
    Teleport(usize),
}

#[derive(Debug, Clone, PartialEq)]
struct Hub {
    position: Position,
    kind: HubKind,
}

/// How a hub-to-hub step is made, when it isn't running.
#[derive(Debug, Clone, PartialEq)]
enum Edge {
    Fly,
    Transport(String),
    /// The traveller's `teleports[index]`.
    Teleport(usize),
}

/// How a route uses the hubs: from `start` to `end`, getting to `start` by teleport rather
/// than on foot when `teleported`.
#[derive(Debug, Clone, Copy, PartialEq)]
struct Via {
    start: usize,
    end: usize,
    teleported: bool,
}

/// An enclosure in world coordinates.
#[derive(Debug, Clone, PartialEq)]
struct Walls {
    map: MapId,
    area: Area,
    exits: Vec<Position>,
    exit_seconds: f32,
}

#[derive(Debug, Clone, PartialEq)]
enum Area {
    /// World coordinates.
    Outline(Vec<[f32; 2]>),
    /// Everywhere the zone lookup puts in this zone, precomputed on a grid.
    Zone(ZoneGrid),
}

/// Which cells of a zone's map belong to the zone, so lookups during travel are cheap.
#[derive(Debug, Clone, PartialEq)]
struct ZoneGrid {
    /// World coordinates of the grid's corner, and the cell size in yards.
    min: [f32; 2],
    cell: f32,
    columns: usize,
    rows: usize,
    inside: Vec<bool>,
}

impl ZoneGrid {
    const CELL: f32 = 25.0;

    fn new(
        zone: &Zone,
        zones: &std::collections::BTreeMap<UiMapId, Zone>,
        hints: &ZoneHints,
    ) -> Self {
        let corners = [
            zone.origin,
            zone.right,
            zone.down,
            [
                zone.right[0] + zone.down[0] - zone.origin[0],
                zone.right[1] + zone.down[1] - zone.origin[1],
            ],
        ];
        let min = [
            corners.iter().map(|c| c[0]).fold(f32::INFINITY, f32::min),
            corners.iter().map(|c| c[1]).fold(f32::INFINITY, f32::min),
        ];
        let max = [
            corners
                .iter()
                .map(|c| c[0])
                .fold(f32::NEG_INFINITY, f32::max),
            corners
                .iter()
                .map(|c| c[1])
                .fold(f32::NEG_INFINITY, f32::max),
        ];
        let columns = ((max[0] - min[0]) / Self::CELL).ceil() as usize + 1;
        let rows = ((max[1] - min[1]) / Self::CELL).ceil() as usize + 1;
        let mut inside = Vec::with_capacity(columns * rows);
        for column in 0..columns {
            for row in 0..rows {
                let center = Position::new(
                    zone.map,
                    min[0] + (column as f32 + 0.5) * Self::CELL,
                    min[1] + (row as f32 + 0.5) * Self::CELL,
                );
                inside.push(
                    model::zone::zone_of(zones, hints, &center)
                        .is_some_and(|found| found.id == zone.id),
                );
            }
        }
        Self {
            min,
            cell: Self::CELL,
            columns,
            rows,
            inside,
        }
    }

    fn contains(&self, position: &Position) -> bool {
        let column = ((position.x - self.min[0]) / self.cell).floor();
        let row = ((position.y - self.min[1]) / self.cell).floor();
        if column < 0.0 || row < 0.0 {
            return false;
        }
        let (column, row) = (column as usize, row as usize);
        column < self.columns && row < self.rows && self.inside[column * self.rows + row]
    }
}

/// Travel times for one traveller situation.
#[derive(Debug, Clone)]
pub struct Network {
    params: TravelParams,
    /// The dataset's navigation graphs, by map.
    graphs: Vec<Rc<NavGraph>>,
    /// Per graph, the walls the traveller's passes open there ([`NavGraph::opened`]).
    opened: Vec<u32>,
    speed: f32,
    /// With a speed ramp: the distance covered by the end of each ramp step, from a standstill.
    ramp: Vec<f32>,
    walls: Vec<Walls>,
    hubs: Vec<Hub>,
    /// The traveller's teleports, by `HubKind::Teleport` index.
    teleports: Vec<Teleport>,
    /// Where each of `teleports` isn't cast from: its zone ([`Teleport::zone`]).
    teleport_zones: Vec<Option<(MapId, ZoneGrid)>>,
    /// `time[i][j]`: fastest hub-to-hub time; `f32::INFINITY` when unreachable.
    time: Vec<Vec<f32>>,
    /// `next[i][j]`: the hub after `i` on the fastest way to `j`.
    next: Vec<Vec<Option<usize>>>,
    /// The step taken from `i` to its direct neighbour `j`, when it isn't running.
    direct: Vec<Vec<Option<Edge>>>,
    /// `flight_next[i][j]`: the next flight node after `i` on the fastest flight to `j`, with
    /// any number of connections. A connecting flight is one hub-to-hub step (`Edge::Fly`),
    /// so it pays `flight_overhead` once, not once per hop.
    flight_next: Vec<Vec<Option<usize>>>,
    /// [`Network::near`]'s answers, by the point's map and exact coordinates and whether
    /// straight lines may stand in: a plan asks for the same points' hubs again and again.
    near: RefCell<HashMap<NearKey, Vec<(usize, Run)>>>,
}

/// A point's map, its coordinates' bits, and whether straight lines may stand in.
type NearKey = (u16, u32, u32, bool);

/// A run's time in [`Network::best`]: worked out, or its floor until it is.
#[derive(Debug, Clone, Copy, PartialEq)]
enum Run {
    Known(f32),
    Floor(f32),
}

impl Run {
    /// Worked out: no way is never quicker.
    fn known(seconds: Option<f32>) -> Self {
        Run::Known(seconds.unwrap_or(f32::INFINITY))
    }

    fn seconds(self) -> f32 {
        match self {
            Run::Known(seconds) | Run::Floor(seconds) => seconds,
        }
    }
}

/// Whether a run may be a straight line where the map's navigation graph has no way. Maps
/// without a graph always run straight (and through enclosures' exits).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Lines {
    Allowed,
    NotOverAGraph,
}

/// Hubs considered at each end of a query: the nearest few on the same map.
const NEAR_HUBS: usize = 6;

/// Runs longer than this (straight line, yards) are searched over the navigation graph only
/// when even their straight line beats the other ways there (flights, boats, other hubs):
/// searching every long pair would take long, and long runs are rarely the best way. When
/// searched, as far as it takes: a way the limits cut off was a straight line over the
/// mountains (Sun Rock Retreat to Zoram'gar Outpost, 2550 yards). The player: "There should
/// never be straight paths, if there is I would consider it a bug".
const LONG_RUN: f32 = 2500.0;

/// A run's way over the graph is at least this much of its straight line: ways through
/// portals are scaled back to the walk grid's (`nav::THROUGH_PORTALS`), so a little under it.
const RUN_FLOOR: f32 = 0.8;

/// All-pairs fastest times in place, with `next` the first step of each. Hub counts are small
/// (60 to 90 with the full flight network).
fn floyd_warshall(time: &mut [Vec<f32>], next: &mut [Vec<Option<usize>>]) {
    let n = time.len();
    for k in 0..n {
        for i in 0..n {
            if time[i][k] == f32::INFINITY {
                continue;
            }
            for j in 0..n {
                let through = time[i][k] + time[k][j];
                if through < time[i][j] {
                    time[i][j] = through;
                    next[i][j] = next[i][k];
                }
            }
        }
    }
}

impl Network {
    pub fn new(dataset: &Dataset, params: TravelParams, traveller: &Traveller) -> Self {
        let usable = |faction: Option<Faction>| faction.is_none_or(|f| f == traveller.faction);
        let mut hubs = Vec::new();
        for node in dataset.taxi_nodes.values() {
            let known = match &traveller.flights {
                FlightAccess::All => true,
                FlightAccess::None => false,
                FlightAccess::Known(known) => known.contains(&node.id),
            };
            if known && usable(node.faction) {
                hubs.push(Hub {
                    position: node.position,
                    kind: HubKind::Flight(node.id),
                });
            }
        }
        let dock = |position: Position, hubs: &mut Vec<Hub>| match hubs
            .iter()
            .position(|hub| hub.position == position)
        {
            Some(index) => index,
            None => {
                hubs.push(Hub {
                    position,
                    kind: HubKind::Dock,
                });
                hubs.len() - 1
            }
        };
        let mut transport_edges = Vec::new();
        for transport in &dataset.transports {
            if !usable(transport.faction) {
                continue;
            }
            let from = dock(transport.from, &mut hubs);
            let to = dock(transport.to, &mut hubs);
            let seconds = if transport.kind == model::TransportKind::Portal {
                params.world_portal_seconds
            } else {
                let crossing = match transport.from.distance(&transport.to) {
                    Some(distance) if !transport.loading_screen => {
                        distance / params.transport_speed
                    }
                    _ => params.transport_crossing,
                };
                params.transport_wait + crossing
            };
            transport_edges.push((from, to, seconds, transport.route.clone()));
        }

        let speed = params.run_speed
            * if traveller.mounted {
                1.0 + params.mount_bonus
            } else {
                1.0
            };
        let ramp = if traveller.speed_ramp {
            let ramp = params.plainsrunning;
            // A ramp with no steps (or nonsense values) is no ramp at all.
            let steps = if ramp.step_bonus > 0.0 && ramp.max_bonus > 0.0 {
                (ramp.max_bonus / ramp.step_bonus).round().min(1000.0) as usize
            } else {
                0
            };
            let mut covered = 0.0;
            (0..steps)
                .map(|step| {
                    covered += ramp.step_seconds * speed * (1.0 + ramp.step_bonus * step as f32);
                    covered
                })
                .collect()
        } else {
            Vec::new()
        };
        for (index, teleport) in traveller.teleports.iter().enumerate() {
            hubs.push(Hub {
                position: teleport.to,
                kind: HubKind::Teleport(index),
            });
        }
        let walls = dataset
            .enclosures
            .iter()
            .filter_map(|enclosure| {
                let zone = dataset.zones.get(&enclosure.zone)?;
                let area = if enclosure.outline.is_empty() {
                    Area::Zone(ZoneGrid::new(zone, &dataset.zones, &dataset.zone_hints))
                } else {
                    Area::Outline(
                        enclosure
                            .outline
                            .iter()
                            .map(|[x, y]| {
                                let world = zone.world(*x, *y);
                                [world.x, world.y]
                            })
                            .collect(),
                    )
                };
                let exits = enclosure
                    .exits
                    .iter()
                    .map(|[x, y]| zone.world(*x, *y))
                    .collect();
                Some(Walls {
                    map: zone.map,
                    area,
                    exits,
                    exit_seconds: enclosure.exit_seconds,
                })
            })
            .collect::<Vec<_>>();

        let teleport_zones = traveller
            .teleports
            .iter()
            .map(|teleport| {
                let zone = dataset.zones.get(&teleport.zone?)?;
                Some((
                    zone.map,
                    ZoneGrid::new(zone, &dataset.zones, &dataset.zone_hints),
                ))
            })
            .collect();

        let mut network = Self {
            params,
            graphs: dataset.navigation.clone(),
            opened: dataset
                .navigation
                .iter()
                .map(|graph| graph.opened(|pass| traveller.passes.contains(&pass)))
                .collect(),
            speed,
            ramp,
            walls,
            hubs,
            teleports: traveller.teleports.clone(),
            teleport_zones,
            time: Vec::new(),
            next: Vec::new(),
            direct: Vec::new(),
            flight_next: Vec::new(),
            near: RefCell::default(),
        };
        let hubs = &network.hubs;
        let n = hubs.len();
        let mut time = vec![vec![f32::INFINITY; n]; n];
        let mut next = vec![vec![None; n]; n];
        let mut direct: Vec<Vec<Option<Edge>>> = vec![vec![None; n]; n];
        // Long runs between hubs over the graph wait until the rest is known (`LONG_RUN`).
        let mut far = Vec::new();
        for i in 0..n {
            time[i][i] = 0.0;
            next[i][i] = Some(i);
            for j in 0..n {
                if i == j {
                    continue;
                }
                if network.searched_only_if_quicker(&hubs[i].position, &hubs[j].position) {
                    far.push((i, j));
                } else if let Some(seconds) = network.run_time(&hubs[i].position, &hubs[j].position)
                {
                    time[i][j] = seconds;
                    next[i][j] = Some(j);
                }
            }
        }
        let mut relax = |i: usize, j: usize, seconds: f32, edge: Edge| {
            if seconds < time[i][j] {
                time[i][j] = seconds;
                next[i][j] = Some(j);
                direct[i][j] = Some(edge);
            }
        };
        let index_of = |id: TaxiNodeId| hubs.iter().position(|hub| hub.kind == HubKind::Flight(id));
        // Flights first, on their own: the fastest flight between any two nodes, connections
        // included. Each becomes one step with a single overhead (getting on and off).
        let mut flight_time = vec![vec![f32::INFINITY; n]; n];
        let mut flight_next = vec![vec![None; n]; n];
        for (i, hub) in hubs.iter().enumerate() {
            if matches!(hub.kind, HubKind::Flight(_)) {
                flight_time[i][i] = 0.0;
                flight_next[i][i] = Some(i);
            }
        }
        for path in &dataset.taxi_paths {
            if let (Some(i), Some(j)) = (index_of(path.from), index_of(path.to)) {
                let seconds = path
                    .time
                    .map_or(path.length.value / params.flight_speed, |time| time.value);
                if i != j && seconds < flight_time[i][j] {
                    flight_time[i][j] = seconds;
                    flight_next[i][j] = Some(j);
                }
            }
        }
        floyd_warshall(&mut flight_time, &mut flight_next);
        for (i, row) in flight_time.iter().enumerate() {
            for (j, &seconds) in row.iter().enumerate() {
                if i != j && seconds.is_finite() {
                    relax(i, j, seconds + params.flight_overhead, Edge::Fly);
                }
            }
        }
        for (i, j, seconds, route) in transport_edges {
            relax(i, j, seconds, Edge::Transport(route));
        }
        // A teleport goes from any hub too, off a boat, say: any outside its own zone.
        for (t, hub) in hubs.iter().enumerate() {
            if let HubKind::Teleport(index) = hub.kind {
                let seconds = traveller.teleports[index].seconds;
                for i in (0..n).filter(|&i| i != t) {
                    if !network.in_teleport_zone(index, &hubs[i].position) {
                        relax(i, t, seconds, Edge::Teleport(index));
                    }
                }
            }
        }

        floyd_warshall(&mut time, &mut next);
        // The long runs, where even their straight line beats the way there is now. One that
        // can't improve its own pair can't improve any other either: every way through it
        // is at least as long as going round it.
        let mut added = false;
        for (i, j) in far {
            let (from, to) = (&hubs[i].position, &hubs[j].position);
            if network
                .run_floor(from, to)
                .is_some_and(|floor| floor < time[i][j])
                && let Some(seconds) = network.run_time(from, to)
                && seconds < time[i][j]
            {
                time[i][j] = seconds;
                next[i][j] = Some(j);
                direct[i][j] = None;
                added = true;
            }
        }
        if added {
            floyd_warshall(&mut time, &mut next);
        }
        network.time = time;
        network.next = next;
        network.direct = direct;
        network.flight_next = flight_next;
        network
    }

    pub fn params(&self) -> &TravelParams {
        &self.params
    }

    /// Running time between two points on the same map, with the speed ramp when the
    /// traveller has one: over the navigation graph where there is one, else straight and
    /// through the exits of enclosures.
    pub fn run_time(&self, from: &Position, to: &Position) -> Option<f32> {
        self.run_time_by(from, to, Lines::Allowed)
    }

    /// [`Network::run_time`], with or without straight lines where the map's graph has no way.
    fn run_time_by(&self, from: &Position, to: &Position, lines: Lines) -> Option<f32> {
        let (length, waiting) = self.run_way_by(from, to, lines)?;
        Some(self.seconds_for(length) + waiting)
    }

    /// The way on foot that [`Network::run_time`] times: its length in yards, and the
    /// seconds waited on it (elevators). For someone else's pace, an escorted NPC's.
    pub fn run_way(&self, from: &Position, to: &Position) -> Option<(f32, f32)> {
        self.run_way_by(from, to, Lines::Allowed)
    }

    /// [`Network::run_way`]; with [`Lines::NotOverAGraph`], `None` where the map has a graph
    /// and it has no way (for any piece of the run, through an enclosure's exits).
    fn run_way_by(&self, from: &Position, to: &Position, lines: Lines) -> Option<(f32, f32)> {
        if let Some(walk) = self.walk_length(from, to) {
            return Some((walk.length, walk.riding));
        }
        let line_allowed = |at: &Position| lines == Lines::Allowed || !self.has_graph(at.map);
        let (length, exits, mut waiting) = self.run_path(from, to)?;
        if exits.is_empty() {
            return line_allowed(from).then_some((length * self.params.winding, waiting));
        }
        // Through an enclosure's exits (an elevator, a mesa's ramp): each piece between them
        // over the graph where it has a way, else straight and winding.
        let (mut walked, mut straight) = (0.0, 0.0);
        let mut at = *from;
        for point in exits.iter().chain(std::iter::once(to)) {
            match self.walk_length(&at, point) {
                Some(walk) => {
                    walked += walk.length;
                    waiting += walk.riding;
                }
                None if line_allowed(&at) => straight += at.distance(point)?,
                None => return None,
            }
            at = *point;
        }
        Some((walked + straight * self.params.winding, waiting))
    }

    /// The way on foot over the navigation graph, in yards at running speed and seconds riding
    /// its elevators; `None` without a graph for the map, for long runs, or when the graph
    /// finds no way.
    fn walk_length(&self, from: &Position, to: &Position) -> Option<nav::Walk> {
        let (graph, opened, limit) = self.walk_graph(from, to)?;
        nav::length(graph, (from.x, from.y), (to.x, to.y), limit, opened)
    }

    /// The link when a route's run from `from` to `to` is a ride (an elevator: boarded at
    /// `from`, left at `to`) or through a locked door (with its key): two turns of a way over
    /// the graph. `None` for a walk. Routes' run legs carry every turn of their ways
    /// ([`Network::route`]), so this is how to tell "take the elevator" from "walk there".
    pub fn ride(&self, from: &Position, to: &Position) -> Option<NavLink> {
        if from.map != to.map {
            return None;
        }
        let graph = self.graphs.iter().find(|graph| graph.map == from.map)?;
        nav::ride(graph, (from.x, from.y), (to.x, to.y))
    }

    /// The points the way on foot over the graph turns at, when it has one.
    fn walk_turns(&self, from: &Position, to: &Position) -> Option<Vec<Position>> {
        let (graph, opened, limit) = self.walk_graph(from, to)?;
        let (_, turns) = nav::way(graph, (from.x, from.y), (to.x, to.y), limit, opened)?;
        Some(
            turns
                .into_iter()
                .map(|(x, y)| Position::new(from.map, x, y))
                .collect(),
        )
    }

    /// The graph for a run, and how far to search it: as far as it takes, however winding.
    /// Skull Rock's medallion, 62 yards off in a straight line, is 1706 round by the cave's
    /// mouth; a limit at 1500 drew the straight line.
    /// With the walls the traveller's passes open there.
    fn walk_graph(&self, from: &Position, to: &Position) -> Option<(&NavGraph, u32, f32)> {
        from.distance(to)?;
        let index = self.graphs.iter().position(|graph| graph.map == from.map)?;
        Some((&self.graphs[index], self.opened[index], f32::INFINITY))
    }

    /// A run searched over the graph only when its straight line beats what else there is
    /// (`LONG_RUN`).
    fn searched_only_if_quicker(&self, from: &Position, to: &Position) -> bool {
        from.distance(to)
            .is_some_and(|straight| straight > LONG_RUN && self.has_graph(from.map))
    }

    /// The least a run can take: `RUN_FLOOR` of its straight line at full speed.
    fn run_floor(&self, from: &Position, to: &Position) -> Option<f32> {
        Some(self.seconds_for(from.distance(to)? * RUN_FLOOR))
    }

    /// Straight-line path length, the exits it passes through, and the extra seconds those
    /// exits take (elevators). `None` on another map.
    fn run_path(&self, from: &Position, to: &Position) -> Option<(f32, Vec<Position>, f32)> {
        let direct = from.distance(to)?;
        let leaving = self
            .walls
            .iter()
            .position(|walls| self.contains(walls, from));
        let entering = self.walls.iter().position(|walls| self.contains(walls, to));
        // Compare which enclosure, not the walls themselves: a zone's grid is large.
        if leaving == entering {
            return Some((direct, Vec::new(), 0.0));
        }
        let leaving = leaving.map(|index| &self.walls[index]);
        let entering = entering.map(|index| &self.walls[index]);
        let waiting = leaving.map_or(0.0, |walls| walls.exit_seconds)
            + entering.map_or(0.0, |walls| walls.exit_seconds);
        let outs: Vec<Option<Position>> = match leaving {
            Some(walls) => walls.exits.iter().copied().map(Some).collect(),
            None => vec![None],
        };
        let ins: Vec<Option<Position>> = match entering {
            Some(walls) => walls.exits.iter().copied().map(Some).collect(),
            None => vec![None],
        };
        let mut best: Option<(f32, Vec<Position>)> = None;
        for out in &outs {
            for into in &ins {
                let points: Vec<Position> = [*out, *into].into_iter().flatten().collect();
                let mut at = *from;
                let mut length = 0.0;
                for point in points.iter().chain(std::iter::once(to)) {
                    let Some(step) = at.distance(point) else {
                        length = f32::INFINITY;
                        break;
                    };
                    length += step;
                    at = *point;
                }
                if length.is_finite() && best.as_ref().is_none_or(|(current, _)| length < *current)
                {
                    best = Some((length, points));
                }
            }
        }
        best.map(|(length, points)| (length, points, waiting))
    }

    fn contains(&self, walls: &Walls, position: &Position) -> bool {
        if position.map != walls.map {
            return false;
        }
        match &walls.area {
            Area::Outline(outline) => inside(outline, [position.x, position.y]),
            Area::Zone(grid) => grid.contains(position),
        }
    }

    /// Seconds to run `length` yards from a standstill.
    fn seconds_for(&self, length: f32) -> f32 {
        let Some(&ramp_end) = self.ramp.last() else {
            return length / self.speed;
        };
        let ramp = self.params.plainsrunning;
        if length >= ramp_end {
            let top = self.speed * (1.0 + ramp.max_bonus);
            return self.ramp.len() as f32 * ramp.step_seconds + (length - ramp_end) / top;
        }
        let step = self.ramp.partition_point(|&covered| covered < length);
        let before = if step == 0 { 0.0 } else { self.ramp[step - 1] };
        let speed = self.speed * (1.0 + ramp.step_bonus * step as f32);
        step as f32 * ramp.step_seconds + (length - before) / speed
    }

    /// Fastest travel time, or `None` when `to` can't be reached.
    pub fn time(&self, from: &Position, to: &Position) -> Option<f32> {
        self.best(from, to).map(|(seconds, _)| seconds)
    }

    /// [`Network::best_by`] over ways only, and only when nothing reaches that way, with
    /// straight lines where a graph has no way: a run the graph can't find is never chosen
    /// over a real way, however much shorter its line. Taking Darnassus' portal down to
    /// Rut'theran Village and running a straight line up the trunk to Dolanaar (1,019 yards)
    /// beat walking out of Darnassus.
    fn best(&self, from: &Position, to: &Position) -> Option<(f32, Option<Via>)> {
        self.best_by(from, to, Lines::NotOverAGraph)
            .or_else(|| self.best_by(from, to, Lines::Allowed))
    }

    /// Fastest route with its legs, or `None` when `to` can't be reached.
    pub fn route(&self, from: &Position, to: &Position) -> Option<Route> {
        let (seconds, via) = self.best(from, to)?;
        let mut legs = Vec::new();
        if let Some(Via {
            start,
            end,
            teleported,
        }) = via
        {
            legs.push(match (teleported, &self.hubs[start].kind) {
                (true, HubKind::Teleport(index)) => Leg::Teleport {
                    spell: self.teleports[*index].name.clone(),
                    to: self.hubs[start].position,
                },
                _ => Leg::Run {
                    to: self.hubs[start].position,
                },
            });
            let mut at = start;
            while at != end {
                let step = self.next[at][end]?;
                match &self.direct[at][step] {
                    // A flight, perhaps with connections: one leg per hop.
                    Some(Edge::Fly) => {
                        let mut hop = at;
                        while hop != step {
                            let after = self.flight_next[hop][step]?;
                            if let (HubKind::Flight(a), HubKind::Flight(b)) =
                                (&self.hubs[hop].kind, &self.hubs[after].kind)
                            {
                                legs.push(Leg::Fly { from: *a, to: *b });
                            }
                            hop = after;
                        }
                    }
                    Some(Edge::Transport(route)) => legs.push(Leg::Transport {
                        route: route.clone(),
                        to: self.hubs[step].position,
                    }),
                    Some(Edge::Teleport(index)) => legs.push(Leg::Teleport {
                        spell: self.teleports[*index].name.clone(),
                        to: self.hubs[step].position,
                    }),
                    None => legs.push(Leg::Run {
                        to: self.hubs[step].position,
                    }),
                }
                at = step;
            }
        }
        legs.push(Leg::Run { to: *to });
        legs.dedup();
        // Runs through an enclosure's exit go via the exit, so callers see the real path.
        let mut at = *from;
        let mut expanded = Vec::with_capacity(legs.len());
        let mut straight = Vec::new();
        for leg in legs {
            match leg {
                Leg::Run { to } => {
                    // Over the graph the run turns at the portals it passes; otherwise it
                    // goes through enclosure exits.
                    match self.walk_turns(&at, &to) {
                        Some(turns) => {
                            expanded.extend(turns.into_iter().map(|turn| Leg::Run { to: turn }));
                        }
                        None => {
                            // Through the exits, each piece over the graph where it can be.
                            if let Some((_, exits, _)) = self.run_path(&at, &to) {
                                let mut piece = at;
                                for point in exits.into_iter().chain(std::iter::once(to)) {
                                    match self.walk_turns(&piece, &point) {
                                        Some(turns) => expanded.extend(
                                            turns.into_iter().map(|turn| Leg::Run { to: turn }),
                                        ),
                                        None if piece != point && self.has_graph(piece.map) => {
                                            straight.push((piece, point));
                                        }
                                        None => {}
                                    }
                                    if point != to {
                                        expanded.push(Leg::Run { to: point });
                                    }
                                    piece = point;
                                }
                            }
                        }
                    }
                    expanded.push(Leg::Run { to });
                    at = to;
                }
                Leg::Fly { from, to } => {
                    if let Some(hub) = self.hubs.iter().find(|hub| hub.kind == HubKind::Flight(to))
                    {
                        at = hub.position;
                    }
                    expanded.push(Leg::Fly { from, to });
                }
                Leg::Transport { route, to } => {
                    at = to;
                    expanded.push(Leg::Transport { route, to });
                }
                Leg::Teleport { spell, to } => {
                    at = to;
                    expanded.push(Leg::Teleport { spell, to });
                }
            }
        }
        Some(Route {
            seconds,
            legs: expanded,
            straight,
        })
    }

    /// Whether `position` is inside the zone `teleports[index]` lands in, where it isn't
    /// cast.
    fn in_teleport_zone(&self, index: usize, position: &Position) -> bool {
        self.teleport_zones
            .get(index)
            .and_then(Option::as_ref)
            .is_some_and(|(map, grid)| *map == position.map && grid.contains(position))
    }

    /// Whether the map has a navigation graph.
    fn has_graph(&self, map: model::MapId) -> bool {
        self.graphs.iter().any(|graph| graph.map == map)
    }

    /// Best time, and the hubs used (`None` when running all the way is fastest). A teleport
    /// starts from anywhere, on any map, but its own zone.
    ///
    /// A run searched only if quicker (`LONG_RUN`: to or from a far hub, or all the way) first
    /// counts at its floor (`RUN_FLOOR` of its straight line), which no way over the graph
    /// beats. The best way so far is then worked out for real, its far runs searched, until
    /// the best is all real: a quest on another continent, far from any hub there, costs a
    /// search or two, not one to each of its nearest hubs.
    fn best_by(&self, from: &Position, to: &Position, lines: Lines) -> Option<(f32, Option<Via>)> {
        let mut direct = if self.searched_only_if_quicker(from, to) {
            Run::Floor(self.run_floor(from, to)?)
        } else {
            Run::known(self.run_time_by(from, to, lines))
        };
        let mut starts: Vec<(usize, Run, bool)> = self
            .near(from, lines)
            .into_iter()
            .map(|(hub, run)| (hub, run, false))
            .collect();
        starts.extend(
            self.hubs
                .iter()
                .enumerate()
                .filter_map(|(hub, kind)| match kind.kind {
                    HubKind::Teleport(index) if !self.in_teleport_zone(index, from) => {
                        Some((hub, Run::Known(self.teleports[index].seconds), true))
                    }
                    _ => None,
                }),
        );
        let mut ends = self.near(to, lines);
        loop {
            // The best by what is known: running all the way first, a hub's way when quicker.
            let mut best: Option<(f32, Option<(usize, usize)>)> =
                Some((direct.seconds(), None)).filter(|(seconds, _)| seconds.is_finite());
            for (start, &(i, to_hub, _)) in starts.iter().enumerate() {
                for (end, &(j, from_hub)) in ends.iter().enumerate() {
                    let seconds = to_hub.seconds() + self.time[i][j] + from_hub.seconds();
                    if seconds.is_finite() && best.is_none_or(|(current, _)| seconds < current) {
                        best = Some((seconds, Some((start, end))));
                    }
                }
            }
            let (seconds, via) = best?;
            match via {
                None => match direct {
                    Run::Known(_) => return Some((seconds, None)),
                    Run::Floor(_) => direct = Run::known(self.run_time_by(from, to, lines)),
                },
                Some((start, end)) => {
                    let (i, to_hub, teleported) = starts[start];
                    let (j, from_hub) = ends[end];
                    if let (Run::Known(_), Run::Known(_)) = (to_hub, from_hub) {
                        return Some((
                            seconds,
                            Some(Via {
                                start: i,
                                end: j,
                                teleported,
                            }),
                        ));
                    }
                    if let Run::Floor(_) = to_hub {
                        starts[start].1 =
                            Run::known(self.run_time_by(from, &self.hubs[i].position, lines));
                    }
                    if let Run::Floor(_) = from_hub {
                        ends[end].1 =
                            Run::known(self.run_time_by(&self.hubs[j].position, to, lines));
                    }
                }
            }
        }
    }

    /// The nearest hubs on the same map, with the running time to them: worked out for those
    /// a short run away, a floor for those farther (see [`Network::best`]).
    fn near(&self, position: &Position, lines: Lines) -> Vec<(usize, Run)> {
        let key = (
            position.map.0,
            position.x.to_bits(),
            position.y.to_bits(),
            lines == Lines::Allowed,
        );
        if let Some(found) = self.near.borrow().get(&key) {
            return found.clone();
        }
        let found = self.find_near(position, lines);
        self.near.borrow_mut().insert(key, found.clone());
        found
    }

    /// [`Network::near`], worked out.
    fn find_near(&self, position: &Position, lines: Lines) -> Vec<(usize, Run)> {
        // Candidates by straight distance first, so only a few running times are worked out.
        let mut candidates: Vec<(usize, f32)> = self
            .hubs
            .iter()
            .enumerate()
            .filter_map(|(index, hub)| Some((index, position.distance(&hub.position)?)))
            .collect();
        candidates.sort_by(|a, b| a.1.total_cmp(&b.1).then(a.0.cmp(&b.0)));
        candidates.truncate(NEAR_HUBS * 2);
        let mut near: Vec<(usize, Run)> = candidates
            .into_iter()
            .filter_map(|(index, _)| {
                let hub = &self.hubs[index].position;
                if self.searched_only_if_quicker(position, hub) {
                    Some((index, Run::Floor(self.run_floor(position, hub)?)))
                } else {
                    Some((index, Run::Known(self.run_time_by(position, hub, lines)?)))
                }
            })
            .collect();
        // Floors are kept whatever they are: they may still turn out quicker.
        if near.iter().all(|(_, run)| matches!(run, Run::Known(_))) {
            near.sort_by(|a, b| a.1.seconds().total_cmp(&b.1.seconds()).then(a.0.cmp(&b.0)));
            near.truncate(NEAR_HUBS);
        }
        near
    }
}

#[cfg(test)]
mod tests {
    use model::ItemId;
    use model::MapId;

    use super::*;

    fn traveller(flights: FlightAccess) -> Traveller {
        Traveller {
            faction: Faction::Alliance,
            mounted: false,
            flights,
            speed_ramp: false,
            teleports: Vec::new(),
            passes: Vec::new(),
        }
    }

    #[test]
    fn a_teleport_goes_from_anywhere() {
        let data = model::fixture::thornvale();
        let brookmere = at(1400.0, 300.0);
        let highport = at(6000.0, 2000.0);
        let spell = Teleport {
            name: "Teleport: Highport".to_owned(),
            to: at(5980.0, 2020.0),
            seconds: 25.0,
            zone: Some(UiMapId(9002)),
        };
        let network = Network::new(
            &data,
            TravelParams::default(),
            &Traveller {
                teleports: vec![spell.clone()],
                ..traveller(FlightAccess::None)
            },
        );
        let route = network.route(&brookmere, &highport).expect("route");
        assert_eq!(
            route.legs.first(),
            Some(&Leg::Teleport {
                spell: spell.name.clone(),
                to: spell.to
            })
        );
        // The cast, then about 28 yards on foot.
        assert!(
            route.seconds > 25.0 && route.seconds < 35.0,
            "{}",
            route.seconds
        );
        // Short trips still run.
        let near = network
            .route(&brookmere, &at(1500.0, 300.0))
            .expect("route");
        assert!(near.legs.iter().all(|leg| matches!(leg, Leg::Run { .. })));
        // Across Highport itself it isn't cast, though the run is long: from its landing,
        // 25 s and about 180 s on foot; all the way on foot, about 360 s.
        let across = network
            .route(&at(5100.0, 1100.0), &at(6900.0, 2900.0))
            .expect("route");
        assert!(
            across.legs.iter().all(|leg| matches!(leg, Leg::Run { .. })),
            "{:?}",
            across.legs
        );
        // Without its zone, it would be.
        let anywhere = Network::new(
            &data,
            TravelParams::default(),
            &Traveller {
                teleports: vec![Teleport {
                    zone: None,
                    ..spell.clone()
                }],
                ..traveller(FlightAccess::None)
            },
        );
        let across = anywhere
            .route(&at(5100.0, 1100.0), &at(6900.0, 2900.0))
            .expect("route");
        assert!(matches!(across.legs.first(), Some(Leg::Teleport { .. })));
    }

    fn at(x: f32, y: f32) -> Position {
        Position::new(MapId(0), x, y)
    }

    #[test]
    fn short_trips_run() {
        let data = model::fixture::thornvale();
        let network = Network::new(
            &data,
            TravelParams::default(),
            &traveller(FlightAccess::All),
        );
        let route = network
            .route(&at(400.0, 400.0), &at(600.0, 300.0))
            .expect("route");
        assert_eq!(
            route.legs,
            vec![Leg::Run {
                to: at(600.0, 300.0)
            }]
        );
        // ~224 yards × 1.3 winding / 7 yd/s.
        assert!((route.seconds - 41.5).abs() < 0.5, "{}", route.seconds);
    }

    #[test]
    fn long_trips_fly_when_allowed() {
        let data = model::fixture::thornvale();
        let brookmere = at(1400.0, 300.0);
        let highport = at(6000.0, 2000.0);

        let flying = Network::new(
            &data,
            TravelParams::default(),
            &traveller(FlightAccess::All),
        );
        let route = flying.route(&brookmere, &highport).expect("route");
        assert!(route.legs.contains(&Leg::Fly {
            from: TaxiNodeId(901),
            to: TaxiNodeId(902),
        }));
        // Measured 172 s flight + overhead + short runs at both ends.
        assert!(
            route.seconds > 187.0 && route.seconds < 200.0,
            "{}",
            route.seconds
        );

        // Without flights the boat (or the long run) is the way; both are slower.
        let grounded = Network::new(
            &data,
            TravelParams::default(),
            &traveller(FlightAccess::None),
        );
        let slow = grounded.time(&brookmere, &highport).expect("reachable");
        assert!(slow > route.seconds, "{slow} vs {}", route.seconds);
    }

    #[test]
    fn connecting_flights_pay_the_overhead_once() {
        let mut data = model::fixture::thornvale();
        // Brookmere → Highport goes on to a third node far away, with no direct flight.
        data.taxi_nodes.insert(
            TaxiNodeId(903),
            model::TaxiNode {
                id: TaxiNodeId(903),
                name: "Far Reach".into(),
                position: at(12000.0, 2020.0),
                faction: Some(Faction::Alliance),
            },
        );
        data.taxi_paths.push(model::TaxiPath {
            from: TaxiNodeId(902),
            to: TaxiNodeId(903),
            length: model::Sourced::new(6000.0, model::Source::Fixture),
            time: Some(model::Sourced::new(200.0, model::Source::Fixture)),
        });
        let params = TravelParams::default();
        let network = Network::new(&data, params, &traveller(FlightAccess::All));
        let route = network
            .route(&at(1380.0, 280.0), &at(12000.0, 2020.0))
            .expect("route");
        let hops: Vec<&Leg> = route
            .legs
            .iter()
            .filter(|leg| matches!(leg, Leg::Fly { .. }))
            .collect();
        assert_eq!(
            hops,
            [
                &Leg::Fly {
                    from: TaxiNodeId(901),
                    to: TaxiNodeId(902)
                },
                &Leg::Fly {
                    from: TaxiNodeId(902),
                    to: TaxiNodeId(903)
                }
            ]
        );
        // Both flights' measured times and one overhead: the runs at the ends are zero.
        let expected = 172.0 + 200.0 + params.flight_overhead;
        assert!((route.seconds - expected).abs() < 0.01, "{}", route.seconds);
    }

    #[test]
    fn faction_limits_transports() {
        let data = model::fixture::thornvale();
        let horde = Traveller {
            faction: Faction::Horde,
            mounted: false,
            flights: FlightAccess::None,
            speed_ramp: false,
            teleports: Vec::new(),
            passes: Vec::new(),
        };
        // The Highport → Brookmere boat is Alliance-only; Horde must run back.
        let network = Network::new(&data, TravelParams::default(), &horde);
        let route = network
            .route(&at(6050.0, 2050.0), &at(1550.0, 420.0))
            .expect("route");
        assert!(
            !route
                .legs
                .iter()
                .any(|leg| matches!(leg, Leg::Transport { .. }))
        );
    }

    #[test]
    fn a_portal_costs_its_loading_screen_not_a_wait() {
        let mut data = model::fixture::thornvale();
        // A portal from Brookmere's square to Highport's docks, 4,800 yards east.
        let (square, docks) = (at(1400.0, 300.0), at(6000.0, 2000.0));
        data.transports.push(model::Transport {
            kind: model::TransportKind::Portal,
            route: "Brookmere - Highport portal".to_owned(),
            from: square,
            to: docks,
            faction: None,
            faction_source: None,
            npc: None,
            loading_screen: false,
        });
        let params = TravelParams::default();
        let network = Network::new(&data, params, &traveller(FlightAccess::None));
        let route = network.route(&square, &docks).expect("route");
        assert!(
            route
                .legs
                .iter()
                .any(|leg| matches!(leg, Leg::Transport { route, .. } if route == "Brookmere - Highport portal")),
            "{route:?}"
        );
        // Stepped straight through: no boat's wait, no crossing.
        assert!(
            (route.seconds - params.world_portal_seconds).abs() < 1.0,
            "{} s",
            route.seconds
        );
    }

    #[test]
    fn a_ride_through_a_loading_screen_is_timed_like_one_between_maps() {
        let data = model::fixture::thornvale();
        // A zeppelin from Brookmere's square to Highport's docks, both on one map but out of
        // sight between (Grom'gol's to Undercity), and one in sight all the way beside it.
        let (square, docks) = (at(1400.0, 300.0), at(6000.0, 2000.0));
        let zeppelin = |route: &str, loading_screen| model::Transport {
            kind: model::TransportKind::Zeppelin,
            route: route.to_owned(),
            from: square,
            to: docks,
            faction: None,
            faction_source: None,
            npc: None,
            loading_screen,
        };
        let params = TravelParams::default();
        let ride = |transport| {
            let mut data = data.clone();
            data.transports.push(transport);
            let network = Network::new(&data, params, &traveller(FlightAccess::None));
            network.route(&square, &docks).expect("route").seconds
        };
        let in_sight = ride(zeppelin("In sight", false));
        let through = ride(zeppelin("Through", true));
        // The wait and the crossing between maps; not the 4,900 yards at the ship's speed.
        assert!(
            (through - params.transport_wait - params.transport_crossing).abs() < 1.0,
            "{through} s"
        );
        let distance = square.distance(&docks).unwrap_or_default();
        assert!(
            (in_sight - params.transport_wait - distance / params.transport_speed).abs() < 1.0,
            "{in_sight} s"
        );
    }

    #[test]
    fn mounted_is_faster() {
        let data = model::fixture::thornvale();
        let walking = Network::new(
            &data,
            TravelParams::default(),
            &traveller(FlightAccess::None),
        );
        let riding = Network::new(
            &data,
            TravelParams::default(),
            &Traveller {
                mounted: true,
                ..traveller(FlightAccess::None)
            },
        );
        let (a, b) = (at(0.0, 0.0), at(700.0, 0.0));
        let ratio = walking.time(&a, &b).expect("walk") / riding.time(&a, &b).expect("ride");
        assert!((ratio - 1.6).abs() < 1e-4);
    }

    #[test]
    fn plainsrunning_builds_up_speed() {
        let data = model::fixture::thornvale();
        let plain = Network::new(
            &data,
            TravelParams::default(),
            &traveller(FlightAccess::None),
        );
        let tauren = Network::new(
            &data,
            TravelParams::default(),
            &Traveller {
                speed_ramp: true,
                ..traveller(FlightAccess::None)
            },
        );
        // The first 5 s are at normal speed.
        assert!((tauren.seconds_for(35.0) - 5.0).abs() < 1e-3);
        assert!((plain.seconds_for(35.0) - 5.0).abs() < 1e-3);
        // 30 steps of 5 s: 35 × (30 + 0.02 × 435) = 1354.5 yards in 150 s, then +60%.
        assert!((tauren.seconds_for(1354.5) - 150.0).abs() < 1e-2);
        assert!((tauren.seconds_for(1354.5 + 112.0) - 160.0).abs() < 1e-2);
        assert!(plain.seconds_for(1354.5) > 190.0);

        // A ramp without steps is no ramp, not an endless one.
        let mut params = TravelParams::default();
        params.plainsrunning.step_bonus = 0.0;
        let flat = Network::new(
            &data,
            params,
            &Traveller {
                speed_ramp: true,
                ..traveller(FlightAccess::None)
            },
        );
        assert!((flat.seconds_for(700.0) - plain.seconds_for(700.0)).abs() < 1e-3);
    }

    #[test]
    fn enclosures_are_left_through_their_exits() {
        let mut data = model::fixture::thornvale();
        // A mesa around the abbey with one ramp to the west.
        data.enclosures.push(model::Enclosure {
            name: "Abbey mesa".to_owned(),
            zone: model::UiMapId(9001),
            outline: vec![[15.0, 30.0], [25.0, 30.0], [25.0, 50.0], [15.0, 50.0]],
            exits: vec![[10.0, 40.0]],
            exit_seconds: 0.0,
            source: model::Source::Fixture,
            note: String::new(),
        });
        let network = Network::new(
            &data,
            TravelParams::default(),
            &traveller(FlightAccess::None),
        );
        let (zone, ..) = data.zone_at(&at(400.0, 400.0)).expect("Thornvale");
        let ramp = zone.world(10.0, 40.0);
        let abbey = at(400.0, 400.0);
        let east = at(700.0, 400.0);
        let route = network.route(&abbey, &east).expect("route");
        assert_eq!(
            route.legs,
            vec![Leg::Run { to: ramp }, Leg::Run { to: east }]
        );
        let around =
            abbey.distance(&ramp).expect("same map") + ramp.distance(&east).expect("same map");
        assert!(
            (route.seconds - around * 1.3 / 7.0).abs() < 0.1,
            "{}",
            route.seconds
        );
        // Inside the mesa, paths are direct.
        let nearby = at(420.0, 420.0);
        assert_eq!(
            network.route(&abbey, &nearby).expect("route").legs,
            vec![Leg::Run { to: nearby }]
        );
    }

    #[test]
    fn a_whole_zone_can_be_an_enclosure() {
        let mut data = model::fixture::thornvale();
        // Highport as a town on a cliff, with an elevator down to the west.
        data.enclosures.push(model::Enclosure {
            name: "Highport cliff".to_owned(),
            zone: model::UiMapId(9002),
            outline: Vec::new(),
            exits: vec![[0.0, 50.0]],
            exit_seconds: 20.0,
            source: model::Source::Fixture,
            note: String::new(),
        });
        let network = Network::new(
            &data,
            TravelParams::default(),
            &traveller(FlightAccess::None),
        );
        let highport = data.zones.get(&model::UiMapId(9002)).expect("Highport");
        let (dock, elevator) = (highport.world(50.0, 50.0), highport.world(0.0, 50.0));
        let outside = Position::new(MapId(0), elevator.x - 300.0, elevator.y);
        let route = network.route(&dock, &outside).expect("route");
        assert!(
            route.legs.contains(&Leg::Run { to: elevator }),
            "{:?}",
            route.legs
        );
        let walk = network.run_time(&dock, &outside).expect("same map");
        let around = (dock.distance(&elevator).expect("map") + 300.0) * 1.3 / 7.0;
        assert!(
            (walk - around - 20.0).abs() < 0.1,
            "{walk} vs {around} + 20"
        );
    }

    #[test]
    fn a_locked_door_opens_for_a_traveller_with_its_key() -> testresult::TestResult {
        use model::navigation::HALF_MAP;
        // The elevator up to the place of its own is a locked door instead.
        let key = ItemId(5396);
        let mut graph = nav::tests::with_elevator()?;
        for link in &mut graph.links {
            link.pass = Some(Pass::Key(key));
        }
        let mut data = model::fixture::thornvale();
        data.navigation.push(std::rc::Rc::new(graph));
        let point =
            |south: f32, east: f32| Position::new(MapId(1), HALF_MAP - south, HALF_MAP - east);
        let (place, east) = (point(25.0, 25.0), point(25.0, 125.0));
        let holder = Traveller {
            passes: vec![Pass::Key(key)],
            ..traveller(FlightAccess::None)
        };
        let network = Network::new(&data, TravelParams::default(), &holder);
        let route = network.route(&place, &east).ok_or("a route")?;
        assert!(route.straight.is_empty(), "{:?}", route.straight);
        let runs: Vec<Position> = route
            .legs
            .iter()
            .filter_map(|leg| match leg {
                Leg::Run { to } => Some(*to),
                _ => None,
            })
            .collect();
        let doors: Vec<Option<Pass>> = runs
            .windows(2)
            .filter_map(|pair| network.ride(&pair[0], &pair[1]).map(|link| link.pass))
            .collect();
        assert_eq!(doors, vec![Some(Pass::Key(key))], "{:?}", route.legs);
        // Without the key there is no way through it: at most a straight line, marked.
        let shut = Network::new(
            &data,
            TravelParams::default(),
            &traveller(FlightAccess::None),
        );
        assert!(
            shut.route(&place, &east)
                .is_none_or(|route| !route.straight.is_empty())
        );
        Ok(())
    }

    #[test]
    fn a_route_by_elevator_marks_the_ride() -> testresult::TestResult {
        use model::navigation::HALF_MAP;
        let mut data = model::fixture::thornvale();
        data.navigation
            .push(std::rc::Rc::new(nav::tests::with_elevator()?));
        let network = Network::new(
            &data,
            TravelParams::default(),
            &traveller(FlightAccess::None),
        );
        let point =
            |south: f32, east: f32| Position::new(MapId(1), HALF_MAP - south, HALF_MAP - east);
        // From the place of its own, joined only by the elevator, to the east cluster.
        let route = network
            .route(&point(25.0, 25.0), &point(25.0, 125.0))
            .ok_or("a route")?;
        let runs: Vec<Position> = route
            .legs
            .iter()
            .filter_map(|leg| match leg {
                Leg::Run { to } => Some(*to),
                _ => None,
            })
            .collect();
        let rides: Vec<f32> = runs
            .windows(2)
            .filter_map(|pair| network.ride(&pair[0], &pair[1]).map(|link| link.seconds))
            .collect();
        assert_eq!(rides, vec![20.0], "{:?}", route.legs);
        // The ride's seconds are in the route's time, on top of the walk.
        assert!(route.seconds > 20.0, "{}", route.seconds);
        assert!(route.straight.is_empty(), "{:?}", route.straight);
        Ok(())
    }

    #[test]
    fn a_long_run_goes_over_the_graph() -> testresult::TestResult {
        use model::navigation::HALF_MAP;
        // The nav tests' graph 30 times over: 4500 yards in a straight line from the west
        // cluster's walled-in part to the east cluster, round the wall through the portal.
        let mut data = model::fixture::thornvale();
        data.navigation
            .push(std::rc::Rc::new(nav::tests::graph_scaled(30.0)));
        let network = Network::new(
            &data,
            TravelParams::default(),
            &traveller(FlightAccess::None),
        );
        let point = |south: f32, east: f32| {
            Position::new(MapId(1), HALF_MAP - south * 30.0, HALF_MAP - east * 30.0)
        };
        let (from, to) = (point(25.0, 25.0), point(25.0, 175.0));
        assert!(from.distance(&to).ok_or("same map")? > LONG_RUN);
        let route = network.route(&from, &to).ok_or("a route")?;
        assert!(route.straight.is_empty(), "{:?}", route.straight);
        assert!(
            route.legs.contains(&Leg::Run {
                to: point(50.0, 99.0)
            }),
            "through the portal: {:?}",
            route.legs
        );
        let way = nav::length(
            &network.graphs[0],
            (from.x, from.y),
            (to.x, to.y),
            f32::INFINITY,
            0,
        )
        .ok_or("over the graph")?;
        assert!(
            (route.seconds - way.length / 7.0).abs() < 0.1,
            "{} vs {}",
            route.seconds,
            way.length / 7.0
        );
        Ok(())
    }

    #[test]
    fn a_way_through_a_portal_beats_a_straight_line_the_graph_has_no_way_for() {
        use model::navigation::HALF_MAP;
        // The nav tests' graph 30 times over, with nothing across the clusters' border: two
        // islands, as Rut'theran Village and the top of Teldrassil are.
        let mut graph = nav::tests::graph_scaled(30.0);
        graph.edges.clear();
        graph.edge_start = vec![0; graph.nodes.len() + 1];
        let point = |south: f32, east: f32| {
            Position::new(MapId(1), HALF_MAP - south * 30.0, HALF_MAP - east * 30.0)
        };
        // 1,500 yards apart in a straight line, one on each island.
        let (from, to) = (point(25.0, 75.0), point(25.0, 125.0));
        let mut data = model::fixture::thornvale();
        data.navigation.push(std::rc::Rc::new(graph));
        let walking = traveller(FlightAccess::None);
        // No other way: the straight line it was, reported as one.
        let network = Network::new(&data, TravelParams::default(), &walking);
        let line = network
            .route(&from, &to)
            .expect("a straight line, as a last resort");
        assert_eq!(line.straight.len(), 1, "{line:?}");
        // A portal 1,500 yards south on each island: a real way about twice as long as the line.
        data.transports.push(model::Transport {
            kind: model::TransportKind::Portal,
            route: "Island portal".to_owned(),
            from: point(75.0, 75.0),
            to: point(75.0, 125.0),
            faction: None,
            faction_source: None,
            npc: None,
            loading_screen: false,
        });
        let network = Network::new(&data, TravelParams::default(), &walking);
        let route = network.route(&from, &to).expect("through the portal");
        assert!(route.straight.is_empty(), "{:?}", route.straight);
        assert!(
            route
                .legs
                .iter()
                .any(|leg| matches!(leg, Leg::Transport { route, .. } if route == "Island portal")),
            "{:?}",
            route.legs
        );
        assert!(
            route.seconds > line.seconds,
            "{} vs {}",
            route.seconds,
            line.seconds
        );
        assert_eq!(network.time(&from, &to), Some(route.seconds));
    }

    #[test]
    fn runs_out_of_an_enclosure_go_on_over_the_graph() {
        use model::navigation::HALF_MAP;
        let mut data = model::fixture::thornvale();
        // The nav tests' graph (two clusters, a wall in the west one), and a zone over it.
        data.navigation.push(std::rc::Rc::new(nav::tests::graph()));
        data.zones.insert(
            model::UiMapId(9100),
            model::Zone {
                id: model::UiMapId(9100),
                name: "Graph test".to_owned(),
                map: MapId(1),
                origin: [HALF_MAP, HALF_MAP],
                right: [HALF_MAP, HALF_MAP - 200.0],
                down: [HALF_MAP - 200.0, HALF_MAP],
            },
        );
        // A cliff south of the graph, with its way down into the west cluster's east part.
        data.enclosures.push(model::Enclosure {
            name: "Cliff".to_owned(),
            zone: model::UiMapId(9100),
            outline: vec![[0.0, 50.0], [30.0, 50.0], [30.0, 95.0], [0.0, 95.0]],
            exits: vec![[37.5, 37.5]],
            exit_seconds: 0.0,
            source: model::Source::Fixture,
            note: String::new(),
        });
        let network = Network::new(
            &data,
            TravelParams::default(),
            &traveller(FlightAccess::None),
        );
        let point =
            |south: f32, east: f32| Position::new(MapId(1), HALF_MAP - south, HALF_MAP - east);
        let (top, exit, east) = (point(150.0, 30.0), point(75.0, 75.0), point(25.0, 125.0));
        // Off the graph up there: to the exit straight, then on over the graph, through the
        // portal.
        let route = network.route(&top, &east).expect("route");
        // That piece is a straight line where the map has a graph: reported.
        assert_eq!(route.straight, vec![(top, exit)]);
        let portal = point(50.0, 99.0);
        assert_eq!(
            route.legs,
            vec![
                Leg::Run { to: exit },
                Leg::Run { to: portal },
                Leg::Run { to: east },
            ]
        );
        let down = top.distance(&exit).expect("same map") * 1.3;
        let on = nav::length(
            &network.graphs[0],
            (exit.x, exit.y),
            (east.x, east.y),
            10_000.0,
            0,
        )
        .expect("over the graph")
        .length;
        assert!(
            (route.seconds - (down + on) / 7.0).abs() < 0.1,
            "{} vs {}",
            route.seconds,
            (down + on) / 7.0
        );
    }

    #[test]
    fn other_maps_need_a_connection() {
        let data = model::fixture::thornvale();
        let network = Network::new(
            &data,
            TravelParams::default(),
            &traveller(FlightAccess::All),
        );
        let elsewhere = Position::new(MapId(1), 0.0, 0.0);
        assert_eq!(network.time(&at(0.0, 0.0), &elsewhere), None);
    }
}

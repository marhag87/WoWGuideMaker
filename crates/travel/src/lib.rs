//! Travel times between world positions: running, flights, boats and zeppelins.
//!
//! A [`Network`] is built once per traveller situation (faction, mounted or not, which flight
//! points are known). It precomputes the fastest time between every pair of hubs (flight
//! nodes and transport docks), so a query is: run to a nearby hub, take the best hub-to-hub
//! connection, run to the target, or simply run the whole way.
//!
//! Pure and deterministic; builds for `wasm32-unknown-unknown`.

use std::collections::BTreeSet;

use model::Dataset;
use model::Faction;
use model::MapId;
use model::Position;
use model::TaxiNodeId;
use model::UiMapId;
use model::Zone;
use model::ZoneHints;
use model::enclosure::inside;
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
    /// Crossing time for a transport between different maps (no distance to measure).
    pub transport_crossing: f32,
    /// Transport speed for crossings on one map, yards per second.
    pub transport_speed: f32,
    /// Forever's Tauren racial Plainsrunning, for travellers with `speed_ramp`.
    #[serde(default)]
    pub plainsrunning: SpeedRamp,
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

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Traveller {
    pub faction: Faction,
    pub mounted: bool,
    pub flights: FlightAccess,
    /// Running speed builds up with `TravelParams::plainsrunning` (Tauren on foot).
    #[serde(default)]
    pub speed_ramp: bool,
}

/// One part of a route.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub enum Leg {
    Run { to: Position },
    Fly { from: TaxiNodeId, to: TaxiNodeId },
    Transport { route: String, to: Position },
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Route {
    pub seconds: f32,
    pub legs: Vec<Leg>,
}

#[derive(Debug, Clone, PartialEq)]
enum HubKind {
    Flight(TaxiNodeId),
    Dock,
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
    speed: f32,
    /// With a speed ramp: the distance covered by the end of each ramp step, from a standstill.
    ramp: Vec<f32>,
    walls: Vec<Walls>,
    hubs: Vec<Hub>,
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
}

/// Hubs considered at each end of a query: the nearest few on the same map.
const NEAR_HUBS: usize = 6;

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
            let crossing = transport
                .from
                .distance(&transport.to)
                .map_or(params.transport_crossing, |distance| {
                    distance / params.transport_speed
                });
            transport_edges.push((
                from,
                to,
                params.transport_wait + crossing,
                transport.route.clone(),
            ));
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

        let mut network = Self {
            params,
            speed,
            ramp,
            walls,
            hubs,
            time: Vec::new(),
            next: Vec::new(),
            direct: Vec::new(),
            flight_next: Vec::new(),
        };
        let hubs = &network.hubs;
        let n = hubs.len();
        let mut time = vec![vec![f32::INFINITY; n]; n];
        let mut next = vec![vec![None; n]; n];
        let mut direct: Vec<Vec<Option<Edge>>> = vec![vec![None; n]; n];
        for i in 0..n {
            time[i][i] = 0.0;
            next[i][i] = Some(i);
            for j in 0..n {
                if i != j
                    && let Some(seconds) = network.run_time(&hubs[i].position, &hubs[j].position)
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

        floyd_warshall(&mut time, &mut next);
        network.time = time;
        network.next = next;
        network.direct = direct;
        network.flight_next = flight_next;
        network
    }

    pub fn params(&self) -> &TravelParams {
        &self.params
    }

    /// Running time between two points on the same map: through the exits of enclosures, and
    /// with the speed ramp when the traveller has one.
    pub fn run_time(&self, from: &Position, to: &Position) -> Option<f32> {
        let (length, _, waiting) = self.run_path(from, to)?;
        Some(self.seconds_for(length * self.params.winding) + waiting)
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

    /// Fastest route with its legs, or `None` when `to` can't be reached.
    pub fn route(&self, from: &Position, to: &Position) -> Option<Route> {
        let (seconds, via) = self.best(from, to)?;
        let mut legs = Vec::new();
        if let Some((start, end)) = via {
            legs.push(Leg::Run {
                to: self.hubs[start].position,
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
        for leg in legs {
            match leg {
                Leg::Run { to } => {
                    if let Some((_, exits, _)) = self.run_path(&at, &to) {
                        expanded.extend(exits.into_iter().map(|exit| Leg::Run { to: exit }));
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
            }
        }
        Some(Route {
            seconds,
            legs: expanded,
        })
    }

    /// Best time, and the hubs used (`None` when running all the way is fastest).
    fn best(&self, from: &Position, to: &Position) -> Option<(f32, Option<(usize, usize)>)> {
        let mut best: Option<(f32, Option<(usize, usize)>)> =
            self.run_time(from, to).map(|seconds| (seconds, None));
        let starts = self.near(from);
        let ends = self.near(to);
        for &(i, to_hub) in &starts {
            for &(j, from_hub) in &ends {
                let seconds = to_hub + self.time[i][j] + from_hub;
                if seconds.is_finite() && best.is_none_or(|(current, _)| seconds < current) {
                    best = Some((seconds, Some((i, j))));
                }
            }
        }
        best
    }

    /// The nearest hubs on the same map, with the running time to them.
    fn near(&self, position: &Position) -> Vec<(usize, f32)> {
        let mut near: Vec<(usize, f32)> = self
            .hubs
            .iter()
            .enumerate()
            .filter_map(|(index, hub)| Some((index, self.run_time(position, &hub.position)?)))
            .collect();
        near.sort_by(|a, b| a.1.total_cmp(&b.1).then(a.0.cmp(&b.0)));
        near.truncate(NEAR_HUBS);
        near
    }
}

#[cfg(test)]
mod tests {
    use model::MapId;

    use super::*;

    fn traveller(flights: FlightAccess) -> Traveller {
        Traveller {
            faction: Faction::Alliance,
            mounted: false,
            flights,
            speed_ramp: false,
        }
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

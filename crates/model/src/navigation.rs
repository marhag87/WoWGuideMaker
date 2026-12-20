//! The navigation graph: how to get around a continent on foot, built offline from the game
//! client's terrain and models (`wgm terrain graph`, see `docs/pathfinding.md`).
//!
//! The map is cut into square clusters. Where two neighbouring clusters connect, each side
//! gets a portal node; edges join the two portals of an entrance, and every pair of portals
//! within a cluster that the walk grid connects. Each cluster also has a few sample spots
//! with the cost from each to its portals and back, so a point is located without the walk
//! grid itself.
//!
//! Costs and lengths are in yards at running speed: a yard swum counts as more than a yard
//! (swimming is slower). The cost adds the players' preferences (going round hills rather
//! than over, avoiding jumps); the length is plain travel, for times. Routing over the graph
//! lives in `travel`; this is the data.
//!
//! Each edge within a cluster also keeps the shape of its way (the points it turns at, to
//! within a few yards), so a route can be drawn as it goes.
//!
//! Rides the terrain doesn't show (elevators: the cars move, so the walk grid has only their
//! shafts) are links: an edge between the floors a ride stops at, taking seconds rather than
//! yards ([`NavLink`]). So are locked doors a key opens (the Searing Gorge gate): the doorway
//! is walled off, and a link with the key joins its two sides, taken only by those holding it.
//! Timbermaw Hold's tunnels are walled off the same way at each mouth, their links taken only
//! by those standing high enough with the furbolgs ([`Pass::Standing`]).
//!
//! The graph is large, so it serializes as one binary block (base64 text in RON).

use std::cell::RefCell;
use std::collections::BTreeMap;
use std::collections::HashMap;
use std::fmt;
use std::rc::Rc;

use serde::Deserialize;
use serde::Deserializer;
use serde::Serialize;
use serde::Serializer;

use crate::ids::FactionId;
use crate::ids::ItemId;
use crate::ids::MapId;
use crate::position::yards;
use crate::reputation::Standing;

/// Yards from the map's centre to its north-west corner (32 tiles of 533⅓ yards).
pub const HALF_MAP: f32 = 32.0 * 1600.0 / 3.0;
/// A sample or portal cost that can't be made.
const UNREACHABLE: u16 = u16::MAX;
/// Stored costs are quarter yards.
const COST_STEP: f32 = 0.25;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct NavNode {
    pub x: f32,
    pub y: f32,
    pub z: f32,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct NavEdge {
    pub to: u32,
    /// With the players' preferences, for choosing the way.
    pub cost: f32,
    /// Plain travel, for times.
    pub length: f32,
}

/// A ride between two floors the terrain doesn't join (an elevator), or a locked door's two
/// sides: also an edge of the graph, from node `from` to node `to`, with no length and a cost
/// of the ride's seconds at [`LINK_PACE`]. Both are portals of their clusters, so ways reach
/// them as any portal.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct NavLink {
    pub from: u32,
    pub to: u32,
    /// Waiting for it and riding it; unlocking and opening a door.
    pub seconds: f32,
    /// A locked door's key, or the standing a way needs: ways take the link only with it
    /// ([`NavGraph::passes`]).
    pub pass: Option<Pass>,
}

/// What lets one through a wall in the graph ([`NavLink::pass`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub enum Pass {
    /// A locked door's key: the Key to Searing Gorge. Whoever holds it opens the door for the
    /// group.
    Key(ItemId),
    /// A standing with a faction, at least: Timbermaw Hold's furbolgs let those Unfriendly and
    /// above through their tunnels. Everyone in the group needs it.
    Standing(FactionId, Standing),
}

/// Yards a second of riding costs when choosing ways: running speed.
pub const LINK_PACE: f32 = 7.0;

impl NavLink {
    /// The edge standing for the link.
    pub fn edge(&self) -> NavEdge {
        NavEdge {
            to: self.to,
            cost: self.seconds * LINK_PACE,
            length: 0.0,
        }
    }
}

/// A spot in a cluster, standing for the points around it.
#[derive(Clone, Debug, PartialEq)]
pub struct NavSample {
    pub x: f32,
    pub y: f32,
    /// Which connected part of the cluster the spot is in (spots in the same part can see
    /// each other's ground); `u16::MAX` when the spot has no ground.
    pub component: u16,
    /// Cost from the spot to each of the cluster's portals, in quarter yards.
    to_portals: Vec<u16>,
    /// Cost from each portal to the spot.
    from_portals: Vec<u16>,
    /// Joined to the graph once, but every portal it reached, or every one reaching it, was
    /// cut off from the rest of the graph both ways and pruned ([`NavGraph::prune`]): a
    /// mountain top, a small place of its own. Routing passes it over for the nearest joined
    /// spot (it counted as joined before the floors under the terrain).
    cut_off: bool,
}

impl NavSample {
    pub fn new(
        x: f32,
        y: f32,
        component: u16,
        to_portals: &[Option<f32>],
        from_portals: &[Option<f32>],
    ) -> Self {
        let pack = |costs: &[Option<f32>]| {
            costs
                .iter()
                .map(|cost| {
                    cost.map_or(UNREACHABLE, |cost| {
                        ((cost / COST_STEP).round()).min(f32::from(UNREACHABLE - 1)) as u16
                    })
                })
                .collect()
        };
        Self {
            x,
            y,
            component,
            to_portals: pack(to_portals),
            from_portals: pack(from_portals),
            cut_off: false,
        }
    }

    /// No ground here.
    pub fn none() -> Self {
        Self {
            x: 0.0,
            y: 0.0,
            component: u16::MAX,
            to_portals: Vec::new(),
            from_portals: Vec::new(),
            cut_off: false,
        }
    }

    pub fn has_ground(&self) -> bool {
        self.component != u16::MAX
    }

    /// Whether pruning cut the spot off from the graph (see the field).
    pub fn cut_off(&self) -> bool {
        self.cut_off
    }

    /// Reaches a portal and is reached from one.
    fn joined(&self) -> bool {
        let real = |costs: &[u16]| costs.iter().any(|cost| *cost != UNREACHABLE);
        self.has_ground() && real(&self.to_portals) && real(&self.from_portals)
    }

    fn unpack(cost: u16) -> Option<f32> {
        (cost != UNREACHABLE).then(|| f32::from(cost) * COST_STEP)
    }

    /// Cost from the spot to the cluster's portal number `portal`.
    pub fn to_portal(&self, portal: usize) -> Option<f32> {
        self.to_portals.get(portal).copied().and_then(Self::unpack)
    }

    /// Cost from the cluster's portal number `portal` to the spot.
    pub fn from_portal(&self, portal: usize) -> Option<f32> {
        self.from_portals
            .get(portal)
            .copied()
            .and_then(Self::unpack)
    }
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct NavCluster {
    /// The cluster's portal nodes.
    pub portals: Vec<u32>,
    /// `samples_per_side²` spots, row by row (rows south, columns east); then one for each of
    /// the cluster's anchors.
    pub samples: Vec<NavSample>,
    /// Places (x, y) with a spot of their own, on another surface than their block's spot: a
    /// zeppelin's tower top, an airship's platform over a valley. Anchor `i`'s spot is
    /// `samples[samples_per_side² + i]`.
    pub anchors: Vec<[f32; 2]>,
    /// Open ground: every way across it is straight (see [`OpenGround`]). Its ways between
    /// portals and its block spots' costs follow from that ([`NavGraph::fill_open`]), so they
    /// aren't stored.
    pub open: Option<OpenGround>,
}

/// Open ground: a cluster whose every cell is walked to and from its neighbours, with nothing
/// in the way but specks (a tree, a rock) and no floor over another. A way across it is the
/// straight line, its length times `length`'s factor (the hills) and its cost times `cost`'s
/// (the hills, and the players' preference for going round them). Factors are stored as
/// ten-thousandths above 1.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct OpenGround {
    pub length: u16,
    pub cost: u16,
}

impl OpenGround {
    /// From factors (1.0 and above).
    pub fn new(length: f32, cost: f32) -> Self {
        let store = |factor: f32| ((factor - 1.0) * 10_000.0).round().clamp(0.0, 65_535.0) as u16;
        Self {
            length: store(length),
            cost: store(cost),
        }
    }

    pub fn length_factor(&self) -> f32 {
        1.0 + f32::from(self.length) / 10_000.0
    }

    pub fn cost_factor(&self) -> f32 {
        1.0 + f32::from(self.cost) / 10_000.0
    }

    /// The straight yards between two points times a factor, in whole quarter yards. `sqrt`
    /// is exactly rounded everywhere, so every platform gets the same numbers.
    pub fn yards(from: (f32, f32), to: (f32, f32), factor: f32) -> f32 {
        let (dx, dy) = (to.0 - from.0, to.1 - from.1);
        ((dx * dx + dy * dy).sqrt() * factor * 4.0).round() / 4.0
    }
}

/// Nodes that all reach each other, at least this many, are a main part of the graph: a
/// continent, or an island like Teldrassil (reached by boat, not on foot). A ledge only
/// dropped onto is a handful.
pub const MAIN_PART: usize = 64;

/// Which parts of the graph [`NavGraph::part_reach`] counts as main.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Parts {
    /// Every part of at least [`MAIN_PART`] nodes.
    Main,
    /// The largest alone.
    Largest,
    /// Each piece's largest, when it has at least [`MAIN_PART`] nodes.
    Pieces,
}

/// A point within this many yards of an anchor's place is that place.
pub const ANCHOR_YARDS: f32 = 1.0;

impl NavCluster {
    /// The sample spot standing for an anchor at `(x, y)`, if the cluster has one there.
    pub fn anchor_at(&self, x: f32, y: f32, block_samples: usize) -> Option<usize> {
        self.anchors
            .iter()
            .position(|[ax, ay]| yards(ax - x, ay - y) <= ANCHOR_YARDS)
            .map(|index| block_samples + index)
            .filter(|sample| *sample < self.samples.len())
    }

    /// The place `(x, y)` no longer has a spot of its own here.
    pub fn remove_anchor(&mut self, x: f32, y: f32, block_samples: usize) {
        if let Some(sample) = self.anchor_at(x, y, block_samples) {
            self.samples.remove(sample);
            self.anchors.remove(sample - block_samples);
        }
    }

    /// Give the place `(x, y)` its own spot, replacing an anchor already there.
    pub fn set_anchor(&mut self, x: f32, y: f32, spot: NavSample, block_samples: usize) {
        match self.anchor_at(x, y, block_samples) {
            Some(sample) => self.samples[sample] = spot,
            None => {
                self.samples.truncate(block_samples + self.anchors.len());
                self.anchors.push([x, y]);
                self.samples.push(spot);
            }
        }
    }
}

/// What [`NavGraph::prune`] dropped.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Pruned {
    pub nodes: usize,
    pub edges: usize,
    /// Spots marked cut off.
    pub spots: usize,
}

/// A point located on the graph: its cluster, the sample spot it uses there, and its straight
/// distance to that spot.
pub type LocatedPoint = (u32, u32, f32);

/// What routing over the graph has worked out, kept for the next query.
#[derive(Default)]
pub struct NavMemo {
    /// Ways searched, by pair of sample spots and the doors open ([`NavGraph::opened`]).
    pub ways: HashMap<(u64, u64, u32), SpotWay>,
    /// Points located on the graph, by their exact coordinates (`f32::to_bits`): the cluster
    /// and sample spot each uses and its distance from it, `None` off the graph. A plan asks
    /// the same few thousand points again and again (403 million walks between 283,049 pairs of
    /// ends on a 1-60), and finding a point's spot looks round its cluster each time.
    pub ends: HashMap<(u32, u32), Option<LocatedPoint>>,
    /// Per node, which island of the graph it's on (nodes joined by edges either way).
    pub islands: Option<Vec<u32>>,
    /// Per node, whether a main part of the graph reaches it, and whether it reaches one
    /// (large sets of nodes that all reach each other: a continent, an island).
    pub main: Option<(Vec<bool>, Vec<bool>)>,
    /// Per node, whether it's a portal of an open cluster ([`NavCluster::open`]).
    pub open: Option<Vec<bool>>,
    /// Landmarks for searches' estimates, worked out on first use ([`Landmarks`]).
    pub landmarks: Option<Rc<Landmarks>>,
}

/// Nodes far apart, and the cost from each to every node and from every node to each, so a
/// search can tell how much at least is left (`travel`'s searches, "ALT": A*, landmarks,
/// triangle inequality). Costs are whole yards, rounded; [`Landmarks::UNKNOWN`] where there is
/// no way or it doesn't fit.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Landmarks {
    /// The landmark nodes.
    pub nodes: Vec<u32>,
    /// `from[node * nodes.len() + landmark]`: from the landmark to the node.
    pub from: Vec<u16>,
    /// `to[node * nodes.len() + landmark]`: from the node to the landmark.
    pub to: Vec<u16>,
}

impl Landmarks {
    pub const UNKNOWN: u16 = u16::MAX;

    /// The cost from landmark `landmark` to `node`, if known.
    pub fn from(&self, node: u32, landmark: usize) -> Option<f32> {
        self.at(&self.from, node, landmark)
    }

    /// The cost from `node` to landmark `landmark`, if known.
    pub fn to(&self, node: u32, landmark: usize) -> Option<f32> {
        self.at(&self.to, node, landmark)
    }

    fn at(&self, table: &[u16], node: u32, landmark: usize) -> Option<f32> {
        let cost = *table.get(node as usize * self.nodes.len() + landmark)?;
        (cost != Self::UNKNOWN).then(|| f32::from(cost))
    }
}

/// The way between two sample spots, as searched ([`NavMemo::ways`]).
#[derive(Clone, Debug, PartialEq)]
pub enum SpotWay {
    /// Its length, the seconds it rides (links), and the portals it turns at: good for any
    /// search limit.
    Found {
        length: f32,
        riding: f32,
        turns: Rc<[u32]>,
    },
    /// None within this cost: a search with a higher limit may still find one.
    NoneWithin(f32),
}

/// Shared by every network that routes over the graph.
#[derive(Clone, Default)]
pub struct NavCache(pub Rc<RefCell<NavMemo>>);

impl fmt::Debug for NavCache {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "NavCache({} ways)", self.0.borrow().ways.len())
    }
}

impl PartialEq for NavCache {
    /// A cache never makes two graphs different.
    fn eq(&self, _: &Self) -> bool {
        true
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct NavGraph {
    pub map: MapId,
    /// Yards per cluster side.
    pub cluster_size: f32,
    /// Clusters per side of the map.
    pub clusters_per_side: u32,
    /// Sample spots per cluster side.
    pub samples_per_side: u32,
    pub nodes: Vec<NavNode>,
    /// Each node's outgoing edges are `edges[edge_start[n]..edge_start[n + 1]]`.
    pub edge_start: Vec<u32>,
    pub edges: Vec<NavEdge>,
    /// Clusters with any ground, by index `row * clusters_per_side + column`.
    pub clusters: BTreeMap<u32, NavCluster>,
    /// Each edge's shape is `shape_points[shape_start[e]..shape_start[e + 1]]`: the points
    /// (x, y) its way turns at between its two portals. Empty when the graph has no shapes.
    pub shape_start: Vec<u32>,
    pub shape_points: Vec<[f32; 2]>,
    /// Rides, by `from` then `to`; each also an edge.
    pub links: Vec<NavLink>,
    /// Where mobs that attack on sight stand with no way round them (x, y): the ground leaves
    /// no room to pass outside their reach, as in a canyon, on a bridge or at a doorway. From
    /// the dataset's spawns (`wgm terrain docks`), in order; see [`NavGraph::blocks`].
    pub blocking: Vec<[f32; 2]>,
    pub cache: NavCache,
}

impl NavGraph {
    /// Whether a mob standing at (x, y) has no way round it ([`NavGraph::blocking`]): one of
    /// the spots within a yard.
    pub fn blocks(&self, x: f32, y: f32) -> bool {
        let start = self.blocking.partition_point(|spot| spot[0] < x - 1.0);
        self.blocking[start..]
            .iter()
            .take_while(|spot| spot[0] <= x + 1.0)
            .any(|spot| (spot[0] - x).hypot(spot[1] - y) <= 1.0)
    }

    /// The links (rides) from a node.
    pub fn links_from(&self, node: u32) -> &[NavLink] {
        let start = self.links.partition_point(|link| link.from < node);
        let end = self.links.partition_point(|link| link.from <= node);
        &self.links[start..end]
    }

    /// What its walls let through with, each once, in order: the bits of
    /// [`NavGraph::opened`].
    pub fn door_passes(&self) -> Vec<Pass> {
        let mut passes: Vec<Pass> = self.links.iter().filter_map(|link| link.pass).collect();
        passes.sort_unstable();
        passes.dedup();
        passes
    }

    /// The keys its locked doors open with, each once, in order.
    pub fn door_keys(&self) -> Vec<ItemId> {
        self.door_passes()
            .into_iter()
            .filter_map(|pass| match pass {
                Pass::Key(key) => Some(key),
                Pass::Standing(..) => None,
            })
            .collect()
    }

    /// Which of its walls `held` lets through: a bit per pass of [`NavGraph::door_passes`]
    /// (the first 32), for [`NavGraph::passes`]. 0 with none, as for a graph without doors.
    pub fn opened(&self, held: impl Fn(Pass) -> bool) -> u32 {
        self.door_passes()
            .into_iter()
            .take(32)
            .enumerate()
            .filter(|(_, pass)| held(*pass))
            .fold(0, |bits, (index, _)| bits | (1 << index))
    }

    /// Whether a way may take a link with the walls `opened` ([`NavGraph::opened`]): every
    /// ride, and a wall only with what lets one through.
    pub fn passes(&self, link: &NavLink, opened: u32) -> bool {
        let Some(pass) = link.pass else {
            return true;
        };
        opened != 0
            && self
                .door_passes()
                .iter()
                .take(32)
                .position(|found| *found == pass)
                .is_some_and(|index| opened & (1 << index) != 0)
    }

    /// Whether the edge from node `from` is a locked door's link the doors `opened` don't
    /// open ([`NavGraph::passes`]).
    pub fn locked(&self, from: u32, edge: &NavEdge, opened: u32) -> bool {
        // A link's edge has no length (a walk between two portals always has some).
        edge.length == 0.0
            && self
                .links_from(from)
                .iter()
                .any(|link| link.to == edge.to && !self.passes(link, opened))
    }

    /// The cluster index and sample index of a world point, when the point is on the map.
    pub fn locate(&self, x: f32, y: f32) -> Option<(u32, usize)> {
        let (south, east) = (HALF_MAP - x, HALF_MAP - y);
        let column = (east / self.cluster_size).floor();
        let row = (south / self.cluster_size).floor();
        let side = self.clusters_per_side as f32;
        if !(0.0..side).contains(&column) || !(0.0..side).contains(&row) {
            return None;
        }
        let sample_size = self.cluster_size / self.samples_per_side as f32;
        let sample_column = ((east - column * self.cluster_size) / sample_size)
            .floor()
            .clamp(0.0, self.samples_per_side as f32 - 1.0);
        let sample_row = ((south - row * self.cluster_size) / sample_size)
            .floor()
            .clamp(0.0, self.samples_per_side as f32 - 1.0);
        Some((
            row as u32 * self.clusters_per_side + column as u32,
            sample_row as usize * self.samples_per_side as usize + sample_column as usize,
        ))
    }

    /// Per node, whether a main part of the graph reaches it, and whether it reaches one. Main
    /// parts are sets of at least [`MAIN_PART`] nodes that all reach each other (Kosaraju's
    /// strongly connected components); `travel` keeps the answer in [`NavMemo::main`].
    pub fn main_reach(&self) -> (Vec<bool>, Vec<bool>) {
        self.part_reach(Parts::Main)
    }

    /// [`NavGraph::main_reach`] for the largest part alone: the continent's walkable network,
    /// not an island of its own nor a sealed void that happens to be big (the space under
    /// Orgrimmar's streets).
    pub fn largest_reach(&self) -> (Vec<bool>, Vec<bool>) {
        self.part_reach(Parts::Largest)
    }

    /// [`NavGraph::main_reach`] for the walkable network of each piece of the graph (nodes
    /// joined by edges either way): its largest part, when that is a main one. A continent's,
    /// and an island's of its own (Teldrassil); not a sealed void that happens to be big, which
    /// is in the continent's piece, dropped into (the space under Orgrimmar's streets or
    /// Stormwind's buildings).
    pub fn network_reach(&self) -> (Vec<bool>, Vec<bool>) {
        self.part_reach(Parts::Pieces)
    }

    fn part_reach(&self, parts: Parts) -> (Vec<bool>, Vec<bool>) {
        let graph = self;
        let count = graph.nodes.len();
        // The edges reversed, as lists by node.
        let mut into_start = vec![0usize; count + 1];
        for edge in &graph.edges {
            into_start[edge.to as usize + 1] += 1;
        }
        for index in 1..into_start.len() {
            into_start[index] += into_start[index - 1];
        }
        let mut into = vec![0u32; graph.edges.len()];
        let mut fill = into_start.clone();
        for from in 0..count as u32 {
            for edge in graph.edges_of(from) {
                into[fill[edge.to as usize]] = from;
                fill[edge.to as usize] += 1;
            }
        }
        let into_of = |node: usize| &into[into_start[node]..into_start[node + 1]];
        // Finish order of a depth-first search over the edges.
        let mut seen = vec![false; count];
        let mut order = Vec::with_capacity(count);
        for first in 0..count {
            if seen[first] {
                continue;
            }
            seen[first] = true;
            let mut stack = vec![(first, graph.edge_range(first as u32).start)];
            while let Some((node, next)) = stack.last_mut() {
                if *next < graph.edge_range(*node as u32).end {
                    let to = graph.edges[*next].to as usize;
                    *next += 1;
                    if !seen[to] {
                        seen[to] = true;
                        stack.push((to, graph.edge_range(to as u32).start));
                    }
                } else {
                    order.push(*node);
                    stack.pop();
                }
            }
        }
        // Components over the reversed edges, latest finished first; the largest is the main part.
        let mut component = vec![u32::MAX; count];
        let mut sizes: Vec<usize> = Vec::new();
        for &first in order.iter().rev() {
            if component[first] != u32::MAX {
                continue;
            }
            let id = sizes.len() as u32;
            component[first] = id;
            let mut size = 0;
            let mut stack = vec![first];
            while let Some(node) = stack.pop() {
                size += 1;
                for &from in into_of(node) {
                    if component[from as usize] == u32::MAX {
                        component[from as usize] = id;
                        stack.push(from as usize);
                    }
                }
            }
            sizes.push(size);
        }
        // The largest part is always a main one, however small the graph.
        let most = sizes.iter().copied().max().unwrap_or(0);
        let is_main: Vec<bool> = match parts {
            Parts::Main => sizes
                .iter()
                .map(|size| *size >= MAIN_PART.min(most))
                .collect(),
            Parts::Largest => sizes.iter().map(|size| *size >= most).collect(),
            Parts::Pieces => {
                // Pieces: nodes joined by edges either way (union-find), each piece's largest
                // part the first of the largest.
                let mut piece: Vec<usize> = (0..count).collect();
                fn root(piece: &mut [usize], mut node: usize) -> usize {
                    while piece[node] != node {
                        piece[node] = piece[piece[node]];
                        node = piece[node];
                    }
                    node
                }
                for from in 0..count {
                    for edge in graph.edges_of(from as u32) {
                        let (a, b) = (root(&mut piece, from), root(&mut piece, edge.to as usize));
                        if a != b {
                            piece[a.max(b)] = a.min(b);
                        }
                    }
                }
                let mut best: BTreeMap<usize, u32> = BTreeMap::new();
                for (node, id) in component.iter().copied().enumerate() {
                    let at = root(&mut piece, node);
                    let known = best.entry(at).or_insert(id);
                    let size = |id: u32| sizes[id as usize];
                    if (size(id), std::cmp::Reverse(id)) > (size(*known), std::cmp::Reverse(*known))
                    {
                        *known = id;
                    }
                }
                let mut is_main = vec![false; sizes.len()];
                for id in best.values() {
                    is_main[*id as usize] = sizes[*id as usize] >= MAIN_PART.min(most);
                }
                is_main
            }
        };
        // Reached from a main part, over the edges; reaching one, over them reversed.
        let spread = |forward: bool| {
            let mut marked: Vec<bool> = component.iter().map(|id| is_main[*id as usize]).collect();
            let mut stack: Vec<usize> = (0..count).filter(|node| marked[*node]).collect();
            while let Some(node) = stack.pop() {
                let next: Vec<usize> = if forward {
                    graph
                        .edges_of(node as u32)
                        .iter()
                        .map(|edge| edge.to as usize)
                        .collect()
                } else {
                    into_of(node).iter().map(|from| *from as usize).collect()
                };
                for other in next {
                    if !marked[other] {
                        marked[other] = true;
                        stack.push(other);
                    }
                }
            }
            marked
        };
        (spread(true), spread(false))
    }

    /// Fills in what open clusters ([`NavCluster::open`]) don't store: the ways between every
    /// two of their portals (straight, no shape) and their block spots' costs to and from each
    /// portal, replacing any there. The builder calls it after building, and reading does
    /// after loading, so both give the same numbers.
    pub fn fill_open(&mut self) {
        let block = (self.samples_per_side * self.samples_per_side) as usize;
        let mut inner: BTreeMap<u32, Vec<NavEdge>> = BTreeMap::new();
        let mut open_node = vec![None; self.nodes.len()];
        for (index, cluster) in &mut self.clusters {
            let Some(ground) = cluster.open else {
                continue;
            };
            let (length, cost) = (ground.length_factor(), ground.cost_factor());
            let at = |node: u32| {
                let found = self.nodes[node as usize];
                (found.x, found.y)
            };
            for from in &cluster.portals {
                open_node[*from as usize] = Some(*index);
                let ways = cluster
                    .portals
                    .iter()
                    .filter(|to| *to != from)
                    .map(|to| NavEdge {
                        to: *to,
                        cost: OpenGround::yards(at(*from), at(*to), cost),
                        length: OpenGround::yards(at(*from), at(*to), length),
                    })
                    .collect();
                inner.insert(*from, ways);
            }
            for sample in cluster.samples.iter_mut().take(block) {
                if !sample.has_ground() {
                    continue;
                }
                let costs: Vec<Option<f32>> = cluster
                    .portals
                    .iter()
                    .map(|node| Some(OpenGround::yards((sample.x, sample.y), at(*node), cost)))
                    .collect();
                let cut_off = sample.cut_off;
                *sample = NavSample::new(sample.x, sample.y, sample.component, &costs, &costs);
                sample.cut_off = cut_off && cluster.portals.is_empty();
            }
        }
        if inner.is_empty() {
            return;
        }
        // Each node's edges again: its stored ones that don't stay in its open cluster, and
        // the straight ones that do, by target.
        let has_shapes = self.shape_start.len() == self.edges.len() + 1;
        let mut edge_start = Vec::with_capacity(self.nodes.len() + 1);
        let mut edges = Vec::with_capacity(self.edges.len());
        let mut shape_start = Vec::new();
        let mut shape_points = Vec::new();
        edge_start.push(0);
        for node in 0..self.nodes.len() as u32 {
            let home = open_node[node as usize];
            let mut own: Vec<(NavEdge, &[[f32; 2]])> = self
                .edge_range(node)
                .filter(|edge| home.is_none() || open_node[self.edges[*edge].to as usize] != home)
                .map(|edge| (self.edges[edge], self.shape(edge)))
                .collect();
            if let Some(ways) = inner.get(&node) {
                own.extend(ways.iter().map(|way| (*way, &[][..])));
            }
            own.sort_by_key(|(edge, _)| edge.to);
            for (edge, shape) in own {
                if has_shapes {
                    shape_start.push(shape_points.len() as u32);
                    shape_points.extend_from_slice(shape);
                }
                edges.push(edge);
            }
            edge_start.push(edges.len() as u32);
        }
        if has_shapes {
            shape_start.push(shape_points.len() as u32);
        }
        self.edge_start = edge_start;
        self.edges = edges;
        self.shape_start = shape_start;
        self.shape_points = shape_points;
    }

    /// The open ground at a point: its cluster's, when that is open.
    pub fn open_at(&self, x: f32, y: f32) -> Option<OpenGround> {
        let (cluster, _) = self.locate(x, y)?;
        self.clusters.get(&cluster)?.open
    }

    /// Per node, whether it's a portal of an open cluster.
    pub fn open_nodes(&self) -> Vec<bool> {
        let mut open = vec![false; self.nodes.len()];
        for cluster in self
            .clusters
            .values()
            .filter(|cluster| cluster.open.is_some())
        {
            for node in &cluster.portals {
                open[*node as usize] = true;
            }
        }
        open
    }

    /// Whether edge number `edge` (from `node`) runs inside an open cluster: straight, with
    /// no stored length or shape.
    fn open_inner(&self, homes: &[Option<(u32, u32)>], node: u32, edge: usize) -> bool {
        match (homes[node as usize], homes[self.edges[edge].to as usize]) {
            (Some((from, _)), Some((to, _))) => {
                from == to
                    && self
                        .clusters
                        .get(&from)
                        .is_some_and(|found| found.open.is_some())
            }
            _ => false,
        }
    }

    /// Drops the nodes no route can use: those a main part doesn't reach and that don't lead
    /// back into one either ([`NavGraph::main_reach`]): mountain faces and tops nobody gets
    /// onto, small places of their own. A way from a spot a main part reaches, or to one that
    /// leads into one, never passes through such a node, so no answer changes but within such
    /// a place. Nodes cut off one way stay: a route can start on a ledge only dropped from, or
    /// end in a pit only dropped into. A spot that loses every portal it reached, or every
    /// one reaching it, is marked [`NavSample::cut_off`], and routing passes it over for the
    /// nearest joined spot.
    pub fn prune(&mut self) -> Pruned {
        let (reached, leads) = self.main_reach();
        let keep: Vec<bool> = reached.iter().zip(&leads).map(|(r, l)| *r || *l).collect();
        let count = self.nodes.len();
        let mut pruned = Pruned {
            nodes: keep.iter().filter(|kept| !**kept).count(),
            ..Pruned::default()
        };
        if pruned.nodes == 0 {
            return pruned;
        }
        let mut renumber = vec![u32::MAX; count];
        let mut nodes = Vec::with_capacity(count - pruned.nodes);
        for (old, node) in self.nodes.iter().enumerate() {
            if keep[old] {
                renumber[old] = nodes.len() as u32;
                nodes.push(*node);
            }
        }
        let has_shapes = self.shape_start.len() == self.edges.len() + 1;
        let mut edge_start = Vec::with_capacity(nodes.len() + 1);
        let mut edges = Vec::new();
        let mut shape_start = Vec::new();
        let mut shape_points = Vec::new();
        edge_start.push(0);
        for old in 0..count as u32 {
            if !keep[old as usize] {
                continue;
            }
            for edge in self.edge_range(old) {
                let found = self.edges[edge];
                if !keep[found.to as usize] {
                    continue;
                }
                if has_shapes {
                    shape_start.push(shape_points.len() as u32);
                    shape_points.extend_from_slice(self.shape(edge));
                }
                edges.push(NavEdge {
                    to: renumber[found.to as usize],
                    ..found
                });
            }
            edge_start.push(edges.len() as u32);
        }
        if has_shapes {
            shape_start.push(shape_points.len() as u32);
        }
        pruned.edges = self.edges.len() - edges.len();
        self.links
            .retain(|link| keep[link.from as usize] && keep[link.to as usize]);
        for link in &mut self.links {
            link.from = renumber[link.from as usize];
            link.to = renumber[link.to as usize];
        }
        for cluster in self.clusters.values_mut() {
            let places: Vec<usize> = (0..cluster.portals.len())
                .filter(|place| keep[cluster.portals[*place] as usize])
                .collect();
            for sample in &mut cluster.samples {
                if !sample.has_ground() {
                    continue;
                }
                let joined = sample.joined();
                sample.to_portals = places
                    .iter()
                    .map(|place| sample.to_portals[*place])
                    .collect();
                sample.from_portals = places
                    .iter()
                    .map(|place| sample.from_portals[*place])
                    .collect();
                if joined && !sample.joined() {
                    sample.cut_off = true;
                    pruned.spots += 1;
                }
            }
            cluster.portals = places
                .iter()
                .map(|place| renumber[cluster.portals[*place] as usize])
                .collect();
        }
        self.nodes = nodes;
        self.edge_start = edge_start;
        self.edges = edges;
        self.shape_start = shape_start;
        self.shape_points = shape_points;
        self.cache = NavCache::default();
        pruned
    }

    pub fn edges_of(&self, node: u32) -> &[NavEdge] {
        &self.edges[self.edge_range(node)]
    }

    /// Where a node's edges are in `edges`.
    pub fn edge_range(&self, node: u32) -> std::ops::Range<usize> {
        self.edge_start[node as usize] as usize..self.edge_start[node as usize + 1] as usize
    }

    /// The points edge number `edge` turns at, between its two portals.
    pub fn shape(&self, edge: usize) -> &[[f32; 2]] {
        match (self.shape_start.get(edge), self.shape_start.get(edge + 1)) {
            (Some(start), Some(end)) => &self.shape_points[*start as usize..*end as usize],
            _ => &[],
        }
    }

    /// The north-west corner (x, y) of the cluster a point is in.
    fn cluster_corner(&self, x: f32, y: f32) -> (f32, f32) {
        let row = ((HALF_MAP - x) / self.cluster_size).floor();
        let column = ((HALF_MAP - y) / self.cluster_size).floor();
        (
            HALF_MAP - row * self.cluster_size,
            HALF_MAP - column * self.cluster_size,
        )
    }

    /// The graph as bytes (little-endian), for storing.
    pub fn encode(&self) -> Vec<u8> {
        let mut out = Writer::default();
        out.bytes(MAGIC);
        out.u32(u32::from(self.map.0));
        out.f32(self.cluster_size);
        out.u32(self.clusters_per_side);
        out.u32(self.samples_per_side);
        out.u32(self.nodes.len() as u32);
        for node in &self.nodes {
            out.f32(node.x);
            out.f32(node.y);
            out.f32(node.z);
        }
        // Clusters first: an edge names its target by its place in the cluster's portals.
        let homes = self.homes();
        out.u32(self.clusters.len() as u32);
        for (index, cluster) in &self.clusters {
            out.u32(*index);
            // Open ground: its factors; nothing else of it that follows from them is stored.
            match cluster.open {
                Some(ground) => {
                    out.var(1);
                    out.u16(ground.length);
                    out.u16(ground.cost);
                }
                None => out.var(0),
            }
            out.var(cluster.portals.len() as u64);
            let mut last = 0i64;
            for portal in &cluster.portals {
                out.var(zigzag(i64::from(*portal) - last));
                last = i64::from(*portal);
            }
            let block = (self.samples_per_side * self.samples_per_side) as usize;
            for sample in cluster.samples.iter().take(block) {
                if cluster.open.is_some() {
                    self.write_place(&mut out, *index, sample);
                } else {
                    self.write_sample(&mut out, *index, cluster, sample);
                }
            }
            // Anchors: each place, then its spot.
            out.var(cluster.anchors.len() as u64);
            for (place, sample) in cluster
                .anchors
                .iter()
                .zip(cluster.samples.iter().skip(block))
            {
                out.f32(place[0]);
                out.f32(place[1]);
                self.write_sample(&mut out, *index, cluster, sample);
            }
            // Spots cut off by pruning: how many, then which.
            let cut: Vec<usize> = (0..cluster.samples.len())
                .filter(|sample| cluster.samples[*sample].cut_off)
                .collect();
            out.var(cut.len() as u64);
            for sample in cut {
                out.var(sample as u64);
            }
        }
        // Edges: per node a count; per edge its target (a place in the node's cluster's
        // portals, or past them a node number), its length and the cost above it, in quarter
        // yards.
        for node in 0..self.nodes.len() as u32 {
            let range: Vec<usize> = self
                .edge_range(node)
                .filter(|edge| !self.open_inner(&homes, node, *edge))
                .collect();
            out.var(range.len() as u64);
            let home = homes[node as usize];
            let local = home.map_or(0, |(cluster, _)| self.clusters[&cluster].portals.len());
            for edge in range.iter().map(|edge| &self.edges[*edge]) {
                let place = match (home, homes[edge.to as usize]) {
                    (Some((cluster, _)), Some((other, place))) if cluster == other => {
                        u64::from(place)
                    }
                    _ => local as u64 + u64::from(edge.to),
                };
                out.var(place);
                let length = quarters(edge.length);
                out.var(length);
                out.var(zigzag(quarters(edge.cost) as i64 - length as i64));
            }
        }
        // Shapes, to within a yard (they're for drawing): per edge 0 for "the edge back's,
        // reversed" (an edge back already written, as long and with as many points), else the point count plus one,
        // then each point as 8-bit fractions of the cluster of the edge's first node.
        let has_shapes = self.shape_start.len() == self.edges.len() + 1;
        out.u32(u32::from(has_shapes));
        if has_shapes {
            for node in 0..self.nodes.len() as u32 {
                let at = self.nodes[node as usize];
                let (north, west) = self.cluster_corner(at.x, at.y);
                for edge in self.edge_range(node) {
                    if self.open_inner(&homes, node, edge) {
                        continue;
                    }
                    let target = self.edges[edge].to;
                    let back = (target < node)
                        .then(|| {
                            self.edge_range(target)
                                .find(|back| self.edges[*back].to == node)
                        })
                        .flatten()
                        .filter(|back| {
                            quarters(self.edges[*back].length) == quarters(self.edges[edge].length)
                                && self.shape(*back).len() == self.shape(edge).len()
                        });
                    if back.is_some() {
                        out.var(0);
                        continue;
                    }
                    let shape = self.shape(edge);
                    out.var(shape.len() as u64 + 1);
                    for [x, y] in shape {
                        out.bytes(&[
                            fraction8(north - x, self.cluster_size),
                            fraction8(west - y, self.cluster_size),
                        ]);
                    }
                }
            }
        }
        // Links: how many, then each one's nodes, tenths of seconds and pass: 0 for none, 1
        // and the item's id for a key, 2, the faction's id and the standing's place in
        // [`Standing::ALL`] for a standing (its edge is with the others).
        out.var(self.links.len() as u64);
        for link in &self.links {
            out.var(u64::from(link.from));
            out.var(u64::from(link.to));
            out.var((link.seconds * 10.0).round() as u64);
            match link.pass {
                None => out.var(0),
                Some(Pass::Key(key)) => {
                    out.var(1);
                    out.var(u64::from(key.0));
                }
                Some(Pass::Standing(faction, standing)) => {
                    out.var(2);
                    out.var(u64::from(faction.0));
                    out.var(
                        Standing::ALL
                            .iter()
                            .position(|s| *s == standing)
                            .unwrap_or(0) as u64,
                    );
                }
            }
        }
        // Spawns with no way round: how many, then each one's x and y as they are.
        out.var(self.blocking.len() as u64);
        for spot in &self.blocking {
            out.f32(spot[0]);
            out.f32(spot[1]);
        }
        out.0
    }

    /// An open cluster's block spot: its part and where it is; its costs follow from them.
    fn write_place(&self, out: &mut Writer, index: u32, sample: &NavSample) {
        let (north, west) = self.corner_of(index);
        out.u16(sample.component);
        out.u16(fraction16(north - sample.x, self.cluster_size));
        out.u16(fraction16(west - sample.y, self.cluster_size));
    }

    /// Reads a spot written by [`NavGraph::write_place`].
    fn read_place(&self, reader: &mut Reader<'_>, index: u32) -> Result<NavSample, NavGraphError> {
        let (north, west) = self.corner_of(index);
        let component = reader.u16()?;
        let x = north - f32::from(reader.u16()?) / 65535.0 * self.cluster_size;
        let y = west - f32::from(reader.u16()?) / 65535.0 * self.cluster_size;
        Ok(NavSample {
            x,
            y,
            component,
            to_portals: Vec::new(),
            from_portals: Vec::new(),
            cut_off: false,
        })
    }

    /// A sample spot: its part of the cluster and where it is, then which portals it reaches
    /// and is reached from, and those costs only.
    fn write_sample(&self, out: &mut Writer, index: u32, cluster: &NavCluster, sample: &NavSample) {
        let (north, west) = self.corner_of(index);
        out.u16(sample.component);
        let (south, east) = (
            fraction16(north - sample.x, self.cluster_size),
            fraction16(west - sample.y, self.cluster_size),
        );
        out.u16(south);
        out.u16(east);
        if !sample.has_ground() {
            return;
        }
        // The spot as it's read back, for the straight lines its costs are told from.
        let spot = (
            north - f32::from(south) / 65535.0 * self.cluster_size,
            west - f32::from(east) / 65535.0 * self.cluster_size,
        );
        for costs in [&sample.to_portals, &sample.from_portals] {
            for chunk in costs.chunks(8) {
                let mut bits = 0u8;
                for (bit, cost) in chunk.iter().enumerate() {
                    if *cost != UNREACHABLE {
                        bits |= 1 << bit;
                    }
                }
                out.bytes(&[bits]);
            }
        }
        // Per portal, the cost there as steps above the straight line, and the cost back as
        // steps above the cost there (or the straight line): small numbers.
        let steps = |cost: u16| i64::from(cost.saturating_add(SAMPLE_STEP / 2) / SAMPLE_STEP);
        for (portal, node) in cluster.portals.iter().enumerate() {
            let straight = straight_steps(spot, self.nodes[*node as usize]);
            let there = sample.to_portals[portal];
            let back = sample.from_portals[portal];
            if there != UNREACHABLE {
                out.var(zigzag(steps(there) - straight));
            }
            if back != UNREACHABLE {
                let base = if there != UNREACHABLE {
                    steps(there)
                } else {
                    straight
                };
                out.var(zigzag(steps(back) - base));
            }
        }
    }

    /// Reads a sample spot written by [`NavGraph::write_sample`].
    fn read_sample(
        &self,
        reader: &mut Reader<'_>,
        index: u32,
        portals: &[u32],
    ) -> Result<NavSample, NavGraphError> {
        let bad = |what: &str| NavGraphError(what.into());
        let (north, west) = self.corner_of(index);
        let component = reader.u16()?;
        let x = north - f32::from(reader.u16()?) / 65535.0 * self.cluster_size;
        let y = west - f32::from(reader.u16()?) / 65535.0 * self.cluster_size;
        let mut sample = NavSample {
            x,
            y,
            component,
            to_portals: Vec::new(),
            from_portals: Vec::new(),
            cut_off: false,
        };
        if !sample.has_ground() {
            return Ok(sample);
        }
        let portal_count = portals.len();
        let mask_len = portal_count.div_ceil(8);
        let to_mask = reader.take(mask_len)?;
        let from_mask = reader.take(mask_len)?;
        let reached = |mask: &[u8], portal: usize| mask[portal / 8] & (1 << (portal % 8)) != 0;
        for (mask, costs) in [
            (to_mask, &mut sample.to_portals),
            (from_mask, &mut sample.from_portals),
        ] {
            for portal in 0..portal_count {
                costs.push(if reached(mask, portal) {
                    0
                } else {
                    UNREACHABLE
                });
            }
        }
        let cost = |steps: i64| {
            (steps.max(0) * i64::from(SAMPLE_STEP)).min(i64::from(UNREACHABLE - 1)) as u16
        };
        for (portal, node) in portals.iter().enumerate() {
            let at = *self
                .nodes
                .get(*node as usize)
                .ok_or_else(|| bad("bad portal"))?;
            let straight = straight_steps((x, y), at);
            let mut there = None;
            if sample.to_portals[portal] != UNREACHABLE {
                let steps = straight + unzigzag(reader.var()?);
                sample.to_portals[portal] = cost(steps);
                there = Some(steps);
            }
            if sample.from_portals[portal] != UNREACHABLE {
                let steps = there.unwrap_or(straight) + unzigzag(reader.var()?);
                sample.from_portals[portal] = cost(steps);
            }
        }
        Ok(sample)
    }

    /// Each node's cluster and its place in that cluster's portals.
    fn homes(&self) -> Vec<Option<(u32, u32)>> {
        let mut homes = vec![None; self.nodes.len()];
        for (index, cluster) in &self.clusters {
            for (place, portal) in cluster.portals.iter().enumerate() {
                if let Some(home) = homes.get_mut(*portal as usize) {
                    *home = Some((*index, place as u32));
                }
            }
        }
        homes
    }

    /// The north-west corner (x, y) of cluster `index`.
    fn corner_of(&self, index: u32) -> (f32, f32) {
        let side = self.clusters_per_side.max(1);
        let (row, column) = ((index / side) as f32, (index % side) as f32);
        (
            HALF_MAP - row * self.cluster_size,
            HALF_MAP - column * self.cluster_size,
        )
    }

    /// Reads the rest of a version 3 to 6 graph (see [`NavGraph::encode`]); version 3 has no
    /// anchors, versions 3 and 4 no cut-off spots, and versions 3 to 5 no open clusters. Integers only past the header, so
    /// every platform reads the same numbers.
    fn decode_compact(mut reader: Reader<'_>, version: u8) -> Result<Self, NavGraphError> {
        let anchors = version >= 4;
        let opens = version >= 6;
        let links = version >= 7;
        let keys = version >= 8;
        let passes = version >= 9;
        let blocking = version >= 10;
        let bad = |what: &str| NavGraphError(what.into());
        let map = MapId(u16::try_from(reader.u32()?).map_err(|_| bad("map id too large"))?);
        let cluster_size = reader.f32()?;
        let clusters_per_side = reader.u32()?;
        let samples_per_side = reader.u32()?;
        let samples = (samples_per_side * samples_per_side) as usize;
        let node_count = reader.u32()? as usize;
        let mut nodes = Vec::with_capacity(node_count.min(1 << 24));
        for _ in 0..node_count {
            nodes.push(NavNode {
                x: reader.f32()?,
                y: reader.f32()?,
                z: reader.f32()?,
            });
        }
        let mut graph = Self {
            map,
            cluster_size,
            clusters_per_side,
            samples_per_side,
            nodes,
            edge_start: Vec::new(),
            edges: Vec::new(),
            clusters: BTreeMap::new(),
            shape_start: Vec::new(),
            shape_points: Vec::new(),
            links: Vec::new(),
            blocking: Vec::new(),
            cache: NavCache::default(),
        };
        let cluster_count = reader.u32()?;
        for _ in 0..cluster_count {
            let index = reader.u32()?;
            let open = if opens && reader.var()? == 1 {
                Some(OpenGround {
                    length: reader.u16()?,
                    cost: reader.u16()?,
                })
            } else {
                None
            };
            let portal_count = reader.var()? as usize;
            let mut portals = Vec::with_capacity(portal_count.min(1 << 16));
            let mut last = 0i64;
            for _ in 0..portal_count {
                last += unzigzag(reader.var()?);
                portals.push(u32::try_from(last).map_err(|_| bad("bad portal"))?);
            }
            let mut cluster_samples = Vec::with_capacity(samples);
            for _ in 0..samples {
                cluster_samples.push(if open.is_some() {
                    graph.read_place(&mut reader, index)?
                } else {
                    graph.read_sample(&mut reader, index, &portals)?
                });
            }
            let mut places = Vec::new();
            if anchors {
                let count = reader.var()? as usize;
                for _ in 0..count {
                    places.push([reader.f32()?, reader.f32()?]);
                    cluster_samples.push(graph.read_sample(&mut reader, index, &portals)?);
                }
            }
            if version >= 5 {
                for _ in 0..reader.var()? {
                    let sample = reader.var()? as usize;
                    cluster_samples
                        .get_mut(sample)
                        .ok_or_else(|| bad("bad cut-off spot"))?
                        .cut_off = true;
                }
            }
            graph.clusters.insert(
                index,
                NavCluster {
                    portals,
                    samples: cluster_samples,
                    anchors: places,
                    open,
                },
            );
        }
        let homes = graph.homes();
        graph.edge_start.reserve(node_count + 1);
        graph.edge_start.push(0);
        for home in homes {
            let count = reader.var()?;
            let portals: &[u32] =
                home.map_or(&[], |(cluster, _)| &graph.clusters[&cluster].portals);
            for _ in 0..count {
                let place = reader.var()?;
                let to = match portals.get(place as usize) {
                    Some(portal) => *portal,
                    None => {
                        u32::try_from(place - portals.len() as u64).map_err(|_| bad("bad edge"))?
                    }
                };
                let length = reader.var()?;
                let cost = length as i64 + unzigzag(reader.var()?);
                graph.edges.push(NavEdge {
                    to,
                    cost: cost.max(0) as f32 / 4.0,
                    length: length as f32 / 4.0,
                });
            }
            graph.edge_start.push(graph.edges.len() as u32);
        }
        if graph
            .edges
            .iter()
            .any(|edge| edge.to as usize >= node_count)
        {
            return Err(bad("edges don't match the nodes"));
        }
        // Open clusters' ways and costs, before the shapes: theirs aren't stored.
        let cut_offs: Vec<(u32, usize)> = graph
            .clusters
            .iter()
            .flat_map(|(index, cluster)| {
                cluster
                    .samples
                    .iter()
                    .enumerate()
                    .filter(|(_, sample)| sample.cut_off)
                    .map(move |(sample, _)| (*index, sample))
            })
            .collect();
        graph.fill_open();
        for (index, sample) in cut_offs {
            if let Some(found) = graph.clusters.get_mut(&index) {
                found.samples[sample].cut_off = true;
            }
        }
        let homes = graph.homes();
        if reader.u32()? == 1 {
            graph.shape_start.reserve(graph.edges.len() + 1);
            for node in 0..node_count as u32 {
                let at = graph.nodes[node as usize];
                let (north, west) = graph.cluster_corner(at.x, at.y);
                for edge in graph.edge_range(node) {
                    graph.shape_start.push(graph.shape_points.len() as u32);
                    if graph.open_inner(&homes, node, edge) {
                        continue;
                    }
                    let code = reader.var()?;
                    if code == 0 {
                        // The edge back's shape, reversed: it comes before this one.
                        let target = graph.edges[edge].to;
                        let back = graph
                            .edge_range(target)
                            .find(|back| graph.edges[*back].to == node)
                            .filter(|back| *back < edge)
                            .ok_or_else(|| bad("bad shape"))?;
                        let (start, end) = (
                            graph.shape_start[back] as usize,
                            graph.shape_start[back + 1] as usize,
                        );
                        let reversed: Vec<[f32; 2]> = graph.shape_points[start..end]
                            .iter()
                            .rev()
                            .copied()
                            .collect();
                        graph.shape_points.extend(reversed);
                        continue;
                    }
                    for _ in 1..code {
                        let point = reader.take(2)?;
                        graph.shape_points.push([
                            north - f32::from(point[0]) / 255.0 * cluster_size,
                            west - f32::from(point[1]) / 255.0 * cluster_size,
                        ]);
                    }
                }
            }
            graph.shape_start.push(graph.shape_points.len() as u32);
        }
        if links {
            let count = reader.var()? as usize;
            for _ in 0..count {
                let from = u32::try_from(reader.var()?).map_err(|_| bad("bad link"))?;
                let to = u32::try_from(reader.var()?).map_err(|_| bad("bad link"))?;
                let seconds = reader.var()? as f32 / 10.0;
                let pass = if passes {
                    match reader.var()? {
                        0 => None,
                        1 => Some(Pass::Key(ItemId(
                            u32::try_from(reader.var()?).map_err(|_| bad("bad key"))?,
                        ))),
                        2 => {
                            let faction =
                                u32::try_from(reader.var()?).map_err(|_| bad("bad faction"))?;
                            let standing = usize::try_from(reader.var()?)
                                .ok()
                                .and_then(|index| Standing::ALL.get(index))
                                .ok_or_else(|| bad("bad standing"))?;
                            Some(Pass::Standing(FactionId(faction), *standing))
                        }
                        _ => return Err(bad("bad pass")),
                    }
                } else if keys {
                    match reader.var()? {
                        0 => None,
                        id => Some(Pass::Key(ItemId(
                            u32::try_from(id - 1).map_err(|_| bad("bad key"))?,
                        ))),
                    }
                } else {
                    None
                };
                if from as usize >= node_count || to as usize >= node_count {
                    return Err(bad("bad link"));
                }
                graph.links.push(NavLink {
                    from,
                    to,
                    seconds,
                    pass,
                });
            }
        }
        if blocking {
            let count = reader.var()? as usize;
            for _ in 0..count {
                graph.blocking.push([reader.f32()?, reader.f32()?]);
            }
        }
        Ok(graph)
    }

    /// Reads [`NavGraph::encode`]'s bytes.
    pub fn decode(data: &[u8]) -> Result<Self, NavGraphError> {
        let mut reader = Reader { data, at: 0 };
        let magic = reader.take(MAGIC.len())?;
        if magic == MAGIC {
            return Self::decode_compact(reader, 10);
        }
        if magic == MAGIC_V9 {
            return Self::decode_compact(reader, 9);
        }
        if magic == MAGIC_V8 {
            return Self::decode_compact(reader, 8);
        }
        if magic == MAGIC_V7 {
            return Self::decode_compact(reader, 7);
        }
        if magic == MAGIC_V6 {
            return Self::decode_compact(reader, 6);
        }
        if magic == MAGIC_V5 {
            return Self::decode_compact(reader, 5);
        }
        if magic == MAGIC_V4 {
            return Self::decode_compact(reader, 4);
        }
        if magic == MAGIC_V3 {
            return Self::decode_compact(reader, 3);
        }
        let version = if magic == MAGIC_V2 {
            2
        } else if magic == MAGIC_V1 {
            1
        } else {
            return Err(NavGraphError("not a navigation graph".into()));
        };
        let map = MapId(
            u16::try_from(reader.u32()?).map_err(|_| NavGraphError("map id too large".into()))?,
        );
        let cluster_size = reader.f32()?;
        let clusters_per_side = reader.u32()?;
        let samples_per_side = reader.u32()?;
        let samples = (samples_per_side * samples_per_side) as usize;
        let node_count = reader.u32()? as usize;
        let mut nodes = Vec::with_capacity(node_count);
        for _ in 0..node_count {
            nodes.push(NavNode {
                x: reader.f32()?,
                y: reader.f32()?,
                z: reader.f32()?,
            });
        }
        let mut edge_start = Vec::with_capacity(node_count + 1);
        for _ in 0..=node_count {
            edge_start.push(reader.u32()?);
        }
        let edge_count = reader.u32()? as usize;
        let mut edges = Vec::with_capacity(edge_count);
        for _ in 0..edge_count {
            edges.push(NavEdge {
                to: reader.u32()?,
                cost: reader.f32()?,
                length: reader.f32()?,
            });
        }
        let mut shape_start = Vec::new();
        let mut shape_points = Vec::new();
        if version >= 2 && reader.u32()? == 1 {
            shape_start.reserve(edge_count + 1);
            for (node, at) in nodes.iter().enumerate() {
                let row = ((HALF_MAP - at.x) / cluster_size).floor();
                let column = ((HALF_MAP - at.y) / cluster_size).floor();
                let (north, west) = (
                    HALF_MAP - row * cluster_size,
                    HALF_MAP - column * cluster_size,
                );
                let start = *edge_start
                    .get(node)
                    .ok_or_else(|| NavGraphError("bad edges".into()))?;
                let end = *edge_start
                    .get(node + 1)
                    .ok_or_else(|| NavGraphError("bad edges".into()))?;
                for _ in start..end {
                    shape_start.push(shape_points.len() as u32);
                    let count = reader.u16()?;
                    for _ in 0..count {
                        let south = f32::from(reader.u16()?) / 65535.0 * cluster_size;
                        let east = f32::from(reader.u16()?) / 65535.0 * cluster_size;
                        shape_points.push([north - south, west - east]);
                    }
                }
            }
            shape_start.push(shape_points.len() as u32);
        }
        let cluster_count = reader.u32()?;
        let mut clusters = BTreeMap::new();
        for _ in 0..cluster_count {
            let index = reader.u32()?;
            let portal_count = reader.u32()? as usize;
            let mut portals = Vec::with_capacity(portal_count);
            for _ in 0..portal_count {
                portals.push(reader.u32()?);
            }
            let mut cluster_samples = Vec::with_capacity(samples);
            for _ in 0..samples {
                let x = reader.f32()?;
                let y = reader.f32()?;
                let component = reader.u16()?;
                let mut sample = NavSample {
                    x,
                    y,
                    component,
                    to_portals: Vec::new(),
                    from_portals: Vec::new(),
                    cut_off: false,
                };
                if sample.has_ground() {
                    for _ in 0..portal_count {
                        sample.to_portals.push(reader.u16()?);
                    }
                    for _ in 0..portal_count {
                        sample.from_portals.push(reader.u16()?);
                    }
                }
                cluster_samples.push(sample);
            }
            clusters.insert(
                index,
                NavCluster {
                    portals,
                    samples: cluster_samples,
                    anchors: Vec::new(),
                    open: None,
                },
            );
        }
        let last = edge_start.last().copied().unwrap_or(0) as usize;
        if last != edges.len() || edges.iter().any(|edge| edge.to as usize >= nodes.len()) {
            return Err(NavGraphError("edges don't match the nodes".into()));
        }
        Ok(Self {
            map,
            cluster_size,
            clusters_per_side,
            samples_per_side,
            nodes,
            edge_start,
            edges,
            clusters,
            shape_start,
            shape_points,
            links: Vec::new(),
            blocking: Vec::new(),
            cache: NavCache::default(),
        })
    }
}

const MAGIC: &[u8] = b"WGMNAV10";
/// Graphs without spawns with no way round, before them without standings' passes, before
/// them without doors' keys, before them without links, before them without open clusters,
/// before them without cut-off spots, before them without anchors, and before them with
/// full-size numbers (and, before them, without shapes): still read.
const MAGIC_V9: &[u8] = b"WGMNAV9\0";
const MAGIC_V8: &[u8] = b"WGMNAV8\0";
const MAGIC_V7: &[u8] = b"WGMNAV7\0";
const MAGIC_V6: &[u8] = b"WGMNAV6\0";
const MAGIC_V5: &[u8] = b"WGMNAV5\0";
const MAGIC_V4: &[u8] = b"WGMNAV4\0";
const MAGIC_V3: &[u8] = b"WGMNAV3\0";
const MAGIC_V2: &[u8] = b"WGMNAV2\0";
const MAGIC_V1: &[u8] = b"WGMNAV1\0";

/// Sample costs are stored in steps of this many quarter yards (2 yards).
const SAMPLE_STEP: u16 = 8;

fn zigzag(value: i64) -> u64 {
    ((value << 1) ^ (value >> 63)) as u64
}

fn unzigzag(value: u64) -> i64 {
    (value >> 1) as i64 ^ -((value & 1) as i64)
}

/// Yards in whole quarter yards.
fn quarters(yards: f32) -> u64 {
    (yards.max(0.0) * 4.0).round() as u64
}

fn fraction16(offset: f32, size: f32) -> u16 {
    ((offset / size).clamp(0.0, 1.0) * 65535.0).round() as u16
}

/// The straight line from a spot to a node, in whole sample cost steps. `sqrt` (not
/// `hypot`) is exactly rounded everywhere, so the encoder and every reader agree.
fn straight_steps((x, y): (f32, f32), node: NavNode) -> i64 {
    let (dx, dy) = (node.x - x, node.y - y);
    ((dx * dx + dy * dy).sqrt() * 4.0 / f32::from(SAMPLE_STEP)).floor() as i64
}

fn fraction8(offset: f32, size: f32) -> u8 {
    ((offset / size).clamp(0.0, 1.0) * 255.0).round() as u8
}

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("navigation graph: {0}")]
pub struct NavGraphError(String);

#[derive(Default)]
struct Writer(Vec<u8>);

impl Writer {
    fn bytes(&mut self, bytes: &[u8]) {
        self.0.extend_from_slice(bytes);
    }
    fn u16(&mut self, value: u16) {
        self.0.extend_from_slice(&value.to_le_bytes());
    }
    fn u32(&mut self, value: u32) {
        self.0.extend_from_slice(&value.to_le_bytes());
    }
    fn f32(&mut self, value: f32) {
        self.0.extend_from_slice(&value.to_le_bytes());
    }
    /// LEB128: seven bits a byte, low first.
    fn var(&mut self, mut value: u64) {
        while value >= 0x80 {
            self.0.push((value as u8 & 0x7f) | 0x80);
            value >>= 7;
        }
        self.0.push(value as u8);
    }
}

struct Reader<'a> {
    data: &'a [u8],
    at: usize,
}

impl<'a> Reader<'a> {
    fn take(&mut self, len: usize) -> Result<&'a [u8], NavGraphError> {
        let end = self.at + len;
        let bytes = self
            .data
            .get(self.at..end)
            .ok_or_else(|| NavGraphError("ends early".into()))?;
        self.at = end;
        Ok(bytes)
    }
    fn u16(&mut self) -> Result<u16, NavGraphError> {
        let bytes = self.take(2)?;
        Ok(u16::from_le_bytes([bytes[0], bytes[1]]))
    }
    fn u32(&mut self) -> Result<u32, NavGraphError> {
        let bytes = self.take(4)?;
        Ok(u32::from_le_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]))
    }
    fn f32(&mut self) -> Result<f32, NavGraphError> {
        Ok(f32::from_bits(self.u32()?))
    }
    fn var(&mut self) -> Result<u64, NavGraphError> {
        let mut value = 0u64;
        for shift in (0..64).step_by(7) {
            let byte = self.take(1)?[0];
            value |= u64::from(byte & 0x7f) << shift;
            if byte < 0x80 {
                return Ok(value);
            }
        }
        Err(NavGraphError("bad number".into()))
    }
}

impl Serialize for NavGraph {
    /// One binary block: bytes in CBOR, base64 text in RON.
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        let bytes = self.encode();
        if serializer.is_human_readable() {
            serializer.serialize_str(&base64::encode(&bytes))
        } else {
            serializer.serialize_bytes(&bytes)
        }
    }
}

impl<'de> Deserialize<'de> for NavGraph {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct Visitor;
        impl<'de> serde::de::Visitor<'de> for Visitor {
            type Value = NavGraph;
            fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str("a navigation graph (bytes, or base64 text)")
            }
            fn visit_str<E: serde::de::Error>(self, text: &str) -> Result<NavGraph, E> {
                let bytes = base64::decode(text).map_err(E::custom)?;
                NavGraph::decode(&bytes).map_err(E::custom)
            }
            fn visit_bytes<E: serde::de::Error>(self, bytes: &[u8]) -> Result<NavGraph, E> {
                NavGraph::decode(bytes).map_err(E::custom)
            }
            fn visit_seq<A: serde::de::SeqAccess<'de>>(
                self,
                mut seq: A,
            ) -> Result<NavGraph, A::Error> {
                let mut bytes = Vec::new();
                while let Some(byte) = seq.next_element::<u8>()? {
                    bytes.push(byte);
                }
                NavGraph::decode(&bytes).map_err(serde::de::Error::custom)
            }
        }
        deserializer.deserialize_any(Visitor)
    }
}

/// A small base64 codec (standard alphabet, padded), to keep the model free of I/O crates.
mod base64 {
    const ALPHABET: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";

    pub fn encode(bytes: &[u8]) -> String {
        let mut out = String::with_capacity(bytes.len().div_ceil(3) * 4);
        for chunk in bytes.chunks(3) {
            let b = [
                chunk[0],
                chunk.get(1).copied().unwrap_or(0),
                chunk.get(2).copied().unwrap_or(0),
            ];
            let n = (u32::from(b[0]) << 16) | (u32::from(b[1]) << 8) | u32::from(b[2]);
            for (index, shift) in [18, 12, 6, 0].iter().enumerate() {
                if index <= chunk.len() {
                    out.push(char::from(ALPHABET[((n >> shift) & 63) as usize]));
                } else {
                    out.push('=');
                }
            }
        }
        out
    }

    pub fn decode(text: &str) -> Result<Vec<u8>, String> {
        let value = |byte: u8| -> Result<u32, String> {
            match byte {
                b'A'..=b'Z' => Ok(u32::from(byte - b'A')),
                b'a'..=b'z' => Ok(u32::from(byte - b'a') + 26),
                b'0'..=b'9' => Ok(u32::from(byte - b'0') + 52),
                b'+' => Ok(62),
                b'/' => Ok(63),
                _ => Err(format!("bad base64 character {:?}", char::from(byte))),
            }
        };
        let text = text.trim().as_bytes();
        if !text.len().is_multiple_of(4) {
            return Err("base64 length isn't a multiple of 4".into());
        }
        let mut out = Vec::with_capacity(text.len() / 4 * 3);
        for chunk in text.chunks(4) {
            let padding = chunk.iter().rev().take_while(|byte| **byte == b'=').count();
            let mut n = 0;
            for byte in &chunk[..4 - padding] {
                n = (n << 6) | value(*byte)?;
            }
            n <<= 6 * padding as u32;
            let bytes = [(n >> 16) as u8, (n >> 8) as u8, n as u8];
            out.extend_from_slice(&bytes[..3 - padding]);
        }
        Ok(out)
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use testresult::TestResult;

    use super::HALF_MAP;
    use super::LINK_PACE;
    use super::NavCluster;
    use super::NavEdge;
    use super::NavGraph;
    use super::NavLink;
    use super::NavNode;
    use super::NavSample;
    use super::Pass;
    use super::base64;
    use crate::ids::FactionId;
    use crate::ids::ItemId;
    use crate::ids::MapId;
    use crate::reputation::Standing;

    /// Two clusters side by side (columns 0 and 1 of row 0), one portal each, joined both
    /// ways; 2 × 2 samples per cluster.
    pub(crate) fn two_clusters() -> NavGraph {
        let size = 100.0;
        let node = |east: f32| NavNode {
            x: HALF_MAP - 50.0,
            y: HALF_MAP - east,
            z: 0.0,
        };
        let samples = |portal_east: f32, cluster: f32| -> Vec<NavSample> {
            (0..4)
                .map(|index| {
                    let (row, column) = (index / 2, index % 2);
                    let x = HALF_MAP - (25.0 + 50.0 * row as f32);
                    let east = cluster * size + 25.0 + 50.0 * column as f32;
                    let distance = (east - portal_east).hypot(25.0);
                    NavSample::new(x, HALF_MAP - east, 0, &[Some(distance)], &[Some(distance)])
                })
                .collect()
        };
        let mut clusters = std::collections::BTreeMap::new();
        clusters.insert(
            0,
            NavCluster {
                portals: vec![0],
                samples: samples(99.0, 0.0),
                anchors: Vec::new(),
                open: None,
            },
        );
        clusters.insert(
            1,
            NavCluster {
                portals: vec![1],
                samples: samples(101.0, 1.0),
                anchors: Vec::new(),
                open: None,
            },
        );
        NavGraph {
            map: MapId(1),
            cluster_size: size,
            clusters_per_side: 4,
            samples_per_side: 2,
            nodes: vec![node(99.0), node(101.0)],
            edge_start: vec![0, 1, 2],
            edges: vec![
                NavEdge {
                    to: 1,
                    cost: 2.0,
                    length: 2.0,
                },
                NavEdge {
                    to: 0,
                    cost: 2.0,
                    length: 2.0,
                },
            ],
            clusters,
            shape_start: vec![0, 1, 1],
            shape_points: vec![[HALF_MAP - 50.0, HALF_MAP - 60.0]],
            links: Vec::new(),
            blocking: Vec::new(),
            cache: Default::default(),
        }
    }

    #[test]
    fn round_trips_through_bytes_and_text() -> TestResult {
        let graph = two_clusters();
        let bytes = graph.encode();
        let back = NavGraph::decode(&bytes)?;
        // Shapes to within 1/255 of a cluster (they're for drawing), edges to a quarter yard.
        let [x, y] = back.shape(0)[0];
        assert!((x - (HALF_MAP - 50.0)).abs() < 0.4 && (y - (HALF_MAP - 60.0)).abs() < 0.4);
        assert!(back.shape(1).is_empty());
        assert_eq!(back.edge_start, graph.edge_start);
        for (a, b) in back.edges.iter().zip(&graph.edges) {
            assert_eq!(a.to, b.to);
            assert!((a.cost - b.cost).abs() <= 0.125 && (a.length - b.length).abs() <= 0.125);
        }
        // Read back and written again, the bytes are the same: nothing drifts.
        assert_eq!(back.encode(), bytes);
        let text = ron::to_string(&back)?;
        assert!(text.starts_with('"'));
        let again: NavGraph = ron::from_str(&text)?;
        assert_eq!(again, back);
        assert!(NavGraph::decode(b"nonsense").is_err());
        Ok(())
    }

    #[test]
    fn the_largest_part_is_the_network() {
        // Nodes 0, 1 and 5 reach each other; 2 and 3 too, apart from them; 4 only 3 reaches.
        // Only the first three are the largest part.
        let mut graph = two_clusters();
        for east in [130.0, 160.0, 190.0, 150.0] {
            graph.nodes.push(NavNode {
                x: HALF_MAP - 50.0,
                y: HALF_MAP - east,
                z: 0.0,
            });
        }
        let edge = |to: u32| NavEdge {
            to,
            cost: 1.0,
            length: 1.0,
        };
        // 0 <-> 1 <-> 5; 2 <-> 3; 3 -> 4.
        graph.edges = vec![
            edge(1),
            edge(0),
            edge(5),
            edge(3),
            edge(2),
            edge(4),
            edge(1),
        ];
        graph.edge_start = vec![0, 1, 3, 4, 6, 6, 7];
        graph.shape_start = Vec::new();
        graph.shape_points = Vec::new();
        let (reached, leads) = graph.largest_reach();
        assert_eq!(reached, vec![true, true, false, false, false, true]);
        assert_eq!(leads, vec![true, true, false, false, false, true]);
    }

    #[test]
    fn each_island_has_its_network_but_a_space_dropped_into_has_none() {
        // Three rings, each walked round both ways: a continent of 100 nodes, a space under
        // its streets of 80 it drops into (one way, from node 0), and an island of 70 apart.
        let mut graph = two_clusters();
        let rings = [(0u32, 100u32), (100, 80), (180, 70)];
        let count = 250;
        graph.nodes = (0..count)
            .map(|node| NavNode {
                x: HALF_MAP - 50.0,
                y: HALF_MAP - 10.0 - node as f32,
                z: 0.0,
            })
            .collect();
        let edge = |to: u32| NavEdge {
            to,
            cost: 1.0,
            length: 1.0,
        };
        let (mut edges, mut edge_start) = (Vec::new(), vec![0]);
        for node in 0..count {
            let (first, size) = rings
                .into_iter()
                .find(|(first, size)| (*first..first + size).contains(&node))
                .unwrap_or_default();
            let at = node - first;
            edges.push(edge(first + (at + 1) % size));
            edges.push(edge(first + (at + size - 1) % size));
            if node == 0 {
                edges.push(edge(100));
            }
            edge_start.push(edges.len() as u32);
        }
        graph.edges = edges;
        graph.edge_start = edge_start;
        graph.shape_start = Vec::new();
        graph.shape_points = Vec::new();
        let ring = |first: u32| first as usize;
        let (reached, leads) = graph.network_reach();
        // Everything is reached from a network; the space leads into none.
        assert!(reached.iter().all(|flag| *flag));
        assert!(leads[ring(0)] && leads[ring(180)] && leads[249]);
        assert!(!leads[ring(100)] && !leads[179]);
        // Counted by size, the space is a main part; only the largest leaves out the island.
        let (_, main_leads) = graph.main_reach();
        assert!(main_leads[ring(100)]);
        let (largest_reached, _) = graph.largest_reach();
        assert!(!largest_reached[ring(180)]);
    }

    #[test]
    fn links_round_trip() -> TestResult {
        let mut graph = two_clusters();
        // The edge from 0 to 1 is a 20-second ride instead.
        let link = NavLink {
            from: 0,
            to: 1,
            seconds: 20.0,
            pass: None,
        };
        graph.edges[0] = link.edge();
        graph.links = vec![link];
        let bytes = graph.encode();
        let back = NavGraph::decode(&bytes)?;
        assert_eq!(back.links, graph.links);
        assert_eq!(back.links_from(0), &[link]);
        assert!(back.links_from(1).is_empty());
        assert_eq!(back.edges[0].length, 0.0);
        assert_eq!(back.edges[0].cost, 20.0 * LINK_PACE);
        assert_eq!(back.encode(), bytes);
        // Older graphs have none (nor, before version 10, spawns with no way round: the
        // last byte, a count of none).
        let mut old = two_clusters().encode();
        old[..8].copy_from_slice(b"WGMNAV6\0");
        old.truncate(old.len() - 2);
        assert!(NavGraph::decode(&old)?.links.is_empty());
        // Version 7's links have no keys.
        let mut seven = bytes.clone();
        seven[..8].copy_from_slice(b"WGMNAV7\0");
        seven.truncate(seven.len() - 2);
        assert_eq!(NavGraph::decode(&seven)?.links, graph.links);
        // Nor version 8's or 9's here: a 0 for none, as now.
        for magic in [b"WGMNAV8\0", b"WGMNAV9\0"] {
            let mut older = bytes.clone();
            older[..8].copy_from_slice(magic);
            older.truncate(older.len() - 1);
            assert_eq!(NavGraph::decode(&older)?.links, graph.links);
        }
        Ok(())
    }

    #[test]
    fn spawns_with_no_way_round_round_trip() -> TestResult {
        let mut graph = two_clusters();
        graph.blocking = vec![[-1200.25, 310.5], [40.0, -7.125]];
        let bytes = graph.encode();
        let back = NavGraph::decode(&bytes)?;
        assert_eq!(back.blocking, graph.blocking);
        assert!(back.blocks(-1200.25, 310.5));
        // Within a yard of one: a spawn a re-import moved a little.
        assert!(back.blocks(40.5, -6.5));
        assert!(!back.blocks(41.5, -7.125));
        assert!(!back.blocks(0.0, 0.0));
        // A version 9 graph has none.
        let mut nine = two_clusters().encode();
        nine[..8].copy_from_slice(b"WGMNAV9\0");
        nine.truncate(nine.len() - 1);
        assert!(NavGraph::decode(&nine)?.blocking.is_empty());
        Ok(())
    }

    #[test]
    fn a_locked_door_opens_with_its_key() -> TestResult {
        let mut graph = two_clusters();
        let key = ItemId(5396);
        let door = NavLink {
            from: 0,
            to: 1,
            seconds: 3.0,
            pass: Some(Pass::Key(key)),
        };
        graph.edges[0] = door.edge();
        graph.links = vec![door];
        let bytes = graph.encode();
        let back = NavGraph::decode(&bytes)?;
        assert_eq!(back.links, graph.links);
        assert_eq!(back.door_keys(), vec![key]);
        let opened = back.opened(|pass| pass == Pass::Key(key));
        assert_eq!(opened, 1);
        assert_eq!(back.opened(|_| false), 0);
        assert!(back.passes(&door, opened));
        assert!(!back.passes(&door, 0));
        assert!(!back.locked(0, &back.edges[0], opened));
        assert!(back.locked(0, &back.edges[0], 0));
        // Rides need no key.
        let ride = NavLink { pass: None, ..door };
        assert!(back.passes(&ride, 0));
        // Version 8 wrote the key's id plus one (5397: 0x95 0x2a), where now a 1 and the id
        // (5396: 0x94 0x2a) follow, before the count of spawns with no way round (none).
        assert_eq!(bytes[bytes.len() - 4..], [1, 0x94, 0x2a, 0]);
        let mut eight = bytes[..bytes.len() - 4].to_vec();
        eight.extend([0x95, 0x2a]);
        eight[..8].copy_from_slice(b"WGMNAV8\0");
        assert_eq!(NavGraph::decode(&eight)?.links, graph.links);
        Ok(())
    }

    #[test]
    fn a_tunnel_lets_through_those_standing_high_enough() -> TestResult {
        let mut graph = two_clusters();
        let timbermaw = Pass::Standing(FactionId(576), Standing::Unfriendly);
        let key = Pass::Key(ItemId(5396));
        let mouth = NavLink {
            from: 0,
            to: 1,
            seconds: 3.0,
            pass: Some(timbermaw),
        };
        let door = NavLink {
            from: 1,
            to: 0,
            seconds: 3.0,
            pass: Some(key),
        };
        graph.edges[0] = mouth.edge();
        graph.links = vec![mouth, door];
        let back = NavGraph::decode(&graph.encode())?;
        assert_eq!(back.links, graph.links);
        // Keys first, then standings.
        assert_eq!(back.door_passes(), vec![key, timbermaw]);
        assert_eq!(back.door_keys(), vec![ItemId(5396)]);
        let opened = back.opened(|pass| pass == timbermaw);
        assert_eq!(opened, 2);
        assert!(back.passes(&mouth, opened));
        assert!(!back.passes(&door, opened));
        assert!(back.locked(0, &back.edges[0], 0));
        Ok(())
    }

    #[test]
    fn anchors_round_trip_and_stand_for_their_place() -> TestResult {
        let mut graph = two_clusters();
        let place = (HALF_MAP - 70.0, HALF_MAP - 30.0);
        let spot = NavSample::new(HALF_MAP - 80.0, HALF_MAP - 35.0, 1, &[Some(60.0)], &[None]);
        let cluster = graph.clusters.get_mut(&0).ok_or("cluster 0")?;
        cluster.set_anchor(place.0, place.1, spot.clone(), 4);
        // Set again: replaced, not added.
        cluster.set_anchor(place.0 + 0.5, place.1, spot, 4);
        assert_eq!(cluster.anchors.len(), 1);
        assert_eq!(cluster.samples.len(), 5);
        assert_eq!(cluster.anchor_at(place.0, place.1 - 0.5, 4), Some(4));
        assert_eq!(cluster.anchor_at(place.0 - 5.0, place.1, 4), None);
        let bytes = graph.encode();
        let back = NavGraph::decode(&bytes)?;
        let anchored = &back.clusters[&0];
        assert_eq!(anchored.anchors, vec![[place.0, place.1]]);
        let spot = &anchored.samples[4];
        assert_eq!(spot.component, 1);
        assert!(
            spot.to_portal(0)
                .is_some_and(|cost| (cost - 60.0).abs() <= 2.0)
        );
        assert_eq!(spot.from_portal(0), None);
        assert_eq!(back.encode(), bytes);
        Ok(())
    }

    #[test]
    fn base64_round_trips() -> TestResult {
        for bytes in [&b""[..], b"a", b"ab", b"abc", b"abcd", &[0, 255, 128, 7, 9]] {
            assert_eq!(base64::decode(&base64::encode(bytes))?, bytes);
        }
        assert_eq!(base64::encode(b"Man"), "TWFu");
        assert_eq!(base64::encode(b"Ma"), "TWE=");
        Ok(())
    }

    #[test]
    fn locates_points_in_clusters_and_samples() {
        let graph = two_clusters();
        assert_eq!(graph.locate(HALF_MAP - 10.0, HALF_MAP - 10.0), Some((0, 0)));
        assert_eq!(
            graph.locate(HALF_MAP - 60.0, HALF_MAP - 160.0),
            Some((1, 3))
        );
        assert_eq!(graph.locate(HALF_MAP + 1.0, HALF_MAP - 10.0), None);
        let sample = &graph.clusters[&1].samples[3];
        assert!(sample.to_portal(0).is_some_and(|cost| cost > 0.0));
        assert_eq!(sample.to_portal(5), None);
    }
}

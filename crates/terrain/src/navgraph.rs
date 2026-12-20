//! Builds the navigation graph ([`model::navigation::NavGraph`]) from the walk grid, the way
//! HPA* does: clusters of [`CLUSTER_CELLS`] cells, a portal on each side of every opening
//! between neighbouring clusters, and edges between the portals of a cluster costed by a search
//! over its cells. Pure: tiles come through the [`Grids`] loader.
//!
//! The work goes row by row of clusters, so only two rows of tiles are loaded at a time.
//!
//! Rides the terrain doesn't show (elevators) come in as [`Ride`]s: each end becomes a portal
//! of its cluster, and the two are linked.

use std::cmp::Reverse;
use std::collections::BTreeMap;
use std::collections::BTreeSet;
use std::collections::BinaryHeap;
use std::collections::HashMap;
use std::hash::DefaultHasher;
use std::hash::Hash;
use std::hash::Hasher;
use std::sync::Mutex;
use std::sync::atomic::AtomicUsize;
use std::sync::atomic::Ordering;

use model::MapId;
use model::Pass;
use model::navigation::NavCache;
use model::navigation::NavCluster;
use model::navigation::NavEdge;
use model::navigation::NavGraph;
use model::navigation::NavLink;
use model::navigation::NavNode;
use model::navigation::NavSample;
use model::navigation::OpenGround;

use crate::coords::TileId;
use crate::grid::CELL_SIZE;
use crate::grid::CELLS_PER_TILE;
use crate::grid::Cell;
use crate::grid::GRID_SIDE;
use crate::grid::Grids;
use crate::grid::Loaded;
use crate::grid::TileGrid;
use crate::grid::WalkRules;
use crate::grid::cell_at;
use crate::grid::cell_centre;
use crate::grid::corner_band;
use crate::grid::corner_of;
use crate::grid::step_cost;

/// Cells per cluster side: half a tile (~267 yards).
pub const CLUSTER_CELLS: u32 = 256;
/// Sample spots per cluster side (~33 yards apart).
pub const SAMPLES: u32 = 8;
/// Longest opening one portal pair stands for by default, in cells; longer ones get several.
pub const MAX_OPENING: u32 = 128;
/// By default, crossings into a part of a cluster with fewer surfaces than this aren't
/// openings: a single cell up a steep face, a rock top, cut off from everything else in the
/// cluster, would get a portal of its own that leads nowhere. Unless the part crosses into
/// two parts or more of the cluster across the border: then it's a way between them (a ramp
/// that dips over the border and back, as Undercity's from the elevators down to its lower
/// level).
pub const MIN_PART: u32 = 16;

/// A surface of a cluster: row, column and layer, in the cluster's cells.
type Spot = (usize, usize, usize);

/// A portal: a cell's surface on a cluster's border.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
struct Portal {
    gx: u32,
    gy: u32,
    layer: usize,
}

/// A ride the terrain doesn't show (an elevator: its car moves, so the walk grid has only its
/// shaft): the floors it stops at, as world points with their heights, and the seconds it
/// takes either way, waiting included. The graph joins the two with a link each way
/// ([`NavLink`]). A locked door a key opens is one too, from one side of its wall to the
/// other ([`crate::doors::Wall::ride`]), and so is a tunnel's mouth those standing high enough
/// with a faction go through (Timbermaw Hold's).
#[derive(Clone, Debug, PartialEq)]
pub struct Ride {
    pub name: String,
    pub ends: [(f32, f32, f32); 2],
    pub seconds: f32,
    /// A door's key, or the standing a tunnel needs: only those with it take the ride
    /// ([`NavLink::pass`]).
    pub pass: Option<Pass>,
}

/// How far from a ride's end its floor may be: in cells (about yards) across, and in yards
/// up or down.
const RIDE_REACH: i64 = 3;
const RIDE_HEIGHT: f32 = 3.0;

/// The floor a ride's end stops at: the surface that can be stood on (not steep, not swum)
/// nearest the point, within [`RIDE_REACH`] cells and [`RIDE_HEIGHT`] yards of its height.
/// Returns its cell, layer and height.
pub fn ride_end<F: FnMut(TileId) -> Option<TileGrid>>(
    grids: &mut Grids<F>,
    (x, y, z): (f32, f32, f32),
    rules: &WalkRules,
) -> Option<(u32, u32, usize, f32)> {
    let (gx, gy) = cell_at(x, y)?;
    let mut best: Option<(f32, (u32, u32, usize, f32))> = None;
    for dy in -RIDE_REACH..=RIDE_REACH {
        for dx in -RIDE_REACH..=RIDE_REACH {
            let (Ok(cx), Ok(cy)) = (
                u32::try_from(i64::from(gx) + dx),
                u32::try_from(i64::from(gy) + dy),
            ) else {
                continue;
            };
            for layer in 0..grids.layers(cx, cy) {
                let Some(cell) = grids.cell(cx, cy, layer) else {
                    continue;
                };
                let up = (cell.ground - z).abs();
                if cell.steep || cell.swims(rules) || up > RIDE_HEIGHT {
                    continue;
                }
                let (px, py) = cell_centre(cx, cy);
                let off = ((px - x) * (px - x) + (py - y) * (py - y)).sqrt() + up;
                if best.is_none_or(|(known, _)| off < known) {
                    best = Some((off, (cx, cy, layer, cell.ground)));
                }
            }
        }
    }
    best.map(|(_, found)| found)
}

/// Builds the graph for the given tiles of one map, with open ground found and built
/// straight ([`build_with`]).
pub fn build<F: FnMut(TileId) -> Option<TileGrid>>(
    grids: &mut Grids<F>,
    map: MapId,
    tiles: &[TileId],
    rules: &WalkRules,
    max_opening: u32,
    min_part: u32,
    progress: impl FnMut(u32, u32),
) -> NavGraph {
    build_with(
        grids,
        map,
        tiles,
        rules,
        max_opening,
        min_part,
        true,
        &[],
        1,
        progress,
    )
}

/// [`build`], choosing whether open ground is found (`open_ground`) or every cluster searched
/// (to compare the two), with `rides` (elevators) linked, and the clusters of each row
/// worked on by `threads` threads at once. A ride whose ends don't both land on a floor of
/// these tiles ([`ride_end`]) is left out. The graph is the same whatever `threads`.
#[allow(clippy::too_many_arguments)]
pub fn build_with<F: FnMut(TileId) -> Option<TileGrid>>(
    grids: &mut Grids<F>,
    map: MapId,
    tiles: &[TileId],
    rules: &WalkRules,
    max_opening: u32,
    min_part: u32,
    open_ground: bool,
    rides: &[Ride],
    threads: usize,
    mut progress: impl FnMut(u32, u32),
) -> NavGraph {
    let per_tile = CELLS_PER_TILE as u32 / CLUSTER_CELLS;
    let side = GRID_SIDE / CLUSTER_CELLS;
    let tile_of = |cx: u32, cy: u32| TileId {
        x: (cx / per_tile) as u8,
        y: (cy / per_tile) as u8,
    };
    let has_tile = |cx: u32, cy: u32| {
        tiles.contains(&TileId {
            x: (cx / per_tile) as u8,
            y: (cy / per_tile) as u8,
        })
    };
    let rows: Vec<u32> = (0..side)
        .filter(|cy| (0..side).any(|cx| has_tile(cx, *cy)))
        .collect();
    let mut nodes = Nodes::default();
    let mut edges: Vec<Edge> = Vec::new();
    // Portals of each cluster, found as its borders are worked through.
    let mut portals: BTreeMap<u32, Vec<u32>> = BTreeMap::new();
    // The connected parts along each cluster's borders, for this row and the next.
    let mut parts: BTreeMap<u32, BorderParts> = BTreeMap::new();
    let mut clusters = BTreeMap::new();
    // Rides: each end a portal of its cluster, the two linked both ways. Their clusters are
    // searched, never taken as open ground (whose straight ways would join the ends on foot).
    let mut links = Vec::new();
    let mut ridden = BTreeSet::new();
    for ride in rides {
        let mut ends = Vec::new();
        for end in ride.ends {
            let Some((gx, gy, layer, _)) = ride_end(grids, end, rules) else {
                break;
            };
            let (cx, cy) = (gx / CLUSTER_CELLS, gy / CLUSTER_CELLS);
            if !has_tile(cx, cy) {
                break;
            }
            ends.push((
                nodes.get(Portal { gx, gy, layer }, &grids.view()),
                cy * side + cx,
            ));
        }
        let [(a, a_cluster), (b, b_cluster)] = ends[..] else {
            tracing::warn!("{}: no floor at both ends", ride.name);
            continue;
        };
        for (node, cluster) in [(a, a_cluster), (b, b_cluster)] {
            portals.entry(cluster).or_default().push(node);
            ridden.insert(cluster);
        }
        for (from, to) in [(a, b), (b, a)] {
            let link = NavLink {
                from,
                to,
                seconds: ride.seconds,
                pass: ride.pass,
            };
            edges.push((from, link.edge(), Vec::new()));
            links.push(link);
        }
    }
    links.sort_by_key(|link| (link.from, link.to));
    for (done, &cy) in rows.iter().enumerate() {
        progress(done as u32, rows.len() as u32);
        // This row's tiles and the next's, loaded first for the threads to share.
        for y in [cy, cy + 1] {
            for cx in 0..side {
                if y < side && has_tile(cx, y) {
                    grids.tile(tile_of(cx, y));
                }
            }
        }
        let tiles = grids.view();
        // The connected parts along the borders of this row's clusters and the next row's,
        // where not known yet.
        let needed: Vec<(u32, u32, u32)> = [cy, cy + 1]
            .into_iter()
            .filter(|y| *y < side)
            .flat_map(|y| (0..side).map(move |x| (x, y)))
            .filter(|(x, y)| has_tile(*x, *y) && !parts.contains_key(&(y * side + x)))
            .map(|(x, y)| (y * side + x, x, y))
            .collect();
        let found = parallel_map(&needed, threads, |(_, x, y)| {
            tiles
                .tile(tile_of(*x, *y))
                .map(|grid| border_parts(grid, *x, *y, rules, min_part))
                .unwrap_or_default()
        });
        for ((index, ..), found) in needed.iter().zip(found) {
            parts.insert(*index, found);
        }
        // Openings to the east and south of every cluster in the row.
        let borders: Vec<(u32, bool, (u32, u32))> = (0..side)
            .filter(|cx| has_tile(*cx, cy))
            .flat_map(|cx| [(cx, true, (cx + 1, cy)), (cx, false, (cx, cy + 1))])
            .filter(|(_, _, (x, y))| *x < side && *y < side && has_tile(*x, *y))
            .collect();
        let found = parallel_map(&borders, threads, |(cx, east, (x, y))| {
            let (a, b) = (&parts[&(cy * side + cx)], &parts[&(y * side + x)]);
            let (a_side, b_side) = if *east {
                (&a.east, &b.west)
            } else {
                (&a.south, &b.north)
            };
            openings(
                &tiles,
                *cx,
                cy,
                *east,
                (a_side, b_side),
                (&a.small, &b.small),
                rules,
                max_opening,
            )
        });
        for ((cx, _, (x, y)), found) in borders.iter().zip(found) {
            let (a_cluster, b_cluster) = (cy * side + cx, y * side + x);
            for (a, b, forward, backward) in found {
                let from = nodes.get(a, &tiles);
                let to = nodes.get(b, &tiles);
                for (start, end, step) in [(from, to, forward), (to, from, backward)] {
                    if let Some((cost, length)) = step {
                        edges.push((
                            start,
                            NavEdge {
                                to: end,
                                cost,
                                length,
                            },
                            Vec::new(),
                        ));
                    }
                }
                portals.entry(a_cluster).or_default().push(from);
                portals.entry(b_cluster).or_default().push(to);
            }
        }
        // Then each cluster of the row: every border is known now.
        let row: Vec<ClusterWork> = (0..side)
            .filter(|cx| has_tile(*cx, cy))
            .map(|cx| {
                let index = cy * side + cx;
                let mut own: Vec<u32> = portals.remove(&index).unwrap_or_default();
                own.sort_unstable();
                own.dedup();
                let cells: Vec<Portal> = own.iter().map(|id| nodes.portals[*id as usize]).collect();
                let find_open = open_ground && !ridden.contains(&index);
                (index, cx, own, cells, find_open)
            })
            .collect();
        let built = parallel_map(&row, threads, |(_, cx, own, cells, find_open)| {
            let grid = tiles.tile(tile_of(*cx, cy))?;
            cluster(grid, *cx, cy, own, cells, rules, *find_open, None)
        });
        for ((index, ..), built) in row.iter().zip(built) {
            if let Some((cluster, inner)) = built {
                edges.extend(inner);
                clusters.insert(*index, cluster);
            }
        }
        parts.retain(|index, _| *index >= (cy + 1) * side);
        // Tiles above this row aren't needed again.
        let done_tiles = (cy + 1) / per_tile;
        grids.unload(|id| u32::from(id.y) < done_tiles);
    }
    progress(rows.len() as u32, rows.len() as u32);
    let Nodes {
        nodes,
        portals: portal_cells,
        ..
    } = nodes;
    let mut graph = assemble(map, nodes, edges, clusters, links);
    // Spots on the walkable network: a block whose spot is in a void (under Orgrimmar's
    // streets) moves onto a floor on it, where the block has one.
    let moved = respot(grids, &mut graph, &portal_cells, rules, threads, None);
    tracing::info!("{moved} spots moved onto the walkable network");
    // Open clusters' ways and costs, as reading the graph back fills them.
    graph.fill_open();
    graph
}

/// The graph from its nodes, edges (each from a node, with its shape), clusters and links:
/// edges in order of where they start and end, their shapes alongside.
fn assemble(
    map: MapId,
    nodes: Vec<NavNode>,
    mut edges: Vec<Edge>,
    clusters: BTreeMap<u32, NavCluster>,
    mut links: Vec<NavLink>,
) -> NavGraph {
    edges.sort_by_key(|(from, edge, _)| (*from, edge.to));
    links.sort_by_key(|link| (link.from, link.to));
    let mut edge_start = vec![0u32; nodes.len() + 1];
    for (from, ..) in &edges {
        edge_start[*from as usize + 1] += 1;
    }
    let mut shape_start = Vec::with_capacity(edges.len() + 1);
    let mut shape_points = Vec::new();
    for (.., shape) in &edges {
        shape_start.push(shape_points.len() as u32);
        shape_points.extend_from_slice(shape);
    }
    shape_start.push(shape_points.len() as u32);
    for index in 1..edge_start.len() {
        edge_start[index] += edge_start[index - 1];
    }
    NavGraph {
        map,
        cluster_size: CLUSTER_CELLS as f32 * CELL_SIZE,
        clusters_per_side: GRID_SIDE / CLUSTER_CELLS,
        samples_per_side: SAMPLES,
        nodes,
        edge_start,
        edges: edges.into_iter().map(|(_, edge, _)| edge).collect(),
        clusters,
        shape_start,
        shape_points,
        links,
        blocking: Vec::new(),
        cache: NavCache::default(),
    }
}

/// A graph's parts as hashes that don't depend on how its nodes are numbered: nodes by
/// place, edges and links by their ends' places, and each cluster with its portals' places
/// and every spot's costs by portal place. Two graphs built differently (a full build, an
/// area rebuilt into one) are the same when their fingerprints are.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Fingerprint {
    /// Sorted.
    pub nodes: Vec<u64>,
    pub edges: Vec<u64>,
    pub links: Vec<u64>,
    /// By cluster index.
    pub clusters: BTreeMap<u32, u64>,
}

/// The graph's [`Fingerprint`].
pub fn fingerprint(graph: &NavGraph) -> Fingerprint {
    fn hash_of<T: Hash>(value: &T) -> u64 {
        let mut hasher = DefaultHasher::new();
        value.hash(&mut hasher);
        hasher.finish()
    }
    let key = |node: u32| {
        let found = graph.nodes[node as usize];
        (found.x.to_bits(), found.y.to_bits(), found.z.to_bits())
    };
    let sorted = |mut values: Vec<u64>| {
        values.sort_unstable();
        values
    };
    let nodes = sorted(
        (0..graph.nodes.len() as u32)
            .map(|node| hash_of(&key(node)))
            .collect(),
    );
    let edges = sorted(
        (0..graph.nodes.len() as u32)
            .flat_map(|from| {
                graph.edge_range(from).map(move |edge| {
                    let found = graph.edges[edge];
                    let shape: Vec<_> = graph
                        .shape(edge)
                        .iter()
                        .map(|[x, y]| (x.to_bits(), y.to_bits()))
                        .collect();
                    let cost = (found.cost.to_bits(), found.length.to_bits());
                    hash_of(&(key(from), key(found.to), cost, shape))
                })
            })
            .collect(),
    );
    let links = sorted(
        graph
            .links
            .iter()
            .map(|link| {
                let seconds = link.seconds.to_bits();
                hash_of(&(key(link.from), key(link.to), seconds, link.pass))
            })
            .collect(),
    );
    let clusters = graph
        .clusters
        .iter()
        .map(|(index, cluster)| {
            let portals: Vec<_> = cluster.portals.iter().map(|node| key(*node)).collect();
            let spots: Vec<_> = cluster
                .samples
                .iter()
                .map(|spot| {
                    let bits = |cost: Option<f32>| cost.map(f32::to_bits);
                    let mut costs: Vec<_> = portals
                        .iter()
                        .enumerate()
                        .map(|(place, portal)| {
                            let to = bits(spot.to_portal(place));
                            (*portal, to, bits(spot.from_portal(place)))
                        })
                        .collect();
                    costs.sort_unstable();
                    let place = (spot.x.to_bits(), spot.y.to_bits());
                    (place, spot.component, spot.cut_off(), costs)
                })
                .collect();
            let mut places = portals.clone();
            places.sort_unstable();
            let open = cluster.open.map(|ground| (ground.length, ground.cost));
            let anchors: Vec<_> = cluster
                .anchors
                .iter()
                .map(|[x, y]| (x.to_bits(), y.to_bits()))
                .collect();
            (*index, hash_of(&(places, open, anchors, spots)))
        })
        .collect();
    Fingerprint {
        nodes,
        edges,
        links,
        clusters,
    }
}

/// What [`rebuild_area`] did.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Rebuilt {
    /// Clusters of the area searched again, and clusters bordering it.
    pub area: usize,
    pub ring: usize,
    /// Nodes the graph had there, and has now.
    pub nodes_before: usize,
    pub nodes_after: usize,
    /// The places of the anchors (docks, teleports' spots, places on their own floor) the
    /// rebuilt clusters had: to anchor again once the graph is pruned.
    pub anchors: Vec<(f32, f32)>,
    /// The clusters searched again: the area's and the ring's.
    pub clusters: BTreeSet<u32>,
}

/// Rebuilds the part of a graph over `area` (tiles of its map) from the walk grid as it is
/// now, keeping the rest: a fix tried in one place in a minute, against the whole map's graph,
/// rather than building the map again. The area's clusters and the ones bordering it (the
/// ring) are searched again, with every border of theirs crossed again: the ring's borders
/// with the rest join the nodes already there. So where the grid and the code haven't changed
/// the graph comes out as a full build's ([`build_with`], then pruned) would. Rides (`rides`,
/// elevators) with both ends in rebuilt clusters are placed again; other links stay.
///
/// The rebuilt part comes back unpruned, its spots moved onto the network ([`respot`]); the
/// caller prunes the graph ([`NavGraph::prune`]) and anchors [`Rebuilt::anchors`] again.
#[allow(clippy::too_many_arguments)]
pub fn rebuild_area<F: FnMut(TileId) -> Option<TileGrid>>(
    grids: &mut Grids<F>,
    graph: &mut NavGraph,
    area: &[TileId],
    rules: &WalkRules,
    max_opening: u32,
    min_part: u32,
    open_ground: bool,
    rides: &[Ride],
    threads: usize,
) -> Result<Rebuilt, String> {
    let per_tile = CELLS_PER_TILE as u32 / CLUSTER_CELLS;
    let side = GRID_SIDE / CLUSTER_CELLS;
    if graph.clusters_per_side != side || graph.samples_per_side != SAMPLES {
        return Err(format!(
            "the graph has {} clusters a side and {}² spots each; this build makes {side} and \
             {SAMPLES}²: build it again whole",
            graph.clusters_per_side, graph.samples_per_side
        ));
    }
    let tile_of = |index: u32| TileId {
        x: (index % side / per_tile) as u8,
        y: (index / side / per_tile) as u8,
    };
    let neighbours = |index: u32| {
        let (cx, cy) = (index % side, index / side);
        [
            (cy > 0).then(|| index - side),
            (cy + 1 < side).then(|| index + side),
            (cx > 0).then(|| index - 1),
            (cx + 1 < side).then(|| index + 1),
        ]
    };
    // The area's clusters, the ring round them, and the clusters across the ring's outer
    // borders (whose parts and nodes the ring's crossings need).
    let mut inside = BTreeSet::new();
    for tile in area {
        if grids.tile(*tile).is_none() {
            continue;
        }
        for dy in 0..per_tile {
            for dx in 0..per_tile {
                let (cx, cy) = (
                    u32::from(tile.x) * per_tile + dx,
                    u32::from(tile.y) * per_tile + dy,
                );
                inside.insert(cy * side + cx);
            }
        }
    }
    let mut around = |of: &BTreeSet<u32>, not: &BTreeSet<u32>| {
        let mut found = BTreeSet::new();
        for index in of {
            for next in neighbours(*index).into_iter().flatten() {
                if !not.contains(&next) && grids.tile(tile_of(next)).is_some() {
                    found.insert(next);
                }
            }
        }
        found
    };
    let ring = around(&inside, &inside);
    let rebuilt: BTreeSet<u32> = inside.union(&ring).copied().collect();
    let beyond = around(&ring, &rebuilt);
    let cluster_of = |gx: u32, gy: u32| (gy / CLUSTER_CELLS) * side + gx / CLUSTER_CELLS;
    let homes: Vec<u32> = graph
        .nodes
        .iter()
        .map(|node| cell_at(node.x, node.y).map_or(u32::MAX, |(gx, gy)| cluster_of(gx, gy)))
        .collect();
    let count = graph.nodes.len();
    let in_rebuilt = |node: u32| rebuilt.contains(&homes[node as usize]);
    // Nodes already there that crossings and rides may land on: kept links' ends in rebuilt
    // clusters, and the nodes of the clusters beyond. Each at its surface on the grid as it
    // is now: its height exactly, else the nearest within a yard.
    let tiles = grids.view();
    let surface = |node: &NavNode| -> Option<Portal> {
        let (gx, gy) = cell_at(node.x, node.y)?;
        let (mut exact, mut near): (Option<usize>, Option<(f32, usize)>) = (None, None);
        for layer in 0..tiles.layers(gx, gy) {
            let Some(cell) = tiles.cell(gx, gy, layer) else {
                continue;
            };
            let off = (cell.ground - node.z).abs();
            if off == 0.0 && exact.is_none() {
                exact = Some(layer);
            } else if off <= 1.0 && near.is_none_or(|(known, _)| off < known) {
                near = Some((off, layer));
            }
        }
        let layer = exact.or(near.map(|(_, layer)| layer))?;
        Some(Portal { gx, gy, layer })
    };
    let mut nodes = Nodes {
        nodes: graph.nodes.clone(),
        portals: vec![
            Portal {
                gx: 0,
                gy: 0,
                layer: usize::MAX,
            };
            count
        ],
        ids: BTreeMap::new(),
    };
    // Links with an end outside the rebuilt clusters stay, on their nodes; the others are
    // placed again from `rides`.
    let mut links = Vec::new();
    let mut portals: BTreeMap<u32, Vec<u32>> = BTreeMap::new();
    let mut ridden = BTreeSet::new();
    for link in &graph.links {
        if in_rebuilt(link.from) && in_rebuilt(link.to) {
            continue;
        }
        let ends = [link.from, link.to];
        let placed: Vec<Option<Portal>> = ends
            .iter()
            .map(|node| {
                if in_rebuilt(*node) {
                    surface(&graph.nodes[*node as usize])
                } else {
                    Some(nodes.portals[*node as usize])
                }
            })
            .collect();
        if placed.iter().any(Option::is_none) {
            tracing::warn!("a ride's end isn't on the grid any more: left out");
            continue;
        }
        for (node, portal) in ends.iter().zip(placed.into_iter().flatten()) {
            if in_rebuilt(*node) {
                nodes.portals[*node as usize] = portal;
                nodes.ids.insert(portal, *node);
                portals
                    .entry(homes[*node as usize])
                    .or_default()
                    .push(*node);
                ridden.insert(homes[*node as usize]);
            }
        }
        links.push(*link);
    }
    for (node, home) in homes.iter().enumerate() {
        if beyond.contains(home)
            && let Some(portal) = surface(&graph.nodes[node])
        {
            nodes.portals[node] = portal;
            nodes.ids.entry(portal).or_insert(node as u32);
        }
    }
    let kept_link: BTreeSet<(u32, u32)> = links.iter().map(|link| (link.from, link.to)).collect();
    // Every node outside the rebuilt clusters stays, and kept links' ends in them; every edge
    // between those, but the ones in or out of a rebuilt cluster (crossed and searched again).
    let keep: Vec<bool> = (0..count as u32)
        .map(|node| !in_rebuilt(node) || nodes.portals[node as usize].layer != usize::MAX)
        .collect();
    let mut edges: Vec<Edge> = Vec::new();
    for from in 0..count as u32 {
        if !keep[from as usize] {
            continue;
        }
        for edge in graph.edge_range(from) {
            let found = graph.edges[edge];
            if !keep[found.to as usize] {
                continue;
            }
            let touches = in_rebuilt(from) || in_rebuilt(found.to);
            if touches && !kept_link.contains(&(from, found.to)) {
                continue;
            }
            edges.push((from, found, graph.shape(edge).to_vec()));
        }
    }
    let nodes_before = (0..count as u32).filter(|node| in_rebuilt(*node)).count();
    // Rides with both ends in rebuilt clusters.
    for ride in rides {
        let mut ends = Vec::new();
        for end in ride.ends {
            let Some((gx, gy, layer, _)) = ride_end(grids, end, rules) else {
                break;
            };
            let cluster = cluster_of(gx, gy);
            if !rebuilt.contains(&cluster) {
                break;
            }
            ends.push((nodes.get(Portal { gx, gy, layer }, &grids.view()), cluster));
        }
        let [(a, a_cluster), (b, b_cluster)] = ends[..] else {
            continue;
        };
        for (node, cluster) in [(a, a_cluster), (b, b_cluster)] {
            portals.entry(cluster).or_default().push(node);
            ridden.insert(cluster);
        }
        for (from, to) in [(a, b), (b, a)] {
            let link = NavLink {
                from,
                to,
                seconds: ride.seconds,
                pass: ride.pass,
            };
            edges.push((from, link.edge(), Vec::new()));
            links.push(link);
        }
    }
    let tiles = grids.view();
    // The parts along the borders of the rebuilt clusters and those beyond.
    let parted: Vec<u32> = rebuilt.union(&beyond).copied().collect();
    let found = parallel_map(&parted, threads, |index| {
        tiles
            .tile(tile_of(*index))
            .map(|grid| border_parts(grid, index % side, index / side, rules, min_part))
            .unwrap_or_default()
    });
    let parts: BTreeMap<u32, BorderParts> = parted.iter().copied().zip(found).collect();
    // Every border of a rebuilt cluster, as (west or north cluster, east or south one, east).
    let mut borders = BTreeSet::new();
    for index in &rebuilt {
        let [north, south, west, east] = neighbours(*index);
        for (next, eastward, after) in [
            (east, true, true),
            (south, false, true),
            (west, true, false),
            (north, false, false),
        ] {
            let Some(next) = next.filter(|next| parts.contains_key(next)) else {
                continue;
            };
            borders.insert(if after {
                (*index, next, eastward)
            } else {
                (next, *index, eastward)
            });
        }
    }
    let borders: Vec<(u32, u32, bool)> = borders.into_iter().collect();
    let found = parallel_map(&borders, threads, |(a, b, east)| {
        let (a_parts, b_parts) = (&parts[a], &parts[b]);
        let (a_side, b_side) = if *east {
            (&a_parts.east, &b_parts.west)
        } else {
            (&a_parts.south, &b_parts.north)
        };
        openings(
            &tiles,
            a % side,
            a / side,
            *east,
            (a_side, b_side),
            (&a_parts.small, &b_parts.small),
            rules,
            max_opening,
        )
    });
    for ((a_cluster, b_cluster, _), found) in borders.iter().zip(found) {
        for (a, b, forward, backward) in found {
            // A node across in a cluster beyond is one already there; where there's none
            // (pruned), the crossing joins nothing, but its rebuilt side stays a portal, as
            // in a full build until pruning.
            let node = |nodes: &mut Nodes, cluster: u32, portal: Portal| {
                if rebuilt.contains(&cluster) {
                    Some(nodes.get(portal, &tiles))
                } else {
                    nodes.ids.get(&portal).copied()
                }
            };
            let from = node(&mut nodes, *a_cluster, a);
            let to = node(&mut nodes, *b_cluster, b);
            if let (Some(from), Some(to)) = (from, to) {
                for (start, end, step) in [(from, to, forward), (to, from, backward)] {
                    if let Some((cost, length)) = step {
                        edges.push((
                            start,
                            NavEdge {
                                to: end,
                                cost,
                                length,
                            },
                            Vec::new(),
                        ));
                    }
                }
            }
            for (cluster, node) in [(*a_cluster, from), (*b_cluster, to)] {
                if let (true, Some(node)) = (rebuilt.contains(&cluster), node) {
                    portals.entry(cluster).or_default().push(node);
                }
            }
        }
    }
    // Each rebuilt cluster searched again.
    let work: Vec<ClusterWork> = rebuilt
        .iter()
        .map(|index| {
            let mut own = portals.remove(index).unwrap_or_default();
            own.sort_unstable();
            own.dedup();
            let cells: Vec<Portal> = own.iter().map(|id| nodes.portals[*id as usize]).collect();
            let find_open = open_ground && !ridden.contains(index);
            (*index, index % side, own, cells, find_open)
        })
        .collect();
    let built = parallel_map(&work, threads, |(index, cx, own, cells, find_open)| {
        let grid = tiles.tile(tile_of(*index))?;
        cluster(grid, *cx, index / side, own, cells, rules, *find_open, None)
    });
    let mut anchors = Vec::new();
    let mut clusters = std::mem::take(&mut graph.clusters);
    for ((index, ..), built) in work.iter().zip(built) {
        if let Some(old) = clusters.remove(index) {
            anchors.extend(old.anchors.iter().map(|[x, y]| (*x, *y)));
        }
        if let Some((cluster, inner)) = built {
            edges.extend(inner);
            clusters.insert(*index, cluster);
        }
    }
    // The nodes kept and added, numbered again: the kept ones in their order, then the new.
    let total = nodes.nodes.len();
    let mut renumber = vec![u32::MAX; total];
    let mut kept = Vec::with_capacity(total);
    let mut cells = Vec::with_capacity(total);
    for node in 0..total {
        if node >= count || keep[node] {
            renumber[node] = kept.len() as u32;
            kept.push(nodes.nodes[node]);
            cells.push(nodes.portals[node]);
        }
    }
    let edges: Vec<Edge> = edges
        .into_iter()
        .filter(|(from, edge, _)| {
            renumber[*from as usize] != u32::MAX && renumber[edge.to as usize] != u32::MAX
        })
        .map(|(from, edge, shape)| {
            (
                renumber[from as usize],
                NavEdge {
                    to: renumber[edge.to as usize],
                    ..edge
                },
                shape,
            )
        })
        .collect();
    for cluster in clusters.values_mut() {
        for node in &mut cluster.portals {
            *node = renumber[*node as usize];
        }
    }
    for link in &mut links {
        link.from = renumber[link.from as usize];
        link.to = renumber[link.to as usize];
    }
    let nodes_after = kept
        .iter()
        .filter(|node| {
            cell_at(node.x, node.y).is_some_and(|(gx, gy)| rebuilt.contains(&cluster_of(gx, gy)))
        })
        .count();
    // The spawns with no way round stay as `terrain docks` found them.
    let blocking = std::mem::take(&mut graph.blocking);
    *graph = assemble(graph.map, kept, edges, clusters, links);
    graph.blocking = blocking;
    graph.fill_open();
    let moved = respot(grids, graph, &cells, rules, threads, Some(&rebuilt));
    tracing::info!("{moved} spots moved onto the walkable network");
    Ok(Rebuilt {
        area: inside.len(),
        ring: ring.len(),
        nodes_before,
        nodes_after,
        anchors,
        clusters: rebuilt,
    })
}

/// Moves sample spots onto the graph's walkable network (its largest part, reached and
/// leading back: [`NavGraph::largest_reach`]): each block's spot is chosen before the graph
/// is whole, as the lowest floor joined to its cluster's portals, and that can be a void a
/// building's floors cover (the terrain under Orgrimmar's streets, a part of its own) while
/// the streets over it are on the network. A cluster with a spot off the network is searched
/// again, with floors on the network first; returns how many spots moved. `only` limits it to
/// some clusters (those [`rebuild_area`] searched again).
fn respot<F: FnMut(TileId) -> Option<TileGrid>>(
    grids: &mut Grids<F>,
    graph: &mut NavGraph,
    cells: &[Portal],
    rules: &WalkRules,
    threads: usize,
    only: Option<&BTreeSet<u32>>,
) -> usize {
    let (reached, leads) = graph.largest_reach();
    let on_network = |node: u32| reached[node as usize] && leads[node as usize];
    let block = (graph.samples_per_side * graph.samples_per_side) as usize;
    let side = graph.clusters_per_side;
    let per_tile = CELLS_PER_TILE as u32 / CLUSTER_CELLS;
    let off: Vec<u32> = graph
        .clusters
        .iter()
        .filter(|(index, cluster)| {
            let on = |portal: usize| on_network(cluster.portals[portal]);
            if only.is_some_and(|only| !only.contains(index)) {
                return false;
            }
            let count = cluster.portals.len();
            cluster.open.is_none()
                && (0..count).any(on)
                && cluster.samples.iter().take(block).any(|spot| {
                    spot.has_ground()
                        && !((0..count).any(|p| spot.to_portal(p).is_some() && on(p))
                            && (0..count).any(|p| spot.from_portal(p).is_some() && on(p)))
                })
        })
        .map(|(index, _)| *index)
        .collect();
    let mut moved = 0;
    // A row of tiles at a time (the clusters come in order), its tiles loaded first.
    let mut rows: Vec<Vec<u32>> = Vec::new();
    for index in off {
        let tile_row = index / side / per_tile;
        match rows.last_mut() {
            Some(row) if row[0] / side / per_tile == tile_row => row.push(index),
            _ => rows.push(vec![index]),
        }
    }
    for row in rows {
        let tile_row = row[0] / side / per_tile;
        grids.unload(|id| u32::from(id.y) < tile_row);
        let tile_of = |index: u32| TileId {
            x: (index % side / per_tile) as u8,
            y: tile_row as u8,
        };
        for index in &row {
            grids.tile(tile_of(*index));
        }
        let tiles = grids.view();
        let work: Vec<(u32, Vec<u32>, Vec<Portal>)> = row
            .iter()
            .map(|index| {
                let portals = graph.clusters[index].portals.clone();
                let portal_cells = portals.iter().map(|node| cells[*node as usize]).collect();
                (*index, portals, portal_cells)
            })
            .collect();
        let found = parallel_map(&work, threads, |(index, portals, portal_cells)| {
            let grid = tiles.tile(tile_of(*index))?;
            let (cx, cy) = (index % side, index / side);
            cluster(
                grid,
                cx,
                cy,
                portals,
                portal_cells,
                rules,
                false,
                Some(&on_network),
            )
            .map(|(found, _)| found)
        });
        for ((index, ..), found) in work.iter().zip(found) {
            let (Some(found), Some(current)) = (found, graph.clusters.get_mut(index)) else {
                continue;
            };
            for (old, new) in current.samples.iter_mut().zip(found.samples) {
                if (old.x, old.y, old.component) != (new.x, new.y, new.component) {
                    moved += 1;
                }
                *old = new;
            }
        }
    }
    moved
}

/// `work` on each of `items`, by `threads` threads at once (each taking the next item left),
/// the results in the items' order.
fn parallel_map<T: Sync, R: Send>(
    items: &[T],
    threads: usize,
    work: impl Fn(&T) -> R + Sync,
) -> Vec<R> {
    if threads <= 1 || items.len() <= 1 {
        return items.iter().map(work).collect();
    }
    let next = AtomicUsize::new(0);
    let results: Vec<Mutex<Option<R>>> = items.iter().map(|_| Mutex::new(None)).collect();
    std::thread::scope(|scope| {
        for _ in 0..threads.min(items.len()) {
            scope.spawn(|| {
                loop {
                    let index = next.fetch_add(1, Ordering::Relaxed);
                    let Some(item) = items.get(index) else {
                        break;
                    };
                    let result = work(item);
                    if let Ok(mut slot) = results[index].lock() {
                        *slot = Some(result);
                    }
                }
            });
        }
    });
    results
        .into_iter()
        .filter_map(|slot| slot.into_inner().ok().flatten())
        .collect()
}

/// More of a cluster's cells than this blocking, and it isn't open ground (a dense wood, a hill
/// of rocks).
const OPEN_BLOCKED: f32 = 0.08;

/// A blocked patch fitting in a square this many cells wide (about yards) is a speck: a tree, a
/// rock, run round without noticing. A fence or a wall is long, so it isn't.
pub const SPECK_SIDE: usize = 32;

/// Whether a cluster is open ground ([`model::navigation::OpenGround`]): all land or all water
/// (the open sea, swum at its own speed), every cell
/// with one surface only, not steep, walked to and from its neighbours east and south (and so
/// all round), but for specks. Returns its factors and which cells block (for its spots to keep
/// off). Gives up as soon as more than [`OPEN_BLOCKED`] of the cells block: most clusters
/// aren't open, and the check should cost them little.
fn open_ground(area: &Area, rules: &WalkRules) -> Option<(OpenGround, Vec<bool>)> {
    open_or_why(area, rules).ok()
}

/// Why a cluster isn't open ground, with what blocks in it so far: cells with several
/// surfaces (a floor over another, a rock's top), steep ones, and moves refused between
/// neighbours.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct NotOpen {
    pub reason: NotOpenReason,
    pub layered: usize,
    pub steep: usize,
    pub refused: usize,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NotOpenReason {
    /// Some of it is swum, some walked.
    Water,
    /// More than [`OPEN_BLOCKED`] of it blocks.
    Crowded,
    /// A blocked patch wider than a speck ([`SPECK_SIDE`]).
    Long,
    /// Nothing to stand on.
    Empty,
}

/// [`open_ground`] for cluster `(cx, cy)` of its tile's grid, saying why not when it isn't
/// (for `wgm terrain survey`).
pub fn open_ground_of(
    grid: &TileGrid,
    cx: u32,
    cy: u32,
    rules: &WalkRules,
) -> Result<OpenGround, NotOpen> {
    let per_tile = CELLS_PER_TILE as u32 / CLUSTER_CELLS;
    let area = Area {
        grid,
        row0: ((cy % per_tile) * CLUSTER_CELLS) as usize,
        column0: ((cx % per_tile) * CLUSTER_CELLS) as usize,
        rules: *rules,
    };
    open_or_why(&area, rules).map(|(ground, _)| ground)
}

fn open_or_why(area: &Area, rules: &WalkRules) -> Result<(OpenGround, Vec<bool>), NotOpen> {
    let side = CLUSTER_CELLS as usize;
    let plain = rules.plain();
    let limit = (side * side) as f32 * OPEN_BLOCKED;
    let mut blocked = vec![false; side * side];
    let mut count = 0usize;
    let (mut layered, mut steep, mut refused) = (0usize, 0usize, 0usize);
    let (mut swum, mut dry) = (false, false);
    let why = |reason, layered, steep, refused| NotOpen {
        reason,
        layered,
        steep,
        refused,
    };
    let (mut flat, mut walked, mut cost) = (0.0f64, 0.0f64, 0.0f64);
    let only = |r: usize, c: usize| {
        if area.layers(r, c) == 1 {
            // Steep under water doesn't matter: it's swum over.
            area.cell(r, c, 0)
                .filter(|cell| !cell.steep || cell.swims(rules))
        } else {
            None
        }
    };
    for row in 0..side {
        for column in 0..side {
            let Some(here) = only(row, column) else {
                if area.layers(row, column) == 1 {
                    steep += 1;
                } else {
                    layered += 1;
                }
                if !blocked[row * side + column] {
                    blocked[row * side + column] = true;
                    count += 1;
                }
                continue;
            };
            // All swum (open water) or none (open land): a single factor each way.
            if here.swims(rules) {
                swum = true;
            } else {
                dry = true;
            }
            if swum && dry {
                return Err(why(NotOpenReason::Water, layered, steep, refused));
            }
            for (r, c) in [(row, column + 1), (row + 1, column)] {
                if r >= side || c >= side || only(r, c).is_none() {
                    continue;
                }
                let (a, b) = ((row, column, 0), (r, c, 0));
                let there = (area.step(a, b, rules), area.step(a, b, &plain));
                let back = (area.step(b, a, rules), area.step(b, a, &plain));
                match (there, back) {
                    ((Some(t), Some(tp)), (Some(b), Some(bp))) => {
                        cost += f64::from((t + b) * rules.run_speed);
                        walked += f64::from((tp + bp) * rules.run_speed);
                        flat += f64::from(2.0 * CELL_SIZE);
                    }
                    _ => {
                        refused += 1;
                        for at in [row * side + column, r * side + c] {
                            if !blocked[at] {
                                blocked[at] = true;
                                count += 1;
                            }
                        }
                    }
                }
            }
            if count as f32 > limit {
                return Err(why(NotOpenReason::Crowded, layered, steep, refused));
            }
        }
    }
    // Every blocked patch must be a speck.
    let mut seen = vec![false; side * side];
    for first in 0..side * side {
        if !blocked[first] || seen[first] {
            continue;
        }
        seen[first] = true;
        let mut stack = vec![first];
        let (mut top, mut bottom, mut left, mut right) = (side, 0, side, 0);
        while let Some(at) = stack.pop() {
            let (row, column) = (at / side, at % side);
            (top, bottom) = (top.min(row), bottom.max(row));
            (left, right) = (left.min(column), right.max(column));
            if bottom - top >= SPECK_SIDE || right - left >= SPECK_SIDE {
                return Err(why(NotOpenReason::Long, layered, steep, refused));
            }
            for (r, c) in [
                (row.wrapping_sub(1), column),
                (row + 1, column),
                (row, column.wrapping_sub(1)),
                (row, column + 1),
            ] {
                if r < side && c < side && blocked[r * side + c] && !seen[r * side + c] {
                    seen[r * side + c] = true;
                    stack.push(r * side + c);
                }
            }
        }
    }
    if flat == 0.0 {
        return Err(why(NotOpenReason::Empty, layered, steep, refused));
    }
    let ground = OpenGround::new((walked / flat) as f32, (cost / flat) as f32);
    Ok((ground, blocked))
}

/// The graph's nodes, each a portal; looked up both ways.
#[derive(Default)]
struct Nodes {
    nodes: Vec<NavNode>,
    portals: Vec<Portal>,
    ids: BTreeMap<Portal, u32>,
}

impl Nodes {
    fn get(&mut self, portal: Portal, tiles: &Loaded<'_>) -> u32 {
        if let Some(id) = self.ids.get(&portal) {
            return *id;
        }
        let (x, y) = cell_centre(portal.gx, portal.gy);
        let z = tiles
            .cell(portal.gx, portal.gy, portal.layer)
            .map_or(0.0, |cell| cell.ground);
        let id = self.nodes.len() as u32;
        self.nodes.push(NavNode { x, y, z });
        self.portals.push(portal);
        self.ids.insert(portal, id);
        id
    }
}

type Step = Option<(f32, f32)>;

/// A crossing of a cluster border at one cell: the surfaces on this side and across, and the
/// step each way.
type Crossing = (usize, usize, Step, Step);

/// Crossings of a border in one pair of parts this far apart in height, or farther, are on
/// different floors (a street and the void under it), followed apart along the border; from
/// one cell to the next a floor rises or falls less (a slope, a cave's floor).
const FLOOR_APART: f32 = 4.0;

/// One floor's crossings along a border, in one pair of parts: per cell, the crossing and
/// its height on this side.
struct Track {
    open: Vec<Option<Crossing>>,
    height: Vec<f32>,
}

impl Track {
    fn new() -> Self {
        Self {
            open: vec![None; CLUSTER_CELLS as usize],
            height: vec![0.0; CLUSTER_CELLS as usize],
        }
    }
}

/// The connected part (`Moves::components`) of each surface along a cluster's four borders:
/// per cell along the side (west to east, or north to south), per layer; and which parts are
/// small, with fewer than `min_part` surfaces.
#[derive(Default)]
struct BorderParts {
    north: Vec<Vec<u16>>,
    south: Vec<Vec<u16>>,
    west: Vec<Vec<u16>>,
    east: Vec<Vec<u16>>,
    small: BTreeSet<u16>,
}

fn border_parts(
    grid: &TileGrid,
    cx: u32,
    cy: u32,
    rules: &WalkRules,
    min_part: u32,
) -> BorderParts {
    let per_tile = CELLS_PER_TILE as u32 / CLUSTER_CELLS;
    let area = Area {
        grid,
        row0: ((cy % per_tile) * CLUSTER_CELLS) as usize,
        column0: ((cx % per_tile) * CLUSTER_CELLS) as usize,
        rules: *rules,
    };
    let moves = Moves::new(&area);
    let components = moves.components();
    let mut sizes = vec![0u32; usize::from(components.iter().copied().max().unwrap_or(0)) + 1];
    for part in &components {
        sizes[usize::from(*part)] += 1;
    }
    let small = (0..sizes.len())
        .filter(|part| sizes[*part] < min_part)
        .map(|part| part as u16)
        .collect();
    let last = CLUSTER_CELLS as usize - 1;
    let side = |cell: &dyn Fn(usize) -> (usize, usize)| -> Vec<Vec<u16>> {
        (0..CLUSTER_CELLS as usize)
            .map(|k| {
                let (row, column) = cell(k);
                (0..area.layers(row, column))
                    .map(|layer| components[moves.of(&area, (row, column, layer))])
                    .collect()
            })
            .collect()
    };
    BorderParts {
        north: side(&|k| (0, k)),
        south: side(&|k| (last, k)),
        west: side(&|k| (k, 0)),
        east: side(&|k| (k, last)),
        small,
    }
}

/// The openings on cluster `(cx, cy)`'s east (or south) border: per opening, the portal on
/// this side, the one across, and the step each way (cost and length, in yards). `a_parts`
/// and `b_parts` are the connected parts along the border on this side and across, and
/// `a_small` and `b_small` the small ones ([`MIN_PART`]).
#[allow(clippy::too_many_arguments)]
fn openings(
    tiles: &Loaded<'_>,
    cx: u32,
    cy: u32,
    east: bool,
    (a_parts, b_parts): (&[Vec<u16>], &[Vec<u16>]),
    (a_small, b_small): (&BTreeSet<u16>, &BTreeSet<u16>),
    rules: &WalkRules,
    max_opening: u32,
) -> Vec<(Portal, Portal, Step, Step)> {
    let plain = rules.plain();
    let yards = rules.run_speed;
    let across = |k: u32| {
        if east {
            let gx = cx * CLUSTER_CELLS + CLUSTER_CELLS - 1;
            (
                (gx, cy * CLUSTER_CELLS + k),
                (gx + 1, cy * CLUSTER_CELLS + k),
            )
        } else {
            let gy = cy * CLUSTER_CELLS + CLUSTER_CELLS - 1;
            (
                (cx * CLUSTER_CELLS + k, gy),
                (cx * CLUSTER_CELLS + k, gy + 1),
            )
        }
    };
    let part = |parts: &[Vec<u16>], k: u32, layer: usize| {
        parts
            .get(k as usize)
            .and_then(|layers| layers.get(layer))
            .copied()
            .unwrap_or(u16::MAX)
    };
    // Per pair of parts the border joins (this side's, across), its floors (tracks), each
    // with per cell along the border the best pair of surfaces and the step each way. Where
    // floors lie over each other (a city's levels, a bridge over a road) the border is crossed
    // on each, not only on one of them: even in one pair of parts, as a street and the void
    // under it are when the street can be dropped from into the void.
    let mut lanes: BTreeMap<(u16, u16), Vec<Track>> = BTreeMap::new();
    for k in 0..CLUSTER_CELLS {
        let ((ax, ay), (bx, by)) = across(k);
        // This cell's crossings, by pair of parts, with the height on this side.
        let mut here: BTreeMap<(u16, u16), Vec<(Crossing, f32)>> = BTreeMap::new();
        for la in 0..tiles.layers(ax, ay) {
            for lb in 0..tiles.layers(bx, by) {
                let (Some(a), Some(b)) = (tiles.cell(ax, ay, la), tiles.cell(bx, by, lb)) else {
                    continue;
                };
                let step = |from: &Cell, to: &Cell| {
                    let cost = step_cost(from, to, CELL_SIZE, rules)?;
                    let length = step_cost(from, to, CELL_SIZE, &plain)?;
                    Some((cost * yards, length * yards))
                };
                let (forward, backward) = (step(&a, &b), step(&b, &a));
                if forward.is_none() && backward.is_none() {
                    continue;
                }
                here.entry((part(a_parts, k, la), part(b_parts, k, lb)))
                    .or_default()
                    .push(((la, lb, forward, backward), a.ground));
            }
        }
        for (key, crossings) in here {
            let tracks = lanes.entry(key).or_default();
            // Each crossing goes on the floor it continues (the track crossed at the cell
            // before, nearest in height and within FLOOR_APART), else starts one.
            let mut started: Vec<usize> = Vec::new();
            for (crossing, z) in crossings {
                let continues = tracks
                    .iter()
                    .enumerate()
                    .filter(|(index, track)| {
                        started.contains(index) || (k > 0 && track.open[k as usize - 1].is_some())
                    })
                    .map(|(index, track)| {
                        let last = if started.contains(&index) {
                            track.height[k as usize]
                        } else {
                            track.height[k as usize - 1]
                        };
                        (index, (last - z).abs())
                    })
                    .filter(|(_, apart)| *apart <= FLOOR_APART)
                    .min_by(|a, b| a.1.total_cmp(&b.1).then(a.0.cmp(&b.0)))
                    .map(|(index, _)| index);
                let index = continues.unwrap_or_else(|| {
                    tracks.push(Track::new());
                    started.push(tracks.len() - 1);
                    tracks.len() - 1
                });
                let track = &mut tracks[index];
                let both = crossing.2.is_some() && crossing.3.is_some();
                let better = match &track.open[k as usize] {
                    None => true,
                    Some((_, _, f, b)) => both && (f.is_none() || b.is_none()),
                };
                if better {
                    track.open[k as usize] = Some(crossing);
                    track.height[k as usize] = z;
                }
            }
        }
    }
    // Not into a small part on either side, whose portal would lead nowhere; unless the part
    // crosses into two parts or more across the border, which it joins.
    let mut reaches: BTreeMap<(bool, u16), BTreeSet<u16>> = BTreeMap::new();
    for (pa, pb) in lanes.keys() {
        if a_small.contains(pa) {
            reaches.entry((true, *pa)).or_default().insert(*pb);
        }
        if b_small.contains(pb) {
            reaches.entry((false, *pb)).or_default().insert(*pa);
        }
    }
    let dead_end = |this_side: bool, small: &BTreeSet<u16>, own: u16| {
        small.contains(&own)
            && reaches
                .get(&(this_side, own))
                .is_none_or(|others| others.len() < 2)
    };
    lanes.retain(|(pa, pb), _| !dead_end(true, a_small, *pa) && !dead_end(false, b_small, *pb));
    // Runs of crossings next to each other in a lane: all in the same parts of both clusters,
    // so any crossing in a run reaches its portal within each. Not broken where the layer
    // numbers change: in a cave they change from cell to cell (a pocket appears under the
    // floor), and a portal for each short run made Timbermaw Hold's clusters 2,418 portals.
    let mut out = Vec::new();
    for track in lanes.values().flatten() {
        let open = &track.open;
        let mut k = 0;
        while k < CLUSTER_CELLS {
            if open[k as usize].is_none() {
                k += 1;
                continue;
            }
            let mut end = k + 1;
            while end < CLUSTER_CELLS && open[end as usize].is_some() {
                end += 1;
            }
            for (first, last) in stretches(open, k, end, max_opening) {
                // The portal: the crossing nearest the middle that goes the stretch's ways.
                let centre = (first + last - 1) / 2;
                let kind = (first..last).map(|at| ways(open, at)).max().unwrap_or(0);
                let middle = (first..last)
                    .filter(|at| ways(open, *at) == kind)
                    .min_by_key(|at| at.abs_diff(centre))
                    .unwrap_or(centre);
                if let Some((la, lb, forward, backward)) = open[middle as usize] {
                    let ((ax, ay), (bx, by)) = across(middle);
                    out.push((
                        Portal {
                            gx: ax,
                            gy: ay,
                            layer: la,
                        },
                        Portal {
                            gx: bx,
                            gy: by,
                            layer: lb,
                        },
                        forward,
                        backward,
                    ));
                }
            }
            k = end;
        }
    }
    out
}

/// One-way stretches up to this many cells long join a two-way stretch next to them: on a
/// slope the crossings flip between both ways and one way from cell to cell, and a portal
/// for each flip made the graph three times as big.
const SHORT_ONE_WAY: u32 = 8;

/// Which ways a crossing goes: 3 both, 2 only back, 1 only forward, 0 none.
fn ways(open: &[Option<Crossing>], at: u32) -> u8 {
    open[at as usize].map_or(0, |(_, _, forward, backward)| {
        match (forward.is_some(), backward.is_some()) {
            (true, true) => 3,
            (false, true) => 2,
            (true, false) => 1,
            (false, false) => 0,
        }
    })
}

/// The stretches of a run `first..end` that each get a portal: runs of crossings going the
/// same ways, with short one-way ones taken into a two-way stretch beside them, cut into
/// pieces of at most `max_opening`. A drop and a climb never share a portal.
fn stretches(open: &[Option<Crossing>], first: u32, end: u32, max_opening: u32) -> Vec<(u32, u32)> {
    // Same ways, as (start, end, ways).
    let mut runs: Vec<(u32, u32, u8)> = Vec::new();
    for at in first..end {
        let kind = ways(open, at);
        match runs.last_mut() {
            Some((_, last, known)) if *known == kind => *last = at + 1,
            _ => runs.push((at, at + 1, kind)),
        }
    }
    // Short one-way runs next to a two-way one count as two-way.
    let two_way = |index: Option<&(u32, u32, u8)>| index.is_some_and(|run| run.2 == 3);
    let kinds: Vec<u8> = (0..runs.len())
        .map(|index| {
            let (start, last, kind) = runs[index];
            let beside = two_way(index.checked_sub(1).and_then(|before| runs.get(before)))
                || two_way(runs.get(index + 1));
            if kind != 3 && last - start <= SHORT_ONE_WAY && beside {
                3
            } else {
                kind
            }
        })
        .collect();
    let mut merged: Vec<(u32, u32, u8)> = Vec::new();
    for ((start, last, _), kind) in runs.into_iter().zip(kinds) {
        match merged.last_mut() {
            Some((_, end, known)) if *known == kind => *end = last,
            _ => merged.push((start, last, kind)),
        }
    }
    merged
        .into_iter()
        .flat_map(|(start, last, _)| {
            (start..last)
                .step_by(max_opening.max(1) as usize)
                .map(move |piece| (piece, (piece + max_opening).min(last)))
        })
        .collect()
}

/// The cells of one cluster, read from its tile: surfaces by slot, and moves between them.
struct Area<'a> {
    grid: &'a TileGrid,
    /// The cluster's first cell, in tile cells.
    row0: usize,
    column0: usize,
    rules: WalkRules,
}

impl Area<'_> {
    fn index(&self, row: usize, column: usize) -> usize {
        (self.row0 + row) * CELLS_PER_TILE + self.column0 + column
    }

    fn layers(&self, row: usize, column: usize) -> usize {
        self.grid.cell_surfaces(self.index(row, column)).len()
    }

    fn slot(&self, row: usize, column: usize, layer: usize) -> usize {
        self.grid.first_surface(self.index(row, column)) + layer
    }

    fn cell(&self, row: usize, column: usize, layer: usize) -> Option<Cell> {
        self.grid.cell(self.index(row, column), layer)
    }

    /// The cost (seconds) to move between two neighbouring cells' surfaces, with the search's
    /// rule against squeezing diagonally past a corner something solid comes near
    /// ([`Grids::diagonal_open`]).
    fn step(
        &self,
        from: (usize, usize, usize),
        to: (usize, usize, usize),
        rules: &WalkRules,
    ) -> Option<f32> {
        let here = self.cell(from.0, from.1, from.2)?;
        let there = self.cell(to.0, to.1, to.2)?;
        let diagonal = from.0 != to.0 && from.1 != to.1;
        if diagonal {
            let (low, high) = corner_band(&here, rules);
            // In the cluster's cells: columns east, rows south.
            let start = (from.1 as u32, from.0 as u32);
            let step = (
                i32::from(to.1 > from.1) - i32::from(to.1 < from.1),
                i32::from(to.0 > from.0) - i32::from(to.0 < from.0),
            );
            for (row, column) in [(from.0, to.1), (to.0, from.1)] {
                let open = (0..self.layers(row, column)).any(|layer| {
                    self.cell(row, column, layer)
                        .is_some_and(|side| step_cost(&here, &side, CELL_SIZE, rules).is_some())
                });
                let corner = corner_of((column as u32, row as u32), start, step);
                let clear = self
                    .grid
                    .corner_clear(self.index(row, column), corner, low, high);
                if !open && !clear {
                    return None;
                }
            }
        }
        let distance = if diagonal {
            CELL_SIZE * std::f32::consts::SQRT_2
        } else {
            CELL_SIZE
        };
        step_cost(&here, &there, distance, rules)
    }

    fn neighbours(&self, row: usize, column: usize) -> impl Iterator<Item = (usize, usize)> + '_ {
        let side = CLUSTER_CELLS as usize;
        [
            (-1i32, -1i32),
            (-1, 0),
            (-1, 1),
            (0, -1),
            (0, 1),
            (1, -1),
            (1, 0),
            (1, 1),
        ]
        .into_iter()
        .filter_map(move |(dr, dc)| {
            let r = row.checked_add_signed(dr as isize)?;
            let c = column.checked_add_signed(dc as isize)?;
            (r < side && c < side).then_some((r, c))
        })
    }

    /// The spot standing for each sample block: the surface nearest the block's centre that
    /// can be stood on (else any that isn't under deep water, else any), on the best ground
    /// the block has as `standing` ranks it (0 best): joined to the cluster's portals (not a
    /// roof or a rock top on its own), and once the graph is built, to its walkable network.
    fn sample_spot(
        &self,
        block_row: usize,
        block_column: usize,
        standing: &dyn Fn((usize, usize, usize)) -> u8,
    ) -> Option<(usize, usize, usize)> {
        let block = (CLUSTER_CELLS / SAMPLES) as usize;
        let (top, left) = (block_row * block, block_column * block);
        let centre = block as f32 / 2.0 - 0.5;
        let mut best: Option<(u8, u8, f32, Spot)> = None;
        for row in 0..block {
            for column in 0..block {
                for layer in 0..self.layers(top + row, left + column) {
                    let Some(cell) = self.cell(top + row, left + column, layer) else {
                        continue;
                    };
                    let rank = if cell.swims(&self.rules) {
                        2
                    } else if cell.steep {
                        1
                    } else {
                        0
                    };
                    let distance = (row as f32 - centre).hypot(column as f32 - centre);
                    let spot = (top + row, left + column, layer);
                    let stands = standing(spot);
                    let better = best.is_none_or(|(known, known_rank, known_distance, _)| {
                        (stands, rank, distance) < (known, known_rank, known_distance)
                    });
                    if better {
                        best = Some((stands, rank, distance, spot));
                    }
                }
            }
        }
        best.map(|(.., spot)| spot)
    }
}

/// Zeppelins and airships are boarded from a floor raised over the ground within this many
/// yards of where they stop (a tower's top, a platform off a cliff). Durotar's tower top is 20
/// yards from where one of its zeppelins stops, Mulgore's airship platform 11 to 16.
pub const BOARDING_YARDS: f32 = 20.0;

/// Where a zeppelin or airship that stops at `place` is boarded: the highest floor raised over
/// other ground (a surface with another below it in its cell) within `radius` yards that can be
/// stood on and is joined both ways, through its cluster's portals, to a main part of the graph
/// (not a roof on its own, nor a piece of a tower cut off from the rest). Its spot becomes
/// the graph's anchor for `place`, kept in the cluster the floor is in (a stop near a cluster's
/// edge can be boarded from the next one), with its costs to and from that cluster's portals
/// worked out over its cells as a sample spot's are: routes there go up the tower or round to
/// the platform rather than to the ground below.
///
/// Returns the floor (x, y, height), or `None` when there's none to stand on (the place keeps
/// its block's spot, and any anchor it had goes).
pub fn anchor_boarding<F: FnMut(TileId) -> Option<TileGrid>>(
    grids: &mut Grids<F>,
    graph: &mut NavGraph,
    rules: &WalkRules,
    place: (f32, f32),
    radius: f32,
) -> Option<(f32, f32, f32)> {
    anchor(grids, graph, rules, place, Floor::Boarding { radius })
}

/// Where an NPC who teleports whoever asks stands, or where their teleport puts you: the one
/// floor of `place`'s own cell, whether or not the rest of the graph walks there. Sanath
/// Lim-yo's teleport in Azshara puts you on a ledge up Archmage Xylem's tower that no walk
/// reaches, left by Nyrill's teleport or a jump; without its anchor a spot only dropped from
/// stands in for the nearest one the rest of the graph reaches, at the foot of the cliff, and
/// routes walked up from there. Its spot becomes the graph's anchor for `place`, with its costs
/// to and from its cluster's portals, as [`anchor_boarding`]'s.
///
/// Returns the floor (x, y, height), or `None` where the cell has no floor to stand on, or
/// more than one (the place keeps its block's spot, and any anchor it had goes).
pub fn anchor_standing<F: FnMut(TileId) -> Option<TileGrid>>(
    grids: &mut Grids<F>,
    graph: &mut NavGraph,
    rules: &WalkRules,
    place: (f32, f32),
) -> Option<(f32, f32, f32)> {
    anchor(grids, graph, rules, place, Floor::Standing)
}

/// Where a place stands over several floors (caves stacked, a building's storeys) and which
/// one is meant is known, seen in game (`data/forever/floors.ron`): the floor of the place's
/// own cell nearest `height` (the lower of two as near) that can be stood on and is joined both
/// ways, through its cluster's portals, to a main part of the graph. QuestieDB's spawns have no
/// height, and a place takes its block's spot, which stands on one floor only: the lowest of
/// a cell's when they tie, so Broodmother Valraxx was looked for in a cave 100 yards under
/// hers, which is level with her brood (the player: "Level with the spiders"). Its spot becomes
/// the graph's anchor for `place`, with its costs to and from its cluster's portals, as
/// [`anchor_boarding`]'s.
///
/// Returns the floor (x, y, height), or `None` where none fits (the place keeps its block's
/// spot, and any anchor it had goes).
pub fn anchor_floor<F: FnMut(TileId) -> Option<TileGrid>>(
    grids: &mut Grids<F>,
    graph: &mut NavGraph,
    rules: &WalkRules,
    place: (f32, f32),
    height: f32,
) -> Option<(f32, f32, f32)> {
    anchor(grids, graph, rules, place, Floor::Near { height })
}

/// How many yards a place's own floor may be from its block's spot, walked either way within
/// the cluster, past half again the straight way between them, before the place gets an anchor
/// of its own ([`anchor_places`]): a spot stands for its block's points as the crow flies.
pub const SPOT_SLACK: f32 = 15.0;

/// What [`anchor_places`] did.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct PlacesAnchored {
    /// Places in clusters with more than open ground, each once.
    pub checked: usize,
    /// Given an anchor on their own floor.
    pub anchored: usize,
    /// With no floor near that can be stood on and is joined to the graph: they keep their
    /// block's spot.
    pub no_floor: usize,
}

/// Every place with no height (NPCs' and objects' spawns: QuestieDB's have none) on its own
/// floor: the lowest of its cell's that can be stood on and is joined both ways, through its
/// cluster's portals, to the continent's network ([`NavGraph::largest_reach`]), else the
/// lowest of the nearest cell within two that has one (Thazz'ril's Pick lies against the
/// Burning Blade Coven's wall, and its cell is the rock); where none is, the same joined to an
/// island's own network ([`NavGraph::network_reach`]: Teldrassil). Never a space only dropped
/// into, however big: under Stormwind's streets lies one, and the city's people put there were
/// reached with no way back. A place takes its block's spot, the floor nearest the block's centre, which
/// stands for the whole block, 33 yards a side: over a cave that can be the hill. Yarrog
/// Baneshadow stands in the coven and his block's spot was on the hill 60 yards over him, so ways
/// to him went round the hill and over the top: 1,706 yards from the pick, 62 away in the same
/// cave. Where the spot is on other ground than the place's floor, or more than [`SPOT_SLACK`]
/// yards' walk past half again the straight way from it, either way, the place gets an anchor on
/// its floor, with its costs to and from its cluster's portals as [`anchor_floor`]'s; else any
/// anchor it had goes. `only`: the clusters to look in (all without).
pub fn anchor_places<F: FnMut(TileId) -> Option<TileGrid>>(
    grids: &mut Grids<F>,
    graph: &mut NavGraph,
    rules: &WalkRules,
    places: &[(f32, f32)],
    only: Option<&BTreeSet<u32>>,
) -> PlacesAnchored {
    // The continent's network first, else an island's own (Teldrassil): never a space that is
    // only dropped into, however big (under Stormwind's streets).
    let networks = [graph.largest_reach(), graph.network_reach()];
    let block = (graph.samples_per_side * graph.samples_per_side) as usize;
    let side = graph.clusters_per_side;
    let per_tile = CELLS_PER_TILE as u32 / CLUSTER_CELLS;
    let mut by_cluster: BTreeMap<u32, Vec<(f32, f32)>> = BTreeMap::new();
    for place in places {
        let Some((index, _)) = graph.locate(place.0, place.1) else {
            continue;
        };
        if only.is_none_or(|only| only.contains(&index)) {
            by_cluster.entry(index).or_default().push(*place);
        }
    }
    let mut done = PlacesAnchored::default();
    for (index, mut list) in by_cluster {
        list.sort_by(|a, b| a.0.total_cmp(&b.0).then(a.1.total_cmp(&b.1)));
        list.dedup();
        let Some(cluster) = graph.clusters.get(&index) else {
            continue;
        };
        // Open ground has one floor.
        if cluster.open.is_some() {
            continue;
        }
        let (cx, cy) = (index % side, index / side);
        let id = TileId {
            x: (cx / per_tile) as u8,
            y: (cy / per_tile) as u8,
        };
        // The clusters come a row at a time: the rows of tiles above are done with.
        grids.unload(|tile| tile.y < id.y);
        let Some(grid) = grids.tile(id) else {
            continue;
        };
        let area = Area {
            grid,
            row0: ((cy % per_tile) * CLUSTER_CELLS) as usize,
            column0: ((cx % per_tile) * CLUSTER_CELLS) as usize,
            rules: *rules,
        };
        let first = (cx * CLUSTER_CELLS, cy * CLUSTER_CELLS);
        let moves = Moves::new(&area);
        let components = moves.components();
        let portal_slots: Vec<Option<usize>> = cluster
            .portals
            .iter()
            .map(|node| portal_slot(&area, &moves, first, graph.nodes[*node as usize]))
            .collect();
        // Joined to a network: reached from a portal it reaches, and reaching one that leads
        // into it.
        let starts = |main: &[bool]| -> Vec<usize> {
            cluster
                .portals
                .iter()
                .zip(&portal_slots)
                .filter(|(node, _)| main[**node as usize])
                .filter_map(|(_, slot)| *slot)
                .collect()
        };
        let joins: Vec<(Vec<bool>, Vec<bool>)> = networks
            .iter()
            .map(|(reached, leaves)| {
                (
                    moves.reach(&starts(reached), false),
                    moves.reach(&starts(leaves), true),
                )
            })
            .collect();
        let joined_to =
            |network: usize, slot: usize| joins[network].0[slot] && joins[network].1[slot];
        let joined = |slot: usize| (0..joins.len()).any(|network| joined_to(network, slot));
        let rank = |cell: &Cell| {
            if cell.swims(rules) {
                2
            } else if cell.steep {
                1
            } else {
                0
            }
        };
        // The place's floor: its own cell's lowest that can be stood on and is joined, else
        // the nearest cell's within two; joined to the continent's network where one is.
        let floor_in_reach = |place: (f32, f32), network: usize| -> Option<Spot> {
            let (gx, gy) = cell_at(place.0, place.1)?;
            let mut best: Option<(f32, Spot)> = None;
            for dy in -2i64..=2 {
                for dx in -2i64..=2 {
                    let (Ok(nx), Ok(ny)) = (
                        u32::try_from(i64::from(gx) + dx),
                        u32::try_from(i64::from(gy) + dy),
                    ) else {
                        continue;
                    };
                    let Some((row, column)) = cluster_cell(first, nx, ny) else {
                        continue;
                    };
                    let (x, y) = cell_centre(nx, ny);
                    let distance = if (dx, dy) == (0, 0) {
                        0.0
                    } else {
                        (x - place.0).hypot(y - place.1)
                    };
                    if best.is_some_and(|(known, _)| known <= distance) {
                        continue;
                    }
                    let lowest = (0..area.layers(row, column)).find(|layer| {
                        area.cell(row, column, *layer)
                            .is_some_and(|cell| rank(&cell) == 0)
                            && joined_to(network, moves.of(&area, (row, column, *layer)))
                    });
                    if let Some(layer) = lowest {
                        best = Some((distance, (row, column, layer)));
                    }
                }
            }
            best.map(|(_, spot)| spot)
        };
        let floor_of = |place: (f32, f32)| -> Option<Spot> {
            (0..joins.len()).find_map(|network| floor_in_reach(place, network))
        };
        // The block's spot's surface: on its cell, in its part of the cluster, the lowest of the
        // best ground there, as the spot was chosen ([`Area::sample_spot`]).
        let spot_slot = |spot: &NavSample| -> Option<usize> {
            if !spot.has_ground() || spot.cut_off() {
                return None;
            }
            let (gx, gy) = cell_at(spot.x, spot.y)?;
            let (row, column) = cluster_cell(first, gx, gy)?;
            (0..area.layers(row, column))
                .map(|layer| (layer, moves.of(&area, (row, column, layer))))
                .filter(|(_, slot)| components[*slot] == spot.component)
                .min_by_key(|(layer, slot)| {
                    let ground = area.cell(row, column, *layer).map_or(2, |cell| rank(&cell));
                    (!joined(*slot), ground, *layer)
                })
                .map(|(_, slot)| slot)
        };
        let mut found: Vec<((f32, f32), Option<NavSample>)> = Vec::new();
        for place in &list {
            done.checked += 1;
            let Some(floor) = floor_of(*place) else {
                done.no_floor += 1;
                found.push((*place, None));
                continue;
            };
            let slot = moves.of(&area, floor);
            let Some((_, sample)) = graph.locate(place.0, place.1) else {
                continue;
            };
            let Some(spot) = cluster.samples.get(sample) else {
                continue;
            };
            let limit = (spot.x - place.0).hypot(spot.y - place.1) * 1.5 + SPOT_SLACK;
            let stands_in = spot_slot(spot).is_some_and(|at| {
                components[at] == components[slot]
                    && moves.within(slot, at, false, limit)
                    && moves.within(slot, at, true, limit)
            });
            if stands_in {
                found.push((*place, None));
                continue;
            }
            let (forward, ..) = moves.search(slot, false);
            let (backward, ..) = moves.search(slot, true);
            let costs = |costs: &[f32]| -> Vec<Option<f32>> {
                portal_slots
                    .iter()
                    .map(|portal| portal.map(|at| costs[at]).filter(|cost| cost.is_finite()))
                    .collect()
            };
            let (x, y) = cell_centre(first.0 + floor.1 as u32, first.1 + floor.0 as u32);
            let anchor =
                NavSample::new(x, y, components[slot], &costs(&forward), &costs(&backward));
            found.push((*place, Some(anchor)));
        }
        let Some(cluster) = graph.clusters.get_mut(&index) else {
            continue;
        };
        for (place, anchor) in found {
            match anchor {
                Some(spot) => {
                    done.anchored += 1;
                    cluster.set_anchor(place.0, place.1, spot, block);
                }
                None => cluster.remove_anchor(place.0, place.1, block),
            }
        }
    }
    done
}

/// The cell `(gx, gy)` as a row and column of the cluster whose first cell is `first`, when
/// it's in that cluster.
fn cluster_cell(first: (u32, u32), gx: u32, gy: u32) -> Option<(usize, usize)> {
    let (row, column) = (
        gy.checked_sub(first.1)? as usize,
        gx.checked_sub(first.0)? as usize,
    );
    (row < CLUSTER_CELLS as usize && column < CLUSTER_CELLS as usize).then_some((row, column))
}

/// The surface a portal stands on in its cluster (whose first cell is `first`): its cell, on
/// the layer at its height.
fn portal_slot(area: &Area, moves: &Moves, first: (u32, u32), at: NavNode) -> Option<usize> {
    let (gx, gy) = cell_at(at.x, at.y)?;
    let (row, column) = cluster_cell(first, gx, gy)?;
    let layer = (0..area.layers(row, column)).min_by(|a, b| {
        let height = |layer: usize| {
            area.cell(row, column, layer)
                .map_or(f32::INFINITY, |cell| (cell.ground - at.z).abs())
        };
        height(*a).total_cmp(&height(*b))
    })?;
    Some(moves.of(area, (row, column, layer)))
}

/// Which floor at or near a place gets its anchor.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Floor {
    /// The highest raised floor within `radius` yards, joined both ways to a main part of the
    /// graph ([`anchor_boarding`]).
    Boarding { radius: f32 },
    /// The one floor of the place's own cell ([`anchor_standing`]).
    Standing,
    /// The floor of the place's own cell nearest `height`, joined both ways to a main part of
    /// the graph ([`anchor_floor`]).
    Near { height: f32 },
}

impl Floor {
    /// How far from the place to look, in yards.
    fn radius(self) -> f32 {
        match self {
            Self::Boarding { radius } => radius,
            Self::Standing | Self::Near { .. } => 0.0,
        }
    }
}

/// [`anchor_boarding`], [`anchor_standing`] and [`anchor_floor`]: the `floor` for `place`,
/// made its anchor.
fn anchor<F: FnMut(TileId) -> Option<TileGrid>>(
    grids: &mut Grids<F>,
    graph: &mut NavGraph,
    rules: &WalkRules,
    place: (f32, f32),
    floor: Floor,
) -> Option<(f32, f32, f32)> {
    let radius = floor.radius();
    // The clusters the circle touches.
    let mut indices = Vec::new();
    for (dx, dy) in [
        (-radius, -radius),
        (-radius, radius),
        (radius, -radius),
        (radius, radius),
    ] {
        if let Some((index, _)) = graph.locate(place.0 + dx, place.1 + dy)
            && !indices.contains(&index)
        {
            indices.push(index);
        }
    }
    indices.sort_unstable();
    let main = graph.main_reach();
    let mut best: Option<(f32, f32, u32, NavSample)> = None;
    for index in indices {
        let Some((height, distance, sample)) =
            floor_in(grids, graph, &main, rules, index, place, floor)
        else {
            continue;
        };
        let better = best
            .as_ref()
            .is_none_or(|(known, far, ..)| (height, -distance) > (*known, -*far));
        if better {
            best = Some((height, distance, index, sample));
        }
    }
    let block = (graph.samples_per_side * graph.samples_per_side) as usize;
    for cluster in graph.clusters.values_mut() {
        cluster.remove_anchor(place.0, place.1, block);
    }
    let (height, _, index, sample) = best?;
    let (x, y) = (sample.x, sample.y);
    graph
        .clusters
        .get_mut(&index)?
        .set_anchor(place.0, place.1, sample, block);
    Some((x, y, height))
}

/// [`anchor`] in one cluster: the best `floor` there (its height and distance from `place`)
/// and its spot.
fn floor_in<F: FnMut(TileId) -> Option<TileGrid>>(
    grids: &mut Grids<F>,
    graph: &NavGraph,
    (reached, leaves): &(Vec<bool>, Vec<bool>),
    rules: &WalkRules,
    index: u32,
    place: (f32, f32),
    floor: Floor,
) -> Option<(f32, f32, NavSample)> {
    let (radius, standing) = (floor.radius(), floor == Floor::Standing);
    // The place's own cell's floors, any of them: to stand on, or the one nearest a height.
    let own = !matches!(floor, Floor::Boarding { .. });
    let cluster = graph.clusters.get(&index)?;
    let side = graph.clusters_per_side;
    let (cx, cy) = (index % side, index / side);
    let per_tile = CELLS_PER_TILE as u32 / CLUSTER_CELLS;
    let id = TileId {
        x: (cx / per_tile) as u8,
        y: (cy / per_tile) as u8,
    };
    let grid = grids.tile(id)?;
    let area = Area {
        grid,
        row0: ((cy % per_tile) * CLUSTER_CELLS) as usize,
        column0: ((cx % per_tile) * CLUSTER_CELLS) as usize,
        rules: *rules,
    };
    let (gx0, gy0) = (cx * CLUSTER_CELLS, cy * CLUSTER_CELLS);
    let local = |gx: u32, gy: u32| cluster_cell((gx0, gy0), gx, gy);
    // The floors within reach, before any search: most clusters have none raised.
    let (centre_gx, centre_gy) = crate::grid::cell_at(place.0, place.1)?;
    let reach = (radius / CELL_SIZE).ceil() as i64;
    let mut floors = Vec::new();
    for dy in -reach..=reach {
        for dx in -reach..=reach {
            let (Ok(gx), Ok(gy)) = (
                u32::try_from(i64::from(centre_gx) + dx),
                u32::try_from(i64::from(centre_gy) + dy),
            ) else {
                continue;
            };
            let Some((row, column)) = local(gx, gy) else {
                continue;
            };
            let (x, y) = cell_centre(gx, gy);
            let distance = (x - place.0).hypot(y - place.1);
            if distance > radius && !own {
                continue;
            }
            // To board from, raised floors only: the cell's lowest surface is the ground. To
            // stand on, the cell's own.
            for layer in usize::from(!own)..area.layers(row, column) {
                if let Some(cell) = area.cell(row, column, layer)
                    && !cell.steep
                    && !cell.swims(rules)
                {
                    floors.push((cell.ground, distance, (row, column, layer)));
                }
            }
        }
    }
    // Standing where there are two floors, which one isn't known.
    if floors.is_empty() || (standing && floors.len() > 1) {
        return None;
    }
    let moves = Moves::new(&area);
    let components = moves.components();
    // Each portal's surface: its cell, on the layer at the node's height.
    let searches: Vec<Option<(Vec<f32>, Vec<f32>)>> = cluster
        .portals
        .iter()
        .map(|node| {
            let slot = portal_slot(&area, &moves, (gx0, gy0), graph.nodes[*node as usize])?;
            // Costs from the portal (forward) and to it (backward), to every surface.
            Some((moves.search(slot, false).0, moves.search(slot, true).0))
        })
        .collect();
    // Joined to the rest of the world: reached from a portal a main part of the graph reaches
    // (forward), and reaching one that leads into a main part (backward). A portal can lead
    // only into a piece of a tower cut off from the rest.
    let joined = |slot: usize, forward: bool| {
        cluster.portals.iter().zip(&searches).any(|(node, search)| {
            let main = if forward { reached } else { leaves };
            search.as_ref().is_some_and(|(from, to)| {
                let costs = if forward { from } else { to };
                costs[slot].is_finite() && main[*node as usize]
            })
        })
    };
    let (height, distance, spot) = floors
        .into_iter()
        .filter(|(.., spot)| {
            let slot = moves.of(&area, *spot);
            standing || (joined(slot, true) && joined(slot, false))
        })
        .max_by(|a, b| match floor {
            // The nearest the height, the lower of two as near.
            Floor::Near { height } => (b.0 - height)
                .abs()
                .total_cmp(&(a.0 - height).abs())
                .then(b.0.total_cmp(&a.0)),
            // The highest, the nearest of two as high.
            Floor::Boarding { .. } | Floor::Standing => {
                a.0.total_cmp(&b.0).then(b.1.total_cmp(&a.1))
            }
        })?;
    let slot = moves.of(&area, spot);
    let (x, y) = cell_centre(gx0 + spot.1 as u32, gy0 + spot.0 as u32);
    let cost = |search: &Option<(Vec<f32>, Vec<f32>)>, forward: bool| {
        search
            .as_ref()
            .map(|(from, to)| if forward { from[slot] } else { to[slot] })
            .filter(|cost| cost.is_finite())
    };
    let to_portals: Vec<Option<f32>> = searches.iter().map(|search| cost(search, false)).collect();
    let from_portals: Vec<Option<f32>> = searches.iter().map(|search| cost(search, true)).collect();
    let sample = NavSample::new(x, y, components[slot], &to_portals, &from_portals);
    Some((height, distance, sample))
}

/// Edges' shapes keep within this many yards of the way they stand for.
const SHAPE_TOLERANCE: f32 = 3.0;

/// The points of a way that keep it within `tolerance` yards (Ramer-Douglas-Peucker); the
/// first and last are always kept.
fn simplify(points: &[[f32; 2]], tolerance: f32) -> Vec<[f32; 2]> {
    if points.len() < 3 {
        return points.to_vec();
    }
    let mut keep = vec![false; points.len()];
    keep[0] = true;
    keep[points.len() - 1] = true;
    let mut stack = vec![(0, points.len() - 1)];
    while let Some((a, b)) = stack.pop() {
        let ([ax, ay], [bx, by]) = (points[a], points[b]);
        let length = (bx - ax).hypot(by - ay);
        let mut far = (a, 0.0);
        for (index, [x, y]) in points.iter().enumerate().take(b).skip(a + 1) {
            let distance = if length < f32::EPSILON {
                (x - ax).hypot(y - ay)
            } else {
                ((bx - ax) * (ay - y) - (ax - x) * (by - ay)).abs() / length
            };
            if distance > far.1 {
                far = (index, distance);
            }
        }
        if far.1 > tolerance {
            keep[far.0] = true;
            stack.push((a, far.0));
            stack.push((far.0, b));
        }
    }
    points
        .iter()
        .zip(keep)
        .filter(|(_, kept)| *kept)
        .map(|(point, _)| *point)
        .collect()
}

/// An edge from a node, with the points its way turns at.
type Edge = (u32, NavEdge, Vec<[f32; 2]>);

/// A cluster to build: its index and column, its portals and their cells, and whether it may be
/// open ground.
type ClusterWork = (u32, u32, Vec<u32>, Vec<Portal>, bool);

/// A move: from, to, cost and length in yards.
type Move = (u32, u32, f32, f32);

/// The moves grouped by the surface they leave (or, `inward`, reach): where each surface's
/// group starts, and per move the other surface, cost and length.
fn lists(moves: &[Move], count: usize, inward: bool) -> (Vec<u32>, Vec<(u32, f32, f32)>) {
    let ends = |entry: &Move| {
        if inward {
            (entry.1, entry.0)
        } else {
            (entry.0, entry.1)
        }
    };
    let mut sorted = moves.to_vec();
    sorted.sort_by_key(ends);
    let mut start = vec![0u32; count + 1];
    for entry in &sorted {
        start[ends(entry).0 as usize + 1] += 1;
    }
    for index in 1..start.len() {
        start[index] += start[index - 1];
    }
    let list = sorted
        .iter()
        .map(|entry| (ends(entry).1, entry.2, entry.3))
        .collect();
    (start, list)
}

/// Every move between neighbouring surfaces of one cluster, worked out once: surfaces are
/// numbered `0..count`, and each has its moves out and in (to or from which surface, cost and
/// length in yards).
struct Moves {
    /// Surface number of each tile slot in the cluster, `u32::MAX` outside it.
    number: Vec<u32>,
    /// Each surface's cell: row and column in the cluster.
    cells: Vec<(u16, u16)>,
    count: usize,
    out_start: Vec<u32>,
    out: Vec<(u32, f32, f32)>,
    in_start: Vec<u32>,
    into: Vec<(u32, f32, f32)>,
}

impl Moves {
    fn new(area: &Area) -> Self {
        let side = CLUSTER_CELLS as usize;
        let plain = area.rules.plain();
        let yards = area.rules.run_speed;
        let mut number = vec![u32::MAX; area.grid.surface_count()];
        let mut cells = Vec::new();
        let mut count = 0u32;
        for row in 0..side {
            for column in 0..side {
                for layer in 0..area.layers(row, column) {
                    number[area.slot(row, column, layer)] = count;
                    cells.push((row as u16, column as u16));
                    count += 1;
                }
            }
        }
        let mut moves: Vec<Move> = Vec::new();
        for row in 0..side {
            for column in 0..side {
                for layer in 0..area.layers(row, column) {
                    let here = (row, column, layer);
                    let from = number[area.slot(row, column, layer)];
                    for (r, c) in area.neighbours(row, column) {
                        for l in 0..area.layers(r, c) {
                            let there = (r, c, l);
                            if let Some(cost) = area.step(here, there, &area.rules) {
                                let length = area.step(here, there, &plain).unwrap_or(cost);
                                let to = number[area.slot(r, c, l)];
                                moves.push((from, to, cost * yards, length * yards));
                            }
                        }
                    }
                }
            }
        }
        let count = count as usize;
        let (out_start, out) = lists(&moves, count, false);
        let (in_start, into) = lists(&moves, count, true);
        Self {
            number,
            cells,
            count,
            out_start,
            out,
            in_start,
            into,
        }
    }

    fn of(&self, area: &Area, (row, column, layer): (usize, usize, usize)) -> usize {
        self.number[area.slot(row, column, layer)] as usize
    }

    /// Costs and lengths from surface `start` to every surface, or to it when `backward`,
    /// and each surface's previous one on the way (`u32::MAX` for none).
    fn search(&self, start: usize, backward: bool) -> (Vec<f32>, Vec<f32>, Vec<u32>) {
        let (starts, list) = if backward {
            (&self.in_start, &self.into)
        } else {
            (&self.out_start, &self.out)
        };
        let mut cost = vec![f32::INFINITY; self.count];
        let mut length = vec![f32::INFINITY; self.count];
        let mut parent = vec![u32::MAX; self.count];
        let mut open = BinaryHeap::new();
        cost[start] = 0.0;
        length[start] = 0.0;
        open.push(Reverse((0u32, start as u32)));
        while let Some(Reverse((bits, at))) = open.pop() {
            let at = at as usize;
            if f32::from_bits(bits) > cost[at] {
                continue;
            }
            for &(next, step_cost, step_length) in
                &list[starts[at] as usize..starts[at + 1] as usize]
            {
                let next = next as usize;
                let new_cost = cost[at] + step_cost;
                if new_cost < cost[next] {
                    cost[next] = new_cost;
                    length[next] = length[at] + step_length;
                    parent[next] = at as u32;
                    open.push(Reverse((new_cost.to_bits(), next as u32)));
                }
            }
        }
        (cost, length, parent)
    }

    /// Which surfaces any of `starts` reaches, or which reach one of them when `backward`.
    fn reach(&self, starts: &[usize], backward: bool) -> Vec<bool> {
        let (first, list) = if backward {
            (&self.in_start, &self.into)
        } else {
            (&self.out_start, &self.out)
        };
        let mut seen = vec![false; self.count];
        let mut stack = Vec::new();
        for start in starts {
            if !seen[*start] {
                seen[*start] = true;
                stack.push(*start);
            }
        }
        while let Some(at) = stack.pop() {
            for &(next, ..) in &list[first[at] as usize..first[at + 1] as usize] {
                let next = next as usize;
                if !seen[next] {
                    seen[next] = true;
                    stack.push(next);
                }
            }
        }
        seen
    }

    /// Whether surface `start` reaches `goal` at a cost of at most `limit`, or `goal` reaches
    /// `start` when `backward`. Searches only as far as the limit.
    fn within(&self, start: usize, goal: usize, backward: bool, limit: f32) -> bool {
        let (first, list) = if backward {
            (&self.in_start, &self.into)
        } else {
            (&self.out_start, &self.out)
        };
        let mut cost: HashMap<usize, f32> = HashMap::new();
        let mut open = BinaryHeap::new();
        cost.insert(start, 0.0);
        open.push(Reverse((0u32, start)));
        while let Some(Reverse((bits, at))) = open.pop() {
            if at == goal {
                return true;
            }
            let here = f32::from_bits(bits);
            if cost.get(&at).is_some_and(|known| here > *known) {
                continue;
            }
            for &(next, step, _) in &list[first[at] as usize..first[at + 1] as usize] {
                let (next, new) = (next as usize, here + step);
                if new <= limit && cost.get(&next).is_none_or(|known| new < *known) {
                    cost.insert(next, new);
                    open.push(Reverse((new.to_bits(), next)));
                }
            }
        }
        false
    }

    /// Which part of the cluster each surface is in: surfaces joined by a move either way.
    fn components(&self) -> Vec<u16> {
        let mut component = vec![u16::MAX; self.count];
        let mut next = 0u16;
        for first in 0..self.count {
            if component[first] != u16::MAX {
                continue;
            }
            component[first] = next;
            let mut stack = vec![first];
            while let Some(at) = stack.pop() {
                let out = &self.out[self.out_start[at] as usize..self.out_start[at + 1] as usize];
                let into = &self.into[self.in_start[at] as usize..self.in_start[at + 1] as usize];
                for &(other, ..) in out.iter().chain(into) {
                    let other = other as usize;
                    if component[other] == u16::MAX {
                        component[other] = next;
                        stack.push(other);
                    }
                }
            }
            next = next.saturating_add(1).min(u16::MAX - 1);
        }
        component
    }
}

/// One cluster: its portals' edges among themselves, and its sample spots, on ground on the
/// walkable `network` (per node) where a block has any, once the graph is built.
#[allow(clippy::too_many_arguments)]
fn cluster(
    grid: &TileGrid,
    cx: u32,
    cy: u32,
    portals: &[u32],
    cells: &[Portal],
    rules: &WalkRules,
    find_open: bool,
    network: Option<&(dyn Fn(u32) -> bool + Sync)>,
) -> Option<(NavCluster, Vec<Edge>)> {
    let per_tile = CELLS_PER_TILE as u32 / CLUSTER_CELLS;
    let area = Area {
        grid,
        row0: ((cy % per_tile) * CLUSTER_CELLS) as usize,
        column0: ((cx % per_tile) * CLUSTER_CELLS) as usize,
        rules: *rules,
    };
    let (gx0, gy0) = (cx * CLUSTER_CELLS, cy * CLUSTER_CELLS);
    // Open ground needs no search: its ways are straight (`NavGraph::fill_open`).
    if let Some((ground, blocked)) = find_open.then(|| open_ground(&area, rules)).flatten() {
        let side = CLUSTER_CELLS as usize;
        let free = |(row, column, layer): Spot| layer == 0 && !blocked[row * side + column];
        let samples = (0..SAMPLES as usize)
            .flat_map(|row| (0..SAMPLES as usize).map(move |column| (row, column)))
            .map(|(row, column)| {
                match area.sample_spot(row, column, &|spot| u8::from(!free(spot))) {
                    Some((r, c, _)) => {
                        let (x, y) = cell_centre(gx0 + c as u32, gy0 + r as u32);
                        NavSample::new(x, y, 0, &[], &[])
                    }
                    None => NavSample::none(),
                }
            })
            .collect();
        return Some((
            NavCluster {
                portals: portals.to_vec(),
                samples,
                anchors: Vec::new(),
                open: Some(ground),
            },
            Vec::new(),
        ));
    }
    let local = |portal: &Portal| {
        (
            (portal.gy - gy0) as usize,
            (portal.gx - gx0) as usize,
            portal.layer,
        )
    };
    let moves = Moves::new(&area);
    let components = moves.components();
    // The parts of the cluster its portals are in.
    let portal_parts: Vec<u16> = cells
        .iter()
        .map(|cell| components[moves.of(&area, local(cell))])
        .collect();
    // And, when the walkable network is known, the surfaces on it: reached in the cluster from
    // one of its portals on the network, and reaching one. Not a part's: a part joins what's
    // joined either way, a street and the void it can be dropped into.
    let on_network: Option<Vec<bool>> = network.map(|on| {
        let (mut from, mut to) = (vec![false; moves.count], vec![false; moves.count]);
        for (portal, cell) in portals.iter().zip(cells) {
            if !on(*portal) {
                continue;
            }
            let start = moves.of(&area, local(cell));
            for (backward, marks) in [(false, &mut from), (true, &mut to)] {
                let (cost, ..) = moves.search(start, backward);
                for (slot, cost) in cost.iter().enumerate() {
                    marks[slot] |= cost.is_finite();
                }
            }
        }
        from.iter().zip(&to).map(|(a, b)| *a && *b).collect()
    });
    let standing = |spot: (usize, usize, usize)| {
        let slot = moves.of(&area, spot);
        if on_network.as_ref().is_some_and(|on| on[slot]) {
            0
        } else if portal_parts.contains(&components[slot]) {
            1
        } else {
            2
        }
    };
    let spots: Vec<Option<(usize, usize, usize)>> = (0..SAMPLES as usize)
        .flat_map(|row| (0..SAMPLES as usize).map(move |column| (row, column)))
        .map(|(row, column)| area.sample_spot(row, column, &standing))
        .collect();
    if spots.iter().all(Option::is_none) {
        return None;
    }
    let mut edges = Vec::new();
    let mut to_portals = vec![vec![None; portals.len()]; spots.len()];
    let mut from_portals = vec![vec![None; portals.len()]; spots.len()];
    for (index, (portal, cell)) in portals.iter().zip(cells).enumerate() {
        let start = moves.of(&area, local(cell));
        let (cost, length, parent) = moves.search(start, false);
        for (other, other_cell) in portals.iter().zip(cells) {
            if other == portal {
                continue;
            }
            let slot = moves.of(&area, local(other_cell));
            if cost[slot].is_finite() {
                // The way there, cell by cell, simplified to the points it turns at.
                let mut way = Vec::new();
                let mut at = slot as u32;
                while at != u32::MAX {
                    let (row, column) = moves.cells[at as usize];
                    let (x, y) = cell_centre(gx0 + u32::from(column), gy0 + u32::from(row));
                    way.push([x, y]);
                    at = parent[at as usize];
                }
                way.reverse();
                let shape = simplify(&way, SHAPE_TOLERANCE);
                let inner = shape
                    .get(1..shape.len().saturating_sub(1))
                    .unwrap_or(&[])
                    .to_vec();
                edges.push((
                    *portal,
                    NavEdge {
                        to: *other,
                        cost: cost[slot],
                        length: length[slot],
                    },
                    inner,
                ));
            }
        }
        for (sample, spot) in spots.iter().enumerate() {
            if let Some(spot) = spot {
                let slot = moves.of(&area, *spot);
                from_portals[sample][index] = cost[slot].is_finite().then_some(cost[slot]);
            }
        }
        let (cost, ..) = moves.search(start, true);
        for (sample, spot) in spots.iter().enumerate() {
            if let Some(spot) = spot {
                let slot = moves.of(&area, *spot);
                to_portals[sample][index] = cost[slot].is_finite().then_some(cost[slot]);
            }
        }
    }
    let samples = spots
        .iter()
        .enumerate()
        .map(|(sample, spot)| match spot {
            None => NavSample::none(),
            Some((r, c, l)) => {
                let (x, y) = cell_centre(gx0 + *c as u32, gy0 + *r as u32);
                let component = components[moves.of(&area, (*r, *c, *l))];
                NavSample::new(x, y, component, &to_portals[sample], &from_portals[sample])
            }
        })
        .collect();
    Some((
        NavCluster {
            portals: portals.to_vec(),
            samples,
            anchors: Vec::new(),
            open: None,
        },
        edges,
    ))
}

#[cfg(test)]
mod tests {
    use testresult::TestResult;

    use model::navigation::NavGraph;

    use super::CLUSTER_CELLS;
    use super::build;
    use crate::coords::TileId;
    use crate::grid::CELLS_PER_TILE;
    use crate::grid::Cell;
    use crate::grid::Grids;
    use crate::grid::TileGrid;
    use crate::grid::WalkRules;

    const TILE: TileId = TileId { x: 30, y: 30 };

    /// One tile: open ground with a wall of holes down column 300 (in the east half), open
    /// only in rows 400..410.
    fn walled() -> Grids<impl FnMut(TileId) -> Option<TileGrid>> {
        Grids::new(|id| {
            (id == TILE).then(|| {
                TileGrid::from_fn(id, |row, column| Cell {
                    hole: column == 300 && !(400..410).contains(&row),
                    ..Cell::ground(0.0)
                })
            })
        })
    }

    #[test]
    fn short_one_way_stretches_join_two_way_ones() {
        let step = Some((1.0, 1.0));
        let both = Some((0, 0, step, step));
        let down = Some((0, 0, None, step));
        let up = Some((0, 0, step, None));
        // Both ways, 3 cells one way down, both ways, then 20 cells one way up.
        let open: Vec<_> = [(both, 10), (down, 3), (both, 10), (up, 20)]
            .into_iter()
            .flat_map(|(crossing, cells)| std::iter::repeat_n(crossing, cells))
            .collect();
        let end = open.len() as u32;
        assert_eq!(
            super::stretches(&open, 0, end, super::MAX_OPENING),
            vec![(0, 23), (23, 43)]
        );
        // A short climb next to a drop stays apart from it.
        let open: Vec<_> = [(down, 10), (up, 3)]
            .into_iter()
            .flat_map(|(crossing, cells)| std::iter::repeat_n(crossing, cells))
            .collect();
        assert_eq!(
            super::stretches(&open, 0, 13, super::MAX_OPENING),
            vec![(0, 10), (10, 13)]
        );
        // Long runs are cut into pieces.
        let open = vec![both; 200];
        assert_eq!(
            super::stretches(&open, 0, 200, 128),
            vec![(0, 128), (128, 200)]
        );
    }

    #[test]
    fn openings_stop_at_cliffs_along_the_border() {
        // Low ground west of column 40, a cliff 20 yards high east of it, across the border
        // between the tile's north and south clusters (rows 255 and 256).
        let mut grids = Grids::new(|id| {
            (id == TILE).then(|| {
                TileGrid::from_fn(id, |_, column| {
                    Cell::ground(if column < 40 { 0.0 } else { 20.0 })
                })
            })
        });
        let portals = south_portals(&mut grids);
        // The low strip has its own portal; one run over both would have had its middle
        // (cell 63) up on the cliff, out of the strip's reach.
        assert!(portals.iter().any(|column| *column < 40), "{portals:?}");
        assert!(portals.iter().any(|column| *column >= 40), "{portals:?}");
        // A steep slope along the border is one part: two openings of 128 cells, as on flat
        // ground, not one per step up it.
        let mut grids = Grids::new(|id| {
            (id == TILE).then(|| {
                TileGrid::from_fn(id, |_, column| Cell {
                    steep: true,
                    ..Cell::ground(column as f32 * 1.2)
                })
            })
        });
        assert_eq!(south_portals(&mut grids), vec![63, 191]);
    }

    /// The columns of the portals on the border between the test tile's north and south
    /// clusters (its west half).
    fn south_portals(grids: &mut Grids<impl FnMut(TileId) -> Option<TileGrid>>) -> Vec<u32> {
        let rules = WalkRules::default();
        let (cx, cy) = (u32::from(TILE.x) * 2, u32::from(TILE.y) * 2);
        grids.tile(TILE);
        let tiles = grids.view();
        let grid = tiles.tile(TILE).expect("the test tile");
        let north = super::border_parts(grid, cx, cy, &rules, super::MIN_PART);
        let south = super::border_parts(grid, cx, cy + 1, &rules, super::MIN_PART);
        super::openings(
            &tiles,
            cx,
            cy,
            false,
            (&north.south, &south.north),
            (&north.small, &south.small),
            &rules,
            super::MAX_OPENING,
        )
        .iter()
        .map(|(portal, ..)| portal.gx - cx * CLUSTER_CELLS)
        .collect()
    }

    #[test]
    fn threads_build_the_same_graph() {
        // The deck over the ground (as below) across the north clusters' border, built by one
        // thread and by four: byte for byte the same.
        let grids = || {
            Grids::new(|id| {
                (id == TILE).then(|| {
                    TileGrid::from_fn(id, |row, column| Cell {
                        ceiling: if (100..120).contains(&row) && (200..300).contains(&column) {
                            20.0
                        } else {
                            f32::INFINITY
                        },
                        hole: column == 300 && !(400..410).contains(&row),
                        ..Cell::ground(0.0)
                    })
                })
            })
        };
        let rules = WalkRules::default();
        let built = |threads: usize| {
            super::build_with(
                &mut grids(),
                model::MapId(1),
                &[TILE],
                &rules,
                super::MAX_OPENING,
                super::MIN_PART,
                true,
                &[],
                threads,
                |_, _| {},
            )
            .encode()
        };
        let one = built(1);
        assert_eq!(built(4), one);
        assert!(NavGraph::decode(&one).is_ok_and(|graph| !graph.nodes.is_empty()));
    }

    /// Two tiles side by side (the test tile and the next east), columns counted across both,
    /// everything in the two north clusters either side of their border (the rest is open
    /// ground): a wall of holes down column 300 to row 256, open in rows 40..50 (and 200..240
    /// with `gap`); a deck 21 yards up across the tiles' border (rows 100..120, columns
    /// 480..600) with a ramp down its east end; and a roof nobody reaches across the border
    /// too (pruned).
    fn pair(gap: bool) -> Grids<impl FnMut(TileId) -> Option<TileGrid>> {
        let east = TileId {
            x: TILE.x + 1,
            y: TILE.y,
        };
        Grids::new(move |id| {
            (id == TILE || id == east).then(|| {
                TileGrid::from_fn(id, |row, column| {
                    let column = column + if id == east { CELLS_PER_TILE } else { 0 };
                    let across = (100..120).contains(&row);
                    let ceiling = if across && (480..600).contains(&column) {
                        20.0
                    } else if across && (600..619).contains(&column) {
                        (619 - column) as f32
                    } else if (160..180).contains(&row) && (490..540).contains(&column) {
                        30.0
                    } else {
                        f32::INFINITY
                    };
                    let open = (40..50).contains(&row) || (gap && (200..240).contains(&row));
                    Cell {
                        ceiling,
                        hole: column == 300 && row < 256 && !open,
                        ..Cell::ground(0.0)
                    }
                })
            })
        })
    }

    #[test]
    fn rebuilding_an_area_gives_what_a_full_build_would() -> TestResult {
        let rules = WalkRules::default();
        let east = TileId {
            x: TILE.x + 1,
            y: TILE.y,
        };
        let cell = |row: u32, column: u32| {
            crate::grid::cell_centre(
                u32::from(TILE.x) * CELLS_PER_TILE as u32 + column,
                u32::from(TILE.y) * CELLS_PER_TILE as u32 + row,
            )
        };
        // An elevator from the ground up onto the deck, in the west tile.
        let (bottom, top) = (cell(110, 470), cell(110, 485));
        let rides = [super::Ride {
            name: "test".to_owned(),
            ends: [(bottom.0, bottom.1, 0.0), (top.0, top.1, 21.0)],
            seconds: 15.0,
            pass: None,
        }];
        let full = |gap: bool| {
            let mut graph = super::build_with(
                &mut pair(gap),
                model::MapId(1),
                &[TILE, east],
                &rules,
                super::MAX_OPENING,
                super::MIN_PART,
                true,
                &rides,
                2,
                |_, _| {},
            );
            graph.prune();
            NavGraph::decode(&graph.encode())
        };
        let before = full(false)?;
        let after = full(true)?;
        assert!(!before.links.is_empty());
        // The gap shows: the graph changed.
        assert_ne!(super::fingerprint(&before), super::fingerprint(&after));
        for (gap, built) in [(false, &before), (true, &after)] {
            // The west tile rebuilt into the graph built before, with the grid as it was
            // and with a gap in its wall: as the full build of either.
            let mut graph = NavGraph::decode(&before.encode())?;
            let rebuilt = super::rebuild_area(
                &mut pair(gap),
                &mut graph,
                &[TILE],
                &rules,
                super::MAX_OPENING,
                super::MIN_PART,
                true,
                &rides,
                2,
            )?;
            assert_eq!((rebuilt.area, rebuilt.ring), (4, 2), "{rebuilt:?}");
            graph.prune();
            let spliced = super::fingerprint(&NavGraph::decode(&graph.encode())?);
            let expected = super::fingerprint(built);
            let differ: Vec<_> = expected
                .clusters
                .iter()
                .filter(|(index, hash)| spliced.clusters.get(index) != Some(hash))
                .map(|(index, _)| index)
                .collect();
            assert!(differ.is_empty(), "gap {gap}: clusters {differ:?} differ");
            assert_eq!(spliced, expected, "gap {gap}");
        }
        Ok(())
    }

    #[test]
    fn a_border_is_crossed_on_each_floor() {
        // A deck 21 yards up over the ground, rows 100..120 across the border between the
        // north-west and north-east clusters (columns 200..300): crossed on the ground and
        // on the deck, each with portals.
        let mut grids = Grids::new(|id| {
            (id == TILE).then(|| {
                TileGrid::from_fn(id, |row, column| Cell {
                    ceiling: if (100..120).contains(&row) && (200..300).contains(&column) {
                        20.0
                    } else {
                        f32::INFINITY
                    },
                    ..Cell::ground(0.0)
                })
            })
        });
        let graph = build(
            &mut grids,
            model::MapId(1),
            &[TILE],
            &WalkRules::default(),
            super::MAX_OPENING,
            super::MIN_PART,
            |_, _| {},
        );
        let (north, west) = (TILE.north(), TILE.west());
        let row_of = |x: f32| ((north - x) / crate::grid::CELL_SIZE) as usize;
        let column_of = |y: f32| ((west - y) / crate::grid::CELL_SIZE) as usize;
        let on_border = |z: f32, rows: std::ops::Range<usize>| {
            graph.nodes.iter().any(|node| {
                (255..=256).contains(&column_of(node.y))
                    && rows.contains(&row_of(node.x))
                    && (node.z - z).abs() < 0.01
            })
        };
        // One crossing per cell, the ground's, left the deck without any.
        assert!(on_border(21.0, 100..120), "no portal on the deck");
        assert!(on_border(0.0, 0..256), "no portal on the ground");
    }

    #[test]
    fn an_elevator_links_a_platform_nothing_else_reaches() -> TestResult {
        // In the north-west cluster: a platform 21 yards up (rows 100..120, columns 100..140)
        // with sheer sides, and an elevator from the ground off its west edge up onto it.
        let mut grids = Grids::new(|id| {
            (id == TILE).then(|| {
                TileGrid::from_fn(id, |row, column| Cell {
                    ceiling: if (100..120).contains(&row) && (100..140).contains(&column) {
                        20.0
                    } else {
                        f32::INFINITY
                    },
                    ..Cell::ground(0.0)
                })
            })
        });
        let cell = |row: u32, column: u32| {
            crate::grid::cell_centre(
                u32::from(TILE.x) * CELLS_PER_TILE as u32 + column,
                u32::from(TILE.y) * CELLS_PER_TILE as u32 + row,
            )
        };
        let (bottom, top) = (cell(110, 96), cell(110, 102));
        let ride = super::Ride {
            name: "test".to_owned(),
            ends: [(bottom.0, bottom.1, 0.0), (top.0, top.1, 21.0)],
            seconds: 15.0,
            pass: None,
        };
        let rules = WalkRules::default();
        let graph = super::build_with(
            &mut grids,
            model::MapId(1),
            &[TILE],
            &rules,
            super::MAX_OPENING,
            super::MIN_PART,
            true,
            &[ride],
            4,
            |_, _| {},
        );
        // A link each way, between a node on the ground and one on the platform.
        assert_eq!(graph.links.len(), 2);
        let (low, high) = (graph.links[0].from, graph.links[0].to);
        assert_eq!((graph.links[1].from, graph.links[1].to), (high, low));
        let heights = [low, high].map(|node| graph.nodes[node as usize].z);
        assert!(
            heights.contains(&0.0) && heights.iter().any(|z| (z - 21.0).abs() < 0.01),
            "{heights:?}"
        );
        let edge = graph
            .edges_of(low)
            .iter()
            .find(|edge| edge.to == high)
            .ok_or("the link's edge")?;
        assert_eq!(edge.length, 0.0);
        // The platform's spots reach the cluster's portals through the ride's end.
        let (index, _) = graph.locate(top.0, top.1).ok_or("on the graph")?;
        let cluster = &graph.clusters[&index];
        assert!(cluster.open.is_none());
        let (_, sample) = graph
            .locate(cell(110, 120).0, cell(110, 120).1)
            .ok_or("spot")?;
        let spot = &cluster.samples[sample];
        assert!((0..cluster.portals.len()).any(|portal| spot.to_portal(portal).is_some()));
        assert!((0..cluster.portals.len()).any(|portal| spot.from_portal(portal).is_some()));
        // And the main part of the graph reaches the platform and back.
        let (reached, leads) = graph.main_reach();
        let platform = if heights[0] > 10.0 { low } else { high };
        assert!(reached[platform as usize] && leads[platform as usize]);
        Ok(())
    }

    #[test]
    fn a_dock_off_a_platform_is_boarded_from_the_platform() -> TestResult {
        // In the north-west cluster: a platform 21 yards up (rows 100..120, columns 100..140),
        // a ramp down from its east end to the ground at column 160, and a roof higher still
        // (columns 90..94) that nothing reaches. The airship stops off the platform's west
        // edge, over the ground at column 96.
        let platform = |row: usize, column: usize| (100..120).contains(&row) && column >= 100;
        let mut grids = Grids::new(|id| {
            (id == TILE).then(|| {
                TileGrid::from_fn(id, |row, column| {
                    let ceiling = if !(100..120).contains(&row) {
                        f32::INFINITY
                    } else if (90..94).contains(&column) {
                        40.0
                    } else if platform(row, column) && column < 140 {
                        20.0
                    } else if platform(row, column) && column < 160 {
                        (160 - column) as f32
                    } else {
                        f32::INFINITY
                    };
                    Cell {
                        ceiling,
                        ..Cell::ground(0.0)
                    }
                })
            })
        });
        let rules = WalkRules::default();
        let mut graph = build(
            &mut grids,
            model::MapId(1),
            &[TILE],
            &rules,
            super::MAX_OPENING,
            super::MIN_PART,
            |_, _| {},
        );
        let cell = |row: u32, column: u32| {
            crate::grid::cell_centre(
                u32::from(TILE.x) * CELLS_PER_TILE as u32 + column,
                u32::from(TILE.y) * CELLS_PER_TILE as u32 + row,
            )
        };
        let place = cell(110, 96);
        let (x, y, height) = super::anchor_boarding(&mut grids, &mut graph, &rules, place, 15.0)
            .ok_or("a floor to board from")?;
        // The platform, not the ground below the stop nor the roof nobody reaches.
        assert!((height - 21.0).abs() < 0.01, "{height}");
        let (platform_x, platform_y) = cell(110, 100);
        assert!(
            (x - platform_x).abs() < 1.5 && (y - platform_y).abs() < 1.5,
            "{x}, {y}"
        );
        // Its spot is the place's anchor, joined to the cluster's portals the long way round,
        // by the ramp.
        let (index, _) = graph.locate(place.0, place.1).ok_or("on the graph")?;
        let cluster = &graph.clusters[&index];
        assert_eq!(cluster.anchors, vec![[place.0, place.1]]);
        let spot = cluster
            .anchor_at(place.0, place.1, 64)
            .map(|sample| &cluster.samples[sample])
            .ok_or("the anchor's spot")?;
        let (portal, cost) = (0..cluster.portals.len())
            .filter_map(|portal| spot.from_portal(portal).map(|cost| (portal, cost)))
            .min_by(|a, b| a.1.total_cmp(&b.1))
            .ok_or("reached from a portal")?;
        let node = graph.nodes[cluster.portals[portal] as usize];
        let straight = (node.x - spot.x).hypot(node.y - spot.y);
        assert!(cost > straight + 40.0, "{cost} for {straight} straight");
        assert!((0..cluster.portals.len()).any(|portal| spot.to_portal(portal).is_some()));
        // Where there's nothing raised near, no anchor.
        let open = cell(200, 30);
        assert_eq!(
            super::anchor_boarding(&mut grids, &mut graph, &rules, open, 15.0),
            None
        );
        Ok(())
    }

    #[test]
    fn a_place_over_two_floors_is_anchored_on_the_one_asked_for() -> TestResult {
        // The dock test's ground: a platform 21 yards up (rows 100..120, columns 100..140)
        // with a ramp down from its east end to the ground at column 160, open ground under
        // it, and a roof higher still (columns 90..94) that nothing reaches.
        let platform = |row: usize, column: usize| (100..120).contains(&row) && column >= 100;
        let mut grids = Grids::new(|id| {
            (id == TILE).then(|| {
                TileGrid::from_fn(id, |row, column| {
                    let ceiling = if !(100..120).contains(&row) {
                        f32::INFINITY
                    } else if (90..94).contains(&column) {
                        40.0
                    } else if platform(row, column) && column < 140 {
                        20.0
                    } else if platform(row, column) && column < 160 {
                        (160 - column) as f32
                    } else {
                        f32::INFINITY
                    };
                    Cell {
                        ceiling,
                        ..Cell::ground(0.0)
                    }
                })
            })
        });
        let rules = WalkRules::default();
        let mut graph = build(
            &mut grids,
            model::MapId(1),
            &[TILE],
            &rules,
            super::MAX_OPENING,
            super::MIN_PART,
            |_, _| {},
        );
        let cell = |row: u32, column: u32| {
            crate::grid::cell_centre(
                u32::from(TILE.x) * CELLS_PER_TILE as u32 + column,
                u32::from(TILE.y) * CELLS_PER_TILE as u32 + row,
            )
        };
        // On the platform or under it: the floor nearest the height asked for.
        let place = cell(110, 120);
        for (asked, floor) in [(21.0, 21.0), (15.0, 21.0), (0.0, 0.0), (8.0, 0.0)] {
            let (x, y, height) = super::anchor_floor(&mut grids, &mut graph, &rules, place, asked)
                .ok_or("a floor")?;
            assert!((height - floor).abs() < 0.01, "asked {asked}: {height}");
            assert!(
                (x - place.0).abs() < 0.01 && (y - place.1).abs() < 0.01,
                "{x}, {y}"
            );
        }
        // One anchor, replaced each time.
        let (index, _) = graph.locate(place.0, place.1).ok_or("on the graph")?;
        assert_eq!(graph.clusters[&index].anchors, vec![[place.0, place.1]]);
        // On the platform, it is reached by the ramp, the long way round.
        super::anchor_floor(&mut grids, &mut graph, &rules, place, 21.0).ok_or("the platform")?;
        let cluster = &graph.clusters[&index];
        let spot = cluster
            .anchor_at(place.0, place.1, 64)
            .map(|sample| &cluster.samples[sample])
            .ok_or("the anchor's spot")?;
        let (portal, cost) = (0..cluster.portals.len())
            .filter_map(|portal| spot.from_portal(portal).map(|cost| (portal, cost)))
            .min_by(|a, b| a.1.total_cmp(&b.1))
            .ok_or("reached from a portal")?;
        let node = graph.nodes[cluster.portals[portal] as usize];
        let straight = (node.x - spot.x).hypot(node.y - spot.y);
        assert!(cost > straight + 40.0, "{cost} for {straight} straight");
        // Under the roof nobody reaches: the ground, however near the roof the height asked.
        let (_, _, height) =
            super::anchor_floor(&mut grids, &mut graph, &rules, cell(110, 92), 41.0)
                .ok_or("the ground")?;
        assert!(height.abs() < 0.01, "{height}");
        Ok(())
    }

    #[test]
    fn a_place_in_a_cave_stands_on_the_cave_floor() -> TestResult {
        // In the north-west cluster, a hill (rows and columns 96..160) whose top is 21 yards
        // up, with a cave in it (rows and columns 100..140) entered from the west (rows
        // 118..122), and a ramp up to the top from the east (columns 160..220). The rest of
        // the hill is rock, with no room under the top. Block (4, 4) is rows and columns
        // 128..160: its centre is in the rock, so its spot is on the top.
        let hill =
            |row: usize, column: usize| (96..160).contains(&row) && (96..160).contains(&column);
        let cave = |row: usize, column: usize| {
            ((100..140).contains(&row) && (100..140).contains(&column))
                || ((118..122).contains(&row) && (96..100).contains(&column))
        };
        let mut grids = Grids::new(|id| {
            (id == TILE).then(|| {
                TileGrid::from_fn(id, |row, column| {
                    if cave(row, column) {
                        Cell {
                            ceiling: 20.0,
                            ..Cell::ground(0.0)
                        }
                    } else if hill(row, column) {
                        Cell {
                            ceiling: 20.0,
                            ..Cell::ground(19.5)
                        }
                    } else if (96..160).contains(&row) && (160..220).contains(&column) {
                        Cell {
                            ceiling: (220 - column) as f32 / 3.0,
                            ..Cell::ground(0.0)
                        }
                    } else {
                        Cell::ground(0.0)
                    }
                })
            })
        });
        let rules = WalkRules::default();
        let mut graph = build(
            &mut grids,
            model::MapId(1),
            &[TILE],
            &rules,
            super::MAX_OPENING,
            super::MIN_PART,
            |_, _| {},
        );
        let cell = |row: u32, column: u32| {
            crate::grid::cell_centre(
                u32::from(TILE.x) * CELLS_PER_TILE as u32 + column,
                u32::from(TILE.y) * CELLS_PER_TILE as u32 + row,
            )
        };
        let (in_cave, on_top, outside) = (cell(134, 134), cell(150, 150), cell(30, 30));
        let (index, sample) = graph.locate(in_cave.0, in_cave.1).ok_or("on the graph")?;
        assert_eq!(graph.locate(on_top.0, on_top.1), Some((index, sample)));
        // An anchor on the top from before, which the place on the top no longer needs.
        super::anchor_floor(&mut grids, &mut graph, &rules, on_top, 21.0).ok_or("the top")?;
        let places = [in_cave, on_top, outside];
        let done = super::anchor_places(&mut grids, &mut graph, &rules, &places, None);
        assert_eq!(
            done,
            super::PlacesAnchored {
                checked: 3,
                anchored: 1,
                no_floor: 0
            }
        );
        // The place in the cave stands on the cave's floor, its own spot joined both ways; the
        // block's spot, on the top, is reached by the ramp.
        let cluster = &graph.clusters[&index];
        assert_eq!(cluster.anchors, vec![[in_cave.0, in_cave.1]]);
        let anchor = &cluster.samples[cluster
            .anchor_at(in_cave.0, in_cave.1, 64)
            .ok_or("anchor")?];
        assert!(
            (anchor.x - in_cave.0).abs() < 0.01 && (anchor.y - in_cave.1).abs() < 0.01,
            "{}, {}",
            anchor.x,
            anchor.y
        );
        let spot = &cluster.samples[sample];
        let portals = 0..cluster.portals.len();
        assert!(
            portals
                .clone()
                .all(|portal| anchor.to_portal(portal).is_some())
        );
        assert!(
            portals
                .clone()
                .all(|portal| anchor.from_portal(portal).is_some())
        );
        assert!(
            portals.clone().any(|portal| {
                let (Some(cave), Some(top)) =
                    (anchor.from_portal(portal), spot.from_portal(portal))
                else {
                    return false;
                };
                (cave - top).abs() > 20.0
            }),
            "the same costs as the top's"
        );
        // Looked at again, the same.
        let again = super::anchor_places(&mut grids, &mut graph, &rules, &places, None);
        assert_eq!(again, done);
        assert_eq!(graph.clusters[&index].anchors, vec![[in_cave.0, in_cave.1]]);
        Ok(())
    }

    #[test]
    fn a_teleport_spot_is_anchored_on_its_own_floor() -> TestResult {
        // In the north-west cluster: a mesa 30 yards up behind cliffs (rows 100..120, columns
        // 100..140), and a platform 20 yards over the ground (rows 200..220, the same columns).
        let mut grids = Grids::new(|id| {
            (id == TILE).then(|| {
                TileGrid::from_fn(id, |row, column| {
                    let across = (100..140).contains(&column);
                    if across && (100..120).contains(&row) {
                        Cell::ground(30.0)
                    } else if across && (200..220).contains(&row) {
                        Cell {
                            ceiling: 20.0,
                            ..Cell::ground(0.0)
                        }
                    } else {
                        Cell::ground(0.0)
                    }
                })
            })
        });
        let rules = WalkRules::default();
        let mut graph = build(
            &mut grids,
            model::MapId(1),
            &[TILE],
            &rules,
            super::MAX_OPENING,
            super::MIN_PART,
            |_, _| {},
        );
        let cell = |row: u32, column: u32| {
            crate::grid::cell_centre(
                u32::from(TILE.x) * CELLS_PER_TILE as u32 + column,
                u32::from(TILE.y) * CELLS_PER_TILE as u32 + row,
            )
        };
        // On the mesa: its top, though no walk gets there.
        let place = cell(110, 120);
        let (x, y, height) = super::anchor_standing(&mut grids, &mut graph, &rules, place)
            .ok_or("a floor to stand on")?;
        assert!((height - 30.0).abs() < 0.01, "{height}");
        assert!(
            (x - place.0).abs() < 0.01 && (y - place.1).abs() < 0.01,
            "{x}, {y}"
        );
        let (index, _) = graph.locate(place.0, place.1).ok_or("on the graph")?;
        let cluster = &graph.clusters[&index];
        assert_eq!(cluster.anchors, vec![[place.0, place.1]]);
        let spot = cluster
            .anchor_at(place.0, place.1, 64)
            .map(|sample| &cluster.samples[sample])
            .ok_or("the anchor's spot")?;
        assert!(spot.has_ground());
        assert!(
            (0..cluster.portals.len()).all(|portal| spot.from_portal(portal).is_none()),
            "nothing walks up"
        );
        // Under the platform or on it: two floors, so no anchor.
        let platform = cell(210, 120);
        assert_eq!(
            super::anchor_standing(&mut grids, &mut graph, &rules, platform),
            None
        );
        Ok(())
    }

    #[test]
    fn open_ground_goes_straight_and_fences_do_not() -> TestResult {
        // Rolling grass with a few trees (3 × 3 cells blocked), and in the east half a fence
        // (one cell wide, 100 long) down column 380.
        let mut grids = Grids::new(|id| {
            (id == TILE).then(|| {
                TileGrid::from_fn(id, |row, column| Cell {
                    hole: (row % 97 < 3 && column % 89 < 3)
                        || (column == 380 && (100..200).contains(&row)),
                    ..Cell::ground(
                        ((row as f32) / 20.0).sin() * 2.0 + ((column as f32) / 30.0).cos(),
                    )
                })
            })
        });
        let graph = build(
            &mut grids,
            model::MapId(1),
            &[TILE],
            &WalkRules::default(),
            super::MAX_OPENING,
            super::MIN_PART,
            |_, _| {},
        );
        let side = graph.clusters_per_side;
        let (west, east) = (30 * 2 * side + 30 * 2, 30 * 2 * side + 30 * 2 + 1);
        let open = &graph.clusters[&west];
        let ground = open.open.ok_or("the west cluster is open ground")?;
        // The hills: a little above flat, and the cost no less than the length.
        assert!((1.0..1.05).contains(&ground.length_factor()), "{ground:?}");
        assert!(ground.cost_factor() >= ground.length_factor(), "{ground:?}");
        // The fence's cluster is searched as before.
        assert!(graph.clusters[&east].open.is_none());
        // Ways across open ground are straight: times the factor, no shape.
        for from in &open.portals {
            for edge in graph.edge_range(*from) {
                let to = graph.edges[edge].to;
                if !open.portals.contains(&to) {
                    continue;
                }
                let (a, b) = (graph.nodes[*from as usize], graph.nodes[to as usize]);
                let straight = (a.x - b.x).hypot(a.y - b.y);
                let length = graph.edges[edge].length;
                assert!(
                    (length - straight * ground.length_factor()).abs() <= 0.25,
                    "{length} {straight}"
                );
                assert!(graph.shape(edge).is_empty());
            }
        }
        // Every spot reaches every portal, at the straight line times the cost factor.
        for spot in &open.samples {
            assert!(spot.has_ground());
            for (index, node) in open.portals.iter().enumerate() {
                let at = graph.nodes[*node as usize];
                let straight = (at.x - spot.x).hypot(at.y - spot.y);
                let cost = spot.to_portal(index).ok_or("reaches")?;
                assert!((cost - straight * ground.cost_factor()).abs() <= 0.25);
            }
        }
        // And it reads back the same, without storing what follows from the factors.
        let bytes = graph.encode();
        let back = model::navigation::NavGraph::decode(&bytes)?;
        assert_eq!(back.encode(), bytes);
        assert_eq!(back.edges.len(), graph.edges.len());
        assert_eq!(back.clusters[&west].open, Some(ground));
        Ok(())
    }

    #[test]
    fn portals_sit_on_openings_and_clusters_join_them() -> TestResult {
        assert_eq!(CELLS_PER_TILE as u32 / CLUSTER_CELLS, 2);
        let mut grids = walled();
        let graph = build(
            &mut grids,
            model::MapId(1),
            &[TILE],
            &WalkRules::default(),
            super::MAX_OPENING,
            super::MIN_PART,
            |_, _| {},
        );
        // Four clusters, each with portals on its two inner borders.
        assert_eq!(graph.clusters.len(), 4);
        for cluster in graph.clusters.values() {
            assert!(!cluster.portals.is_empty());
            assert_eq!(cluster.samples.len(), 64);
        }
        // Every node's edges lead to real nodes, and the CSR covers them all.
        assert_eq!(
            *graph.edge_start.last().ok_or("edges")? as usize,
            graph.edges.len()
        );
        assert!(
            graph
                .edges
                .iter()
                .all(|edge| (edge.to as usize) < graph.nodes.len())
        );
        // The east clusters are split by the wall: their samples fall in two parts.
        let side = graph.clusters_per_side;
        let east = &graph.clusters[&(30 * 2 * side + 30 * 2 + 1)];
        let mut parts: Vec<u16> = east.samples.iter().map(|sample| sample.component).collect();
        parts.sort_unstable();
        parts.dedup();
        assert!(parts.len() >= 2, "{parts:?}");
        // A sample reaches its cluster's portals at a cost no less than the straight line.
        let west = &graph.clusters[&(30 * 2 * side + 30 * 2)];
        for (sample, spot) in west.samples.iter().enumerate() {
            for (index, portal) in west.portals.iter().enumerate() {
                let node = graph.nodes[*portal as usize];
                let straight = (node.x - spot.x).hypot(node.y - spot.y);
                let cost = spot.to_portal(index).ok_or(format!("sample {sample}"))?;
                assert!(cost + 2.0 >= straight, "{cost} < {straight}");
            }
        }
        // Ways round the wall have shapes: the east clusters' edges between the wall's sides
        // turn at its opening.
        assert!(!graph.shape_points.is_empty());
        assert_eq!(graph.shape_start.len(), graph.edges.len() + 1);
        // And the bytes round-trip: edges to a quarter yard, shapes to a yard.
        let back = model::navigation::NavGraph::decode(&graph.encode())?;
        assert_eq!(back.edge_start, graph.edge_start);
        for (a, b) in back.edges.iter().zip(&graph.edges) {
            assert_eq!(a.to, b.to);
            assert!((a.cost - b.cost).abs() <= 0.125 && (a.length - b.length).abs() <= 0.125);
        }
        // A shape is its own, or (when the edge back is as long, with as many points) that
        // one's reversed.
        let near = |a: &[[f32; 2]], b: &[[f32; 2]]| {
            a.len() == b.len()
                && a.iter()
                    .zip(b)
                    .all(|(a, b)| (a[0] - b[0]).abs() < 1.1 && (a[1] - b[1]).abs() < 1.1)
        };
        for node in 0..graph.nodes.len() as u32 {
            for edge in graph.edge_range(node) {
                let target = graph.edges[edge].to;
                let reversed: Vec<[f32; 2]> = graph
                    .edge_range(target)
                    .find(|other| graph.edges[*other].to == node)
                    .map(|other| graph.shape(other).iter().rev().copied().collect())
                    .unwrap_or_default();
                let shape = back.shape(edge);
                assert!(
                    near(shape, graph.shape(edge)) || near(shape, &reversed),
                    "edge {edge}"
                );
            }
        }
        Ok(())
    }
}

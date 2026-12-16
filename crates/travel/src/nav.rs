//! Running over the navigation graph (`model::navigation`): the length of the way on foot
//! between two points, through the portals of the clusters they're in.

use std::cmp::Reverse;
use std::collections::BinaryHeap;
use std::collections::HashMap;
use std::rc::Rc;

use model::navigation::LINK_PACE;
use model::navigation::Landmarks;
use model::navigation::NavGraph;
use model::navigation::NavLink;
use model::navigation::SpotWay;
use model::position::yards;

/// Within the same connected part of one cluster, the way is taken as this much longer than
/// the straight line (rocks, slopes).
const WITHIN_CLUSTER: f32 = 1.1;

/// Ways through the graph's portals come out longer than the walk grid's straightened paths:
/// the way bends through the middle of each opening, and inside a cluster it moves in eight
/// directions. Measured over 37 pairs of NPC spawns on Kalimdor (`wgm terrain compare
/// --pairs`), the median was 1.15 times the walk grid's (quartiles 1.10 and 1.20); scaled
/// back by that. Not on open ground, whose ways are straight already. (verify) Again whenever
/// the graph's build changes.
const THROUGH_PORTALS: f32 = 1.0 / 1.15;

/// How often a straight line is checked for staying on open ground, in yards.
const OPEN_STEP: f32 = 8.0;

/// A way on foot: its length in yards at running speed, and the seconds spent riding on it
/// (elevators: the graph's links).
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Walk {
    pub length: f32,
    pub riding: f32,
}

impl Walk {
    /// What choosing between ways goes by: the riding as yards at running speed.
    fn cost(&self) -> f32 {
        self.length + self.riding * LINK_PACE
    }

    /// The way with `before` and `after` yards on foot added.
    fn between(self, before: f32, after: f32) -> Self {
        Self {
            length: before + self.length + after,
            ..self
        }
    }
}

/// The cheaper of two ways.
fn cheaper(a: Option<Walk>, b: Option<Walk>) -> Option<Walk> {
    match (a, b) {
        (Some(a), Some(b)) => Some(if a.cost() <= b.cost() { a } else { b }),
        (a, b) => a.or(b),
    }
}

/// A located point: its sample spot, and the straight distance from the point to it.
struct End {
    cluster: u32,
    sample: usize,
    offset: f32,
}

/// The sample spot a point uses: an anchor's, when the point is an anchor's place (a
/// zeppelin's tower top, standing on another surface than its block's spot); else its own
/// block's, unless that spot is cut off from the cluster's portals (or pruned off with them) or
/// one way from the rest of the graph, then the nearest spot in the cluster that isn't. One
/// way: it reaches a portal that leads back into a main part of the graph but no portal a main
/// part reaches leads to it, or the other way round. A roof or a rock top joins no portal at
/// all, a pit or a pocket under a floor (the Great Forge's, a canal's in Undercity) only
/// pruned ones; the spot over the Venture Co. mine is on a ledge only dropped onto, while
/// Fizsprocket stands in the mine below.
fn end(graph: &NavGraph, x: f32, y: f32) -> Option<End> {
    let key = (x.to_bits(), y.to_bits());
    if let Some(found) = graph.cache.0.borrow().ends.get(&key) {
        return found.map(|(cluster, sample, offset)| End {
            cluster,
            sample: sample as usize,
            offset,
        });
    }
    let found = find_end(graph, x, y);
    let kept = found
        .as_ref()
        .and_then(|end| Some((end.cluster, u32::try_from(end.sample).ok()?, end.offset)));
    graph.cache.0.borrow_mut().ends.insert(key, kept);
    found
}

/// [`end`], worked out.
fn find_end(graph: &NavGraph, x: f32, y: f32) -> Option<End> {
    let (cluster, sample) = graph.locate(x, y)?;
    let found = graph.clusters.get(&cluster)?;
    let distance = |spot: &model::navigation::NavSample| yards(spot.x - x, spot.y - y);
    let block = (graph.samples_per_side * graph.samples_per_side) as usize;
    // An anchor is kept in the cluster its spot is in: this one or one beside it.
    let size = graph.cluster_size;
    for (dx, dy) in [
        (0.0, 0.0),
        (-size, 0.0),
        (size, 0.0),
        (0.0, -size),
        (0.0, size),
        (-size, -size),
        (-size, size),
        (size, -size),
        (size, size),
    ] {
        let Some((index, _)) = graph.locate(x + dx, y + dy) else {
            continue;
        };
        let Some(near) = graph.clusters.get(&index) else {
            continue;
        };
        if let Some(anchor) = near.anchor_at(x, y, block) {
            return Some(End {
                cluster: index,
                sample: anchor,
                offset: distance(&near.samples[anchor]),
            });
        }
    }
    main_part(graph);
    let memo = graph.cache.0.borrow();
    let (reached, leaves) = memo.main.as_ref()?;
    // Joined to the cluster's portals at all (not a roof or a rock top on its own).
    let joined = |spot: &model::navigation::NavSample| {
        let count = found.portals.len();
        spot.has_ground()
            && (0..count).any(|index| spot.to_portal(index).is_some())
            && (0..count).any(|index| spot.from_portal(index).is_some())
    };
    // Cut off one way from the rest of the graph: it leads back into a main part but nothing
    // there reaches it (a ledge only dropped onto), or the other way round.
    let one_way = |spot: &model::navigation::NavSample| {
        let portal = |index: usize| found.portals[index] as usize;
        let count = found.portals.len();
        let leads =
            (0..count).any(|index| spot.to_portal(index).is_some() && leaves[portal(index)]);
        let comes =
            (0..count).any(|index| spot.from_portal(index).is_some() && reached[portal(index)]);
        leads != comes
    };
    let nearest = |fits: &dyn Fn(&model::navigation::NavSample) -> bool| {
        found
            .samples
            .iter()
            .take(block)
            .enumerate()
            .filter(|(_, spot)| fits(spot))
            .min_by(|a, b| distance(a.1).total_cmp(&distance(b.1)).then(a.0.cmp(&b.0)))
            .map(|(index, _)| index)
    };
    let own = found.samples.get(sample)?;
    // A spot pruning cut off (a pocket under a floor, a pit, a place of its own) leads
    // nowhere: like a spot joined to no portal, the nearest one that is stands in for it.
    // Beside it, on the same ground: not through a wall or up a cliff.
    let beside = || {
        nearest(&|spot| {
            joined(spot)
                && !one_way(spot)
                && spot.component == own.component
                && distance(spot) <= BESIDE
        })
        .unwrap_or(sample)
    };
    let sample = if found.portals.is_empty() {
        if !own.has_ground() {
            return None;
        }
        sample
    } else if !joined(own) {
        nearest(&|spot| joined(spot) && !one_way(spot))?
    } else if one_way(own) {
        beside()
    } else {
        sample
    };
    Some(End {
        cluster,
        sample,
        offset: distance(&found.samples[sample]),
    })
}

/// Where a point lands on the graph, for checking it: cluster, sample, its spot, and how many
/// of the cluster's portals the spot reaches and is reached from.
pub fn describe(graph: &NavGraph, x: f32, y: f32) -> String {
    let Some((cluster, sample)) = graph.locate(x, y) else {
        return "off the map".to_owned();
    };
    let Some(found) = graph.clusters.get(&cluster) else {
        return format!("cluster {cluster}: no ground");
    };
    let spot = &found.samples[sample];
    if !spot.has_ground() {
        return format!("cluster {cluster}, sample {sample}: no ground");
    }
    let count = found.portals.len();
    let out = (0..count)
        .filter(|index| spot.to_portal(*index).is_some())
        .count();
    let into = (0..count)
        .filter(|index| spot.from_portal(*index).is_some())
        .count();
    let island = (0..count)
        .find(|index| spot.to_portal(*index).is_some())
        .map(|index| island_of(graph, found.portals[index]));
    let size = island.map(|island| {
        (0..graph.nodes.len() as u32)
            .filter(|node| island_of(graph, *node) == island)
            .count()
    });
    let used = end(graph, x, y)
        .filter(|used| used.sample != sample)
        .map(|used| format!("; uses sample {} instead", used.sample))
        .unwrap_or_default();
    format!(
        "cluster {cluster}, sample {sample} at {:.1}, {:.1} (part {}): reaches {out} of {count} portals, reached from {into}, island {} of {} nodes{used}",
        spot.x,
        spot.y,
        spot.component,
        island.map_or("-".to_owned(), |island| island.to_string()),
        size.unwrap_or(0),
    )
}

/// The way on foot from one world point `(x, y)` to another (yards at running speed, and
/// seconds riding), or `None` when the graph doesn't cover both or has no way within `limit`
/// yards of cost. Through the locked doors `opened` only ([`NavGraph::opened`]: 0 for none).
pub fn length(
    graph: &NavGraph,
    from: (f32, f32),
    to: (f32, f32),
    limit: f32,
    opened: u32,
) -> Option<Walk> {
    let start = end(graph, from.0, from.1)?;
    let goal = end(graph, to.0, to.1)?;
    let through = spot_way(graph, &start, &goal, limit, opened)
        .map(|(spots, _)| spots.between(start.offset, goal.offset));
    cheaper(direct(graph, &start, &goal, from, to), through)
}

/// The way on foot, as [`length`], with the points it turns at: the portals it passes through,
/// none when it goes straight across. A ride's two ends are both turns, where it's boarded and
/// where it's left ([`ride`] tells them from a walk); so are a locked door's two sides.
pub fn way(
    graph: &NavGraph,
    from: (f32, f32),
    to: (f32, f32),
    limit: f32,
    opened: u32,
) -> Option<(Walk, Vec<(f32, f32)>)> {
    let start = end(graph, from.0, from.1)?;
    let goal = end(graph, to.0, to.1)?;
    let through = spot_way(graph, &start, &goal, limit, opened).map(|(spots, nodes)| {
        // Each turn, and whether it's a ride's end.
        let mut turns: Vec<((f32, f32), bool)> = Vec::new();
        for (index, node) in nodes.iter().enumerate() {
            let at = graph.nodes[*node as usize];
            let rides = |a: u32, b: u32| graph.links_from(a).iter().any(|link| link.to == b);
            let boards = nodes.get(index + 1).is_some_and(|next| rides(*node, *next));
            let leaves = index > 0 && rides(nodes[index - 1], *node);
            turns.push(((at.x, at.y), boards || leaves));
            // Along the edge to the next portal, as its way goes.
            if let Some(next) = nodes.get(index + 1) {
                let edge = graph
                    .edge_range(*node)
                    .find(|edge| graph.edges[*edge].to == *next);
                if let Some(edge) = edge {
                    turns.extend(graph.shape(edge).iter().map(|[x, y]| ((*x, *y), false)));
                }
            }
        }
        // A portal pair on a border is two points a yard apart: keep one of each. A ride's
        // ends stay, however close: the elevator's top and bottom can be right over each other.
        turns.dedup_by(|(a, ride_a), (b, ride_b)| {
            !*ride_a && !*ride_b && yards(a.0 - b.0, a.1 - b.1) < 3.0
        });
        let turns = turns.into_iter().map(|(at, _)| at).collect();
        (spots.between(start.offset, goal.offset), turns)
    });
    let direct = direct(graph, &start, &goal, from, to).map(|walk| (walk, Vec::new()));
    match (direct, through) {
        (Some(direct), Some(through)) if direct.0.cost() <= through.0.cost() => Some(direct),
        (direct, through) => through.or(direct),
    }
}

/// The link when one turn of a way ([`way`]) to the next is a ride (an elevator: boarded at
/// `from`, left at `to`) or through a locked door (its key's), not a walk.
pub fn ride(graph: &NavGraph, from: (f32, f32), to: (f32, f32)) -> Option<NavLink> {
    let at = |node: u32, (x, y): (f32, f32)| {
        let found = graph.nodes[node as usize];
        (found.x - x).abs() < 0.5 && (found.y - y).abs() < 0.5
    };
    graph
        .links
        .iter()
        .find(|link| at(link.from, from) && at(link.to, to))
        .copied()
}

/// In the same part of one cluster: straight across. Going by the sample spots would add the
/// way to them and back, a lot on a short trip.
fn direct(
    graph: &NavGraph,
    start: &End,
    goal: &End,
    from: (f32, f32),
    to: (f32, f32),
) -> Option<Walk> {
    let together = start.cluster == goal.cluster && {
        let samples = &graph.clusters[&start.cluster].samples;
        samples[start.sample].component == samples[goal.sample].component
    };
    let factor = graph.clusters[&start.cluster]
        .open
        .map_or(WITHIN_CLUSTER, |ground| ground.length_factor());
    together.then(|| Walk {
        length: yards(to.0 - from.0, to.1 - from.1) * factor,
        riding: 0.0,
    })
}

/// Work out ahead what a graph's searches set up on first use: which parts of it are joined,
/// its open ground's portals, and its landmarks (about a second a continent natively). The web
/// app's worker does it while the player fills in the form, so the first plan doesn't wait.
pub fn prepare(graph: &NavGraph) {
    main_part(graph);
    open_nodes(graph);
    if let Some(node) = graph.nodes.len().checked_sub(1) {
        island_of(graph, node as u32);
    }
    landmarks(graph);
}

/// The main part and open nodes, worked out once per graph.
fn open_nodes(graph: &NavGraph) {
    if graph.cache.0.borrow().open.is_none() {
        let open = graph.open_nodes();
        graph.cache.0.borrow_mut().open = Some(open);
    }
}

/// Whether the straight line between two points stays on open ground, and if so its length
/// there (the hills' factor along it).
fn open_line(graph: &NavGraph, from: (f32, f32), to: (f32, f32)) -> Option<f32> {
    let straight = yards(to.0 - from.0, to.1 - from.1);
    let steps = (straight / OPEN_STEP).ceil().max(1.0) as u32;
    let mut factors = 0.0;
    for step in 0..=steps {
        let t = step as f32 / steps as f32;
        let ground = graph.open_at(from.0 + (to.0 - from.0) * t, from.1 + (to.1 - from.1) * t)?;
        factors += ground.length_factor();
    }
    Some(straight * factors / (steps + 1) as f32)
}

/// A way through the portals, pulled straight across open ground: from each turn, on to the
/// farthest later one the straight line to which stays on open ground. `points` are the start
/// spot, the portals and the goal spot; `along` the length so far at each; `open` whether
/// each is on open ground. Returns the length and which points are still turns.
fn pull(graph: &NavGraph, points: &[(f32, f32)], along: &[f32], open: &[bool]) -> (f32, Vec<bool>) {
    let last = points.len() - 1;
    let mut kept = vec![false; points.len()];
    kept[0] = true;
    kept[last] = true;
    let mut length = 0.0;
    let mut at = 0;
    while at < last {
        let mut to = at + 1;
        let mut straight = None;
        if open[at] {
            let mut next = at + 1;
            while next <= last && open[next] {
                match open_line(graph, points[at], points[next]) {
                    Some(yards) => {
                        to = next;
                        straight = Some(yards);
                        next += 1;
                    }
                    None => break,
                }
            }
        }
        length += match straight {
            Some(yards) if to > at + 1 => yards.min(along[to] - along[at]),
            _ => along[to] - along[at],
        };
        kept[to] = true;
        at = to;
    }
    (length, kept)
}

/// The way between the two ends' sample spots, and the portals it turns at ([`search`]),
/// cached: a way found holds for any limit, none found only up to the limit searched. By the
/// doors opened too: a key may make another way the best.
fn spot_way(
    graph: &NavGraph,
    start: &End,
    goal: &End,
    limit: f32,
    opened: u32,
) -> Option<(Walk, Rc<[u32]>)> {
    // A cluster's anchors come after its block samples: the cluster in the high bits.
    let key = (
        (u64::from(start.cluster) << 32) | start.sample as u64,
        (u64::from(goal.cluster) << 32) | goal.sample as u64,
        opened,
    );
    match graph.cache.0.borrow().ways.get(&key) {
        Some(SpotWay::Found {
            length,
            riding,
            turns,
        }) => {
            let walk = Walk {
                length: *length,
                riding: *riding,
            };
            return Some((walk, turns.clone()));
        }
        Some(SpotWay::NoneWithin(searched)) if limit <= *searched => return None,
        _ => {}
    }
    let found = search(graph, start, goal, limit, opened)
        .map(|(walk, turns, _)| (walk, Rc::<[u32]>::from(turns)));
    let known = match &found {
        Some((walk, turns)) => SpotWay::Found {
            length: walk.length,
            riding: walk.riding,
            turns: turns.clone(),
        },
        None => SpotWay::NoneWithin(limit),
    };
    graph.cache.0.borrow_mut().ways.insert(key, known);
    found
}

/// A* over the portals: from the start spot's portals to the goal spot's, or straight across
/// when both spots are in the same part of one cluster, whichever costs less. Returns the
/// plain length of the cheapest way with the seconds it rides (links), and the portals it goes
/// through (none straight across). Locked doors' links only where `opened` has their keys:
/// the landmarks, worked out with every link, still never bound a way above its cost (with
/// fewer edges, ways only cost more).
fn search(
    graph: &NavGraph,
    start: &End,
    goal: &End,
    limit: f32,
    opened: u32,
) -> Option<(Walk, Vec<u32>, f32)> {
    let from_cluster = graph.clusters.get(&start.cluster)?;
    let to_cluster = graph.clusters.get(&goal.cluster)?;
    let from_spot = &from_cluster.samples[start.sample];
    let to_spot = &to_cluster.samples[goal.sample];
    let straight = yards(to_spot.x - from_spot.x, to_spot.y - from_spot.y);
    // (cost, length, riding, last portal) of the best way found so far.
    let mut best: Option<(f32, f32, f32, Option<u32>)> = None;
    if start.cluster == goal.cluster && from_spot.component == to_spot.component {
        let direct = straight * WITHIN_CLUSTER;
        best = Some((direct, direct, 0.0, None));
    }
    // On different islands of the graph there's no way through it: don't search.
    let island = |cluster: &model::navigation::NavCluster, reach: &dyn Fn(usize) -> bool| {
        cluster
            .portals
            .iter()
            .enumerate()
            .find(|(index, _)| reach(*index))
            .map(|(_, node)| island_of(graph, *node))
    };
    let from_island = island(from_cluster, &|index| from_spot.to_portal(index).is_some());
    let to_island = island(to_cluster, &|index| to_spot.from_portal(index).is_some());
    if from_island.is_none() || from_island != to_island {
        return best.map(|(cost, length, ..)| {
            (
                Walk {
                    length,
                    riding: 0.0,
                },
                Vec::new(),
                cost,
            )
        });
    }
    // The goal's portals, with the cost from each to the goal spot.
    let finish: HashMap<u32, f32> = to_cluster
        .portals
        .iter()
        .enumerate()
        .filter_map(|(index, node)| Some((*node, to_spot.from_portal(index)?)))
        .collect();
    // What is left from a node is at least the straight line to the goal spot, and, by each
    // landmark, the difference between the costs from it to the goal and to the node, and
    // between those from the node and from the goal to it: a way round a mountain range costs
    // the way round, which the straight line under it knows nothing of.
    let marks = landmarks(graph);
    let count = marks.nodes.len();
    let mut to_goal = vec![f32::INFINITY; count];
    let mut from_goal = vec![f32::INFINITY; count];
    for (index, node) in to_cluster.portals.iter().enumerate() {
        for landmark in 0..count {
            if let (Some(last), Some(cost)) =
                (to_spot.from_portal(index), marks.from(*node, landmark))
            {
                to_goal[landmark] = to_goal[landmark].min(cost + last);
            }
            if let (Some(first), Some(cost)) = (to_spot.to_portal(index), marks.to(*node, landmark))
            {
                from_goal[landmark] = from_goal[landmark].min(first + cost);
            }
        }
    }
    let estimate = |node: u32| {
        let at = graph.nodes[node as usize];
        let mut least = yards(at.x - to_spot.x, at.y - to_spot.y);
        for landmark in 0..count {
            if let Some(cost) = marks.from(node, landmark)
                && to_goal[landmark].is_finite()
            {
                least = least.max(to_goal[landmark] - cost - LANDMARK_SLACK);
            }
            if let Some(cost) = marks.to(node, landmark)
                && from_goal[landmark].is_finite()
            {
                least = least.max(cost - from_goal[landmark] - LANDMARK_SLACK);
            }
        }
        least
    };
    // Lengths through portals are scaled back (THROUGH_PORTALS), but not on open ground.
    open_nodes(graph);
    let memo = graph.cache.0.borrow();
    let open_node = memo.open.as_deref().unwrap_or(&[]);
    let is_open = |node: u32| open_node.get(node as usize).copied().unwrap_or(false);
    let scale = |open: bool| if open { 1.0 } else { THROUGH_PORTALS };
    let (from_open, to_open) = (from_cluster.open.is_some(), to_cluster.open.is_some());
    // Per node: cost, length and riding so far, and the node before it.
    let mut reached: HashMap<u32, (f32, f32, f32, Option<u32>)> = HashMap::new();
    let mut open = BinaryHeap::new();
    for (index, node) in from_cluster.portals.iter().enumerate() {
        let Some(cost) = from_spot.to_portal(index) else {
            continue;
        };
        if reached.get(node).is_none_or(|(known, ..)| cost < *known) {
            reached.insert(*node, (cost, cost * scale(from_open), 0.0, None));
            open.push(Reverse(((cost + estimate(*node)).to_bits(), *node)));
        }
    }
    while let Some(Reverse((bits, node))) = open.pop() {
        let priority = f32::from_bits(bits);
        if best.is_some_and(|(cost, ..)| priority >= cost) || priority > limit {
            break;
        }
        let (cost, length, riding, _) = reached[&node];
        if priority > cost + estimate(node) + 1e-3 {
            continue;
        }
        if let Some(last) = finish.get(&node) {
            let total = cost + last;
            if best.is_none_or(|(known, ..)| total < known) {
                best = Some((total, length + last * scale(to_open), riding, Some(node)));
            }
        }
        let rides = graph.links_from(node);
        for edge in graph.edges_of(node) {
            if graph.locked(node, edge, opened) {
                continue;
            }
            let straight_way = is_open(node) && is_open(edge.to);
            // A link's edge has no length (a walk between two portals always has some).
            let ride = if edge.length == 0.0 {
                rides
                    .iter()
                    .find(|link| link.to == edge.to)
                    .map_or(0.0, |link| link.seconds)
            } else {
                0.0
            };
            let (new_cost, new_length) =
                (cost + edge.cost, length + edge.length * scale(straight_way));
            if reached
                .get(&edge.to)
                .is_none_or(|(known, ..)| new_cost < *known)
            {
                reached.insert(edge.to, (new_cost, new_length, riding + ride, Some(node)));
                open.push(Reverse(((new_cost + estimate(edge.to)).to_bits(), edge.to)));
            }
        }
    }
    let (cost, length, riding, last) = best?;
    let mut nodes = Vec::new();
    let mut at = last;
    while let Some(node) = at {
        nodes.push(node);
        at = reached.get(&node).and_then(|(.., before)| *before);
    }
    nodes.reverse();
    if nodes.is_empty() {
        return Some((Walk { length, riding }, nodes, cost));
    }
    // Pulled straight across open ground.
    let spot = |sample: &model::navigation::NavSample| (sample.x, sample.y);
    let mut points = vec![spot(from_spot)];
    let mut along = vec![0.0];
    let mut open_points = vec![from_open];
    for node in &nodes {
        let at = graph.nodes[*node as usize];
        points.push((at.x, at.y));
        along.push(reached[node].1);
        open_points.push(is_open(*node));
    }
    points.push(spot(to_spot));
    along.push(length);
    open_points.push(to_open);
    let (pulled, kept) = pull(graph, &points, &along, &open_points);
    let turns = nodes
        .iter()
        .zip(&kept[1..])
        .filter(|(_, kept)| **kept)
        .map(|(node, _)| *node)
        .collect();
    Some((
        Walk {
            length: pulled,
            riding,
        },
        turns,
        cost,
    ))
}

/// The cost of the cheapest way between two points' sample spots (yards with the players'
/// preferences, what searches go by), searched afresh: for checking searches against each other.
/// Without keys: locked doors stay shut.
pub fn way_cost(graph: &NavGraph, from: (f32, f32), to: (f32, f32)) -> Option<f32> {
    let start = end(graph, from.0, from.1)?;
    let goal = end(graph, to.0, to.1)?;
    search(graph, &start, &goal, f32::INFINITY, 0).map(|(.., cost)| cost)
}

/// What can be walked to from some points (entries: a start, a dock, a flight master) over
/// one graph, its rides included, and what leads back to one of them. See [`reach`].
pub struct Reach {
    /// The entries' spots: their cluster and the part of it they're in.
    entries: Vec<(u32, u16)>,
    /// Per node: an entry's way reaches it.
    into: Vec<bool>,
    /// Per node: a way leads from it to an entry.
    back: Vec<bool>,
}

/// Which of the graph's nodes can be walked to from the `entries` (world points `(x, y)`) and
/// which lead back to one of them, each point standing on its spot as a route's ends do.
/// Only the walls `opened` lets through ([`NavGraph::opened`]) are gone through: with 0,
/// locked doors and Timbermaw Hold's tunnels stay shut.
pub fn reach(graph: &NavGraph, entries: &[(f32, f32)], opened: u32) -> Reach {
    let ends: Vec<End> = entries
        .iter()
        .filter_map(|(x, y)| end(graph, *x, *y))
        .collect();
    let count = graph.nodes.len();
    let (mut into, mut back) = (vec![false; count], vec![false; count]);
    let (mut forward, mut backward) = (Vec::new(), Vec::new());
    for at in &ends {
        let cluster = &graph.clusters[&at.cluster];
        let spot = &cluster.samples[at.sample];
        for (index, node) in cluster.portals.iter().enumerate() {
            if spot.to_portal(index).is_some() && !into[*node as usize] {
                into[*node as usize] = true;
                forward.push(*node);
            }
            if spot.from_portal(index).is_some() && !back[*node as usize] {
                back[*node as usize] = true;
                backward.push(*node);
            }
        }
    }
    while let Some(node) = forward.pop() {
        for edge in graph.edges_of(node) {
            if !into[edge.to as usize] && !graph.locked(node, edge, opened) {
                into[edge.to as usize] = true;
                forward.push(edge.to);
            }
        }
    }
    let mut incoming: Vec<Vec<u32>> = vec![Vec::new(); count];
    for node in 0..count as u32 {
        for edge in graph.edges_of(node) {
            if !graph.locked(node, edge, opened) {
                incoming[edge.to as usize].push(node);
            }
        }
    }
    while let Some(node) = backward.pop() {
        for from in &incoming[node as usize] {
            if !back[*from as usize] {
                back[*from as usize] = true;
                backward.push(*from);
            }
        }
    }
    let entries = ends
        .iter()
        .map(|at| {
            let spot = &graph.clusters[&at.cluster].samples[at.sample];
            (at.cluster, spot.component)
        })
        .collect();
    Reach {
        entries,
        into,
        back,
    }
}

impl Reach {
    /// Whether a world point can be walked to from an entry, and whether a way leads from it
    /// back to one: through its spot's portals, or straight within an entry's part of a
    /// cluster.
    pub fn of(&self, graph: &NavGraph, x: f32, y: f32) -> (bool, bool) {
        let Some(at) = end(graph, x, y) else {
            return (false, false);
        };
        let cluster = &graph.clusters[&at.cluster];
        let spot = &cluster.samples[at.sample];
        if self.entries.contains(&(at.cluster, spot.component)) {
            return (true, true);
        }
        let portals = || cluster.portals.iter().enumerate();
        let into = portals()
            .any(|(index, node)| spot.from_portal(index).is_some() && self.into[*node as usize]);
        let back = portals()
            .any(|(index, node)| spot.to_portal(index).is_some() && self.back[*node as usize]);
        (into, back)
    }
}

/// How far from a point a spot beside it may stand in for its own, cut off one way.
const BESIDE: f32 = 80.0;

/// Works out, once per graph, which nodes a main part of the graph reaches and which reach
/// one (`NavMemo::main`, see [`NavGraph::main_reach`]).
fn main_part(graph: &NavGraph) {
    if graph.cache.0.borrow().main.is_some() {
        return;
    }
    let flags = graph.main_reach();
    graph.cache.0.borrow_mut().main = Some(flags);
}

/// The island a node is on: nodes joined by edges either way share one. Worked out once per
/// graph (union-find) and kept in its cache.
fn island_of(graph: &NavGraph, node: u32) -> u32 {
    if let Some(islands) = &graph.cache.0.borrow().islands {
        return islands[node as usize];
    }
    let mut parent: Vec<u32> = (0..graph.nodes.len() as u32).collect();
    fn root(parent: &mut [u32], mut node: u32) -> u32 {
        while parent[node as usize] != node {
            let up = parent[parent[node as usize] as usize];
            parent[node as usize] = up;
            node = up;
        }
        node
    }
    for from in 0..graph.nodes.len() as u32 {
        for edge in graph.edges_of(from) {
            let (a, b) = (root(&mut parent, from), root(&mut parent, edge.to));
            if a != b {
                parent[a.max(b) as usize] = a.min(b);
            }
        }
    }
    let islands: Vec<u32> = (0..graph.nodes.len() as u32)
        .map(|node| root(&mut parent, node))
        .collect();
    let found = islands[node as usize];
    graph.cache.0.borrow_mut().islands = Some(islands);
    found
}

/// Landmarks per graph: each takes two searches over the whole graph to set up (about a
/// second for a continent), and gives the estimate one more bound per node searched.
const LANDMARKS: usize = 8;

/// Yards taken off a landmark's bound: stored costs are rounded to whole yards, and a portal's
/// costs to and from a spot are worked out apart from its edges (quarter yards each).
const LANDMARK_SLACK: f32 = 2.0;

/// The graph's landmarks ([`Landmarks`]), worked out on first use and kept in its cache.
fn landmarks(graph: &NavGraph) -> Rc<Landmarks> {
    if let Some(found) = &graph.cache.0.borrow().landmarks {
        return found.clone();
    }
    let built = Rc::new(build_landmarks(graph));
    graph.cache.0.borrow_mut().landmarks = Some(built.clone());
    built
}

/// Up to [`LANDMARKS`] nodes of the graph's largest island, each as far by the graph as can be
/// from those before (the first, from the island's first node), with the cost from each to
/// every node and back. Far apart, they bound ways in every direction: a way round a mountain
/// is at least the difference of its ends' costs from a landmark beyond it.
fn build_landmarks(graph: &NavGraph) -> Landmarks {
    let count = graph.nodes.len();
    if count == 0 {
        return Landmarks::default();
    }
    island_of(graph, 0);
    let islands = graph.cache.0.borrow().islands.clone().unwrap_or_default();
    let mut sizes: HashMap<u32, usize> = HashMap::new();
    for island in &islands {
        *sizes.entry(*island).or_default() += 1;
    }
    let Some(main) = sizes
        .iter()
        .max_by(|a, b| a.1.cmp(b.1).then(b.0.cmp(a.0)))
        .map(|(island, _)| *island)
    else {
        return Landmarks::default();
    };
    // The edges reversed, as lists by node: for the costs from every node to a landmark.
    let mut into_start = vec![0usize; count + 1];
    for edge in &graph.edges {
        into_start[edge.to as usize + 1] += 1;
    }
    for index in 1..into_start.len() {
        into_start[index] += into_start[index - 1];
    }
    let mut into = vec![(0u32, 0.0f32); graph.edges.len()];
    let mut fill = into_start.clone();
    for from in 0..count as u32 {
        for edge in graph.edges_of(from) {
            into[fill[edge.to as usize]] = (from, edge.cost);
            fill[edge.to as usize] += 1;
        }
    }
    let forward = |start: u32| {
        costs(count, start, &|node, visit| {
            for edge in graph.edges_of(node) {
                visit(edge.to, edge.cost);
            }
        })
    };
    let backward = |start: u32| {
        costs(count, start, &|node, visit| {
            for &(from, cost) in &into[into_start[node as usize]..into_start[node as usize + 1]] {
                visit(from, cost);
            }
        })
    };
    // The farthest node of the island by `nearest` (the least cost from any landmark yet).
    let farthest = |nearest: &[f32], taken: &[u32]| {
        (0..count as u32)
            .filter(|node| islands[*node as usize] == main && !taken.contains(node))
            .filter(|node| nearest[*node as usize].is_finite())
            .max_by(|a, b| {
                nearest[*a as usize]
                    .total_cmp(&nearest[*b as usize])
                    .then(b.cmp(a))
            })
            .filter(|node| nearest[*node as usize] > 0.0)
    };
    let mut nodes = Vec::new();
    let mut tables: Vec<(Vec<f32>, Vec<f32>)> = Vec::new();
    // The first from the island's first node that walks anywhere (a dead end leads nowhere).
    let mut next = (0..count as u32)
        .filter(|node| islands[*node as usize] == main)
        .take(64)
        .find_map(|seed| farthest(&forward(seed), &nodes));
    let mut nearest = vec![f32::INFINITY; count];
    while let Some(landmark) = next {
        let (from, to) = (forward(landmark), backward(landmark));
        for (least, cost) in nearest.iter_mut().zip(&from) {
            *least = least.min(*cost);
        }
        nodes.push(landmark);
        tables.push((from, to));
        if nodes.len() == LANDMARKS {
            break;
        }
        next = farthest(&nearest, &nodes);
    }
    let stored = |cost: f32| {
        if cost.is_finite() && cost.round() < f32::from(Landmarks::UNKNOWN) {
            cost.round() as u16
        } else {
            Landmarks::UNKNOWN
        }
    };
    let mut from = Vec::with_capacity(count * nodes.len());
    let mut to = Vec::with_capacity(count * nodes.len());
    for node in 0..count {
        for (forward, backward) in &tables {
            from.push(stored(forward[node]));
            to.push(stored(backward[node]));
        }
    }
    Landmarks { nodes, from, to }
}

/// Calls back with each neighbour of a node and the cost to it.
type Neighbours<'a> = dyn Fn(u32, &mut dyn FnMut(u32, f32)) + 'a;

/// The least cost from `start` to every node (infinite where there is no way), by Dijkstra
/// over `edges`.
fn costs(count: usize, start: u32, edges: &Neighbours<'_>) -> Vec<f32> {
    let mut cost = vec![f32::INFINITY; count];
    let mut open = BinaryHeap::new();
    cost[start as usize] = 0.0;
    open.push(Reverse((0.0f32.to_bits(), start)));
    while let Some(Reverse((bits, node))) = open.pop() {
        let at = f32::from_bits(bits);
        if at > cost[node as usize] {
            continue;
        }
        edges(node, &mut |next, step| {
            let through = at + step;
            if through < cost[next as usize] {
                cost[next as usize] = through;
                open.push(Reverse((through.to_bits(), next)));
            }
        });
    }
    cost
}

#[cfg(test)]
pub(crate) mod tests {
    use std::rc::Rc;

    use model::ItemId;
    use model::MapId;
    use model::Pass;
    use model::navigation::HALF_MAP;
    use model::navigation::Landmarks;
    use model::navigation::NavCluster;
    use model::navigation::NavEdge;
    use model::navigation::NavGraph;
    use model::navigation::NavLink;
    use model::navigation::NavNode;
    use model::navigation::NavSample;
    use testresult::TestResult;

    use super::length;
    use super::way;

    /// Two clusters of 100 yards side by side (columns 0 and 1), 2 × 2 samples each. A wall
    /// runs down the middle of cluster 0: its west samples are a different part, reaching the
    /// portal on the east edge only by going round, 150 yards.
    pub(crate) fn graph() -> NavGraph {
        graph_scaled(1.0)
    }

    /// [`graph`] with every distance and cost times `scale`: 30 makes its clusters 3000 yards.
    pub(crate) fn graph_scaled(scale: f32) -> NavGraph {
        let spot = |row: usize, column: usize, cluster: f32| {
            (
                HALF_MAP - (25.0 + 50.0 * row as f32) * scale,
                HALF_MAP - (cluster * 100.0 + 25.0 + 50.0 * column as f32) * scale,
            )
        };
        let mut clusters = std::collections::BTreeMap::new();
        let west: Vec<NavSample> = (0..4)
            .map(|index| {
                let (row, column) = (index / 2, index % 2);
                let (x, y) = spot(row, column, 0.0);
                let (part, cost) = if column == 0 { (0, 150.0) } else { (1, 30.0) };
                let cost = cost * scale;
                NavSample::new(x, y, part, &[Some(cost)], &[Some(cost)])
            })
            .collect();
        clusters.insert(
            0,
            NavCluster {
                portals: vec![0],
                samples: west,
                anchors: Vec::new(),
                open: None,
            },
        );
        let east: Vec<NavSample> = (0..4)
            .map(|index| {
                let (row, column) = (index / 2, index % 2);
                let (x, y) = spot(row, column, 1.0);
                NavSample::new(x, y, 0, &[Some(30.0 * scale)], &[Some(30.0 * scale)])
            })
            .collect();
        clusters.insert(
            1,
            NavCluster {
                portals: vec![1],
                samples: east,
                anchors: Vec::new(),
                open: None,
            },
        );
        NavGraph {
            map: MapId(1),
            cluster_size: 100.0 * scale,
            clusters_per_side: 4,
            samples_per_side: 2,
            nodes: vec![
                NavNode {
                    x: HALF_MAP - 50.0 * scale,
                    y: HALF_MAP - 99.0 * scale,
                    z: 0.0,
                },
                NavNode {
                    x: HALF_MAP - 50.0 * scale,
                    y: HALF_MAP - 101.0 * scale,
                    z: 0.0,
                },
            ],
            edge_start: vec![0, 1, 2],
            edges: vec![
                NavEdge {
                    to: 1,
                    cost: 2.0 * scale,
                    length: 2.0 * scale,
                },
                NavEdge {
                    to: 0,
                    cost: 2.0 * scale,
                    length: 2.0 * scale,
                },
            ],
            clusters,
            shape_start: Vec::new(),
            shape_points: Vec::new(),
            links: Vec::new(),
            blocking: Vec::new(),
            cache: Default::default(),
        }
    }

    fn at(south: f32, east: f32) -> (f32, f32) {
        (HALF_MAP - south, HALF_MAP - east)
    }

    #[test]
    fn a_spot_on_a_ledge_uses_the_ground_beside_it() -> TestResult {
        // The east cluster gets a second portal, on its east edge, that nothing reaches; its
        // north-west spot is reached only from there, a ledge only dropped onto from outside.
        let mut graph = graph();
        graph.nodes.push(NavNode {
            x: HALF_MAP - 50.0,
            y: HALF_MAP - 199.0,
            z: 0.0,
        });
        graph.edge_start.push(2);
        let east = graph.clusters.get_mut(&1).ok_or("east")?;
        east.portals.push(2);
        for (index, sample) in east.samples.iter_mut().enumerate() {
            let from = if index == 0 {
                [None, Some(40.0)]
            } else {
                [Some(30.0), Some(40.0)]
            };
            *sample = NavSample::new(sample.x, sample.y, 0, &[Some(30.0), Some(40.0)], &from);
        }
        // To the ledge spot's block: by the spot beside it (50 yards on), not "no way".
        let found = yards(&graph, at(25.0, 75.0), at(25.0, 125.0));
        assert!(
            found.is_some_and(|yards| (yards - (62.0 * super::THROUGH_PORTALS + 50.0)).abs() < 1.0),
            "{found:?}"
        );
        Ok(())
    }

    #[test]
    fn open_ground_is_crossed_in_a_straight_line() -> TestResult {
        // Both clusters open ground: the way from the west one's north-west spot to the east
        // one's south-east spot is the straight line, not by the portal in the border's middle.
        let mut graph = graph();
        for cluster in graph.clusters.values_mut() {
            cluster.open = Some(model::navigation::OpenGround::new(1.0, 1.0));
            for sample in &mut cluster.samples {
                sample.component = 0;
            }
        }
        graph.fill_open();
        let (from, to) = (at(25.0, 25.0), at(75.0, 175.0));
        let found = yards(&graph, from, to).ok_or("a way")?;
        let straight = 50.0f32.hypot(150.0);
        assert!((found - straight).abs() < 0.5, "{found} against {straight}");
        let (_, turns) = super::way(&graph, from, to, 10_000.0, 0).ok_or("a way")?;
        assert!(turns.is_empty(), "{turns:?}");
        // With only the east cluster open, the west one's way to its portal is scaled back
        // as before (THROUGH_PORTALS), the step across too, and the east part is straight.
        let mut half = graph.clone();
        half.cache = Default::default();
        half.clusters.get_mut(&0).ok_or("west")?.open = None;
        let found = yards(&half, from, to).ok_or("a way")?;
        let west = 25.0f32.hypot(74.0);
        let east = 25.0f32.hypot(74.0);
        let expected = (west + 2.0) * super::THROUGH_PORTALS + east;
        assert!((found - expected).abs() < 0.5, "{found} against {expected}");
        let (_, turns) = super::way(&half, from, to, 10_000.0, 0).ok_or("a way")?;
        assert_eq!(turns.len(), 1, "{turns:?}");
        Ok(())
    }

    #[test]
    fn pruning_keeps_the_answers_and_cut_off_spots_give_way() -> TestResult {
        // The ledge graph again: node 2 nothing reaches, so pruning drops it, and the ledge
        // spot it alone reached is cut off.
        let mut graph = graph();
        graph.nodes.push(NavNode {
            x: HALF_MAP - 50.0,
            y: HALF_MAP - 199.0,
            z: 0.0,
        });
        graph.edge_start.push(2);
        let east = graph.clusters.get_mut(&1).ok_or("east")?;
        east.portals.push(2);
        for (index, sample) in east.samples.iter_mut().enumerate() {
            let from = if index == 0 {
                [None, Some(40.0)]
            } else {
                [Some(30.0), Some(40.0)]
            };
            *sample = NavSample::new(sample.x, sample.y, 0, &[Some(30.0), Some(40.0)], &from);
        }
        // A place of its own in the west cluster: a spot reached only through node 2 too.
        let west = graph.clusters.get_mut(&0).ok_or("west")?;
        west.portals.push(2);
        for (index, sample) in west.samples.iter_mut().enumerate() {
            let (to, from) = if index == 0 {
                ([None, Some(40.0)], [None, Some(40.0)])
            } else {
                ([Some(30.0), None], [Some(30.0), None])
            };
            *sample = NavSample::new(sample.x, sample.y, u16::from(index == 0), &to, &from);
        }
        let queries = [
            (at(25.0, 75.0), at(25.0, 125.0)),
            (at(25.0, 125.0), at(25.0, 25.0)),
            (at(75.0, 75.0), at(75.0, 175.0)),
        ];
        let before: Vec<Option<f32>> = queries
            .iter()
            .map(|(from, to)| yards(&graph, *from, *to))
            .collect();
        let pruned = graph.prune();
        assert_eq!((pruned.nodes, pruned.spots), (1, 2), "{pruned:?}");
        assert!(graph.clusters[&1].samples[0].cut_off());
        assert!(graph.clusters[&0].samples[0].cut_off());
        let after: Vec<Option<f32>> = queries
            .iter()
            .map(|(from, to)| yards(&graph, *from, *to))
            .collect();
        // The ways that were are the same.
        assert_eq!((after[0], after[2]), (before[0], before[2]));
        // The place of its own had none: its spot led only to node 2. Cut off now, it gives
        // way to the nearest spot joined to the rest, in the same cluster, as a spot joined to
        // no portal does: a point in a pit or a pocket under a floor goes from the floor
        // beside it.
        assert_eq!(before[1], None);
        assert!(after[1].is_some(), "{after:?}");
        // And it reads back the same.
        let back = NavGraph::decode(&graph.encode())?;
        assert!(back.clusters[&1].samples[0].cut_off());
        assert_eq!(back.nodes.len(), 2);
        Ok(())
    }

    #[test]
    fn an_anchored_place_uses_its_own_spot() -> TestResult {
        // A place in cluster 0's east part, as its block goes, whose own surface is the west
        // part's (a platform over the ground there): reached the long way round.
        let mut graph = graph();
        let place = at(30.0, 70.0);
        let spot = NavSample::new(place.0 - 5.0, place.1, 0, &[Some(150.0)], &[Some(150.0)]);
        graph
            .clusters
            .get_mut(&0)
            .ok_or("west")?
            .set_anchor(place.0, place.1, spot, 4);
        let found = yards(&graph, at(25.0, 125.0), place);
        assert!(
            found.is_some_and(|yards| (yards - (182.0 * super::THROUGH_PORTALS + 5.0)).abs() < 1.0),
            "{found:?}"
        );
        // A few yards from the place: its block's spot, on the ground, as before.
        let beside = at(30.0, 66.0);
        let found = yards(&graph, at(25.0, 125.0), beside);
        let offset = (beside.0 - at(25.0, 75.0).0).hypot(beside.1 - at(25.0, 75.0).1);
        assert!(
            found.is_some_and(
                |yards| (yards - (62.0 * super::THROUGH_PORTALS + offset)).abs() < 1.0
            ),
            "{found:?}"
        );
        Ok(())
    }

    /// The way's length in yards, or none.
    fn yards(graph: &NavGraph, from: (f32, f32), to: (f32, f32)) -> Option<f32> {
        length(graph, from, to, 10_000.0, 0).map(|walk| walk.length)
    }

    /// [`graph`] with a place of its own in the west cluster (its north-west spot, joined only
    /// to node 2), and an elevator from node 2 to the east portal, node 0: 20 seconds riding.
    pub(crate) fn with_elevator() -> TestResult<NavGraph> {
        let mut graph = graph();
        graph.nodes.push(NavNode {
            x: HALF_MAP - 50.0,
            y: HALF_MAP - 90.0,
            z: 40.0,
        });
        let link = NavLink {
            from: 2,
            to: 0,
            seconds: 20.0,
            pass: None,
        };
        let back = NavLink {
            from: 0,
            to: 2,
            seconds: 20.0,
            pass: None,
        };
        // Node 0's edges: to 1, then the ride up; node 1's; node 2's: the ride down.
        graph.edges = vec![graph.edges[0], back.edge(), graph.edges[1], link.edge()];
        graph.edge_start = vec![0, 2, 3, 4];
        graph.links = vec![back, link];
        let west = graph.clusters.get_mut(&0).ok_or("west")?;
        west.portals.push(2);
        for (index, sample) in west.samples.iter_mut().enumerate() {
            let (to, from) = if index == 0 {
                ([None, Some(40.0)], [None, Some(40.0)])
            } else {
                ([Some(30.0), None], [Some(30.0), None])
            };
            *sample = NavSample::new(sample.x, sample.y, u16::from(index == 0), &to, &from);
        }
        Ok(graph)
    }

    #[test]
    fn reach_finds_what_a_start_can_walk_to_and_back_from() -> TestResult {
        let graph = with_elevator()?;
        let place = at(25.0, 25.0);
        // From the east cluster: the place is reached by the elevator, both ways.
        let from_east = super::reach(&graph, &[at(25.0, 125.0)], 0);
        assert_eq!(from_east.of(&graph, place.0, place.1), (true, true));
        assert_eq!(
            from_east.of(&graph, 25.0, 25.0),
            (false, false),
            "off the graph"
        );
        // Without the elevator, the place is cut off: neither way.
        let mut walled = graph.clone();
        walled.cache = Default::default();
        walled.links.clear();
        walled.edges = vec![walled.edges[0], walled.edges[2]];
        walled.edge_start = vec![0, 1, 2, 2];
        let from_east = super::reach(&walled, &[at(25.0, 125.0)], 0);
        assert_eq!(from_east.of(&walled, place.0, place.1), (false, false));
        assert_eq!(
            from_east.of(&walled, at(75.0, 75.0).0, at(75.0, 75.0).1),
            (true, true)
        );
        // An entry on the place itself reaches its own part straight.
        let from_place = super::reach(&walled, &[place], 0);
        assert_eq!(from_place.of(&walled, place.0 + 1.0, place.1), (true, true));
        Ok(())
    }

    #[test]
    fn a_locked_door_is_gone_through_only_with_its_key() -> TestResult {
        // The elevator up to the place of its own is a locked door instead.
        let mut graph = with_elevator()?;
        let key = ItemId(5396);
        for link in &mut graph.links {
            link.pass = Some(Pass::Key(key));
        }
        let (place, east) = (at(25.0, 25.0), at(25.0, 125.0));
        let opened = graph.opened(|pass| pass == Pass::Key(key));
        // With the key first: the way found isn't kept for those without.
        let through = length(&graph, place, east, 10_000.0, opened).ok_or("through")?;
        assert_eq!(through.riding, 20.0);
        assert!(length(&graph, east, place, 10_000.0, opened).is_some());
        assert_eq!(length(&graph, place, east, 10_000.0, 0), None);
        assert_eq!(length(&graph, east, place, 10_000.0, 0), None);
        assert_eq!(super::way_cost(&graph, place, east), None);
        let (_, turns) = super::way(&graph, place, east, 10_000.0, opened).ok_or("a way")?;
        let door = turns
            .windows(2)
            .find_map(|pair| super::ride(&graph, pair[0], pair[1]))
            .ok_or("the door")?;
        assert_eq!(door.pass, Some(Pass::Key(key)));
        // Nor do reach checks count on keys.
        let from_east = super::reach(&graph, &[east], 0);
        assert_eq!(from_east.of(&graph, place.0, place.1), (false, false));
        Ok(())
    }

    #[test]
    fn a_ride_is_two_turns_marked_as_a_ride() -> TestResult {
        let mut graph = with_elevator()?;
        let (bottom, top) = (
            (HALF_MAP - 50.0, HALF_MAP - 90.0),
            (HALF_MAP - 50.0, HALF_MAP - 99.0),
        );
        let (_, turns) =
            super::way(&graph, at(25.0, 25.0), at(25.0, 125.0), 10_000.0, 0).ok_or("a way")?;
        let boards = turns
            .iter()
            .position(|turn| *turn == bottom)
            .ok_or("boards")?;
        assert_eq!(turns.get(boards + 1), Some(&top), "{turns:?}");
        let seconds = |from, to| super::ride(&graph, from, to).map(|link| link.seconds);
        assert_eq!(seconds(bottom, top), Some(20.0));
        assert_eq!(seconds(top, bottom), Some(20.0));
        assert_eq!(super::ride(&graph, top, at(25.0, 125.0)), None);
        // Ends right over each other (a yard apart) both stay turns.
        graph.nodes[2].y = HALF_MAP - 98.0;
        graph.cache = Default::default();
        let near = (HALF_MAP - 50.0, HALF_MAP - 98.0);
        let (_, turns) =
            super::way(&graph, at(25.0, 25.0), at(25.0, 125.0), 10_000.0, 0).ok_or("a way")?;
        let boards = turns
            .iter()
            .position(|turn| *turn == near)
            .ok_or("boards")?;
        assert_eq!(turns.get(boards + 1), Some(&top), "{turns:?}");
        Ok(())
    }

    #[test]
    fn an_elevator_joins_what_the_terrain_does_not() -> TestResult {
        let graph = with_elevator()?;
        // From the place to the east cluster: 40 to the elevator, the ride, 2 across and 30
        // on, scaled back as ways through portals are.
        let found = length(&graph, at(25.0, 25.0), at(25.0, 125.0), 10_000.0, 0).ok_or("a way")?;
        assert!((found.riding - 20.0).abs() < 1e-3, "{found:?}");
        let expected = 72.0 * super::THROUGH_PORTALS;
        assert!((found.length - expected).abs() < 0.5, "{found:?}");
        // And back, the same.
        let back = length(&graph, at(25.0, 125.0), at(25.0, 25.0), 10_000.0, 0).ok_or("back")?;
        assert!((back.riding - 20.0).abs() < 1e-3, "{back:?}");
        // The ride's ends are turns of the way.
        let (_, turns) =
            super::way(&graph, at(25.0, 25.0), at(25.0, 125.0), 10_000.0, 0).ok_or("a way")?;
        assert!(
            turns.contains(&(HALF_MAP - 50.0, HALF_MAP - 90.0)),
            "{turns:?}"
        );
        // Without the ride, no way there.
        let mut walled = graph.clone();
        walled.cache = Default::default();
        walled.links.clear();
        walled.edges = vec![walled.edges[0], walled.edges[2]];
        walled.edge_start = vec![0, 1, 2, 2];
        assert_eq!(yards(&walled, at(25.0, 25.0), at(25.0, 125.0)), None);
        // Read back, the same.
        let read = NavGraph::decode(&graph.encode())?;
        assert_eq!(read.links, graph.links);
        let again = length(&read, at(25.0, 25.0), at(25.0, 125.0), 10_000.0, 0).ok_or("a way")?;
        assert!((again.riding - 20.0).abs() < 1e-3, "{again:?}");
        Ok(())
    }

    #[test]
    fn crosses_clusters_through_portals() -> TestResult {
        let graph = graph();
        // From cluster 0's east part to cluster 1: 30 to the portal, 2 across, 30 on.
        let found = yards(&graph, at(25.0, 75.0), at(25.0, 125.0));
        assert!(
            found.is_some_and(|yards| (yards - 62.0 * super::THROUGH_PORTALS).abs() < 0.5),
            "{found:?}"
        );
        // From the west part it's the long way round.
        let found = yards(&graph, at(25.0, 25.0), at(25.0, 125.0));
        assert!(
            found.is_some_and(|yards| (yards - 182.0 * super::THROUGH_PORTALS).abs() < 0.5),
            "{found:?}"
        );
        // Within one part of a cluster: nearly straight.
        let found = yards(&graph, at(25.0, 125.0), at(75.0, 175.0));
        let straight = 50.0f32.hypot(50.0);
        assert!(
            found.is_some_and(|yards| (yards - straight * 1.1).abs() < 0.5),
            "{found:?}"
        );
        // A short trip in one part of a cluster is straight, not by the sample spots.
        let found = yards(&graph, at(10.0, 110.0), at(12.0, 112.0));
        let straight = 2.0f32.hypot(2.0) * 1.1;
        assert!(
            found.is_some_and(|yards| (yards - straight).abs() < 0.01),
            "{found:?}"
        );
        // The way round goes through both portals; they're 2 yards apart, so one is kept.
        let (_, turns) = super::way(&graph, at(25.0, 25.0), at(25.0, 125.0), 10_000.0, 0)
            .ok_or("a way round")?;
        assert_eq!(turns.len(), 1);
        // Straight across has no turns.
        let (_, turns) = super::way(&graph, at(25.0, 125.0), at(75.0, 175.0), 10_000.0, 0)
            .ok_or("straight across")?;
        assert!(turns.is_empty());
        // Off the graph: no answer.
        assert_eq!(yards(&graph, at(25.0, 25.0), at(25.0, 325.0)), None);
        // A limit below the way's cost: no answer either.
        let fresh = super::tests::graph();
        assert_eq!(
            length(&fresh, at(25.0, 25.0), at(25.0, 125.0), 100.0, 0),
            None
        );
        // Asked again, the answer comes from the cache.
        assert!(!graph.cache.0.borrow().ways.is_empty());
        // None within a low limit is no answer for a higher one.
        assert!(length(&fresh, at(25.0, 25.0), at(25.0, 125.0), 10_000.0, 0).is_some());
        Ok(())
    }

    /// The test graphs: plain, with an elevator, and 30 times over.
    fn graphs() -> TestResult<Vec<NavGraph>> {
        Ok(vec![graph(), with_elevator()?, graph_scaled(30.0)])
    }

    #[test]
    fn landmarks_never_bound_a_way_above_its_cost() -> TestResult {
        for graph in graphs()? {
            let marks = super::landmarks(&graph);
            assert!(!marks.nodes.is_empty());
            let count = graph.nodes.len() as u32;
            for a in 0..count {
                let truth = super::costs(graph.nodes.len(), a, &|node, visit| {
                    for edge in graph.edges_of(node) {
                        visit(edge.to, edge.cost);
                    }
                });
                for b in 0..count {
                    let real = truth[b as usize];
                    for landmark in 0..marks.nodes.len() {
                        // From the landmark: to b at most to a, then a to b.
                        if let (Some(to_a), Some(to_b)) =
                            (marks.from(a, landmark), marks.from(b, landmark))
                        {
                            assert!(to_b - to_a - 1.0 <= real, "{a} to {b}: {to_b} - {to_a}");
                        }
                        // To the landmark: from a at most a to b, then b on to it.
                        if let (Some(from_a), Some(from_b)) =
                            (marks.to(a, landmark), marks.to(b, landmark))
                        {
                            assert!(from_a - from_b - 1.0 <= real, "{a} to {b}");
                        }
                    }
                }
            }
        }
        Ok(())
    }

    #[test]
    fn landmarks_find_the_same_ways() -> TestResult {
        for graph in graphs()? {
            // Without landmarks: an empty set, so the straight line alone estimates.
            let mut plain = graph.clone();
            plain.cache = Default::default();
            plain.cache.0.borrow_mut().landmarks = Some(Rc::new(Landmarks::default()));
            let scale = graph.cluster_size / 100.0;
            let points: Vec<(f32, f32)> = [(25.0, 25.0), (25.0, 75.0), (75.0, 25.0), (75.0, 125.0)]
                .into_iter()
                .map(|(south, east)| at(south * scale, east * scale))
                .collect();
            for from in &points {
                for to in &points {
                    let ways = |graph: &NavGraph| {
                        way(graph, *from, *to, f32::INFINITY, 0)
                            .map(|(walk, turns)| (walk.length, walk.riding, turns))
                    };
                    assert_eq!(ways(&graph), ways(&plain), "{from:?} to {to:?}");
                }
            }
        }
        Ok(())
    }
}

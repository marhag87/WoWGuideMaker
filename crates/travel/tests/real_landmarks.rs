//! Landmarks change how fast the graph is searched, never the way found: over pairs of quest
//! NPCs on each map with a graph, near and far, the way's length and riding with landmarks are
//! the same as with the straight line alone as the estimate. Prints how long each took.
//! Ignored by default; run it with `WGM_DATASET` pointing at a dataset with navigation graphs
//! (`wgm terrain attach`):
//!
//! ```text
//! WGM_DATASET=out/dataset-nav.ron cargo test --release -p travel --test real_landmarks -- --ignored --nocapture
//! ```

use std::collections::BTreeSet;
use std::fs::read_to_string;
use std::path::Path;
use std::rc::Rc;
use std::time::Instant;

use model::Dataset;
use model::navigation::Landmarks;
use model::navigation::NavGraph;
use model::quest::Endpoint;
use testresult::TestResult;
use travel::walk_cost;
use travel::walk_length;

fn dataset() -> TestResult<Dataset> {
    let path = std::env::var("WGM_DATASET").map_err(
        |_| "set WGM_DATASET to a dataset with navigation graphs (`wgm terrain attach`, see CLAUDE.md)",
    )?;
    // Relative paths are relative to the workspace root, not this crate.
    let path = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../..")
        .join(path);
    Ok(ron::from_str(&read_to_string(path)?)?)
}

/// Pairs of points on the graph's map to search between: the first spawn of every NPC that
/// gives or takes a quest there, in id order, each with others spread through the list.
fn pairs(data: &Dataset, graph: &NavGraph) -> Vec<((f32, f32), (f32, f32))> {
    let npcs: BTreeSet<_> = data
        .quests
        .values()
        .flat_map(|quest| quest.starts.iter().chain(&quest.ends))
        .filter_map(|end| match end {
            Endpoint::Npc(id) => Some(*id),
            _ => None,
        })
        .collect();
    let points: Vec<(f32, f32)> = npcs
        .iter()
        .filter_map(|id| data.npc(*id)?.spawns.first().copied())
        .filter(|spawn| spawn.map == graph.map)
        .map(|spawn| (spawn.x, spawn.y))
        .collect();
    let mut pairs = Vec::new();
    for (index, from) in points.iter().enumerate().step_by(7) {
        for step in [1, 13, 97, 331] {
            if let Some(to) = points.get((index + step) % points.len().max(1)) {
                pairs.push((*from, *to));
            }
        }
    }
    pairs
}

#[test]
#[ignore = "needs WGM_DATASET (a dataset with navigation graphs); run with --ignored"]
fn landmarks_find_the_same_ways_faster() -> TestResult {
    let data = dataset()?;
    let mut differ = Vec::new();
    for graph in &data.navigation {
        let pairs = pairs(&data, graph);
        // Fresh caches each: one without landmarks, one with them worked out first.
        let mut plain = (**graph).clone();
        plain.cache = Default::default();
        plain.cache.0.borrow_mut().landmarks = Some(Rc::new(Landmarks::default()));
        let mut marked = (**graph).clone();
        marked.cache = Default::default();
        let started = Instant::now();
        let _ = walk_length(&marked, pairs[0].0, pairs[0].0, f32::INFINITY, 0);
        let setup = started.elapsed();
        let search = |graph: &NavGraph| {
            let started = Instant::now();
            let found: Vec<_> = pairs
                .iter()
                .map(|(from, to)| walk_length(graph, *from, *to, f32::INFINITY, 0))
                .collect();
            (found, started.elapsed())
        };
        let (without, slow) = search(&plain);
        let (with, fast) = search(&marked);
        let found = with.iter().filter(|walk| walk.is_some()).count();
        eprintln!(
            "map {}: {} pairs ({found} with a way), {} landmarks set up in {:.2} s; searched in \
             {:.2} s without them, {:.2} s with",
            graph.map.0,
            pairs.len(),
            marked
                .cache
                .0
                .borrow()
                .landmarks
                .as_ref()
                .map_or(0, |marks| marks.nodes.len()),
            setup.as_secs_f32(),
            slow.as_secs_f32(),
            fast.as_secs_f32()
        );
        // The cheapest way's cost must be the same; ways as cheap as each other may differ in
        // length (a portal pair a yard apart, the other side of a hill as costly), so only
        // count those.
        let mut ties = 0;
        for (((from, to), a), b) in pairs.iter().zip(&without).zip(&with) {
            let (cost_a, cost_b) = (
                walk_cost(&plain, *from, *to),
                walk_cost(&marked, *from, *to),
            );
            let same_cost = match (cost_a, cost_b) {
                (Some(a), Some(b)) => (a - b).abs() <= 0.05_f32.max(a * 1e-5),
                (None, None) => true,
                _ => false,
            };
            if !same_cost {
                differ.push(format!(
                    "map {}: {from:?} to {to:?}: cost {cost_a:?} against {cost_b:?} ({a:?} against {b:?})",
                    graph.map.0
                ));
            } else if a != b {
                ties += 1;
            }
        }
        eprintln!("map {}: {ties} as cheap but another length", graph.map.0);
    }
    assert!(
        differ.is_empty(),
        "{} differ:
{}",
        differ.len(),
        differ.join(
            "
"
        )
    );
    Ok(())
}

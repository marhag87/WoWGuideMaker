//! Every quest giver and ender outside instances can be walked to from a race's start, by way of
//! boats, zeppelins and flight paths where needed, and a way leads back from it. Checks the
//! navigation graphs: a giver nothing reaches is a hole in them (a floor or an elevator
//! missing, a border crossing lost). Ignored by default; run it with `WGM_DATASET` pointing at
//! a dataset with navigation graphs (`wgm terrain attach`):
//!
//! ```text
//! WGM_DATASET=out/dataset-nav.ron cargo test --release -p travel --test real_reach -- --ignored --nocapture
//! ```

use std::collections::BTreeMap;
use std::collections::BTreeSet;
use std::fs::read_to_string;
use std::path::Path;

use model::Dataset;
use model::MapId;
use model::Pass;
use model::Position;
use model::quest::Endpoint;
use model::starts::STARTS;
use testresult::TestResult;
use travel::Reach;
use travel::walk_reach;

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

/// Where a character can get on foot from a start, per map with a graph: the starts, then
/// every transport's arrival and flight path's end whose departure is reached, again until
/// nothing is added. Factions aside: a place counts when anyone can get there, through
/// Timbermaw Hold's tunnels too (anyone can earn the standing); locked doors stay shut, so a
/// place behind one needs another way in.
fn reach_from_starts(data: &Dataset) -> BTreeMap<MapId, Reach> {
    let mut entries: BTreeMap<MapId, BTreeSet<(u32, u32)>> = BTreeMap::new();
    let key = |position: &Position| (position.x.to_bits(), position.y.to_bits());
    for (_, _, start) in &STARTS {
        entries.entry(start.map).or_default().insert(key(start));
    }
    loop {
        let reaches: BTreeMap<MapId, Reach> = data
            .navigation
            .iter()
            .map(|graph| {
                let points: Vec<(f32, f32)> = entries
                    .get(&graph.map)
                    .into_iter()
                    .flatten()
                    .map(|(x, y)| (f32::from_bits(*x), f32::from_bits(*y)))
                    .collect();
                let standings = graph.opened(|pass| matches!(pass, Pass::Standing(..)));
                (graph.map, walk_reach(graph, &points, standings))
            })
            .collect();
        let reached = |position: &Position| {
            data.navigation
                .iter()
                .find(|graph| graph.map == position.map)
                .is_some_and(|graph| reaches[&graph.map].of(graph, position.x, position.y).0)
        };
        let mut arrivals: Vec<Position> = data
            .transports
            .iter()
            .filter(|transport| reached(&transport.from))
            .map(|transport| transport.to)
            .collect();
        for path in &data.taxi_paths {
            if let (Some(from), Some(to)) = (
                data.taxi_nodes.get(&path.from),
                data.taxi_nodes.get(&path.to),
            ) && reached(&from.position)
            {
                arrivals.push(to.position);
            }
        }
        let mut added = false;
        for arrival in arrivals {
            added |= entries
                .entry(arrival.map)
                .or_default()
                .insert(key(&arrival));
        }
        if !added {
            return reaches;
        }
    }
}

#[test]
#[ignore = "needs WGM_DATASET (a real dataset with navigation graphs); run with --ignored"]
fn quest_givers_are_reachable_from_a_start() -> TestResult {
    let data = dataset()?;
    if data.navigation.is_empty() {
        return Err("the dataset has no navigation graphs (`wgm terrain attach`)".into());
    }
    let reaches = reach_from_starts(&data);
    // Every NPC and object that starts or ends a quest, with the quests.
    let mut givers: BTreeMap<Endpoint, Vec<String>> = BTreeMap::new();
    for quest in data.quests.values() {
        for endpoint in quest.starts.iter().chain(&quest.ends) {
            if matches!(endpoint, Endpoint::Npc(_) | Endpoint::Object(_)) {
                givers
                    .entry(*endpoint)
                    .or_default()
                    .push(format!("{} ({})", quest.name, quest.id.0));
            }
        }
    }
    // Who stands inside a dungeon no plan runs (Hyjal Summit's Jereman) is at its entrance in the
    // data: listed when it can't be reached, but no guide goes there.
    let never_run = |giver: &Endpoint| {
        let inside = |dungeon: &&model::Dungeon| match giver {
            Endpoint::Npc(id) => dungeon.npcs.contains(id),
            Endpoint::Object(id) => dungeon.objects.contains(id),
            Endpoint::Item(_) => false,
        };
        let mut dungeons = data.dungeons.values().filter(inside).peekable();
        dungeons.peek().is_some() && dungeons.all(|dungeon| dungeon.run.is_none())
    };
    let (mut checked, mut elsewhere) = (0, 0);
    let mut inside = Vec::new();
    let mut misses: BTreeMap<String, Vec<String>> = BTreeMap::new();
    for (giver, quests) in &givers {
        let (name, spawns) = match giver {
            Endpoint::Npc(id) => match data.npcs.get(id) {
                Some(npc) => (format!("{} (NPC {})", npc.name, id.0), &npc.spawns),
                None => continue,
            },
            Endpoint::Object(id) => match data.objects.get(id) {
                Some(object) => (format!("{} (object {})", object.name, id.0), &object.spawns),
                None => continue,
            },
            Endpoint::Item(_) => continue,
        };
        // Spawns on maps with a graph: not in instances.
        let placed: Vec<(&Position, (bool, bool))> = spawns
            .iter()
            .filter_map(|spawn| {
                let graph = data
                    .navigation
                    .iter()
                    .find(|graph| graph.map == spawn.map)?;
                Some((spawn, reaches[&spawn.map].of(graph, spawn.x, spawn.y)))
            })
            .collect();
        if placed.is_empty() {
            elsewhere += 1;
            continue;
        }
        checked += 1;
        if placed.iter().any(|(_, (into, back))| *into && *back) {
            continue;
        }
        let (spawn, (into, _)) = placed[0];
        let place = match data.zone_at(spawn) {
            Some((zone, x, y)) => format!("{} {x:.1}, {y:.1}", zone.name),
            None => format!("map {} {:.1}, {:.1}", spawn.map.0, spawn.x, spawn.y),
        };
        let why = if into {
            "reached, no way back"
        } else {
            "not reached"
        };
        let zone = data.zone_at(spawn).map_or_else(
            || format!("map {}", spawn.map.0),
            |(zone, ..)| zone.name.clone(),
        );
        let more = if quests.len() > 1 {
            format!(" and {} more", quests.len() - 1)
        } else {
            String::new()
        };
        let line = format!(
            "{name} at {place} ({} spawns): {why}; {}{more}",
            placed.len(),
            quests[0]
        );
        if never_run(giver) {
            inside.push(line);
        } else {
            misses.entry(zone).or_default().push(line);
        }
    }
    let missed: usize = misses.values().map(Vec::len).sum();
    println!(
        "{checked} quest givers and enders on the graphs' maps ({elsewhere} only elsewhere, in instances); {missed} not reachable both ways from a start:"
    );
    for (zone, lines) in &misses {
        println!("{zone} ({}):", lines.len());
        for line in lines {
            println!("  {line}");
        }
    }
    println!(
        "inside dungeons no plan runs, not counted: {}",
        inside.len()
    );
    for line in &inside {
        println!("  {line}");
    }
    assert_eq!(
        missed, 0,
        "quest givers not reachable from a start (listed above)"
    );
    Ok(())
}

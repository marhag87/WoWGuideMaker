//! Replays the hand-written reference routes in `routes/` against a real dataset and checks
//! the predictions are plausible. Ignored by default; run it with `WGM_DATASET` pointing at a
//! dataset from `wgm import --out`:
//!
//! ```text
//! WGM_DATASET=out/dataset.ron cargo test -p sim --test real_route -- --ignored
//! ```

use std::fs::read_to_string;
use std::path::Path;

use model::Dataset;
use sim::RouteFile;
use sim::Simulator;
use sim::TimeModel;
use sim::World;
use testresult::TestResult;

fn dataset() -> TestResult<Dataset> {
    let path = std::env::var("WGM_DATASET")
        .map_err(|_| "set WGM_DATASET to a dataset from `wgm import --out` (see CLAUDE.md)")?;
    // Relative paths are relative to the workspace root, not this crate.
    let path = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../..")
        .join(path);
    Ok(ron::from_str(&read_to_string(path)?)?)
}

fn route(name: &str) -> TestResult<RouteFile> {
    let path = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../routes")
        .join(name);
    Ok(ron::from_str(&read_to_string(path)?)?)
}

#[test]
#[ignore = "needs WGM_DATASET (a real dataset); run with --ignored"]
fn northshire_is_plausible() -> TestResult {
    let data = dataset()?;
    let route = route("northshire-human-warrior.ron")?;
    let world = World::new(&data);
    let simulator = Simulator::new(&world, route.settings.clone(), TimeModel::default());
    let (state, reports) = simulator
        .run(&route.steps)
        .map_err(|(index, error)| format!("step {}: {error}", index + 1))?;

    // Players typically reach Goldshire at level 5 to 6 after 25 to 45 minutes.
    let minutes = state.time / 60.0;
    eprintln!("Northshire: {minutes:.1} min, level {}", state.main().level);
    assert!((15.0..60.0).contains(&minutes), "{minutes:.1} minutes");
    assert!(
        (5..=6).contains(&state.main().level),
        "level {}",
        state.main().level
    );
    assert_eq!(state.main().completed.len(), 13);
    assert!(
        reports.iter().all(|report| report.seconds < 15.0 * 60.0),
        "no single step takes 15 minutes"
    );
    Ok(())
}

/// Hardened Tortoise Shells drop from Sparkleshell Tortoises (30-31), Borers (32-33) and
/// Snappers (34-35) alike: a level 30 pair gets them from the tortoises, not the snappers (the
/// player, at 30: "I'm being told to kill mobs in a camp that has 34-35 when I'm 30").
#[test]
#[ignore = "needs WGM_DATASET (a real dataset); run with --ignored"]
fn shells_are_farmed_from_mobs_near_the_level() -> TestResult {
    use model::Class;
    use model::Endpoint;
    use model::QuestId;
    use model::Race;
    use sim::Member;
    use sim::Members;
    use sim::Settings;
    use sim::Step;
    use travel::FlightAccess;

    let data = dataset()?;
    let shells = QuestId(1105);
    let giver = data
        .quest(shells)
        .and_then(|quest| {
            quest.starts.iter().find_map(|start| match start {
                Endpoint::Npc(npc) => data.npc(*npc),
                _ => None,
            })
        })
        .ok_or("Hardened Shells has no giver")?;
    let member = |class| Member {
        race: Race::Undead,
        class,
        flights: FlightAccess::All,
        start_level: 30,
        rested: 0,
    };
    let settings = Settings {
        members: Members::new(vec![member(Class::Paladin), member(Class::Mage)])?,
        start: giver.spawns[0],
        dungeon_runs: Default::default(),
        auction_house: Default::default(),
    };
    let world = World::new(&data);
    let simulator = Simulator::new(&world, settings, TimeModel::default());
    let (_, reports) = simulator
        .run(&[Step::Accept(shells), Step::Complete(shells)])
        .map_err(|(index, error)| format!("step {}: {error}", index + 1))?;
    let hunted: Vec<(String, u8)> = reports[1]
        .hunted
        .iter()
        .filter_map(|(npc, _)| data.npc(*npc))
        .map(|npc| (npc.name.clone(), npc.level.max))
        .collect();
    eprintln!("hunted: {hunted:?}");
    assert!(!hunted.is_empty());
    assert!(
        hunted.iter().all(|(_, level)| *level <= 32),
        "nothing above yellow: {hunted:?}"
    );
    Ok(())
}

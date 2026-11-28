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

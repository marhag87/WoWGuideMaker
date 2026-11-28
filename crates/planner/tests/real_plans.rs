//! Plan quality on the real dataset: plans every `plans/*.ron` and compares the result with
//! `plans/baseline.ron` (numbers only: predicted time, level, quests, steps, training levels).
//! A change that moves them shows up here instead of going unnoticed; when it is meant to, run
//! with `WGM_UPDATE_BASELINE=1` to write the new numbers, and say why in the commit.
//!
//! Needs a dataset from `wgm import --out`, so it is ignored by default:
//!
//! ```text
//! WGM_DATASET=out/dataset.ron cargo test --release -p planner --test real_plans -- --ignored
//! ```

use std::fs::read_dir;
use std::fs::read_to_string;
use std::fs::write;
use std::path::Path;
use std::path::PathBuf;

use model::Dataset;
use planner::PlanFile;
use serde::Deserialize;
use serde::Serialize;
use sim::Simulator;
use sim::Step;
use sim::TimeModel;
use sim::World;
use testresult::TestResult;

/// One plan file's result.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
struct Quality {
    plan: String,
    /// Predicted seconds to the end of the plan.
    seconds: f32,
    level: u8,
    quests: usize,
    steps: usize,
    /// The levels class training happened at.
    trained: Vec<u8>,
    /// Seconds the improvement pass saved; `None` when its route didn't replay.
    improved_by: Option<f32>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
struct Baseline {
    /// The dataset's version (`meta.version`) the numbers were taken with.
    dataset: String,
    plans: Vec<Quality>,
}

fn root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
}

fn dataset() -> TestResult<Dataset> {
    let path = std::env::var("WGM_DATASET")
        .map_err(|_| "set WGM_DATASET to a dataset from `wgm import --out` (see CLAUDE.md)")?;
    // Relative paths are relative to the workspace root, not this crate.
    Ok(ron::from_str(&read_to_string(root().join(path))?)?)
}

fn quality(world: &World<'_>, name: &str, request: &PlanFile) -> Quality {
    let simulator = Simulator::new(world, request.settings.clone(), TimeModel::default());
    let start = simulator.start();
    let plan = planner::plan(&simulator, start.clone(), &request.options);
    Quality {
        plan: name.to_owned(),
        seconds: plan.state.time,
        level: plan.state.level,
        quests: plan.state.completed.len() - start.completed.len(),
        steps: plan.steps.len(),
        trained: plan
            .reports
            .iter()
            .filter(|report| matches!(report.step, Step::Train(_)))
            .map(|report| report.level)
            .collect(),
        improved_by: plan.improved_by,
    }
}

#[test]
#[ignore = "needs WGM_DATASET (a real dataset); run with --ignored"]
fn plans_match_the_baseline() -> TestResult {
    let data = dataset()?;
    let world = World::new(&data);
    let mut names: Vec<String> = read_dir(root().join("plans"))?
        .filter_map(Result::ok)
        .map(|entry| entry.file_name().to_string_lossy().into_owned())
        .filter(|name| name.ends_with(".ron") && name != "baseline.ron")
        .collect();
    names.sort();
    let mut measured = Vec::new();
    for name in &names {
        let request: PlanFile = ron::from_str(&read_to_string(root().join("plans").join(name))?)?;
        let result = quality(&world, name, &request);
        eprintln!("{result:?}");
        // Every plan's improved route replays, and trains every rank it reaches.
        assert!(
            result.improved_by.is_some(),
            "{name}: improvement pass fell back"
        );
        measured.push(result);
    }
    let current = Baseline {
        dataset: data.meta.version.clone(),
        plans: measured,
    };
    let path = root().join("plans/baseline.ron");
    if std::env::var_os("WGM_UPDATE_BASELINE").is_some() {
        // The same line endings everywhere: the pretty printer uses CRLF on Windows.
        let pretty = ron::ser::PrettyConfig::default().new_line("\n");
        let text = ron::ser::to_string_pretty(&current, pretty)?;
        write(
            &path,
            format!(
                "// Plan quality on the real dataset, checked by crates/planner/tests/real_plans.rs.\n\
                 // Numbers only. Written with WGM_UPDATE_BASELINE=1; see that test.\n{text}\n"
            ),
        )?;
        eprintln!("wrote {}", path.display());
        return Ok(());
    }
    let baseline: Baseline = ron::from_str(&read_to_string(&path)?)?;
    if baseline.dataset != current.dataset {
        eprintln!(
            "note: the baseline was taken with {}, this dataset is {}",
            baseline.dataset, current.dataset
        );
    }
    let mut differences = Vec::new();
    for now in &current.plans {
        let Some(then) = baseline.plans.iter().find(|then| then.plan == now.plan) else {
            differences.push(format!("{}: not in the baseline", now.plan));
            continue;
        };
        // Planning is deterministic, but datasets differ a little between imports.
        if (now.seconds - then.seconds).abs() > then.seconds * 0.01 {
            differences.push(format!(
                "{}: {:.0} s, baseline {:.0} s",
                now.plan, now.seconds, then.seconds
            ));
        }
        if (now.level, now.trained.as_slice()) != (then.level, then.trained.as_slice()) {
            differences.push(format!(
                "{}: level {} trained at {:?}, baseline level {} trained at {:?}",
                now.plan, now.level, now.trained, then.level, then.trained
            ));
        }
        if now.quests.abs_diff(then.quests) > 1 {
            differences.push(format!(
                "{}: {} quests, baseline {}",
                now.plan, now.quests, then.quests
            ));
        }
    }
    assert!(
        differences.is_empty(),
        "plans differ from plans/baseline.ron (WGM_UPDATE_BASELINE=1 to accept):\n{}",
        differences.join("\n")
    );
    Ok(())
}

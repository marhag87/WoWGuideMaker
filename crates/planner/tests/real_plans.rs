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
//!
//! With a dataset that has navigation graphs (`wgm terrain attach`), `plans_never_run_straight`
//! checks that no plan runs in a straight line where a graph is ("There should never be
//! straight paths, if there is I would consider it a bug"):
//!
//! ```text
//! WGM_DATASET=out/dataset-nav.ron cargo test --release -p planner --test real_plans plans_never_run_straight -- --ignored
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
    /// Seconds the improvement pass saved; `None` when its route didn't replay. A split
    /// group's: together.
    improved_by: Option<f32>,
    /// A split group's meeting: the level, and whose place.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    meeting: Option<(u8, usize)>,
    /// Runs in a straight line where the map has a navigation graph, described: none wanted.
    #[serde(skip)]
    straight: Vec<String>,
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

/// Plan a plan file, starting fresh or where the plans it names in `after` end (next to it in
/// `plans/`). For a group: the lowest level, the main's quests, everyone's training.
fn quality(world: &World<'_>, name: &str, request: &PlanFile) -> TestResult<Quality> {
    if let Some(split) = &request.split {
        return journey_quality(world, name, request, split);
    }
    let simulator = Simulator::new(world, request.settings.clone(), TimeModel::default());
    let start = planner::start_state(world, &TimeModel::default(), request, &mut |file| {
        let text = read_to_string(root().join("plans").join(file)).map_err(|e| e.to_string())?;
        ron::from_str(&text).map_err(|e| e.to_string())
    })?;
    let plan = planner::plan(&simulator, start.clone(), &request.options);
    Ok(Quality {
        plan: name.to_owned(),
        seconds: plan.state.time,
        level: plan
            .state
            .members
            .iter()
            .map(|character| character.level)
            .min()
            .unwrap_or(1),
        quests: plan.state.main().completed.len() - start.main().completed.len(),
        steps: plan.steps.len(),
        trained: trained(&plan.reports),
        improved_by: plan.improved_by,
        meeting: None,
        straight: straight(&plan.reports),
    })
}

/// A plan's straight runs (`StepReport::straight`), described.
fn straight(reports: &[sim::StepReport]) -> Vec<String> {
    reports
        .iter()
        .enumerate()
        .flat_map(|(index, report)| {
            report.straight.iter().map(move |(from, to)| {
                format!(
                    "step {} ({:?}): ({:.0}, {:.0}) to ({:.0}, {:.0}), {:.0} yards",
                    index + 1,
                    report.step,
                    from.x,
                    from.y,
                    to.x,
                    to.y,
                    from.distance(to).unwrap_or_default()
                )
            })
        })
        .collect()
}

/// The levels class training happened at, for whoever took part, alone too.
fn trained(reports: &[sim::StepReport]) -> Vec<u8> {
    reports
        .iter()
        .filter(|report| matches!(report.step.inner(), Step::Train(_)))
        .flat_map(|report| {
            report
                .members
                .iter()
                .filter(|member| member.took_part)
                .map(|member| member.level)
        })
        .collect()
}

/// A split group's journey: everyone alone, one after the other, then together. Quests are the
/// main's, alone and together; training everyone's, alone first.
fn journey_quality(
    world: &World<'_>,
    name: &str,
    request: &PlanFile,
    split: &planner::journey::Split,
) -> TestResult<Quality> {
    let journey = planner::journey::plan_journey(
        world,
        &TimeModel::default(),
        &request.settings,
        split,
        &request.options,
        &mut |_| {},
    )?;
    let (_, together) = &journey.together;
    Ok(Quality {
        plan: name.to_owned(),
        seconds: journey.seconds(),
        level: together
            .state
            .members
            .iter()
            .map(|character| character.level)
            .min()
            .unwrap_or(1),
        quests: together.state.main().completed.len(),
        steps: journey
            .alone
            .iter()
            .map(|(_, planned)| planned.steps.len())
            .sum::<usize>()
            + together.steps.len(),
        trained: journey
            .alone
            .iter()
            .flat_map(|(_, planned)| trained(&planned.reports))
            .chain(trained(&together.reports))
            .collect(),
        improved_by: together.improved_by,
        meeting: Some((journey.meeting.level, journey.meeting.host)),
        straight: journey
            .alone
            .iter()
            .flat_map(|(_, planned)| straight(&planned.reports))
            .chain(straight(&together.reports))
            .collect(),
    })
}

#[test]
#[ignore = "needs WGM_DATASET (a real dataset with navigation graphs); run with --ignored"]
fn plans_never_run_straight() -> TestResult {
    let data = dataset()?;
    if data.navigation.is_empty() {
        eprintln!("note: the dataset has no navigation graphs, nothing to check");
        return Ok(());
    }
    let world = World::new(&data);
    let mut found = Vec::new();
    for name in plan_names()? {
        let request: PlanFile = ron::from_str(&read_to_string(root().join("plans").join(&name))?)?;
        let result = quality(&world, &name, &request)?;
        eprintln!("{name}: {} straight", result.straight.len());
        found.extend(
            result
                .straight
                .iter()
                .map(|piece| format!("{name}: {piece}")),
        );
    }
    assert!(
        found.is_empty(),
        "runs in a straight line, no way over the graph:
{}",
        found.join(
            "
"
        )
    );
    Ok(())
}

/// The plan files in `plans/`, by name.
fn plan_names() -> TestResult<Vec<String>> {
    let mut names: Vec<String> = read_dir(root().join("plans"))?
        .filter_map(Result::ok)
        .map(|entry| entry.file_name().to_string_lossy().into_owned())
        .filter(|name| name.ends_with(".ron") && name != "baseline.ron")
        .collect();
    names.sort();
    Ok(names)
}

#[test]
#[ignore = "needs WGM_DATASET (a real dataset); run with --ignored"]
fn plans_match_the_baseline() -> TestResult {
    let data = dataset()?;
    let world = World::new(&data);
    let names = plan_names()?;
    let mut measured = Vec::new();
    for name in &names {
        let request: PlanFile = ron::from_str(&read_to_string(root().join("plans").join(name))?)?;
        let result = quality(&world, name, &request)?;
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
        if now.meeting != then.meeting {
            differences.push(format!(
                "{}: meets at {:?} (level, host), baseline {:?}",
                now.plan, now.meeting, then.meeting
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

/// An Undead Paladin and Mage at 31 by Rok'Alim in Thousand Needles, Test of Strength done,
/// bound at Freewind Post, the mage carrying Journey to the Marsh from its trainer: a
/// breadcrumb to the level 38 to 40 Mage's Wand quests, so no trip to Dustwallow Marsh to hand
/// it in on its own (the player, sent there: "is that really worth it? Just to hand in a
/// breadcrumb?").
#[test]
#[ignore = "needs WGM_DATASET (a real dataset); run with --ignored"]
fn a_mage_is_not_sent_off_to_hand_in_a_breadcrumb() -> TestResult {
    use model::Class;
    use model::MapId;
    use model::Position;
    use model::QuestId;
    use model::Race;
    use planner::PlanOptions;
    use sim::ActiveQuest;
    use sim::Member;
    use sim::Members;
    use sim::Settings;
    use travel::FlightAccess;

    let data = dataset()?;
    let world = World::new(&data);
    let member = |class| Member {
        race: Race::Undead,
        class,
        flights: FlightAccess::All,
        start_level: 31,
        rested: 0,
    };
    let settings = Settings {
        members: Members::new(vec![member(Class::Paladin), member(Class::Mage)])?,
        start: Position::new(MapId(1), -1185.73, -5084.27),
        dungeon_runs: Default::default(),
        auction_house: Default::default(),
    };
    let simulator = Simulator::new(&world, settings, TimeModel::default());
    let inn = data
        .npcs
        .values()
        .find(|npc| npc.name == "Innkeeper Abeqwa")
        .and_then(|npc| npc.spawns.first().copied())
        .ok_or("no Innkeeper Abeqwa")?;
    let (endurance, strength, marsh) = (QuestId(1150), QuestId(1151), QuestId(1947));
    // Like the pair's: what is left is above 30 (they went on to Hillsbrad and Arathi).
    let done: Vec<QuestId> = data
        .quests
        .values()
        .filter(|quest| quest.level <= 30 && quest.id != strength && quest.id != marsh)
        .map(|quest| quest.id)
        .collect();
    let mut state = simulator.start();
    for character in &mut state.members {
        character.completed.extend(done.iter().copied());
        character.completed.insert(endurance);
        character.log.push(ActiveQuest {
            id: strength,
            progress: vec![1.0],
            accepted_at: 0.0,
            finished: false,
            found: false,
        });
        character.bind = Some(inn);
    }
    state.members[1].log.push(ActiveQuest {
        id: marsh,
        progress: Vec::new(),
        accepted_at: 0.0,
        finished: false,
        found: true,
    });
    let options = PlanOptions {
        target_level: 32,
        ..PlanOptions::default()
    };
    let plan = planner::plan(&simulator, state, &options);
    let firsts: Vec<String> = plan
        .steps
        .iter()
        .take(12)
        .map(|step| format!("{step:?}"))
        .collect();
    eprintln!("first steps: {firsts:#?}");
    assert!(
        plan.steps
            .iter()
            .any(|step| *step.inner() == Step::TurnIn(strength)),
        "Test of Strength handed in"
    );
    assert!(
        !plan
            .steps
            .iter()
            .any(|step| *step.inner() == Step::TurnIn(marsh)),
        "Journey to the Marsh handed in on the way to 32"
    );
    Ok(())
}

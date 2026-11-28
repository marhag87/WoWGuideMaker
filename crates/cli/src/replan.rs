//! `wgm replan`: plan the rest of the way from the character as it is now, from the
//! `WoWGuideMaker` addon's snapshot, with the player's adjustments.

use std::error::Error;
use std::fs::read_to_string;
use std::path::PathBuf;
use std::time::Instant;

use clap::Args;
use planner::Adjustments;
use planner::reference::Reference;
use planner::reference::compare;
use planner::reference::played_levels;
use sim::Simulator;
use sim::TimeModel;
use sim::World;

use crate::plan::Outputs;
use crate::plan::PlanFile;
use crate::plan::write_outputs;
use crate::simulate;

#[derive(Debug, Args)]
pub struct ReplanArgs {
    /// Dataset from `wgm import --out` (RON).
    #[arg(long)]
    dataset: PathBuf,
    /// The plan file the guide came from (RON): settings and options.
    #[arg(long)]
    plan: PathBuf,
    /// The addon's SavedVariables file
    /// (`WTF/Account/<account>/SavedVariables/WoWGuideMaker.lua`), or a file holding a
    /// character string copied from the addon (`/wgm`).
    #[arg(long)]
    snapshot: PathBuf,
    /// Which character: its name, or `Realm/Name` where the client reports a realm. Needed
    /// when the file holds several characters with snapshots.
    #[arg(long)]
    character: Option<String>,
    /// Adjustments (RON): quests to skip, slower camps. See `docs/replanning.md`.
    #[arg(long)]
    adjustments: Option<PathBuf>,
    /// Write a readable Markdown guide here.
    #[arg(long)]
    guide: Option<PathBuf>,
    /// Write a RestedXP guide addon into this folder (see `wgm plan --restedxp`).
    #[arg(long)]
    restedxp: Option<PathBuf>,
    /// Print only the summary, not every step.
    #[arg(long)]
    quiet: bool,
    /// Predictions of the guide you were following (`predictions.ron`, written next to every
    /// RestedXP guide), to compare with the turn-ins the addon logged. By default, the one in
    /// the `--restedxp` folder, before it is replaced.
    #[arg(long)]
    previous: Option<PathBuf>,
    /// Plan with your own pace from that comparison (kill times scaled).
    #[arg(long)]
    use_pace: bool,
    /// Compare your /played at each level-up the addon logged with a reference run (RON, see
    /// `data/reference/`).
    #[arg(long)]
    compare: Option<PathBuf>,
    /// Add the objective counts the game reported to this file (RON), for `wgm import`:
    /// usually `data/forever/objective_counts.ron`.
    #[arg(long)]
    save_counts: Option<PathBuf>,
}

pub fn run(args: ReplanArgs) -> Result<(), Box<dyn Error>> {
    let dataset = simulate::load_dataset(&args.dataset)?;
    let request: PlanFile = ron::from_str(&read_to_string(&args.plan)?)?;
    let source = read_to_string(&args.snapshot)?;
    // The addon's SavedVariables file, or a file holding a copied character string.
    let snapshots = if source
        .trim_start()
        .starts_with(importer::snapshot::SNAPSHOT_PREFIX)
    {
        let snapshot = importer::snapshot::from_string(&source)?;
        std::collections::BTreeMap::from([(snapshot.character.clone(), snapshot)])
    } else {
        importer::snapshot::parse(&source)?
    };
    let snapshot = match &args.character {
        // Forever reports no realm: older snapshots are keyed "/Name".
        Some(name) => snapshots
            .get(name)
            .or_else(|| snapshots.get(&format!("/{name}")))
            .ok_or_else(|| {
                format!(
                    "no snapshot for {name}; the file has {:?}",
                    keys(&snapshots)
                )
            })?,
        None if snapshots.len() == 1 => snapshots.values().next().ok_or("no snapshot")?,
        None => {
            return Err(format!(
                "the file has several characters, pick one with --character: {:?}",
                keys(&snapshots)
            )
            .into());
        }
    };
    let adjustments: Adjustments = match &args.adjustments {
        Some(path) => ron::from_str(&read_to_string(path)?)?,
        None => Adjustments::default(),
    };

    let settings = sim::settings_from(snapshot, &request.settings);
    let mut options = request.options.clone();
    let mut model = TimeModel::default();
    adjustments.apply(&mut options, &mut model);
    let previous = args.previous.clone().or_else(|| {
        args.restedxp
            .as_ref()
            .map(|folder| folder.join("predictions.ron"))
            .filter(|path| path.exists())
    });
    if let Some(path) = &previous {
        let route: sim::Predictions = ron::from_str(&read_to_string(path)?)?;
        let route_name = format!("{} v{}", route.name, route.version);
        match sim::calibrate::pace(&snapshot.events, &route) {
            Some(pace) => {
                println!(
                    "compared {} logged accepts and turn-ins with {}: {} of play against {} predicted, pace {:.2} ({})",
                    pace.matched,
                    route_name,
                    simulate::clock(pace.real),
                    simulate::clock(pace.predicted),
                    pace.factor,
                    if pace.factor > 1.0 {
                        "slower"
                    } else {
                        "faster"
                    }
                );
                println!(
                    "  at the last of them the plan expected level {}, you were {}",
                    pace.predicted_level, pace.real_level
                );
                if args.use_pace {
                    model.pace = pace.factor;
                    println!("  planning with pace {:.2}", pace.factor);
                }
            }
            None => println!(
                "not enough logged accepts and turn-ins matching {route_name} to compare yet"
            ),
        }
        // Fewer kills than planned (other players taking the mobs, say) means less XP and
        // later levels.
        if let Some(kills) = sim::calibrate::kill_xp(&snapshot.events, &route) {
            println!(
                "  XP from kills between accepting {} and {}: yours {}, the plan's {} ({:.0}%)",
                quest_name(&dataset, kills.from),
                quest_name(&dataset, kills.to),
                kills.real,
                kills.predicted,
                kills.ratio() * 100.0
            );
        }
    }
    if let Some(played) = snapshot.played {
        println!(
            "  /played at the snapshot: {}",
            simulate::clock(played as f32)
        );
    }
    if let Some(path) = &args.compare {
        let reference: Reference = ron::from_str(&read_to_string(path)?)?;
        let played = played_levels(&snapshot.events);
        if played.is_empty() {
            println!("no level-ups logged with /played yet (addons from 2026-11-27 on log it)");
        } else {
            crate::plan::print_comparison(&reference, "yours", &compare(&reference, 1, &played));
        }
    }
    let world = World::new(&dataset);
    let simulator = Simulator::new(&world, settings.clone(), model);
    let restored = simulator.restore(snapshot);

    println!(
        "{}: level {} ({} / {} XP), {} quests done, {} in the log",
        snapshot.character,
        snapshot.level,
        snapshot.xp,
        snapshot.xp_max,
        snapshot.completed.len(),
        restored.state.log.len()
    );
    for note in &restored.notes {
        println!("  note: {note}");
    }
    for difference in &restored.counts {
        let name = dataset
            .quest(difference.quest)
            .map_or(String::new(), |quest| quest.name.clone());
        println!(
            "  real count: {name} objective {} needs {} (dataset guessed {})",
            difference.objective + 1,
            difference.game,
            difference.dataset
        );
    }

    if let Some(path) = &args.save_counts {
        let mut saved: Vec<model::ObservedCount> = match read_to_string(path) {
            Ok(text) => ron::from_str(&text)?,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Vec::new(),
            Err(error) => return Err(error.into()),
        };
        let before = saved.clone();
        for difference in &restored.counts {
            let Ok(count) = u16::try_from(difference.game) else {
                continue;
            };
            saved.retain(|observed| {
                (observed.quest, observed.objective) != (difference.quest, difference.objective)
            });
            saved.push(model::ObservedCount {
                quest: difference.quest,
                objective: difference.objective,
                count,
            });
        }
        saved.sort();
        if saved != before {
            let pretty = ron::ser::PrettyConfig::default().new_line("\n".to_owned());
            std::fs::write(path, ron::ser::to_string_pretty(&saved, pretty)? + "\n")?;
            println!(
                "saved {} observed objective counts to {} (re-import to use them)",
                saved.len(),
                path.display()
            );
        }
    }

    let started = Instant::now();
    let plan = planner::plan(&simulator, restored.state, &options);
    let elapsed = started.elapsed();
    let name = format!("{} (from level {})", request.name, snapshot.level);
    let outputs = Outputs {
        guide: args.guide,
        restedxp: args.restedxp,
        quiet: args.quiet,
    };
    write_outputs(
        &dataset,
        &name,
        &settings,
        &plan,
        elapsed,
        &outputs,
        Some(snapshot.time),
    )
}

fn keys(snapshots: &std::collections::BTreeMap<String, model::Snapshot>) -> Vec<&str> {
    snapshots.keys().map(String::as_str).collect()
}

/// A quest's name, or its id when the dataset doesn't have it.
fn quest_name(dataset: &model::Dataset, id: model::QuestId) -> String {
    dataset
        .quest(id)
        .map_or_else(|| id.to_string(), |quest| quest.name.clone())
}

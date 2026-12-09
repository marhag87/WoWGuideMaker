//! `wgm replan`: plan the rest of the way from the character as it is now, from the
//! `WoWGuideMaker` addon's snapshot, with the player's adjustments.

use std::error::Error;
use std::fs::read_to_string;
use std::path::Path;
use std::path::PathBuf;
use std::time::Instant;

use clap::Args;
use model::Snapshot;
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
    /// character string copied from the addon (`/wgm`). For a group, one per character in the
    /// plan's order, the main first: each account has its own.
    #[arg(long, required = true)]
    snapshot: Vec<PathBuf>,
    /// Which character in each `--snapshot` file, in the same order: its full name ("Bertram
    /// Greenfall"), its first name when no other character there has it, or `Realm/Name
    /// Surname` where the client reports a realm. Needed when a file holds several characters
    /// with snapshots.
    #[arg(long)]
    character: Vec<String>,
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
    /// RestedXP guide), to compare with the turn-ins the addon logged; for a group, one per
    /// character in the same order. By default, those in the `--restedxp` folder
    /// (`predictions.ron`, or `predictions-rogue.ron` and so on), before they are replaced.
    #[arg(long)]
    previous: Vec<PathBuf>,
    /// Plan with your own pace from that comparison (kill times scaled); in a group, from
    /// every character's log together.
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
    let world = World::new(&dataset);
    // As planning reads them: OpenMap's flight points by id, only the items that count.
    let snapshots = args
        .snapshot
        .iter()
        .enumerate()
        .map(|(index, path)| load_snapshot(path, args.character.get(index)))
        .map(|snapshot| snapshot.map(|snapshot| sim::resolved(&snapshot, &world)))
        .collect::<Result<Vec<_>, _>>()?;
    let characters: Vec<&Snapshot> = snapshots.iter().collect();
    let given: Vec<Option<&Snapshot>> = characters.iter().copied().map(Some).collect();
    let main = characters[0];
    let adjustments: Adjustments = match &args.adjustments {
        Some(path) => ron::from_str(&read_to_string(path)?)?,
        None => Adjustments::default(),
    };

    let settings = if characters.len() == 1 {
        sim::settings_from(main, &request.settings)
    } else {
        sim::group_settings_from(&given, &request.settings)?
    };
    let group = settings.members.len() > 1;
    // In a group, lines about one character start with its name.
    let whose = |snapshot: &Snapshot| {
        if group {
            format!("{}: ", snapshot.character)
        } else {
            String::new()
        }
    };
    let mut options = request.options.clone();
    let mut model = TimeModel::default();
    adjustments.apply(&mut options, &mut model);
    // Each character's log against what its guide predicted. One player plays them all: their
    // pace is the time of every comparison together.
    let (mut real, mut predicted) = (0.0, 0.0);
    for (index, snapshot) in characters.iter().enumerate() {
        let previous = args.previous.get(index).cloned().or_else(|| {
            let file = format!(
                "{}.ron",
                export::member_file(&settings, index, "predictions")
            );
            args.restedxp
                .as_ref()
                .map(|folder| folder.join(file))
                .filter(|path| path.exists())
        });
        let Some(path) = previous else {
            continue;
        };
        let route: sim::Predictions = ron::from_str(&read_to_string(&path)?)?;
        if let Some(pace) = compare_pace(&dataset, &whose(snapshot), snapshot, &route) {
            real += pace.real;
            predicted += pace.predicted;
        }
    }
    if args.use_pace && predicted > 0.0 {
        model.pace = real / predicted;
        println!("  planning with pace {:.2}", model.pace);
    }
    for snapshot in &characters {
        if let Some(played) = snapshot.played {
            println!(
                "  {}/played at the snapshot: {}",
                whose(snapshot),
                simulate::clock(played as f32)
            );
        }
    }
    if let Some(path) = &args.compare {
        let reference: Reference = ron::from_str(&read_to_string(path)?)?;
        for snapshot in &characters {
            let played = played_levels(&snapshot.events);
            if played.is_empty() {
                println!(
                    "{}no level-ups logged with /played yet (addons from 2026-11-27 on log it)",
                    whose(snapshot)
                );
            } else {
                if group {
                    println!("{}", snapshot.character);
                }
                crate::plan::print_comparison(
                    &reference,
                    "yours",
                    &compare(&reference, 1, &played),
                );
            }
        }
    }
    let simulator = Simulator::new(&world, settings.clone(), model);
    let restored = simulator.restore_group(&given);

    for (snapshot, character) in characters.iter().zip(&restored.state.members) {
        println!(
            "{}: level {} ({} / {} XP), {} quests done, {} in the log",
            snapshot.character,
            snapshot.level,
            snapshot.xp,
            snapshot.xp_max,
            snapshot.completed.len(),
            character.log.len()
        );
    }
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
                source: model::Source::Log,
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
    let plan = planner::plan(&simulator, restored.state.clone(), &options);
    let elapsed = started.elapsed();
    let levels: Vec<String> = characters
        .iter()
        .map(|snapshot| snapshot.level.to_string())
        .collect();
    let name = match levels.as_slice() {
        [level] => format!("{} (from level {level})", request.name),
        _ => format!("{} (from levels {})", request.name, levels.join(" and ")),
    };
    let outputs = Outputs {
        guide: args.guide,
        restedxp: args.restedxp,
        quiet: args.quiet,
    };
    write_outputs(
        &dataset,
        &name,
        crate::plan::dungeons_title(&dataset, &request.options).as_deref(),
        &settings,
        &plan,
        elapsed,
        &outputs,
        Some(main.time),
    )?;
    crate::plan::print_dungeons(&simulator, &restored.state, &options, &plan.reports);
    Ok(())
}

/// A character's snapshot from the addon's SavedVariables file or a copied character string:
/// the one named `character`, or the only one in the file.
fn load_snapshot(path: &Path, character: Option<&String>) -> Result<Snapshot, Box<dyn Error>> {
    let source = read_to_string(path)?;
    // The addon's SavedVariables file, or a file holding a character string: copied from the
    // addon, or written by `wgm report`.
    let mut snapshots = if importer::snapshot::is_string(&source) {
        let snapshot = importer::snapshot::from_string(&source)?;
        std::collections::BTreeMap::from([(snapshot.character.clone(), snapshot)])
    } else {
        importer::snapshot::parse(&source)?
    };
    let key = match character {
        Some(name) => pick_character(&keys(&snapshots), name)
            .map_err(|error| format!("{}: {error}", path.display()))?,
        None if snapshots.len() == 1 => snapshots.keys().next().cloned().ok_or("no snapshot")?,
        None => {
            return Err(format!(
                "{} has several characters, pick one with --character: {:?}",
                path.display(),
                keys(&snapshots)
            )
            .into());
        }
    };
    snapshots.remove(&key).ok_or_else(|| "no snapshot".into())
}

/// Compare a character's logged accepts, turn-ins and kill XP with what its guide predicted,
/// printing what was found (`whose` starts each line in a group).
fn compare_pace(
    dataset: &model::Dataset,
    whose: &str,
    snapshot: &Snapshot,
    route: &sim::Predictions,
) -> Option<sim::Pace> {
    let route_name = format!("{} v{}", route.name, route.version);
    let pace = sim::calibrate::pace(&snapshot.events, route);
    match &pace {
        Some(pace) => {
            println!(
                "{whose}compared {} logged accepts and turn-ins with {}: {} of play against {} predicted, pace {:.2} ({})",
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
        }
        None => println!(
            "{whose}not enough logged accepts and turn-ins matching {route_name} to compare yet"
        ),
    }
    // Fewer kills than planned (other players taking the mobs, say) means less XP and later
    // levels. In a group, a share by level that is off shows as different ratios.
    if let Some(kills) = sim::calibrate::kill_xp(&snapshot.events, route) {
        println!(
            "  {whose}XP from kills between accepting {} and {}: yours {}, the plan's {} ({:.0}%)",
            quest_name(dataset, kills.from),
            quest_name(dataset, kills.to),
            kills.real,
            kills.predicted,
            kills.ratio() * 100.0
        );
    }
    pace
}

fn keys(snapshots: &std::collections::BTreeMap<String, model::Snapshot>) -> Vec<&str> {
    snapshots.keys().map(String::as_str).collect()
}

/// The key of the character called `name`: its whole key ("Bertram Greenfall", or
/// "Realm/Name Surname" where the client reports a realm), or its first name when no other
/// character has it. Forever's characters have surnames and many share a first name; older
/// snapshots are keyed by the first name alone, some "/Name".
fn pick_character(keys: &[&str], name: &str) -> Result<String, String> {
    if let Some(key) = [name.to_owned(), format!("/{name}")]
        .into_iter()
        .find(|key| keys.contains(&key.as_str()))
    {
        return Ok(key);
    }
    let first_name = |key: &&str| {
        let full = key.rsplit_once('/').map_or(*key, |(_, full)| full);
        full.split_whitespace().next() == Some(name)
    };
    match keys
        .iter()
        .copied()
        .filter(first_name)
        .collect::<Vec<_>>()
        .as_slice()
    {
        [key] => Ok((*key).to_owned()),
        [] => Err(format!("no snapshot for {name}; the file has {keys:?}")),
        several => Err(format!(
            "several characters are called {name}, give the surname too: {several:?}"
        )),
    }
}

/// A quest's name, or its id when the dataset doesn't have it.
fn quest_name(dataset: &model::Dataset, id: model::QuestId) -> String {
    dataset
        .quest(id)
        .map_or_else(|| id.to_string(), |quest| quest.name.clone())
}

#[cfg(test)]
mod tests {
    use super::pick_character;

    #[test]
    fn characters_are_picked_by_full_name_or_a_unique_first_name() {
        let keys = [
            "Bertram Greenfall",
            "Osteon Greenfall",
            "Osteon Ashby",
            "/Dalrin",
        ];
        assert_eq!(
            pick_character(&keys, "Bertram Greenfall").as_deref(),
            Ok("Bertram Greenfall")
        );
        assert_eq!(
            pick_character(&keys, "Bertram").as_deref(),
            Ok("Bertram Greenfall")
        );
        assert_eq!(pick_character(&keys, "Dalrin").as_deref(), Ok("/Dalrin"));
        assert!(
            pick_character(&keys, "Osteon").is_err_and(|error| error.contains("surname")),
            "two Osteons"
        );
        assert_eq!(
            pick_character(&keys, "Osteon Ashby").as_deref(),
            Ok("Osteon Ashby")
        );
        assert!(pick_character(&keys, "Greenfall").is_err());
    }
}

//! `wgm plan`: build a route from a plan file (settings and options).

use std::error::Error;
use std::fs::create_dir_all;
use std::fs::read_dir;
use std::fs::read_to_string;
use std::fs::remove_file;
use std::fs::write;
use std::path::Path;
use std::path::PathBuf;
use std::time::Instant;

use clap::Args;
pub use planner::PlanFile;
use planner::journey::Split;
use planner::reference::Compared;
use planner::reference::Reference;
use planner::reference::compare;
use planner::reference::level_times;
use sim::Member;
use sim::Members;
use sim::RouteFile;
use sim::Settings;
use sim::Simulator;
use sim::TimeModel;
use sim::World;

use crate::simulate;

#[derive(Debug, Args)]
pub struct PlanArgs {
    /// Dataset from `wgm import --out` (RON).
    #[arg(long)]
    dataset: PathBuf,
    /// Plan file (RON), see `plans/`.
    #[arg(long)]
    plan: PathBuf,
    /// Write the planned route here (RON), replayable with `wgm simulate`.
    #[arg(long)]
    out: Option<PathBuf>,
    /// Write a readable Markdown guide here.
    #[arg(long)]
    guide: Option<PathBuf>,
    /// Write a RestedXP guide addon into this folder (created; named like an addon, e.g.
    /// `out/WoWGuideMaker_Guide`). Copy it to `Interface/AddOns`; needs RestedXP.
    #[arg(long)]
    restedxp: Option<PathBuf>,
    /// Print only the summary, not every step.
    #[arg(long)]
    quiet: bool,
    /// Compare the time to each level with a reference run (RON, see `data/reference/`).
    #[arg(long)]
    compare: Option<PathBuf>,
}

pub fn run(args: PlanArgs) -> Result<(), Box<dyn Error>> {
    let dataset = simulate::load_dataset(&args.dataset)?;
    let request: PlanFile = ron::from_str(&read_to_string(&args.plan)?)?;
    if let Some(split) = &request.split {
        if !request.after.is_empty() {
            return Err(
                "a plan file starts either `after` other plans or `split`, not both".into(),
            );
        }
        if args.out.is_some() || args.compare.is_some() {
            return Err(concat!(
                "--out and --compare need one route from a fresh start; ",
                "a split group's plan has a route alone for each character, then one together"
            )
            .into());
        }
        let outputs = Outputs {
            guide: args.guide.clone(),
            restedxp: args.restedxp.clone(),
            quiet: args.quiet,
        };
        return journey(&dataset, &request, split, &outputs);
    }
    if !request.after.is_empty() && args.out.is_some() {
        return Err(concat!(
            "--out writes a route `wgm simulate` replays from a fresh start; ",
            "a plan starting `after` other plans can't be replayed that way yet"
        )
        .into());
    }
    let world = World::new(&dataset);
    let simulator = Simulator::new(&world, request.settings.clone(), TimeModel::default());
    // Plans named in `after` are next to this one.
    let folder = args
        .plan
        .parent()
        .map(Path::to_path_buf)
        .unwrap_or_default();
    let start = planner::start_state(&world, &TimeModel::default(), &request, &mut |file| {
        let text = read_to_string(folder.join(file)).map_err(|error| error.to_string())?;
        ron::from_str(&text).map_err(|error| error.to_string())
    })?;
    let start_level = start.main().level;
    // A group starting after other plans: its guides count each character's levels from where
    // it starts, not from the plan file's start levels.
    let settings = if request.after.is_empty() {
        request.settings.clone()
    } else {
        Settings {
            members: Members::new(
                request
                    .settings
                    .members
                    .iter()
                    .zip(&start.members)
                    .map(|(member, character)| Member {
                        start_level: character.level,
                        ..member.clone()
                    })
                    .collect(),
            )?,
            start: request.settings.start,
            dungeon_runs: request.settings.dungeon_runs,
            auction_house: request.settings.auction_house,
        }
    };

    let started = Instant::now();
    let plan = planner::plan(&simulator, start.clone(), &request.options);
    let elapsed = started.elapsed();

    let outputs = Outputs {
        guide: args.guide.clone(),
        restedxp: args.restedxp.clone(),
        quiet: args.quiet,
    };
    write_outputs(
        &dataset,
        &request.name,
        dungeons_title(&dataset, &request.options).as_ref(),
        &settings,
        &plan,
        elapsed,
        &outputs,
        None,
    )?;
    print_dungeons(&simulator, &start, &request.options, &plan.reports);
    if let Some(path) = &args.compare {
        let reference: Reference = ron::from_str(&read_to_string(path)?)?;
        print_comparison(
            &reference,
            "planned",
            &compare(
                &reference,
                start_level,
                &level_times(start_level, &plan.reports),
            ),
        );
    }
    if let Some(out) = args.out {
        let route = RouteFile {
            name: request.name,
            settings: request.settings,
            steps: plan.steps,
        };
        let pretty = ron::ser::PrettyConfig::default();
        write(&out, ron::ser::to_string_pretty(&route, pretty)?)?;
        println!("wrote {}", out.display());
    }
    Ok(())
}

/// For each planned dungeon: the run, and each of its quests with the chain before it, the XP
/// of it all and what it took in the plan, as XP an hour; then the dungeon as a whole.
pub fn print_dungeons(
    simulator: &Simulator<'_>,
    start: &sim::State,
    options: &planner::PlanOptions,
    reports: &[sim::StepReport],
) {
    let data = simulator.world().data;
    let quest_name = |id: model::QuestId| data.quest(id).map_or(id.to_string(), |q| q.name.clone());
    let per_hour = |spent: &planner::dungeon::Spent| {
        spent
            .xp_per_hour()
            .map_or(String::new(), |rate| format!(", {rate:.0} XP/h"))
    };
    for choices in planner::dungeon::choices(simulator, start, &options.dungeons, &options.skip) {
        let name = data
            .dungeon(choices.dungeon)
            .map_or(choices.dungeon.to_string(), |dungeon| dungeon.name.clone());
        let when = match choices.level {
            0 => String::new(),
            level => format!(", run at level {level}"),
        };
        println!("{name}{when} (quest XP at level {}):", choices.xp_level);
        let times = planner::dungeon::times(data, reports, &choices);
        match times.run {
            Some(run) => println!(
                "  the run: {} XP, {}{}",
                run.xp,
                simulate::clock(run.seconds),
                per_hour(&run)
            ),
            None => println!("  no run planned"),
        }
        for choice in &choices.quests {
            let mut line = format!("  {}", quest_name(choice.quest));
            if !choice.chain.is_empty() {
                let chain: Vec<String> = choice.chain.iter().map(|id| quest_name(*id)).collect();
                line.push_str(&format!(", after {}", chain.join(", ")));
            }
            if !choice.follow_ups.is_empty() {
                let next: Vec<String> =
                    choice.follow_ups.iter().map(|id| quest_name(*id)).collect();
                line.push_str(&format!(", then {}", next.join(", ")));
            }
            line.push_str(&format!(": {} XP", choice.xp));
            match times.quests.iter().find(|(id, _)| *id == choice.quest) {
                Some((_, spent)) => line.push_str(&format!(
                    "; planned {} XP in {}{}",
                    spent.xp,
                    simulate::clock(spent.seconds),
                    per_hour(spent)
                )),
                None if options.skip.contains(&choice.quest) => line.push_str("; skipped"),
                None => line.push_str("; not planned"),
            }
            println!("{line}");
        }
        println!(
            "  all of it: {} XP in {}{}",
            times.total.xp,
            simulate::clock(times.total.seconds),
            per_hour(&times.total)
        );
    }
}

/// Print reference times to each level beside the `what` times (planned, or yours).
pub fn print_comparison(reference: &Reference, what: &str, rows: &[Compared]) {
    println!("compared with {} ({})", reference.name, reference.source);
    println!("level  reference  {what:>9}  ratio");
    for row in rows {
        println!(
            "{:>5}  {:>9}  {:>9}  {:>5.2}",
            row.level,
            simulate::clock(row.reference),
            simulate::clock(row.planned),
            row.ratio()
        );
    }
}

/// Where to write a plan's guides.
pub struct Outputs {
    pub guide: Option<PathBuf>,
    pub restedxp: Option<PathBuf>,
    pub quiet: bool,
}

/// What a guide for dungeons alone is for: "Wailing Caverns", "Scarlet Monastery: Graveyard
/// and Library" (`Guide::title`), lowest first.
pub fn dungeons_title(
    dataset: &model::Dataset,
    options: &planner::PlanOptions,
) -> Option<export::Title> {
    let mut dungeons: Vec<&model::Dungeon> = options
        .dungeons
        .iter()
        .filter(|plan| plan.alone)
        .filter_map(|plan| dataset.dungeon(plan.dungeon))
        .collect();
    if dungeons.is_empty() {
        return None;
    }
    dungeons.sort_by_key(|dungeon| (dungeon.levels.map(|levels| levels.min), dungeon.id));
    Some(export::Title::of_dungeons(&dungeons))
}

/// Runs in a straight line where the map has a navigation graph (`StepReport::straight`), a
/// bug wherever they show (the player: "There should never be straight paths, if there is I
/// would consider it a bug"): each with its step, ends and length.
pub fn print_straight(dataset: &model::Dataset, reports: &[sim::StepReport]) {
    let place = |at: &model::Position| match dataset.zone_at(at) {
        Some((zone, x, y)) => format!("{} {x:.1}, {y:.1} ({:.0}, {:.0})", zone.name, at.x, at.y),
        None => format!("({:.0}, {:.0})", at.x, at.y),
    };
    let straight: Vec<(usize, &(model::Position, model::Position))> = reports
        .iter()
        .enumerate()
        .flat_map(|(index, report)| report.straight.iter().map(move |piece| (index, piece)))
        .collect();
    if straight.is_empty() {
        return;
    }
    println!(
        "warning: {} runs in a straight line, no way over the navigation graph:",
        straight.len()
    );
    for (index, (from, to)) in straight {
        println!(
            "  step {} ({}): {} to {}, {:.0} yards",
            index + 1,
            simulate::describe(dataset, &reports[index].step),
            place(from),
            place(to),
            from.distance(to).unwrap_or_default()
        );
    }
}

/// Grinds in a route (`Step::Grind`): the planner found no quest left worth doing at that
/// level, which usually means quests are missing from the data. Each with its step.
pub fn print_grinds(dataset: &model::Dataset, reports: &[sim::StepReport]) {
    for (index, report) in reports.iter().enumerate() {
        if let sim::Step::Grind(_, level) = report.step.inner() {
            println!(
                "warning: no quests left at {}: step {} ({})",
                level.saturating_sub(1),
                index + 1,
                simulate::describe(dataset, &report.step)
            );
        }
    }
}

/// The mobs fought on the way ([`sim::StepReport::fought`]): how many, the time they took and
/// the main character's XP from them, of the route's.
pub fn print_fights(reports: &[sim::StepReport]) {
    let kills: u32 = reports
        .iter()
        .flat_map(|report| report.fought.iter().map(|(_, kills)| kills))
        .sum();
    if kills == 0 {
        return;
    }
    let seconds: f32 = reports.iter().map(|report| report.fought_seconds).sum();
    let total: f32 = reports.iter().map(|report| report.seconds).sum();
    let fought_xp: u32 = reports.iter().map(|report| report.fought_xp).sum();
    let xp: u32 = reports.iter().map(|report| report.xp_gained).sum();
    println!(
        "fought on the way: {kills} mobs, {} ({:.0}% of the time), {:.0}% of the XP",
        simulate::clock(seconds),
        100.0 * seconds / total.max(1.0),
        100.0 * fought_xp as f32 / xp.max(1) as f32,
    );
}

/// Print a plan and write its Markdown and RestedXP guides; `title` for a guide that isn't
/// leveling (see [`dungeons_title`]).
#[allow(clippy::too_many_arguments)]
pub fn write_outputs(
    dataset: &model::Dataset,
    name: &str,
    title: Option<&export::Title>,
    settings: &Settings,
    plan: &planner::Plan,
    elapsed: std::time::Duration,
    outputs: &Outputs,
    start_time: Option<i64>,
) -> Result<(), Box<dyn Error>> {
    println!("{name}");
    if !outputs.quiet {
        simulate::print_header();
        for report in &plan.reports {
            simulate::print_report(dataset, report);
        }
    }
    simulate::print_summary(
        plan.state.time,
        plan.state.main().level,
        plan.state.main().completed.len(),
    );
    println!(
        "stopped: {:?}; {} steps, planned in {:.1} s",
        plan.stop,
        plan.steps.len(),
        elapsed.as_secs_f32()
    );
    match plan.improved_by {
        Some(saved) => println!("improvement pass saved {}", simulate::clock(saved)),
        None => println!("greedy route (improvement pass off, or its route didn't replay)"),
    }
    print_straight(dataset, &plan.reports);
    print_grinds(dataset, &plan.reports);
    print_fights(&plan.reports);
    println!(
        "back to a camp it left: {} times",
        planner::camp_returns(&plan.reports)
    );
    // Number guide versions: one more than the guide already in the addon folder, unless
    // nothing changed.
    let previous = outputs
        .restedxp
        .as_ref()
        .and_then(|folder| std::fs::read_to_string(folder.join("Guide.lua")).ok());
    let mut guide = export::Guide {
        dataset,
        name,
        settings,
        reports: &plan.reports,
        version: previous
            .as_deref()
            .and_then(export::version_of)
            .unwrap_or(1),
        label: None,
        member: 0,
        title,
    };
    if previous
        .as_deref()
        .is_some_and(|previous| previous != guide.restedxp())
    {
        guide.version += 1;
    }
    println!("guide version {}", guide.version);
    if let Some(path) = &outputs.guide {
        write(path, guide.markdown())?;
        println!("wrote {}", path.display());
    }
    if let Some(folder) = &outputs.restedxp {
        let addon = folder
            .file_name()
            .and_then(|name| name.to_str())
            .ok_or("--restedxp needs a folder name")?;
        create_dir_all(folder)?;
        write(folder.join("Guide.lua"), guide.restedxp())?;
        match guide.group_game_strings() {
            Some(strings) => write_group_strings(folder, &strings)?,
            None => write_guide_strings(folder, settings, &|member| {
                guide.for_member(member).game_strings()
            })?,
        }
        write(
            folder.join(format!("{addon}.toc")),
            export::restedxp_toc(&format!("WoWGuideMaker: {name}"), "Guide.lua"),
        )?;
        // What this guide predicts for each character, for comparing with play on the next
        // re-plan: predictions.ron alone, predictions-rogue.ron and so on in a group.
        for member in 0..settings.members.len() {
            let predictions = sim::Predictions::for_member(
                name,
                guide.version,
                start_time,
                &plan.reports,
                member,
            );
            let file = export::member_file(settings, member, "predictions");
            write_predictions(&folder.join(format!("{file}.ron")), &predictions)?;
        }
        println!("wrote RestedXP guide addon {}", folder.display());
    }
    Ok(())
}

fn write_predictions(path: &Path, predictions: &sim::Predictions) -> Result<(), Box<dyn Error>> {
    let pretty = ron::ser::PrettyConfig::default().new_line("\n".to_owned());
    write(path, ron::ser::to_string_pretty(predictions, pretty)?)?;
    Ok(())
}

/// Strings from an earlier guide go: guide-string*.txt.
fn remove_guide_strings(folder: &Path) -> Result<(), Box<dyn Error>> {
    for entry in read_dir(folder)? {
        let path = entry?.path();
        let stale = path
            .file_name()
            .and_then(|name| name.to_str())
            .is_some_and(|name| name.starts_with("guide-string") && name.ends_with(".txt"));
        if stale {
            remove_file(&path)?;
        }
    }
    Ok(())
}

/// A group's one guide (`Guide::group_parts`) as strings for every character's Import guide
/// box: guide-string.txt, or guide-string-N.txt for a guide in parts.
fn write_group_strings(folder: &Path, strings: &[String]) -> Result<(), Box<dyn Error>> {
    remove_guide_strings(folder)?;
    if let [only] = strings {
        write(folder.join("guide-string.txt"), only)?;
        println!("the group's one guide: import guide-string.txt in every character's game");
    } else {
        for (index, string) in strings.iter().enumerate() {
            write(
                folder.join(format!("guide-string-{}.txt", index + 1)),
                string,
            )?;
        }
        println!(
            "the group's one guide, in {} parts: import each guide-string-N.txt in every \
             character's game, in order",
            strings.len()
        );
    }
    Ok(())
}

/// A split group's guide strings: each character's alone (guide-string-druid-alone.txt, or
/// -alone-1.txt and on in parts), then one guide together for everyone
/// (guide-string-together.txt, or -together-1.txt and on) when RestedXP can tell them apart;
/// else each character's own, alone and together, as a group's guides each.
fn write_journey_strings(
    folder: &Path,
    settings: &Settings,
    parts: &export::JourneyParts,
) -> Result<(), Box<dyn Error>> {
    let export::Together::Shared(shared) = &parts.together else {
        return write_guide_strings(folder, settings, &|member| {
            parts
                .of(member)
                .iter()
                .map(export::GuidePart::game_string)
                .collect()
        });
    };
    remove_guide_strings(folder)?;
    // One file, or one per part: the names given, for saying which to import.
    let numbered = |stem: &str, parts: &[export::GuidePart]| -> Result<String, Box<dyn Error>> {
        if let [only] = parts {
            write(folder.join(format!("{stem}.txt")), only.game_string())?;
            return Ok(format!("{stem}.txt"));
        }
        for (index, part) in parts.iter().enumerate() {
            write(
                folder.join(format!("{stem}-{}.txt", index + 1)),
                part.game_string(),
            )?;
        }
        Ok(format!("each {stem}-N.txt, in order,"))
    };
    for (member, alone) in parts.alone.iter().enumerate() {
        if alone.is_empty() {
            continue;
        }
        let label = export::member_label(settings, member);
        let stem = format!(
            "{}-alone",
            export::member_file(settings, member, "guide-string")
        );
        let files = numbered(&stem, alone)?;
        println!("{label}: import {files} in that character's game");
    }
    let files = numbered("guide-string-together", shared)?;
    println!("then the group's one guide together: import {files} in every character's game");
    Ok(())
}

/// Each character's guide strings for the addon's Import guide box (/wgm): one, or one per
/// part of a long guide (guide-string-1.txt, ...), a group's characters each their own
/// (guide-string-rogue.txt). Strings from an earlier guide go.
fn write_guide_strings(
    folder: &Path,
    settings: &Settings,
    strings: &dyn Fn(usize) -> Vec<String>,
) -> Result<(), Box<dyn Error>> {
    remove_guide_strings(folder)?;
    let size = settings.members.len();
    for member in 0..size {
        let label = export::member_label(settings, member);
        let prefix = export::member_file(settings, member, "guide-string");
        let strings = strings(member);
        if let [only] = strings.as_slice() {
            write(folder.join(format!("{prefix}.txt")), only)?;
            if size > 1 {
                println!("{label}: import {prefix}.txt in that character's game");
            }
        } else {
            for (index, string) in strings.iter().enumerate() {
                write(folder.join(format!("{prefix}-{}.txt", index + 1)), string)?;
            }
            if size == 1 {
                println!(
                    "the guide is in {} parts for RestedXP: import each guide-string-N.txt",
                    strings.len()
                );
            } else {
                println!(
                    "{label}: the guide is in {} parts for RestedXP: import each \
                     {prefix}-N.txt in that character's game, in order",
                    strings.len()
                );
            }
        }
    }
    Ok(())
}

/// Plan a split group (`split` in the plan file): each character alone from its own start,
/// the meeting the planner finds best, then together. Prints the meetings tried and the
/// routes, and writes the guides.
fn journey(
    dataset: &model::Dataset,
    request: &PlanFile,
    split: &Split,
    outputs: &Outputs,
) -> Result<(), Box<dyn Error>> {
    let world = World::new(dataset);
    let started = Instant::now();
    let journey = planner::journey::plan_journey(
        &world,
        &TimeModel::default(),
        &request.settings,
        split,
        &request.options,
        &mut |_| {},
    )?;
    let elapsed = started.elapsed();
    let name = request.name.as_str();
    let previous = outputs
        .restedxp
        .as_ref()
        .and_then(|folder| read_to_string(folder.join("Guide.lua")).ok());
    let mut version = previous
        .as_deref()
        .and_then(export::version_of)
        .unwrap_or(1);
    let guide = |settings, reports, version| export::Guide {
        dataset,
        name,
        settings,
        reports,
        version,
        label: None,
        member: 0,
        title: None,
    };
    let (together_settings, together) = &journey.together;
    let build = |version: u32| {
        let alone: Vec<export::Guide<'_>> = journey
            .alone
            .iter()
            .map(|(settings, planned)| guide(settings, planned.reports.as_slice(), version))
            .collect();
        (alone, guide(together_settings, &together.reports, version))
    };
    let (alone, together_guide) = build(version);
    let guides = export::Journey {
        alone: &alone,
        together: together_guide,
        meeting: &journey.meeting,
        tried: &journey.tried,
    };
    if previous
        .as_deref()
        .is_some_and(|previous| previous != guides.restedxp())
    {
        version += 1;
    }
    let (alone, together_guide) = build(version);
    let guides = export::Journey {
        alone: &alone,
        together: together_guide,
        ..guides
    };

    println!("{name}");
    println!("where to meet (alone one after the other, then together planned quickly):");
    println!(
        "{:>5}  {:<10} {:<28} {:>8} {:>8} {:>8} {:>8}  note",
        "level", "meet the", "where", "alone", "run", "together", "in all"
    );
    for row in guides.meeting_rows() {
        let note = match (row.chosen, row.note.is_empty()) {
            (true, true) => "chosen".to_owned(),
            (true, false) => format!("chosen; {}", row.note),
            (false, _) => row.note.clone(),
        };
        println!(
            "{:>5}  {:<10} {:<28} {:>8} {:>8} {:>8} {:>8}  {note}",
            row.level, row.host, row.place, row.alone, row.run, row.together, row.total
        );
    }
    for (member, (_, planned)) in journey.alone.iter().enumerate() {
        println!("\n{}", guides.alone_title(member));
        if !outputs.quiet && !planned.reports.is_empty() {
            simulate::print_header();
            for report in &planned.reports {
                simulate::print_report(dataset, report);
            }
        }
        simulate::print_summary(
            planned.state.time,
            planned.state.main().level,
            planned.state.main().completed.len(),
        );
        print_straight(dataset, &planned.reports);
        print_grinds(dataset, &planned.reports);
    }
    println!("\n{}", guides.together_title());
    if !outputs.quiet {
        simulate::print_header();
        for report in &together.reports {
            simulate::print_report(dataset, report);
        }
    }
    simulate::print_summary(
        together.state.time,
        planner_level(&together.state),
        together.state.main().completed.len(),
    );
    print_straight(dataset, &together.reports);
    print_grinds(dataset, &together.reports);
    println!("\n{}", guides.summary());
    println!(
        "stopped: {:?}; planned in {:.1} s",
        together.stop,
        elapsed.as_secs_f32()
    );
    println!("guide version {version}");
    if let Some(path) = &outputs.guide {
        write(path, guides.markdown())?;
        println!("wrote {}", path.display());
    }
    if let Some(folder) = &outputs.restedxp {
        let addon = folder
            .file_name()
            .and_then(|name| name.to_str())
            .ok_or("--restedxp needs a folder name")?;
        create_dir_all(folder)?;
        write(folder.join("Guide.lua"), guides.restedxp())?;
        write_journey_strings(folder, together_settings, &guides.all_parts())?;
        write(
            folder.join(format!("{addon}.toc")),
            export::restedxp_toc(&format!("WoWGuideMaker: {name}"), "Guide.lua"),
        )?;
        // Predictions per character, alone and together: predictions-druid-alone.ron, then
        // predictions-druid.ron for the group's route.
        for member in 0..together_settings.members.len() {
            let file = export::member_file(together_settings, member, "predictions");
            let (_, planned) = &journey.alone[member];
            let predictions =
                sim::Predictions::for_member(name, version, None, &planned.reports, 0);
            write_predictions(&folder.join(format!("{file}-alone.ron")), &predictions)?;
            let predictions =
                sim::Predictions::for_member(name, version, None, &together.reports, member);
            write_predictions(&folder.join(format!("{file}.ron")), &predictions)?;
        }
        println!("wrote RestedXP guide addon {}", folder.display());
    }
    Ok(())
}

/// The group's level: its lowest character's.
fn planner_level(state: &sim::State) -> u8 {
    state
        .members
        .iter()
        .map(|character| character.level)
        .min()
        .unwrap_or(1)
}

//! `wgm plan`: build a route from a plan file (settings and options).

use std::error::Error;
use std::fs::create_dir_all;
use std::fs::read_to_string;
use std::fs::write;
use std::path::PathBuf;
use std::time::Instant;

use clap::Args;
use planner::PlanOptions;
use serde::Deserialize;
use serde::Serialize;
use sim::RouteFile;
use sim::Settings;
use sim::Simulator;
use sim::TimeModel;
use sim::World;

use crate::simulate;

/// A plan request: who is leveling and how to plan. Stored as RON; see `plans/`.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PlanFile {
    pub name: String,
    pub settings: Settings,
    #[serde(default)]
    pub options: PlanOptions,
}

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
}

pub fn run(args: PlanArgs) -> Result<(), Box<dyn Error>> {
    let dataset = simulate::load_dataset(&args.dataset)?;
    let request: PlanFile = ron::from_str(&read_to_string(&args.plan)?)?;
    let world = World::new(&dataset);
    let simulator = Simulator::new(&world, request.settings.clone(), TimeModel::default());

    let started = Instant::now();
    let plan = planner::plan(&simulator, simulator.start(), &request.options);
    let elapsed = started.elapsed();

    let outputs = Outputs {
        guide: args.guide.clone(),
        restedxp: args.restedxp.clone(),
        quiet: args.quiet,
    };
    write_outputs(
        &dataset,
        &request.name,
        &request.settings,
        &plan,
        elapsed,
        &outputs,
        None,
    )?;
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

/// Where to write a plan's guides.
pub struct Outputs {
    pub guide: Option<PathBuf>,
    pub restedxp: Option<PathBuf>,
    pub quiet: bool,
}

/// Print a plan and write its Markdown and RestedXP guides.
pub fn write_outputs(
    dataset: &model::Dataset,
    name: &str,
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
        plan.state.level,
        plan.state.completed.len(),
    );
    println!(
        "stopped: {:?}; {} steps, planned in {:.1} s",
        plan.stop,
        plan.steps.len(),
        elapsed.as_secs_f32()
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
        // The same guide as a string for the addon's Import guide box (/wgm).
        write(folder.join("guide-string.txt"), guide.game_string())?;
        write(
            folder.join(format!("{addon}.toc")),
            export::restedxp_toc(&format!("WoWGuideMaker: {name}"), "Guide.lua"),
        )?;
        // What this guide predicts, for comparing with play on the next re-plan.
        let predictions =
            sim::Predictions::from_reports(name, guide.version, start_time, &plan.reports);
        let pretty = ron::ser::PrettyConfig::default().new_line("\n".to_owned());
        write(
            folder.join("predictions.ron"),
            ron::ser::to_string_pretty(&predictions, pretty)?,
        )?;
        println!("wrote RestedXP guide addon {}", folder.display());
    }
    Ok(())
}

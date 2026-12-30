//! `wgm simulate`: play a route file against a dataset and print the timeline.

use std::error::Error;
use std::fs::read_to_string;
use std::fs::write;
use std::path::Path;
use std::path::PathBuf;

use clap::Args;
use model::Dataset;
use sim::RouteFile;
use sim::Simulator;
use sim::Step;
use sim::StepReport;
use sim::TimeModel;
use sim::World;

#[derive(Debug, Args)]
pub struct SimulateArgs {
    /// Dataset from `wgm import --out` (RON).
    #[arg(long)]
    dataset: PathBuf,
    /// Route file (RON), see `routes/`.
    #[arg(long)]
    route: PathBuf,
    /// Write every step's report here (RON): its time, travel, the way run (`trail`) and
    /// where it ended, to set beside another run (`wgm rxp --reports`).
    #[arg(long)]
    reports: Option<PathBuf>,
}

pub fn run(args: SimulateArgs) -> Result<(), Box<dyn Error>> {
    let dataset = load_dataset(&args.dataset)?;
    let route: RouteFile = ron::from_str(&read_to_string(&args.route)?)?;
    let world = World::new(&dataset);
    let simulator = Simulator::new(&world, route.settings.clone(), TimeModel::default());

    println!("{}", route.name);
    print_header();
    let mut state = simulator.start();
    let mut reports = Vec::new();
    for (index, step) in route.steps.iter().enumerate() {
        match simulator.step(&mut state, step) {
            Ok(report) => {
                print_report(&dataset, &report);
                reports.push(report);
            }
            Err(error) => {
                println!(
                    "step {} ({}) failed: {error}",
                    index + 1,
                    describe(&dataset, step)
                );
                return Err("route failed".into());
            }
        }
    }
    print_summary(state.time, state.main().level, state.main().completed.len());
    if let Some(path) = &args.reports {
        write_reports(path, &reports)?;
    }
    Ok(())
}

/// Write step reports to a file (RON), one per line.
pub fn write_reports(path: &Path, reports: &[StepReport]) -> Result<(), Box<dyn Error>> {
    let pretty = ron::ser::PrettyConfig::default().depth_limit(1);
    write(path, ron::ser::to_string_pretty(reports, pretty)?)?;
    Ok(())
}

pub fn load_dataset(path: &Path) -> Result<Dataset, Box<dyn Error>> {
    let text = read_to_string(path).map_err(|error| format!("{}: {error}", path.display()))?;
    Ok(ron::from_str(&text)?)
}

pub fn print_header() {
    println!(
        "{:>7}  {:>6}  {:>5}  {:>6}  {:<10} step",
        "time", "took", "kills", "xp", "level"
    );
}

pub fn print_report(dataset: &Dataset, report: &StepReport) {
    let level = match sim::xp::to_next_level(report.level) {
        Some(needed) => format!("{} {:>3}%", report.level, report.xp * 100 / needed),
        None => report.level.to_string(),
    };
    println!(
        "{:>7}  {:>6}  {:>5}  {:>6}  {level:<10} {}",
        clock(report.time),
        clock(report.seconds),
        report.kills,
        report.xp_gained,
        describe(dataset, &report.step)
    );
}

pub fn print_summary(seconds: f32, level: u8, quests: usize) {
    println!(
        "done in {} at level {level}, {quests} quests turned in",
        clock(seconds)
    );
}

pub fn clock(seconds: f32) -> String {
    let seconds = seconds.round() as u32;
    let (hours, minutes) = (seconds / 3600, seconds / 60 % 60);
    if hours > 0 {
        format!("{hours}:{minutes:02}:{:02}", seconds % 60)
    } else {
        format!("{minutes}:{:02}", seconds % 60)
    }
}

pub fn describe(dataset: &Dataset, step: &Step) -> String {
    let quest = |id: &model::QuestId| {
        dataset
            .quest(*id)
            .map_or(id.to_string(), |quest| quest.name.clone())
    };
    match step {
        Step::Accept(id) => format!("accept {}", quest(id)),
        Step::Complete(id) => format!("complete {}", quest(id)),
        Step::TurnIn(id) => format!("turn in {}", quest(id)),
        Step::SetHearth(npc) => format!(
            "set hearth at {}",
            dataset
                .npc(*npc)
                .map_or(npc.to_string(), |npc| npc.name.clone())
        ),
        Step::Hearth => "hearth".to_owned(),
        Step::Alone(member, step) => format!(
            "character {} alone: {}",
            member + 1,
            describe(dataset, step)
        ),
        Step::GoTo(position) => format!("go to {:.0}, {:.0}", position.x, position.y),
        Step::Abandon(id) => format!("abandon {}", quest(id)),
        Step::FlightPath(npc) => format!(
            "get the flight path at {}",
            dataset
                .npc(*npc)
                .map_or(npc.to_string(), |npc| npc.name.clone())
        ),
        Step::Auction(npc) => format!(
            "buy at the Auction House from {}",
            dataset
                .npc(*npc)
                .map_or(npc.to_string(), |npc| npc.name.clone())
        ),
        Step::Train(npc) => format!(
            "train at {}",
            dataset
                .npc(*npc)
                .map_or(npc.to_string(), |npc| npc.name.clone())
        ),
        Step::Dungeon(id) => format!(
            "run {}",
            dataset
                .dungeon(*id)
                .map_or(id.to_string(), |dungeon| dungeon.name.clone())
        ),
        Step::Grind(npc, level) => format!(
            "grind {} to level {level}",
            dataset
                .npc(*npc)
                .map_or(npc.to_string(), |npc| npc.name.clone())
        ),
        Step::Earn(npc, faction) => format!(
            "kill {} for reputation with {}",
            dataset
                .npc(*npc)
                .map_or(npc.to_string(), |npc| npc.name.clone()),
            dataset
                .reputations
                .iter()
                .find(|reputation| reputation.faction == *faction)
                .map_or(faction.to_string(), |reputation| reputation.name.clone())
        ),
        Step::Fetch(item) => format!(
            "get {}",
            dataset
                .item(*item)
                .map_or(item.to_string(), |item| item.name.clone())
        ),
    }
}

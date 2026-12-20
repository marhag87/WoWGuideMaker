mod blp;
mod compose_maps;
mod import;
mod openmap_tiles;
mod plan;
mod psd;
mod questie;
mod release;
mod replan;
mod report;
mod rxp;
mod rxp_run;
mod simulate;
mod stitch_maps;
mod terrain;
mod terrain_graph;
mod terrain_path;
mod terrain_survey;
mod terrain_track;
mod tile_loader;
mod upload;
mod web_data;

use std::error::Error;

use clap::Parser;
use clap::Subcommand;

#[derive(Debug, Parser)]
#[command(name = "wgm", about = "WoWGuideMaker command-line tools")]
struct Opts {
    #[command(subcommand)]
    command: Command,
}

#[derive(Debug, Subcommand)]
enum Command {
    /// Build a dataset from QuestieDB and an in-game dump, and print the import and
    /// validation reports.
    Import(Box<import::ImportArgs>),
    /// Play a route file against a dataset and print the predicted timeline.
    Simulate(simulate::SimulateArgs),
    /// Plan a route from a plan file (settings and options).
    Plan(plan::PlanArgs),
    /// Re-plan from the character as it is now (the WoWGuideMaker addon's snapshot).
    Replan(replan::ReplanArgs),
    /// Follow RestedXP's guides with the simulator, for a plan file's character, and print
    /// how long they take by our time model (local only: the guides are RestedXP's).
    Rxp(rxp_run::RxpArgs),
    /// Write the dataset in the compact form the web app loads.
    WebData(web_data::WebDataArgs),
    /// Lay out every zone's map art where the zone lies, one layered Photoshop file per
    /// continent, for merging by hand into one continent map.
    StitchMaps(stitch_maps::StitchMapsArgs),
    /// Compose one map per continent from the zone maps' art over the client's terrain: the
    /// zones blended across their borders, the land between them and the sea painted.
    #[command(name = "compose-maps")]
    ComposeMaps(compose_maps::ComposeMapsArgs),
    /// Stitch the OpenMap addon's world map tiles into one image per continent, placed for
    /// the web map (`web-data --continent`): a closed trial, local only, never hosted.
    #[command(name = "openmap-tiles")]
    OpenMapTiles(openmap_tiles::OpenMapTilesArgs),
    /// Build the web app as a release: a folder of files named by their content, ready to
    /// upload (docs/distribution.md).
    Release(release::ReleaseArgs),
    /// Read a tester's report from the web app ("Copy report"), and write out the characters
    /// pasted in.
    Report(report::ReportArgs),
    /// Upload a release folder to the R2 bucket testers load it from, or to a folder standing
    /// in for it (docs/distribution.md).
    Upload(upload::UploadArgs),
    /// Inspect QuestieDB data.
    Questie {
        #[command(subcommand)]
        command: questie::QuestieCommand,
    },
    /// Read terrain and water from the game client (see docs/pathfinding.md).
    Terrain {
        #[command(subcommand)]
        command: terrain::TerrainCommand,
    },
}

fn main() -> Result<(), Box<dyn Error>> {
    tracing_subscriber::fmt()
        .with_writer(std::io::stderr)
        .init();
    match Opts::parse().command {
        Command::Import(args) => import::run(*args),
        Command::Simulate(args) => simulate::run(args),
        Command::Plan(args) => plan::run(args),
        Command::Replan(args) => replan::run(args),
        Command::Rxp(args) => rxp_run::run(args),
        Command::WebData(args) => web_data::run(args),
        Command::StitchMaps(args) => stitch_maps::run(args),
        Command::ComposeMaps(args) => compose_maps::run(args),
        Command::OpenMapTiles(args) => openmap_tiles::run(args),
        Command::Release(args) => release::run(args),
        Command::Report(args) => report::run(args),
        Command::Upload(args) => upload::run(args),
        Command::Questie { command } => questie::run(command),
        Command::Terrain { command } => terrain::run(command),
    }
}

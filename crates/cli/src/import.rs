//! `wgm import`: build a dataset from QuestieDB and an in-game dump.

use std::error::Error;
use std::fs::read_to_string;
use std::fs::write;
use std::path::Path;
use std::path::PathBuf;

use clap::Args;
use importer::pipeline;
use importer::pipeline::IssueSummary;
use importer::pipeline::OpenMapSources;
use importer::pipeline::Sources;
use importer::pipeline::files;

#[derive(Debug, Args)]
pub struct ImportArgs {
    /// The QuestieDB addon folder (`Interface/AddOns/QuestieDB`).
    #[arg(long)]
    questie: PathBuf,
    /// The dump addon's SavedVariables file
    /// (`WTF/Account/<account>/SavedVariables/WoWGuideMakerDump.lua`).
    #[arg(long)]
    dump: PathBuf,
    /// The OpenMap addon folder (`Interface/AddOns/OpenMap`), for the full flight network and
    /// transports. Without it, flights come from the dump's recorded hops only.
    #[arg(long)]
    openmap: Option<PathBuf>,
    /// OpenMap's SavedVariables file (`WTF/Account/<account>/SavedVariables/OpenMap.lua`), for
    /// flight times it measured.
    #[arg(long, requires = "openmap")]
    openmap_saved: Option<PathBuf>,
    /// Where to write the dataset (RON). Only the reports are printed when omitted.
    #[arg(long)]
    out: Option<PathBuf>,
    /// Hand-made enclosures: areas left only through their exits, such as mesas.
    #[arg(long, default_value = "data/forever/enclosures.ron")]
    enclosures: PathBuf,
    /// Hand-made class travel spells: mage teleports and portals, Teleport: Moonglade.
    #[arg(long, default_value = "data/forever/travel_spells.ron")]
    travel_spells: PathBuf,
    /// Hand-made quest data QuestieDB lacks: profession books, skill objectives.
    #[arg(long, default_value = "data/forever/quest_corrections.ron")]
    corrections: PathBuf,
    /// Which faction may take each boat, zeppelin and airship route.
    #[arg(long, default_value = "data/forever/transport_factions.ron")]
    transport_factions: PathBuf,
    /// Objective counts the game reported (`wgm replan --save-counts` adds to it).
    #[arg(long, default_value = "data/forever/objective_counts.ron")]
    counts: PathBuf,
}

pub fn run(args: ImportArgs) -> Result<(), Box<dyn Error>> {
    let read = |file: &str| read_file(&args.questie.join(file));
    let openmap = match &args.openmap {
        Some(folder) => Some(OpenMapSources {
            flights: read_file(&folder.join(files::OPENMAP_FLIGHTS))?,
            places: read_file(&folder.join(files::OPENMAP_PLACES))?,
            saved_variables: args.openmap_saved.as_deref().map(read_file).transpose()?,
        }),
        None => None,
    };
    let sources = Sources {
        openmap,
        toc: read(files::TOC)?,
        xp_classic: read(files::XP_CLASSIC)?,
        xp_traces: read(files::XP_TRACES)?,
        item_drops: read(files::ITEM_DROPS)?,
        drop_corrections: read(files::DROP_CORRECTIONS)?,
        area_to_ui_map: read(files::AREA_TO_UI_MAP)?,
        dungeons: read(files::DUNGEONS)?,
        dump: read_file(&args.dump)?,
        enclosures: ron::from_str(&read_file(&args.enclosures)?)?,
        travel_spells: ron::from_str(&read_file(&args.travel_spells)?)?,
        corrections: ron::from_str(&read_file(&args.corrections)?)?,
        transport_factions: ron::from_str(&read_file(&args.transport_factions)?)?,
        counts: ron::from_str(&read_file(&args.counts)?)?,
    };
    let imported = pipeline::import(&sources)?;
    let dataset = &imported.dataset;
    println!("dataset: {}", dataset.meta.version);
    println!(
        "  {} quests, {} npcs, {} objects, {} items, {} flight nodes, {} flight paths, {} transports",
        dataset.quests.len(),
        dataset.npcs.len(),
        dataset.objects.len(),
        dataset.items.len(),
        dataset.taxi_nodes.len(),
        dataset.taxi_paths.len(),
        dataset.transports.len()
    );
    print!("{}", imported.report);
    println!("enclosures: {}", dataset.enclosures.len());
    println!("travel spells: {}", dataset.travel_spells.len());
    print!("{}", IssueSummary(&imported.issues));
    if let Some(out) = args.out {
        write(&out, ron::ser::to_string(dataset)?)?;
        println!("wrote {}", out.display());
    }
    Ok(())
}

fn read_file(path: &Path) -> Result<String, Box<dyn Error>> {
    read_to_string(path).map_err(|error| format!("{}: {error}", path.display()).into())
}

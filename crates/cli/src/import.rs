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
    /// The Questie addon folder (`Interface/AddOns/Questie`), for its quest blacklist: quests
    /// QuestieDB has that aren't in Forever (Season of Discovery's). By default the `Questie`
    /// folder next to QuestieDB's, if there is one.
    #[arg(long)]
    questie_addon: Option<PathBuf>,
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
    /// Which faction may take each boat, zeppelin and airship route.
    #[arg(long, default_value = "data/forever/transport_factions.ron")]
    transport_factions: PathBuf,
    /// Hand-made in-world portals: Rut'theran Village's up to Darnassus and back.
    #[arg(long, default_value = "data/forever/portals.ron")]
    portals: PathBuf,
    /// Quests Forever has that can't be done as QuestieDB describes them, kept out.
    #[arg(long, default_value = "data/forever/hidden_quests.ron")]
    hidden_quests: PathBuf,
    /// Objective counts the game reported (`wgm replan --save-counts` adds to it).
    #[arg(long, default_value = "data/forever/objective_counts.ron")]
    counts: PathBuf,
    /// Hand-made dungeon runs: how long a full run takes and what it kills.
    #[arg(long, default_value = "data/forever/dungeons.ron")]
    dungeons: PathBuf,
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
    let questie_addon = args.questie_addon.clone().or_else(|| {
        let beside = args.questie.parent()?.join("Questie");
        beside
            .join(files::QUESTIE_BLACKLIST)
            .is_file()
            .then_some(beside)
    });
    let quest_blacklist = match &questie_addon {
        Some(folder) => {
            let path = folder.join(files::QUESTIE_BLACKLIST);
            println!("Questie's quest blacklist: {}", path.display());
            Some(read_file(&path)?)
        }
        None => None,
    };
    let sources = Sources {
        openmap,
        quest_blacklist,
        toc: read(files::TOC)?,
        xp_classic: read(files::XP_CLASSIC)?,
        xp_traces: read(files::XP_TRACES)?,
        item_drops: read(files::ITEM_DROPS)?,
        drop_corrections: read(files::DROP_CORRECTIONS)?,
        area_to_ui_map: read(files::AREA_TO_UI_MAP)?,
        dungeons: read(files::DUNGEONS)?,
        instance_areas: read(files::INSTANCE_AREAS)?,
        sub_zones: read(files::SUB_ZONES)?,
        zone_ids: read(files::ZONE_IDS)?,
        dump: read_file(&args.dump)?,
        enclosures: ron::from_str(&read_file(&args.enclosures)?)?,
        travel_spells: ron::from_str(&read_file(&args.travel_spells)?)?,
        transport_factions: ron::from_str(&read_file(&args.transport_factions)?)?,
        portals: ron::from_str(&read_file(&args.portals)?)?,
        counts: ron::from_str(&read_file(&args.counts)?)?,
        hidden_quests: ron::from_str(&read_file(&args.hidden_quests)?)?,
        dungeon_runs: ron::from_str(&read_file(&args.dungeons)?)?,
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
    let portals = dataset
        .transports
        .iter()
        .filter(|transport| transport.kind == model::TransportKind::Portal)
        .count();
    println!("portals: {portals}");
    if !imported.report.unknown_portal_zones.is_empty() {
        println!(
            "  left out, no such zone map: {}",
            imported.report.unknown_portal_zones.join(", ")
        );
    }
    let runs = dataset
        .dungeons
        .values()
        .filter(|d| d.run.is_some())
        .count();
    println!(
        "dungeons: {}, {} with a run to plan",
        dataset.dungeons.len(),
        runs
    );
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

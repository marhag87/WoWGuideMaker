//! `wgm import`: build a dataset from QuestieDB and an in-game dump.

use std::error::Error;
use std::fs::read_to_string;
use std::fs::write;
use std::path::Path;
use std::path::PathBuf;
use std::time::Instant;

use clap::Args;
use importer::convert::TerrainAreas;
use importer::pipeline;
use importer::pipeline::IssueSummary;
use importer::pipeline::OpenMapSources;
use importer::pipeline::QuestPhases;
use importer::pipeline::Sources;
use importer::pipeline::files;
use model::MapId;
use terrain::adt::Tile;
use terrain::casc::Storage;
use terrain::coords::CHUNK_SIZE;
use terrain::coords::CHUNKS;
use terrain::coords::TILE_SIZE;
use terrain::coords::TILES;
use terrain::wdt::Wdt;
use terrain::wdt::known_wdt;

/// The continents whose terrain gives zones: map id and folder under `World/Maps`.
const CONTINENTS: [(u16, &str); 3] = [(0, "Azeroth"), (1, "Kalimdor"), (2991, "Zephras")];

#[derive(Debug, Args)]
pub struct ImportArgs {
    /// The QuestieDB folder: Questie's release bundle, unpacked in the ignored `cache/questie`
    /// (see docs/data-sources.md), or an installed addon's `Interface/AddOns/QuestieDB`.
    #[arg(long, default_value = "cache/questie/QuestieDB")]
    questie: PathBuf,
    /// The Questie folder, for its quest blacklist: quests QuestieDB has that aren't in Forever
    /// (Season of Discovery's, and those of content phases not out yet, from its
    /// `ContentPhases` files); and its area names, for quests QuestieDB files under an area
    /// only named like their dungeon (Ruins of Lordaeron's). By default the `Questie` folder
    /// next to QuestieDB's (the same release bundle's). Without one that has Forever's phases,
    /// the import stops (unless `--without-questie-addon`).
    #[arg(long)]
    questie_addon: Option<PathBuf>,
    /// Import without Questie's blacklist and Forever's content phases, keeping quests that
    /// aren't in Forever (about 460 more on 2026-12-16): only for looking at QuestieDB itself.
    #[arg(long)]
    without_questie_addon: bool,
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
    /// Hand-made in-world portals and NPC teleports: Rut'theran Village's up to Darnassus and
    /// back, Sanath Lim-yo's up Archmage Xylem's tower and Nyrill's down.
    #[arg(long, default_value = "data/forever/portals.ron")]
    portals: PathBuf,
    /// Quests Forever has that can't be done as QuestieDB describes them, kept out.
    #[arg(long, default_value = "data/forever/hidden_quests.ron")]
    hidden_quests: PathBuf,
    /// Locked doors: their keys are kept, with the quests that give them.
    #[arg(long, default_value = "data/forever/doors.ron")]
    doors: PathBuf,
    /// Objective counts the game reported (`wgm replan --save-counts` adds to it), or Wowhead's.
    #[arg(long, default_value = "data/forever/objective_counts.ron")]
    counts: PathBuf,
    /// Hand-made dungeon runs: what a full clear kills, and the wings run on their own.
    #[arg(long, default_value = "data/forever/dungeons.ron")]
    dungeons: PathBuf,
    /// Factions whose standing opens a way or quests (Timbermaw Hold's tunnels): where characters
    /// start, and what kills give.
    #[arg(long, default_value = "data/forever/reputations.ron")]
    reputations: PathBuf,
    /// Quest XP from elsewhere (Wowhead), for quests QuestieDB has none for.
    #[arg(long, default_value = "data/forever/quest_xp.ron")]
    quest_xp: PathBuf,
    /// Loot chances set by hand where the imported ones are wrong.
    #[arg(long, default_value = "data/forever/drop_rates.ron")]
    drop_rates: PathBuf,
    /// How long quest items last that spoil (the Undamaged Venom Sac: 30 minutes).
    #[arg(long, default_value = "data/forever/item_durations.ron")]
    item_durations: PathBuf,
    /// Items any mob in a level range drops at a very low chance, never farmed.
    #[arg(long, default_value = "data/forever/world_drops.ron")]
    world_drops: PathBuf,
    /// Class trainers that teach only up to a level (the starting areas').
    #[arg(long, default_value = "data/forever/trainers.ron")]
    trainers: PathBuf,
    /// The Battle.net install (the folder with `.build.info` and `Data/`, e.g.
    /// `D:\Games\World of Warcraft`): the continents' terrain names each spot's area, the
    /// game's own zone borders. Without it, zones come from QuestieDB's spawns and the zone
    /// maps alone.
    #[arg(long)]
    client: Option<PathBuf>,
    /// The product in that install.
    #[arg(long, default_value = "wowf")]
    product: String,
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
    let questie_addon = if args.without_questie_addon {
        None
    } else {
        let folder = match (&args.questie_addon, args.questie.parent()) {
            (Some(folder), _) => folder.clone(),
            (None, Some(parent)) => parent.join("Questie"),
            (None, None) => PathBuf::from("Questie"),
        };
        // Older Questie versions, and the other game versions' copies, have no phases for
        // Forever: their blacklist alone lets in quests of phases not out yet.
        if !folder.join(files::QUESTIE_BLACKLIST).is_file()
            || !folder.join(files::QUESTIE_FOREVER_PHASES).is_file()
        {
            return Err(format!(
                "no Questie addon with Forever's content phases at {}: its quest blacklist keeps \
                 out quests that aren't in Forever. Name one with --questie-addon, or import \
                 without it with --without-questie-addon",
                folder.display()
            )
            .into());
        }
        Some(folder)
    };
    let quest_blacklist = match &questie_addon {
        Some(folder) => {
            let path = folder.join(files::QUESTIE_BLACKLIST);
            println!("Questie's quest blacklist: {}", path.display());
            Some(read_file(&path)?)
        }
        None => None,
    };
    // Older Questie versions have no phase files for Forever.
    let quest_phases = match &questie_addon {
        Some(folder)
            if folder.join(files::QUESTIE_ACTIVE_PHASES).is_file()
                && folder.join(files::QUESTIE_FOREVER_PHASES).is_file() =>
        {
            Some(QuestPhases {
                active: read_file(&folder.join(files::QUESTIE_ACTIVE_PHASES))?,
                forever: read_file(&folder.join(files::QUESTIE_FOREVER_PHASES))?,
            })
        }
        _ => None,
    };
    // Every Questie version has them, at the same place.
    let area_names = match &questie_addon {
        Some(folder) => Some(read_file(&folder.join(files::QUESTIE_AREA_NAMES))?),
        None => None,
    };
    let sources = Sources {
        openmap,
        quest_blacklist,
        quest_phases,
        area_names,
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
        starting_standings: if args.questie.join(files::STARTING_STANDINGS).is_file() {
            Some(read(files::STARTING_STANDINGS)?)
        } else {
            None
        },
        dump: read_file(&args.dump)?,
        enclosures: ron::from_str(&read_file(&args.enclosures)?)?,
        travel_spells: ron::from_str(&read_file(&args.travel_spells)?)?,
        transport_factions: ron::from_str(&read_file(&args.transport_factions)?)?,
        portals: ron::from_str(&read_file(&args.portals)?)?,
        counts: ron::from_str(&read_file(&args.counts)?)?,
        hidden_quests: ron::from_str(&read_file(&args.hidden_quests)?)?,
        doors: ron::from_str(&read_file(&args.doors)?)?,
        dungeon_runs: ron::from_str(&read_file(&args.dungeons)?)?,
        reputations: ron::from_str(&read_file(&args.reputations)?)?,
        quest_xp: ron::from_str(&read_file(&args.quest_xp)?)?,
        drop_rates: ron::from_str(&read_file(&args.drop_rates)?)?,
        item_durations: ron::from_str(&read_file(&args.item_durations)?)?,
        world_drops: ron::from_str(&read_file(&args.world_drops)?)?,
        trainers: ron::from_str(&read_file(&args.trainers)?)?,
        terrain: match &args.client {
            Some(client) => terrain_areas(client, &args.product)?,
            None => Vec::new(),
        },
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

/// Every continent's terrain chunks and the area each is part of.
fn terrain_areas(client: &Path, product: &str) -> Result<Vec<TerrainAreas>, Box<dyn Error>> {
    let started = Instant::now();
    let storage = Storage::open(client, product)?;
    let grid = TILES * CHUNKS;
    let edge = (TILES / 2) as f32 * TILE_SIZE;
    let mut continents = Vec::new();
    for (map, folder) in CONTINENTS {
        let wdt = known_wdt(folder).ok_or_else(|| format!("don't know {folder}'s WDT"))?;
        let wdt = Wdt::parse(&storage.read_file(wdt)?)?;
        let mut areas = vec![0; grid * grid];
        for entry in &wdt.tiles {
            let tile = Tile::parse(entry.id, &storage.read_file(entry.root)?)?;
            for row in 0..CHUNKS {
                for column in 0..CHUNKS {
                    let x = usize::from(entry.id.x) * CHUNKS + column;
                    let y = usize::from(entry.id.y) * CHUNKS + row;
                    areas[y * grid + x] = tile.chunk(row, column).area;
                }
            }
        }
        println!("terrain: {folder}, {} tiles", wdt.tiles.len());
        continents.push(TerrainAreas {
            map: MapId(map),
            north: edge,
            west: edge,
            size: CHUNK_SIZE,
            columns: u16::try_from(grid)?,
            areas,
        });
    }
    println!("terrain read in {:.1} s", started.elapsed().as_secs_f32());
    Ok(continents)
}

fn read_file(path: &Path) -> Result<String, Box<dyn Error>> {
    read_to_string(path).map_err(|error| format!("{}: {error}", path.display()).into())
}

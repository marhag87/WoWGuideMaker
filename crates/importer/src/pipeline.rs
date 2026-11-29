//! The whole import: source texts in, dataset and reports out.

use std::collections::BTreeMap;
use std::fmt;

use model::Dataset;
use model::Issue;

use crate::convert;
use crate::convert::ImportReport;
use crate::dump;
use crate::dump::DumpError;
use crate::lua_literal::LuaError;
use crate::openmap;
use crate::questie::QuestieDb;
use crate::questie::QuestieError;
use crate::questie::RawQuestieDb;
use crate::questie::blacklist;
use crate::questie::blacklist::BlacklistError;
use crate::questie::support;

/// Paths of the QuestieDB files the import reads, relative to the QuestieDB addon folder.
pub mod files {
    pub const TOC: &str = "QuestieDB_Forever.toc";
    pub const XP_CLASSIC: &str = "support/Forever/QuestXP/xpDB-classic.lua";
    pub const XP_TRACES: &str = "support/Forever/QuestXP/xpDB-traces.lua";
    pub const ITEM_DROPS: &str = "support/Forever/DropTables/classicItemDrops.lua";
    pub const DROP_CORRECTIONS: &str = "support/Forever/DropTables/itemDropCorrections.lua";
    pub const AREA_TO_UI_MAP: &str = "support/Forever/Zones/areaIdToUiMapId.lua";
    pub const DUNGEONS: &str = "support/Forever/Zones/dungeons.lua";
    pub const INSTANCE_AREAS: &str = "support/Forever/Zones/instanceIdToAreaId.lua";
    pub const ZONE_IDS: &str = "src/corrections/enum/zones.lua";

    /// Relative to the Questie addon folder.
    pub const QUESTIE_BLACKLIST: &str = "Database/Corrections/QuestieQuestBlacklist.lua";

    /// Relative to the OpenMap addon folder.
    pub const OPENMAP_FLIGHTS: &str = "Data/Forever/FlightData.lua";
    pub const OPENMAP_PLACES: &str = "Data/Forever/Places.lua";
}

/// OpenMap's files. See [`files`] for the paths.
pub struct OpenMapSources {
    pub flights: String,
    pub places: String,
    /// `WTF/Account/<account>/SavedVariables/OpenMap.lua`, for measured flight times.
    pub saved_variables: Option<String>,
}

/// The text of every input file. See [`files`] for the QuestieDB paths.
pub struct Sources {
    /// Optional: the full flight network, transports and measured flight times. Without it,
    /// flights come from the dump's recorded hops only.
    pub openmap: Option<OpenMapSources>,
    pub toc: String,
    pub xp_classic: String,
    pub xp_traces: String,
    pub item_drops: String,
    pub drop_corrections: String,
    pub area_to_ui_map: String,
    pub dungeons: String,
    pub instance_areas: String,
    pub zone_ids: String,
    /// Optional: Questie's quest blacklist, for the quests not in Forever that QuestieDB still
    /// has (Season of Discovery's). Without it, every QuestieDB quest may be planned.
    pub quest_blacklist: Option<String>,
    /// `WTF/Account/<account>/SavedVariables/WoWGuideMakerDump.lua`.
    pub dump: String,
    /// Hand-made enclosures (mesas and similar), from `data/forever/enclosures.ron`.
    pub enclosures: Vec<model::Enclosure>,
    /// Hand-made class travel spells (teleports, portals), from
    /// `data/forever/travel_spells.ron`.
    pub travel_spells: Vec<model::TravelSpell>,
    /// Hand-made quest data QuestieDB lacks, from `data/forever/quest_corrections.ron`.
    pub corrections: Vec<model::QuestCorrection>,
    /// Which faction may take each transport route, from
    /// `data/forever/transport_factions.ron`.
    pub transport_factions: Vec<model::TransportFaction>,
    /// Objective counts the game reported, from `data/forever/objective_counts.ron`.
    pub counts: Vec<model::ObservedCount>,
    /// Hand-made dungeon runs (time, kills), from `data/forever/dungeons.ron`.
    pub dungeon_runs: Vec<model::DungeonCorrection>,
}

#[derive(Debug, thiserror::Error)]
pub enum ImportError {
    #[error("QuestieDB: {0}")]
    Questie(#[from] QuestieError),
    #[error("QuestieDB support file {file}: {source}")]
    Support {
        file: &'static str,
        source: LuaError,
    },
    #[error("in-game dump: {0}")]
    Dump(#[from] DumpError),
    #[error("OpenMap: {0}")]
    OpenMap(LuaError),
    #[error("Questie's quest blacklist: {0}")]
    Blacklist(#[from] BlacklistError),
}

pub struct Imported {
    pub dataset: Dataset,
    pub report: ImportReport,
    pub issues: Vec<Issue>,
}

/// Sets each transport's faction from the hand-made routes, in order: both directions, or
/// the one arriving on a map. Returns the routes no transport matches (misspelt, or gone
/// from the data).
pub fn set_transport_factions(
    dataset: &mut model::Dataset,
    routes: &[model::TransportFaction],
) -> Vec<String> {
    let mut unknown = Vec::new();
    for route in routes {
        let mut found = false;
        let matches = |t: &model::Transport| {
            t.route == route.route && route.arriving.is_none_or(|map| t.to.map == map)
        };
        for transport in dataset.transports.iter_mut().filter(|t| matches(t)) {
            transport.faction = route.faction;
            transport.faction_source = Some(route.source);
            found = true;
        }
        if !found {
            unknown.push(route.route.clone());
        }
    }
    unknown
}

pub fn import(sources: &Sources) -> Result<Imported, ImportError> {
    let support_error = |file| move |source| ImportError::Support { file, source };
    let raw = RawQuestieDb::from_toc(&sources.toc)?;
    let questie = QuestieDb::from_raw(&raw);
    let quest_xp = support::quest_xp(&sources.xp_classic, &sources.xp_traces)
        .map_err(support_error(files::XP_TRACES))?;
    let drops = support::drop_rates(&sources.item_drops, &sources.drop_corrections)
        .map_err(support_error(files::ITEM_DROPS))?;
    let area_to_ui_map = support::area_to_ui_map(&sources.area_to_ui_map)
        .map_err(support_error(files::AREA_TO_UI_MAP))?;
    let dungeons = support::dungeons(&sources.dungeons).map_err(support_error(files::DUNGEONS))?;
    let instance_areas = support::instance_areas(&sources.instance_areas, &sources.zone_ids)
        .map_err(support_error(files::INSTANCE_AREAS))?;
    let dump = dump::parse(&sources.dump)?;
    let blacklist = sources
        .quest_blacklist
        .as_deref()
        .map(blacklist::forever)
        .transpose()?;
    let openmap = sources
        .openmap
        .as_ref()
        .map(|openmap| {
            openmap::read(
                &openmap.flights,
                &openmap.places,
                openmap.saved_variables.as_deref(),
            )
        })
        .transpose()
        .map_err(ImportError::OpenMap)?;

    let (dataset, report) = convert::convert(&convert::Inputs {
        openmap: openmap.as_ref(),
        questie: &questie,
        questie_version: raw.version.as_deref(),
        quest_xp: &quest_xp,
        drops: &drops,
        area_to_ui_map: &area_to_ui_map,
        dungeons: &dungeons,
        instance_areas: &instance_areas,
        dungeon_runs: &sources.dungeon_runs,
        dump: &dump,
        corrections: &sources.corrections,
        hidden: &blacklist
            .as_ref()
            .map(|blacklist| blacklist.hidden.clone())
            .unwrap_or_default(),
    });
    let mut dataset = dataset;
    let mut report = report;
    if let Some(blacklist) = blacklist {
        report.blacklist_read = true;
        report.blacklist_not_understood = blacklist.not_understood;
    }
    dataset.enclosures.clone_from(&sources.enclosures);
    dataset.travel_spells.clone_from(&sources.travel_spells);
    report.unknown_transport_routes =
        set_transport_factions(&mut dataset, &sources.transport_factions);
    for observed in &sources.counts {
        let applied = dataset
            .quests
            .get_mut(&observed.quest)
            .and_then(|quest| quest.objectives.get_mut(observed.objective))
            .is_some_and(|objective| {
                objective.set_count(model::Sourced::new(observed.count, model::Source::Log))
            });
        if applied {
            report.observed_counts_applied += 1;
        } else {
            report.observed_counts_unused.push(format!(
                "{} objective {}",
                observed.quest, observed.objective
            ));
        }
    }
    let issues = dataset.validate();
    Ok(Imported {
        dataset,
        report,
        issues,
    })
}

/// Validation issues grouped by kind, with a few examples each.
pub struct IssueSummary<'a>(pub &'a [Issue]);

impl fmt::Display for IssueSummary<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        if self.0.is_empty() {
            return writeln!(f, "validation: no issues");
        }
        let mut groups: BTreeMap<&str, Vec<&Issue>> = BTreeMap::new();
        for issue in self.0 {
            groups.entry(issue.kind()).or_default().push(issue);
        }
        writeln!(f, "validation: {} issues", self.0.len())?;
        for (kind, issues) in groups {
            writeln!(f, "  {kind}: {}", issues.len())?;
            for issue in issues.iter().take(5) {
                writeln!(f, "    {issue}")?;
            }
        }
        Ok(())
    }
}

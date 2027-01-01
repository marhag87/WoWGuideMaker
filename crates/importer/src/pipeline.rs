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
use crate::questie::area_names;
use crate::questie::blacklist;
use crate::questie::blacklist::BlacklistError;
use crate::questie::starting_standings;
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
    pub const SUB_ZONES: &str = "support/Forever/Zones/subZoneToParentZone.lua";
    pub const ZONE_IDS: &str = "src/corrections/enum/zones.lua";
    /// Where characters start with each faction (since QuestieDB 1.1.20).
    pub const STARTING_STANDINGS: &str =
        "support/Forever/StartingReputation/startingReputationForever.lua";

    /// Relative to the Questie addon folder.
    pub const QUESTIE_BLACKLIST: &str = "Database/Corrections/QuestieQuestBlacklist.lua";
    /// Each game's active content phase, and Forever's quests by phase, for the blacklist.
    pub const QUESTIE_ACTIVE_PHASES: &str = "Database/Corrections/ContentPhases/ContentPhases.lua";
    pub const QUESTIE_FOREVER_PHASES: &str = "Database/Corrections/ContentPhases/Forever.lua";
    /// Every area's name, for quests filed under an area named like a dungeon.
    pub const QUESTIE_AREA_NAMES: &str = "Localization/lookups/lookupZones.lua";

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

/// Questie's content phase files (`Database/Corrections/ContentPhases/`).
pub struct QuestPhases {
    /// `ContentPhases.lua`: each game's active phase.
    pub active: String,
    /// `Forever.lua`: Forever's quests by the phase they come out in.
    pub forever: String,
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
    pub sub_zones: String,
    pub zone_ids: String,
    /// Optional: where characters start with each faction, from the client's table, to check
    /// the factions followed against. QuestieDB has it since 1.1.20.
    pub starting_standings: Option<String>,
    /// Optional: Questie's quest blacklist, for the quests not in Forever that QuestieDB still
    /// has (Season of Discovery's). Without it, every QuestieDB quest may be planned.
    pub quest_blacklist: Option<String>,
    /// Optional, with the blacklist: Questie's content phase files, for the quests of phases
    /// Forever hasn't reached (Molten Core's and on), which the blacklist hides on Forever.
    /// Without them, that part of the list isn't understood and those quests are kept.
    pub quest_phases: Option<QuestPhases>,
    /// Optional: Questie's area names, for quests QuestieDB files under an area that only
    /// shares a dungeon's name (Ruins of Lordaeron's, since QuestieDB 1.1.15). Without them,
    /// such quests aren't the dungeon's.
    pub area_names: Option<String>,
    /// `WTF/Account/<account>/SavedVariables/WoWGuideMakerDump.lua`.
    pub dump: String,
    /// Hand-made enclosures (mesas and similar), from `data/forever/enclosures.ron`.
    pub enclosures: Vec<model::Enclosure>,
    /// Hand-made class travel spells (teleports, portals), from
    /// `data/forever/travel_spells.ron`.
    pub travel_spells: Vec<model::TravelSpell>,
    /// Which faction may take each transport route, from
    /// `data/forever/transport_factions.ron`.
    pub transport_factions: Vec<model::TransportFaction>,
    /// Hand-made in-world portals (Rut'theran Village's up to Darnassus), from
    /// `data/forever/portals.ron`.
    pub portals: Vec<model::WorldPortal>,
    /// Objective counts the game reported, from `data/forever/objective_counts.ron`.
    pub counts: Vec<model::ObservedCount>,
    /// Quests kept out by hand, as Questie's blacklist keeps out its own, from
    /// `data/forever/hidden_quests.ron`.
    pub hidden_quests: Vec<model::HiddenQuest>,
    /// Locked doors (the Searing Gorge gate), from `data/forever/doors.ron`: their keys are
    /// kept, with the quests that give them.
    pub doors: Vec<model::LockedDoor>,
    /// Hand-made dungeon runs (kills, wings), from `data/forever/dungeons.ron`.
    pub dungeon_runs: Vec<model::DungeonCorrection>,
    /// Factions whose standing opens a way (Timbermaw Hold's tunnels) or quests (Barkskin
    /// Burrow's), from `data/forever/reputations.ron`: where characters start, and what kills
    /// give.
    pub reputations: Vec<model::Reputation>,
    /// Quest XP from elsewhere where QuestieDB has none, from `data/forever/quest_xp.ron`.
    pub quest_xp: Vec<model::XpCorrection>,
    /// Loot chances set by hand where the imported ones are wrong, from
    /// `data/forever/drop_rates.ron`.
    pub drop_rates: Vec<model::DropCorrection>,
    /// How long quest items last that don't last for good, from
    /// `data/forever/item_durations.ron`.
    pub item_durations: Vec<model::ItemDuration>,
    /// Items any mob in a level range drops at a very low chance, from
    /// `data/forever/world_drops.ron`: their droppers are replaced by
    /// [`model::ItemSource::WorldDrop`].
    pub world_drops: Vec<model::WorldDrop>,
    /// Class trainers that teach only up to a level (the starting areas'), from
    /// `data/forever/trainers.ron`.
    pub trainers: Vec<model::TrainerLimit>,
    /// Optional: the client's terrain areas by continent, for the game's own zone borders.
    /// Without it, zones come from QuestieDB's spawns and the zone maps alone.
    pub terrain: Vec<convert::TerrainAreas>,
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
    #[error("Questie's area names: {0}")]
    AreaNames(LuaError),
}

pub struct Imported {
    pub dataset: Dataset,
    pub report: ImportReport,
    pub issues: Vec<Issue>,
}

/// The dungeons the group finder lists (OpenMap's instances, from the game's tables) that
/// QuestieDB's `dungeons.lua` lacks: Forever's own, The Drowned City or Blackmaw Hold. When
/// `instanceIdToAreaId.lua` lacks the instance too, its area is the one QuestieDB names like it
/// ([`support::area_by_name`]); QuestieDB files the dungeon's quests under that area. A dungeon
/// is added for an area no dungeon has, named as the group finder names it; its entrance is
/// OpenMap's. Returns the dungeons added and the instances whose area wasn't found.
pub fn group_finder_dungeons(
    openmap: &openmap::OpenMapData,
    zone_names: &BTreeMap<String, u16>,
    instance_areas: &mut BTreeMap<u16, u16>,
    dungeons: &mut BTreeMap<u16, support::Dungeon>,
) -> (Vec<String>, Vec<String>) {
    let mut added = Vec::new();
    let mut unmatched = Vec::new();
    for wing in openmap
        .instances
        .iter()
        .flat_map(|instance| &instance.wings)
    {
        let area = match instance_areas.get(&wing.map) {
            Some(&area) => area,
            None => match support::area_by_name(&wing.name, zone_names) {
                Some(area) => {
                    instance_areas.insert(wing.map, area);
                    area
                }
                None => {
                    unmatched.push(format!("{} ({})", wing.name, wing.map));
                    continue;
                }
            },
        };
        let known = dungeons
            .values()
            .any(|dungeon| dungeon.area == area || dungeon.alt_areas.contains(&area));
        if !known {
            dungeons.insert(
                area,
                support::Dungeon {
                    area,
                    name: wing.name.clone(),
                    alt_areas: Vec::new(),
                    parent_zone: 0,
                    entrances: Vec::new(),
                },
            );
            added.push(wing.name.clone());
        }
    }
    (added, unmatched)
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

/// How long a quest item lasts ([`model::ItemDuration`]): one quests collect spoils
/// ([`model::Item::spoils`]); for a quest that only delivers it, it is the time limit, unless
/// its text has one.
fn apply_duration(
    dataset: &mut model::Dataset,
    duration: &model::ItemDuration,
    report: &mut ImportReport,
) {
    let lasts = model::Sourced::new(duration.seconds, duration.source);
    let mut used = false;
    for quest in dataset.quests.values_mut() {
        if quest.objectives.is_empty() && quest.provided_items.contains(&duration.item) {
            used = true;
            if quest.time_limit.is_none() {
                quest.time_limit = Some(lasts);
                report.delivery_limits.push(format!(
                    "{}: {:.0} min",
                    quest.name,
                    lasts.value / 60.0
                ));
            }
        }
    }
    let collected = dataset.quests.values().any(|quest| {
        quest.objectives.iter().any(
            |objective| matches!(objective, model::Objective::Collect { item, .. } if *item == duration.item),
        )
    });
    if collected && let Some(item) = dataset.items.get_mut(&duration.item) {
        item.spoils = Some(lasts);
        report.item_durations_applied += 1;
        used = true;
    }
    if !used {
        report.item_durations_unused.push(duration.item.to_string());
    }
}

/// What quests give with the factions followed ([`model::Reputation`]),
/// from QuestieDB's reputation rewards: Timbermaw Ally's 150 with Timbermaw Hold. Returns how
/// many quests give some.
pub fn add_reputation(dataset: &mut model::Dataset, questie: &QuestieDb) -> usize {
    let followed: Vec<u32> = dataset
        .reputations
        .iter()
        .map(|reputation| reputation.faction.0)
        .collect();
    let mut giving = 0;
    for (id, quest) in &mut dataset.quests {
        let Some(raw) = questie.quests.get(&id.0) else {
            continue;
        };
        quest.rewards.reputation = raw
            .reputation_reward
            .iter()
            .filter(|(faction, _)| followed.contains(faction))
            .map(|(faction, value)| (model::FactionId(*faction), *value))
            .collect();
        if !quest.rewards.reputation.is_empty() {
            giving += 1;
        }
    }
    giving
}

/// Add each hand-made in-world portal as a transport ([`model::TransportKind::Portal`]), its
/// spots on the zone maps turned into world positions. Returns the routes with a zone map the
/// dataset doesn't have, which are left out.
pub fn add_portals(dataset: &mut model::Dataset, portals: &[model::WorldPortal]) -> Vec<String> {
    let mut unknown = Vec::new();
    for portal in portals {
        let world = |spot: &model::ZoneSpot| {
            dataset
                .zones
                .get(&spot.zone)
                .map(|zone| zone.world(spot.at[0], spot.at[1]))
        };
        let (Some(from), Some(to)) = (world(&portal.from), world(&portal.to)) else {
            unknown.push(portal.route.clone());
            continue;
        };
        dataset.transports.push(model::Transport {
            kind: model::TransportKind::Portal,
            route: portal.route.clone(),
            from,
            to,
            faction: portal.faction,
            faction_source: Some(portal.source),
            npc: portal.npc,
            loading_screen: false,
        });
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
    let mut dungeons =
        support::dungeons(&sources.dungeons).map_err(support_error(files::DUNGEONS))?;
    let zone_names =
        support::zone_ids(&sources.zone_ids).map_err(support_error(files::ZONE_IDS))?;
    let mut instance_areas = support::instance_areas(&sources.instance_areas, &zone_names)
        .map_err(support_error(files::INSTANCE_AREAS))?;
    let sub_zones =
        support::sub_zones(&sources.sub_zones).map_err(support_error(files::SUB_ZONES))?;
    let folded = support::fold_sub_dungeons(&mut dungeons, &sub_zones);
    let dump = dump::parse(&sources.dump)?;
    let blacklist = sources
        .quest_blacklist
        .as_deref()
        .map(|source| {
            let phases = sources
                .quest_phases
                .as_ref()
                .map(|phases| blacklist::Phases {
                    active: &phases.active,
                    forever: &phases.forever,
                });
            blacklist::forever(source, phases)
        })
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
    let (added, unmatched) = openmap
        .as_ref()
        .map(|openmap| {
            group_finder_dungeons(openmap, &zone_names, &mut instance_areas, &mut dungeons)
        })
        .unwrap_or_default();
    let area_names = sources
        .area_names
        .as_deref()
        .map(area_names::area_names)
        .transpose()
        .map_err(ImportError::AreaNames)?;
    let named_like_dungeons = area_names
        .as_ref()
        .map(|names| area_names::named_like_dungeons(names, &dungeons))
        .unwrap_or_default();

    let (dataset, report) = convert::convert(&convert::Inputs {
        openmap: openmap.as_ref(),
        questie: &questie,
        questie_version: raw.version.as_deref(),
        quest_xp: &quest_xp,
        drops: &drops,
        area_to_ui_map: &area_to_ui_map,
        sub_zones: &sub_zones,
        terrain: &sources.terrain,
        dungeons: &dungeons,
        named_like_dungeons: &named_like_dungeons,
        instance_areas: &instance_areas,
        dungeon_runs: &sources.dungeon_runs,
        dump: &dump,
        hidden: &blacklist
            .as_ref()
            .map(|blacklist| blacklist.hidden.clone())
            .unwrap_or_default()
            .into_iter()
            .chain(sources.hidden_quests.iter().map(|hidden| hidden.quest.0))
            .collect(),
        keep_npcs: &sources
            .portals
            .iter()
            .filter_map(|portal| portal.npc)
            .map(|npc| npc.0)
            .collect(),
        door_keys: &sources.doors.iter().filter_map(|door| door.key).collect(),
    });
    let mut dataset = dataset;
    let mut report = report;
    report.dungeons_folded = folded.len();
    report.dungeons_added = added;
    report.instances_unmatched = unmatched;
    report.area_names_read = area_names.is_some();
    if let Some(blacklist) = blacklist {
        report.blacklist_read = true;
        report.blacklist_not_understood = blacklist.not_understood;
        report.blacklist_later_phases = blacklist
            .later_phases
            .map(|(phase, quests)| (phase, quests.len()));
        report.blacklist_invasion = blacklist
            .invasion
            .map(|invasion| (invasion.active, invasion.hidden.len()));
    }
    dataset.enclosures.clone_from(&sources.enclosures);
    dataset.travel_spells.clone_from(&sources.travel_spells);
    dataset.reputations.clone_from(&sources.reputations);
    report.quests_with_reputation = add_reputation(&mut dataset, &questie);
    report.starting_standings = sources
        .starting_standings
        .as_deref()
        .map(starting_standings::starting_standings)
        .transpose()
        .map_err(support_error(files::STARTING_STANDINGS))?
        .map(|starts| convert::StartingStandingsCheck {
            followed_elsewhere: starting_standings::followed_elsewhere(&dataset, &starts),
            judged_wrong: starting_standings::judged_wrong(&dataset, &starts),
        });
    report.unknown_transport_routes =
        set_transport_factions(&mut dataset, &sources.transport_factions);
    report.unknown_portal_zones = add_portals(&mut dataset, &sources.portals);
    for observed in &sources.counts {
        let applied = dataset
            .quests
            .get_mut(&observed.quest)
            .and_then(|quest| quest.objectives.get_mut(observed.objective))
            .is_some_and(|objective| {
                objective.set_count(model::Sourced::new(observed.count, observed.source))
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
    for correction in &sources.quest_xp {
        match dataset.quests.get_mut(&correction.quest) {
            Some(quest) => {
                quest.xp = model::Sourced::new(correction.xp, correction.source);
                report.xp_corrections_applied += 1;
            }
            None => report
                .xp_corrections_unused
                .push(correction.quest.to_string()),
        }
    }
    for correction in &sources.drop_rates {
        let chance = dataset.items.get_mut(&correction.item).and_then(|item| {
            item.sources.iter_mut().find_map(|source| match source {
                model::ItemSource::Drop { npc, chance } if *npc == correction.npc => Some(chance),
                _ => None,
            })
        });
        match chance {
            Some(chance) => {
                *chance = model::Sourced::new(
                    model::DropChance::new(correction.chance, correction.samples),
                    correction.source,
                );
                report.drop_corrections_applied += 1;
            }
            None => report
                .drop_corrections_unused
                .push(format!("{} from {}", correction.item, correction.npc)),
        }
    }
    for duration in &sources.item_durations {
        apply_duration(&mut dataset, duration, &mut report);
    }
    for world in &sources.world_drops {
        match dataset.items.get_mut(&world.item) {
            Some(item) => {
                // One the import found itself, too.
                item.sources.retain(|source| {
                    !matches!(
                        source,
                        model::ItemSource::Drop { .. } | model::ItemSource::WorldDrop { .. }
                    )
                });
                item.sources.push(model::ItemSource::WorldDrop {
                    source: model::Source::Manual,
                });
                report.world_drops_applied += 1;
            }
            None => report.world_drops_unused.push(world.item.to_string()),
        }
    }
    for limit in &sources.trainers {
        match dataset.npcs.get_mut(&limit.npc).filter(|npc| {
            npc.name == limit.name
                && npc
                    .services
                    .iter()
                    .any(|service| matches!(service, model::Service::ClassTrainer(_)))
        }) {
            Some(npc) => {
                npc.trains_up_to = Some(model::Sourced::new(limit.level, model::Source::Manual));
                report.trainer_limits_applied += 1;
            }
            None => report
                .trainer_limits_unused
                .push(format!("{} {}", limit.npc, limit.name)),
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::openmap::OpenMapData;
    use crate::openmap::OpenMapInstance;
    use crate::openmap::OpenMapSpot;
    use crate::openmap::OpenMapWing;

    #[test]
    fn what_spoils_is_set_on_the_item_or_as_its_deliverys_limit() {
        let mut data = model::fixture::thornvale();
        let mut report = ImportReport::default();
        let source = model::Source::ClientDb;
        let lasts = |item: u32, seconds: f32| model::ItemDuration {
            item: model::ItemId(item),
            seconds,
            source,
        };
        for duration in [
            // Collected: Ghoul Dust.
            lasts(90315, 1800.0),
            // Only delivered: The Abbess' Letter.
            lasts(90307, 2700.0),
            // Given to work with (Taming the Wolf's rod), and no quest's at all.
            lasts(90314, 600.0),
            lasts(1, 60.0),
        ] {
            apply_duration(&mut data, &duration, &mut report);
        }
        let quest = |id: u32| &data.quests[&model::QuestId(id)];
        assert_eq!(
            data.items[&model::ItemId(90315)].spoils,
            Some(model::Sourced::new(1800.0, source))
        );
        assert_eq!(
            quest(90007).time_limit,
            Some(model::Sourced::new(2700.0, source))
        );
        assert_eq!(quest(90025).time_limit, None);
        assert_eq!(report.item_durations_applied, 1);
        assert_eq!(report.delivery_limits, ["The Abbess' Letter: 45 min"]);
        assert_eq!(report.item_durations_unused.len(), 2);

        // A limit its text names stays.
        let mut data = model::fixture::thornvale();
        let named = model::Sourced::new(600.0, model::Source::Heuristic);
        if let Some(letter) = data.quests.get_mut(&model::QuestId(90007)) {
            letter.time_limit = Some(named);
        }
        apply_duration(&mut data, &lasts(90307, 2700.0), &mut report);
        assert_eq!(data.quests[&model::QuestId(90007)].time_limit, Some(named));
    }

    #[test]
    fn a_dungeon_questie_lacks_comes_from_the_group_finder() {
        let wing = |map: u16, name: &str| OpenMapWing {
            map,
            name: name.to_owned(),
            raid: false,
            min_level: 35,
            max_level: 42,
        };
        let openmap = OpenMapData {
            instances: vec![OpenMapInstance {
                at: OpenMapSpot::Zone(1434, 0.213, 0.278),
                wings: vec![
                    wing(2970, "The Drowned City"),
                    wing(43, "Wailing Caverns"),
                    wing(3333, "Nowhere Known"),
                ],
            }],
            ..OpenMapData::default()
        };
        let names = BTreeMap::from([
            ("THE_DROWNED_CITY".to_owned(), 16550),
            ("WAILING_CAVERNS".to_owned(), 718),
        ]);
        let mut instance_areas = BTreeMap::from([(43, 718)]);
        let mut dungeons = BTreeMap::from([(
            718,
            support::Dungeon {
                area: 718,
                name: "Wailing Caverns".to_owned(),
                alt_areas: Vec::new(),
                parent_zone: 17,
                entrances: Vec::new(),
            },
        )]);
        let (added, unmatched) =
            group_finder_dungeons(&openmap, &names, &mut instance_areas, &mut dungeons);
        assert_eq!(added, ["The Drowned City"]);
        assert_eq!(unmatched, ["Nowhere Known (3333)"]);
        assert_eq!(instance_areas.get(&2970), Some(&16550));
        assert_eq!(dungeons[&16550].name, "The Drowned City");
        assert_eq!(dungeons.len(), 2);
    }
}

//! QuestieDB records + support data + the in-game dump → `model::Dataset`.
//!
//! Everything the converter has to guess is counted in the `ImportReport`, and guessed values
//! carry `Source::Heuristic`.

use std::collections::BTreeMap;
use std::collections::BTreeSet;
use std::fmt;

use model::Class;
use model::Dataset;
use model::DatasetMeta;
use model::DropChance;
use model::DungeonId;
use model::Endpoint;
use model::Faction;
use model::FactionId;
use model::GameObject;
use model::Item;
use model::ItemId;
use model::ItemSource;
use model::LevelRange;
use model::MapId;
use model::NAMED_SPAWNS;
use model::Npc;
use model::NpcId;
use model::ObjectId;
use model::Objective;
use model::Position;
use model::Prerequisites;
use model::Quest;
use model::QuestId;
use model::QuestTag;
use model::Race;
use model::Rank;
use model::Requirements;
use model::Rewards;
use model::Service;
use model::SkillId;
use model::SkillRequirement;
use model::Source;
use model::Sourced;
use model::SpellId;
use model::StandingNeed;
use model::TaxiNode;
use model::TaxiNodeId;
use model::TaxiPath;
use model::Transport;
use model::TransportKind;
use model::UiMapId;
use model::Zone;
use model::ZoneChunks;
use model::ZoneHints;

use crate::dump::ClientDump;
use crate::dump::DumpTaxiNode;
use crate::openmap::OpenMapData;
use crate::openmap::OpenMapSailing;
use crate::openmap::OpenMapSpot;
use crate::openmap::OpenMapTransport;
use crate::questie::QuestieDb;
use crate::questie::counts;
use crate::questie::records::ICON_EVENT;
use crate::questie::records::ICON_INTERACT;
use crate::questie::records::QuestieItem;
use crate::questie::records::QuestieNpc;
use crate::questie::records::QuestieQuest;
use crate::questie::records::ZoneSpawns;
use crate::questie::support::DropOrigin;
use crate::questie::support::DropRates;
use crate::questie::support::Dungeon;
use crate::questie::support::QuestXp;

/// Radius for exploration objectives; Questie only has the point.
const EXPLORE_RADIUS: f32 = 20.0;
/// Words in an end trigger's text that make it an escort, or an NPC's event to stand by
/// through: "Escort Miran to the excavation site", "Protect Kaya", "Defend Shakes O'Breen",
/// "Help Volcor escape the cave", "Melizza Brimbuzzle escorted to safety", "Kernobee Rescue".
const ESCORT_WORDS: [&str; 7] = [
    "escort", "protect", "defend", "escape", "safety", "safely", "rescue",
];
/// Drop chance assumed when Questie lists a drop without a rate. Not for an item a quest starts
/// with or collects that drops from one named mob alone: such an item (Tideress's Befouled
/// Water Globe, Owatanka's Tailspike, Ghostmaw's Fang) is made to drop every time, so it is
/// taken as sure. Guessed at 25%, the planner expected four kills with respawns between, and
/// left such quests out (the player: "There is a named mob you usually kill while doing that.
/// Why isn't that in the plan?"), or sent the player for four Ghostmaws.
const GUESSED_DROP_CHANCE: f32 = 0.25;

/// The rarest drop that counts as a way to get an item a quest needs first
/// ([`model::Quest::needs`]): below it, Wowhead's rates are stray loot (Tazan's Key, 0.02% from
/// Gamon), and the item comes from somewhere the data doesn't say.
const NEED_MIN_DROP: f32 = 0.01;
/// An item this many kinds of mob drop or more, half of them at less than
/// `WORLD_DROP_CHANCE`, is a world drop ([`is_world_drop`]). Wowhead lists some 100 to 200 kinds
/// at most. Of the items quests ask for, the fewest of a world drop is 99 (a Green Hills of
/// Stranglethorn page), and the most of one that isn't, 83 (Tough Wolf Meat, which wolves drop
/// 67 times in 100).
const WORLD_DROP_KINDS: usize = 90;
const WORLD_DROP_CHANCE: f32 = 0.02;
/// An item that starts a quest, from this many kinds of mob outdoors or more without a known
/// rate from any, drops all over its zone, too rarely to count on: OOX-17/TN Distress Beacon,
/// from 61 kinds in Tanaris, and Zul'Farrak's too (the player: "The beacon drops all over the
/// zone, it is not a dungeon thing"). Six items are, the fewest with 33 (An Old History Book);
/// the next has 17 (Brann Bronzebeard's Lost Letter, from Silithus's hives). One from as many
/// kinds inside a single dungeon is that dungeon's: A Crumpled Up Note, in Blackrock Depths.
const ZONE_DROP_KINDS: usize = 30;
/// Quests added by Forever use ids from here up (Classic ids stay below).
const FOREVER_QUEST_IDS: u32 = 90_000;
/// How close (yards) a flight master must stand to a flight node to be matched to it.
const FLIGHT_MASTER_RANGE: f32 = 60.0;
/// Cell size for zone hints, in yards.
const ZONE_HINT_CELL: f32 = 50.0;
/// The client's FactionTemplates of critters, by QuestieDB's `factionID`: 31 the Rabbit's, the
/// Deer's and the Sheep's, 188 the Toad's and the Gazelle's, 190 the Cow's and the Ram's.
/// Quests send players to kill a few of them, but a critter gives no experience: never
/// [`model::Npc::neutral`].
const CRITTER_FACTIONS: [u16; 3] = [31, 188, 190];

/// Zones with spawns on a continent whose terrain was read that no chunk of it is: under
/// ground or indoors ([`ZoneHints::indoors`]), sorted.
fn indoors(terrain: &[ZoneChunks], samples: &[(UiMapId, Position)]) -> Vec<UiMapId> {
    let seen: BTreeSet<UiMapId> = terrain
        .iter()
        .flat_map(|chunks| chunks.rows.iter().flatten())
        .filter_map(|(_, zone)| *zone)
        .collect();
    let maps: BTreeSet<MapId> = terrain.iter().map(|chunks| chunks.map).collect();
    let indoors: BTreeSet<UiMapId> = samples
        .iter()
        .filter(|(zone, position)| maps.contains(&position.map) && !seen.contains(zone))
        .map(|(zone, _)| *zone)
        .collect();
    indoors.into_iter().collect()
}

/// One continent's terrain, read from the client's map data (`wgm import --client`): the area
/// each chunk is part of.
#[derive(Debug, Clone, PartialEq)]
pub struct TerrainAreas {
    pub map: MapId,
    /// World `x` of the grid's north edge and `y` of its west edge: rows run south, columns
    /// east (as in [`ZoneChunks`]).
    pub north: f32,
    pub west: f32,
    /// Chunk size in yards.
    pub size: f32,
    /// Chunks per row.
    pub columns: u16,
    /// Each chunk's area (AreaTable id), row by row from the north west; 0 where there's no
    /// terrain.
    pub areas: Vec<u32>,
}

pub struct Inputs<'a> {
    pub questie: &'a QuestieDb,
    pub questie_version: Option<&'a str>,
    pub quest_xp: &'a BTreeMap<u32, QuestXp>,
    pub drops: &'a DropRates,
    pub area_to_ui_map: &'a BTreeMap<u16, u32>,
    /// Sub-area → the area it is part of (`subZoneToParentZone`), for terrain areas
    /// `area_to_ui_map` doesn't list.
    pub sub_zones: &'a BTreeMap<u16, u16>,
    /// The client's terrain, by continent; empty unless imported with `--client`.
    pub terrain: &'a [TerrainAreas],
    pub dungeons: &'a BTreeMap<u16, Dungeon>,
    /// Areas named like a dungeon that aren't its own, each with that dungeon's area
    /// ([`crate::questie::area_names::named_like_dungeons`]): quests filed under one are the
    /// dungeon's where some of them are done inside it (Ruins of Lordaeron's, under Tirisfal
    /// Glades' area 153), not where none are (Timbermaw's, under area 1216, which Forever
    /// names Blackmaw Hold). Spawns there stay outside.
    pub named_like_dungeons: &'a BTreeMap<u16, u16>,
    /// Instance map id → AreaTable id (`Zones/instanceIdToAreaId.lua`), to match OpenMap's
    /// entrances to the dungeons.
    pub instance_areas: &'a BTreeMap<u16, u16>,
    /// Hand-made dungeon runs (`data/forever/dungeons.ron`).
    pub dungeon_runs: &'a [model::DungeonCorrection],
    pub dump: &'a ClientDump,
    /// Flight network, transports and measured flight times; optional.
    pub openmap: Option<&'a OpenMapData>,
    /// Quests Questie hides on Forever (its quest blacklist): not in the game.
    pub hidden: &'a BTreeSet<u32>,
    /// NPCs to keep though no quest needs them: those hand-made portals name (Nyrill, who
    /// teleports down from Archmage Xylem's tower), for guides to name.
    pub keep_npcs: &'a BTreeSet<u32>,
    /// The keys of locked doors (`data/forever/doors.ron`): kept, with the quests that give
    /// them as their rewards (At Last!'s Key to Searing Gorge).
    pub door_keys: &'a BTreeSet<ItemId>,
}

/// OpenMap's MIT licence, which must travel with any dataset that includes its flight
/// network, transports or flight times.
pub const OPENMAP_LICENSE: &str = include_str!("../../../licenses/OpenMap-MIT.txt");

/// What an objective asks of a creature QuestieDB marks friendly to the quest's faction.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Role {
    Kill,
    Talk,
    UseOn,
}

/// How the client's starting standings compare with the factions followed
/// ([`crate::questie::starting_standings`]).
#[derive(Debug, Default, Clone, PartialEq)]
pub struct StartingStandingsCheck {
    /// Factions followed that start elsewhere in the client.
    pub followed_elsewhere: Vec<String>,
    /// Quests asking for a standing of a faction that isn't followed and doesn't start Neutral.
    pub judged_wrong: Vec<String>,
}

/// The names, or "none".
fn some_or_none(names: &[String]) -> String {
    if names.is_empty() {
        "none".to_owned()
    } else {
        names.join(", ")
    }
}

/// What the converter skipped or guessed.
#[derive(Debug, Default, Clone, PartialEq)]
pub struct ImportReport {
    pub quests_imported: usize,
    /// Repeatable quests kept as a step of another quest ([`Quest::parent`]): Witch Doctor
    /// Unbagwa's Stranglethorn Fever, for Mokk the Savage.
    pub child_quests: usize,
    /// Repeatable quests left out, steps of a quest left out among them.
    pub skipped_repeatable: usize,
    pub skipped_unplayable: usize,
    /// Event quests (holidays, world events that aren't running), and quests that need one
    /// first.
    pub skipped_events: usize,
    /// Quests Questie's blacklist hides on Forever, and quests that need one first.
    pub skipped_hidden: usize,
    /// Whether Questie's blacklist was read, and its entries this couldn't evaluate.
    pub blacklist_read: bool,
    pub blacklist_not_understood: Vec<String>,
    /// Forever's content phase, and how many quests of later phases the blacklist hides.
    pub blacklist_later_phases: Option<(i64, usize)>,
    /// Whether the Scourge Invasion is on for Forever, and how many of its quests the
    /// blacklist hides while it is off.
    pub blacklist_invasion: Option<(bool, usize)>,
    /// Ids of imported quests with no XP data.
    pub quests_without_xp: Vec<u32>,
    pub levels_raised_to_min: usize,
    /// Quests without a race mask kept to one faction, by a reputation only it can earn.
    pub factions_from_reputation: usize,
    /// Quests needing a standing: to take them (at least, or at most) or to hand them in (a
    /// reputation objective).
    pub standing_needs: usize,
    /// Creature objectives whose target is friendly: speak with, not kill.
    pub talk_objectives: usize,
    /// Targets marked friendly that the text asks to kill: kills.
    pub friendly_kills: usize,
    /// Targets marked friendly the text asks for several of without killing (heal 5, free
    /// 15): used on, not talked to.
    pub friendly_uses: usize,
    /// Creature objectives marked as interactions: use an item on it (tame it), not kill.
    pub use_on_objectives: usize,
    /// Creature objectives marked as events at a hidden marker: a place to go, using the
    /// quest's item there if it gives one (Valuable Vantages' vials), not a kill or a talk.
    pub event_visits: usize,
    /// Quests not marked elite that need elite kills (every target, or every dropper of a
    /// needed item, is elite): marked elite, for groups of 2.
    pub elite_by_targets: usize,
    pub counts_from_name: usize,
    pub counts_from_single_number: usize,
    pub counts_defaulted: usize,
    /// NPCs friendly to both factions that quests send players to fight: neutral beasts
    /// ([`model::Npc::neutral`]), and critters left out of them.
    pub neutral_mobs: usize,
    pub neutral_critters: usize,
    pub dangling_references_removed: usize,
    pub spawns_placed: usize,
    /// Spawns listed twice at exactly the same spot, kept once.
    pub spawns_duplicate: usize,
    pub spawns_at_dungeon_entrance: usize,
    pub spawns_unplaced: usize,
    /// Dungeons imported, those whose entrance is OpenMap's portal (else QuestieDB's), and
    /// those with a hand-made run.
    pub dungeons: usize,
    pub dungeon_portals: usize,
    pub dungeon_runs: usize,
    /// Targets of dungeon quests with no spawns anywhere (Lady Anacondra), taken to be inside.
    pub dungeon_spawnless: usize,
    /// Wings imported as dungeons of their own (Scarlet Monastery's).
    pub dungeon_wings: usize,
    /// Hand-made runs whose dungeon is missing or named differently.
    pub dungeon_runs_unmatched: Vec<String>,
    /// Areas `dungeons.lua` lists as dungeons of their own that are part of another (Dire
    /// Maul's), folded into it.
    pub dungeons_folded: usize,
    /// Dungeons the group finder lists that QuestieDB lacks, added; and group-finder
    /// instances whose area wasn't found.
    pub dungeons_added: Vec<String>,
    pub instances_unmatched: Vec<String>,
    /// Questie's area names were read; and the dungeons' quests filed under an area only named
    /// like the dungeon, by dungeon and area (Ruins of Lordaeron's 13, under area 153).
    pub area_names_read: bool,
    pub dungeon_quests_named_like: BTreeMap<String, usize>,
    /// Areas named like a dungeon whose quests are all done outside it, left out, with how
    /// many quests are filed there (Blackmaw Hold's area 1216, Timbermaw's).
    pub named_like_worked_outside: BTreeMap<String, usize>,
    /// Observed objective counts (`data/forever/objective_counts.ron`) applied.
    pub observed_counts_applied: usize,
    /// Observed counts that matched no objective that has a count: stale entries.
    pub observed_counts_unused: Vec<String>,
    /// Quest XP from elsewhere (`data/forever/quest_xp.ron`) applied, and entries naming no
    /// quest in the dataset.
    pub xp_corrections_applied: usize,
    pub xp_corrections_unused: Vec<String>,
    /// Loot chances set by hand (`data/forever/drop_rates.ron`) applied, and entries naming
    /// no item dropped by that NPC.
    pub drop_corrections_applied: usize,
    pub drop_corrections_unused: Vec<String>,
    /// Items that spoil (`data/forever/item_durations.ron`) set on those quests collect, the
    /// quests whose time limit they are (those that only deliver one), and entries neither
    /// uses.
    pub item_durations_applied: usize,
    pub delivery_limits: Vec<String>,
    pub item_durations_unused: Vec<String>,
    /// World drops marked by hand (`data/forever/world_drops.ron`) applied, and entries
    /// naming no item in the dataset.
    pub world_drops_applied: usize,
    pub world_drops_unused: Vec<String>,
    /// Trainers' limits set by hand (`data/forever/trainers.ron`) applied, and entries naming
    /// no class trainer of that name in the dataset.
    pub trainer_limits_applied: usize,
    pub trainer_limits_unused: Vec<String>,
    /// Questie zones whose spawns couldn't be placed, with spawn counts.
    pub unplaced_zones: BTreeMap<u16, usize>,
    /// Droppers without a rate, given the item's lowest known rate.
    pub guessed_drop_rates_from_other_npcs: usize,
    /// Droppers without a rate for items with no known rates at all.
    pub guessed_drop_rates_default: usize,
    /// Items a quest starts with or collects that one named mob alone drops, with no known
    /// rate: taken as sure.
    pub guessed_sure_named_drops: usize,
    /// Drop sources naming NPCs or objects QuestieDB doesn't have.
    pub unknown_drop_sources_skipped: usize,
    pub vendor_sources: usize,
    /// Items any mob in a level range may drop ([`is_world_drop`]), never farmed.
    pub world_drops_found: Vec<String>,
    /// Items players sell at the Auction House ([`is_auctioned`]).
    pub auctioned_items: usize,
    /// Items quests need first that they don't give ([`model::Quest::needs`]): kept, and left
    /// out for having no source in the data (handed over by someone, or from a container).
    pub needs_kept: usize,
    pub needs_without_source: usize,
    pub flight_masters_matched: usize,
    pub flight_masters_unmatched: usize,
    /// Reverse direction of a recorded hop, added because routes run both ways.
    pub reverse_flight_hops_added: usize,
    /// Recorded hops naming a node the dump has no position for.
    pub flight_hops_unknown_node: usize,
    /// Whether flights came from OpenMap (else from the dump's recorded hops).
    pub flights_from_openmap: bool,
    /// Nodes the dump has but OpenMap doesn't.
    pub flight_nodes_only_in_dump: usize,
    /// OpenMap flight times matched to a path, and ones that matched none.
    pub measured_flight_times: usize,
    pub unmatched_flight_times: usize,
    /// Median of length / time over paths with a measured time, in yards per second.
    pub measured_flight_speed: Option<f32>,
    /// Hops our dump recorded that OpenMap's network lacks. Non-zero means OpenMap is stale.
    pub dump_hops_missing_from_openmap: usize,
    pub transports: usize,
    /// Hand-made transport factions whose route no transport has.
    pub unknown_transport_routes: Vec<String>,
    /// Hand-made portals left out: a zone map they name isn't in the dataset.
    pub unknown_portal_zones: Vec<String>,
    /// Quests giving reputation with a faction followed (Timbermaw Hold, Barkskin Burrow).
    pub quests_with_reputation: usize,
    /// The client's starting standings, compared with the factions followed
    /// ([`crate::questie::starting_standings`]): None without them (before QuestieDB 1.1.20).
    pub starting_standings: Option<StartingStandingsCheck>,
    /// Placed spawns whose QuestieDB zone has a zone map, and how many of them
    /// `Dataset::zone_at` puts back in that zone.
    pub zone_lookup_checked: usize,
    pub zone_lookup_agreed: usize,
    pub zone_hint_cells: usize,
    /// The terrain's zones (`--client`): continents read, and the runs of chunks kept.
    pub terrain_continents: usize,
    pub terrain_zone_runs: usize,
    /// Placed spawns on a terrain chunk with a zone, and how many of them QuestieDB puts in
    /// that zone.
    pub terrain_zone_checked: usize,
    pub terrain_zone_agreed: usize,
    /// Terrain areas no zone map owns, with their chunks, commonest first (a few).
    pub terrain_areas_unowned: Vec<(u32, usize)>,
    /// Zones the terrain doesn't see (under ground or indoors): [`ZoneHints::indoors`].
    pub zones_indoors: Vec<String>,
    /// Where the held-out check finds another zone than QuestieDB's: QuestieDB's zone, the one
    /// found, and how many spawns, commonest first (a few).
    pub zone_lookup_disagreements: Vec<(String, String, usize)>,
    /// Quests whose text gives a time limit: id, name, seconds.
    pub timed_quests: Vec<(u32, String, f32)>,
    /// Forever's quests asking for work QuestieDB doesn't list ([`QuestTag::UnknownWork`]).
    pub unknown_work: Vec<(u32, String)>,
    /// Books picked up and handed in, nothing accepted ([`QuestTag::HandIn`]).
    pub hand_ins: Vec<(u32, String)>,
    /// Quests whose end trigger is an escort (see `is_escort`): id, name.
    pub escorts: Vec<(u32, String)>,
    /// Breadcrumbs made unavailable by the quest they lead to (`exclusive_with`).
    pub breadcrumbs: usize,
}

impl fmt::Display for ImportReport {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        writeln!(
            f,
            "quests: {} imported ({} of them steps of another quest), {} repeatable skipped, {} \
             unplayable skipped, {} event skipped, {} hidden by Questie's blacklist, {} levels \
             raised to their min level, {} kept to one faction by their reputation",
            self.quests_imported,
            self.child_quests,
            self.skipped_repeatable,
            self.skipped_unplayable,
            self.skipped_events,
            self.skipped_hidden,
            self.levels_raised_to_min,
            self.factions_from_reputation
        )?;
        if !self.blacklist_read {
            writeln!(
                f,
                "Questie's quest blacklist not read: quests not in Forever (Season of Discovery's) \
                 may be planned"
            )?;
        }
        if let Some((phase, quests)) = self.blacklist_later_phases {
            writeln!(
                f,
                "Questie's content phases: Forever in phase {phase}, {quests} quests of later \
                 phases hidden (Molten Core's and on)"
            )?;
        }
        match self.blacklist_invasion {
            Some((false, quests)) => writeln!(
                f,
                "Questie's Scourge Invasion: off on Forever, {quests} of its quests hidden"
            )?,
            Some((true, _)) => writeln!(
                f,
                "Questie's Scourge Invasion: running on Forever, its quests kept"
            )?,
            None => {}
        }
        if !self.blacklist_not_understood.is_empty() {
            writeln!(
                f,
                "Questie's blacklist entries not understood (their quests kept): {}",
                self.blacklist_not_understood.join("; ")
            )?;
        }
        let forever_new = self
            .quests_without_xp
            .iter()
            .filter(|&&id| id >= FOREVER_QUEST_IDS)
            .count();
        let examples: Vec<String> = self
            .quests_without_xp
            .iter()
            .take(10)
            .map(ToString::to_string)
            .collect();
        writeln!(
            f,
            "quests without XP: {} ({forever_new} with Forever ids >= {FOREVER_QUEST_IDS}), e.g. {}",
            self.quests_without_xp.len(),
            examples.join(", ")
        )?;
        writeln!(
            f,
            "objectives: {} talk to a friendly NPC ({} friendly but to kill, {} friendly to use \
             on several), {} use an item on a creature, {} visit a marker; counts (all \
             heuristic): {} from name, {} from the only number, {} defaulted to 1; {} quests \
             need a standing",
            self.talk_objectives,
            self.friendly_kills,
            self.friendly_uses,
            self.use_on_objectives,
            self.event_visits,
            self.counts_from_name,
            self.counts_from_single_number,
            self.counts_defaulted,
            self.standing_needs
        )?;
        writeln!(
            f,
            "quests marked elite because they need elite kills: {}",
            self.elite_by_targets
        )?;
        writeln!(
            f,
            "breadcrumbs closed once their quest is taken: {}",
            self.breadcrumbs
        )?;
        writeln!(
            f,
            "references to skipped quests removed: {}",
            self.dangling_references_removed
        )?;
        writeln!(
            f,
            "neutral mobs (friendly to both, fought for quests): {} ({} critters left out)",
            self.neutral_mobs, self.neutral_critters
        )?;
        writeln!(
            f,
            "spawns: {} placed ({} duplicates dropped), {} placed at dungeon entrances, {} unplaced",
            self.spawns_placed,
            self.spawns_duplicate,
            self.spawns_at_dungeon_entrance,
            self.spawns_unplaced
        )?;
        writeln!(
            f,
            "dungeons: {} ({} entered at OpenMap's portal, {} wings run on their own), {} with a \
             run, {} spawnless targets of their quests taken to be inside{}",
            self.dungeons,
            self.dungeon_portals,
            self.dungeon_wings,
            self.dungeon_runs,
            self.dungeon_spawnless,
            if self.dungeon_runs_unmatched.is_empty() {
                String::new()
            } else {
                format!(
                    "; runs matching no dungeon: {}",
                    self.dungeon_runs_unmatched.join(", ")
                )
            }
        )?;
        writeln!(
            f,
            "dungeons from QuestieDB's parts folded into their dungeon: {}; added from the group \
             finder: {}; group-finder instances without an area: {}",
            self.dungeons_folded,
            if self.dungeons_added.is_empty() {
                "none".to_owned()
            } else {
                self.dungeons_added.join(", ")
            },
            if self.instances_unmatched.is_empty() {
                "none".to_owned()
            } else {
                self.instances_unmatched.join(", ")
            }
        )?;
        writeln!(
            f,
            "dungeon quests filed under another area of the dungeon's name: {}",
            if !self.area_names_read {
                "Questie's area names not read".to_owned()
            } else if self.dungeon_quests_named_like.is_empty() {
                "none".to_owned()
            } else {
                self.dungeon_quests_named_like
                    .iter()
                    .map(|(dungeon, quests)| format!("{dungeon} {quests}"))
                    .collect::<Vec<_>>()
                    .join(", ")
            }
        )?;
        if !self.named_like_worked_outside.is_empty() {
            writeln!(
                f,
                "  left out, their quests all done outside the dungeon: {}",
                self.named_like_worked_outside
                    .iter()
                    .map(|(area, quests)| format!("{area} {quests}"))
                    .collect::<Vec<_>>()
                    .join(", ")
            )?;
        }
        writeln!(
            f,
            "observed objective counts: {} applied, {} unused{}",
            self.observed_counts_applied,
            self.observed_counts_unused.len(),
            if self.observed_counts_unused.is_empty() {
                String::new()
            } else {
                format!(" ({})", self.observed_counts_unused.join("; "))
            }
        )?;
        writeln!(
            f,
            "quest XP from elsewhere: {} applied, {} unused{}",
            self.xp_corrections_applied,
            self.xp_corrections_unused.len(),
            if self.xp_corrections_unused.is_empty() {
                String::new()
            } else {
                format!(" ({})", self.xp_corrections_unused.join(", "))
            }
        )?;
        writeln!(
            f,
            "loot chances set by hand: {} applied, {} unused{}",
            self.drop_corrections_applied,
            self.drop_corrections_unused.len(),
            if self.drop_corrections_unused.is_empty() {
                String::new()
            } else {
                format!(" ({})", self.drop_corrections_unused.join(", "))
            }
        )?;
        writeln!(
            f,
            "items that spoil: {} collected, {} deliveries limited by theirs ({}), {} unused{}",
            self.item_durations_applied,
            self.delivery_limits.len(),
            self.delivery_limits.join(", "),
            self.item_durations_unused.len(),
            if self.item_durations_unused.is_empty() {
                String::new()
            } else {
                format!(" ({})", self.item_durations_unused.join(", "))
            }
        )?;
        writeln!(
            f,
            "world drops marked by hand: {} applied, {} unused{}",
            self.world_drops_applied,
            self.world_drops_unused.len(),
            if self.world_drops_unused.is_empty() {
                String::new()
            } else {
                format!(" ({})", self.world_drops_unused.join(", "))
            }
        )?;
        writeln!(
            f,
            "trainers' limits set by hand: {} applied, {} unused{}",
            self.trainer_limits_applied,
            self.trainer_limits_unused.len(),
            if self.trainer_limits_unused.is_empty() {
                String::new()
            } else {
                format!(" ({})", self.trainer_limits_unused.join(", "))
            }
        )?;
        if !self.escorts.is_empty() {
            let names: Vec<String> = self
                .escorts
                .iter()
                .take(10)
                .map(|(id, name)| format!("{name} ({id})"))
                .collect();
            writeln!(
                f,
                "escorts (from the end trigger's text): {}, e.g. {}",
                self.escorts.len(),
                names.join(", ")
            )?;
        }
        if !self.unknown_work.is_empty() {
            let names: Vec<String> = self
                .unknown_work
                .iter()
                .map(|(id, name)| format!("{name} ({id})"))
                .collect();
            writeln!(
                f,
                "quests asking for work QuestieDB doesn't list (Forever's, no objectives, handed \
                 in where taken; never planned): {}: {}",
                names.len(),
                names.join(", ")
            )?;
        }
        if !self.hand_ins.is_empty() {
            let names: Vec<String> = self
                .hand_ins
                .iter()
                .take(5)
                .map(|(id, name)| format!("{name} ({id})"))
                .collect();
            writeln!(
                f,
                "books picked up and handed in, nothing accepted: {}, e.g. {}",
                self.hand_ins.len(),
                names.join(", ")
            )?;
        }
        if !self.timed_quests.is_empty() {
            let names: Vec<String> = self
                .timed_quests
                .iter()
                .map(|(id, name, seconds)| format!("{name} ({id}, {:.0} min)", seconds / 60.0))
                .collect();
            writeln!(
                f,
                "timed quests (limit read from the text): {}: {}",
                names.len(),
                names.join(", ")
            )?;
        }
        if self.zone_lookup_checked > 0 {
            writeln!(
                f,
                "  zone hints: {} cells; held-out check: {} of {} spawns ({:.1}%) get \
                 QuestieDB's zone back",
                self.zone_hint_cells,
                self.zone_lookup_agreed,
                self.zone_lookup_checked,
                100.0 * self.zone_lookup_agreed as f64 / self.zone_lookup_checked as f64
            )?;
            if !self.zone_lookup_disagreements.is_empty() {
                let pairs: Vec<String> = self
                    .zone_lookup_disagreements
                    .iter()
                    .map(|(questie, found, spawns)| format!("{questie} → {found} ({spawns})"))
                    .collect();
                writeln!(
                    f,
                    "    QuestieDB's zone → the one found (spawns), commonest first: {}",
                    pairs.join(", ")
                )?;
            }
        }
        if self.terrain_continents > 0 {
            writeln!(
                f,
                "  terrain zones: {} continents, {} runs of chunks; QuestieDB agrees for {} of {} \
                 spawns on them ({:.1}%)",
                self.terrain_continents,
                self.terrain_zone_runs,
                self.terrain_zone_agreed,
                self.terrain_zone_checked,
                100.0 * self.terrain_zone_agreed as f64 / self.terrain_zone_checked.max(1) as f64
            )?;
            if !self.terrain_areas_unowned.is_empty() {
                let areas: Vec<String> = self
                    .terrain_areas_unowned
                    .iter()
                    .map(|(area, chunks)| format!("{area} ({chunks})"))
                    .collect();
                writeln!(
                    f,
                    "    areas no zone map owns (chunks), commonest first: {}",
                    areas.join(", ")
                )?;
            }
            if !self.zones_indoors.is_empty() {
                writeln!(
                    f,
                    "    zones no chunk is (under ground or indoors), by their spawns: {}",
                    self.zones_indoors.join(", ")
                )?;
            }
        }
        if !self.unplaced_zones.is_empty() {
            let mut zones: Vec<(&u16, &usize)> = self.unplaced_zones.iter().collect();
            zones.sort_by(|a, b| b.1.cmp(a.1).then(a.0.cmp(b.0)));
            let top: Vec<String> = zones
                .iter()
                .take(15)
                .map(|(zone, count)| format!("{zone} ({count})"))
                .collect();
            writeln!(f, "  unplaced zones, most spawns first: {}", top.join(", "))?;
        }
        writeln!(
            f,
            "item sources: {} vendors; guessed drop rates: {} from the item's other droppers, {} \
             quest items one named mob drops taken as sure, {} defaulted to \
             {GUESSED_DROP_CHANCE}; {} \
             drops from unknown NPCs or objects skipped",
            self.vendor_sources,
            self.guessed_drop_rates_from_other_npcs,
            self.guessed_sure_named_drops,
            self.guessed_drop_rates_default,
            self.unknown_drop_sources_skipped
        )?;
        writeln!(
            f,
            "world drops, never farmed: {}; items sold at the Auction House: {}",
            self.world_drops_found.join(", "),
            self.auctioned_items
        )?;
        writeln!(
            f,
            "items quests need first: {} kept, {} without a source left out",
            self.needs_kept, self.needs_without_source
        )?;
        writeln!(
            f,
            "flight masters: {} matched to nodes, {} unmatched",
            self.flight_masters_matched, self.flight_masters_unmatched
        )?;
        if self.flights_from_openmap {
            let speed = self
                .measured_flight_speed
                .map_or("unknown".to_owned(), |speed| format!("{speed:.1} yd/s"));
            writeln!(
                f,
                "flights from OpenMap: {} measured times attached ({} unmatched), median speed \
                 {speed}; {} nodes only in the dump; {} dump hops missing from OpenMap; {} \
                 transports",
                self.measured_flight_times,
                self.unmatched_flight_times,
                self.flight_nodes_only_in_dump,
                self.dump_hops_missing_from_openmap,
                self.transports
            )?;
            if !self.unknown_transport_routes.is_empty() {
                writeln!(
                    f,
                    "transport factions for routes no transport has: {}",
                    self.unknown_transport_routes.join(", ")
                )?;
            }
            writeln!(
                f,
                "reputation with the factions followed: {} quests give some",
                self.quests_with_reputation
            )?;
            match &self.starting_standings {
                Some(check) => writeln!(
                    f,
                    "  starting standings from the client: followed elsewhere: {}; asked of a \
                     faction not followed that isn't Neutral at the start (add it to \
                     reputations.ron): {}",
                    some_or_none(&check.followed_elsewhere),
                    some_or_none(&check.judged_wrong)
                )?,
                None => writeln!(
                    f,
                    "  starting standings from the client: not in this QuestieDB"
                )?,
            }
            Ok(())
        } else {
            writeln!(
                f,
                "flights from the dump: {} reverse hops added, {} with unknown nodes skipped; \
                 no transports (needs OpenMap)",
                self.reverse_flight_hops_added, self.flight_hops_unknown_node
            )
        }
    }
}

pub fn convert(inputs: &Inputs<'_>) -> (Dataset, ImportReport) {
    let mut converter = Converter::new(inputs);
    let dataset = converter.run();
    (dataset, converter.report)
}

struct Converter<'a> {
    inputs: &'a Inputs<'a>,
    /// Dungeon by any of its area ids.
    dungeon_areas: BTreeMap<u16, &'a Dungeon>,
    /// Where each dungeon (by its area) is entered; see [`Converter::dungeon_entrances`].
    entrances: BTreeMap<u16, Vec<Position>>,
    /// NPCs and objects with spawns inside each dungeon, and its quests (QuestieDB ids).
    inside_npcs: BTreeMap<u16, BTreeSet<u32>>,
    inside_objects: BTreeMap<u16, BTreeSet<u32>>,
    dungeon_quests: BTreeMap<u16, BTreeSet<u32>>,
    /// Areas only named like a dungeon whose quests are its ([`Inputs::named_like_dungeons`]).
    named_like: BTreeMap<u16, &'a Dungeon>,
    /// Each placed spawn with the zone map QuestieDB says it is in, to check `zone_at`.
    zone_samples: Vec<(UiMapId, Position)>,
    /// The quests each breadcrumb leads to, from both sides of QuestieDB's breadcrumb fields:
    /// the breadcrumb's `breadcrumbForQuestId` and the target's `breadcrumbs`.
    breadcrumb_targets: BTreeMap<u32, BTreeSet<u32>>,
    /// Items a quest starts with (QuestieDB's quests' `startedBy`, items' `startQuest`) or
    /// collects, with the names of those quests.
    quest_items: BTreeMap<u32, BTreeSet<&'a str>>,
    report: ImportReport,
}

impl<'a> Converter<'a> {
    fn new(inputs: &'a Inputs<'a>) -> Self {
        let mut dungeon_areas = BTreeMap::new();
        for dungeon in inputs.dungeons.values() {
            dungeon_areas.insert(dungeon.area, dungeon);
            for &area in &dungeon.alt_areas {
                dungeon_areas.insert(area, dungeon);
            }
        }
        let mut breadcrumb_targets: BTreeMap<u32, BTreeSet<u32>> = BTreeMap::new();
        let mut quest_items: BTreeMap<u32, BTreeSet<&str>> = BTreeMap::new();
        for item in inputs.questie.items.values() {
            if let Some(quest) = item
                .start_quest
                .and_then(|id| inputs.questie.quests.get(&id))
            {
                quest_items
                    .entry(item.id)
                    .or_default()
                    .insert(quest.name.as_str());
            }
        }
        for quest in inputs.questie.quests.values() {
            let wanted = quest.objectives.items.iter().map(|target| target.id);
            for item in quest.started_by.items.iter().copied().chain(wanted) {
                quest_items
                    .entry(item)
                    .or_default()
                    .insert(quest.name.as_str());
            }
            if let Some(target) = quest.breadcrumb_for {
                breadcrumb_targets
                    .entry(quest.id)
                    .or_default()
                    .insert(target);
            }
            for &breadcrumb in &quest.breadcrumbs {
                breadcrumb_targets
                    .entry(breadcrumb)
                    .or_default()
                    .insert(quest.id);
            }
        }
        // An area only named like a dungeon is it where quests filed under it are done inside:
        // Ruins of Lordaeron's (153), not Timbermaw's area that Forever names Blackmaw Hold
        // (1216), where Deadwood of the North and Winterfall Activity are filed.
        let mut named_like = BTreeMap::new();
        let mut named_like_worked_outside = BTreeMap::new();
        for (&area, dungeon) in inputs.named_like_dungeons {
            let Some(dungeon) = inputs.dungeons.get(dungeon) else {
                continue;
            };
            let filed: Vec<&QuestieQuest> = inputs
                .questie
                .quests
                .values()
                .filter(|quest| quest.zone_or_sort == i32::from(area))
                .collect();
            if filed
                .iter()
                .any(|quest| worked_inside(inputs.questie, quest, dungeon))
            {
                named_like.insert(area, dungeon);
            } else if !filed.is_empty() {
                named_like_worked_outside
                    .insert(format!("{} (area {area})", dungeon.name), filed.len());
            }
        }
        Self {
            inputs,
            dungeon_areas,
            entrances: BTreeMap::new(),
            inside_npcs: BTreeMap::new(),
            inside_objects: BTreeMap::new(),
            dungeon_quests: BTreeMap::new(),
            named_like,
            zone_samples: Vec::new(),
            breadcrumb_targets,
            quest_items,
            report: ImportReport {
                named_like_worked_outside,
                ..ImportReport::default()
            },
        }
    }

    fn run(&mut self) -> Dataset {
        let questie = self.inputs.questie;
        let mut dataset = Dataset {
            meta: DatasetMeta {
                name: "WoW Forever".to_owned(),
                version: format!(
                    "QuestieDB {}, client {}",
                    self.inputs.questie_version.unwrap_or("unknown"),
                    self.inputs.dump.build.as_deref().unwrap_or("unknown")
                ),
                description: if self.inputs.openmap.is_some() {
                    "Imported from QuestieDB, an in-game WoWGuideMakerDump and OpenMap \
                     (https://github.com/openmap-world/openmap)."
                        .to_owned()
                } else {
                    "Imported from QuestieDB and an in-game WoWGuideMakerDump.".to_owned()
                },
                notices: self
                    .inputs
                    .openmap
                    .map(|_| format!("OpenMap flight data:\n\n{OPENMAP_LICENSE}"))
                    .into_iter()
                    .collect(),
            },
            ..Dataset::default()
        };

        self.entrances = self.dungeon_entrances();
        let mut events = BTreeSet::new();
        let mut hidden = BTreeSet::new();
        for quest in questie.quests.values() {
            if quest.is_event() {
                events.insert(QuestId(quest.id));
                continue;
            }
            if self.inputs.hidden.contains(&quest.id) {
                hidden.insert(QuestId(quest.id));
                continue;
            }
            if let Some(converted) = self.quest(quest) {
                dataset.quests.insert(converted.id, converted);
            }
        }
        self.drop_follow_ups(&mut dataset, &mut events);
        self.drop_follow_ups(&mut dataset, &mut hidden);
        // A step of a quest left out (Hallow's End's tricks, for its treats) goes with it.
        let orphans: Vec<QuestId> = dataset
            .quests
            .values()
            .filter(|quest| {
                quest
                    .parent
                    .is_some_and(|parent| !dataset.quests.contains_key(&parent))
            })
            .map(|quest| quest.id)
            .collect();
        for id in &orphans {
            dataset.quests.remove(id);
        }
        self.report.skipped_repeatable += orphans.len();
        self.report.child_quests = dataset
            .quests
            .values()
            .filter(|quest| quest.parent.is_some())
            .count();
        self.report.skipped_events = events.len();
        self.report.skipped_hidden = hidden.len();
        self.report.quests_imported = dataset.quests.len();
        self.remove_dangling_references(&mut dataset);

        let (npc_ids, object_ids, item_ids) = referenced(&dataset);
        let mut npc_ids = npc_ids;
        npc_ids.extend(self.inputs.keep_npcs.iter().copied());
        let mut object_ids = object_ids;
        // What bosses are summoned with, and what that is made from (the Mallet of Zul'Farrak,
        // from the Sacred Mallet Qiaga the Keeper drops).
        let runs = self.inputs.dungeon_runs;
        let summons = || runs.iter().flat_map(|run| &run.summons);
        let mut item_ids = item_ids;
        item_ids.extend(summons().flat_map(|summon| [summon.item, summon.from]));
        item_ids.extend(self.inputs.door_keys.iter().copied());
        // The quests giving doors' keys: the only reward items kept, as the plan counts on
        // them (a character holding one goes through its door).
        for key in self.inputs.door_keys {
            let givers = self
                .inputs
                .questie
                .items
                .get(&key.0)
                .map_or(&[][..], |item| item.quest_rewards.as_slice());
            for giver in givers {
                if let Some(quest) = dataset.quests.get_mut(&QuestId(*giver))
                    && !quest.rewards.items.contains(key)
                {
                    quest.rewards.items.push(*key);
                }
            }
        }

        for &item in &item_ids {
            if let Some(converted) = self.item(item, &mut npc_ids, &mut object_ids) {
                dataset.items.insert(converted.id, converted);
            }
        }
        // Their drop rates by hand, where QuestieDB has none.
        for summon in summons() {
            let (Some(chance), Some(item)) = (summon.chance, dataset.items.get_mut(&summon.from))
            else {
                continue;
            };
            for source in &mut item.sources {
                if let ItemSource::Drop { chance: rate, .. } = source
                    && rate.source == Source::Heuristic
                {
                    *rate = chance;
                }
            }
        }
        // A need with nowhere to get it (handed over by someone, or opened from a container)
        // can't be planned for: left out, as before needs were read. Drops rarer than
        // `NEED_MIN_DROP` are Wowhead's stray loot, not where it comes from (Tazan's Key, 0.02%
        // from Gamon).
        for quest in dataset.quests.values_mut() {
            let before = quest.needs.len();
            quest.needs.retain(|item| {
                dataset.items.get(item).is_some_and(|item| {
                    item.sources.iter().any(|source| match source {
                        ItemSource::Drop { chance, .. } => chance.value.chance >= NEED_MIN_DROP,
                        ItemSource::Object { .. } | ItemSource::Vendor { .. } => true,
                        ItemSource::WorldDrop { .. } | ItemSource::Auction { .. } => false,
                    })
                })
            });
            self.report.needs_without_source += before - quest.needs.len();
            self.report.needs_kept += quest.needs.len();
        }
        let fought = fought(&dataset);
        for npc in questie.npcs.values() {
            if npc_ids.contains(&npc.id) || is_service_npc(npc) {
                let converted = self.npc(npc, &fought);
                dataset.npcs.insert(converted.id, converted);
            }
        }
        for &id in &object_ids {
            if let Some(object) = questie.objects.get(&id) {
                let (spawns, inside) = self.place(&object.spawns);
                for dungeon in inside {
                    self.inside_objects.entry(dungeon).or_default().insert(id);
                }
                dataset.objects.insert(
                    ObjectId(id),
                    GameObject {
                        id: ObjectId(id),
                        name: object.name.clone(),
                        spawns,
                        respawn: None,
                    },
                );
            }
        }
        self.mark_elite_targets(&mut dataset);
        self.flight_network(&mut dataset);
        // Zone maps (UIMapType 3: zones and cities), for showing positions in zone percentages.
        for (&id, map) in &self.inputs.dump.maps {
            if let (3, Some(placement)) = (map.map_type, map.placement) {
                let point = |p: [f64; 2]| [p[0] as f32, p[1] as f32];
                dataset.zones.insert(
                    UiMapId(id),
                    Zone {
                        id: UiMapId(id),
                        name: map.name.clone(),
                        map: MapId(placement.instance),
                        origin: point(placement.origin),
                        right: point(placement.right),
                        down: point(placement.down),
                    },
                );
            }
        }
        // Zone hints from QuestieDB's zone for each spawn.
        let samples: Vec<(UiMapId, Position)> = self
            .zone_samples
            .iter()
            .filter(|(zone, _)| dataset.zones.contains_key(zone))
            .copied()
            .collect();
        let terrain = self.terrain_zones(&dataset.zones);
        let indoors = indoors(&terrain, &samples);
        self.report.zones_indoors = indoors
            .iter()
            .map(|id| {
                dataset
                    .zones
                    .get(id)
                    .map_or_else(|| id.to_string(), |z| z.name.clone())
            })
            .collect();
        self.check_zone_lookup(&dataset, &samples, &terrain, &indoors);
        dataset.zone_hints = ZoneHints {
            terrain,
            indoors,
            ..ZoneHints::from_samples(ZONE_HINT_CELL, samples)
        };
        self.report.zone_hint_cells = dataset.zone_hints.cells.len();
        self.dungeons(&mut dataset);
        dataset
    }

    /// Where each dungeon is entered: OpenMap's entrance for its instance, the spot the client
    /// puts a ghost at (by its portal), matched through `instance_areas`; else QuestieDB's
    /// entrances, which are often the way in from the zone (Wailing Caverns' cave mouth).
    fn dungeon_entrances(&mut self) -> BTreeMap<u16, Vec<Position>> {
        let mut portals: BTreeMap<u16, Vec<Position>> = BTreeMap::new();
        for instance in self.inputs.openmap.iter().flat_map(|data| &data.instances) {
            let at = match instance.at {
                OpenMapSpot::World(continent, x, y) => {
                    Some(Position::new(MapId(continent), x as f32, y as f32))
                }
                OpenMapSpot::Zone(ui_map, x, y) => self
                    .inputs
                    .dump
                    .maps
                    .get(&ui_map)
                    .and_then(|map| map.placement)
                    .map(|placement| {
                        let [x, y] = placement.world(x, y);
                        Position::new(MapId(placement.instance), x as f32, y as f32)
                    }),
            };
            let Some(at) = at else { continue };
            for wing in &instance.wings {
                let dungeon = self
                    .inputs
                    .instance_areas
                    .get(&wing.map)
                    .and_then(|area| self.dungeon_areas.get(area));
                if let Some(dungeon) = dungeon {
                    let entrances = portals.entry(dungeon.area).or_default();
                    if !entrances.contains(&at) {
                        entrances.push(at);
                    }
                }
            }
        }
        let mut entrances = BTreeMap::new();
        for dungeon in self.inputs.dungeons.values() {
            let found = match portals.remove(&dungeon.area) {
                Some(portal) => {
                    self.report.dungeon_portals += 1;
                    portal
                }
                None => {
                    let mut found = Vec::new();
                    for &(zone, x, y) in &dungeon.entrances {
                        if let Some(position) = self.zone_position(zone, x, y)
                            && !found.contains(&position)
                        {
                            found.push(position);
                        }
                    }
                    found
                }
            };
            entrances.insert(dungeon.area, found);
        }
        entrances
    }

    /// The dungeons, each with its entrance, levels, quests, what is found inside and its
    /// hand-made run. Dungeons with no entrance are left out.
    fn dungeons(&mut self, dataset: &mut Dataset) {
        let mut levels: BTreeMap<u16, (LevelRange, bool)> = BTreeMap::new();
        for instance in self.inputs.openmap.iter().flat_map(|data| &data.instances) {
            for wing in &instance.wings {
                let Some(dungeon) = self
                    .inputs
                    .instance_areas
                    .get(&wing.map)
                    .and_then(|area| self.dungeon_areas.get(area))
                else {
                    continue;
                };
                let entry = levels
                    .entry(dungeon.area)
                    .or_insert((LevelRange::new(wing.min_level, wing.max_level), true));
                entry.0.min = entry.0.min.min(wing.min_level);
                entry.0.max = entry.0.max.max(wing.max_level);
                entry.1 &= wing.raid;
            }
        }
        // OpenMap's levels for each wing, by name ("Scarlet Monastery - Library").
        let wing_levels: BTreeMap<&str, LevelRange> = self
            .inputs
            .openmap
            .iter()
            .flat_map(|data| &data.instances)
            .flat_map(|instance| &instance.wings)
            .map(|wing| {
                (
                    wing.name.as_str(),
                    LevelRange::new(wing.min_level, wing.max_level),
                )
            })
            .collect();
        let mut runs: BTreeMap<u16, &model::DungeonCorrection> = BTreeMap::new();
        // A dungeon run a wing at a time: its wings, matched by the dungeon.
        let mut wings: BTreeMap<u16, Vec<&model::DungeonCorrection>> = BTreeMap::new();
        for run in self.inputs.dungeon_runs {
            let (id, name) = match &run.wing_of {
                Some(wing) => (wing.dungeon, &wing.name),
                None => (run.id, &run.name),
            };
            match self.inputs.dungeons.get(&id.0) {
                Some(dungeon) if dungeon.name == *name => match run.wing_of {
                    Some(_) => wings.entry(id.0).or_default().push(run),
                    None => {
                        runs.insert(id.0, run);
                    }
                },
                Some(dungeon) => self
                    .report
                    .dungeon_runs_unmatched
                    .push(format!("{id} is {}, not {name}", dungeon.name)),
                None => self
                    .report
                    .dungeon_runs_unmatched
                    .push(format!("{name} ({id})")),
            }
        }
        for dungeon in self.inputs.dungeons.values() {
            let entrances = self
                .entrances
                .get(&dungeon.area)
                .cloned()
                .unwrap_or_default();
            if entrances.is_empty() {
                continue;
            }
            let area = dungeon.area;
            let quests: Vec<QuestId> = self
                .dungeon_quests
                .get(&area)
                .into_iter()
                .flatten()
                .map(|&id| QuestId(id))
                .filter(|id| dataset.quests.contains_key(id))
                .collect();
            let mut npcs: BTreeSet<NpcId> = self
                .inside_npcs
                .get(&area)
                .into_iter()
                .flatten()
                .map(|&id| NpcId(id))
                .filter(|id| dataset.npcs.contains_key(id))
                .collect();
            let mut objects: BTreeSet<ObjectId> = self
                .inside_objects
                .get(&area)
                .into_iter()
                .flatten()
                .map(|&id| ObjectId(id))
                .filter(|id| dataset.objects.contains_key(id))
                .collect();
            // QuestieDB has no spawns at all for some bosses (Lady Anacondra): the targets of
            // the dungeon's own quests with none anywhere are inside.
            let (spawnless_npcs, spawnless_objects) = spawnless_targets(dataset, &quests);
            for npc in spawnless_npcs {
                self.report.dungeon_spawnless += usize::from(npcs.insert(npc));
            }
            for object in spawnless_objects {
                self.report.dungeon_spawnless += usize::from(objects.insert(object));
            }
            let (levels, raid) = levels
                .get(&area)
                .map_or((None, false), |(levels, raid)| (Some(*levels), *raid));
            if let Some(wings) = wings.get(&area) {
                for dungeon in split_wings(
                    dataset,
                    &model::Dungeon {
                        id: DungeonId(area),
                        name: dungeon.name.clone(),
                        entrances,
                        levels,
                        raid,
                        quests,
                        npcs: npcs.into_iter().collect(),
                        objects: objects.into_iter().collect(),
                        run: None,
                        summons: Vec::new(),
                    },
                    wings,
                    &wing_levels,
                ) {
                    self.report.dungeon_wings += 1;
                    self.report.dungeon_runs += 1;
                    dataset.dungeons.insert(dungeon.id, dungeon);
                }
                continue;
            }
            let summons = runs
                .get(&area)
                .map(|run| self.summons(run, &npcs))
                .unwrap_or_default();
            let npcs = npcs.into_iter().collect();
            let objects = objects.into_iter().collect();
            let run = runs.get(&area).map(|run| run.run.clone());
            self.report.dungeon_runs += usize::from(run.is_some());
            dataset.dungeons.insert(
                DungeonId(area),
                model::Dungeon {
                    id: DungeonId(area),
                    name: dungeon.name.clone(),
                    entrances,
                    levels,
                    raid,
                    quests,
                    npcs,
                    objects,
                    run,
                    summons,
                },
            );
        }
        self.report.dungeons = dataset.dungeons.len();
    }

    /// A dungeon's summoned bosses from its hand-made run, those found inside it: the others
    /// are reported unmatched.
    fn summons(
        &mut self,
        run: &model::DungeonCorrection,
        inside: &BTreeSet<NpcId>,
    ) -> Vec<model::Summon> {
        let (found, lost): (Vec<&model::Summon>, Vec<&model::Summon>) = run
            .summons
            .iter()
            .partition(|summon| inside.contains(&summon.npc));
        for summon in lost {
            self.report
                .dungeon_runs_unmatched
                .push(format!("{} isn't inside {}", summon.npc, run.name));
        }
        found.into_iter().cloned().collect()
    }

    /// Each terrain chunk's zone, by continent: its area's zone map, or its parent area's
    /// (QuestieDB's `areaIdToUiMapId` and `subZoneToParentZone`), among the dataset's zones.
    fn terrain_zones(&mut self, zones: &BTreeMap<UiMapId, Zone>) -> Vec<ZoneChunks> {
        let mut owners: BTreeMap<u32, Option<UiMapId>> = BTreeMap::new();
        let mut unowned: BTreeMap<u32, usize> = BTreeMap::new();
        let mut found = Vec::new();
        for terrain in self.inputs.terrain {
            let grid: Vec<Option<UiMapId>> = terrain
                .areas
                .iter()
                .map(|&area| {
                    let zone = *owners
                        .entry(area)
                        .or_insert_with(|| self.area_zone(area, zones));
                    if zone.is_none() && area != 0 {
                        *unowned.entry(area).or_default() += 1;
                    }
                    zone
                })
                .collect();
            let chunks = ZoneChunks::from_grid(
                terrain.map,
                [terrain.north, terrain.west],
                terrain.size,
                terrain.columns,
                &grid,
            );
            self.report.terrain_zone_runs += chunks.runs();
            found.push(chunks);
        }
        self.report.terrain_continents = found.len();
        let mut unowned: Vec<(u32, usize)> = unowned.into_iter().collect();
        unowned.sort_by(|a, b| b.1.cmp(&a.1).then(a.0.cmp(&b.0)));
        unowned.truncate(12);
        self.report.terrain_areas_unowned = unowned;
        found
    }

    /// The zone map an area belongs to: its own, or its parent's, among `zones`.
    fn area_zone(&self, area: u32, zones: &BTreeMap<UiMapId, Zone>) -> Option<UiMapId> {
        let mut area = u16::try_from(area).ok()?;
        for _ in 0..8 {
            if let Some(&map) = self.inputs.area_to_ui_map.get(&area)
                && zones.contains_key(&UiMapId(map))
            {
                return Some(UiMapId(map));
            }
            match self.inputs.sub_zones.get(&area) {
                Some(&parent) if parent != area => area = parent,
                _ => return None,
            }
        }
        None
    }

    /// How well `Dataset::zone_at` finds QuestieDB's zone, measured on held-out spawns: hints
    /// built from every other spawn are checked against the rest, and the other way round. The
    /// terrain's zones, learned from no spawn, are checked against them all.
    fn check_zone_lookup(
        &mut self,
        dataset: &Dataset,
        samples: &[(UiMapId, Position)],
        terrain: &[ZoneChunks],
        indoors: &[UiMapId],
    ) {
        let half = |parity: usize| {
            samples
                .iter()
                .enumerate()
                .filter(move |(index, _)| index % 2 == parity)
                .map(|(_, sample)| *sample)
        };
        let mut trial = Dataset {
            zones: dataset.zones.clone(),
            ..Dataset::default()
        };
        let mut disagreements: BTreeMap<(UiMapId, UiMapId), usize> = BTreeMap::new();
        for parity in 0..2 {
            trial.zone_hints = ZoneHints {
                terrain: terrain.to_vec(),
                indoors: indoors.to_vec(),
                ..ZoneHints::from_samples(ZONE_HINT_CELL, half(1 - parity))
            };
            for (zone, position) in half(parity) {
                self.report.zone_lookup_checked += 1;
                match trial.zone_at(&position) {
                    Some((found, _, _)) if found.id == zone => {
                        self.report.zone_lookup_agreed += 1;
                    }
                    Some((found, _, _)) => {
                        *disagreements.entry((zone, found.id)).or_default() += 1;
                    }
                    None => {}
                }
            }
        }
        let chunks = ZoneHints {
            terrain: terrain.to_vec(),
            ..ZoneHints::default()
        };
        for (zone, position) in samples {
            if let Some(found) = chunks.terrain_zone(position) {
                self.report.terrain_zone_checked += 1;
                if found == *zone {
                    self.report.terrain_zone_agreed += 1;
                }
            }
        }
        let mut disagreements: Vec<((UiMapId, UiMapId), usize)> =
            disagreements.into_iter().collect();
        disagreements.sort_by(|a, b| b.1.cmp(&a.1).then(a.0.cmp(&b.0)));
        let name = |id: UiMapId| {
            dataset
                .zones
                .get(&id)
                .map_or_else(|| id.to_string(), |zone| zone.name.clone())
        };
        self.report.zone_lookup_disagreements = disagreements
            .into_iter()
            .take(12)
            .map(|((questie, terrain), spawns)| (name(questie), name(terrain), spawns))
            .collect();
    }

    /// Quests whose objectives can only be done by killing elites are elite quests, whatever
    /// QuestieDB says (Ceasing Operations: its key drops from an elite in a mine).
    fn mark_elite_targets(&mut self, dataset: &mut Dataset) {
        let elite = |npc: &NpcId| dataset.npcs.get(npc).is_some_and(|npc| npc.rank.is_elite());
        let needs_elites = |objective: &Objective| match objective {
            Objective::Kill { npc, .. } => elite(npc),
            Objective::KillAny { npcs, .. } => !npcs.is_empty() && npcs.iter().all(elite),
            Objective::Collect { item, .. } => dataset.items.get(item).is_some_and(|item| {
                !item.sources.is_empty()
                    && item.sources.iter().all(|source| match source {
                        model::ItemSource::Drop { npc, .. } => elite(npc),
                        _ => false,
                    })
            }),
            _ => false,
        };
        let marked: Vec<QuestId> = dataset
            .quests
            .values()
            .filter(|quest| !quest.has_tag(QuestTag::Elite))
            .filter(|quest| quest.objectives.iter().any(needs_elites))
            .map(|quest| quest.id)
            .collect();
        self.report.elite_by_targets = marked.len();
        for id in marked {
            if let Some(quest) = dataset.quests.get_mut(&id) {
                quest.tags.push(QuestTag::Elite);
                quest.suggested_group = quest.suggested_group.max(2);
            }
        }
    }

    fn quest(&mut self, quest: &QuestieQuest) -> Option<Quest> {
        // A repeatable step of another quest is kept, done once with that quest: Witch Doctor
        // Unbagwa's Stranglethorn Fever takes the Gorilla Fangs he summons Mokk the Savage
        // with, for Fin Fizracket's (the player: "Heart of Mokk needs fangs to summon"). Other
        // repeatable quests are left out. QuestieDB's other children, not repeatable (The Green
        // Hills of Stranglethorn's chapters), are quests of their own.
        let parent = quest
            .parent_quest
            .filter(|_| quest.is_repeatable())
            .map(QuestId);
        if quest.is_repeatable() && parent.is_none() {
            self.report.skipped_repeatable += 1;
            return None;
        }
        let (Some(mut races), Some(classes)) =
            (races(quest.required_races), classes(quest.required_classes))
        else {
            self.report.skipped_unplayable += 1;
            return None;
        };
        // QuestieDB gives some of one side's quests no race mask: In Search of Thaelrid, from an
        // Argent Dawn NPC in Darnassus friendly to both, sent a Horde group there. The
        // reputation it gives tells.
        if races.is_empty()
            && let Some(faction) = reputation_faction(&quest.reputation_reward)
        {
            races = Race::ALL
                .iter()
                .copied()
                .filter(|race| race.faction() == faction)
                .collect();
            self.report.factions_from_reputation += 1;
        }

        let xp_entry = self.inputs.quest_xp.get(&quest.id);
        let xp = match xp_entry {
            Some(entry) if entry.traced => Sourced::new(entry.xp, Source::QuestieTrace),
            Some(entry) => Sourced::new(entry.xp, Source::Questie),
            None => {
                self.report.quests_without_xp.push(quest.id);
                Sourced::new(0, Source::Heuristic)
            }
        };
        let min_level = quest.required_level.max(1);
        if self.breadcrumb_targets.contains_key(&quest.id) {
            self.report.breadcrumbs += 1;
        }
        let mut level = xp_entry
            .map(|entry| entry.level)
            .or_else(|| {
                u8::try_from(quest.quest_level)
                    .ok()
                    .filter(|&level| level > 0)
            })
            .unwrap_or(min_level);
        if level < min_level {
            // A few quests list a quest level below the level needed to take them.
            self.report.levels_raised_to_min += 1;
            level = min_level;
        }

        let mut starts: Vec<Endpoint> = Vec::new();
        starts.extend(
            quest
                .started_by
                .npcs
                .iter()
                .map(|&id| Endpoint::Npc(NpcId(id))),
        );
        starts.extend(
            quest
                .started_by
                .objects
                .iter()
                .map(|&id| Endpoint::Object(ObjectId(id))),
        );
        starts.extend(
            quest
                .started_by
                .items
                .iter()
                .map(|&id| Endpoint::Item(ItemId(id))),
        );
        let mut ends: Vec<Endpoint> = Vec::new();
        ends.extend(
            quest
                .finished_by
                .npcs
                .iter()
                .map(|&id| Endpoint::Npc(NpcId(id))),
        );
        ends.extend(
            quest
                .finished_by
                .objects
                .iter()
                .map(|&id| Endpoint::Object(ObjectId(id))),
        );

        let mut objectives = self.objectives(quest);
        let mut tags = Vec::new();
        let elite = objectives.iter().any(|objective| match objective {
            Objective::Kill { npc, .. } => self.is_elite(*npc),
            Objective::KillAny { npcs, .. } => npcs.iter().any(|&npc| self.is_elite(npc)),
            _ => false,
        });
        if elite {
            tags.push(QuestTag::Elite);
        }
        // Filed under the dungeon, or under an area only named like it: since QuestieDB 1.1.15,
        // Ruins of Lordaeron's quests are under Tirisfal Glades' Ruins of Lordaeron (153), the
        // ruins above Undercity, not under the dungeon (16611). The player: "Why are there no
        // quests for this dungeon anymore?"
        let filed_under = u16::try_from(quest.zone_or_sort).ok();
        let own = filed_under.and_then(|area| self.dungeon_areas.get(&area).copied());
        let named_like = filed_under
            .filter(|_| own.is_none())
            .and_then(|area| Some((area, *self.named_like.get(&area)?)));
        if let Some((area, dungeon)) = named_like {
            *self
                .report
                .dungeon_quests_named_like
                .entry(format!("{} (area {area})", dungeon.name))
                .or_default() += 1;
        }
        if let Some(dungeon) = own.or(named_like.map(|(_, dungeon)| dungeon)) {
            tags.push(QuestTag::Dungeon);
            self.dungeon_quests
                .entry(dungeon.area)
                .or_default()
                .insert(quest.id);
        }
        if quest.quest_flags & QuestieQuest::FLAG_RAID != 0 {
            tags.push(QuestTag::Raid);
        }
        // One of Forever's own quests that QuestieDB gives no objectives, handed in where it
        // is taken, asks for work it doesn't list: Upstream Contamination was planned as a bare
        // turn-in while the game asked "0/1 Contaminant eliminated" (the player: "my tester
        // didn't see it as a task to do"). A delivery, taken here and handed in there, is no
        // such thing.
        let handed_in_where_taken = !starts.is_empty()
            && starts.len() == ends.len()
            && starts.iter().all(|start| ends.contains(start));
        if quest.id >= FOREVER_QUEST_IDS && objectives.is_empty() && handed_in_where_taken {
            tags.push(QuestTag::UnknownWork);
            self.report
                .unknown_work
                .push((quest.id, quest.name.clone()));
        }
        // A book picked up from an object and handed in to a librarian, with nothing to accept
        // (the player: "This is a book you only pick up and hand in, you don't accept
        // anything"). QuestieDB gives the book's object and the librarians as its starters and
        // the book as its one objective: taking it is looting the book there, and the
        // librarians offer it only to whoever carries one, so they start nothing.
        let mut provided_items: Vec<ItemId> = quest.source_item.map(ItemId).into_iter().collect();
        if let Some((book, objects)) = self.hand_in_book(&starts, &ends, &objectives) {
            starts.retain(
                |start| matches!(start, Endpoint::Object(object) if objects.contains(&object.0)),
            );
            objectives.clear();
            provided_items.push(book);
            tags.push(QuestTag::HandIn);
            self.report.hand_ins.push((quest.id, quest.name.clone()));
        }
        // Items the work needs first that the quest neither gives nor asks for: The Sacred
        // Flame's Etched Phial, which the Raynewood dryads carry and the moonwell fills (the
        // player: "This one requires a drop before you can fill it"). Those the data has no
        // source for are left out once the items are read.
        let asked: BTreeSet<u32> = quest
            .objectives
            .items
            .iter()
            .map(|target| target.id)
            .collect();
        let needs: Vec<ItemId> = quest
            .required_source_items
            .iter()
            .filter(|&&item| !asked.contains(&item) && quest.source_item != Some(item))
            .map(|&item| ItemId(item))
            .filter(|item| !provided_items.contains(item))
            .collect::<BTreeSet<ItemId>>()
            .into_iter()
            .collect();

        let time_limit = crate::questie::timer::time_limit(&quest.objectives_text).map(|seconds| {
            self.report
                .timed_quests
                .push((quest.id, quest.name.clone(), seconds));
            Sourced::new(seconds, Source::Heuristic)
        });
        // The standings it asks for: to take it, and its reputation objective (one at most in
        // QuestieDB), to reach before handing it in.
        let need = |(faction, value): (u32, i32)| StandingNeed {
            faction: FactionId(faction),
            value,
        };
        let min_standing = quest.required_min_rep.map(need);
        let max_standing = quest.required_max_rep.map(need);
        let reach_standing = quest.objectives.reputation.first().copied().map(need);
        if min_standing.is_some() || max_standing.is_some() || reach_standing.is_some() {
            self.report.standing_needs += 1;
        }
        Some(Quest {
            id: QuestId(quest.id),
            name: quest.name.clone(),
            level,
            min_level,
            xp,
            starts,
            ends,
            objectives,
            requirements: Requirements {
                races,
                classes,
                skill: quest.required_skill.map(|(skill, min)| SkillRequirement {
                    skill: SkillId(skill),
                    min,
                }),
                min_standing,
                max_standing,
                reach_standing,
            },
            prerequisites: Prerequisites {
                all_of: quest
                    .pre_quest_group
                    .iter()
                    .map(|&id| QuestId(id))
                    .collect(),
                any_of: quest
                    .pre_quest_single
                    .iter()
                    .map(|&id| QuestId(id))
                    .collect(),
                // A breadcrumb (Lost Deathstalkers, to Rane Yorick) is no longer offered once
                // you have the quest it leads to (his Wild Hearts), or have done it.
                exclusive_with: quest
                    .exclusive_to
                    .iter()
                    .chain(self.breadcrumb_targets.get(&quest.id).into_iter().flatten())
                    .map(|&id| QuestId(id))
                    .collect::<BTreeSet<QuestId>>()
                    .into_iter()
                    .collect(),
            },
            parent,
            provided_items,
            needs,
            rewards: Rewards::default(),
            suggested_group: if elite { 2 } else { 0 },
            tags,
            time_limit,
        })
    }

    /// The book a quest only hands in ([`QuestTag::HandIn`]) and the objects it is looted from:
    /// its one objective is one of an item that only objects among its starters give, and the
    /// NPCs that also start it are those that end it.
    fn hand_in_book(
        &self,
        starts: &[Endpoint],
        ends: &[Endpoint],
        objectives: &[Objective],
    ) -> Option<(ItemId, Vec<u32>)> {
        let [Objective::Collect { item, count }] = objectives else {
            return None;
        };
        let book = self.inputs.questie.items.get(&item.0)?;
        let only_from_starts = !book.object_drops.is_empty()
            && book.npc_drops.is_empty()
            && book.item_drops.is_empty()
            && book.vendors.is_empty()
            && book
                .object_drops
                .iter()
                .all(|&object| starts.contains(&Endpoint::Object(ObjectId(object))));
        let mut npcs = starts
            .iter()
            .filter(|start| matches!(start, Endpoint::Npc(_)))
            .peekable();
        let offered_where_handed_in = npcs.peek().is_some() && npcs.all(|npc| ends.contains(npc));
        (count.value == 1 && only_from_starts && offered_where_handed_in)
            .then(|| (*item, book.object_drops.clone()))
    }

    fn objectives(&mut self, quest: &QuestieQuest) -> Vec<Objective> {
        let questie = self.inputs.questie;
        let objectives = &quest.objectives;
        let text = &quest.objectives_text;
        let targets = objectives.creatures.len()
            + objectives.items.len()
            + objectives.objects.len()
            + objectives.kill_credit.len();
        let single = targets == 1;
        // Every target's name, so a name inside a longer one isn't taken for it.
        let names: Vec<&str> = objectives
            .creatures
            .iter()
            .map(|target| target.id)
            .chain(objectives.kill_credit.iter().map(|credit| credit.base_npc))
            .filter_map(|id| questie.npcs.get(&id).map(|npc| npc.name.as_str()))
            .chain(
                objectives
                    .items
                    .iter()
                    .filter_map(|target| questie.items.get(&target.id))
                    .map(|item| item.name.as_str()),
            )
            .chain(
                objectives
                    .objects
                    .iter()
                    .filter_map(|target| questie.objects.get(&target.id))
                    .map(|object| object.name.as_str()),
            )
            .collect();
        // Where each creature target marked as an event stands, for a visit there.
        let event_spots: BTreeMap<u32, Position> = objectives
            .creatures
            .iter()
            .filter(|target| target.icon == Some(ICON_EVENT))
            .filter_map(|target| Some((target.id, self.npc_spot(target.id)?)))
            .collect();
        // A "friendly" target the text asks for several of is a kill: nobody talks to 10
        // people for a quest. QuestieDB marks some hostile mobs friendly (Young Night Web
        // Spider), which would otherwise make them visits.
        let several = |name: &str| counts::count_for(text, name, &names).is_some_and(|n| n > 1);
        // What to do with a target marked friendly: kill it when the text asks to, use the
        // quest's item on (or interact with) several of them when it asks for several without
        // killing ("Heal 5 Injured Deathguard", "Free 15 Darrowshire Spirits"), else talk.
        let friendly_role = |name: &str| {
            if counts::asks_to_kill(text, name, &names) {
                Role::Kill
            } else if several(name) {
                Role::UseOn
            } else {
                Role::Talk
            }
        };
        let mut count = |name: &str| {
            let value = if let Some(count) = counts::count_for(text, name, &names) {
                self.report.counts_from_name += 1;
                count
            } else if let Some(count) = single.then(|| counts::only_number(text)).flatten() {
                self.report.counts_from_single_number += 1;
                count
            } else {
                self.report.counts_defaulted += 1;
                1
            };
            Sourced::new(value, Source::Heuristic)
        };
        let npc_name = |id: u32| {
            questie
                .npcs
                .get(&id)
                .map(|npc| npc.name.as_str())
                .unwrap_or("")
        };

        // Questie stores "speak with" objectives as creature targets; a target friendly to
        // the quest's faction is someone to talk to, not to kill.
        let faction = quest_faction(quest.required_races);
        let friendly = |id: u32| {
            questie
                .npcs
                .get(&id)
                .is_some_and(|npc| is_friendly(npc.friendly_to.as_deref(), faction))
        };

        let mut converted = Vec::new();
        for target in &objectives.creatures {
            // An event at a hidden marker: Valuable Vantages' three "Credit"s (hostile, so
            // they were kills: "Kill Credit"), Andorhal's watchtowers (friendly, so they were
            // talks) where the quest's torch is lit. A place to go, using the quest's item
            // there. Real people with an event (Piznik, Gol'dir) stay talks, and several of
            // something (free 6 scouts) stays a use or a kill.
            if let Some(&position) = event_spots.get(&target.id)
                && (!friendly(target.id) || quest.source_item.is_some())
                && !several(npc_name(target.id))
            {
                self.report.event_visits += 1;
                converted.push(Objective::Explore {
                    position,
                    radius: EXPLORE_RADIUS,
                    item: quest.source_item.map(ItemId),
                });
                continue;
            }
            // Before the friendly check: beasts to tame, like the Adult Plainstrider, can be
            // friendly to the quest's faction. Friendly NPCs with no item to use on them
            // (heal a guard, find a scholar) are visits, as below.
            if target.icon == Some(ICON_INTERACT)
                && (quest.source_item.is_some() || !friendly(target.id))
            {
                self.report.use_on_objectives += 1;
                converted.push(Objective::UseOn {
                    npc: NpcId(target.id),
                    item: quest.source_item.map(ItemId),
                    count: count(npc_name(target.id)),
                });
                continue;
            }
            if friendly(target.id) {
                match friendly_role(npc_name(target.id)) {
                    Role::Talk => {
                        self.report.talk_objectives += 1;
                        converted.push(Objective::Talk {
                            npc: NpcId(target.id),
                        });
                        continue;
                    }
                    Role::UseOn => {
                        self.report.friendly_uses += 1;
                        converted.push(Objective::UseOn {
                            npc: NpcId(target.id),
                            item: quest.source_item.map(ItemId),
                            count: count(npc_name(target.id)),
                        });
                        continue;
                    }
                    Role::Kill => self.report.friendly_kills += 1,
                }
            }
            converted.push(Objective::Kill {
                npc: NpcId(target.id),
                count: count(npc_name(target.id)),
            });
        }
        for credit in &objectives.kill_credit {
            if friendly(credit.base_npc) && friendly_role(npc_name(credit.base_npc)) != Role::Kill {
                self.report.talk_objectives += 1;
                converted.push(Objective::Talk {
                    npc: NpcId(credit.base_npc),
                });
                continue;
            }
            let count = count(npc_name(credit.base_npc));
            converted.push(match credit.npcs.as_slice() {
                [] => Objective::Kill {
                    npc: NpcId(credit.base_npc),
                    count,
                },
                [only] => Objective::Kill {
                    npc: NpcId(*only),
                    count,
                },
                many => Objective::KillAny {
                    npcs: many.iter().map(|&id| NpcId(id)).collect(),
                    count,
                },
            });
        }
        for target in &objectives.items {
            let name = questie
                .items
                .get(&target.id)
                .map(|item| item.name.as_str())
                .unwrap_or("");
            converted.push(Objective::Collect {
                item: ItemId(target.id),
                count: count(name),
            });
        }
        for target in &objectives.objects {
            let name = questie
                .objects
                .get(&target.id)
                .map(|object| object.name.as_str())
                .unwrap_or("");
            converted.push(Objective::Interact {
                object: ObjectId(target.id),
                count: count(name),
            });
        }
        if let Some(trigger) = &quest.trigger_end
            && let Some(&position) = self.place(&trigger.spawns).0.first()
        {
            if is_escort(trigger.text.as_deref(), text) {
                self.report.escorts.push((quest.id, quest.name.clone()));
                converted.push(Objective::Escort {
                    to: position,
                    radius: EXPLORE_RADIUS,
                    text: trigger.text.clone(),
                });
            } else {
                converted.push(Objective::Explore {
                    position,
                    radius: EXPLORE_RADIUS,
                    item: None,
                });
            }
        }
        // Spells to cast. QuestieDB names none of them, but the quest's objective text does.
        let spell_text = (!text.is_empty()).then(|| text.join(" "));
        for target in &objectives.spells {
            converted.push(Objective::Cast {
                spell: SpellId(target.id),
                text: target.text.clone().or_else(|| spell_text.clone()),
            });
        }
        converted
    }

    fn is_elite(&self, npc: NpcId) -> bool {
        self.inputs
            .questie
            .npcs
            .get(&npc.0)
            .is_some_and(|npc| rank(npc.rank).is_elite())
    }

    /// Drop prerequisites and exclusions pointing at quests that weren't imported.
    /// Drop the quests that need a `dropped` one first (all of their `all_of`, or every one of
    /// their `any_of`), and so on down the chain, adding them to `dropped`. Otherwise the
    /// dangling prerequisites would be removed and the follow-ups look free to take.
    fn drop_follow_ups(&mut self, dataset: &mut Dataset, dropped: &mut BTreeSet<QuestId>) {
        loop {
            let follow_ups: Vec<QuestId> = dataset
                .quests
                .values()
                .filter(|quest| {
                    let needs = &quest.prerequisites;
                    needs.all_of.iter().any(|id| dropped.contains(id))
                        || (!needs.any_of.is_empty()
                            && needs.any_of.iter().all(|id| dropped.contains(id)))
                })
                .map(|quest| quest.id)
                .collect();
            if follow_ups.is_empty() {
                return;
            }
            for id in follow_ups {
                dataset.quests.remove(&id);
                dropped.insert(id);
            }
        }
    }

    fn remove_dangling_references(&mut self, dataset: &mut Dataset) {
        let ids: BTreeSet<QuestId> = dataset.quests.keys().copied().collect();
        for quest in dataset.quests.values_mut() {
            let prerequisites = &mut quest.prerequisites;
            for list in [
                &mut prerequisites.all_of,
                &mut prerequisites.any_of,
                &mut prerequisites.exclusive_with,
            ] {
                let before = list.len();
                list.retain(|id| ids.contains(id));
                self.report.dangling_references_removed += before - list.len();
            }
        }
    }

    fn item(
        &mut self,
        id: ItemId,
        npc_ids: &mut BTreeSet<u32>,
        object_ids: &mut BTreeSet<u32>,
    ) -> Option<Item> {
        let questie = self.inputs.questie;
        let item = questie.items.get(&id.0)?;
        let rates = self.inputs.drops.get(&id.0);
        let mut sources = Vec::new();
        let mut rated = BTreeSet::new();
        let mut lowest_known: Option<f32> = None;
        for (&npc, rate) in rates.into_iter().flatten() {
            if !questie.npcs.contains_key(&npc) {
                self.report.unknown_drop_sources_skipped += 1;
                continue;
            }
            let chance = (rate.percent / 100.0).clamp(0.0, 1.0);
            lowest_known = Some(lowest_known.map_or(chance, |lowest| lowest.min(chance)));
            let source = match rate.origin {
                DropOrigin::Wowhead => Source::Wowhead,
                DropOrigin::Cmangos | DropOrigin::Correction => Source::Questie,
            };
            sources.push(ItemSource::Drop {
                npc: NpcId(npc),
                chance: Sourced::new(DropChance::new(chance, None), source),
            });
            rated.insert(npc);
            npc_ids.insert(npc);
        }
        // Droppers Questie lists without a rate. When other NPCs have known rates for this
        // item, the unlisted ones are usually the rare droppers, so use the lowest known rate.
        // With none, a quest's item that one named mob alone drops is sure
        // (`GUESSED_DROP_CHANCE`): a mob with few spawn points, or one the item or the quest is
        // named after ("WANTED: Ghostmaw", "Ghostmaw's Fang"), however many it is seen at.
        let droppers: Vec<&QuestieNpc> = item
            .npc_drops
            .iter()
            .filter_map(|npc| questie.npcs.get(npc))
            .collect();
        let quests = self.quest_items.get(&id.0);
        let named = |npc: &QuestieNpc| {
            npc.spawns.values().map(Vec::len).sum::<usize>() <= NAMED_SPAWNS
                || model::named_after(&item.name, &npc.name)
                || quests
                    .into_iter()
                    .flatten()
                    .any(|quest| model::named_after(quest, &npc.name))
        };
        let sure = lowest_known.is_none()
            && quests.is_some()
            && matches!(droppers.as_slice(), [only] if named(only));
        for &npc in &item.npc_drops {
            if !questie.npcs.contains_key(&npc) {
                self.report.unknown_drop_sources_skipped += 1;
                continue;
            }
            if rated.insert(npc) {
                let chance = match lowest_known {
                    Some(lowest) => {
                        self.report.guessed_drop_rates_from_other_npcs += 1;
                        lowest
                    }
                    None if sure => {
                        self.report.guessed_sure_named_drops += 1;
                        1.0
                    }
                    None => {
                        self.report.guessed_drop_rates_default += 1;
                        GUESSED_DROP_CHANCE
                    }
                };
                sources.push(ItemSource::Drop {
                    npc: NpcId(npc),
                    chance: Sourced::new(DropChance::new(chance, None), Source::Heuristic),
                });
                npc_ids.insert(npc);
            }
        }
        for &npc in &item.vendors {
            if questie.npcs.contains_key(&npc) {
                sources.push(ItemSource::Vendor { npc: NpcId(npc) });
                npc_ids.insert(npc);
                self.report.vendor_sources += 1;
            }
        }
        for &object in &item.object_drops {
            if !questie.objects.contains_key(&object) {
                self.report.unknown_drop_sources_skipped += 1;
                continue;
            }
            sources.push(ItemSource::Object {
                object: ObjectId(object),
                chance: Sourced::new(DropChance::certain(), Source::Heuristic),
            });
            object_ids.insert(object);
        }
        let outdoors = |npc: NpcId| {
            questie.npcs.get(&npc.0).is_some_and(|npc| {
                npc.spawns
                    .keys()
                    .any(|zone| !self.dungeon_areas.contains_key(zone))
            })
        };
        if is_world_drop(&sources)
            || (item.start_quest.is_some() && is_zone_drop(&sources, outdoors))
        {
            // Its own objects stay (Earthroot, the herb); veins and chests that may hold one
            // are as rare as the mobs.
            sources.retain(|source| match source {
                ItemSource::Drop { .. } => false,
                ItemSource::Object { object, .. } => questie
                    .objects
                    .get(&object.0)
                    .is_some_and(|object| object.name == item.name),
                _ => true,
            });
            sources.push(ItemSource::WorldDrop {
                source: Source::Heuristic,
            });
            self.report.world_drops_found.push(item.name.clone());
        }
        if is_auctioned(item, &sources) {
            sources.push(ItemSource::Auction {
                source: Source::Heuristic,
            });
            self.report.auctioned_items += 1;
        }
        Some(Item {
            id,
            name: item.name.clone(),
            sources,
            spoils: None,
        })
    }

    /// `fought`: the NPCs quests send players to kill or loot ([`fought`]).
    fn npc(&mut self, npc: &QuestieNpc, fought: &BTreeSet<u32>) -> Npc {
        let (spawns, inside) = self.place(&npc.spawns);
        for dungeon in inside {
            self.inside_npcs.entry(dungeon).or_default().insert(npc.id);
        }
        let mut services = Vec::new();
        if npc.npc_flags & QuestieNpc::FLAG_INNKEEPER != 0 {
            services.push(Service::Innkeeper);
        }
        if npc.npc_flags & QuestieNpc::FLAG_VENDOR != 0 {
            services.push(Service::Vendor);
        }
        if npc.npc_flags & QuestieNpc::FLAG_TRAINER != 0
            && let Some(class) = trainer_class(npc)
        {
            services.push(Service::ClassTrainer(class));
        }
        if is_auctioneer(npc) {
            services.push(Service::Auctioneer);
        }
        if npc.npc_flags & QuestieNpc::FLAG_FLIGHT_MASTER != 0 {
            match self.nearest_taxi_node(&spawns) {
                Some(node) => {
                    self.report.flight_masters_matched += 1;
                    services.push(Service::FlightMaster(node));
                }
                None => self.report.flight_masters_unmatched += 1,
            }
        }
        // Friendly to both, yet fought: a neutral beast, unless it offers something or gives
        // quests (a townsman a quest turns on), or is a critter.
        let mut neutral = npc.friendly_to.as_deref() == Some("AH")
            && fought.contains(&npc.id)
            && npc.npc_flags == 0
            && npc.quest_starts.is_empty()
            && npc.quest_ends.is_empty();
        if neutral
            && npc
                .faction
                .is_some_and(|faction| CRITTER_FACTIONS.contains(&faction))
        {
            neutral = false;
            self.report.neutral_critters += 1;
        }
        self.report.neutral_mobs += usize::from(neutral);
        let min = npc.min_level.max(1);
        Npc {
            id: NpcId(npc.id),
            name: npc.name.clone(),
            level: LevelRange::new(min, npc.max_level.max(min)),
            rank: rank(npc.rank),
            spawns,
            respawn: None,
            services,
            friendly_to: friendly_factions(npc.friendly_to.as_deref()),
            neutral,
            trains_up_to: None,
        }
    }

    fn nearest_taxi_node(&self, spawns: &[Position]) -> Option<TaxiNodeId> {
        let mut best: Option<(f32, TaxiNodeId)> = None;
        for (&id, node) in self.inputs.dump.live_taxi_nodes() {
            let position = Position::new(MapId(node.instance), node.x as f32, node.y as f32);
            for spawn in spawns {
                if let Some(distance) = spawn.distance(&position)
                    && distance <= FLIGHT_MASTER_RANGE
                    && best.is_none_or(|(closest, _)| distance < closest)
                {
                    best = Some((distance, TaxiNodeId(id)));
                }
            }
        }
        best.map(|(_, id)| id)
    }

    /// Flight nodes and paths: from OpenMap when given (complete, real lengths, measured times),
    /// otherwise from the dump's recorded hops. Also transports, from OpenMap.
    fn flight_network(&mut self, dataset: &mut Dataset) {
        match self.inputs.openmap {
            Some(openmap) => self.openmap_network(openmap, dataset),
            None => self.dump_network(dataset),
        }
    }

    fn openmap_network(&mut self, openmap: &OpenMapData, dataset: &mut Dataset) {
        let faction = |factions| match factions {
            1 => Some(Faction::Alliance),
            2 => Some(Faction::Horde),
            _ => None,
        };
        for (&id, node) in &openmap.nodes {
            dataset.taxi_nodes.insert(
                TaxiNodeId(id),
                TaxiNode {
                    id: TaxiNodeId(id),
                    name: node.name.clone(),
                    position: Position::new(MapId(node.continent), node.x as f32, node.y as f32),
                    faction: faction(node.factions),
                },
            );
        }
        // Nodes OpenMap doesn't know (newer than its data), with the dump's positions.
        for (&id, node) in self.inputs.dump.live_taxi_nodes() {
            if let std::collections::btree_map::Entry::Vacant(entry) =
                dataset.taxi_nodes.entry(TaxiNodeId(id))
            {
                self.report.flight_nodes_only_in_dump += 1;
                entry.insert(dump_node(id, node));
            }
        }

        let mut used_times = BTreeSet::new();
        let mut known_hops = BTreeSet::new();
        for path in &openmap.paths {
            let (Some(a), Some(b)) = (
                dataset.taxi_nodes.get(&TaxiNodeId(path.from)),
                dataset.taxi_nodes.get(&TaxiNodeId(path.to)),
            ) else {
                self.report.flight_hops_unknown_node += 1;
                continue;
            };
            let key = (a.name.clone(), b.name.clone());
            let time = openmap.flight_times.get(&key).map(|&seconds| {
                used_times.insert(key.clone());
                Sourced::new(seconds as f32, Source::OpenMap)
            });
            known_hops.insert((path.from, path.to));
            dataset.taxi_paths.push(TaxiPath {
                from: TaxiNodeId(path.from),
                to: TaxiNodeId(path.to),
                length: Sourced::new(path.length as f32, Source::OpenMap),
                time,
            });
        }
        self.report.flights_from_openmap = true;
        self.report.measured_flight_times = used_times.len();
        self.report.unmatched_flight_times = openmap.flight_times.len() - used_times.len();
        let mut speeds: Vec<f32> = dataset
            .taxi_paths
            .iter()
            .filter_map(|path| Some(path.length.value / path.time?.value))
            .filter(|speed| speed.is_finite())
            .collect();
        speeds.sort_by(f32::total_cmp);
        self.report.measured_flight_speed = speeds.get(speeds.len() / 2).copied();
        // Our own recordings confirm OpenMap's network; hops it lacks would mean it's stale.
        self.report.dump_hops_missing_from_openmap = self
            .inputs
            .dump
            .routes
            .iter()
            .filter(|hop| !known_hops.contains(hop))
            .count();

        for transport in &openmap.transports {
            let Some(kind) = (match transport.kind.as_str() {
                "boat" => Some(TransportKind::Boat),
                "zeppelin" => Some(TransportKind::Zeppelin),
                "airship" => Some(TransportKind::Airship),
                _ => None,
            }) else {
                continue;
            };
            let position =
                |(map, x, y): (u16, f64, f64)| Position::new(MapId(map), x as f32, y as f32);
            dataset.transports.push(Transport {
                kind,
                route: transport.route.clone(),
                from: position(transport.from),
                to: position(transport.to),
                faction: transport.faction.and_then(faction),
                faction_source: transport
                    .faction
                    .and_then(faction)
                    .map(|_| model::Source::OpenMap),
                npc: None,
                loading_screen: loading_screen(transport, &openmap.sailings),
            });
        }
        self.report.transports = dataset.transports.len();
    }

    fn dump_network(&mut self, dataset: &mut Dataset) {
        let dump = self.inputs.dump;
        for (&id, node) in dump.live_taxi_nodes() {
            dataset
                .taxi_nodes
                .insert(TaxiNodeId(id), dump_node(id, node));
        }
        // The client only reports hops in the direction flown from the flight master you're
        // at. Classic flight routes run both ways, so add each missing reverse hop.
        let recorded: BTreeSet<(u16, u16)> = dump.routes.iter().copied().collect();
        let mut hops = recorded.clone();
        for &(from, to) in &recorded {
            if hops.insert((to, from)) {
                self.report.reverse_flight_hops_added += 1;
            }
        }
        for (from, to) in hops {
            let (Some(a), Some(b)) = (
                dataset.taxi_nodes.get(&TaxiNodeId(from)),
                dataset.taxi_nodes.get(&TaxiNodeId(to)),
            ) else {
                self.report.flight_hops_unknown_node += 1;
                continue;
            };
            // Straight-line length: the dump has no flight curves.
            if let Some(length) = a.position.distance(&b.position) {
                dataset.taxi_paths.push(TaxiPath {
                    from: TaxiNodeId(from),
                    to: TaxiNodeId(to),
                    length: Sourced::new(length, Source::Heuristic),
                    time: None,
                });
            }
        }
    }

    /// Questie zone percentages → world positions, and the dungeons (by area) with spawns
    /// inside.
    fn place(&mut self, spawns: &ZoneSpawns) -> (Vec<Position>, BTreeSet<u16>) {
        let mut placed = Vec::new();
        let mut inside = BTreeSet::new();
        for (&zone, points) in spawns {
            if let Some(dungeon) = self.dungeon_areas.get(&zone).copied() {
                // Inside an instance: use the entrance, which is what travel time depends on.
                for position in self.entrances.get(&dungeon.area).into_iter().flatten() {
                    if !placed.contains(position) {
                        placed.push(*position);
                    }
                }
                inside.insert(dungeon.area);
                self.report.spawns_at_dungeon_entrance += points.len();
                continue;
            }
            for point in points {
                match (!point.is_instance())
                    .then(|| self.zone_position(zone, point.x, point.y))
                    .flatten()
                {
                    // QuestieDB lists some spawns twice (the same spot under two zones).
                    Some(position) if placed.contains(&position) => {
                        self.report.spawns_duplicate += 1;
                    }
                    Some(position) => {
                        self.report.spawns_placed += 1;
                        if let Some(&ui_map) = self.inputs.area_to_ui_map.get(&zone) {
                            self.zone_samples.push((UiMapId(ui_map), position));
                        }
                        placed.push(position);
                    }
                    None => {
                        self.report.spawns_unplaced += 1;
                        *self.report.unplaced_zones.entry(zone).or_default() += 1;
                    }
                }
            }
        }
        (placed, inside)
    }

    /// Where an NPC stands, for a visit to it: its first spawn outside instances.
    fn npc_spot(&self, id: u32) -> Option<Position> {
        let npc = self.inputs.questie.npcs.get(&id)?;
        npc.spawns
            .iter()
            .filter(|(zone, _)| !self.dungeon_areas.contains_key(zone))
            .find_map(|(&zone, points)| {
                points
                    .iter()
                    .filter(|point| !point.is_instance())
                    .find_map(|point| self.zone_position(zone, point.x, point.y))
            })
    }

    fn zone_position(&self, zone: u16, x: f32, y: f32) -> Option<Position> {
        let ui_map = self.inputs.area_to_ui_map.get(&zone)?;
        let placement = self.inputs.dump.maps.get(ui_map)?.placement?;
        let [world_x, world_y] = placement.world(f64::from(x) / 100.0, f64::from(y) / 100.0);
        Some(Position::new(
            MapId(placement.instance),
            world_x as f32,
            world_y as f32,
        ))
    }
}

/// The NPCs and objects these quests' objectives are done on (kill, talk, use on, drop or
/// object source of an item, object to use) that have no spawns anywhere.
/// A dungeon run a wing at a time, as one dungeon per wing (see [`model::WingOf`]).
fn split_wings(
    dataset: &Dataset,
    whole: &model::Dungeon,
    wings: &[&model::DungeonCorrection],
    wing_levels: &BTreeMap<&str, LevelRange>,
) -> Vec<model::Dungeon> {
    let listed_npcs: BTreeSet<NpcId> = wings
        .iter()
        .filter_map(|wing| wing.wing_of.as_ref())
        .flat_map(|wing| wing.npcs.iter().copied())
        .collect();
    let listed_objects: BTreeSet<ObjectId> = wings
        .iter()
        .filter_map(|wing| wing.wing_of.as_ref())
        .flat_map(|wing| wing.objects.iter().copied())
        .collect();
    // What each of the dungeon's quests is done on, is given by or handed in to.
    let touches: Vec<(QuestId, BTreeSet<NpcId>, BTreeSet<ObjectId>)> = whole
        .quests
        .iter()
        .filter_map(|id| {
            let quest = dataset.quests.get(id)?;
            let (mut npcs, mut objects) = (BTreeSet::new(), BTreeSet::new());
            for objective in &quest.objectives {
                objective_targets(
                    dataset,
                    objective,
                    &mut |npc| {
                        npcs.insert(npc);
                    },
                    &mut |object| {
                        objects.insert(object);
                    },
                );
            }
            for end in quest.starts.iter().chain(&quest.ends) {
                match end {
                    model::Endpoint::Npc(npc) => {
                        npcs.insert(*npc);
                    }
                    model::Endpoint::Object(object) => {
                        objects.insert(*object);
                    }
                    model::Endpoint::Item(_) => {}
                }
            }
            Some((*id, npcs, objects))
        })
        .collect();
    wings
        .iter()
        .filter_map(|correction| {
            let wing = correction.wing_of.as_ref()?;
            let own_npcs: BTreeSet<NpcId> = wing.npcs.iter().copied().collect();
            let own_objects: BTreeSet<ObjectId> = wing.objects.iter().copied().collect();
            let npcs: BTreeSet<NpcId> = whole
                .npcs
                .iter()
                .copied()
                .filter(|id| !listed_npcs.contains(id))
                .chain(wing.npcs.iter().copied())
                .filter(|id| dataset.npcs.contains_key(id))
                .collect();
            let objects: BTreeSet<ObjectId> = whole
                .objects
                .iter()
                .copied()
                .filter(|id| !listed_objects.contains(id))
                .chain(wing.objects.iter().copied())
                .filter(|id| dataset.objects.contains_key(id))
                .collect();
            let quests = touches
                .iter()
                .filter(|(_, npcs, objects)| {
                    let in_listed =
                        !npcs.is_disjoint(&listed_npcs) || !objects.is_disjoint(&listed_objects);
                    let in_own = !npcs.is_disjoint(&own_npcs) || !objects.is_disjoint(&own_objects);
                    !in_listed || in_own
                })
                .map(|(id, ..)| *id)
                .collect();
            let summons = correction
                .summons
                .iter()
                .filter(|summon| npcs.contains(&summon.npc))
                .cloned()
                .collect();
            Some(model::Dungeon {
                id: correction.id,
                name: correction.name.clone(),
                entrances: whole.entrances.clone(),
                levels: wing_levels
                    .get(correction.name.as_str())
                    .copied()
                    .or(whole.levels),
                raid: whole.raid,
                quests,
                npcs: npcs.into_iter().collect(),
                objects: objects.into_iter().collect(),
                run: Some(correction.run.clone()),
                summons,
            })
        })
        .collect()
}

/// What an objective is done on: the NPCs it kills, talks to or uses an item on, or that drop
/// its items, and the objects it uses or that give its items.
fn objective_targets(
    dataset: &Dataset,
    objective: &Objective,
    npc: &mut dyn FnMut(NpcId),
    object: &mut dyn FnMut(ObjectId),
) {
    match objective {
        Objective::Kill { npc: id, .. }
        | Objective::Talk { npc: id }
        | Objective::UseOn { npc: id, .. } => npc(*id),
        Objective::KillAny { npcs: ids, .. } => ids.iter().copied().for_each(npc),
        Objective::Interact { object: id, .. } => object(*id),
        Objective::Collect { item, .. } => {
            for source in dataset.items.get(item).into_iter().flat_map(|i| &i.sources) {
                match source {
                    ItemSource::Drop { npc: id, .. } => npc(*id),
                    ItemSource::Object { object: id, .. } => object(*id),
                    ItemSource::Vendor { .. }
                    | ItemSource::WorldDrop { .. }
                    | ItemSource::Auction { .. } => {}
                }
            }
        }
        Objective::Explore { .. } | Objective::Escort { .. } | Objective::Cast { .. } => {}
    }
}

fn spawnless_targets(
    dataset: &Dataset,
    quests: &[QuestId],
) -> (BTreeSet<NpcId>, BTreeSet<ObjectId>) {
    let mut npcs = BTreeSet::new();
    let mut objects = BTreeSet::new();
    let mut npc = |id: NpcId| {
        if dataset
            .npcs
            .get(&id)
            .is_some_and(|npc| npc.spawns.is_empty())
        {
            npcs.insert(id);
        }
    };
    let mut object = |id: ObjectId| {
        if dataset
            .objects
            .get(&id)
            .is_some_and(|object| object.spawns.is_empty())
        {
            objects.insert(id);
        }
    };
    for quest in quests.iter().filter_map(|id| dataset.quests.get(id)) {
        for objective in &quest.objectives {
            objective_targets(dataset, objective, &mut npc, &mut object);
        }
    }
    (npcs, objects)
}

/// Questie's `friendlyToFaction` (`"A"`, `"H"`, `"AH"`) as factions.
fn friendly_factions(friendly_to: Option<&str>) -> Vec<Faction> {
    let friendly_to = friendly_to.unwrap_or_default();
    let mut factions = Vec::new();
    if friendly_to.contains('A') {
        factions.push(Faction::Alliance);
    }
    if friendly_to.contains('H') {
        factions.push(Faction::Horde);
    }
    factions
}

/// The faction a quest is for, from its race mask; `None` when both factions can take it.
fn quest_faction(required_races: u64) -> Option<Faction> {
    let races = races(required_races)?;
    let first = races.first()?.faction();
    races
        .iter()
        .all(|race| race.faction() == first)
        .then_some(first)
}

/// Reputations only one faction's players can earn (`Faction.dbc` ids): Stormwind, Ironforge,
/// Darnassus, Gnomeregan Exiles, Wildhammer Clan and the Alliance's battleground sides ...
const ALLIANCE_REPUTATIONS: [u32; 8] = [72, 47, 69, 54, 471, 509, 730, 890];
/// ... and Orgrimmar, Thunder Bluff, Undercity, Darkspear Trolls and the Horde's.
const HORDE_REPUTATIONS: [u32; 7] = [76, 81, 68, 530, 510, 729, 889];

/// The faction a quest is for by the reputation it gives, when only one side's players can earn
/// it: In Search of Thaelrid gives Darnassus's.
fn reputation_faction(rewards: &[(u32, i32)]) -> Option<Faction> {
    let gives = |ids: &[u32]| {
        rewards
            .iter()
            .any(|(faction, amount)| *amount > 0 && ids.contains(faction))
    };
    match (gives(&ALLIANCE_REPUTATIONS), gives(&HORDE_REPUTATIONS)) {
        (true, false) => Some(Faction::Alliance),
        (false, true) => Some(Faction::Horde),
        _ => None,
    }
}

/// Whether an NPC with Questie's `friendlyToFaction` (`"A"`, `"H"`, `"AH"`) is friendly to
/// players of `faction`; for quests both factions take, it must be friendly to both.
fn is_friendly(friendly_to: Option<&str>, faction: Option<Faction>) -> bool {
    let Some(friendly_to) = friendly_to else {
        return false;
    };
    match faction {
        Some(Faction::Alliance) => friendly_to.contains('A'),
        Some(Faction::Horde) => friendly_to.contains('H'),
        None => friendly_to.contains('A') && friendly_to.contains('H'),
    }
}

/// A flight node from the dump. The client's `Enum.FlightPathFaction`: 1 Horde, 2 Alliance.
fn dump_node(id: u16, node: &DumpTaxiNode) -> TaxiNode {
    TaxiNode {
        id: TaxiNodeId(id),
        name: node.name.clone(),
        position: Position::new(MapId(node.instance), node.x as f32, node.y as f32),
        faction: match node.faction {
            1 => Some(Faction::Horde),
            2 => Some(Faction::Alliance),
            _ => None,
        },
    }
}

/// The NPCs quests send players to fight: their kill objectives' targets, and those dropping
/// an item the dataset has (one a quest needs, a door's key, a summoning's part).
fn fought(dataset: &Dataset) -> BTreeSet<u32> {
    let mut fought = BTreeSet::new();
    for quest in dataset.quests.values() {
        for objective in &quest.objectives {
            match objective {
                Objective::Kill { npc, .. } => {
                    fought.insert(npc.0);
                }
                Objective::KillAny { npcs, .. } => fought.extend(npcs.iter().map(|npc| npc.0)),
                _ => {}
            }
        }
    }
    for item in dataset.items.values() {
        for source in &item.sources {
            if let ItemSource::Drop { npc, .. } = source {
                fought.insert(npc.0);
            }
        }
    }
    fought
}

/// NPC, object and item ids the imported quests need.
fn referenced(dataset: &Dataset) -> (BTreeSet<u32>, BTreeSet<u32>, BTreeSet<ItemId>) {
    let mut npcs = BTreeSet::new();
    let mut objects = BTreeSet::new();
    let mut items = BTreeSet::new();
    for quest in dataset.quests.values() {
        for endpoint in quest.starts.iter().chain(&quest.ends) {
            match *endpoint {
                Endpoint::Npc(id) => {
                    npcs.insert(id.0);
                }
                Endpoint::Object(id) => {
                    objects.insert(id.0);
                }
                Endpoint::Item(id) => {
                    items.insert(id);
                }
            }
        }
        for objective in &quest.objectives {
            match objective {
                Objective::Kill { npc, .. } => {
                    npcs.insert(npc.0);
                }
                Objective::KillAny { npcs: any, .. } => npcs.extend(any.iter().map(|id| id.0)),
                Objective::Collect { item, .. } => {
                    items.insert(*item);
                }
                Objective::Interact { object, .. } => {
                    objects.insert(object.0);
                }
                Objective::Talk { npc } => {
                    npcs.insert(npc.0);
                }
                Objective::UseOn { npc, item, .. } => {
                    npcs.insert(npc.0);
                    items.extend(*item);
                }
                Objective::Explore { .. } | Objective::Escort { .. } | Objective::Cast { .. } => {}
            }
        }
        items.extend(quest.provided_items.iter().copied());
        items.extend(quest.needs.iter().copied());
    }
    (npcs, objects, items)
}

/// Whether a quest's end trigger is an escort: its text says so ([`ESCORT_WORDS`]), or the
/// quest's objective text asks to escort, protect or defend someone ("Escort Erland through
/// the wolves, to Rane Yorick." for the trigger "Erland must reach Rane Yorick"; "Protect
/// Volcor until you reach the road" for "Help Volcor to the road"). QuestieDB has no escort
/// flag: the party-accept event flag that escorts carry also marks quick scripted events,
/// such as cleansing Mulgore's wells.
fn is_escort(trigger: Option<&str>, objectives: &[String]) -> bool {
    let trigger = trigger.unwrap_or_default().to_lowercase();
    ESCORT_WORDS.iter().any(|word| trigger.contains(word))
        || objectives.iter().any(|line| {
            let line = line.to_lowercase();
            ["escort", "protect", "defend"]
                .iter()
                .any(|word| line.contains(word))
        })
}

fn is_service_npc(npc: &QuestieNpc) -> bool {
    let flags = QuestieNpc::FLAG_INNKEEPER | QuestieNpc::FLAG_FLIGHT_MASTER;
    !npc.spawns.is_empty()
        && (npc.npc_flags & flags != 0
            || is_auctioneer(npc)
            || (npc.npc_flags & QuestieNpc::FLAG_TRAINER != 0 && trainer_class(npc).is_some()))
}

/// An auctioneer of one faction's Auction House, in its cities. The goblins' in Gadgetzan,
/// Everlook and Booty Bay serve both factions from a house of their own, with little in it.
fn is_auctioneer(npc: &QuestieNpc) -> bool {
    npc.npc_flags & QuestieNpc::FLAG_AUCTIONEER != 0
        && !npc.spawns.is_empty()
        && matches!(npc.friendly_to.as_deref(), Some("A" | "H"))
}

/// Whether an item is one any mob in a level range may drop, once in a hundred kills or less
/// (Jade, the Green Hills of Stranglethorn pages): `WORLD_DROP_KINDS` kinds of mob or more
/// drop it, half of them at less than `WORLD_DROP_CHANCE`. Cloth has as many droppers, at half
/// a chance each; wolf meat has 80 that hardly drop it beside the wolves that do.
fn is_world_drop(sources: &[ItemSource]) -> bool {
    let mut chances: Vec<f32> = sources
        .iter()
        .filter_map(|source| match source {
            ItemSource::Drop { chance, .. } => Some(chance.value.chance),
            _ => None,
        })
        .collect();
    if chances.len() < WORLD_DROP_KINDS {
        return false;
    }
    chances.sort_by(f32::total_cmp);
    chances[chances.len() / 2] < WORLD_DROP_CHANCE
}

/// Whether an item that starts a quest may come from any mob of a zone, too rarely to count on
/// ([`ZONE_DROP_KINDS`]): nobody has a rate for it, and that many kinds of mob `outdoors` drop
/// it.
fn is_zone_drop(sources: &[ItemSource], outdoors: impl Fn(NpcId) -> bool) -> bool {
    let mut kinds = 0;
    for source in sources {
        if let ItemSource::Drop { npc, chance } = source {
            if chance.source != Source::Heuristic {
                return false;
            }
            kinds += usize::from(outdoors(*npc));
        }
    }
    kinds >= ZONE_DROP_KINDS
}

/// Whether players sell an item at the Auction House. QuestieDB doesn't say what binds, so this
/// goes by the item's class: trade goods, reagents that are looted (not a warlock's Soul
/// Shard), potions and what professions make, and rare drops of any class but quest items.
/// Not what starts a quest, nor what a vendor sells: that is there for sure.
fn is_auctioned(item: &QuestieItem, sources: &[ItemSource]) -> bool {
    let rare = sources
        .iter()
        .any(|source| matches!(source, ItemSource::WorldDrop { .. }));
    let sold = sources
        .iter()
        .any(|source| matches!(source, ItemSource::Vendor { .. }));
    let looted = sources
        .iter()
        .any(|source| matches!(source, ItemSource::Drop { .. } | ItemSource::Object { .. }));
    if sold
        || item.start_quest.is_some()
        || item.class == QuestieItem::CLASS_QUEST
        || item.flags & QuestieItem::FLAG_MULTI_DROP != 0
    {
        return false;
    }
    rare || match item.class {
        QuestieItem::CLASS_TRADE_GOODS => true,
        QuestieItem::CLASS_REAGENT => looted,
        QuestieItem::CLASS_CONSUMABLE => {
            !looted
                && (item.subclass == QuestieItem::SUBCLASS_POTION
                    || item.flags & QuestieItem::FLAG_PLAYER_CAST != 0)
        }
        _ => false,
    }
}

/// Class trainers are named by their subtitle, e.g. "Warrior Trainer".
fn trainer_class(npc: &QuestieNpc) -> Option<Class> {
    let sub_name = npc.sub_name.as_deref()?;
    Class::ALL
        .into_iter()
        .find(|class| sub_name == format!("{class:?} Trainer"))
}

/// cmangos rank: 0 normal, 1 elite, 2 rare elite, 3 boss, 4 rare.
fn rank(rank: u8) -> Rank {
    match rank {
        1 => Rank::Elite,
        2 => Rank::RareElite,
        3 => Rank::Boss,
        4 => Rank::Rare,
        _ => Rank::Normal,
    }
}

/// QuestieDB race bits (`raceMaskById`).
const fn race_bit(race: Race) -> u64 {
    match race {
        Race::Human => 1,
        Race::Orc => 2,
        Race::Dwarf => 4,
        Race::NightElf => 8,
        Race::Undead => 16,
        Race::Tauren => 32,
        Race::Gnome => 64,
        Race::Troll => 128,
        Race::SkyborneAlliance => 1 << 32,
        Race::SkyborneHorde => 1 << 33,
    }
}

/// QuestieDB class bits (`classKeys`).
const fn class_bit(class: Class) -> u32 {
    match class {
        Class::Warrior => 1,
        Class::Paladin => 2,
        Class::Hunter => 4,
        Class::Rogue => 8,
        Class::Priest => 16,
        Class::Shaman => 64,
        Class::Mage => 128,
        Class::Warlock => 256,
        Class::Druid => 1024,
    }
}

/// `Some(empty)` for "anyone", `None` when no playable race matches.
pub(crate) fn races(mask: u64) -> Option<Vec<Race>> {
    from_mask(mask, &Race::ALL, race_bit)
}

fn classes(mask: u32) -> Option<Vec<Class>> {
    from_mask(mask, &Class::ALL, class_bit)
}

fn from_mask<T: Copy, M>(mask: M, all: &[T], bit: impl Fn(T) -> M) -> Option<Vec<T>>
where
    M: Copy + Default + PartialEq + std::ops::BitAnd<Output = M>,
{
    if mask == M::default() {
        return Some(Vec::new());
    }
    let matching: Vec<T> = all
        .iter()
        .copied()
        .filter(|&value| mask & bit(value) != M::default())
        .collect();
    match matching.len() {
        0 => None,
        n if n == all.len() => Some(Vec::new()),
        _ => Some(matching),
    }
}

/// Whether OpenMap draws this ride in pieces, the ship out of sight between them: a loading
/// screen on the way. Its drawing is the one for the same route that starts at one of the
/// ride's ends and stops at the other (a few yards off: OpenMap rounds them). Grom'gol's
/// zeppelin to Undercity has one, though both its ends are on the Eastern Kingdoms (the player
/// was sent by Orgrimmar: "Instead I should take the zep from grom'gol directly to uc").
fn loading_screen(transport: &OpenMapTransport, sailings: &[OpenMapSailing]) -> bool {
    const NEAR: f64 = 10.0;
    let near = |(map, x, y): (u16, f64, f64), (on, point): (u16, (f64, f64))| {
        map == on && ((x - point.0).powi(2) + (y - point.1).powi(2)).sqrt() <= NEAR
    };
    sailings
        .iter()
        .filter(|sailing| sailing.route == transport.route)
        .find_map(|sailing| {
            let (first_map, first) = sailing.pieces.first()?;
            let (last_map, last) = sailing.pieces.last()?;
            let start = (*first_map, *first.first()?);
            let end = (*last_map, *last.last()?);
            let ends = (near(transport.from, start) && near(transport.to, end))
                || (near(transport.from, end) && near(transport.to, start));
            ends.then_some(sailing.pieces.len() > 1)
        })
        .unwrap_or(false)
}

/// Some of the quest's work is done inside the dungeon: its end trigger is there, or a
/// creature or object it wants has spawns there, or an item it wants drops from one that has.
fn worked_inside(questie: &QuestieDb, quest: &QuestieQuest, dungeon: &Dungeon) -> bool {
    let inside = |spawns: &ZoneSpawns| {
        spawns
            .keys()
            .any(|area| *area == dungeon.area || dungeon.alt_areas.contains(area))
    };
    let npc = |id: &u32| questie.npcs.get(id).is_some_and(|npc| inside(&npc.spawns));
    let object = |id: &u32| {
        questie
            .objects
            .get(id)
            .is_some_and(|object| inside(&object.spawns))
    };
    let objectives = &quest.objectives;
    quest
        .trigger_end
        .as_ref()
        .is_some_and(|trigger| inside(&trigger.spawns))
        || objectives.creatures.iter().any(|target| npc(&target.id))
        || objectives
            .kill_credit
            .iter()
            .flat_map(|credit| &credit.npcs)
            .any(npc)
        || objectives.objects.iter().any(|target| object(&target.id))
        || objectives
            .items
            .iter()
            .filter_map(|target| questie.items.get(&target.id))
            .any(|item| item.npc_drops.iter().any(npc) || item.object_drops.iter().any(object))
}

#[cfg(test)]
mod tests {
    use testresult::TestResult;

    use super::*;
    use crate::dump::MapPlacement;
    use crate::dump::UiMap;
    use crate::questie::records::Givers;
    use crate::questie::records::ObjectiveTarget;
    use crate::questie::records::Objectives;
    use crate::questie::records::QuestieItem;
    use crate::questie::records::QuestieObject;
    use crate::questie::records::SpawnPoint;
    use crate::questie::support::DropRate;

    #[test]
    fn escorts_are_told_by_their_text() {
        let lines = |text: &str| vec![text.to_owned()];
        // The trigger says so, or the objective text does.
        assert!(is_escort(Some("Escort Miran to the excavation site"), &[]));
        assert!(is_escort(Some("Defend Shakes O'Breen"), &[]));
        assert!(is_escort(
            Some("Melizza Brimbuzzle escorted to safety"),
            &[]
        ));
        assert!(is_escort(
            Some("Erland must reach Rane Yorick"),
            &lines("Escort Erland through the wolves, to Rane Yorick.")
        ));
        assert!(is_escort(
            Some("Help Volcor to the road"),
            &lines("Protect Volcor until you reach the road, then speak to Terenthis.")
        ));
        // Places to reach, and quick scripted events, are not.
        assert!(!is_escort(
            Some("Cleanse the Wildmane Well"),
            &lines("Use the Wildmane Cleansing Totem at the Wildmane Water Well.")
        ));
        assert!(!is_escort(Some("Enter the Dead Fields"), &[]));
        assert!(!is_escort(None, &[]));
    }

    fn spawns(zone: u16, points: &[(f32, f32)]) -> ZoneSpawns {
        BTreeMap::from([(
            zone,
            points.iter().map(|&(x, y)| SpawnPoint { x, y }).collect(),
        )])
    }

    fn npc(id: u32, name: &str, rank: u8, spawns: ZoneSpawns) -> QuestieNpc {
        QuestieNpc {
            id,
            name: name.to_owned(),
            min_level: 2,
            max_level: 3,
            rank,
            spawns,
            zone_id: 12,
            quest_starts: Vec::new(),
            quest_ends: Vec::new(),
            friendly_to: None,
            faction: None,
            sub_name: None,
            npc_flags: 0,
        }
    }

    /// One zone (12 → UiMap 1429) whose map spans 1000 × 1000 yards from (0, 0).
    fn inputs_fixture() -> (QuestieDb, ClientDump) {
        let quest = QuestieQuest {
            id: 7,
            name: "Kobold Camp Cleanup".to_owned(),
            started_by: Givers {
                npcs: vec![197],
                ..Givers::default()
            },
            finished_by: Givers {
                npcs: vec![197],
                ..Givers::default()
            },
            required_level: 1,
            quest_level: 2,
            required_races: 0,
            required_classes: 0,
            objectives_text: vec!["Kill 10 Kobold Vermin and bring 4 Candles.".to_owned()],
            trigger_end: None,
            objectives: Objectives {
                creatures: vec![ObjectiveTarget {
                    id: 6,
                    text: None,
                    icon: None,
                }],
                items: vec![ObjectiveTarget {
                    id: 772,
                    text: None,
                    icon: None,
                }],
                ..Objectives::default()
            },
            source_item: None,
            pre_quest_group: vec![999],
            pre_quest_single: Vec::new(),
            exclusive_to: Vec::new(),
            zone_or_sort: 12,
            required_skill: None,
            required_source_items: Vec::new(),
            next_quest_in_chain: None,
            quest_flags: 0,
            special_flags: 0,
            parent_quest: None,
            breadcrumb_for: None,
            breadcrumbs: Vec::new(),
            required_max_level: None,
            reputation_reward: Vec::new(),
            required_min_rep: None,
            required_max_rep: None,
        };
        let mut questie = QuestieDb::default();
        questie.quests.insert(7, quest);
        questie.npcs.insert(
            197,
            npc(197, "Marshal McBride", 0, spawns(12, &[(50.0, 50.0)])),
        );
        questie
            .npcs
            .insert(6, npc(6, "Kobold Vermin", 1, spawns(12, &[(10.0, 20.0)])));
        questie
            .npcs
            .insert(7, npc(7, "Kobold Worker", 0, spawns(12, &[(12.0, 22.0)])));
        questie.items.insert(
            772,
            QuestieItem {
                id: 772,
                name: "Large Candle".to_owned(),
                npc_drops: vec![6, 7],
                object_drops: Vec::new(),
                item_drops: Vec::new(),
                start_quest: None,
                quest_rewards: Vec::new(),
                flags: 0,
                class: QuestieItem::CLASS_QUEST,
                subclass: 0,
                vendors: Vec::new(),
            },
        );
        let dump = ClientDump {
            build: Some("test".to_owned()),
            maps: BTreeMap::from([(
                1429,
                UiMap {
                    name: "Elwynn Forest".to_owned(),
                    map_type: 3,
                    parent: 1415,
                    placement: Some(MapPlacement {
                        instance: 0,
                        origin: [0.0, 0.0],
                        right: [1000.0, 0.0],
                        down: [0.0, 1000.0],
                    }),
                },
            )]),
            ..ClientDump::default()
        };
        (questie, dump)
    }

    #[test]
    fn converts_a_quest_with_its_world() -> testresult::TestResult {
        let (questie, dump) = inputs_fixture();
        let quest_xp = BTreeMap::from([(
            7,
            QuestXp {
                level: 2,
                xp: 450,
                traced: true,
            },
        )]);
        let drops = BTreeMap::from([(
            772,
            BTreeMap::from([(
                6,
                DropRate {
                    percent: 40.0,
                    origin: DropOrigin::Wowhead,
                },
            )]),
        )]);
        let area_to_ui_map = BTreeMap::from([(12, 1429)]);
        let dungeons = BTreeMap::new();
        let (dataset, report) = convert(&Inputs {
            questie: &questie,
            questie_version: Some("1.0"),
            quest_xp: &quest_xp,
            drops: &drops,
            area_to_ui_map: &area_to_ui_map,
            sub_zones: &BTreeMap::new(),
            terrain: &[],
            dungeons: &dungeons,
            named_like_dungeons: &BTreeMap::new(),
            instance_areas: &BTreeMap::new(),
            dungeon_runs: &[],
            hidden: &BTreeSet::new(),
            keep_npcs: &BTreeSet::new(),
            door_keys: &BTreeSet::new(),
            dump: &dump,
            openmap: None,
        });

        let quest = &dataset.quests[&QuestId(7)];
        assert_eq!(quest.xp, Sourced::new(450, Source::QuestieTrace));
        assert_eq!(
            quest.objectives[0],
            Objective::Kill {
                npc: NpcId(6),
                count: Sourced::new(10, Source::Heuristic),
            }
        );
        assert_eq!(
            quest.objectives[1].count(),
            4,
            "plural 'Candles' for 'Large Candle'"
        );
        assert!(
            quest.has_tag(QuestTag::Elite),
            "Kobold Vermin is rank 1 here"
        );
        assert_eq!(quest.suggested_group, 2);
        assert!(
            quest.prerequisites.all_of.is_empty(),
            "unknown quest 999 removed"
        );
        assert_eq!(report.dangling_references_removed, 1);

        // 50% / 50% of a 1000-yard map.
        let marshal = &dataset.npcs[&NpcId(197)];
        assert_eq!(marshal.spawns, vec![Position::new(MapId(0), 500.0, 500.0)]);

        let candle = &dataset.items[&ItemId(772)];
        assert_eq!(candle.sources.len(), 2);
        let known = candle.sources[0].chance().ok_or("drop")?;
        assert_eq!(known.source, Source::Wowhead);
        assert!((known.value.chance - 0.4).abs() < 1e-6);
        // Kobold Worker drops it too, without a rate: gets the lowest known rate.
        let guessed = candle.sources[1].chance().ok_or("drop")?;
        assert_eq!(guessed.source, Source::Heuristic);
        assert!((guessed.value.chance - 0.4).abs() < 1e-6);
        assert_eq!(report.guessed_drop_rates_from_other_npcs, 1);
        assert_eq!(report.guessed_drop_rates_default, 0);
        Ok(())
    }

    #[test]
    fn a_quest_item_one_named_mob_drops_is_sure() -> testresult::TestResult {
        let (mut questie, dump) = inputs_fixture();
        // Quest 8 starts from a letter only the Kobold Worker drops, quest 9 from a map both
        // kobolds drop, quest 10 from a tooth only Kobold Diggers drop, all over the place;
        // quest 11, "WANTED: Ghostmaw", collects the fang of Ghostmaw, seen all over the place
        // too, and quest 12 a claw of any Kobold Digger. Questie gives none a rate.
        let everywhere: Vec<(f32, f32)> = (0..=NAMED_SPAWNS)
            .map(|spawn| (spawn as f32, 30.0))
            .collect();
        questie
            .npcs
            .insert(8, npc(8, "Kobold Digger", 0, spawns(12, &everywhere)));
        for (quest, item, droppers) in [(8, 900, vec![7]), (9, 901, vec![6, 7]), (10, 902, vec![8])]
        {
            let mut started = questie.quests[&7].clone();
            started.id = quest;
            started.started_by = Givers {
                items: vec![item],
                ..Givers::default()
            };
            questie.quests.insert(quest, started);
            questie.items.insert(
                item,
                QuestieItem {
                    id: item,
                    name: format!("Starter {item}"),
                    npc_drops: droppers,
                    object_drops: Vec::new(),
                    item_drops: Vec::new(),
                    start_quest: None,
                    quest_rewards: Vec::new(),
                    flags: 0,
                    class: QuestieItem::CLASS_QUEST,
                    subclass: 0,
                    vendors: Vec::new(),
                },
            );
        }
        questie
            .npcs
            .insert(9, npc(9, "Ghostmaw", 1, spawns(12, &everywhere)));
        for (quest, name, item, item_name, dropper) in [
            (11, "WANTED: Ghostmaw", 903, "Ghostmaw's Fang", 9),
            (12, "Digger Claws", 904, "Digger Claw", 8),
        ] {
            let mut collecting = questie.quests[&7].clone();
            collecting.id = quest;
            collecting.name = name.to_owned();
            collecting.objectives.items = vec![ObjectiveTarget {
                id: item,
                text: None,
                icon: None,
            }];
            questie.quests.insert(quest, collecting);
            questie.items.insert(
                item,
                QuestieItem {
                    id: item,
                    name: item_name.to_owned(),
                    npc_drops: vec![dropper],
                    object_drops: Vec::new(),
                    item_drops: Vec::new(),
                    start_quest: None,
                    quest_rewards: Vec::new(),
                    flags: 0,
                    class: QuestieItem::CLASS_QUEST,
                    subclass: 0,
                    vendors: Vec::new(),
                },
            );
        }
        let (dataset, report) = convert(&Inputs {
            questie: &questie,
            questie_version: Some("1.0"),
            quest_xp: &BTreeMap::new(),
            drops: &BTreeMap::new(),
            area_to_ui_map: &BTreeMap::from([(12, 1429)]),
            sub_zones: &BTreeMap::new(),
            terrain: &[],
            dungeons: &BTreeMap::new(),
            named_like_dungeons: &BTreeMap::new(),
            instance_areas: &BTreeMap::new(),
            dungeon_runs: &[],
            hidden: &BTreeSet::new(),
            keep_npcs: &BTreeSet::new(),
            door_keys: &BTreeSet::new(),
            dump: &dump,
            openmap: None,
        });
        let chance = |item: u32| -> Result<(f32, Source), &str> {
            dataset.items[&ItemId(item)].sources[0]
                .chance()
                .map(|chance| (chance.value.chance, chance.source))
                .ok_or("a drop")
        };
        let (letter, source) = chance(900)?;
        assert_eq!(source, Source::Heuristic, "still a guess");
        assert!((letter - 1.0).abs() < 1e-6);
        assert!(
            (chance(901)?.0 - GUESSED_DROP_CHANCE).abs() < 1e-6,
            "several droppers"
        );
        assert!(
            (chance(902)?.0 - GUESSED_DROP_CHANCE).abs() < 1e-6,
            "a kind of mob"
        );
        let (fang, source) = chance(903)?;
        assert_eq!(source, Source::Heuristic, "still a guess");
        assert!(
            (fang - 1.0).abs() < 1e-6,
            "the mob the quest is named after"
        );
        assert!(
            (chance(904)?.0 - GUESSED_DROP_CHANCE).abs() < 1e-6,
            "a kind of mob's"
        );
        assert_eq!(report.guessed_sure_named_drops, 2);
        Ok(())
    }

    #[test]
    fn rare_drops_from_any_mob_are_never_farmed_but_sold_at_the_auction_house() {
        let drops = |kinds: usize, chance: f32| -> Vec<ItemSource> {
            (0..kinds)
                .map(|npc| ItemSource::Drop {
                    npc: NpcId(npc as u32),
                    chance: Sourced::new(DropChance::new(chance, None), Source::Wowhead),
                })
                .collect()
        };
        // Jade, 1 in 100 from 200 kinds of mob, one of them at 20 in 100; not cloth, half of
        // the time from as many; nor wolf meat, stray loot of 80 kinds besides the wolves.
        let mut jade = drops(199, 0.008);
        jade.extend(drops(1, 0.2));
        assert!(is_world_drop(&jade));
        assert!(!is_world_drop(&drops(200, 0.5)));
        assert!(!is_world_drop(&drops(80, 0.001)));
        // OOX-17/TN Distress Beacon: 61 kinds of mob in Tanaris and 22 in Zul'Farrak, and no
        // rate from any. Not a letter from 17 kinds, a dungeon's own, nor one with known rates.
        let guessed = |kinds: usize| -> Vec<ItemSource> {
            (0..kinds)
                .map(|npc| ItemSource::Drop {
                    npc: NpcId(npc as u32),
                    chance: Sourced::new(
                        DropChance::new(GUESSED_DROP_CHANCE, None),
                        Source::Heuristic,
                    ),
                })
                .collect()
        };
        let in_tanaris = |npc: NpcId| npc.0 < 61;
        assert!(is_zone_drop(&guessed(83), in_tanaris));
        assert!(!is_zone_drop(&guessed(17), in_tanaris));
        assert!(!is_zone_drop(&guessed(78), |_| false));
        assert!(!is_zone_drop(&drops(83, 0.25), in_tanaris));

        let item = |class: u8, subclass: u8, flags: u32| QuestieItem {
            id: 1529,
            name: "Jade".to_owned(),
            npc_drops: Vec::new(),
            object_drops: Vec::new(),
            item_drops: Vec::new(),
            start_quest: None,
            quest_rewards: Vec::new(),
            flags,
            class,
            subclass,
            vendors: Vec::new(),
        };
        let world = [ItemSource::WorldDrop {
            source: Source::Heuristic,
        }];
        let sold = [ItemSource::Vendor { npc: NpcId(1) }];
        let goods = item(QuestieItem::CLASS_TRADE_GOODS, 11, 0);
        assert!(is_auctioned(&goods, &world));
        assert!(is_auctioned(&goods, &drops(3, 0.4)), "meat");
        assert!(!is_auctioned(&goods, &sold), "a vendor has it for sure");
        // The Green Hills of Stranglethorn pages, but not quest items nor quest starters.
        let page = item(QuestieItem::CLASS_MISCELLANEOUS, 0, 0);
        assert!(is_auctioned(&page, &world));
        assert!(!is_auctioned(&page, &drops(2, 0.4)));
        assert!(!is_auctioned(&item(QuestieItem::CLASS_QUEST, 0, 0), &world));
        let starter = QuestieItem {
            start_quest: Some(635),
            ..page.clone()
        };
        assert!(!is_auctioned(&starter, &world));
        // Frost Oil and dynamite are made by professions, a Soul Shard binds, the Azure Key
        // is everyone's own.
        let made = QuestieItem::FLAG_PLAYER_CAST;
        assert!(is_auctioned(
            &item(QuestieItem::CLASS_CONSUMABLE, 0, made),
            &[]
        ));
        assert!(!is_auctioned(
            &item(QuestieItem::CLASS_CONSUMABLE, 8, 0),
            &[]
        ));
        assert!(!is_auctioned(&item(QuestieItem::CLASS_REAGENT, 0, 0), &[]));
        let own = QuestieItem::FLAG_MULTI_DROP;
        assert!(!is_auctioned(
            &item(QuestieItem::CLASS_MISCELLANEOUS, 0, own),
            &world
        ));
    }

    #[test]
    fn only_a_factions_own_auctioneers_are_used() {
        let auctioneer = |friendly: &str| QuestieNpc {
            friendly_to: Some(friendly.to_owned()),
            npc_flags: QuestieNpc::FLAG_AUCTIONEER,
            ..npc(8673, "Auctioneer Thathung", 0, spawns(12, &[(50.0, 50.0)]))
        };
        assert!(is_auctioneer(&auctioneer("H")) && is_service_npc(&auctioneer("H")));
        // The goblins' in Gadgetzan, Everlook and Booty Bay.
        assert!(!is_auctioneer(&auctioneer("AH")));
        assert!(!is_auctioneer(&npc(
            1,
            "Townsman",
            0,
            spawns(12, &[(50.0, 50.0)])
        )));
    }

    #[test]
    fn items_a_quest_needs_first_are_kept_where_they_can_be_got() -> testresult::TestResult {
        // As The Sacred Flame needs an Etched Phial the Raynewood dryads carry before the
        // moonwell fills it (the player: "This one requires a drop before you can fill it"):
        // the candles it asks for, a phial a dryad drops, a key someone hands over, and one
        // only stray loot has (Tazan's Key, 0.02% from Gamon).
        let (mut questie, dump) = inputs_fixture();
        questie
            .npcs
            .insert(8, npc(8, "Laughing Sister", 0, spawns(12, &[(70.0, 70.0)])));
        let quest = questie.quests.get_mut(&7).ok_or("quest 7")?;
        quest.required_source_items = vec![772, 905, 906, 905, 907];
        for (item, name, droppers) in [
            (905, "Etched Phial", vec![8]),
            (906, "Key", Vec::new()),
            (907, "Tazan's Key", vec![7]),
        ] {
            questie.items.insert(
                item,
                QuestieItem {
                    id: item,
                    name: name.to_owned(),
                    npc_drops: droppers,
                    object_drops: Vec::new(),
                    item_drops: Vec::new(),
                    start_quest: None,
                    quest_rewards: Vec::new(),
                    flags: 0,
                    class: QuestieItem::CLASS_QUEST,
                    subclass: 0,
                    vendors: Vec::new(),
                },
            );
        }
        let stray = BTreeMap::from([(
            907,
            BTreeMap::from([(
                7,
                DropRate {
                    percent: 0.02,
                    origin: DropOrigin::Wowhead,
                },
            )]),
        )]);
        let (dataset, report) = convert(&Inputs {
            questie: &questie,
            questie_version: Some("1.0"),
            quest_xp: &BTreeMap::new(),
            drops: &stray,
            area_to_ui_map: &BTreeMap::from([(12, 1429)]),
            sub_zones: &BTreeMap::new(),
            terrain: &[],
            dungeons: &BTreeMap::new(),
            named_like_dungeons: &BTreeMap::new(),
            instance_areas: &BTreeMap::new(),
            dungeon_runs: &[],
            hidden: &BTreeSet::new(),
            keep_npcs: &BTreeSet::new(),
            door_keys: &BTreeSet::new(),
            dump: &dump,
            openmap: None,
        });
        assert_eq!(dataset.quests[&QuestId(7)].needs, [ItemId(905)]);
        let phial = dataset.items.get(&ItemId(905)).ok_or("the phial")?;
        assert!(matches!(
            phial.sources.as_slice(),
            [ItemSource::Drop { npc: NpcId(8), .. }]
        ));
        assert!(dataset.npcs.contains_key(&NpcId(8)), "its dryads");
        assert_eq!((report.needs_kept, report.needs_without_source), (1, 2));
        Ok(())
    }

    #[test]
    fn work_questie_doesnt_list_is_marked() {
        let (mut questie, dump) = inputs_fixture();
        // Forever's own quests with no objectives: one handed in where it is taken (Upstream
        // Contamination's shape), one taken here and handed in there (a delivery); and one of
        // Classic's handed in where taken (The Hunt Completed's shape).
        for (id, ender) in [(90100, 197), (90101, 7), (8, 197)] {
            let mut quest = questie.quests[&7].clone();
            quest.id = id;
            quest.objectives = Objectives::default();
            quest.finished_by = Givers {
                npcs: vec![ender],
                ..Givers::default()
            };
            questie.quests.insert(id, quest);
        }
        let (dataset, report) = convert(&Inputs {
            questie: &questie,
            questie_version: Some("1.0"),
            quest_xp: &BTreeMap::new(),
            drops: &BTreeMap::new(),
            area_to_ui_map: &BTreeMap::from([(12, 1429)]),
            sub_zones: &BTreeMap::new(),
            terrain: &[],
            dungeons: &BTreeMap::new(),
            named_like_dungeons: &BTreeMap::new(),
            instance_areas: &BTreeMap::new(),
            dungeon_runs: &[],
            hidden: &BTreeSet::new(),
            keep_npcs: &BTreeSet::new(),
            door_keys: &BTreeSet::new(),
            dump: &dump,
            openmap: None,
        });
        let unknown = |id: u32| dataset.quests[&QuestId(id)].has_tag(QuestTag::UnknownWork);
        assert!(unknown(90100), "Forever's, handed in where taken");
        assert!(!unknown(90101), "a delivery");
        assert!(!unknown(8), "Classic's data lists its work");
        assert!(!unknown(7), "it has objectives");
        assert_eq!(report.unknown_work.len(), 1);
    }

    #[test]
    fn a_book_handed_in_has_nothing_to_accept() {
        let (mut questie, dump) = inputs_fixture();
        // The Lessons of Ta'zo's shape: the librarian (197) and the mural (300) start it, the
        // librarian ends it, and the book, from the mural only, is its one objective. A quest
        // from an NPC asking for an item from that same object is no such thing.
        questie.objects.insert(
            300,
            QuestieObject {
                id: 300,
                name: "Mural of Ta'zo".to_owned(),
                quest_starts: vec![90102],
                quest_ends: Vec::new(),
                spawns: spawns(12, &[(30.0, 40.0)]),
                zone_id: 12,
            },
        );
        questie.items.insert(
            900,
            QuestieItem {
                id: 900,
                name: "The Lessons of Ta'zo".to_owned(),
                npc_drops: Vec::new(),
                object_drops: vec![300],
                item_drops: Vec::new(),
                start_quest: None,
                quest_rewards: Vec::new(),
                flags: 0,
                class: QuestieItem::CLASS_QUEST,
                subclass: 0,
                vendors: Vec::new(),
            },
        );
        for (id, objects) in [(90102, vec![300]), (90103, Vec::new())] {
            let mut quest = questie.quests[&7].clone();
            quest.id = id;
            quest.pre_quest_group = Vec::new();
            quest.name = if objects.is_empty() {
                "Kobold Lore"
            } else {
                "The Lessons of Ta'zo"
            }
            .to_owned();
            quest.objectives_text = vec!["Bring the book to the librarian.".to_owned()];
            quest.started_by.objects = objects;
            quest.objectives = Objectives {
                items: vec![ObjectiveTarget {
                    id: 900,
                    text: None,
                    icon: None,
                }],
                ..Objectives::default()
            };
            questie.quests.insert(id, quest);
        }
        let (dataset, report) = convert(&Inputs {
            questie: &questie,
            questie_version: Some("1.0"),
            quest_xp: &BTreeMap::new(),
            drops: &BTreeMap::new(),
            area_to_ui_map: &BTreeMap::from([(12, 1429)]),
            sub_zones: &BTreeMap::new(),
            terrain: &[],
            dungeons: &BTreeMap::new(),
            named_like_dungeons: &BTreeMap::new(),
            instance_areas: &BTreeMap::new(),
            dungeon_runs: &[],
            hidden: &BTreeSet::new(),
            keep_npcs: &BTreeSet::new(),
            door_keys: &BTreeSet::new(),
            dump: &dump,
            openmap: None,
        });
        let book = &dataset.quests[&QuestId(90102)];
        assert!(book.has_tag(QuestTag::HandIn));
        assert_eq!(book.starts, vec![Endpoint::Object(ObjectId(300))]);
        assert_eq!(book.ends, vec![Endpoint::Npc(NpcId(197))]);
        assert!(book.objectives.is_empty(), "looted as it is taken");
        assert_eq!(book.provided_items, vec![ItemId(900)]);
        assert!(dataset.items.contains_key(&ItemId(900)));
        let asked = &dataset.quests[&QuestId(90103)];
        assert!(!asked.has_tag(QuestTag::HandIn));
        assert_eq!(asked.objectives.len(), 1);
        assert_eq!(
            report.hand_ins,
            vec![(90102, "The Lessons of Ta'zo".to_owned())]
        );
    }

    #[test]
    fn a_breadcrumb_closes_once_its_quest_is_taken() {
        let (mut questie, dump) = inputs_fixture();
        let quest = questie.quests[&7].clone();
        // Lost Deathstalkers (428) leads to Wild Hearts (429). QuestieDB says so on either side,
        // or both: 430 names its breadcrumb only from the target's side.
        let breadcrumb = |id, target| QuestieQuest {
            id,
            pre_quest_group: Vec::new(),
            breadcrumb_for: target,
            ..quest.clone()
        };
        questie.quests.insert(428, breadcrumb(428, Some(429)));
        questie.quests.insert(431, breadcrumb(431, None));
        questie.quests.insert(
            429,
            QuestieQuest {
                id: 429,
                pre_quest_group: Vec::new(),
                breadcrumbs: vec![428, 431],
                ..quest.clone()
            },
        );
        let (dataset, report) = convert(&Inputs {
            questie: &questie,
            questie_version: None,
            quest_xp: &BTreeMap::new(),
            drops: &BTreeMap::new(),
            area_to_ui_map: &BTreeMap::from([(12, 1429)]),
            sub_zones: &BTreeMap::new(),
            terrain: &[],
            dungeons: &BTreeMap::new(),
            named_like_dungeons: &BTreeMap::new(),
            instance_areas: &BTreeMap::new(),
            dungeon_runs: &[],
            hidden: &BTreeSet::new(),
            keep_npcs: &BTreeSet::new(),
            door_keys: &BTreeSet::new(),
            dump: &dump,
            openmap: None,
        });
        for id in [428, 431] {
            assert_eq!(
                dataset.quests[&QuestId(id)].prerequisites.exclusive_with,
                vec![QuestId(429)],
                "{id}"
            );
        }
        assert!(
            dataset.quests[&QuestId(429)]
                .prerequisites
                .exclusive_with
                .is_empty()
        );
        assert_eq!(report.breadcrumbs, 2);
    }

    #[test]
    fn flight_hops_get_reverse_direction() {
        let (questie, mut dump) = inputs_fixture();
        let node = |name: &str, x| crate::dump::DumpTaxiNode {
            name: name.to_owned(),
            faction: 1,
            instance: 0,
            x,
            y: 0.0,
        };
        dump.taxi_nodes.insert(21, node("Kargath", 0.0));
        dump.taxi_nodes.insert(75, node("Thorium Point", 300.0));
        // One recorded hop, plus one to a node without a position.
        dump.routes = vec![(75, 21), (75, 999)];
        let (dataset, report) = convert(&Inputs {
            questie: &questie,
            questie_version: None,
            quest_xp: &BTreeMap::new(),
            drops: &BTreeMap::new(),
            area_to_ui_map: &BTreeMap::new(),
            sub_zones: &BTreeMap::new(),
            terrain: &[],
            dungeons: &BTreeMap::new(),
            named_like_dungeons: &BTreeMap::new(),
            instance_areas: &BTreeMap::new(),
            dungeon_runs: &[],
            hidden: &BTreeSet::new(),
            keep_npcs: &BTreeSet::new(),
            door_keys: &BTreeSet::new(),
            dump: &dump,
            openmap: None,
        });
        let hops: Vec<(u16, u16, f32)> = dataset
            .taxi_paths
            .iter()
            .map(|path| (path.from.0, path.to.0, path.length.value))
            .collect();
        assert_eq!(hops, vec![(21, 75, 300.0), (75, 21, 300.0)]);
        assert_eq!(report.reverse_flight_hops_added, 2);
        assert_eq!(report.flight_hops_unknown_node, 2);
        let faction = dataset.taxi_nodes[&TaxiNodeId(21)].faction;
        assert_eq!(faction, Some(Faction::Horde));
    }

    /// Wailing Caverns (area 718) entered at (40%, 40%) of the 1000-yard zone, with a quest
    /// sorted under it whose Deviate Ravager lives only inside, and a Deviate Coiler found both
    /// inside and in the zone. With OpenMap, the entrance is its portal.
    fn dungeon_inputs() -> (QuestieDb, ClientDump, BTreeMap<u16, Dungeon>) {
        let (mut questie, dump) = inputs_fixture();
        let mut quest = questie.quests[&7].clone();
        quest.id = 8;
        quest.name = "Deviate Eradication".to_owned();
        quest.zone_or_sort = 718;
        quest.pre_quest_group = Vec::new();
        quest.objectives_text = vec!["Kill 7 Deviate Ravagers.".to_owned()];
        quest.objectives = Objectives {
            creatures: vec![
                ObjectiveTarget {
                    id: 30,
                    text: None,
                    icon: None,
                },
                ObjectiveTarget {
                    id: 32,
                    text: None,
                    icon: None,
                },
            ],
            ..Objectives::default()
        };
        questie.quests.insert(8, quest);
        questie.npcs.insert(
            30,
            npc(30, "Deviate Ravager", 1, spawns(718, &[(-1.0, -1.0)])),
        );
        let mut coiler = spawns(718, &[(-1.0, -1.0)]);
        coiler.extend(spawns(12, &[(12.0, 22.0)]));
        questie
            .npcs
            .insert(31, npc(31, "Deviate Coiler", 1, coiler));
        // No spawns at all, as QuestieDB has Lady Anacondra.
        questie
            .npcs
            .insert(32, npc(32, "Lady Anacondra", 1, ZoneSpawns::new()));
        // Imported only as a quest's target.
        if let Some(quest) = questie.quests.get_mut(&7) {
            quest.objectives.creatures.push(ObjectiveTarget {
                id: 31,
                text: None,
                icon: None,
            });
        }
        let dungeons = BTreeMap::from([(
            718,
            Dungeon {
                area: 718,
                name: "Wailing Caverns".to_owned(),
                alt_areas: Vec::new(),
                parent_zone: 12,
                entrances: vec![(12, 40.0, 40.0)],
            },
        )]);
        (questie, dump, dungeons)
    }

    #[test]
    fn dungeons_get_their_portal_quests_and_what_is_found_inside() {
        use crate::openmap::OpenMapInstance;
        use crate::openmap::OpenMapWing;

        let (mut questie, dump, dungeons) = dungeon_inputs();
        // Lady Anacondra summoned with a Mallet, made from the Sacred Mallet a keeper outside
        // drops, as Gahz'rilla is: their items imported for it, the drop rate by hand.
        questie
            .npcs
            .insert(33, npc(33, "Keeper", 1, spawns(12, &[(30.0, 30.0)])));
        for (id, name, npc_drops) in [(40, "Sacred Mallet", vec![33]), (41, "Mallet", vec![])] {
            questie.items.insert(
                id,
                QuestieItem {
                    id,
                    name: name.to_owned(),
                    npc_drops,
                    object_drops: Vec::new(),
                    item_drops: Vec::new(),
                    start_quest: None,
                    quest_rewards: Vec::new(),
                    flags: 0,
                    class: QuestieItem::CLASS_QUEST,
                    subclass: 0,
                    vendors: Vec::new(),
                },
            );
        }
        let chance = Sourced::new(DropChance::new(0.9, None), Source::Wowhead);
        let summon = |npc| model::Summon {
            npc: NpcId(npc),
            item: ItemId(41),
            from: ItemId(40),
            at: Position::new(MapId(0), 300.0, 300.0),
            place: "the Altar".to_owned(),
            chance: Some(chance),
            source: Source::Manual,
            note: String::new(),
        };
        let openmap = OpenMapData {
            instances: vec![OpenMapInstance {
                at: OpenMapSpot::World(0, 450.0, 420.0),
                wings: vec![OpenMapWing {
                    map: 43,
                    name: "Wailing Caverns".to_owned(),
                    raid: false,
                    min_level: 15,
                    max_level: 24,
                }],
            }],
            ..OpenMapData::default()
        };
        let run = model::DungeonRun {
            kills: 150,
            mob_levels: LevelRange::new(17, 21),
            source: Source::Manual,
            note: String::new(),
        };
        let runs = [
            model::DungeonCorrection {
                id: DungeonId(718),
                name: "Wailing Caverns".to_owned(),
                run: run.clone(),
                wing_of: None,
                // The keeper isn't inside: left out.
                summons: vec![summon(32), summon(33)],
            },
            model::DungeonCorrection {
                id: DungeonId(999),
                name: "Nowhere".to_owned(),
                run: run.clone(),
                wing_of: None,
                summons: Vec::new(),
            },
        ];
        let (dataset, report) = convert(&Inputs {
            questie: &questie,
            questie_version: None,
            quest_xp: &BTreeMap::new(),
            drops: &BTreeMap::new(),
            area_to_ui_map: &BTreeMap::from([(12, 1429)]),
            sub_zones: &BTreeMap::new(),
            terrain: &[],
            dungeons: &dungeons,
            named_like_dungeons: &BTreeMap::new(),
            instance_areas: &BTreeMap::from([(43, 718)]),
            dungeon_runs: &runs,
            hidden: &BTreeSet::new(),
            keep_npcs: &BTreeSet::new(),
            door_keys: &BTreeSet::new(),
            dump: &dump,
            openmap: Some(&openmap),
        });
        let portal = Position::new(MapId(0), 450.0, 420.0);
        let caverns = &dataset.dungeons[&DungeonId(718)];
        assert_eq!(caverns.entrances, vec![portal]);
        assert_eq!(caverns.levels, Some(LevelRange::new(15, 24)));
        assert!(!caverns.raid);
        assert_eq!(caverns.quests, vec![QuestId(8)]);
        assert_eq!(caverns.npcs, vec![NpcId(30), NpcId(31), NpcId(32)]);
        assert_eq!(report.dungeon_spawnless, 1);
        assert_eq!(caverns.run, Some(run));
        assert!(dataset.quests[&QuestId(8)].has_tag(QuestTag::Dungeon));
        // Spawns inside stand at the portal, the coiler's outside ones where they are.
        assert_eq!(dataset.npcs[&NpcId(30)].spawns, vec![portal]);
        assert_eq!(
            dataset.npcs[&NpcId(31)].spawns,
            vec![Position::new(MapId(0), 120.0, 220.0), portal]
        );
        assert!(caverns.is_inside(&portal));
        assert_eq!(report.dungeon_portals, 1);
        assert_eq!(report.dungeon_runs, 1);
        assert_eq!(caverns.summons, vec![summon(32)]);
        assert_eq!(dataset.items[&ItemId(41)].sources, Vec::new());
        assert_eq!(
            dataset.items[&ItemId(40)].sources,
            vec![ItemSource::Drop {
                npc: NpcId(33),
                chance
            }]
        );
        assert!(dataset.npcs.contains_key(&NpcId(33)));
        assert_eq!(
            report.dungeon_runs_unmatched,
            vec![
                "Nowhere (dungeon 999)",
                "npc 33 isn't inside Wailing Caverns"
            ]
        );
    }

    #[test]
    fn a_dungeon_run_a_wing_at_a_time_is_a_dungeon_each() {
        use crate::openmap::OpenMapInstance;
        use crate::openmap::OpenMapWing;

        let (mut questie, dump, dungeons) = dungeon_inputs();
        // Quest 8 kills the ravagers (lower wing) and Lady Anacondra (upper); 9 only coilers,
        // found all over; 10 only ravagers.
        for (id, creatures) in [(9, vec![31]), (10, vec![30])] {
            let mut quest = questie.quests[&8].clone();
            quest.id = id;
            quest.objectives.creatures = creatures
                .into_iter()
                .map(|id| ObjectiveTarget {
                    id,
                    text: None,
                    icon: None,
                })
                .collect();
            questie.quests.insert(id, quest);
        }
        let wing = |name: &str, min_level, max_level| OpenMapWing {
            map: 43,
            name: name.to_owned(),
            raid: false,
            min_level,
            max_level,
        };
        let openmap = OpenMapData {
            instances: vec![OpenMapInstance {
                at: OpenMapSpot::World(0, 450.0, 420.0),
                wings: vec![
                    wing("Wailing Caverns - Upper", 15, 20),
                    wing("Wailing Caverns - Lower", 20, 24),
                ],
            }],
            ..OpenMapData::default()
        };
        let run = model::DungeonRun {
            kills: 70,
            mob_levels: LevelRange::new(17, 21),
            source: Source::Manual,
            note: String::new(),
        };
        let of = |npcs: Vec<u32>| {
            Some(model::WingOf {
                dungeon: DungeonId(718),
                name: "Wailing Caverns".to_owned(),
                npcs: npcs.into_iter().map(NpcId).collect(),
                objects: Vec::new(),
            })
        };
        let runs = [
            model::DungeonCorrection {
                id: DungeonId(718),
                name: "Wailing Caverns - Upper".to_owned(),
                run: run.clone(),
                wing_of: of(vec![32]),
                summons: Vec::new(),
            },
            model::DungeonCorrection {
                id: DungeonId(10001),
                name: "Wailing Caverns - Lower".to_owned(),
                run: run.clone(),
                wing_of: of(vec![30]),
                summons: Vec::new(),
            },
        ];
        let (dataset, report) = convert(&Inputs {
            questie: &questie,
            questie_version: None,
            quest_xp: &BTreeMap::new(),
            drops: &BTreeMap::new(),
            area_to_ui_map: &BTreeMap::from([(12, 1429)]),
            sub_zones: &BTreeMap::new(),
            terrain: &[],
            dungeons: &dungeons,
            named_like_dungeons: &BTreeMap::new(),
            instance_areas: &BTreeMap::from([(43, 718)]),
            dungeon_runs: &runs,
            hidden: &BTreeSet::new(),
            keep_npcs: &BTreeSet::new(),
            door_keys: &BTreeSet::new(),
            dump: &dump,
            openmap: Some(&openmap),
        });
        assert_eq!(report.dungeon_wings, 2);
        assert_eq!(report.dungeon_runs, 2);
        assert!(report.dungeon_runs_unmatched.is_empty());
        let portal = Position::new(MapId(0), 450.0, 420.0);
        let upper = &dataset.dungeons[&DungeonId(718)];
        let lower = &dataset.dungeons[&DungeonId(10001)];
        assert_eq!(upper.name, "Wailing Caverns - Upper");
        assert_eq!(upper.levels, Some(LevelRange::new(15, 20)));
        assert_eq!(lower.levels, Some(LevelRange::new(20, 24)));
        for wing in [upper, lower] {
            assert_eq!(wing.entrances, vec![portal]);
            assert_eq!(wing.run, Some(run.clone()));
        }
        // Each its own boss, and the coilers listed for neither in both.
        assert_eq!(upper.npcs, vec![NpcId(31), NpcId(32)]);
        assert_eq!(lower.npcs, vec![NpcId(30), NpcId(31)]);
        // A quest on both wings' bosses in both, one on the coilers in both, one on the
        // ravagers in the lower alone.
        assert_eq!(upper.quests, vec![QuestId(8), QuestId(9)]);
        assert_eq!(lower.quests, vec![QuestId(8), QuestId(9), QuestId(10)]);
    }

    #[test]
    fn without_openmap_a_dungeon_is_entered_where_questie_says() {
        let (questie, dump, dungeons) = dungeon_inputs();
        let (dataset, report) = convert(&Inputs {
            questie: &questie,
            questie_version: None,
            quest_xp: &BTreeMap::new(),
            drops: &BTreeMap::new(),
            area_to_ui_map: &BTreeMap::from([(12, 1429)]),
            sub_zones: &BTreeMap::new(),
            terrain: &[],
            dungeons: &dungeons,
            named_like_dungeons: &BTreeMap::new(),
            instance_areas: &BTreeMap::new(),
            dungeon_runs: &[],
            hidden: &BTreeSet::new(),
            keep_npcs: &BTreeSet::new(),
            door_keys: &BTreeSet::new(),
            dump: &dump,
            openmap: None,
        });
        let caverns = &dataset.dungeons[&DungeonId(718)];
        let entrance = Position::new(MapId(0), 400.0, 400.0);
        assert_eq!(caverns.entrances, vec![entrance]);
        assert_eq!(caverns.levels, None);
        assert_eq!(caverns.run, None);
        assert_eq!(dataset.npcs[&NpcId(30)].spawns, vec![entrance]);
        assert_eq!(report.dungeon_portals, 0);
    }

    /// Since QuestieDB 1.1.15, Ruins of Lordaeron's quests are filed under Tirisfal Glades'
    /// Ruins of Lordaeron (153), the ruins above Undercity, not under the dungeon (16611).
    /// Here area 13 of the zone is named like Wailing Caverns, and its quest kills inside.
    #[test]
    fn quests_filed_under_an_area_named_like_a_dungeon_are_its() -> TestResult {
        let (mut questie, dump, dungeons) = dungeon_inputs();
        questie.quests.get_mut(&8).ok_or("no quest 8")?.zone_or_sort = 13;
        // Area 14 is named like it too, its one quest done outside: Timbermaw's area, which
        // Forever names Blackmaw Hold, with Deadwood of the North.
        let mut outside = questie.quests[&8].clone();
        outside.id = 9;
        outside.zone_or_sort = 14;
        outside.objectives.creatures = vec![ObjectiveTarget {
            id: 34,
            text: None,
            icon: None,
        }];
        questie.quests.insert(9, outside);
        // Standing in that area, and in the zone's own at the same spot.
        questie
            .npcs
            .insert(33, npc(33, "Mouth Guard", 1, spawns(13, &[(30.0, 30.0)])));
        questie
            .npcs
            .insert(34, npc(34, "Gate Guard", 1, spawns(12, &[(30.0, 30.0)])));
        for id in [33, 34] {
            if let Some(quest) = questie.quests.get_mut(&7) {
                quest.objectives.creatures.push(ObjectiveTarget {
                    id,
                    text: None,
                    icon: None,
                });
            }
        }
        let inputs = |named_like_dungeons: &BTreeMap<u16, u16>| {
            convert(&Inputs {
                questie: &questie,
                questie_version: None,
                quest_xp: &BTreeMap::new(),
                drops: &BTreeMap::new(),
                area_to_ui_map: &BTreeMap::from([(12, 1429), (13, 1429)]),
                sub_zones: &BTreeMap::new(),
                terrain: &[],
                dungeons: &dungeons,
                named_like_dungeons,
                instance_areas: &BTreeMap::new(),
                dungeon_runs: &[],
                hidden: &BTreeSet::new(),
                keep_npcs: &BTreeSet::new(),
                door_keys: &BTreeSet::new(),
                dump: &dump,
                openmap: None,
            })
        };
        let (dataset, report) = inputs(&BTreeMap::from([(13, 718), (14, 718)]));
        let caverns = &dataset.dungeons[&DungeonId(718)];
        assert_eq!(caverns.quests, vec![QuestId(8)]);
        assert!(
            dataset.quests[&QuestId(8)]
                .tags
                .contains(&QuestTag::Dungeon)
        );
        assert!(
            !dataset.quests[&QuestId(9)]
                .tags
                .contains(&QuestTag::Dungeon)
        );
        assert_eq!(
            report.dungeon_quests_named_like,
            BTreeMap::from([("Wailing Caverns (area 13)".to_owned(), 1)])
        );
        assert_eq!(
            report.named_like_worked_outside,
            BTreeMap::from([("Wailing Caverns (area 14)".to_owned(), 1)])
        );
        // What stands in the area stays outside, where the zone's own would be.
        let guard = &dataset.npcs[&NpcId(33)].spawns;
        assert_eq!(guard, &dataset.npcs[&NpcId(34)].spawns);
        assert!(!caverns.entrances.contains(&guard[0]));
        // Not named like it: an ordinary quest.
        let (dataset, report) = inputs(&BTreeMap::new());
        assert!(dataset.dungeons[&DungeonId(718)].quests.is_empty());
        assert!(
            !dataset.quests[&QuestId(8)]
                .tags
                .contains(&QuestTag::Dungeon)
        );
        assert!(report.dungeon_quests_named_like.is_empty());
        Ok(())
    }

    #[test]
    fn npcs_portals_name_are_kept() {
        let (mut questie, dump) = inputs_fixture();
        // No quest needs Nyrill; a portal names them.
        questie
            .npcs
            .insert(40, npc(40, "Nyrill", 1, spawns(12, &[(26.5, 46.3)])));
        let inputs = |keep_npcs: &BTreeSet<u32>| {
            convert(&Inputs {
                questie: &questie,
                questie_version: None,
                quest_xp: &BTreeMap::new(),
                drops: &BTreeMap::new(),
                area_to_ui_map: &BTreeMap::from([(12, 1429)]),
                sub_zones: &BTreeMap::new(),
                terrain: &[],
                dungeons: &BTreeMap::new(),
                named_like_dungeons: &BTreeMap::new(),
                instance_areas: &BTreeMap::new(),
                dungeon_runs: &[],
                hidden: &BTreeSet::new(),
                keep_npcs,
                door_keys: &BTreeSet::new(),
                dump: &dump,
                openmap: None,
            })
            .0
        };
        assert!(!inputs(&BTreeSet::new()).npcs.contains_key(&NpcId(40)));
        let kept = inputs(&BTreeSet::from([40]));
        assert_eq!(kept.npcs[&NpcId(40)].name, "Nyrill");
    }

    #[test]
    fn door_keys_are_kept_as_their_quests_rewards() {
        let (mut questie, dump) = inputs_fixture();
        // Kobold Camp Cleanup gives a key to a locked door, which nothing else needs.
        questie.items.insert(
            5396,
            QuestieItem {
                id: 5396,
                name: "Key to Searing Gorge".to_owned(),
                npc_drops: Vec::new(),
                object_drops: Vec::new(),
                item_drops: Vec::new(),
                start_quest: None,
                quest_rewards: vec![7],
                flags: 0,
                class: QuestieItem::CLASS_QUEST,
                subclass: 0,
                vendors: Vec::new(),
            },
        );
        let inputs = |door_keys: &BTreeSet<ItemId>| {
            convert(&Inputs {
                questie: &questie,
                questie_version: None,
                quest_xp: &BTreeMap::new(),
                drops: &BTreeMap::new(),
                area_to_ui_map: &BTreeMap::from([(12, 1429)]),
                sub_zones: &BTreeMap::new(),
                terrain: &[],
                dungeons: &BTreeMap::new(),
                named_like_dungeons: &BTreeMap::new(),
                instance_areas: &BTreeMap::new(),
                dungeon_runs: &[],
                hidden: &BTreeSet::new(),
                keep_npcs: &BTreeSet::new(),
                door_keys,
                dump: &dump,
                openmap: None,
            })
            .0
        };
        let key = ItemId(5396);
        let without = inputs(&BTreeSet::new());
        assert!(!without.items.contains_key(&key));
        assert!(without.quests[&QuestId(7)].rewards.items.is_empty());
        let with = inputs(&BTreeSet::from([key]));
        assert_eq!(with.items[&key].name, "Key to Searing Gorge");
        assert_eq!(with.quests[&QuestId(7)].rewards.items, vec![key]);
    }

    #[test]
    fn openmap_flights_take_priority() {
        use crate::openmap::OpenMapNode;
        use crate::openmap::OpenMapPath;
        use crate::openmap::OpenMapTransport;

        let (questie, mut dump) = inputs_fixture();
        let dump_node = |name: &str| crate::dump::DumpTaxiNode {
            name: name.to_owned(),
            faction: 1,
            instance: 0,
            x: 0.0,
            y: 0.0,
        };
        dump.taxi_nodes.insert(21, dump_node("Kargath"));
        dump.taxi_nodes.insert(90, dump_node("New Node"));
        dump.taxi_nodes.insert(91, dump_node("zzOLDSomewhere"));
        dump.routes = vec![(75, 21)];

        let node = |name: &str, x| OpenMapNode {
            name: name.to_owned(),
            continent: 0,
            x,
            y: 0.0,
            factions: 2,
        };
        let path = |from, to, length| OpenMapPath {
            from,
            to,
            length,
            cost: 0,
        };
        let openmap = OpenMapData {
            nodes: BTreeMap::from([(21, node("Kargath", 0.0)), (75, node("Thorium", 900.0))]),
            paths: vec![path(75, 21, 2100.0), path(21, 75, 2000.0)],
            instances: Vec::new(),
            transports: vec![OpenMapTransport {
                kind: "zeppelin".to_owned(),
                route: "Grom'gol - Orgrimmar".to_owned(),
                from: (0, 1.0, 2.0),
                to: (1, 3.0, 4.0),
                faction: Some(2),
            }],
            // Drawn in two pieces, a loading screen between.
            sailings: vec![OpenMapSailing {
                kind: "zeppelin".to_owned(),
                route: "Grom'gol - Orgrimmar".to_owned(),
                pieces: vec![
                    (0, vec![(1.0, 2.0), (50.0, 60.0)]),
                    (1, vec![(-40.0, -30.0), (3.0, 4.0)]),
                ],
            }],
            flight_times: BTreeMap::from([(("Thorium".to_owned(), "Kargath".to_owned()), 70.0)]),
        };
        let (dataset, report) = convert(&Inputs {
            questie: &questie,
            questie_version: None,
            quest_xp: &BTreeMap::new(),
            drops: &BTreeMap::new(),
            area_to_ui_map: &BTreeMap::new(),
            sub_zones: &BTreeMap::new(),
            terrain: &[],
            dungeons: &BTreeMap::new(),
            named_like_dungeons: &BTreeMap::new(),
            instance_areas: &BTreeMap::new(),
            dungeon_runs: &[],
            hidden: &BTreeSet::new(),
            keep_npcs: &BTreeSet::new(),
            door_keys: &BTreeSet::new(),
            dump: &dump,
            openmap: Some(&openmap),
        });

        assert_eq!(dataset.taxi_paths.len(), 2);
        let measured = dataset.taxi_paths[0];
        assert_eq!(measured.length, Sourced::new(2100.0, Source::OpenMap));
        assert_eq!(measured.time, Some(Sourced::new(70.0, Source::OpenMap)));
        assert_eq!(dataset.taxi_paths[1].time, None);
        assert_eq!(report.measured_flight_speed, Some(30.0));
        assert_eq!(report.dump_hops_missing_from_openmap, 0);

        assert!(
            dataset.taxi_nodes.contains_key(&TaxiNodeId(90)),
            "dump-only node kept"
        );
        assert!(
            !dataset.taxi_nodes.contains_key(&TaxiNodeId(91)),
            "zzOLD node dropped"
        );
        assert_eq!(report.flight_nodes_only_in_dump, 1);

        assert_eq!(dataset.transports.len(), 1);
        assert_eq!(dataset.transports[0].kind, TransportKind::Zeppelin);
        assert_eq!(dataset.transports[0].faction, Some(Faction::Horde));
        assert_eq!(dataset.transports[0].to, Position::new(MapId(1), 3.0, 4.0));
        assert!(dataset.transports[0].loading_screen);
    }

    #[test]
    fn a_ride_drawn_in_pieces_has_a_loading_screen() {
        let ride = |from, to| OpenMapTransport {
            kind: "zeppelin".to_owned(),
            route: "Orgrimmar Zepplins".to_owned(),
            from,
            to,
            faction: Some(2),
        };
        // Grom'gol to Undercity, both on the Eastern Kingdoms: out of sight between.
        let undercity = vec![OpenMapSailing {
            kind: "zeppelin".to_owned(),
            route: "Orgrimmar Zepplins".to_owned(),
            pieces: vec![
                (0, vec![(-12407.0, 212.0), (-11373.0, -402.0)]),
                (0, vec![(2299.0, -1002.0), (2063.0, 235.0)]),
            ],
        }];
        let there = ride((0, -12406.9, 211.8), (0, 2062.6, 235.3));
        let back = ride((0, 2062.6, 235.3), (0, -12406.9, 211.8));
        assert!(loading_screen(&there, &undercity));
        assert!(loading_screen(&back, &undercity));
        // Another of the route's rides, or one in sight all the way, has none.
        let elsewhere = ride((1, 1318.1, -4658.0), (0, 2062.4, 293.0));
        assert!(!loading_screen(&elsewhere, &undercity));
        let in_sight = vec![OpenMapSailing {
            pieces: vec![(0, vec![(-12407.0, 212.0), (2063.0, 235.0)])],
            ..undercity[0].clone()
        }];
        assert!(!loading_screen(&there, &in_sight));
    }

    #[test]
    fn a_quest_without_races_is_for_the_side_whose_reputation_it_gives() {
        let (mut questie, dump) = inputs_fixture();
        // In Search of Thaelrid: no race mask, an Argent Dawn giver friendly to both, and
        // Argent Dawn and Darnassus reputation. Only the Alliance can earn Darnassus's.
        questie.quests.get_mut(&7).expect("quest").reputation_reward = vec![(529, 150), (69, 150)];
        let mut horde = questie.quests[&7].clone();
        horde.id = 8;
        horde.reputation_reward = vec![(530, 25), (2787, 100)];
        let mut both = questie.quests[&7].clone();
        both.id = 9;
        both.reputation_reward = vec![(529, 150)];
        questie.quests.extend([(8, horde), (9, both)]);
        let (dataset, report) = convert(&Inputs {
            questie: &questie,
            questie_version: None,
            quest_xp: &BTreeMap::new(),
            drops: &BTreeMap::new(),
            area_to_ui_map: &BTreeMap::from([(12, 1429)]),
            sub_zones: &BTreeMap::new(),
            terrain: &[],
            dungeons: &BTreeMap::new(),
            named_like_dungeons: &BTreeMap::new(),
            instance_areas: &BTreeMap::new(),
            dungeon_runs: &[],
            hidden: &BTreeSet::new(),
            keep_npcs: &BTreeSet::new(),
            door_keys: &BTreeSet::new(),
            dump: &dump,
            openmap: None,
        });
        let races = |id| dataset.quests[&QuestId(id)].requirements.races.clone();
        assert!(
            !races(7).is_empty()
                && races(7)
                    .iter()
                    .all(|race| race.faction() == Faction::Alliance)
        );
        assert!(
            !races(8).is_empty() && races(8).iter().all(|race| race.faction() == Faction::Horde)
        );
        assert!(races(9).is_empty(), "Argent Dawn alone: anyone");
        assert_eq!(report.factions_from_reputation, 2);
    }

    #[test]
    fn standings_a_quest_asks_for_are_kept() {
        let (mut questie, dump) = inputs_fixture();
        // Magram Alliance: Friendly with the Magram before handing it in. Broken Tears:
        // Friendly to take it, and (for the test) at most Exalted.
        let mut alliance = questie.quests[&7].clone();
        alliance.id = 8;
        alliance.objectives.reputation = vec![(93, 3000)];
        let mut tears = questie.quests[&7].clone();
        tears.id = 9;
        tears.required_min_rep = Some((93, 3000));
        tears.required_max_rep = Some((93, 42999));
        questie.quests.extend([(8, alliance), (9, tears)]);
        let (dataset, report) = convert(&Inputs {
            questie: &questie,
            questie_version: None,
            quest_xp: &BTreeMap::new(),
            drops: &BTreeMap::new(),
            area_to_ui_map: &BTreeMap::from([(12, 1429)]),
            sub_zones: &BTreeMap::new(),
            terrain: &[],
            dungeons: &BTreeMap::new(),
            named_like_dungeons: &BTreeMap::new(),
            instance_areas: &BTreeMap::new(),
            dungeon_runs: &[],
            hidden: &BTreeSet::new(),
            keep_npcs: &BTreeSet::new(),
            door_keys: &BTreeSet::new(),
            dump: &dump,
            openmap: None,
        });
        let requirements = |id| dataset.quests[&QuestId(id)].requirements.clone();
        let friendly = Some(StandingNeed {
            faction: FactionId(93),
            value: 3000,
        });
        assert_eq!(requirements(8).reach_standing, friendly);
        assert_eq!(requirements(8).min_standing, None);
        assert_eq!(requirements(9).min_standing, friendly);
        assert_eq!(
            requirements(9).max_standing,
            Some(StandingNeed {
                faction: FactionId(93),
                value: 42999,
            })
        );
        let none = requirements(7);
        assert!(
            none.min_standing
                .or(none.max_standing)
                .or(none.reach_standing)
                .is_none()
        );
        assert_eq!(report.standing_needs, 2);
    }

    #[test]
    fn friendly_targets_the_text_asks_to_kill_stay_kills() {
        let (mut questie, dump) = inputs_fixture();
        questie.quests.get_mut(&7).expect("quest").required_races = 1;
        // QuestieDB marks some hostile mobs friendly; "Kill 10 Kobold Vermin" says otherwise.
        questie.npcs.get_mut(&6).expect("npc").friendly_to = Some("A".to_owned());
        let (dataset, report) = convert(&Inputs {
            questie: &questie,
            questie_version: None,
            quest_xp: &BTreeMap::new(),
            drops: &BTreeMap::new(),
            area_to_ui_map: &BTreeMap::from([(12, 1429)]),
            sub_zones: &BTreeMap::new(),
            terrain: &[],
            dungeons: &BTreeMap::new(),
            named_like_dungeons: &BTreeMap::new(),
            instance_areas: &BTreeMap::new(),
            dungeon_runs: &[],
            hidden: &BTreeSet::new(),
            keep_npcs: &BTreeSet::new(),
            door_keys: &BTreeSet::new(),
            dump: &dump,
            openmap: None,
        });
        let objectives = &dataset.quests[&QuestId(7)].objectives;
        assert!(
            matches!(objectives[0], Objective::Kill { npc: NpcId(6), .. }),
            "{objectives:?}"
        );
        assert_eq!(report.friendly_kills, 1);
        assert_eq!(report.talk_objectives, 0);
    }

    /// QuestieDB has neutral beasts friendly to both factions, as it has townsfolk: those a
    /// quest has killed or looted are neutral mobs, unless they offer something, give quests
    /// or are critters.
    #[test]
    fn beasts_friendly_to_both_that_quests_fight_are_neutral() {
        let (mut questie, dump) = inputs_fixture();
        let mut both = |id: u32, faction: u16, flags: u32| {
            let npc = questie.npcs.get_mut(&id).expect("npc");
            npc.friendly_to = Some("AH".to_owned());
            npc.faction = Some(faction);
            npc.npc_flags = flags;
        };
        // The vermin to kill, a worker dropping candles who also chats, and the marshal.
        both(6, 189, 0);
        both(7, 7, 1);
        both(197, 35, 0);
        let mut rabbit = npc(8, "Rabbit", 0, spawns(12, &[(14.0, 24.0)]));
        rabbit.friendly_to = Some("AH".to_owned());
        rabbit.faction = Some(31);
        questie.npcs.insert(8, rabbit);
        questie
            .items
            .get_mut(&772)
            .expect("candle")
            .npc_drops
            .push(8);
        let (dataset, report) = convert(&Inputs {
            questie: &questie,
            questie_version: None,
            quest_xp: &BTreeMap::new(),
            drops: &BTreeMap::new(),
            area_to_ui_map: &BTreeMap::from([(12, 1429)]),
            sub_zones: &BTreeMap::new(),
            terrain: &[],
            dungeons: &BTreeMap::new(),
            named_like_dungeons: &BTreeMap::new(),
            instance_areas: &BTreeMap::new(),
            dungeon_runs: &[],
            hidden: &BTreeSet::new(),
            keep_npcs: &BTreeSet::new(),
            door_keys: &BTreeSet::new(),
            dump: &dump,
            openmap: None,
        });
        let neutral = |id: u32| dataset.npcs[&NpcId(id)].neutral;
        assert!(neutral(6), "killed for the quest");
        assert!(dataset.npcs[&NpcId(6)].attackable());
        assert!(!neutral(7), "it chats");
        assert!(!neutral(8), "a critter");
        assert!(!neutral(197), "the quest giver");
        assert!(!dataset.npcs[&NpcId(197)].attackable());
        assert_eq!((report.neutral_mobs, report.neutral_critters), (1, 1));
    }

    /// Quest 7 with creature targets marked as events: hidden "Credit" markers (hostile),
    /// Andorhal Tower One (friendly) and Marshal McBride (a real person, friendly), with or
    /// without an item the quest gives.
    fn event_objectives(source_item: Option<u32>) -> (Vec<Objective>, ImportReport) {
        let (mut questie, dump) = inputs_fixture();
        questie
            .npcs
            .insert(8, npc(8, "Credit", 0, spawns(12, &[(30.0, 40.0)])));
        let mut tower = npc(9, "Andorhal Tower One", 0, spawns(12, &[(60.0, 70.0)]));
        tower.friendly_to = Some("AH".to_owned());
        questie.npcs.insert(9, tower);
        questie.npcs.get_mut(&197).expect("npc").friendly_to = Some("AH".to_owned());
        let quest = questie.quests.get_mut(&7).expect("quest");
        quest.objectives_text = vec!["Place the vials on the peaks.".to_owned()];
        quest.objectives.items.clear();
        quest.objectives.creatures = [8, 9, 197]
            .into_iter()
            .map(|id| ObjectiveTarget {
                id,
                text: None,
                icon: Some(ICON_EVENT),
            })
            .collect();
        quest.source_item = source_item;
        let (dataset, report) = convert(&Inputs {
            questie: &questie,
            questie_version: None,
            quest_xp: &BTreeMap::new(),
            drops: &BTreeMap::new(),
            area_to_ui_map: &BTreeMap::from([(12, 1429)]),
            sub_zones: &BTreeMap::new(),
            terrain: &[],
            dungeons: &BTreeMap::new(),
            named_like_dungeons: &BTreeMap::new(),
            instance_areas: &BTreeMap::new(),
            dungeon_runs: &[],
            hidden: &BTreeSet::new(),
            keep_npcs: &BTreeSet::new(),
            door_keys: &BTreeSet::new(),
            dump: &dump,
            openmap: None,
        });
        (dataset.quests[&QuestId(7)].objectives.clone(), report)
    }

    #[test]
    fn event_markers_are_places_to_visit() {
        // Valuable Vantages: "Credit" markers on three peaks, the quest's vials placed at each.
        // They were kills ("Kill Credit"), and Andorhal's towers talks.
        let (objectives, report) = event_objectives(Some(4));
        // Each NPC's spawn on the test map, which spans 1000 yards from (0, 0).
        let spot = |npc: u32| match npc {
            8 => Position::new(MapId(0), 300.0, 400.0),
            9 => Position::new(MapId(0), 600.0, 700.0),
            _ => Position::new(MapId(0), 500.0, 500.0),
        };
        assert_eq!(
            objectives,
            vec![
                Objective::Explore {
                    position: spot(8),
                    radius: EXPLORE_RADIUS,
                    item: Some(ItemId(4)),
                },
                Objective::Explore {
                    position: spot(9),
                    radius: EXPLORE_RADIUS,
                    item: Some(ItemId(4)),
                },
                Objective::Explore {
                    position: spot(197),
                    radius: EXPLORE_RADIUS,
                    item: Some(ItemId(4)),
                },
            ]
        );
        assert_eq!(report.event_visits, 3);
        // Without an item: the hidden marker is still a place to go, but someone friendly
        // with an event (Piznik, Gol'dir) is still someone to talk to.
        let (objectives, report) = event_objectives(None);
        assert_eq!(
            objectives[0],
            Objective::Explore {
                position: spot(8),
                radius: EXPLORE_RADIUS,
                item: None,
            }
        );
        assert_eq!(objectives[1], Objective::Talk { npc: NpcId(9) });
        assert_eq!(objectives[2], Objective::Talk { npc: NpcId(197) });
        assert_eq!(report.event_visits, 1);
    }

    #[test]
    fn friendly_targets_are_talk_objectives() {
        let (mut questie, dump) = inputs_fixture();
        let quest = questie.quests.get_mut(&7).expect("quest");
        quest.required_races = 1; // Human: an Alliance quest.
        quest.objectives.creatures.push(ObjectiveTarget {
            id: 197,
            text: None,
            icon: None,
        });
        quest.objectives.creatures.push(ObjectiveTarget {
            id: 6,
            text: None,
            icon: Some(ICON_INTERACT),
        });
        quest.source_item = Some(4);
        questie.npcs.get_mut(&197).expect("npc").friendly_to = Some("A".to_owned());
        let (dataset, report) = convert(&Inputs {
            questie: &questie,
            questie_version: None,
            quest_xp: &BTreeMap::new(),
            drops: &BTreeMap::new(),
            area_to_ui_map: &BTreeMap::from([(12, 1429)]),
            sub_zones: &BTreeMap::new(),
            terrain: &[],
            dungeons: &BTreeMap::new(),
            named_like_dungeons: &BTreeMap::new(),
            instance_areas: &BTreeMap::new(),
            dungeon_runs: &[],
            hidden: &BTreeSet::new(),
            keep_npcs: &BTreeSet::new(),
            door_keys: &BTreeSet::new(),
            dump: &dump,
            openmap: None,
        });
        let objectives = &dataset.quests[&QuestId(7)].objectives;
        assert!(objectives.contains(&Objective::Talk { npc: NpcId(197) }));
        assert!(
            matches!(objectives[0], Objective::Kill { npc: NpcId(6), .. }),
            "hostile Kobold Vermin stays a kill"
        );
        assert_eq!(report.talk_objectives, 1);
        assert!(
            objectives.iter().any(|objective| matches!(
                objective,
                Objective::UseOn {
                    npc: NpcId(6),
                    item: Some(ItemId(4)),
                    ..
                }
            )),
            "an interaction with a creature uses the quest's item on it: {objectives:?}"
        );
        assert_eq!(report.use_on_objectives, 1);
        assert!(!is_friendly(Some("A"), None), "both-faction quest needs AH");
        assert!(is_friendly(Some("AH"), Some(Faction::Horde)));
    }

    #[test]
    fn event_quests_and_their_follow_ups_are_left_out() {
        let (mut questie, dump) = inputs_fixture();
        let base = questie.quests[&7].clone();
        // Winter Veil (Seasonal), a follow-up of it, Children's Week (filed under Special),
        // the Scourge Invasion, and a quest of its own.
        let quest = |id: u32, name: &str, sort: i32, after: Vec<u32>| QuestieQuest {
            id,
            name: name.to_owned(),
            zone_or_sort: sort,
            pre_quest_group: after,
            ..base.clone()
        };
        for quest in [
            quest(6961, "Great-father Winter is Here!", -22, Vec::new()),
            quest(6962, "Treats for Great-father Winter", 12, vec![6961]),
            quest(172, "Children's Week", -284, Vec::new()),
            quest(
                9260,
                "Investigate the Scourge of Stormwind",
                -368,
                Vec::new(),
            ),
            quest(7, "Kobold Camp Cleanup", 12, Vec::new()),
        ] {
            questie.quests.insert(quest.id, quest);
        }
        let (dataset, report) = convert(&Inputs {
            questie: &questie,
            questie_version: None,
            quest_xp: &BTreeMap::new(),
            drops: &BTreeMap::new(),
            area_to_ui_map: &BTreeMap::from([(12, 1429)]),
            sub_zones: &BTreeMap::new(),
            terrain: &[],
            dungeons: &BTreeMap::new(),
            named_like_dungeons: &BTreeMap::new(),
            instance_areas: &BTreeMap::new(),
            dungeon_runs: &[],
            hidden: &BTreeSet::new(),
            keep_npcs: &BTreeSet::new(),
            door_keys: &BTreeSet::new(),
            dump: &dump,
            openmap: None,
        });
        assert_eq!(
            dataset.quests.keys().copied().collect::<Vec<_>>(),
            [QuestId(7)]
        );
        assert_eq!(report.skipped_events, 4);
    }

    #[test]
    fn repeatable_steps_of_a_quest_are_kept_with_it() {
        let (mut questie, dump) = inputs_fixture();
        let base = questie.quests[&7].clone();
        // Stranglethorn Fever's fang hand-in, a step of quest 7; a step of a quest that isn't
        // there; and a repeatable quest of its own.
        let repeatable = |id: u32, parent: Option<u32>| QuestieQuest {
            id,
            special_flags: QuestieQuest::SPECIAL_REPEATABLE,
            parent_quest: parent,
            pre_quest_group: Vec::new(),
            ..base.clone()
        };
        for quest in [
            repeatable(349, Some(7)),
            repeatable(8353, Some(8311)),
            repeatable(5, None),
        ] {
            questie.quests.insert(quest.id, quest);
        }
        let (dataset, report) = convert(&Inputs {
            questie: &questie,
            questie_version: None,
            quest_xp: &BTreeMap::new(),
            drops: &BTreeMap::new(),
            area_to_ui_map: &BTreeMap::from([(12, 1429)]),
            sub_zones: &BTreeMap::new(),
            terrain: &[],
            dungeons: &BTreeMap::new(),
            named_like_dungeons: &BTreeMap::new(),
            instance_areas: &BTreeMap::new(),
            dungeon_runs: &[],
            hidden: &BTreeSet::new(),
            keep_npcs: &BTreeSet::new(),
            door_keys: &BTreeSet::new(),
            dump: &dump,
            openmap: None,
        });
        assert_eq!(
            dataset.quests.keys().copied().collect::<Vec<_>>(),
            [QuestId(7), QuestId(349)]
        );
        assert_eq!(dataset.quests[&QuestId(349)].parent, Some(QuestId(7)));
        assert_eq!(dataset.quests[&QuestId(7)].parent, None);
        assert_eq!(report.child_quests, 1);
        assert_eq!(report.skipped_repeatable, 2);
    }

    #[test]
    fn quests_questie_hides_and_their_follow_ups_are_left_out() {
        let (mut questie, dump) = inputs_fixture();
        let base = questie.quests[&7].clone();
        // A Season of Discovery mission Questie hides on Forever, a quest after it, and one
        // that needs it or another quest.
        let quest = |id: u32, name: &str, after: Vec<u32>| QuestieQuest {
            id,
            name: name.to_owned(),
            pre_quest_group: after,
            ..base.clone()
        };
        let mut either = quest(8, "Either Way", Vec::new());
        either.pre_quest_single = vec![81730, 7];
        for quest in [
            quest(81730, "Duskwood Mission I: Defeat Worgen", Vec::new()),
            quest(81731, "Duskwood Mission II: Defeat Ogres", vec![81730]),
            quest(7, "Kobold Camp Cleanup", Vec::new()),
            either,
        ] {
            questie.quests.insert(quest.id, quest);
        }
        let (dataset, report) = convert(&Inputs {
            questie: &questie,
            questie_version: None,
            quest_xp: &BTreeMap::new(),
            drops: &BTreeMap::new(),
            area_to_ui_map: &BTreeMap::from([(12, 1429)]),
            sub_zones: &BTreeMap::new(),
            terrain: &[],
            dungeons: &BTreeMap::new(),
            named_like_dungeons: &BTreeMap::new(),
            instance_areas: &BTreeMap::new(),
            dungeon_runs: &[],
            hidden: &BTreeSet::from([81730]),
            keep_npcs: &BTreeSet::new(),
            door_keys: &BTreeSet::new(),
            dump: &dump,
            openmap: None,
        });
        assert_eq!(
            dataset.quests.keys().copied().collect::<Vec<_>>(),
            [QuestId(7), QuestId(8)]
        );
        assert_eq!(
            dataset.quests[&QuestId(8)].prerequisites.any_of,
            [QuestId(7)]
        );
        assert_eq!(report.skipped_hidden, 2);
    }

    #[test]
    fn spell_objectives_are_casts_named_by_the_quest_text() {
        let (mut questie, dump) = inputs_fixture();
        let quest = questie.quests.get_mut(&7).expect("quest");
        // The Goddess Provides: only spells, which QuestieDB doesn't name.
        quest.objectives = Objectives {
            spells: [1_259_799, 20_580]
                .map(|id| ObjectiveTarget {
                    id,
                    text: None,
                    icon: None,
                })
                .to_vec(),
            ..Objectives::default()
        };
        quest.objectives_text = vec!["Cast Elune's Light and Shadowmeld.".to_owned()];
        let (dataset, report) = convert(&Inputs {
            questie: &questie,
            questie_version: None,
            quest_xp: &BTreeMap::new(),
            drops: &BTreeMap::new(),
            area_to_ui_map: &BTreeMap::from([(12, 1429)]),
            sub_zones: &BTreeMap::new(),
            terrain: &[],
            dungeons: &BTreeMap::new(),
            named_like_dungeons: &BTreeMap::new(),
            instance_areas: &BTreeMap::new(),
            dungeon_runs: &[],
            hidden: &BTreeSet::new(),
            keep_npcs: &BTreeSet::new(),
            door_keys: &BTreeSet::new(),
            dump: &dump,
            openmap: None,
        });
        let text = Some("Cast Elune's Light and Shadowmeld.".to_owned());
        assert_eq!(
            dataset.quests[&QuestId(7)].objectives,
            [
                Objective::Cast {
                    spell: SpellId(1_259_799),
                    text: text.clone(),
                },
                Objective::Cast {
                    spell: SpellId(20_580),
                    text,
                },
            ]
        );
        assert_eq!(report.standing_needs, 0);
    }

    #[test]
    fn race_masks() {
        assert_eq!(races(0), Some(Vec::new()));
        // Classic Alliance plus Skyborne (Alliance), as in Northshire quests.
        assert_eq!(
            races(4_294_967_373),
            Some(vec![
                Race::Human,
                Race::Dwarf,
                Race::NightElf,
                Race::Gnome,
                Race::SkyborneAlliance
            ])
        );
        // Blood Elf only (TBC): nobody can play it.
        assert_eq!(races(512), None);
    }

    #[test]
    fn class_masks() {
        assert_eq!(classes(1), Some(vec![Class::Warrior]));
        assert_eq!(classes(1503), Some(Vec::new()), "ALL_CLASSES");
        assert_eq!(classes(32), None, "Death Knight");
    }

    #[test]
    fn ranks() {
        assert!(rank(1).is_elite());
        assert!(!rank(4).is_elite());
    }
}

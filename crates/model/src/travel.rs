//! Flight paths and transports.

use serde::Deserialize;
use serde::Serialize;

use crate::character::Class;
use crate::character::Faction;
use crate::ids::FactionId;
use crate::ids::ItemId;
use crate::ids::MapId;
use crate::ids::NpcId;
use crate::ids::TaxiNodeId;
use crate::ids::UiMapId;
use crate::navigation::Pass;
use crate::position::Position;
use crate::reputation::Standing;
use crate::source::Source;
use crate::source::Sourced;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct TaxiNode {
    pub id: TaxiNodeId,
    pub name: String,
    pub position: Position,
    /// `None` for neutral nodes.
    #[serde(default)]
    pub faction: Option<Faction>,
}

/// A direct flight between two nodes. Flights are directional, so a two-way connection is
/// two paths.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct TaxiPath {
    pub from: TaxiNodeId,
    pub to: TaxiNodeId,
    /// Flight length in yards.
    pub length: Sourced<f32>,
    /// Measured flight time in seconds, when known.
    #[serde(default)]
    pub time: Option<Sourced<f32>>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub enum TransportKind {
    Boat,
    Zeppelin,
    Airship,
    /// An in-world portal, there for anyone to step into (Rut'theran Village's up to
    /// Darnassus), or an NPC who teleports whoever asks (Sanath Lim-yo, up Archmage Xylem's
    /// tower): no waiting, only the loading screen. Hand-made ([`WorldPortal`]).
    Portal,
}

/// A boat, zeppelin or airship trip from one dock to another, or a step through an in-world
/// portal. One direction; a two-way route is two transports.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Transport {
    pub kind: TransportKind,
    /// Route name, e.g. "Grom'gol - Orgrimmar".
    pub route: String,
    pub from: Position,
    pub to: Position,
    /// `None` when both factions can use it.
    #[serde(default)]
    pub faction: Option<Faction>,
    /// Where `faction` comes from; `None` when nothing says.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub faction_source: Option<Source>,
    /// The NPC talked to for it, where no portal is stepped into: Sanath Lim-yo teleports
    /// whoever asks up Archmage Xylem's tower in Azshara. Guides say to talk to them.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub npc: Option<NpcId>,
    /// The ride passes a loading screen, the ship out of sight between its ends (OpenMap
    /// draws it in pieces): every ride between maps, and Grom'gol's zeppelin to Undercity,
    /// though both its ends are on the Eastern Kingdoms. Timed like a ride between maps, not
    /// by the straight line between its ends.
    #[serde(default, skip_serializing_if = "is_false")]
    pub loading_screen: bool,
}

pub(crate) fn is_false(value: &bool) -> bool {
    !*value
}

/// Which faction may take a transport route: OpenMap's tables don't say. Hand-made, from
/// `data/forever/transport_factions.ron`; `wgm import` applies it to both directions.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct TransportFaction {
    /// The route as OpenMap names it: "Grom'gol - Orgrimmar".
    pub route: String,
    /// `None` for both factions.
    pub faction: Option<Faction>,
    /// Only the direction arriving on this map; both directions when `None`. A later entry
    /// for the same route overrides an earlier one.
    #[serde(default)]
    pub arriving: Option<MapId>,
    pub source: Source,
    #[serde(default)]
    pub note: String,
}

/// An in-world portal: stepped into at `from`, it takes whoever uses it to `to` (Rut'theran
/// Village's portal up to Darnassus, and Darnassus' back down). One direction; a two-way pair
/// is two. The client's map data doesn't have them (where a portal leads is the server's), so
/// they are hand-made, from `data/forever/portals.ron`; `wgm import` adds each as a transport
/// ([`TransportKind::Portal`]).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct WorldPortal {
    /// What guides call it: "Rut'theran Village - Darnassus".
    pub route: String,
    /// Where it is stepped into.
    pub from: ZoneSpot,
    /// Where it leaves you.
    pub to: ZoneSpot,
    /// Only this faction's characters may use it; `None` for both.
    #[serde(default)]
    pub faction: Option<Faction>,
    /// The NPC talked to for it, where no portal is stepped into: Sanath Lim-yo teleports
    /// whoever asks up Archmage Xylem's tower in Azshara. Guides say to talk to them.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub npc: Option<NpcId>,
    pub source: Source,
    /// How the spots were found.
    #[serde(default)]
    pub note: String,
}

/// A locked door the client's map data doesn't show (a door is the server's object, so its
/// doorway looks open): the Searing Gorge gate. Or a way only those standing high enough with
/// a faction take: Timbermaw Hold's tunnels, walled off at each mouth. Hand-made, from
/// `data/forever/doors.ron`. `wgm terrain graph` walls its doorway off and, where a key or a
/// standing lets one through, joins its two sides with a link only those with it take
/// ([`crate::navigation::NavLink::pass`]); `wgm import` keeps the key and the quests that
/// give it.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LockedDoor {
    pub name: String,
    pub map: MapId,
    /// Across the doorway, from one side to the other (world x, y), past its sides into the
    /// walls on either hand (that does no harm).
    pub from: (f32, f32),
    pub to: (f32, f32),
    /// The floor's height in the doorway, read off the walk grid (`wgm terrain cells`).
    pub z: f32,
    /// The item that opens it; `None` for a door that never opens.
    #[serde(default)]
    pub key: Option<ItemId>,
    /// Or the standing that lets one through: Timbermaw Hold's tunnels, where the furbolgs
    /// attack anyone below Unfriendly.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub standing: Option<StandingNeeded>,
    /// How the door was found.
    #[serde(default)]
    pub note: String,
}

impl LockedDoor {
    /// What lets one through: its key, or the standing; `None` for a door that never opens.
    pub fn pass(&self) -> Option<Pass> {
        self.key.map(Pass::Key).or(self
            .standing
            .map(|needed| Pass::Standing(needed.faction, needed.at_least)))
    }
}

/// A land border no one walks across: the hills between Felwood and Moonglade, which the walk
/// grid climbs but the game's guides don't (only Timbermaw Hold's tunnels, under them, lead
/// in). Hand-made, from `data/forever/borders.ron`. `wgm terrain graph` shuts the cells along
/// it, on the ground and over it, but not the floors under the terrain (the tunnels).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ClosedBorder {
    pub name: String,
    pub map: MapId,
    /// The two zones (their zone maps) on either side, either way round.
    pub zones: [UiMapId; 2],
    /// How it was found.
    #[serde(default)]
    pub note: String,
}

/// The standing with a faction a way needs ([`LockedDoor::standing`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct StandingNeeded {
    pub faction: FactionId,
    pub at_least: Standing,
}

/// A spot on a zone map, as percentages, the way the game's map and guides give it.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct ZoneSpot {
    pub zone: UiMapId,
    pub at: [f32; 2],
}

/// A class spell that takes its caster somewhere fixed (a teleport), or opens the way there for
/// the whole group (a portal): a mage's city teleports and portals, the druid's Teleport:
/// Moonglade. Hand-made, from `data/forever/travel_spells.ron`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct TravelSpell {
    /// As the game names it: "Teleport: Moonglade".
    pub name: String,
    pub class: Class,
    /// The level it is learned at.
    pub min_level: u8,
    /// A portal takes everyone in the group who clicks it; a teleport only its caster.
    #[serde(default)]
    pub portal: bool,
    /// Only this faction's characters learn it; `None` for both.
    #[serde(default)]
    pub faction: Option<Faction>,
    /// The zone map the landing spot is on, and the spot as percentages.
    pub zone: UiMapId,
    pub at: [f32; 2],
    pub source: Source,
    /// How the level and the spot were found.
    #[serde(default)]
    pub note: String,
}

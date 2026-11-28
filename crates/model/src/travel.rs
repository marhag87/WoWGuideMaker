//! Flight paths and transports.

use serde::Deserialize;
use serde::Serialize;

use crate::character::Class;
use crate::character::Faction;
use crate::ids::MapId;
use crate::ids::TaxiNodeId;
use crate::ids::UiMapId;
use crate::position::Position;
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
}

/// A boat, zeppelin or airship trip from one dock to another. One direction; a two-way route
/// is two transports.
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

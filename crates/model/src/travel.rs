//! Flight paths and transports.

use serde::Deserialize;
use serde::Serialize;

use crate::character::Faction;
use crate::ids::TaxiNodeId;
use crate::position::Position;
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
}

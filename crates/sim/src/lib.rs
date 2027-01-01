//! Leveling simulator: plays out a route and predicts time, levels and XP.
//!
//! Pure and deterministic; builds for `wasm32-unknown-unknown`. See `docs/simulation.md`.

pub mod calibrate;
pub mod group;
pub mod restore;
pub mod simulator;
pub mod time_model;
pub mod world;
pub mod xp;

pub use calibrate::Pace;
pub use calibrate::Predictions;
pub use group::Member;
pub use group::Members;
pub use group::MembersError;
pub use restore::CountDifference;
pub use restore::Restored;
pub use restore::group_settings_from;
pub use restore::resolved;
pub use restore::settings_from;
pub use simulator::ActiveQuest;
pub use simulator::AuctionHouse;
pub use simulator::Away;
pub use simulator::Cleared;
pub use simulator::DungeonRuns;
pub use simulator::EnRouteKills;
pub use simulator::MemberReport;
pub use simulator::MemberState;
pub use simulator::ObjectiveWork;
pub use simulator::REJOIN_YARDS;
pub use simulator::Ride;
pub use simulator::Settings;
pub use simulator::Simulator;
pub use simulator::Spoiling;
pub use simulator::State;
pub use simulator::Step;
pub use simulator::StepError;
pub use simulator::StepReport;
pub use simulator::WorkArea;
pub use simulator::visit_order;
pub use time_model::TimeModel;
pub use world::World;

/// A route file: who is leveling and the steps they take. Stored as RON.
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct RouteFile {
    pub name: String,
    pub settings: Settings,
    pub steps: Vec<Step>,
}

#[cfg(test)]
mod tests;

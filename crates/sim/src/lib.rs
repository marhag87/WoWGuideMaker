//! Leveling simulator: plays out a route and predicts time, levels and XP.
//!
//! Pure and deterministic; builds for `wasm32-unknown-unknown`. See `docs/simulation.md`.

pub mod calibrate;
pub mod restore;
pub mod simulator;
pub mod time_model;
pub mod world;
pub mod xp;

pub use calibrate::Pace;
pub use calibrate::Predictions;
pub use restore::CountDifference;
pub use restore::Restored;
pub use restore::settings_from;
pub use simulator::ActiveQuest;
pub use simulator::Cleared;
pub use simulator::EnRouteKills;
pub use simulator::Ride;
pub use simulator::Settings;
pub use simulator::Simulator;
pub use simulator::State;
pub use simulator::Step;
pub use simulator::StepError;
pub use simulator::StepReport;
pub use simulator::WorkArea;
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

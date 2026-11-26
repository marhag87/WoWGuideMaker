//! Provenance: where a value came from and how much to trust it.

use serde::Deserialize;
use serde::Serialize;

/// Where a value came from. See `docs/data-sources.md` for the merge priority.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub enum Source {
    /// Hand-written test data.
    Fixture,
    /// Entered or corrected by hand.
    Manual,
    Questie,
    Wowhead,
    WarcraftDb,
    /// Exported from the game client's DB2 tables.
    ClientDb,
    /// The OpenMap addon: flight network and transports generated from Forever's client
    /// tables, and flight times it measured in game.
    OpenMap,
    /// Computed from a game formula, not measured.
    Formula,
    /// Guessed by the importer, e.g. objective counts read from quest text or flight
    /// lengths from straight-line distance. The least trustworthy source.
    Heuristic,
    /// Measured in game by players running the QuestieTrace addon (via QuestieDB).
    QuestieTrace,
    /// Measured by our logging addon.
    Log,
}

/// A value together with its source.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct Sourced<T> {
    pub value: T,
    pub source: Source,
}

impl<T> Sourced<T> {
    pub const fn new(value: T, source: Source) -> Self {
        Self { value, source }
    }
}

/// Chance that one kill (or one object use) yields the item.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct DropChance {
    /// Probability in `0.0..=1.0`.
    pub chance: f32,
    /// Number of kills or uses the estimate is based on, when known. The time model uses this
    /// to weight small samples less.
    #[serde(default)]
    pub samples: Option<u32>,
}

impl DropChance {
    pub const fn new(chance: f32, samples: Option<u32>) -> Self {
        Self { chance, samples }
    }

    /// A guaranteed drop, e.g. picking up a quest object.
    pub const fn certain() -> Self {
        Self::new(1.0, None)
    }

    pub fn is_valid(&self) -> bool {
        (0.0..=1.0).contains(&self.chance)
    }
}

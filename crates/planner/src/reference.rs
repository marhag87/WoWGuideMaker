//! Reference runs: when a real run reached each level, to compare planned times with (see
//! `data/reference/`).

use std::collections::BTreeMap;

use model::Class;
use model::EventKind;
use model::GameEvent;
use model::Race;
use serde::Deserialize;
use serde::Serialize;
use sim::StepReport;

/// A real run's level times. Stored as RON.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Reference {
    pub name: String,
    /// Where the times come from (a video, a log).
    pub source: String,
    /// How the run was played, and how far to trust it.
    #[serde(default)]
    pub notes: String,
    pub race: Race,
    pub class: Class,
    /// Seconds of /played when each level was reached.
    pub levels: BTreeMap<u8, f32>,
}

/// When a planned route reaches each level: seconds from its start, by level. Levels skipped
/// in one step (a big turn-in) get that step's time too.
pub fn level_times(start_level: u8, reports: &[StepReport]) -> BTreeMap<u8, f32> {
    let mut times = BTreeMap::new();
    let mut level = start_level;
    for report in reports {
        while level < report.level {
            level += 1;
            times.insert(level, report.time);
        }
    }
    times
}

/// When a character really reached each level: seconds of /played, from the addon's log
/// (level-ups it logged with /played, from 2026-11-27 on).
pub fn played_levels(events: &[GameEvent]) -> BTreeMap<u8, f32> {
    events
        .iter()
        .filter_map(|event| match event.kind {
            EventKind::LevelUp(level) => Some((level, event.played? as f32)),
            _ => None,
        })
        .collect()
}

/// One row of a comparison: a level, the reference's time and the plan's, when both have it.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Compared {
    pub level: u8,
    pub reference: f32,
    pub planned: f32,
}

impl Compared {
    /// How many times as long the plan takes to reach this level.
    pub fn ratio(&self) -> f32 {
        self.planned / self.reference.max(1.0)
    }
}

/// The levels both the reference and the plan reached, with both times. `planned` counts
/// from the plan's start, so a plan starting above level 1 is compared from the reference's
/// time at that level.
pub fn compare(
    reference: &Reference,
    start_level: u8,
    planned: &BTreeMap<u8, f32>,
) -> Vec<Compared> {
    let offset = if start_level > 1 {
        reference.levels.get(&start_level).copied()
    } else {
        Some(0.0)
    };
    let Some(offset) = offset else {
        return Vec::new();
    };
    planned
        .iter()
        .filter_map(|(level, planned)| {
            Some(Compared {
                level: *level,
                reference: reference.levels.get(level)? - offset,
                planned: *planned,
            })
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use testresult::TestResult;

    use super::*;

    #[test]
    fn level_ups_with_played_are_level_times() {
        let event = |kind, played| GameEvent {
            time: 0,
            kind,
            level: 0,
            xp: None,
            gained: None,
            played,
        };
        let played = played_levels(&[
            event(EventKind::LevelUp(2), Some(125)),
            event(EventKind::Accept(model::QuestId(1)), Some(130)),
            // Logged by an older addon: no /played.
            event(EventKind::LevelUp(3), None),
            event(EventKind::LevelUp(4), Some(1300)),
        ]);
        assert_eq!(played, BTreeMap::from([(2, 125.0), (4, 1300.0)]));
    }

    #[test]
    fn the_reference_run_parses_and_rises() -> TestResult {
        let text = include_str!("../../../data/reference/classic-era-ssf-nightelf-hunter.ron");
        let reference: Reference = ron::from_str(text)?;
        assert_eq!(reference.levels.len(), 59);
        assert!(
            reference
                .levels
                .values()
                .zip(reference.levels.values().skip(1))
                .all(|(a, b)| a < b),
            "times rise level by level"
        );
        let planned = BTreeMap::from([(2, 120.0), (3, 300.0), (61, 1.0)]);
        let rows = compare(&reference, 1, &planned);
        assert_eq!(rows.len(), 2);
        assert_eq!(rows[0].reference, 82.0);
        assert!((rows[1].ratio() - 300.0 / 266.0).abs() < 1e-4);
        // From level 3: the reference counts from its level-3 time.
        let rows = compare(&reference, 3, &BTreeMap::from([(4, 300.0)]));
        assert_eq!(rows[0].reference, 539.0 - 266.0);
        Ok(())
    }
}

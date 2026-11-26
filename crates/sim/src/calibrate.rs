//! Calibration from play: compare when the player really turned quests in (the addon's event
//! log) with when the route they followed predicted it.

use std::collections::BTreeMap;

use model::EventKind;
use model::GameEvent;
use model::QuestId;

use crate::simulator::Step;
use crate::simulator::StepReport;

/// Real gaps longer than this, and much longer than predicted, are breaks, not play.
const BREAK_SECONDS: f32 = 1200.0;

/// How the player's pace compares with the prediction.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Pace {
    /// Real time over predicted time: 1.2 means 20% slower than predicted.
    pub factor: f32,
    /// Seconds of play compared, real and predicted.
    pub real: f32,
    pub predicted: f32,
    /// Turn-ins found in both the log and the route.
    pub matched: usize,
    /// Intervals between them that were used (breaks left out).
    pub intervals: usize,
    /// The route's predicted level at the last matched turn-in, and the real one.
    pub predicted_level: u8,
    pub real_level: u8,
}

/// What a guide predicted, saved next to it (`predictions.ron`) so a later re-plan can compare
/// it with what the player did.
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct Predictions {
    pub name: String,
    pub version: u32,
    /// Unix time of the snapshot a re-planned guide started from; `None` for a guide from a
    /// fresh character.
    pub start_time: Option<i64>,
    /// Each turn-in: the quest, predicted seconds from the guide's start, predicted level.
    pub turn_ins: Vec<(QuestId, f32, u8)>,
}

impl Predictions {
    pub fn from_reports(
        name: &str,
        version: u32,
        start_time: Option<i64>,
        reports: &[StepReport],
    ) -> Self {
        Self {
            name: name.to_owned(),
            version,
            start_time,
            turn_ins: reports
                .iter()
                .filter_map(|report| match report.step {
                    Step::TurnIn(id) => Some((id, report.time, report.level)),
                    _ => None,
                })
                .collect(),
        }
    }
}

/// Compare logged turn-ins with a guide's predictions. With a start time, only turn-ins after
/// it count, and the time from the start to the first one counts too. `None` when the matched
/// play is under a minute.
pub fn pace(events: &[GameEvent], predictions: &Predictions) -> Option<Pace> {
    let predicted: BTreeMap<QuestId, (f32, u8)> = predictions
        .turn_ins
        .iter()
        .map(|&(id, time, level)| (id, (time, level)))
        .collect();
    let matched: Vec<(i64, u8, f32, u8)> = events
        .iter()
        .filter(|event| {
            predictions
                .start_time
                .is_none_or(|start| event.time >= start)
        })
        .filter_map(|event| match event.kind {
            EventKind::TurnIn(id) => {
                let (time, level) = *predicted.get(&id)?;
                Some((event.time, event.level, time, level))
            }
            _ => None,
        })
        .collect();
    // With a known start, it is the first point to compare from.
    let mut points: Vec<(i64, f32)> = predictions
        .start_time
        .map(|start| (start, 0.0))
        .into_iter()
        .collect();
    points.extend(matched.iter().map(|&(real, _, planned, _)| (real, planned)));
    let (mut real, mut planned, mut intervals) = (0.0, 0.0, 0);
    for pair in points.windows(2) {
        let real_gap = (pair[1].0 - pair[0].0) as f32;
        let planned_gap = pair[1].1 - pair[0].1;
        // Out of route order, or a break: leave it out.
        if planned_gap <= 0.0 || real_gap <= 0.0 || real_gap > BREAK_SECONDS.max(3.0 * planned_gap)
        {
            continue;
        }
        real += real_gap;
        planned += planned_gap;
        intervals += 1;
    }
    let &(_, real_level, _, predicted_level) = matched.last()?;
    (planned >= 60.0).then_some(Pace {
        factor: real / planned,
        real,
        predicted: planned,
        matched: matched.len(),
        intervals,
        predicted_level,
        real_level,
    })
}

#[cfg(test)]
mod tests {
    use model::MapId;
    use model::Position;

    use super::*;

    fn turn_in(id: u32, time: f32, level: u8) -> StepReport {
        StepReport {
            step: Step::TurnIn(QuestId(id)),
            seconds: 0.0,
            kills: 0,
            xp_gained: 0,
            time,
            level,
            xp: 0,
            position: Position::new(MapId(0), 0.0, 0.0),
            en_route: Vec::new(),
            en_route_seconds: 0.0,
            en_route_xp: 0,
            travel_seconds: 0.0,
            waypoints: Vec::new(),
            rides: Vec::new(),
        }
    }

    fn event(id: u32, time: i64, level: u8) -> GameEvent {
        GameEvent {
            time,
            kind: EventKind::TurnIn(QuestId(id)),
            level,
        }
    }

    #[test]
    fn pace_compares_real_and_predicted_gaps() {
        let route = [
            turn_in(1, 100.0, 2),
            turn_in(2, 400.0, 3),
            turn_in(3, 700.0, 4),
        ];
        // 300 s predicted between turn-ins, 360 s real; then a 2 h break before quest 3.
        let log = [
            event(1, 10_000, 2),
            event(2, 10_360, 3),
            event(9, 10_400, 3),
            event(3, 17_560, 3),
        ];
        let predictions = Predictions::from_reports("test", 1, None, &route);
        let pace = pace(&log, &predictions).expect("enough matched turn-ins");
        assert_eq!((pace.matched, pace.intervals), (3, 1));
        assert!((pace.factor - 1.2).abs() < 1e-4, "{pace:?}");
        assert_eq!((pace.predicted_level, pace.real_level), (4, 3));
    }

    #[test]
    fn too_little_play_gives_no_pace() {
        let route = [turn_in(1, 100.0, 2), turn_in(2, 130.0, 2)];
        let predictions = Predictions::from_reports("test", 1, None, &route);
        assert_eq!(pace(&[event(1, 0, 2), event(2, 40, 2)], &predictions), None);
        assert_eq!(pace(&[event(1, 0, 2)], &predictions), None);
    }

    #[test]
    fn a_replanned_guide_counts_from_its_snapshot() {
        // Started from a snapshot at time 1000; the first turn-in was predicted at 200 s and
        // came at 1300 (300 s); one turn-in from before the snapshot doesn't count.
        let route = [turn_in(1, 200.0, 5), turn_in(2, 500.0, 6)];
        let predictions = Predictions::from_reports("test", 2, Some(1000), &route);
        let log = [event(2, 900, 5), event(1, 1300, 5), event(2, 1750, 6)];
        let pace = pace(&log, &predictions).expect("comparable");
        assert_eq!((pace.matched, pace.intervals), (2, 2));
        assert!((pace.factor - 1.5).abs() < 1e-4, "{pace:?}");
    }
}

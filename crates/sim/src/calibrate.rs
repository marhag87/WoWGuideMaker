//! Calibration from play: compare when the player really accepted and turned in quests (the
//! addon's event log) with when the route they followed predicted it.

use std::collections::BTreeMap;
use std::collections::BTreeSet;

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
    /// Accepts and turn-ins found in both the log and the route.
    pub matched: usize,
    /// Intervals between them that were used (breaks left out).
    pub intervals: usize,
    /// The route's predicted level at the last matched accept or turn-in, and the real one.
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
    /// Each accept, the same way. Older guides have none: then only turn-ins compare, and a
    /// guide from a fresh character loses its first stretch, up to the first turn-in.
    #[serde(default)]
    pub accepts: Vec<(QuestId, f32, u8)>,
    /// The plan's total XP (from level 1) at each accept, to compare with the XP the addon
    /// logged there. Older guides have none.
    #[serde(default)]
    pub accept_xp: BTreeMap<QuestId, u64>,
    /// The plan's XP reward for each turn-in, kills on the way left out.
    #[serde(default)]
    pub rewards: BTreeMap<QuestId, u32>,
}

/// XP from kills between two accepts, the player's and the plan's: what the XP gained
/// between them leaves once the quest rewards turned in between are taken off. Accepts
/// don't change XP, so the XP logged at them is exact.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct KillXp {
    pub real: u64,
    pub predicted: u64,
    /// The accepts compared from and to.
    pub from: QuestId,
    pub to: QuestId,
}

impl KillXp {
    /// The player's kill XP over the plan's: 0.8 means 20% less than predicted.
    pub fn ratio(&self) -> f32 {
        self.real as f32 / (self.predicted.max(1) as f32)
    }
}

impl Predictions {
    /// What a route predicts for the main character (alone: the character).
    pub fn from_reports(
        name: &str,
        version: u32,
        start_time: Option<i64>,
        reports: &[StepReport],
    ) -> Self {
        Self::for_member(name, version, start_time, reports, 0)
    }

    /// What a group's route predicts for the character at `member`: the accepts and turn-ins
    /// it takes part in, at its own level and XP.
    pub fn for_member(
        name: &str,
        version: u32,
        start_time: Option<i64>,
        reports: &[StepReport],
        member: usize,
    ) -> Self {
        // The character's part of each step; reports without one are the main's alone.
        let own = |report: &StepReport| match report.members.get(member) {
            Some(own) => {
                own.took_part
                    .then_some((own.level, own.xp, own.xp_gained, own.en_route_xp))
            }
            None => Some((
                report.level,
                report.xp,
                report.xp_gained,
                report.en_route_xp,
            )),
        };
        let mut predictions = Self {
            name: name.to_owned(),
            version,
            start_time,
            turn_ins: Vec::new(),
            accepts: Vec::new(),
            accept_xp: BTreeMap::new(),
            rewards: BTreeMap::new(),
        };
        for report in reports {
            let Some((level, xp, gained, en_route)) = own(report) else {
                continue;
            };
            match report.step {
                Step::TurnIn(id) => {
                    predictions.turn_ins.push((id, report.time, level));
                    predictions
                        .rewards
                        .insert(id, gained.saturating_sub(en_route));
                }
                Step::Accept(id) => {
                    predictions.accepts.push((id, report.time, level));
                    predictions
                        .accept_xp
                        .insert(id, crate::xp::total_to_reach(level) + u64::from(xp));
                }
                _ => {}
            }
        }
        predictions
    }
}

/// Kill XP between the first and the last accept the log and the plan share (after the
/// guide's start, each quest's first accept), when the addon logged the XP at both. `None`
/// with fewer than two, or for older guides and logs without XP.
pub fn kill_xp(events: &[GameEvent], predictions: &Predictions) -> Option<KillXp> {
    let mut seen = BTreeSet::new();
    let accepts: Vec<(&GameEvent, QuestId, u64)> = events
        .iter()
        .filter(|event| {
            predictions
                .start_time
                .is_none_or(|start| event.time >= start)
        })
        .filter_map(|event| match event.kind {
            EventKind::Accept(id) if seen.insert(id) => {
                let real = crate::xp::total_to_reach(event.level) + u64::from(event.xp?);
                predictions.accept_xp.get(&id)?;
                Some((event, id, real))
            }
            _ => None,
        })
        .collect();
    let (&(first, from, real_from), &(last, to, real_to)) = (accepts.first()?, accepts.last()?);
    if last.time <= first.time {
        return None;
    }
    // The player's quest XP: the rewards logged at turn-ins in between.
    let real_rewards: u64 = events
        .iter()
        .filter(|event| event.time > first.time && event.time <= last.time)
        .filter(|event| matches!(event.kind, EventKind::TurnIn(_)))
        .filter_map(|event| event.gained)
        .map(u64::from)
        .sum();
    // The plan's: its turn-ins between the two accepts' predicted times.
    let predicted_at = |id: QuestId| {
        predictions
            .accepts
            .iter()
            .find(|(accepted, ..)| *accepted == id)
            .map(|&(_, time, _)| time)
    };
    let (start, end) = (predicted_at(from)?, predicted_at(to)?);
    let predicted_rewards: u64 = predictions
        .turn_ins
        .iter()
        .filter(|&&(_, time, _)| time > start && time <= end)
        .filter_map(|(id, ..)| predictions.rewards.get(id))
        .map(|&reward| u64::from(reward))
        .sum();
    let predicted_gain = predictions.accept_xp[&to].saturating_sub(predictions.accept_xp[&from]);
    Some(KillXp {
        real: real_to
            .saturating_sub(real_from)
            .saturating_sub(real_rewards),
        predicted: predicted_gain.saturating_sub(predicted_rewards),
        from,
        to,
    })
}

/// Compare logged accepts and turn-ins with a guide's predictions, from the first one matched:
/// for a guide from a fresh character, that is the first accept. With a start time (a
/// re-planned guide), only events after it count, and the time from the start to the first
/// one counts too. A quest's first accept and first turn-in count, not repeats. `None` when
/// the matched play is under a minute.
pub fn pace(events: &[GameEvent], predictions: &Predictions) -> Option<Pace> {
    let table = |list: &[(QuestId, f32, u8)]| -> BTreeMap<QuestId, (f32, u8)> {
        list.iter()
            .map(|&(id, time, level)| (id, (time, level)))
            .collect()
    };
    let accepts = table(&predictions.accepts);
    let turn_ins = table(&predictions.turn_ins);
    let mut seen = BTreeSet::new();
    let matched: Vec<(i64, u8, f32, u8)> = events
        .iter()
        .filter(|event| {
            predictions
                .start_time
                .is_none_or(|start| event.time >= start)
        })
        .filter_map(|event| {
            // (turned in, quest): the first accept and the first turn-in of each quest.
            let (key, predicted) = match event.kind {
                EventKind::Accept(id) => ((false, id), accepts.get(&id)),
                EventKind::TurnIn(id) => ((true, id), turn_ins.get(&id)),
                _ => return None,
            };
            let &(time, level) = predicted?;
            seen.insert(key)
                .then_some((event.time, event.level, time, level))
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
            fought: Vec::new(),
            fought_seconds: 0.0,
            fought_xp: 0,
            travel_seconds: 0.0,
            approach_seconds: 0.0,
            began: None,
            waypoints: Vec::new(),
            trail: Vec::new(),
            elevators: Vec::new(),
            doors: Vec::new(),
            straight: Vec::new(),
            rides: Vec::new(),
            areas: Vec::new(),
            run_instead_seconds: None,
            done_inside: Vec::new(),
            started: Vec::new(),
            from_bags: Vec::new(),
            bought: Vec::new(),
            work: Vec::new(),
            hunted: Vec::new(),
            members: Vec::new(),
            rejoined: false,
        }
    }

    fn event(id: u32, time: i64, level: u8) -> GameEvent {
        GameEvent {
            time,
            kind: EventKind::TurnIn(QuestId(id)),
            level,
            xp: None,
            gained: None,
            played: None,
        }
    }

    #[test]
    fn kill_xp_is_what_quest_rewards_leave_between_two_accepts() {
        // The plan: accept 1 at 10 s with 100 XP, turn in 2 for 300 XP, accept 3 at 500 s with
        // 900 XP in all: 500 from kills.
        let step = |step: Step, time: f32, level: u8, xp: u32, gained: u32| StepReport {
            step,
            time,
            level,
            xp,
            xp_gained: gained,
            ..turn_in(0, 0.0, 1)
        };
        let route = [
            step(Step::Accept(QuestId(1)), 10.0, 1, 100, 0),
            step(Step::TurnIn(QuestId(2)), 300.0, 2, 0, 300),
            step(Step::Accept(QuestId(3)), 500.0, 2, 500, 0),
        ];
        let predictions = Predictions::from_reports("test", 1, None, &route);
        assert_eq!(predictions.rewards[&QuestId(2)], 300);
        // The player: 100 XP at the first accept, the same reward, 700 in all at the second
        // (level 2 starts at 400): 300 from kills, 60% of the plan's.
        let logged = |kind, time, level, xp, gained| GameEvent {
            time,
            kind,
            level,
            xp: Some(xp),
            gained,
            played: None,
        };
        let log = [
            logged(EventKind::Accept(QuestId(1)), 1000, 1, 100, None),
            logged(EventKind::TurnIn(QuestId(2)), 1200, 1, 380, Some(300)),
            logged(EventKind::Accept(QuestId(3)), 1500, 2, 300, None),
        ];
        let kills = kill_xp(&log, &predictions).expect("two accepts with XP");
        assert_eq!((kills.real, kills.predicted), (300, 500));
        assert!((kills.ratio() - 0.6).abs() < 1e-6);
        // Without XP in the log (older addons): nothing to compare.
        let old: Vec<GameEvent> = log
            .iter()
            .map(|event| GameEvent { xp: None, ..*event })
            .collect();
        assert_eq!(kill_xp(&old, &predictions), None);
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
    fn a_fresh_guide_counts_from_its_first_accept() {
        // Accept at 7 s, turn in at 307 s predicted; really 240 s apart. Before, only turn-ins
        // counted, and the stretch up to the first one was lost.
        let mut accept = turn_in(1, 7.0, 1);
        accept.step = Step::Accept(QuestId(1));
        let route = [accept, turn_in(1, 307.0, 2)];
        let predictions = Predictions::from_reports("test", 1, None, &route);
        assert_eq!(predictions.accepts, [(QuestId(1), 7.0, 1)]);
        let accepted = |time| GameEvent {
            time,
            kind: EventKind::Accept(QuestId(1)),
            level: 1,
            xp: None,
            gained: None,
            played: None,
        };
        // Accepted again after abandoning it: only the first accept counts.
        let log = [accepted(1000), accepted(1100), event(1, 1240, 2)];
        let pace = pace(&log, &predictions).expect("comparable");
        assert_eq!((pace.matched, pace.intervals), (2, 1));
        assert!((pace.factor - 0.8).abs() < 1e-4, "{pace:?}");
    }

    #[test]
    fn older_predictions_without_accepts_still_load() -> testresult::TestResult {
        let old = "(name: \"old\", version: 3, start_time: None, turn_ins: [(1, 100.0, 2)])";
        let predictions: Predictions = ron::from_str(old)?;
        assert!(predictions.accepts.is_empty());
        Ok(())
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

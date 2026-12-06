//! What travelling costs the planner beyond its time, when it weighs quests and trips by XP per
//! second. The simulated times don't change: only which quests and trips look worth it, and so
//! which the route takes. The player: "My intuition says that we are travelling too much".

use model::Dataset;
use model::Position;
use model::UiMapId;
use serde::Deserialize;
use serde::Serialize;
use sim::StepReport;

/// Travel as the planner weighs it. The default counts a step into another zone 2 minutes
/// more, and travel otherwise as the time it takes: over six 1-60 routes that cut zone changes
/// by a tenth at about the same time (the player: "If we can cut the number of zone transfers
/// and keep the same time it's still worth it in my eyes. Staying in a zone for longer feels
/// better even if it's not faster"). [`TravelCost::none`] counts travel as its time alone.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct TravelCost {
    /// Every second travelled counts as this many: above 1 prefers work close by.
    pub factor: f32,
    /// Long trips count for more than their time: a step's `t` seconds of travel count as
    /// `t × (1 + t / double_at)` (before `factor`), twice their time at `double_at`. 0 turns
    /// it off.
    pub double_at: f32,
    /// A step that ends in another zone than it started in counts this many seconds more: the
    /// route stays in a zone longer before moving on.
    pub zone_change: f32,
    /// Each flight, boat or zeppelin ride counts this many seconds more.
    pub ride: f32,
}

impl Default for TravelCost {
    fn default() -> Self {
        Self {
            zone_change: 120.0,
            ..Self::none()
        }
    }
}

impl TravelCost {
    /// Travel counts as the time it takes, nothing more.
    pub fn none() -> Self {
        Self {
            factor: 1.0,
            double_at: 0.0,
            zone_change: 0.0,
            ride: 0.0,
        }
    }

    /// The seconds `travel` seconds of travel count for beyond themselves.
    pub fn extra_travel(&self, travel: f32) -> f32 {
        let longer = if self.double_at > 0.0 {
            1.0 + travel / self.double_at
        } else {
            1.0
        };
        travel * (self.factor * longer - 1.0)
    }

    /// The seconds a step from `from` counts for beyond its time (`report`): its travel, its
    /// rides and a change of zone.
    pub fn extra(&self, data: &Dataset, from: &Position, report: &StepReport) -> f32 {
        if *self == Self::none() {
            return 0.0;
        }
        self.extra_between(
            data,
            from,
            &report.position,
            report.travel_seconds,
            report.rides.len(),
        )
    }

    /// [`TravelCost::extra`] of a step from `from` to `to` with `travel` seconds of travel and
    /// `rides` rides.
    fn extra_between(
        &self,
        data: &Dataset,
        from: &Position,
        to: &Position,
        travel: f32,
        rides: usize,
    ) -> f32 {
        let rides = f32::from(u16::try_from(rides).unwrap_or(u16::MAX));
        let mut extra = self.extra_travel(travel) + self.ride * rides;
        if self.zone_change != 0.0 && zone(data, from) != zone(data, to) {
            extra += self.zone_change;
        }
        extra
    }
}

/// The zone of a position, if any.
pub(crate) fn zone(data: &Dataset, at: &Position) -> Option<UiMapId> {
    data.zone_at(at).map(|(zone, ..)| zone.id)
}

#[cfg(test)]
mod tests {
    use model::MapId;

    use super::*;

    #[test]
    fn plain_travel_costs_nothing_more() {
        let data = model::fixture::thornvale();
        let from = Position::new(MapId(0), 400.0, 400.0);
        let to = Position::new(MapId(0), 6000.0, 2000.0);
        assert_eq!(
            TravelCost::none().extra_between(&data, &from, &to, 300.0, 2),
            0.0
        );
        // By default, only the change of zone.
        assert_eq!(
            TravelCost::default().extra_between(&data, &from, &to, 300.0, 2),
            120.0
        );
    }

    #[test]
    fn a_factor_counts_every_second_more() {
        let cost = TravelCost {
            factor: 1.5,
            ..TravelCost::none()
        };
        assert!((cost.extra_travel(100.0) - 50.0).abs() < 1e-3);
    }

    #[test]
    fn long_trips_count_double_at_their_mark() {
        let cost = TravelCost {
            double_at: 600.0,
            ..TravelCost::none()
        };
        // Twice its time at 600 s, a tenth more at 60 s.
        assert!((cost.extra_travel(600.0) - 600.0).abs() < 1e-3);
        assert!((cost.extra_travel(60.0) - 6.0).abs() < 1e-3);
    }

    #[test]
    fn leaving_the_zone_and_riding_cost_more() {
        let data = model::fixture::thornvale();
        let cost = TravelCost {
            zone_change: 120.0,
            ride: 30.0,
            ..TravelCost::none()
        };
        let abbey = Position::new(MapId(0), 400.0, 400.0);
        let valley = Position::new(MapId(0), 900.0, 600.0);
        let highport = Position::new(MapId(0), 6000.0, 2000.0);
        assert_eq!(cost.extra_between(&data, &abbey, &valley, 60.0, 0), 0.0);
        assert_eq!(cost.extra_between(&data, &abbey, &highport, 60.0, 1), 150.0);
    }
}

//! Reputation where it decides the way: Timbermaw Hold's furbolgs attack anyone below
//! Unfriendly in their tunnels between Felwood, Winterspring and Moonglade (the player: "A
//! non-druid should not be told to run into moonglade before getting some Timermaw rep so they
//! are no longer hostile with mobs in the tunnels"). The tunnels are walled off in the
//! navigation graph, and a link only those standing high enough take goes through each wall
//! ([`crate::Pass::Standing`]).
//!
//! A faction that starts out Hostile and asks for Neutral before its quests is followed too
//! (Barkskin Burrow in Mount Hyjal): one that isn't counts as Neutral.
//!
//! Where characters start and what kills give come from `data/forever/reputations.ron`; what
//! quests give is QuestieDB's ([`crate::Rewards::reputation`]).

use serde::Deserialize;
use serde::Serialize;

use crate::ids::FactionId;
use crate::ids::NpcId;
use crate::source::Sourced;

/// A faction whose standing the plan follows, because a way or quests open with it.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Reputation {
    pub faction: FactionId,
    /// As the game names it: "Timbermaw Hold".
    pub name: String,
    /// Where a new character starts, in the game's reputation points ([`Standing`]): Hostile
    /// 2500/3000 is -3500.
    pub start: Sourced<i32>,
    /// What one kill of any of [`Reputation::killed`] gives; 0 when it isn't known.
    pub kill: Sourced<i32>,
    /// The mobs whose kills give [`Reputation::kill`]: Felwood's Deadwood furbolgs.
    pub killed: Vec<NpcId>,
    /// How the values were found.
    #[serde(default)]
    pub note: String,
}

impl Reputation {
    /// What a kill of `npc` gives; 0 when it gives nothing.
    pub fn per_kill(&self, npc: NpcId) -> i32 {
        if self.killed.contains(&npc) {
            self.kill.value
        } else {
            0
        }
    }
}

/// A standing's name, from the game's reputation points: 0 is the bottom of Neutral, -3000
/// the bottom of Unfriendly, 3000 the bottom of Friendly.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub enum Standing {
    Hated,
    Hostile,
    Unfriendly,
    Neutral,
    Friendly,
    Honored,
    Revered,
    Exalted,
}

impl Standing {
    /// Every standing, lowest first.
    pub const ALL: [Standing; 8] = [
        Standing::Hated,
        Standing::Hostile,
        Standing::Unfriendly,
        Standing::Neutral,
        Standing::Friendly,
        Standing::Honored,
        Standing::Revered,
        Standing::Exalted,
    ];

    /// The points it starts at.
    pub const fn bottom(self) -> i32 {
        match self {
            Standing::Hated => -42_000,
            Standing::Hostile => -6_000,
            Standing::Unfriendly => -3_000,
            Standing::Neutral => 0,
            Standing::Friendly => 3_000,
            Standing::Honored => 9_000,
            Standing::Revered => 21_000,
            Standing::Exalted => 42_000,
        }
    }

    /// The standing `points` are in.
    pub fn of(points: i32) -> Standing {
        Standing::ALL
            .into_iter()
            .rev()
            .find(|standing| points >= standing.bottom())
            .unwrap_or(Standing::Hated)
    }

    pub const fn name(self) -> &'static str {
        match self {
            Standing::Hated => "Hated",
            Standing::Hostile => "Hostile",
            Standing::Unfriendly => "Unfriendly",
            Standing::Neutral => "Neutral",
            Standing::Friendly => "Friendly",
            Standing::Honored => "Honored",
            Standing::Revered => "Revered",
            Standing::Exalted => "Exalted",
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::source::Source;

    #[test]
    fn standings_by_their_points() {
        assert_eq!(Standing::of(-3500), Standing::Hostile);
        assert_eq!(Standing::of(-3000), Standing::Unfriendly);
        assert_eq!(Standing::of(-1), Standing::Unfriendly);
        assert_eq!(Standing::of(0), Standing::Neutral);
        assert_eq!(Standing::of(-50_000), Standing::Hated);
        assert_eq!(Standing::of(50_000), Standing::Exalted);
        assert_eq!(Standing::Unfriendly.name(), "Unfriendly");
    }

    #[test]
    fn only_the_listed_mobs_give_reputation() {
        let timbermaw = Reputation {
            faction: FactionId(576),
            name: "Timbermaw Hold".into(),
            start: Sourced::new(-3500, Source::Manual),
            kill: Sourced::new(5, Source::Manual),
            killed: vec![NpcId(7153)],
            note: String::new(),
        };
        assert_eq!(timbermaw.per_kill(NpcId(7153)), 5);
        assert_eq!(timbermaw.per_kill(NpcId(1)), 0);
    }
}

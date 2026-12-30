//! How long things take. Every parameter is an estimate to be calibrated from logs (milestone
//! 6); all are **(verify)**.

use std::collections::BTreeMap;

use model::Class;
use serde::Deserialize;
use serde::Serialize;
use travel::TravelParams;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct TimeModel {
    pub travel: TravelParams,
    /// Talking to an NPC to accept a quest, or using an object.
    pub accept_seconds: f32,
    pub turn_in_seconds: f32,
    /// Buying an item from a vendor.
    pub buy_seconds: f32,
    /// A visit to the Auction House, besides [`TimeModel::buy_seconds`] for each kind of item
    /// bought: opening it, and fetching what was bought from the mailbox outside.
    #[serde(default = "default_auction_seconds")]
    pub auction_seconds: f32,
    /// Casting a spell a quest asks for, global cooldown included **(verify)**.
    pub cast_seconds: f32,
    /// One kill of a same-level, normal mob, solo, fighting only.
    pub kill_seconds: f32,
    /// Per level the mob is above the player: kill time grows by this fraction.
    pub harder_per_level: f32,
    /// Per level the mob is below the player: kill time shrinks by this fraction.
    pub easier_per_level: f32,
    /// Kill time never drops below this fraction of `kill_seconds`.
    pub min_kill_fraction: f32,
    /// Elite mobs take this many times as long.
    pub elite_factor: f32,
    /// Resting, eating and drinking between fights, as a fraction of fighting time.
    pub downtime: f32,
    /// Per-class kill speed: < 1 is faster. Missing classes count as 1.
    pub class_kill_factor: BTreeMap<Class, f32>,
    /// How well a group's damage adds up: copies of one character divide kill time by
    /// `size × efficiency`.
    pub group_efficiency: f32,
    /// Looting and using a quest object.
    pub interact_seconds: f32,
    /// Assumed when the data has no respawn time.
    pub default_respawn: f32,
    /// Hearthstone cast plus loading screen.
    pub hearth_seconds: f32,
    pub hearth_cooldown: f32,
    /// A hearth this many seconds or less before the stone is ready waits for it; one
    /// earlier can't be taken.
    #[serde(default = "default_hearth_wait_seconds")]
    pub hearth_wait_seconds: f32,
    /// Level at which the character rides (mount bought and trained).
    pub mount_level: u8,
    /// Mobs that quests in the log need are killed on the way when they are at most this
    /// many yards off a running leg.
    #[serde(default = "default_en_route_reach")]
    pub en_route_reach: f32,
    /// Mobs that attack on sight within this many yards of a run are fought on the way,
    /// unless the group rides ([`World::hostile_near`](crate::World::hostile_near)). 0
    /// turns it off.
    #[serde(default = "default_aggro_yards")]
    pub aggro_yards: f32,
    /// Talking to a class trainer and buying the new spells.
    #[serde(default = "default_train_seconds")]
    pub train_seconds: f32,
    /// Kill time multipliers per NPC: re-planning adjustments such as a crowded camp (×2).
    #[serde(default)]
    pub npc_factor: BTreeMap<model::NpcId, f32>,
    /// The player's own pace: kill times (fighting and downtime) are multiplied by it. From
    /// calibration against logged turn-ins; 1 by default.
    #[serde(default = "default_pace")]
    pub pace: f32,
    /// Using an item on a creature, such as a Taming Rod's channel, once there.
    #[serde(default = "default_use_on_seconds")]
    pub use_on_seconds: f32,
    /// New class spell ranks unlock at this level and every `rank_every` levels after
    /// (Classic: 4, 6, 8, ...) **(verify for Forever)**.
    #[serde(default = "default_first_rank_level")]
    pub first_rank_level: u8,
    #[serde(default = "default_rank_every")]
    pub rank_every: u8,
    /// Kill time grows by this fraction for each rank a character has reached but not trained
    /// (it fights with older spells), counting at most `MAX_UNTRAINED_RANKS`.
    #[serde(default = "default_untrained_per_rank")]
    pub untrained_per_rank: f32,
    /// Multiboxing: switching to the next character's window to do the same there, when each
    /// character talks to an NPC, casts or buys for itself.
    #[serde(default = "default_switch_seconds")]
    pub switch_seconds: f32,
    /// A group: the chance that an item starting a quest drops for everyone who can take the
    /// quest from one kill; otherwise each of the others needs one more (the player, on
    /// Forever: "A lot of quest starters drop for both, but it is not guaranteed"). Not for a
    /// sure drop, a named mob's: that drops for everyone ("All of those quest items have 100%
    /// and drop for everyone in the party").
    #[serde(default = "default_starter_for_all")]
    pub starter_for_all: f32,
    /// Escorts ([`model::Objective::Escort`]): the escorted NPC's pace, yards per second.
    #[serde(default = "default_escort_speed")]
    pub escort_speed: f32,
    /// Escorts: the NPC's script on top of the walk, talking at the start and the end and
    /// the ambushes on the way, or a defended spot's waves.
    #[serde(default = "default_escort_script_seconds")]
    pub escort_script_seconds: f32,
    /// Escorts: waiting for the NPC, who on a busy server is often out with someone else.
    #[serde(default = "default_escort_wait_seconds")]
    pub escort_wait_seconds: f32,
}

/// (verify): "a lot" drop for both, so most, not all.
fn default_starter_for_all() -> f32 {
    0.75
}

/// (verify): escorted NPCs mostly walk (2.5 yards a second), well below running speed.
fn default_escort_speed() -> f32 {
    2.5
}

/// (verify): a word at the start and the end and two or three ambushes.
fn default_escort_script_seconds() -> f32 {
    60.0
}

/// (verify): the user, playing Escorting Erland: "You usually have to wait as the server is
/// populated and someone has taken it". About half an escort and the NPC coming back.
fn default_escort_wait_seconds() -> f32 {
    120.0
}

/// A minute: the player stands there until the stone is ready. A route that moves work
/// around can bring a hearth a few seconds sooner than the hour allows; failing it there
/// threw away a faster route (five warlocks' rebuilt Durotar, 3.5 s short).
fn default_hearth_wait_seconds() -> f32 {
    60.0
}

/// (verify): the player, of Thunder Ridge in Durotar, "You can jump down to Frizzle, but you
/// have to fight 10-15 lizards on the way out". The way out passes 10 hostile spawns within
/// 15 yards (7 lizards), 19 on to Skull Rock. Mobs aggro from further at the same level;
/// the player steers round some.
fn default_aggro_yards() -> f32 {
    15.0
}

/// (verify): what is bought at the Auction House comes by mail, at once; the mailbox stands
/// near it in every city.
fn default_auction_seconds() -> f32 {
    30.0
}

fn default_first_rank_level() -> u8 {
    4
}

fn default_rank_every() -> u8 {
    2
}

/// (verify): a rank of a character's main spells is worth about a tenth more damage or healing,
/// and not every spell gets one each time.
fn default_untrained_per_rank() -> f32 {
    0.05
}

/// Untrained ranks beyond this many count no more: the character still has its spells.
pub const MAX_UNTRAINED_RANKS: u8 = 4;

/// (verify): a key press or a click on the other window, then finding the NPC again.
fn default_switch_seconds() -> f32 {
    2.0
}

/// (verify): a Taming Rod channels for a while with the beast hitting you.
fn default_use_on_seconds() -> f32 {
    0.0
}

fn default_pace() -> f32 {
    1.0
}

fn default_train_seconds() -> f32 {
    10.0
}

fn default_en_route_reach() -> f32 {
    40.0
}

impl Default for TimeModel {
    fn default() -> Self {
        Self {
            travel: TravelParams::default(),
            accept_seconds: 4.0,
            turn_in_seconds: 4.0,
            buy_seconds: 8.0,
            auction_seconds: default_auction_seconds(),
            cast_seconds: 3.0,
            kill_seconds: 14.0,
            harder_per_level: 0.15,
            easier_per_level: 0.08,
            min_kill_fraction: 0.35,
            elite_factor: 3.0,
            downtime: 0.35,
            class_kill_factor: BTreeMap::new(),
            group_efficiency: 0.85,
            interact_seconds: 3.0,
            default_respawn: 300.0,
            hearth_seconds: 25.0,
            hearth_cooldown: 3600.0,
            hearth_wait_seconds: default_hearth_wait_seconds(),
            mount_level: 40,
            en_route_reach: default_en_route_reach(),
            aggro_yards: default_aggro_yards(),
            train_seconds: default_train_seconds(),
            npc_factor: BTreeMap::new(),
            pace: default_pace(),
            use_on_seconds: default_use_on_seconds(),
            switch_seconds: default_switch_seconds(),
            starter_for_all: default_starter_for_all(),
            first_rank_level: default_first_rank_level(),
            rank_every: default_rank_every(),
            untrained_per_rank: default_untrained_per_rank(),
            escort_speed: default_escort_speed(),
            escort_script_seconds: default_escort_script_seconds(),
            escort_wait_seconds: default_escort_wait_seconds(),
        }
    }
}

impl TimeModel {
    /// Seconds for one kill including downtime, for a character of this class alone.
    pub fn kill_time(&self, class: Class, player_level: u8, mob_level: f32, elite: bool) -> f32 {
        let difference = mob_level - f32::from(player_level);
        let scale = if difference >= 0.0 {
            1.0 + self.harder_per_level * difference
        } else {
            (1.0 + self.easier_per_level * difference).max(self.min_kill_fraction)
        };
        let elite = if elite { self.elite_factor } else { 1.0 };
        let class = self.class_kill_factor.get(&class).copied().unwrap_or(1.0);
        self.kill_seconds * scale * elite * class * (1.0 + self.downtime) * self.pace
    }

    /// Class spell ranks unlocked at `level` but not at `trained_level`, the level a character
    /// last trained at.
    pub fn ranks_due(&self, level: u8, trained_level: u8) -> u8 {
        if self.rank_every == 0 {
            return 0;
        }
        let ranks = |level: u8| {
            if level < self.first_rank_level {
                0
            } else {
                (level - self.first_rank_level) / self.rank_every + 1
            }
        };
        ranks(level).saturating_sub(ranks(trained_level))
    }

    /// How much slower a character kills with this many ranks untrained: exactly 1 with none.
    pub fn untrained_factor(&self, ranks_due: u8) -> f32 {
        1.0 + self.untrained_per_rank * f32::from(ranks_due.min(MAX_UNTRAINED_RANKS))
    }

    /// Seconds for one kill by a group whose characters would take `alone` seconds each on
    /// their own. Their damage adds up at `group_efficiency`, and a group is never slower than
    /// its fastest character alone.
    pub fn group_kill_time<I>(&self, alone: I) -> f32
    where
        I: Iterator<Item = f32> + Clone,
    {
        let fastest = alone.clone().fold(f32::INFINITY, f32::min);
        // Each character's damage as a share of the fastest one's: exactly 1 for each copy, so
        // copies of one character divide by exactly `size × efficiency`.
        let together: f32 = alone.map(|seconds| fastest / seconds).sum();
        fastest / (together * self.group_efficiency).max(1.0)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn kill_time_scales() {
        let model = TimeModel::default();
        let even = model.kill_time(Class::Warrior, 10, 10.0, false);
        assert!((even - 14.0 * 1.35).abs() < 1e-4);
        assert!(model.kill_time(Class::Warrior, 10, 12.0, false) > even);
        assert!(model.kill_time(Class::Warrior, 10, 5.0, false) < even);
        assert!(model.kill_time(Class::Warrior, 10, 10.0, true) > 2.0 * even);
    }

    #[test]
    fn untrained_ranks_slow_kills_down() {
        let model = TimeModel::default();
        // Ranks at 4, 6, 8: trained at 4, at level 8 two are due.
        assert_eq!(model.ranks_due(8, 4), 2);
        assert_eq!(model.ranks_due(3, 1), 0);
        assert_eq!(model.ranks_due(9, 1), 3);
        assert_eq!(model.untrained_factor(0), 1.0);
        assert!((model.untrained_factor(2) - 1.1).abs() < 1e-6);
        assert_eq!(
            model.untrained_factor(9),
            model.untrained_factor(MAX_UNTRAINED_RANKS)
        );
    }

    #[test]
    fn group_damage_adds_up() {
        let model = TimeModel::default();
        let even = model.kill_time(Class::Warrior, 10, 10.0, false);
        assert_eq!(model.group_kill_time([even].into_iter()), even);
        let duo = model.group_kill_time([even, even].into_iter());
        assert_eq!(duo, even / 1.7);
        // A character three levels down adds less, but the pair still beats either alone.
        let lower = model.kill_time(Class::Warrior, 7, 10.0, false);
        let mixed = model.group_kill_time([even, lower].into_iter());
        assert!(
            mixed < even && mixed > duo,
            "{mixed} between {duo} and {even}"
        );
        // A much weaker partner never slows the group down.
        assert_eq!(
            model.group_kill_time([even, 100.0 * even].into_iter()),
            even
        );
    }
}

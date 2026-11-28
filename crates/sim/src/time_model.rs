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
    /// How well a group's damage adds up: kill time divides by `size × efficiency`.
    pub group_efficiency: f32,
    /// Looting and using a quest object.
    pub interact_seconds: f32,
    /// Assumed when the data has no respawn time.
    pub default_respawn: f32,
    /// Hearthstone cast plus loading screen.
    pub hearth_seconds: f32,
    pub hearth_cooldown: f32,
    /// Level at which the character rides (mount bought and trained).
    pub mount_level: u8,
    /// Mobs that quests in the log need are killed on the way when they are at most this
    /// many yards off a running leg.
    #[serde(default = "default_en_route_reach")]
    pub en_route_reach: f32,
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
    /// Seconds per profession skill point at low skill, for skill objectives. Missing
    /// professions use `default_skill_point_seconds`.
    #[serde(default = "default_skill_point_seconds_by_profession")]
    pub skill_point_seconds: BTreeMap<model::Profession, f32>,
    #[serde(default = "default_skill_point_seconds")]
    pub default_skill_point_seconds: f32,
    /// Using an item on a creature, such as a Taming Rod's channel, once there.
    #[serde(default = "default_use_on_seconds")]
    pub use_on_seconds: f32,
}

/// (verify): a Taming Rod channels for a while with the beast hitting you.
fn default_use_on_seconds() -> f32 {
    15.0
}

/// Fishing 1 to 20 took 6 minutes in game (not counting buying a pole).
fn default_skill_point_seconds_by_profession() -> BTreeMap<model::Profession, f32> {
    BTreeMap::from([(model::Profession::Fishing, 360.0 / 19.0)])
}

/// (verify): crafting needs materials, gathering needs nodes.
fn default_skill_point_seconds() -> f32 {
    30.0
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
            mount_level: 40,
            en_route_reach: default_en_route_reach(),
            train_seconds: default_train_seconds(),
            npc_factor: BTreeMap::new(),
            pace: default_pace(),
            skill_point_seconds: default_skill_point_seconds_by_profession(),
            default_skill_point_seconds: default_skill_point_seconds(),
            use_on_seconds: default_use_on_seconds(),
        }
    }
}

impl TimeModel {
    /// Seconds for one kill including downtime, for this class and group size.
    pub fn kill_time(
        &self,
        class: Class,
        group_size: u8,
        player_level: u8,
        mob_level: f32,
        elite: bool,
    ) -> f32 {
        let difference = mob_level - f32::from(player_level);
        let scale = if difference >= 0.0 {
            1.0 + self.harder_per_level * difference
        } else {
            (1.0 + self.easier_per_level * difference).max(self.min_kill_fraction)
        };
        let elite = if elite { self.elite_factor } else { 1.0 };
        let class = self.class_kill_factor.get(&class).copied().unwrap_or(1.0);
        let group = (f32::from(group_size.max(1)) * self.group_efficiency).max(1.0);
        self.kill_seconds * scale * elite * class * (1.0 + self.downtime) * self.pace / group
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn kill_time_scales() {
        let model = TimeModel::default();
        let even = model.kill_time(Class::Warrior, 1, 10, 10.0, false);
        assert!((even - 14.0 * 1.35).abs() < 1e-4);
        assert!(model.kill_time(Class::Warrior, 1, 10, 12.0, false) > even);
        assert!(model.kill_time(Class::Warrior, 1, 10, 5.0, false) < even);
        assert!(model.kill_time(Class::Warrior, 1, 10, 10.0, true) > 2.0 * even);
        let duo = model.kill_time(Class::Warrior, 2, 10, 10.0, false);
        assert!((duo - even / 1.7).abs() < 1e-4);
    }
}

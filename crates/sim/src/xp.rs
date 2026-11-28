//! XP rules. Classic Era values unless marked as Forever's; the Classic ones are all
//! **(verify)** for Forever against the wiki and our logs.

/// XP needed to go from level `n` to `n + 1`, indexed by `n` (1..=59). Classic Era.
const XP_TO_LEVEL: [u32; 60] = [
    0, 400, 900, 1400, 2100, 2800, 3600, 4500, 5400, 6500, 7600, 8800, 10100, 11400, 12900, 14400,
    16000, 17700, 19400, 21300, 23200, 25200, 27300, 29400, 31700, 34000, 36400, 38900, 41400,
    44300, 47400, 50800, 54500, 58600, 62800, 67100, 71600, 76100, 80800, 85700, 90700, 95800,
    101000, 106300, 111800, 117500, 123200, 129100, 135100, 141200, 147500, 153900, 160400, 167100,
    173900, 180800, 187900, 195000, 202300, 209800,
];

pub const MAX_LEVEL: u8 = 60;

/// XP needed to finish `level`, or `None` at the level cap.
pub fn to_next_level(level: u8) -> Option<u32> {
    (1..MAX_LEVEL)
        .contains(&level)
        .then(|| XP_TO_LEVEL[usize::from(level)])
}

/// Total XP from level 1 to the start of `level`.
pub fn total_to_reach(level: u8) -> u64 {
    (1..level.min(MAX_LEVEL))
        .filter_map(to_next_level)
        .map(u64::from)
        .sum()
}

/// Quest XP after the falloff for out-levelled quests, as Questie computes it for Forever
/// (`QuestieXP.lua`, `getAdjustedXP`): full while the player is at most 5 levels above the
/// quest, then 80% and 60% at 6 and 7 levels above, and 50% from 8 on (Classic Era goes on
/// down to 10%). Rounded like the game: to 5 up to 100 XP, to 10 up to 500, to 25 up to
/// 1000, to 50 above.
pub fn quest_xp(base: u32, player_level: u8, quest_level: u8) -> u32 {
    // Tenths of the base XP: 2 × (quest level − player level) + 20, from 5 to 10.
    let tenths = (2 * (i32::from(quest_level) - i32::from(player_level)) + 20).clamp(5, 10);
    // Ten times the adjusted XP, so the rounding stays in integers.
    let x10 = u64::from(base) * tenths as u64;
    let rounded = if x10 <= 1000 {
        5 * ((x10 + 20) / 50)
    } else if x10 <= 5000 {
        10 * ((x10 + 50) / 100)
    } else if x10 <= 10_000 {
        25 * ((x10 + 120) / 250)
    } else {
        50 * ((x10 + 250) / 500)
    };
    rounded as u32
}

/// Highest mob level that gives no XP ("gray") for a player.
pub fn gray_level(player_level: u8) -> u8 {
    match player_level {
        0..=5 => 0,
        6..=39 => player_level - player_level / 10 - 5,
        40..=59 => player_level - player_level / 5 - 1,
        _ => 48,
    }
}

/// Level difference at which a lower mob's XP reaches zero.
fn zero_difference(player_level: u8) -> f32 {
    match player_level {
        0..=7 => 5.0,
        8..=9 => 6.0,
        10..=11 => 7.0,
        12..=15 => 8.0,
        16..=19 => 9.0,
        20..=29 => 11.0,
        30..=39 => 12.0,
        40..=44 => 13.0,
        45..=49 => 14.0,
        50..=54 => 15.0,
        55..=59 => 16.0,
        _ => 17.0,
    }
}

/// XP for one kill, solo, before rested bonus.
pub fn mob_xp(player_level: u8, mob_level: u8, elite: bool) -> u32 {
    if mob_level <= gray_level(player_level) {
        return 0;
    }
    let base = f32::from(player_level) * 5.0 + 45.0;
    let difference = f32::from(mob_level) - f32::from(player_level);
    let xp = if difference >= 0.0 {
        base * (1.0 + 0.05 * difference.min(4.0))
    } else {
        base * (1.0 + difference / zero_difference(player_level)).max(0.0)
    };
    let xp = if elite { xp * 2.0 } else { xp };
    xp.round() as u32
}

/// Expected XP for one kill of an NPC whose level is anywhere in `min..=max`, each level
/// equally likely, solo and before rested bonus. Rounding the mean level instead would score
/// every two-level range at its higher level, which nearly doubles XP close to gray.
pub fn mob_xp_expected(player_level: u8, min: u8, max: u8, elite: bool) -> f32 {
    let (min, max) = (min.min(max), min.max(max));
    let total: u32 = (min..=max)
        .map(|level| mob_xp(player_level, level, elite))
        .sum();
    total as f32 / f32::from(max - min + 1)
}

/// Total group XP bonus: kill XP is multiplied by this, then split between members.
pub fn group_bonus(size: u8) -> f32 {
    match size {
        0..=2 => 1.0,
        3 => 1.166,
        4 => 1.3,
        _ => 1.4,
    }
}

/// A character's share of one kill's XP: `xp` (worked out at the group's highest level) times
/// the group bonus, shared in proportion to level. `level_sum` is the sum of the group's levels.
pub fn group_share(xp: u32, size: u8, level: u8, level_sum: u32) -> u32 {
    group_share_expected(xp as f32, size, level, level_sum).round() as u32
}

/// A character's share of an expected (fractional) kill XP, unrounded; see [`group_share`].
/// The level split is warcraft.wiki.gg's rule for two characters (Mob experience, "Group
/// Experience"), from limited testing (verify for Forever).
pub fn group_share_expected(xp: f32, size: u8, level: u8, level_sum: u32) -> f32 {
    // `level / level_sum` first: alone it is exactly 1, so solo XP is exactly `xp`.
    xp * group_bonus(size.max(1)) * (f32::from(level) / level_sum.max(1) as f32)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn level_table() {
        assert_eq!(to_next_level(1), Some(400));
        assert_eq!(to_next_level(59), Some(209_800));
        assert_eq!(to_next_level(60), None);
        assert_eq!(total_to_reach(2), 400);
        assert_eq!(total_to_reach(60), 4_084_700);
    }

    #[test]
    fn quest_falloff() {
        assert_eq!(quest_xp(1000, 10, 10), 1000);
        assert_eq!(quest_xp(1000, 15, 10), 1000);
        assert_eq!(quest_xp(1000, 16, 10), 800);
        assert_eq!(quest_xp(1000, 17, 10), 600);
        assert_eq!(quest_xp(1000, 18, 10), 500, "Forever stops at 50%");
        assert_eq!(quest_xp(1000, 30, 10), 500);
        assert_eq!(quest_xp(170, 20, 10), 85, "half of 170, rounded to 5");
        assert_eq!(
            quest_xp(250, 20, 10),
            130,
            "half of 250 is 125, rounded to 10"
        );
    }

    #[test]
    fn quest_xp_rounding_tiers() {
        assert_eq!(quest_xp(83, 1, 1), 85, "to 5 up to 100");
        assert_eq!(quest_xp(337, 1, 1), 340, "to 10 up to 500");
        assert_eq!(quest_xp(910, 1, 1), 900, "to 25 up to 1000");
        assert_eq!(quest_xp(2440, 1, 1), 2450, "to 50 above");
        assert_eq!(
            quest_xp(1240, 16, 10),
            1000,
            "80% of 1240 is 992, rounded to 25"
        );
    }

    #[test]
    fn expected_mob_xp_over_a_level_range() {
        // Level 4 is gray at 10, level 5 gives 27: the expected value is half of that.
        assert_eq!(mob_xp(10, 5, false), 27);
        assert_eq!(mob_xp_expected(10, 4, 5, false), 13.5);
        assert_eq!(mob_xp_expected(10, 10, 10, false), 95.0);
        assert_eq!(
            mob_xp_expected(10, 12, 10, false),
            mob_xp_expected(10, 10, 12, false)
        );
    }

    #[test]
    fn gray_levels() {
        assert_eq!(gray_level(5), 0);
        assert_eq!(gray_level(10), 4);
        assert_eq!(gray_level(39), 31);
        assert_eq!(gray_level(40), 31);
        assert_eq!(gray_level(59), 47);
        assert_eq!(gray_level(60), 48);
    }

    #[test]
    fn mob_xp_by_level_difference() {
        assert_eq!(mob_xp(10, 10, false), 95);
        assert_eq!(mob_xp(10, 12, false), 105);
        assert_eq!(mob_xp(10, 20, false), 114, "capped at +4 levels");
        assert_eq!(mob_xp(10, 10, true), 190);
        assert!(mob_xp(10, 8, false) < 95);
        assert_eq!(mob_xp(10, 4, false), 0, "gray");
    }

    #[test]
    fn group_split() {
        assert_eq!(group_share(100, 1, 10, 10), 100);
        assert_eq!(group_share(100, 2, 10, 20), 50);
        assert_eq!(group_share(100, 5, 10, 50), 28);
        // The wiki's example: levels 35 and 34 share 128 XP as 65 and 63.
        assert_eq!(group_share(128, 2, 35, 69), 65);
        assert_eq!(group_share(128, 2, 34, 69), 63);
    }
}

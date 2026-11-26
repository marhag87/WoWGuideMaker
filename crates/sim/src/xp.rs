//! XP rules. Classic Era values; all **(verify)** for Forever against the wiki and our logs.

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

/// Quest XP after the falloff for out-levelled quests: full while the player is at most 5
/// levels above the quest, then 80/60/40/20% for 6–9 levels above, and 10% beyond. Rounded
/// to a multiple of 5.
pub fn quest_xp(base: u32, player_level: u8, quest_level: u8) -> u32 {
    let above = i32::from(player_level) - i32::from(quest_level);
    let percent: u32 = match above {
        ..=5 => 100,
        6 => 80,
        7 => 60,
        8 => 40,
        9 => 20,
        _ => 10,
    };
    let xp = base * percent / 100;
    (xp + 2) / 5 * 5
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

/// Total group XP bonus: kill XP is multiplied by this, then split between members.
pub fn group_bonus(size: u8) -> f32 {
    match size {
        0..=2 => 1.0,
        3 => 1.166,
        4 => 1.3,
        _ => 1.4,
    }
}

/// Each member's share of one kill's XP.
pub fn group_share(xp: u32, size: u8) -> u32 {
    let size = size.max(1);
    (xp as f32 * group_bonus(size) / f32::from(size)).round() as u32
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
        assert_eq!(quest_xp(1000, 19, 10), 200);
        assert_eq!(quest_xp(1000, 30, 10), 100);
        assert_eq!(quest_xp(170, 20, 10), 15, "10% of 170, rounded to 5");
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
        assert_eq!(group_share(100, 1), 100);
        assert_eq!(group_share(100, 2), 50);
        assert_eq!(group_share(100, 5), 28);
    }
}

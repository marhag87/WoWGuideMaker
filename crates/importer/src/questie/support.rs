//! QuestieDB's Lua support files (`support/Forever/...`): quest XP, drop rates and zone ids.
//!
//! Callers read the files and pass the source text in; each reader takes the files it needs.

use std::collections::BTreeMap;

use ciborium::Value;

use crate::lua_literal;
use crate::lua_literal::LuaError;
use crate::questie::lua;

/// Quest XP at full value, by quest id.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct QuestXp {
    pub level: u8,
    pub xp: u32,
    /// `true` when measured in game by QuestieTrace (`xpDB-traces.lua`), `false` for the
    /// Classic table (`xpDB-classic.lua`).
    pub traced: bool,
}

/// Reads `QuestXP/xpDB-classic.lua` and `QuestXP/xpDB-traces.lua`. Traced values win.
pub fn quest_xp(classic: &str, traces: &str) -> Result<BTreeMap<u32, QuestXp>, LuaError> {
    let mut xp = BTreeMap::new();
    for (source, traced) in [(classic, false), (traces, true)] {
        for assignment in lua_literal::assignments(source)? {
            if assignment.target != "QuestXP.db" {
                continue;
            }
            match assignment.keys.as_slice() {
                // `QuestXP.db = { [id] = {level, xp}, ... }`
                [] => {
                    for (id, entry) in lua::pairs(&assignment.value) {
                        if let Some((id, value)) = xp_entry(&id, entry, traced) {
                            xp.insert(id, value);
                        }
                    }
                }
                // `QuestXP.db[id] = {level, xp}`
                [id] => {
                    if let Some((id, value)) = xp_entry(id, &assignment.value, traced) {
                        xp.insert(id, value);
                    }
                }
                _ => {}
            }
        }
    }
    Ok(xp)
}

fn xp_entry(id: &Value, entry: &Value, traced: bool) -> Option<(u32, QuestXp)> {
    Some((
        u32::try_from(lua::int(id)?).ok()?,
        QuestXp {
            level: u8::try_from(lua::int(lua::get(entry, 1)?)?).ok()?,
            xp: u32::try_from(lua::int(lua::get(entry, 2)?)?).ok()?,
            traced,
        },
    ))
}

/// Where a drop rate came from.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum DropOrigin {
    Wowhead,
    /// cmangos server database.
    Cmangos,
    /// A number set by hand in `itemDropCorrections.lua`.
    Correction,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct DropRate {
    /// Percent, 0–100, as Questie stores it.
    pub percent: f32,
    pub origin: DropOrigin,
}

/// Drop rates by item, then NPC.
pub type DropRates = BTreeMap<u32, BTreeMap<u32, DropRate>>;

/// Reads `DropTables/classicItemDrops.lua` and `DropTables/itemDropCorrections.lua`.
///
/// Priority: a numeric correction, then Wowhead, then cmangos. A correction that references a
/// database (`DropKeys.WOWHEAD`) only confirms that the pair drops, so it uses that database.
pub fn drop_rates(item_drops: &str, corrections: &str) -> Result<DropRates, LuaError> {
    let mut wowhead = DropRates::new();
    let mut cmangos = DropRates::new();
    for assignment in lua_literal::assignments(item_drops)? {
        let table = match assignment.target.as_str() {
            "QuestieClassicItemDrops.wowheadData" => (&mut wowhead, DropOrigin::Wowhead),
            "QuestieClassicItemDrops.cmangosData" => (&mut cmangos, DropOrigin::Cmangos),
            _ => continue,
        };
        let Some(text) = lua::text(&assignment.value) else {
            continue;
        };
        read_rates(&lua_literal::returned(&text)?, table.1, table.0);
    }

    let mut rates = cmangos;
    for (item, npcs) in wowhead {
        rates.entry(item).or_default().extend(npcs);
    }
    for assignment in lua_literal::assignments(corrections)? {
        if !assignment.target.starts_with("QuestieItemDropCorrections.") {
            continue;
        }
        let mut manual = DropRates::new();
        read_rates(&assignment.value, DropOrigin::Correction, &mut manual);
        for (item, npcs) in manual {
            rates.entry(item).or_default().extend(npcs);
        }
    }
    Ok(rates)
}

/// `{ [item] = { [npc] = percent } }`. Non-numeric values (database references) are skipped.
fn read_rates(value: &Value, origin: DropOrigin, into: &mut DropRates) {
    for (item, npcs) in lua::pairs(value) {
        let Some(item) = lua::int(&item).and_then(|id| u32::try_from(id).ok()) else {
            continue;
        };
        for (npc, percent) in lua::pairs(npcs) {
            let (Some(npc), Some(percent)) = (
                lua::int(&npc).and_then(|id| u32::try_from(id).ok()),
                lua::number(percent),
            ) else {
                continue;
            };
            into.entry(item).or_default().insert(
                npc,
                DropRate {
                    percent: percent as f32,
                    origin,
                },
            );
        }
    }
}

/// Reads `Zones/areaIdToUiMapId.lua`: Questie zone (AreaTable id) → UiMap id. The override
/// table wins.
pub fn area_to_ui_map(source: &str) -> Result<BTreeMap<u16, u32>, LuaError> {
    let mut base = BTreeMap::new();
    let mut overrides = BTreeMap::new();
    for assignment in lua_literal::assignments(source)? {
        let into = match assignment.target.as_str() {
            "ZoneDB.private.areaIdToUiMapId" => &mut base,
            "ZoneDB.private.areaIdToUiMapIdOverride" => &mut overrides,
            _ => continue,
        };
        let Some(text) = lua::text(&assignment.value) else {
            continue;
        };
        for (area, map) in lua::pairs(&lua_literal::returned(&text)?) {
            if let (Some(area), Some(map)) = (
                lua::int(&area).and_then(|id| u16::try_from(id).ok()),
                lua::int(map).and_then(|id| u32::try_from(id).ok()),
            ) {
                into.insert(area, map);
            }
        }
    }
    base.extend(overrides);
    Ok(base)
}

/// Reads `Zones/instanceIdToAreaId.lua`: instance map id → AreaTable id, for matching
/// OpenMap's dungeon entrances (by instance) to QuestieDB's dungeons (by area). The table names
/// most areas `ZoneDB.zoneIDs.NAME`; their numbers come from `src/corrections/enum/zones.lua`
/// (`constants.zoneIDs = { NAME = id, ... }`) and replace the names before reading.
pub fn instance_areas(instances: &str, zone_ids: &str) -> Result<BTreeMap<u16, u16>, LuaError> {
    let small = |value: &Value| lua::int(value).and_then(|id| u16::try_from(id).ok());
    let mut names = BTreeMap::new();
    for assignment in lua_literal::assignments(zone_ids)? {
        if assignment.target != "constants.zoneIDs" {
            continue;
        }
        for (name, id) in lua::pairs(&assignment.value) {
            if let (Some(name), Some(id)) = (lua::text(&name), small(id)) {
                names.insert(name.into_owned(), id);
            }
        }
    }
    const NAMED: &str = "ZoneDB.zoneIDs.";
    let mut source = String::with_capacity(instances.len());
    let mut rest = instances;
    while let Some(at) = rest.find(NAMED) {
        source.push_str(&rest[..at]);
        let after = &rest[at + NAMED.len()..];
        let end = after
            .find(|c: char| !(c.is_ascii_alphanumeric() || c == '_'))
            .unwrap_or(after.len());
        match names.get(&after[..end]) {
            Some(id) => source.push_str(&id.to_string()),
            None => source.push_str("nil"),
        }
        rest = &after[end..];
    }
    source.push_str(rest);
    let mut found = BTreeMap::new();
    for assignment in lua_literal::assignments(&source)? {
        if assignment.target != "ZoneDB.instanceIdToAreaId" {
            continue;
        }
        for (instance, area) in lua::pairs(&assignment.value) {
            if let (Some(instance), Some(area)) = (small(&instance), small(area)) {
                found.insert(instance, area);
            }
        }
    }
    Ok(found)
}

#[derive(Debug, Clone, PartialEq)]
pub struct Dungeon {
    /// AreaTable id of the dungeon.
    pub area: u16,
    pub name: String,
    /// Other area ids that belong to the dungeon (wings, sub-areas).
    pub alt_areas: Vec<u16>,
    pub parent_zone: u16,
    /// Entrances as `(zone, x, y)` in map percentages.
    pub entrances: Vec<(u16, f32, f32)>,
}

/// Reads `Zones/dungeons.lua`: `local dungeons = { [area] = {name, alt_areas, parent, entrances} }`.
pub fn dungeons(source: &str) -> Result<BTreeMap<u16, Dungeon>, LuaError> {
    let mut found = BTreeMap::new();
    for assignment in lua_literal::assignments(source)? {
        if assignment.target != "dungeons" {
            continue;
        }
        for (area, entry) in lua::pairs(&assignment.value) {
            let Some(area) = lua::int(&area).and_then(|id| u16::try_from(id).ok()) else {
                continue;
            };
            let small = |value: &Value| lua::int(value).and_then(|id| u16::try_from(id).ok());
            let entrances = lua::get(entry, 4)
                .map(lua::array)
                .unwrap_or_default()
                .into_iter()
                .flatten()
                .filter_map(|point| {
                    Some((
                        small(lua::get(point, 1)?)?,
                        lua::number(lua::get(point, 2)?)? as f32,
                        lua::number(lua::get(point, 3)?)? as f32,
                    ))
                })
                .collect();
            found.insert(
                area,
                Dungeon {
                    area,
                    name: lua::get(entry, 1)
                        .and_then(lua::text)
                        .map(|text| text.into_owned())
                        .unwrap_or_default(),
                    alt_areas: lua::get(entry, 2)
                        .map(lua::array)
                        .unwrap_or_default()
                        .into_iter()
                        .flatten()
                        .filter_map(small)
                        .collect(),
                    parent_zone: lua::get(entry, 3).and_then(small).unwrap_or_default(),
                    entrances,
                },
            );
        }
    }
    Ok(found)
}

#[cfg(test)]
mod tests {
    use testresult::TestResult;

    use super::*;

    #[test]
    fn reads_dungeons() -> TestResult {
        let source = r#"
            local isHorde = UnitFactionGroup("Player") == "Horde"
            local dungeons = {
                [209] = {"Shadowfang Keep",{10014,10015},130,{{130, 44.8, 67.8}}},
                [717] = {"The Stockade",nil,1519,{{1519, 52.41, 70.01}}},
            }
            ZoneDB.private.dungeons = dungeons
        "#;
        let found = dungeons(source)?;
        assert_eq!(found[&209].name, "Shadowfang Keep");
        assert_eq!(found[&209].alt_areas, vec![10014, 10015]);
        assert_eq!(found[&209].entrances, vec![(130, 44.8, 67.8)]);
        assert!(found[&717].alt_areas.is_empty());
        Ok(())
    }

    #[test]
    fn reads_instance_areas_by_their_zone_names() -> TestResult {
        let zones = r#"
            local _, LibQuestieDB = ...
            local constants = LibQuestieDB.Enum
            constants.zoneIDs = {
              WAILING_CAVERNS = 718,
              WAILING_CAVERNS_ENTRANCE = 6511,
              SHADOWFANG_KEEP = 209,
            }
        "#;
        let instances = r#"
            local ZoneDB = QuestieLoader:ImportModule("ZoneDB")
            ZoneDB.instanceIdToAreaId = {
                [33] = ZoneDB.zoneIDs.SHADOWFANG_KEEP,
                [43] = ZoneDB.zoneIDs.WAILING_CAVERNS,
                [44] = ZoneDB.zoneIDs.UNKNOWN_PLACE,
                [2959] = 16544, -- City of Dalaran
            }
        "#;
        let found = instance_areas(instances, zones)?;
        assert_eq!(found, BTreeMap::from([(33, 209), (43, 718), (2959, 16544)]));
        Ok(())
    }

    #[test]
    fn traced_xp_wins() -> TestResult {
        let classic = "QuestXP.db = { [2] = {30, 2450}, [5] = {20, 390} }";
        let traces = "QuestXP.db[5] = {20, 400}\nQuestXP.db[9] = {15, 1050}";
        let xp = quest_xp(classic, traces)?;
        assert_eq!(
            xp[&2],
            QuestXp {
                level: 30,
                xp: 2450,
                traced: false
            }
        );
        assert_eq!(
            xp[&5],
            QuestXp {
                level: 20,
                xp: 400,
                traced: true
            }
        );
        assert!(xp[&9].traced);
        Ok(())
    }

    #[test]
    fn drop_rate_priority() -> TestResult {
        let drops = "X = 1\n\
            QuestieClassicItemDrops.wowheadData = [[return { [750] = { [299] = 40.5 } }]]\n\
            QuestieClassicItemDrops.cmangosData = [[return { [750] = { [299] = 35, [69] = 20 } }]]";
        let corrections = "QuestieItemDropCorrections.Era = {\n\
            [750] = { [69] = 80.0, [299] = DropKeys.WOWHEAD },\n}";
        let rates = drop_rates(drops, corrections)?;
        let wolf_meat = &rates[&750];
        assert_eq!(
            wolf_meat[&299],
            DropRate {
                percent: 40.5,
                origin: DropOrigin::Wowhead
            }
        );
        assert_eq!(
            wolf_meat[&69],
            DropRate {
                percent: 80.0,
                origin: DropOrigin::Correction
            }
        );
        Ok(())
    }

    #[test]
    fn area_overrides_win() -> TestResult {
        let source = "ZoneDB.private.areaIdToUiMapIdOverride = [[return { [0] = 0, [12] = 99 }]]\n\
            ZoneDB.private.areaIdToUiMapId = [[return { [12] = 1429, [1] = 1426 }]]";
        let maps = area_to_ui_map(source)?;
        assert_eq!(maps[&12], 99);
        assert_eq!(maps[&1], 1426);
        Ok(())
    }
}

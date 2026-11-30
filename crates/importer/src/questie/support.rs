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

/// Reads `src/corrections/enum/zones.lua`: QuestieDB's names for areas
/// (`constants.zoneIDs = { NAME = id, ... }`).
pub fn zone_ids(source: &str) -> Result<BTreeMap<String, u16>, LuaError> {
    let mut names = BTreeMap::new();
    for assignment in lua_literal::assignments(source)? {
        if assignment.target != "constants.zoneIDs" {
            continue;
        }
        for (name, id) in lua::pairs(&assignment.value) {
            if let (Some(name), Some(id)) = (
                lua::text(&name),
                lua::int(id).and_then(|id| u16::try_from(id).ok()),
            ) {
                names.insert(name.into_owned(), id);
            }
        }
    }
    Ok(names)
}

/// Reads `Zones/instanceIdToAreaId.lua`: instance map id → AreaTable id, for matching
/// OpenMap's dungeon entrances (by instance) to QuestieDB's dungeons (by area). The table names
/// most areas `ZoneDB.zoneIDs.NAME`; their numbers come from [`zone_ids`] and replace the
/// names before reading.
pub fn instance_areas(
    instances: &str,
    names: &BTreeMap<String, u16>,
) -> Result<BTreeMap<u16, u16>, LuaError> {
    let small = |value: &Value| lua::int(value).and_then(|id| u16::try_from(id).ok());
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

/// The area QuestieDB names like a dungeon the group finder lists, for instances
/// `instanceIdToAreaId.lua` lacks (Forever's own: The Drowned City is `THE_DROWNED_CITY`). Names
/// match ignoring case, punctuation and a leading "The" ("Shaper's Terrace" is
/// `THE_SHAPERS_TERRACE`, "Krol'dok Stronghold" `KROLDOK_STRONGHOLD`, not the zone
/// `KROL_DOK_STRONGHOLD`). `None` unless exactly one area matches.
pub fn area_by_name(name: &str, names: &BTreeMap<String, u16>) -> Option<u16> {
    let wanted = name_key(name);
    let mut found = names
        .iter()
        .filter(|(other, _)| name_key(other) == wanted)
        .map(|(_, &id)| id);
    let area = found.next()?;
    found.all(|other| other == area).then_some(area)
}

/// A name in QuestieDB's form: words in capitals joined by `_`, apostrophes dropped, no leading
/// "THE".
fn name_key(name: &str) -> String {
    let mut key = String::with_capacity(name.len());
    for c in name.chars().filter(|&c| c != '\'') {
        if c.is_ascii_alphanumeric() {
            key.push(c.to_ascii_uppercase());
        } else if !key.is_empty() && !key.ends_with('_') {
            key.push('_');
        }
    }
    let key = key.trim_end_matches('_');
    key.strip_prefix("THE_").unwrap_or(key).to_owned()
}

/// Reads `Zones/subZoneToParentZone.lua`: sub-area → the area it is part of (Dire Maul's
/// Gordok Commons → Dire Maul). The override table wins.
pub fn sub_zones(source: &str) -> Result<BTreeMap<u16, u16>, LuaError> {
    let mut base = BTreeMap::new();
    let mut overrides = BTreeMap::new();
    for assignment in lua_literal::assignments(source)? {
        let into = match assignment.target.as_str() {
            "ZoneDB.private.subZoneToParentZone" => &mut base,
            "ZoneDB.private.subZoneToParentZoneOverride" => &mut overrides,
            _ => continue,
        };
        let Some(text) = lua::text(&assignment.value) else {
            continue;
        };
        for (area, parent) in lua::pairs(&lua_literal::returned(&text)?) {
            let small = |value: &Value| lua::int(value).and_then(|id| u16::try_from(id).ok());
            if let (Some(area), Some(parent)) = (small(&area), small(parent)) {
                into.insert(area, parent);
            }
        }
    }
    base.extend(overrides);
    Ok(base)
}

/// Folds the dungeons `dungeons.lua` lists that are part of another one it lists into that one,
/// as more of its areas: Dire Maul's six areas (each listed as a "Dire Maul" of its own) into
/// Dire Maul, Stratholme's Gauntlet into Stratholme. Returns the areas folded.
pub fn fold_sub_dungeons(
    dungeons: &mut BTreeMap<u16, Dungeon>,
    sub_zones: &BTreeMap<u16, u16>,
) -> Vec<u16> {
    let parts: Vec<(u16, u16)> = dungeons
        .keys()
        .filter_map(|&area| {
            let parent = *sub_zones.get(&area)?;
            (parent != area && dungeons.contains_key(&parent)).then_some((area, parent))
        })
        .collect();
    for &(area, parent) in &parts {
        let Some(part) = dungeons.remove(&area) else {
            continue;
        };
        let Some(whole) = dungeons.get_mut(&parent) else {
            continue;
        };
        for area in std::iter::once(area).chain(part.alt_areas) {
            if area != parent && !whole.alt_areas.contains(&area) {
                whole.alt_areas.push(area);
            }
        }
    }
    parts.into_iter().map(|(area, _)| area).collect()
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
        let found = instance_areas(instances, &zone_ids(zones)?)?;
        assert_eq!(found, BTreeMap::from([(33, 209), (43, 718), (2959, 16544)]));
        Ok(())
    }

    #[test]
    fn finds_an_area_by_the_group_finders_name() {
        let names = BTreeMap::from([
            ("THE_DROWNED_CITY".to_owned(), 16550),
            ("THE_SHAPERS_TERRACE".to_owned(), 16667),
            ("THE_SHAPERS_TERRACE_FOREVER".to_owned(), 16985),
            ("KROLDOK_STRONGHOLD".to_owned(), 16842),
            ("KROL_DOK_STRONGHOLD".to_owned(), 17780),
            ("BLACKMAW_HOLD".to_owned(), 16554),
            ("TWIN_A".to_owned(), 1),
            ("THE_TWIN_A".to_owned(), 2),
        ]);
        assert_eq!(area_by_name("The Drowned City", &names), Some(16550));
        assert_eq!(area_by_name("Shaper's Terrace", &names), Some(16667));
        assert_eq!(area_by_name("Krol'dok Stronghold", &names), Some(16842));
        assert_eq!(area_by_name("Blackmaw Hold", &names), Some(16554));
        // Two areas answer to it: none.
        assert_eq!(area_by_name("Twin A", &names), None);
        assert_eq!(area_by_name("Alcaz Prison", &names), None);
    }

    #[test]
    fn folds_a_dungeons_parts_into_it() -> TestResult {
        let source = r#"
            ZoneDB.private.subZoneToParentZoneOverride = [[return {
                [10001] = 2017, -- Stratholme - The Gauntlet
            }]]
            ZoneDB.private.subZoneToParentZone = [[return {
                [10022] = 2557, -- Dire Maul - Gordok Commons
                [10026] = 2557, -- Dire Maul - Warpwood Quarter
                [10001] = 85,
                [6454] = 85, -- Deathknell -> Tirisfal Glades
            }]]
        "#;
        let sub_zones = sub_zones(source)?;
        assert_eq!(sub_zones[&10001], 2017);
        let dungeon = |area: u16, name: &str| {
            (
                area,
                Dungeon {
                    area,
                    name: name.to_owned(),
                    alt_areas: Vec::new(),
                    parent_zone: 357,
                    entrances: Vec::new(),
                },
            )
        };
        let mut dungeons = BTreeMap::from([
            dungeon(2557, "Dire Maul"),
            dungeon(10022, "Dire Maul"),
            dungeon(10026, "Dire Maul"),
            dungeon(2017, "Stratholme"),
            dungeon(10001, "Stratholme"),
            dungeon(718, "Wailing Caverns"),
        ]);
        let folded = fold_sub_dungeons(&mut dungeons, &sub_zones);
        assert_eq!(folded, [10001, 10022, 10026]);
        assert_eq!(
            dungeons.keys().copied().collect::<Vec<_>>(),
            [718, 2017, 2557]
        );
        assert_eq!(dungeons[&2557].alt_areas, [10022, 10026]);
        assert_eq!(dungeons[&2017].alt_areas, [10001]);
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

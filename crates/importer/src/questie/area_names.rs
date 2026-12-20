//! Questie's names for areas (`Localization/lookups/lookupZones.lua` in the Questie addon), for
//! quests QuestieDB files under an area that only shares a dungeon's name: since QuestieDB
//! 1.1.15, Ruins of Lordaeron's are under Tirisfal Glades' Ruins of Lordaeron (area 153), the
//! ruins above Undercity, not under the dungeon (16611). The player: "Why are there no quests
//! for this dungeon anymore?"

use std::collections::BTreeMap;

use ciborium::Value;

use crate::lua_literal;
use crate::lua_literal::LuaError;
use crate::questie::lua;
use crate::questie::support::Dungeon;

/// Reads `l10n.zoneLookup = { [map] = { [area] = "name", ... }, ... }`: each area's name.
pub fn area_names(source: &str) -> Result<BTreeMap<u16, String>, LuaError> {
    let small = |value: &Value| lua::int(value).and_then(|id| u16::try_from(id).ok());
    let mut names = BTreeMap::new();
    for assignment in lua_literal::assignments(source)? {
        if assignment.target != "l10n.zoneLookup" || !assignment.keys.is_empty() {
            continue;
        }
        for (_, areas) in lua::pairs(&assignment.value) {
            for (area, name) in lua::pairs(areas) {
                if let (Some(area), Some(name)) = (small(&area), lua::text(name)) {
                    names.insert(area, name.into_owned());
                }
            }
        }
    }
    Ok(names)
}

/// The areas named exactly like a dungeon that aren't one of a dungeon's own areas, each with
/// that dungeon (by its area): Tirisfal Glades' Ruins of Lordaeron (153) with the dungeon
/// (16611), but also Timbermaw's area, which Forever names Blackmaw Hold (1216). The converter
/// keeps those where quests filed there are done inside the dungeon, and only for sorting quests
/// under it; what spawns there stays outside. An area named like more than one dungeon is left
/// out.
pub fn named_like_dungeons(
    names: &BTreeMap<u16, String>,
    dungeons: &BTreeMap<u16, Dungeon>,
) -> BTreeMap<u16, u16> {
    let own = |area: u16| {
        dungeons
            .values()
            .any(|dungeon| dungeon.area == area || dungeon.alt_areas.contains(&area))
    };
    names
        .iter()
        .filter(|(area, _)| !own(**area))
        .filter_map(|(&area, name)| {
            let mut named = dungeons.values().filter(|dungeon| dungeon.name == *name);
            let dungeon = named.next()?;
            named.next().is_none().then_some((area, dungeon.area))
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use testresult::TestResult;

    use super::*;

    fn dungeon(area: u16, name: &str, alt_areas: Vec<u16>) -> (u16, Dungeon) {
        (
            area,
            Dungeon {
                area,
                name: name.to_owned(),
                alt_areas,
                parent_zone: 0,
                entrances: Vec::new(),
            },
        )
    }

    #[test]
    fn reads_the_names_of_every_map() -> TestResult {
        let source = r#"
            local l10n = QuestieLoader:ImportModule("l10n")
            l10n.continentLookup = {
                [1] = "Eastern Kingdoms",
            }
            l10n.zoneLookup = {
                [0]={
                    [85]="Tirisfal Glades",
                    [153]="Ruins of Lordaeron",
                },
                [2999]={
                    [16611]="Ruins of Lordaeron",
                },
            }
            local maelstromZones = {}
            if Expansions.Current >= Expansions.Cata then
                maelstromZones = {[5034] = "Uldum"}
            end
            l10n.zoneCategoryLookup = {
                [13] = {
                    [-22] = "Seasonal",
                },
            }
        "#;
        let names = area_names(source)?;
        assert_eq!(names.len(), 3);
        assert_eq!(names[&153], "Ruins of Lordaeron");
        assert_eq!(names[&16611], "Ruins of Lordaeron");
        assert_eq!(names[&85], "Tirisfal Glades");
        Ok(())
    }

    #[test]
    fn an_area_named_like_one_dungeon_is_that_dungeons() {
        let names: BTreeMap<u16, String> = [
            (85, "Tirisfal Glades"),
            (153, "Ruins of Lordaeron"),
            (16611, "Ruins of Lordaeron"),
            (10014, "Shadowfang Keep"),
            (500, "Twin Halls"),
            (40, "Westfall"),
        ]
        .into_iter()
        .map(|(area, name)| (area, name.to_owned()))
        .collect();
        let dungeons: BTreeMap<u16, Dungeon> = [
            dungeon(16611, "Ruins of Lordaeron", Vec::new()),
            dungeon(209, "Shadowfang Keep", vec![10014]),
            dungeon(600, "Twin Halls", Vec::new()),
            dungeon(601, "Twin Halls", Vec::new()),
        ]
        .into_iter()
        .collect();
        // Shadowfang Keep's 10014 is its own; Twin Halls is two dungeons' name.
        assert_eq!(
            named_like_dungeons(&names, &dungeons),
            BTreeMap::from([(153, 16611)])
        );
    }
}

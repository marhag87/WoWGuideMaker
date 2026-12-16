//! Checks against a real QuestieDB (Forever) build. Ignored by default; run them with
//! `QUESTIEDB_TOC` pointing at `QuestieDB_Forever.toc`, a full path (tests run from this crate's
//! folder):
//!
//! ```text
//! QUESTIEDB_TOC="$PWD/cache/questie/QuestieDB/QuestieDB_Forever.toc" cargo test -p importer -- --ignored
//! ```

use std::fs::read_to_string;

use importer::questie::QuestieDb;
use importer::questie::RawQuestieDb;
use importer::questie::support;
use testresult::TestResult;

fn toc() -> TestResult<String> {
    Ok(std::env::var("QUESTIEDB_TOC")
        .map_err(|_| "set QUESTIEDB_TOC to QuestieDB_Forever.toc (see CLAUDE.md)")?)
}

fn load() -> TestResult<QuestieDb> {
    let raw = RawQuestieDb::from_toc(&read_to_string(toc()?)?)?;
    assert_eq!(raw.flavor.as_deref(), Some("Forever"));
    Ok(QuestieDb::from_raw(&raw))
}

#[test]
#[ignore = "needs QUESTIEDB_TOC (a local QuestieDB); run with --ignored"]
fn decodes_real_questie_db() -> TestResult {
    let db = load()?;
    assert!(db.quests.len() > 5_000, "{} quests", db.quests.len());
    assert!(db.npcs.len() > 10_000, "{} npcs", db.npcs.len());

    // Stable Classic quests, unlikely to change between builds.
    let quest = db.quests.get(&7).ok_or("quest 7")?;
    assert_eq!(quest.name, "Kobold Camp Cleanup");
    assert_eq!(quest.objectives.creatures[0].id, 6);

    let wolf = db.npcs.get(&299).ok_or("npc 299")?;
    assert_eq!(wolf.name, "Young Wolf");
    assert!(!wolf.spawns.is_empty());
    Ok(())
}

#[test]
#[ignore = "needs QUESTIEDB_TOC (a local QuestieDB); run with --ignored"]
fn reads_real_support_files() -> TestResult {
    let path = toc()?;
    let support = std::path::Path::new(&path)
        .parent()
        .ok_or("toc has a folder")?
        .join("support/Forever");
    let read = |file: &str| read_to_string(support.join(file));

    let xp = support::quest_xp(
        &read("QuestXP/xpDB-classic.lua")?,
        &read("QuestXP/xpDB-traces.lua")?,
    )?;
    assert!(xp.len() > 3_000, "{} quest xp entries", xp.len());
    assert!(xp.values().any(|entry| entry.traced));

    let drops = support::drop_rates(
        &read("DropTables/classicItemDrops.lua")?,
        &read("DropTables/itemDropCorrections.lua")?,
    )?;
    // Tough Wolf Meat from Young Wolf.
    let rate = drops
        .get(&750)
        .and_then(|npcs| npcs.get(&299))
        .ok_or("wolf meat")?;
    assert!(rate.percent > 0.0 && rate.percent <= 100.0);

    let maps = support::area_to_ui_map(&read("Zones/areaIdToUiMapId.lua")?)?;
    assert_eq!(maps.get(&12), Some(&1429), "Elwynn Forest");
    eprintln!(
        "quest xp: {}, drop items: {}, zones: {}",
        xp.len(),
        drops.len(),
        maps.len()
    );
    Ok(())
}

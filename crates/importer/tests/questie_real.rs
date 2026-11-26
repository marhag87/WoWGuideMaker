//! Checks against a real QuestieDB (Forever) build. Skipped unless `QUESTIEDB_TOC` points at
//! `QuestieDB_Forever.toc`:
//!
//! ```text
//! QUESTIEDB_TOC=".../Interface/AddOns/QuestieDB/QuestieDB_Forever.toc" cargo test -p importer
//! ```

use std::fs::read_to_string;

use importer::questie::QuestieDb;
use importer::questie::RawQuestieDb;
use importer::questie::support;
use testresult::TestResult;

fn load() -> TestResult<Option<QuestieDb>> {
    let Ok(path) = std::env::var("QUESTIEDB_TOC") else {
        eprintln!("QUESTIEDB_TOC not set, skipping");
        return Ok(None);
    };
    let raw = RawQuestieDb::from_toc(&read_to_string(path)?)?;
    assert_eq!(raw.flavor.as_deref(), Some("Forever"));
    Ok(Some(QuestieDb::from_raw(&raw)))
}

#[test]
fn decodes_real_questie_db() -> TestResult {
    let Some(db) = load()? else {
        return Ok(());
    };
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
fn reads_real_support_files() -> TestResult {
    let Ok(path) = std::env::var("QUESTIEDB_TOC") else {
        return Ok(());
    };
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

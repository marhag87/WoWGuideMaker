//! `wgm questie ...`: inspecting QuestieDB data.

use std::error::Error;
use std::fs::read_to_string;
use std::path::PathBuf;

use clap::Subcommand;
use importer::questie::EntityKind;
use importer::questie::QuestieDb;
use importer::questie::RawQuestieDb;
use importer::questie::TocMetadata;
use importer::questie::counts;
use importer::questie::lua;

#[derive(Debug, Subcommand)]
pub enum QuestieCommand {
    /// Decode the TOC and print raw rows, for inspecting the data format.
    Inspect {
        /// Path to `QuestieDB_Forever.toc` (by default the release bundle's in `cache/questie`).
        #[arg(long, default_value = "cache/questie/QuestieDB/QuestieDB_Forever.toc")]
        toc: PathBuf,
        /// Entity table to print from.
        #[arg(long, value_enum, default_value = "quest")]
        kind: Kind,
        /// Ids to print. Prints table sizes only when empty.
        ids: Vec<u32>,
    },
    /// Decode the TOC into typed records and print coverage statistics.
    Stats {
        #[arg(long, default_value = "cache/questie/QuestieDB/QuestieDB_Forever.toc")]
        toc: PathBuf,
    },
    /// Decode single metadata keys (without the `X-` prefix) as CBOR and print them.
    Key {
        #[arg(long, default_value = "cache/questie/QuestieDB/QuestieDB_Forever.toc")]
        toc: PathBuf,
        /// The values are zlib-compressed (like `Quest-IDS`).
        #[arg(long)]
        compressed: bool,
        keys: Vec<String>,
    },
}

#[derive(Debug, Clone, Copy, clap::ValueEnum)]
pub enum Kind {
    Quest,
    Npc,
    Object,
    Item,
}

impl From<Kind> for EntityKind {
    fn from(kind: Kind) -> Self {
        match kind {
            Kind::Quest => EntityKind::Quest,
            Kind::Npc => EntityKind::Npc,
            Kind::Object => EntityKind::Object,
            Kind::Item => EntityKind::Item,
        }
    }
}

pub fn run(command: QuestieCommand) -> Result<(), Box<dyn Error>> {
    match command {
        QuestieCommand::Inspect { toc, kind, ids } => {
            let db = RawQuestieDb::from_toc(&read_to_string(toc)?)?;
            for (kind, rows) in &db.tables {
                println!("{kind:?}: {} rows", rows.len());
            }
            for id in ids {
                match db.row(kind.into(), id) {
                    Some(row) => {
                        println!("{kind:?} {id}:");
                        for (index, value) in &row.fields {
                            println!("  [{index}] = {}", lua::render(value));
                        }
                    }
                    None => println!("{kind:?} {id}: not found"),
                }
            }
        }
        QuestieCommand::Stats { toc } => {
            let raw = RawQuestieDb::from_toc(&read_to_string(toc)?)?;
            print_stats(&QuestieDb::from_raw(&raw));
        }
        QuestieCommand::Key {
            toc,
            compressed,
            keys,
        } => {
            let meta = TocMetadata::parse(&read_to_string(toc)?);
            for key in keys {
                let value = if compressed {
                    meta.compressed_cbor(&key)?
                } else {
                    meta.cbor(&key)?
                };
                match value {
                    Some(value) => println!("{key}: {}", lua::render(&value)),
                    None => println!("{key}: missing"),
                }
            }
        }
    }
    Ok(())
}

fn print_stats(db: &QuestieDb) {
    let quests = || db.quests.values();
    println!(
        "quests: {} (repeatable {}, no start {}, no end {}, explore {}, id >= 90000: {})",
        db.quests.len(),
        quests().filter(|q| q.is_repeatable()).count(),
        quests().filter(|q| q.started_by.is_empty()).count(),
        quests().filter(|q| q.finished_by.is_empty()).count(),
        quests().filter(|q| q.trigger_end.is_some()).count(),
        quests().filter(|q| q.id >= 90_000).count(),
    );

    let npc_name = |id: &u32| db.npcs.get(id).map(|npc| npc.name.clone());
    let mut targets = 0;
    let mut by_name = 0;
    let mut by_only_number = 0;
    let mut risky = 0;
    let mut examples = Vec::new();
    for quest in quests() {
        let objectives = &quest.objectives;
        let names: Vec<String> = objectives
            .creatures
            .iter()
            .map(|target| npc_name(&target.id))
            .chain(
                objectives
                    .items
                    .iter()
                    .map(|target| db.items.get(&target.id).map(|item| item.name.clone())),
            )
            .chain(
                objectives
                    .objects
                    .iter()
                    .map(|target| db.objects.get(&target.id).map(|object| object.name.clone())),
            )
            .chain(
                objectives
                    .kill_credit
                    .iter()
                    .map(|credit| npc_name(&credit.base_npc)),
            )
            .map(Option::unwrap_or_default)
            .collect();
        let single = names.len() == 1;
        let has_digits = quest
            .objectives_text
            .iter()
            .any(|line| line.chars().any(|c| c.is_ascii_digit()));
        let siblings: Vec<&str> = names.iter().map(String::as_str).collect();
        for name in &names {
            targets += 1;
            if counts::count_for(&quest.objectives_text, name, &siblings).is_some() {
                by_name += 1;
            } else if single && counts::only_number(&quest.objectives_text).is_some() {
                by_only_number += 1;
            } else if has_digits {
                risky += 1;
                if examples.len() < 12 {
                    examples.push(format!(
                        "  {} {:?} / {name:?}: {:?}",
                        quest.id, quest.name, quest.objectives_text
                    ));
                }
            }
        }
    }
    println!(
        "objective targets: {targets}, count from name {by_name}, from single number \
         {by_only_number}, no numbers (count 1) {}, numbers but no match {risky}",
        targets - by_name - by_only_number - risky
    );
    for example in examples {
        println!("{example}");
    }

    let mut zones: Vec<u16> = db
        .npcs
        .values()
        .flat_map(|npc| npc.spawns.keys().copied())
        .collect();
    zones.sort_unstable();
    zones.dedup();
    println!(
        "npcs: {} ({} with spawns), objects: {} ({} with spawns), items: {}, spawn zones: {}",
        db.npcs.len(),
        db.npcs
            .values()
            .filter(|npc| !npc.spawns.is_empty())
            .count(),
        db.objects.len(),
        db.objects
            .values()
            .filter(|object| !object.spawns.is_empty())
            .count(),
        db.items.len(),
        zones.len()
    );
}

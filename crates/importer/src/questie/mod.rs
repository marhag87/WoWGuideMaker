//! QuestieDB (Forever) import. See `docs/data-sources.md`.

pub mod area_names;
pub mod blacklist;
pub mod counts;
pub mod records;
pub mod starting_standings;
pub mod store;
pub mod support;
pub mod timer;
pub mod toc;

use std::collections::BTreeMap;

pub use exchange::lua;
pub use records::QuestieDb;
pub use store::EntityKind;
pub use store::RawRow;
pub use toc::TocMetadata;

#[derive(Debug, thiserror::Error)]
pub enum QuestieError {
    #[error("metadata key {0} is missing")]
    MissingKey(String),
    #[error("metadata key {key} is missing chunk {part}")]
    MissingChunk { key: String, part: usize },
    #[error("metadata key {key} is not valid base64")]
    Base64 {
        key: String,
        source: base64::DecodeError,
    },
    #[error("metadata key {key} could not be decompressed")]
    Decompress { key: String, source: std::io::Error },
    #[error("metadata key {key} is not valid CBOR: {message}")]
    Cbor { key: String, message: String },
    #[error("metadata key {key} has an unexpected shape, expected {expected}")]
    Shape { key: String, expected: &'static str },
}

/// All raw rows of one QuestieDB build.
#[derive(Debug, Default)]
pub struct RawQuestieDb {
    pub flavor: Option<String>,
    /// The addon version (`## Version:`).
    pub version: Option<String>,
    pub tables: BTreeMap<EntityKind, BTreeMap<u32, RawRow>>,
}

impl RawQuestieDb {
    /// Decode every entity from the text of `QuestieDB_Forever.toc`.
    pub fn from_toc(text: &str) -> Result<Self, QuestieError> {
        let meta = TocMetadata::parse(text);
        let mut db = RawQuestieDb {
            flavor: meta.get("Flavor")?,
            version: text
                .lines()
                .find_map(|line| line.strip_prefix("## Version:"))
                .map(|version| version.trim().to_owned()),
            tables: BTreeMap::new(),
        };
        for kind in EntityKind::ALL {
            let mut rows = BTreeMap::new();
            for id in store::read_ids(&meta, kind)? {
                if let Some(row) = store::read_row(&meta, kind, id)? {
                    rows.insert(id, row);
                }
            }
            tracing::info!(?kind, rows = rows.len(), "decoded QuestieDB table");
            db.tables.insert(kind, rows);
        }
        Ok(db)
    }

    pub fn rows(&self, kind: EntityKind) -> impl Iterator<Item = &RawRow> {
        self.tables
            .get(&kind)
            .into_iter()
            .flat_map(BTreeMap::values)
    }

    pub fn row(&self, kind: EntityKind, id: u32) -> Option<&RawRow> {
        self.tables.get(&kind)?.get(&id)
    }
}

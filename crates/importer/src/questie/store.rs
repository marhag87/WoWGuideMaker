//! Raw entity rows from the TOC store, before interpreting field meanings.

use std::collections::BTreeMap;

use ciborium::Value;

use crate::questie::QuestieError;
use crate::questie::lua;
use crate::questie::toc::TocMetadata;

/// The entity tables QuestieDB stores.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum EntityKind {
    Quest,
    Npc,
    Object,
    Item,
}

impl EntityKind {
    pub const ALL: [EntityKind; 4] = [
        EntityKind::Quest,
        EntityKind::Npc,
        EntityKind::Object,
        EntityKind::Item,
    ];

    pub const fn prefix(self) -> &'static str {
        match self {
            EntityKind::Quest => "Quest-",
            EntityKind::Npc => "Npc-",
            EntityKind::Object => "Object-",
            EntityKind::Item => "Item-",
        }
    }

    /// Number of fields, from QuestieDB's `src/meta/<entity>Meta.lua`.
    pub const fn field_count(self) -> u8 {
        match self {
            EntityKind::Quest => 36,
            EntityKind::Npc => 15,
            EntityKind::Object => 7,
            EntityKind::Item => 16,
        }
    }
}

/// One entity with its fields by QuestieDB field index (1-based). Missing fields are absent.
#[derive(Debug, Clone, PartialEq)]
pub struct RawRow {
    pub id: u32,
    pub fields: BTreeMap<u8, Value>,
}

impl RawRow {
    pub fn field(&self, index: u8) -> Option<&Value> {
        self.fields.get(&index)
    }
}

pub fn read_ids(meta: &TocMetadata, kind: EntityKind) -> Result<Vec<u32>, QuestieError> {
    let key = format!("{}IDS", kind.prefix());
    let value = meta
        .compressed_cbor(&key)?
        .ok_or_else(|| QuestieError::MissingKey(key.clone()))?;
    lua::array(&value)
        .into_iter()
        .flatten()
        .map(|id| {
            lua::int(id)
                .and_then(|id| u32::try_from(id).ok())
                .ok_or_else(|| QuestieError::Shape {
                    key: key.clone(),
                    expected: "list of ids",
                })
        })
        .collect()
}

pub fn read_row(
    meta: &TocMetadata,
    kind: EntityKind,
    id: u32,
) -> Result<Option<RawRow>, QuestieError> {
    let base = format!("{}{id}", kind.prefix());
    let scalar_key = format!("{base}-S");
    let Some(scalar) = meta.cbor(&scalar_key)? else {
        return Ok(None);
    };
    let mut fields = BTreeMap::new();
    let mut presence = 0_u64;
    for (key, value) in lua::pairs(&scalar) {
        match key {
            _ if lua::is_key(&key, "p") => {
                presence = lua::int(value)
                    .and_then(|mask| u64::try_from(mask).ok())
                    .ok_or_else(|| QuestieError::Shape {
                        key: scalar_key.clone(),
                        expected: "integer presence mask",
                    })?;
            }
            _ => {
                let index = lua::int(&key)
                    .and_then(|index| u8::try_from(index).ok())
                    .ok_or_else(|| QuestieError::Shape {
                        key: scalar_key.clone(),
                        expected: "field index keys",
                    })?;
                fields.insert(index, value.clone());
            }
        }
    }
    for index in 1..=kind.field_count() {
        if presence & (1 << (index - 1)) != 0
            && let Some(value) = meta.cbor(&format!("{base}-{index}"))?
        {
            fields.insert(index, value);
        }
    }
    Ok(Some(RawRow { id, fields }))
}

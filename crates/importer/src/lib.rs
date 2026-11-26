//! Data pipeline: QuestieDB, support data and in-game dumps → `model::Dataset`.
//!
//! Native only; this crate does file I/O through its callers (the CLI reads files and hands
//! the text in). See `docs/data-sources.md`.

pub mod convert;
pub mod dump;
pub mod lua_literal;
pub mod openmap;
pub mod pipeline;
pub mod questie;
pub mod snapshot;

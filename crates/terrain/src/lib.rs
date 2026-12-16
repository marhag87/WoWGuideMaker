//! Reads the game client's own map data: terrain heights, holes and water.
//!
//! Native only (file I/O). The client's data never leaves the machine that reads it; what we
//! build from it ships inside the dataset. See `docs/pathfinding.md`.
//!
//! - [`casc`]: the local CASC storage (Battle.net install), read by FileDataID or path.
//! - [`wdt`]: a continent's tile list.
//! - [`adt`]: one tile's heights, holes and liquids (`MH2O`).
//! - [`coords`]: tiles, chunks and world coordinates (`x` north, `y` west, in yards).
//! - [`grid`]: the walk grid (~1-yard cells) and how characters move between cells.
//! - [`doors`]: locked doors the map data doesn't show, walled off in the walk grid.
//! - [`path`]: fastest paths over the grid.

pub mod adt;
pub mod blocking;
pub mod borders;
mod bytes;
pub mod casc;
mod chunks;
pub mod coords;
pub mod doors;
pub mod grid;
pub mod models;
pub mod navgraph;
pub mod objects;
pub mod path;
pub mod voxel;
pub mod wdt;

use std::path::PathBuf;

/// Errors from reading the client's storage or decoding its files.
#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("{path}: {source}")]
    Io {
        path: PathBuf,
        #[source]
        source: std::io::Error,
    },
    #[error("{what}: {message}")]
    Format { what: &'static str, message: String },
    #[error("product {0:?} is not in .build.info")]
    UnknownProduct(String),
    #[error("content key {0} is not in the encoding table")]
    UnknownContentKey(String),
    #[error("encoding key {0} is not in the local storage (not downloaded?)")]
    NotLocal(String),
    #[error("FileDataID {0} is not in the root manifest")]
    UnknownFile(u32),
    #[error("file {0:?} is not in the root manifest")]
    UnknownPath(String),
    #[error("BLTE block mode {0:?} is not supported (encrypted or unknown)")]
    UnsupportedBlock(char),
}

pub type Result<T> = std::result::Result<T, Error>;

pub(crate) fn format_error(what: &'static str, message: impl Into<String>) -> Error {
    Error::Format {
        what,
        message: message.into(),
    }
}

//! What passes between the game and the app, in both directions: guide strings for the
//! WoWGuideMaker addon, character strings from it, and the addon's snapshot tables (the same
//! shape in its SavedVariables, read by the importer); and testers' reports from the web app
//! ([`report`]). Lua tables arrive as CBOR values; see
//! [`lua`].
//!
//! Pure: no I/O, and it builds for `wasm32-unknown-unknown`, so the web app reads character
//! strings without the importer.

pub mod codec;
pub mod lua;
pub mod report;
pub mod snapshot;

pub use codec::GUIDE_PREFIX;
pub use codec::SNAPSHOT_PREFIX;
pub use codec::decode_game_string;
pub use codec::encode_game_string;

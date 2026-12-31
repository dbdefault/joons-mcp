//! JOONS 3.0 - JOONS Files 261230
//!
//! External CLI programs provide search, comparison and other tools.
//! Local writes and exclusive renames use filesystem APIs. No resident index, no
//! sorting, filtering or judging of results. Obsidian vault
//! search, wiki digest and format conversion belong to
//! joons-obsidian, not here.

mod append_lock;
pub mod mcp;
pub mod programs;
mod rename;
pub mod tools;
pub mod transfer;

pub const PRODUCT: &str = "JOONS 3.0";
pub const MODULE: &str = "JOONS Files 261230";
pub const REVISION: &str = "261230";
pub const SCHEMA_VERSION: u32 = 1;
pub const BUILD_COMMIT: &str = env!("JOONS_BUILD_COMMIT");

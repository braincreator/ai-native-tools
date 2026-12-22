//! The commands the `reel` binary and the `reel-mcp` server share: one
//! implementation of loading, validating, planning and writing, so the CLI
//! and the MCP tools cannot drift. The `mcp` feature adds the MCP adapter
//! (`reel-mcp`) over the same functions.

pub mod agent_card;
pub mod cache;
pub mod commands;
pub mod sha256;
pub mod video;

#[cfg(feature = "mcp")]
pub mod mcp;

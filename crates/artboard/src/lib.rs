//! The commands the `artboard` binary runs, and the functions the MCP
//! server binds to: one implementation of loading, laying out, checking and
//! writing, so the CLI and any other caller cannot drift. This is the one
//! layer with input and output: files are read here and written here.

pub mod agent_card;
pub mod commands;

#[cfg(feature = "mcp")]
pub mod mcp;

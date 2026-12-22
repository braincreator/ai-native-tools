//! Shared contract for tools that are driven by AI agents.
//!
//! Every crate in this workspace exposes a library, a CLI and an MCP server,
//! and behaves the same in all three. This crate holds the rules they share:
//! the JSON output envelope ([`Envelope`]), the exit codes ([`Exit`]), errors
//! that tell the agent how to fix the problem ([`ContractError`]), and the
//! test kit that checks a tool keeps the rules ([`conformance`]).
//!
//! Benchmark results are written in one shared shape ([`BenchmarkRun`]), so a
//! number quoted in a README or a video can be traced to how it was measured.

pub mod benchmark;
pub mod cli;
pub mod conformance;
pub mod envelope;
pub mod error;
pub mod exit;
pub mod schema;
#[cfg(feature = "toml")]
pub mod toml_error;

pub use benchmark::{BenchmarkRun, Contender, ContenderResults, Measurement, Role};
pub use cli::run;
pub use envelope::{Envelope, SCHEMA_VERSION, Timings};
pub use error::{ContractError, ContractResult, ErrorList, Location};
pub use exit::Exit;

//! lh-cli — Lighthouse CLI library (L08): subcommand dispatch, 302-check native selftest,
//! audits, status/init/diagnose. Depends only on `lh-core` and `serde_json`.

pub mod audit_intent_purity;
pub mod audit_no_node;
pub mod cli;
pub mod deploy;
pub mod diagnose;
pub mod init;
pub mod package;
pub mod selftest;
pub mod sha256;
pub mod status;

/// Single-source alias of `lh_core::PLUGIN_VERSION` (same value as `lh_mcp::SERVER_VERSION`
/// and the packaged `kimi.plugin.json` `version`, currently 3.0).
pub const PLUGIN_VERSION: &str = lh_core::PLUGIN_VERSION;

/// Re-export for downstream tests (`lh-tool`) so the binary crate keeps its two declared
/// dependencies (`lh-cli` + `lh-hook`) without adding serde_json to its manifest.
pub use serde_json;

pub use cli::{USAGE, run};

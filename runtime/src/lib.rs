//! FORGE runtime (§3) — engine, tools, sandbox, sessions, doctor.
//!
//! Module map:
//! - `config`   env/flags (port, workspace, data dir, ui dir)
//! - `state`    shared app state, sessions, diagnostics ring
//! - `http`     small loopback HTTP client used by the `forge` CLI
//! - `routes`   sessions · events(SSE) · models · checkpoints · diagnostics · health · doctor · cost
//! - `engine`   turn loop, session.jsonl, permissions, model providers, compaction
//! - `tools`    dispatch + the 14 tools, fs_tx, sandbox, bash
//! - `doctor`   §9 checks
//! - `diagnostics` ring buffer + dumps

pub mod client;
pub mod config;
pub mod diagnostics;
pub mod doctor;
pub mod engine;
pub mod http;
pub mod routes;
pub mod state;
pub mod tools;

pub use state::AppState;

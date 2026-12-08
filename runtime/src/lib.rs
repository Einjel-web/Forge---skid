//! FORGE runtime (§3) — engine, tools, sandbox, sessions, doctor.
//!
//! Module map:
//! - `config`   env/flags (ports, workspace, data dir, bridge command)
//! - `state`    shared app state, bridge guardian status, diagnostics ring
//! - `http`     dependency-free HTTP/SSE client to the bridge on 127.0.0.1
//! - `routes`   sessions · events(SSE) · models · checkpoints · diagnostics · health · doctor · cost
//! - `engine`   turn loop, session.jsonl, permissions, provider, compaction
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

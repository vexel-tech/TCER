//! TCER Core — Token-to-Code Efficiency Ratio unified telemetry engine.
//!
//! Shared pure-Rust core powering the Tauri v2 desktop workbench (`tcer-desktop`),
//! closed-loop/coverage/differential audit CLI (`tcer-audit`), and Axum team server
//! (`tcer-server`).

pub mod analyze;
pub mod audit;
pub mod cache;
pub mod coverage;
pub mod cross_source;
pub mod format;
pub mod loc;
pub mod metric_defs;
pub mod metrics;
pub mod models;
pub mod parse_util;
pub mod paths;
pub mod pricing;
pub mod readers;
pub mod user_input;

pub const VERSION: &str = env!("CARGO_PKG_VERSION");

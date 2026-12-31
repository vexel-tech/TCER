//! TCER Core — Token-to-Code Efficiency Ratio unified telemetry engine.
//!
//! Shared pure-Rust core powering the Tauri v2 desktop workbench (`tcer-desktop`),
//! closed-loop/coverage/differential audit CLI (`tcer-audit`), and Axum team server
//! (`tcer-server`).
#![recursion_limit = "512"]

pub mod analyze;
pub mod app_dirs;
pub mod artifacts;
pub mod audit;
pub mod cache;
pub mod coverage;
pub mod cross_source;
pub mod delete;
pub mod export;
pub mod format;
pub mod hidden_store;
pub mod html_report;
pub mod insights;
pub mod llm_client;
pub mod llm_prompts;
pub mod loc;
pub mod metric_defs;
pub mod metrics;
pub mod models;
pub mod parse_util;
pub mod paths;
pub mod prefs;
pub mod pricing;
pub mod readers;
pub mod state_db;
pub mod termbase;
pub mod tool_summary;
pub mod transcript;
pub mod transcript_sources;
pub mod typesafe_client;
pub mod updater;
pub mod upload_client;
pub mod user_input;
pub mod weekly;

pub const VERSION: &str = env!("CARGO_PKG_VERSION");

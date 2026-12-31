//! TCER-level session hiding store (backed by `hidden_sessions` table in `~/.tcer/tcer.db`).
//!
//! Used strictly for event-sourced projections that cannot be physically deleted without
//! corrupting upstream projections (currently T3 Code orchestration threads). Never used
//! for native harnesses that either support official CLI / physical deletion or are
//! explicitly reported as unsupported (e.g., Antigravity Desktop App / IDE).

use std::collections::HashSet;
use std::path::PathBuf;

use serde::{Deserialize, Serialize};

use crate::state_db;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct HiddenEntry {
    pub source: String,
    pub key: String,
    #[serde(default)]
    pub project: String,
    #[serde(default)]
    pub title: String,
    #[serde(default)]
    pub hidden_at: i64,
}

pub fn store_path() -> PathBuf {
    state_db::db_path()
}

fn now_ms() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
}

/// Records a hidden session entry (idempotent; refreshes `hidden_at` on duplicate).
pub fn hide_session(source: &str, key: &str, project: &str, title: &str) {
    if source.is_empty() || key.is_empty() {
        return;
    }
    let _ = state_db::upsert_hidden_session(source, key, project, title, now_ms());
}

/// Removes a hidden session entry; returns `true` if an entry was found and removed.
pub fn unhide_session(source: &str, key: &str) -> bool {
    state_db::delete_hidden_session(source, key).unwrap_or(false)
}

pub fn is_hidden(source: &str, key: &str) -> bool {
    hidden_keys(source).contains(key)
}

/// Returns all hidden session keys for `source` (consumed by `analyze` `exclude_keys` & UI).
pub fn hidden_keys(source: &str) -> HashSet<String> {
    all_entries()
        .into_iter()
        .filter(|e| e.source == source && !e.key.is_empty())
        .map(|e| e.key)
        .collect()
}

/// Returns all hidden entries sorted by `hidden_at` descending.
pub fn all_entries() -> Vec<HiddenEntry> {
    state_db::load_hidden_sessions()
        .into_iter()
        .filter(|(_, key, _, _, _)| !key.is_empty())
        .map(|(source, key, project, title, hidden_at)| HiddenEntry {
            source,
            key,
            project,
            title,
            hidden_at,
        })
        .collect()
}

pub fn sources_with_hidden() -> HashSet<String> {
    all_entries()
        .into_iter()
        .filter(|e| !e.source.is_empty())
        .map(|e| e.source)
        .collect()
}

//! TCER-level session hiding store (`tcer_hidden.json`).
//!
//! Used strictly for event-sourced projections that cannot be physically deleted without
//! corrupting upstream projections (currently T3 Code orchestration threads). Never used
//! for native harnesses that either support official CLI / physical deletion or are
//! explicitly reported as unsupported (e.g., Antigravity Desktop App / IDE).

use std::collections::HashSet;
use std::fs;
use std::path::PathBuf;

use serde::{Deserialize, Serialize};

use crate::app_dirs::{atomic_write, prefs_dir};

const STORE_VERSION: i64 = 1;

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

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
struct HiddenStoreFile {
    #[serde(default)]
    version: i64,
    #[serde(default)]
    sessions: Vec<HiddenEntry>,
}

pub fn store_path() -> PathBuf {
    prefs_dir().join("tcer_hidden.json")
}

fn load_store() -> HiddenStoreFile {
    let Ok(raw) = fs::read_to_string(store_path()) else {
        return HiddenStoreFile::default();
    };
    serde_json::from_str::<HiddenStoreFile>(&raw).unwrap_or_default()
}

fn save_store(entries: Vec<HiddenEntry>) {
    let payload = HiddenStoreFile {
        version: STORE_VERSION,
        sessions: entries,
    };
    if let Ok(text) = serde_json::to_string_pretty(&payload) {
        let _ = atomic_write(&store_path(), text.as_bytes());
    }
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
    let mut entries: Vec<HiddenEntry> = load_store()
        .sessions
        .into_iter()
        .filter(|e| !(e.source == source && e.key == key))
        .collect();
    entries.push(HiddenEntry {
        source: source.to_string(),
        key: key.to_string(),
        project: project.to_string(),
        title: title.to_string(),
        hidden_at: now_ms(),
    });
    save_store(entries);
}

/// Removes a hidden session entry; returns `true` if an entry was found and removed.
pub fn unhide_session(source: &str, key: &str) -> bool {
    let entries = load_store().sessions;
    let orig_len = entries.len();
    let kept: Vec<HiddenEntry> = entries
        .into_iter()
        .filter(|e| !(e.source == source && e.key == key))
        .collect();
    if kept.len() == orig_len {
        return false;
    }
    save_store(kept);
    true
}

pub fn is_hidden(source: &str, key: &str) -> bool {
    hidden_keys(source).contains(key)
}

/// Returns all hidden session keys for `source` (consumed by `analyze` `exclude_keys` & UI).
pub fn hidden_keys(source: &str) -> HashSet<String> {
    load_store()
        .sessions
        .into_iter()
        .filter(|e| e.source == source && !e.key.is_empty())
        .map(|e| e.key)
        .collect()
}

/// Returns all hidden entries sorted by `hidden_at` descending.
pub fn all_entries() -> Vec<HiddenEntry> {
    let mut out: Vec<HiddenEntry> = load_store()
        .sessions
        .into_iter()
        .filter(|e| !e.key.is_empty())
        .collect();
    out.sort_by_key(|e| std::cmp::Reverse(e.hidden_at));
    out
}

pub fn sources_with_hidden() -> HashSet<String> {
    load_store()
        .sessions
        .into_iter()
        .filter(|e| !e.source.is_empty())
        .map(|e| e.source)
        .collect()
}

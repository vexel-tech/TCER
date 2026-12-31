//! Unified single-file SQLite state store (`~/.tcer/tcer.db`).
//!
//! Consolidates all local TCER desktop state into one ACID SQLite database instead of
//! scattering multiple `tcer_*.json` files on disk:
//! - `kv_config`: UI preferences (`ui`, including `upload`), upload selection (`upload_prefs`),
//!   LLM/TypeSafe config (`llm`), and TypeSafe usage stats (`typesafe_usage`).
//! - `llm_reports`: Saved AI weekly reports & interpretation archive (row-per-report).
//! - `hidden_sessions`: Hidden T3 Code orchestration threads.
//! - `typesafe_cache`: Bounded 128-entry MRU TypeSafe Jev response cache.
//!
//! On first open of a new database, any pre-existing legacy `tcer_*.json` files in `prefs_dir()`
//! (and legacy `~/.claude/tcer_ui.json` / `tcer_upload.json` when `TCER_PREFS_DIR` is not set)
//! are automatically imported inside a single transaction without deleting originals.

use std::collections::HashSet;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use once_cell::sync::Lazy;
use rusqlite::{Connection, OptionalExtension, params};
use serde_json::{Map, Value};

use crate::app_dirs;
use crate::paths;

pub const DB_FILENAME: &str = "tcer.db";
const MIGRATION_META_KEY: &str = "legacy_json_migrated_v1";
const CLEANUP_META_KEY: &str = "legacy_artifacts_cleaned_v1";

const LEGACY_JSON_FILES: &[&str] = &[
    "tcer_ui.json",
    "tcer_upload.json",
    "tcer_llm.json",
    "tcer_llm_reports.json",
    "tcer_typesafe_cache.json",
    "tcer_typesafe_usage.json",
    "tcer_hidden.json",
];

const LEGACY_CLAUDE_FILES: &[&str] = &["tcer_ui.json", "tcer_upload.json"];

static DB_LOCK: Lazy<Mutex<()>> = Lazy::new(|| Mutex::new(()));
static INIT_DIRS: Lazy<Mutex<HashSet<PathBuf>>> = Lazy::new(|| Mutex::new(HashSet::new()));

pub(crate) fn reset_cache() {
    let mut guard = INIT_DIRS.lock().unwrap_or_else(|e| e.into_inner());
    guard.clear();
}

pub fn db_path() -> PathBuf {
    app_dirs::prefs_dir().join(DB_FILENAME)
}

fn now_secs() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}

fn now_millis() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
}

fn io_err(msg: impl ToString) -> io::Error {
    io::Error::other(msg.to_string())
}

fn configure_conn(conn: &Connection) -> rusqlite::Result<()> {
    conn.busy_timeout(Duration::from_secs(5))?;
    // Use DELETE journal mode so strictly ONE file (`tcer.db`) stays on disk with no -wal/-shm sidecars.
    conn.execute_batch(
        "PRAGMA journal_mode = DELETE;\
         PRAGMA synchronous = NORMAL;\
         PRAGMA temp_store = MEMORY;",
    )?;
    Ok(())
}

fn init_schema(conn: &Connection) -> rusqlite::Result<()> {
    conn.execute_batch(
        "CREATE TABLE IF NOT EXISTS meta (
            key TEXT PRIMARY KEY,
            value TEXT NOT NULL
        );
        CREATE TABLE IF NOT EXISTS kv_config (
            key TEXT PRIMARY KEY,
            value_json TEXT NOT NULL,
            updated_at INTEGER NOT NULL
        );
        CREATE TABLE IF NOT EXISTS llm_reports (
            id TEXT PRIMARY KEY,
            created_at INTEGER NOT NULL,
            payload_json TEXT NOT NULL
        );
        CREATE INDEX IF NOT EXISTS idx_llm_reports_created_at
            ON llm_reports (created_at DESC);
        CREATE TABLE IF NOT EXISTS hidden_sessions (
            source TEXT NOT NULL,
            session_key TEXT NOT NULL,
            project TEXT NOT NULL DEFAULT '',
            title TEXT NOT NULL DEFAULT '',
            hidden_at INTEGER NOT NULL DEFAULT 0,
            PRIMARY KEY (source, session_key)
        );
        CREATE TABLE IF NOT EXISTS typesafe_cache (
            cache_key TEXT PRIMARY KEY,
            entry_json TEXT NOT NULL,
            seq INTEGER NOT NULL
        );
        CREATE INDEX IF NOT EXISTS idx_typesafe_cache_seq
            ON typesafe_cache (seq ASC);",
    )
}

fn created_at_of(v: &Value) -> i64 {
    v.get("created_at")
        .and_then(|x| x.as_i64().or_else(|| x.as_f64().map(|f| f as i64)))
        .unwrap_or(0)
}

fn import_legacy_dir_on_conn(
    conn: &Connection,
    src_dir: &Path,
    overwrite_kv: bool,
) -> rusqlite::Result<usize> {
    if !src_dir.is_dir() {
        return Ok(0);
    }
    let mut imported = 0usize;
    let ts = now_secs();
    let kv_sql = if overwrite_kv {
        "INSERT OR REPLACE INTO kv_config (key, value_json, updated_at) VALUES (?1, ?2, ?3)"
    } else {
        "INSERT OR IGNORE INTO kv_config (key, value_json, updated_at) VALUES (?1, ?2, ?3)"
    };

    for &(file, key) in &[
        ("tcer_ui.json", "ui"),
        ("tcer_upload.json", "upload_prefs"),
        ("tcer_llm.json", "llm"),
        ("tcer_typesafe_usage.json", "typesafe_usage"),
    ] {
        let path = src_dir.join(file);
        if let Ok(raw) = fs::read_to_string(&path) {
            if let Ok(val @ Value::Object(_)) = serde_json::from_str::<Value>(&raw) {
                if let Ok(text) = serde_json::to_string(&val) {
                    imported += conn.execute(kv_sql, params![key, text, ts])?;
                }
            }
        }
    }

    let reports_path = src_dir.join("tcer_llm_reports.json");
    if let Ok(raw) = fs::read_to_string(&reports_path) {
        if let Ok(Value::Array(arr)) = serde_json::from_str::<Value>(&raw) {
            let mut stmt = conn.prepare(
                "INSERT OR IGNORE INTO llm_reports (id, created_at, payload_json) VALUES (?1, ?2, ?3)",
            )?;
            for (idx, item) in arr.into_iter().enumerate() {
                if !item.is_object() {
                    continue;
                }
                let created = created_at_of(&item);
                let id = item
                    .get("id")
                    .and_then(|v| v.as_str())
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .map(ToString::to_string)
                    .unwrap_or_else(|| format!("legacy-{created}-{idx}"));
                if let Ok(text) = serde_json::to_string(&item) {
                    imported += stmt.execute(params![id, created, text])?;
                }
            }
        }
    }

    let hidden_path = src_dir.join("tcer_hidden.json");
    if let Ok(raw) = fs::read_to_string(&hidden_path) {
        if let Ok(Value::Object(obj)) = serde_json::from_str::<Value>(&raw) {
            if let Some(Value::Array(arr)) = obj.get("sessions") {
                let mut stmt = conn.prepare(
                    "INSERT OR IGNORE INTO hidden_sessions \
                     (source, session_key, project, title, hidden_at) \
                     VALUES (?1, ?2, ?3, ?4, ?5)",
                )?;
                for item in arr {
                    let Some(m) = item.as_object() else {
                        continue;
                    };
                    let source = m.get("source").and_then(|v| v.as_str()).unwrap_or("");
                    let key = m.get("key").and_then(|v| v.as_str()).unwrap_or("");
                    if source.is_empty() || key.is_empty() {
                        continue;
                    }
                    let project = m.get("project").and_then(|v| v.as_str()).unwrap_or("");
                    let title = m.get("title").and_then(|v| v.as_str()).unwrap_or("");
                    let hidden_at = m.get("hidden_at").and_then(|v| v.as_i64()).unwrap_or(0);
                    imported += stmt.execute(params![source, key, project, title, hidden_at])?;
                }
            }
        }
    }

    let cache_path = src_dir.join("tcer_typesafe_cache.json");
    if let Ok(raw) = fs::read_to_string(&cache_path) {
        if let Ok(Value::Object(map)) = serde_json::from_str::<Value>(&raw) {
            let mut stmt = conn.prepare(
                "INSERT OR IGNORE INTO typesafe_cache (cache_key, entry_json, seq) VALUES (?1, ?2, ?3)",
            )?;
            for (seq, (k, v)) in map.into_iter().enumerate() {
                if v.as_object().is_some_and(|o| o.contains_key("resp")) {
                    if let Ok(text) = serde_json::to_string(&v) {
                        imported += stmt.execute(params![k, text, (seq as i64) + 1])?;
                    }
                }
            }
        }
    }

    Ok(imported)
}

fn import_existing_db_on_conn(conn: &Connection, src_db: &Path) -> rusqlite::Result<usize> {
    if !src_db.is_file() {
        return Ok(0);
    }
    let Ok(src) = Connection::open_with_flags(
        src_db,
        rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY | rusqlite::OpenFlags::SQLITE_OPEN_NO_MUTEX,
    ) else {
        return Ok(0);
    };
    let mut imported = 0usize;

    if let Ok(mut stmt) = src.prepare("SELECT key, value_json, updated_at FROM kv_config") {
        if let Ok(rows) = stmt.query_map([], |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, i64>(2)?,
            ))
        }) {
            for (k, v, ts) in rows.flatten() {
                imported += conn.execute(
                    "INSERT OR IGNORE INTO kv_config (key, value_json, updated_at) VALUES (?1, ?2, ?3)",
                    params![k, v, ts],
                )?;
            }
        }
    }

    if let Ok(mut stmt) = src.prepare("SELECT id, created_at, payload_json FROM llm_reports") {
        if let Ok(rows) = stmt.query_map([], |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, i64>(1)?,
                r.get::<_, String>(2)?,
            ))
        }) {
            for (id, created, payload) in rows.flatten() {
                imported += conn.execute(
                    "INSERT OR IGNORE INTO llm_reports (id, created_at, payload_json) VALUES (?1, ?2, ?3)",
                    params![id, created, payload],
                )?;
            }
        }
    }

    if let Ok(mut stmt) =
        src.prepare("SELECT source, session_key, project, title, hidden_at FROM hidden_sessions")
    {
        if let Ok(rows) = stmt.query_map([], |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, String>(2)?,
                r.get::<_, String>(3)?,
                r.get::<_, i64>(4)?,
            ))
        }) {
            for (s, k, p, t, h) in rows.flatten() {
                imported += conn.execute(
                    "INSERT OR IGNORE INTO hidden_sessions \
                     (source, session_key, project, title, hidden_at) \
                     VALUES (?1, ?2, ?3, ?4, ?5)",
                    params![s, k, p, t, h],
                )?;
            }
        }
    }

    if let Ok(mut stmt) = src.prepare("SELECT cache_key, entry_json, seq FROM typesafe_cache") {
        if let Ok(rows) = stmt.query_map([], |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, i64>(2)?,
            ))
        }) {
            for (k, e, seq) in rows.flatten() {
                imported += conn.execute(
                    "INSERT OR IGNORE INTO typesafe_cache (cache_key, entry_json, seq) VALUES (?1, ?2, ?3)",
                    params![k, e, seq],
                )?;
            }
        }
    }

    Ok(imported)
}

fn same_path(a: &Path, b: &Path) -> bool {
    match (fs::canonicalize(a), fs::canonicalize(b)) {
        (Ok(ca), Ok(cb)) => ca == cb,
        _ => a == b,
    }
}

fn migrate_legacy_if_needed(conn: &mut Connection, dir: &Path) -> rusqlite::Result<()> {
    let already: Option<String> = conn
        .query_row(
            "SELECT value FROM meta WHERE key = ?1",
            params![MIGRATION_META_KEY],
            |row| row.get(0),
        )
        .optional()?;
    if already.is_some() {
        return Ok(());
    }

    let tx = conn.transaction()?;
    // 1. Local directory legacy JSONs first (most specific to current portable dir).
    let _ = import_legacy_dir_on_conn(&tx, dir, false)?;
    if !app_dirs::is_env_override() {
        // 2. If running portable beside `.exe`, also import any existing `~/.tcer/tcer.db`
        //    and `~/.tcer/tcer_*.json` without creating or modifying files in `~`.
        let home_tcer = paths::home_dir().join(".tcer");
        if !same_path(&home_tcer, dir) {
            let _ = import_existing_db_on_conn(&tx, &home_tcer.join(DB_FILENAME))?;
            let _ = import_legacy_dir_on_conn(&tx, &home_tcer, false)?;
        }
        // 3. Also import any legacy JSONs beside `.exe` when running in fallback dir.
        if let Ok(exe) = std::env::current_exe() {
            let resolved = fs::canonicalize(&exe).unwrap_or(exe);
            if let Some(exe_dir) = resolved.parent() {
                if !same_path(exe_dir, dir) {
                    let _ = import_legacy_dir_on_conn(&tx, exe_dir, false)?;
                }
            }
        }
        // 4. Legacy ~/.claude/tcer_ui.json & tcer_upload.json
        let claude_dir = paths::home_dir().join(".claude");
        if claude_dir.is_dir() {
            let ts = now_secs();
            for &(file, key) in &[
                ("tcer_ui.json", "ui"),
                ("tcer_upload.json", "upload_prefs"),
            ] {
                let p = claude_dir.join(file);
                if let Ok(raw) = fs::read_to_string(&p) {
                    if let Ok(val @ Value::Object(_)) = serde_json::from_str::<Value>(&raw) {
                        if let Ok(text) = serde_json::to_string(&val) {
                            let _ = tx.execute(
                                "INSERT OR IGNORE INTO kv_config (key, value_json, updated_at) VALUES (?1, ?2, ?3)",
                                params![key, text, ts],
                            )?;
                        }
                    }
                }
            }
        }
    }
    tx.execute(
        "INSERT OR REPLACE INTO meta (key, value) VALUES (?1, '1')",
        params![MIGRATION_META_KEY],
    )?;
    tx.commit()?;
    Ok(())
}

fn with_db<T, F>(f: F) -> io::Result<T>
where
    F: FnOnce(&mut Connection) -> rusqlite::Result<T>,
{
    let _lock = DB_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let dir = app_dirs::prefs_dir();
    let _ = fs::create_dir_all(&dir);
    let path = dir.join(DB_FILENAME);
    let mut conn = Connection::open(&path).map_err(io_err)?;
    configure_conn(&conn).map_err(io_err)?;

    let needs_init = {
        let guard = INIT_DIRS.lock().unwrap_or_else(|e| e.into_inner());
        !guard.contains(&dir)
    };
    if needs_init {
        init_schema(&conn).map_err(io_err)?;
        migrate_legacy_if_needed(&mut conn, &dir).map_err(io_err)?;
        let mut guard = INIT_DIRS.lock().unwrap_or_else(|e| e.into_inner());
        guard.insert(dir);
    }

    f(&mut conn).map_err(io_err)
}

/// Imports any legacy `tcer_*.json` files from `src_dir` into the active `tcer.db`.
/// Existing rows are kept unless `overwrite_kv` is true (reports/hidden/cache always merge by ID).
pub fn import_legacy_dir(src_dir: &Path, overwrite_kv: bool) -> io::Result<usize> {
    with_db(|conn| {
        let tx = conn.transaction()?;
        let n = import_legacy_dir_on_conn(&tx, src_dir, overwrite_kv)?;
        tx.commit()?;
        Ok(n)
    })
}

// ---------------------------------------------------------------------------
// Key-Value Config Helpers (`ui`, `upload_prefs`, `llm`, `typesafe_usage`)
// ---------------------------------------------------------------------------

pub fn get_kv_json(key: &str) -> Option<Value> {
    let raw: Option<String> = with_db(|conn| {
        conn.query_row(
            "SELECT value_json FROM kv_config WHERE key = ?1",
            params![key],
            |row| row.get(0),
        )
        .optional()
    })
    .ok()
    .flatten();
    raw.and_then(|s| serde_json::from_str::<Value>(&s).ok())
}

pub fn set_kv_json(key: &str, value: &Value) -> io::Result<()> {
    let text = serde_json::to_string(value).map_err(io_err)?;
    let ts = now_secs();
    with_db(|conn| {
        conn.execute(
            "INSERT OR REPLACE INTO kv_config (key, value_json, updated_at) VALUES (?1, ?2, ?3)",
            params![key, text, ts],
        )?;
        Ok(())
    })
}

// ---------------------------------------------------------------------------
// LLM Reports Archive Helpers
// ---------------------------------------------------------------------------

pub fn load_llm_reports() -> Vec<Value> {
    with_db(|conn| {
        let mut stmt = conn.prepare(
            "SELECT payload_json FROM llm_reports ORDER BY created_at DESC, rowid DESC",
        )?;
        let rows = stmt.query_map([], |row| row.get::<_, String>(0))?;
        let mut out = Vec::new();
        for r in rows.flatten() {
            if let Ok(v @ Value::Object(_)) = serde_json::from_str::<Value>(&r) {
                out.push(v);
            }
        }
        Ok(out)
    })
    .unwrap_or_default()
}

pub fn save_llm_reports(reports: &[Value]) -> io::Result<()> {
    with_db(|conn| {
        let tx = conn.transaction()?;
        tx.execute("DELETE FROM llm_reports", [])?;
        {
            let mut stmt = tx.prepare(
                "INSERT OR REPLACE INTO llm_reports (id, created_at, payload_json) VALUES (?1, ?2, ?3)",
            )?;
            for (idx, item) in reports.iter().enumerate() {
                if !item.is_object() {
                    continue;
                }
                let created = created_at_of(item);
                let id = item
                    .get("id")
                    .and_then(|v| v.as_str())
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .map(ToString::to_string)
                    .unwrap_or_else(|| format!("r-{created}-{idx}"));
                if let Ok(text) = serde_json::to_string(item) {
                    stmt.execute(params![id, created, text])?;
                }
            }
        }
        tx.commit()?;
        Ok(())
    })
}

pub fn append_llm_report(mut entry: Value, max_reports: usize) -> io::Result<()> {
    let created = created_at_of(&entry);
    let id = entry
        .get("id")
        .and_then(|v| v.as_str())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(ToString::to_string)
        .unwrap_or_else(|| format!("r-{}", now_millis()));
    if let Value::Object(ref mut obj) = entry {
        if obj.get("id").and_then(|v| v.as_str()).is_none_or(|s| s.trim().is_empty()) {
            obj.insert("id".to_string(), Value::String(id.clone()));
        }
    }
    let text = serde_json::to_string(&entry).map_err(io_err)?;
    with_db(|conn| {
        let tx = conn.transaction()?;
        tx.execute(
            "INSERT OR REPLACE INTO llm_reports (id, created_at, payload_json) VALUES (?1, ?2, ?3)",
            params![id, created, text],
        )?;
        tx.execute(
            "DELETE FROM llm_reports WHERE id NOT IN (\
                SELECT id FROM llm_reports ORDER BY created_at DESC, rowid DESC LIMIT ?1\
            )",
            params![max_reports as i64],
        )?;
        tx.commit()?;
        Ok(())
    })
}

pub fn delete_llm_report(report_id: &str) -> io::Result<()> {
    with_db(|conn| {
        conn.execute("DELETE FROM llm_reports WHERE id = ?1", params![report_id])?;
        Ok(())
    })
}

pub fn clear_llm_reports() -> io::Result<()> {
    with_db(|conn| {
        conn.execute("DELETE FROM llm_reports", [])?;
        Ok(())
    })
}

// ---------------------------------------------------------------------------
// Hidden Sessions Helpers
// ---------------------------------------------------------------------------

pub fn upsert_hidden_session(
    source: &str,
    key: &str,
    project: &str,
    title: &str,
    hidden_at: i64,
) -> io::Result<()> {
    with_db(|conn| {
        conn.execute(
            "INSERT OR REPLACE INTO hidden_sessions \
             (source, session_key, project, title, hidden_at) \
             VALUES (?1, ?2, ?3, ?4, ?5)",
            params![source, key, project, title, hidden_at],
        )?;
        Ok(())
    })
}

pub fn delete_hidden_session(source: &str, key: &str) -> io::Result<bool> {
    with_db(|conn| {
        let changed = conn.execute(
            "DELETE FROM hidden_sessions WHERE source = ?1 AND session_key = ?2",
            params![source, key],
        )?;
        Ok(changed > 0)
    })
}

pub fn load_hidden_sessions() -> Vec<(String, String, String, String, i64)> {
    with_db(|conn| {
        let mut stmt = conn.prepare(
            "SELECT source, session_key, project, title, hidden_at \
             FROM hidden_sessions ORDER BY hidden_at DESC",
        )?;
        let rows = stmt.query_map([], |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, String>(1)?,
                row.get::<_, String>(2)?,
                row.get::<_, String>(3)?,
                row.get::<_, i64>(4)?,
            ))
        })?;
        Ok(rows.flatten().collect())
    })
    .unwrap_or_default()
}

// ---------------------------------------------------------------------------
// TypeSafe Cache Helpers
// ---------------------------------------------------------------------------

pub fn load_typesafe_cache() -> Vec<(String, Value)> {
    with_db(|conn| {
        let mut stmt = conn.prepare(
            "SELECT cache_key, entry_json FROM typesafe_cache ORDER BY seq ASC",
        )?;
        let rows = stmt.query_map([], |row| {
            Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
        })?;
        let mut out = Vec::new();
        for (k, raw) in rows.flatten() {
            if let Ok(v) = serde_json::from_str::<Value>(&raw) {
                if v.as_object().is_some_and(|o| o.contains_key("resp")) {
                    out.push((k, v));
                }
            }
        }
        Ok(out)
    })
    .unwrap_or_default()
}

pub fn put_typesafe_cache_entry(
    cache_key: &str,
    entry: &Value,
    max_entries: usize,
) -> io::Result<()> {
    let text = serde_json::to_string(entry).map_err(io_err)?;
    with_db(|conn| {
        let tx = conn.transaction()?;
        let next_seq: i64 = tx.query_row(
            "SELECT COALESCE(MAX(seq), 0) + 1 FROM typesafe_cache",
            [],
            |row| row.get(0),
        )?;
        tx.execute(
            "INSERT OR REPLACE INTO typesafe_cache (cache_key, entry_json, seq) VALUES (?1, ?2, ?3)",
            params![cache_key, text, next_seq],
        )?;
        tx.execute(
            "DELETE FROM typesafe_cache WHERE cache_key NOT IN (\
                SELECT cache_key FROM typesafe_cache ORDER BY seq DESC LIMIT ?1\
            )",
            params![max_entries as i64],
        )?;
        tx.commit()?;
        Ok(())
    })
}

pub fn clear_typesafe_cache() -> io::Result<()> {
    with_db(|conn| {
        conn.execute("DELETE FROM typesafe_cache", [])?;
        Ok(())
    })
}

pub fn get_ui_map() -> Map<String, Value> {
    match get_kv_json("ui") {
        Some(Value::Object(m)) => m,
        _ => Map::new(),
    }
}

fn verify_and_finalize_migration_before_cleanup(
    conn: &mut Connection,
    active_dir: &Path,
    home_dir: &Path,
) -> rusqlite::Result<bool> {
    let cleaned: Option<String> = conn
        .query_row(
            "SELECT value FROM meta WHERE key = ?1",
            params![CLEANUP_META_KEY],
            |r| r.get(0),
        )
        .optional()?;
    if cleaned.is_some() {
        return Ok(false);
    }

    // Re-import any legacy sources one final time inside a transaction before deleting them.
    let tx = conn.transaction()?;
    let _ = import_legacy_dir_on_conn(&tx, active_dir, false)?;
    let home_tcer = home_dir.join(".tcer");
    if !same_path(&home_tcer, active_dir) {
        let _ = import_existing_db_on_conn(&tx, &home_tcer.join(DB_FILENAME))?;
        let _ = import_legacy_dir_on_conn(&tx, &home_tcer, false)?;
    }
    let claude_dir = home_dir.join(".claude");
    if claude_dir.is_dir() {
        let ts = now_secs();
        for &(file, key) in &[
            ("tcer_ui.json", "ui"),
            ("tcer_upload.json", "upload_prefs"),
        ] {
            let p = claude_dir.join(file);
            if let Ok(raw) = fs::read_to_string(&p) {
                if let Ok(val @ Value::Object(_)) = serde_json::from_str::<Value>(&raw) {
                    if let Ok(text) = serde_json::to_string(&val) {
                        let _ = tx.execute(
                            "INSERT OR IGNORE INTO kv_config (key, value_json, updated_at) VALUES (?1, ?2, ?3)",
                            params![key, text, ts],
                        )?;
                    }
                }
            }
        }
    }
    tx.execute(
        "INSERT OR REPLACE INTO meta (key, value) VALUES (?1, '1')",
        params![MIGRATION_META_KEY],
    )?;
    tx.commit()?;

    // Require SQLite integrity check to pass before touching any legacy file.
    let check: String = conn.query_row("PRAGMA quick_check", [], |r| r.get(0))?;
    Ok(check.eq_ignore_ascii_case("ok"))
}

fn delete_legacy_files_on_disk(
    active_dir: &Path,
    home_dir: &Path,
    appdata_dir: Option<&Path>,
) {
    // 1. Remove allowlisted migrated JSON files in the active portable directory.
    for &name in LEGACY_JSON_FILES {
        let _ = fs::remove_file(active_dir.join(name));
    }

    // 2. Remove ancient ~/.claude/tcer_ui.json & tcer_upload.json leftovers.
    let claude_dir = home_dir.join(".claude");
    for &name in LEGACY_CLAUDE_FILES {
        let _ = fs::remove_file(claude_dir.join(name));
    }

    // 3. When running portable beside `.exe`, clean migrated TCER files in `~/.tcer/`
    //    and remove `~/.tcer/` ONLY if it is now completely empty (non-recursive).
    let home_tcer = home_dir.join(".tcer");
    if home_tcer.is_dir() && !same_path(&home_tcer, active_dir) {
        for &name in LEGACY_JSON_FILES {
            let _ = fs::remove_file(home_tcer.join(name));
        }
        for db_name in [DB_FILENAME, "tcer.db-wal", "tcer.db-shm"] {
            let _ = fs::remove_file(home_tcer.join(db_name));
        }
        let _ = fs::remove_dir(&home_tcer);
    }

    // 4. Remove obsolete scattered scan-cache directories (100% rebuildable cache).
    let mut cache_parents: Vec<PathBuf> = vec![home_dir.join(".cache").join("tcer")];
    if let Some(ad) = appdata_dir {
        cache_parents.push(ad.join("tcer"));
    }
    for parent in cache_parents {
        if !parent.is_dir() {
            continue;
        }
        for sub in ["scan-cache", "scan-cache-rs"] {
            let target = parent.join(sub);
            if target.is_dir() {
                let _ = fs::remove_dir_all(&target);
            }
        }
        let _ = fs::remove_dir(&parent);
    }
}

/// Runs a one-time, non-blocking background cleanup for loyal users upgrading from older
/// TCER versions (removes obsolete `AppData/Roaming/tcer/scan-cache*` and already-migrated
/// `tcer_*.json` / `~/.tcer/` files strictly AFTER verifying `tcer.db` migration + `quick_check`).
///
/// Automatically disabled in debug/test builds and whenever `TCER_PREFS_DIR` or `TCER_CACHE_DIR`
/// is overridden.
pub fn cleanup_legacy_artifacts_background() {
    if cfg!(debug_assertions) || cfg!(test) || app_dirs::is_env_override() {
        return;
    }
    if std::env::var("TCER_CACHE_DIR")
        .ok()
        .is_some_and(|v| !v.trim().is_empty())
    {
        return;
    }
    let _ = std::thread::Builder::new()
        .name("tcer-legacy-cleanup".to_string())
        .spawn(|| {
            let active_dir = app_dirs::prefs_dir();
            let home_dir = paths::home_dir();
            let appdata_dir = std::env::var("APPDATA")
                .ok()
                .map(|s| s.trim().to_string())
                .filter(|s| !s.is_empty())
                .map(PathBuf::from);

            let should_delete = with_db(|conn| {
                verify_and_finalize_migration_before_cleanup(conn, &active_dir, &home_dir)
            })
            .unwrap_or(false);

            if !should_delete {
                return;
            }

            // Perform potentially large filesystem deletions outside DB_LOCK.
            delete_legacy_files_on_disk(&active_dir, &home_dir, appdata_dir.as_deref());

            let _ = with_db(|conn| {
                conn.execute(
                    "INSERT OR REPLACE INTO meta (key, value) VALUES (?1, '1')",
                    params![CLEANUP_META_KEY],
                )?;
                Ok(())
            });
        });
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn test_single_file_sqlite_migration_and_crud() {
        let dir = std::env::temp_dir().join(format!(
            "tcer_state_db_test_{}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();

        // Seed legacy JSON files in dir.
        fs::write(
            dir.join("tcer_ui.json"),
            br#"{"sidebar_width":300,"upload":{"url":"http://127.0.0.1:8890"}}"#,
        )
        .unwrap();
        fs::write(
            dir.join("tcer_upload.json"),
            br#"{"last_projects":["TCER"],"hidden_dirs":[]}"#,
        )
        .unwrap();
        fs::write(
            dir.join("tcer_llm.json"),
            br#"{"base_url":"https://api.example.com/v1","model":"gpt-6.3-astra"}"#,
        )
        .unwrap();
        fs::write(
            dir.join("tcer_llm_reports.json"),
            br#"[{"id":"rep-1","created_at":100,"title":"old"},{"id":"rep-2","created_at":200,"title":"new"}]"#,
        )
        .unwrap();
        fs::write(
            dir.join("tcer_hidden.json"),
            br#"{"version":1,"sessions":[{"source":"t3","key":"th-1","project":"TCER","title":"t","hidden_at":42}]}"#,
        )
        .unwrap();
        fs::write(
            dir.join("tcer_typesafe_usage.json"),
            br#"{"requests":3,"input_tokens":1000,"output_tokens":200}"#,
        )
        .unwrap();
        fs::write(
            dir.join("tcer_typesafe_cache.json"),
            br#"{"k1":{"resp":{"answers":{"q":1}},"cached_at":10}}"#,
        )
        .unwrap();

        let db = dir.join(DB_FILENAME);
        let conn = Connection::open(&db).unwrap();
        configure_conn(&conn).unwrap();
        init_schema(&conn).unwrap();
        let count = import_legacy_dir_on_conn(&conn, &dir, false).unwrap();
        assert!(count >= 8);

        // Verify strictly 1 database file (no -wal/-shm sidecars).
        assert!(db.is_file());
        assert!(!dir.join("tcer.db-wal").exists());
        assert!(!dir.join("tcer.db-shm").exists());

        // Verify KV rows
        let ui_raw: String = conn
            .query_row("SELECT value_json FROM kv_config WHERE key = 'ui'", [], |r| r.get(0))
            .unwrap();
        let ui_val: Value = serde_json::from_str(&ui_raw).unwrap();
        assert_eq!(ui_val["sidebar_width"], json!(300));

        // Verify reports ordering & count
        let rep_ids: Vec<String> = {
            let mut stmt = conn
                .prepare("SELECT id FROM llm_reports ORDER BY created_at DESC")
                .unwrap();
            stmt.query_map([], |r| r.get(0))
                .unwrap()
                .flatten()
                .collect()
        };
        assert_eq!(rep_ids, vec!["rep-2".to_string(), "rep-1".to_string()]);

        // Verify hidden session & typesafe cache imported
        let hidden_cnt: i64 = conn
            .query_row("SELECT COUNT(*) FROM hidden_sessions", [], |r| r.get(0))
            .unwrap();
        assert_eq!(hidden_cnt, 1);

        let cache_cnt: i64 = conn
            .query_row("SELECT COUNT(*) FROM typesafe_cache", [], |r| r.get(0))
            .unwrap();
        assert_eq!(cache_cnt, 1);

        drop(conn);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn test_legacy_cleanup_verifies_migration_cleans_tcer_trash_and_preserves_custom_files() {
        let root = std::env::temp_dir().join(format!(
            "tcer_legacy_cleanup_test_{}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&root);
        let active_dir = root.join("portable_exe_dir");
        let home_dir = root.join("home");
        let home_tcer = home_dir.join(".tcer");
        let home_claude = home_dir.join(".claude");
        let appdata_dir = root.join("appdata_roaming");
        let old_py_cache = appdata_dir.join("tcer").join("scan-cache");
        let old_rs_cache = appdata_dir.join("tcer").join("scan-cache-rs");

        for d in [
            &active_dir,
            &home_tcer,
            &home_claude,
            &old_py_cache,
            &old_rs_cache,
        ] {
            fs::create_dir_all(d).unwrap();
        }

        // Seed legacy data across portable dir, ~/.tcer, ~/.claude, and AppData caches.
        fs::write(active_dir.join("tcer_ui.json"), br#"{"sidebar_width":320}"#).unwrap();
        fs::write(
            home_tcer.join("tcer_llm_reports.json"),
            br#"[{"id":"r-old","created_at":999,"title":"weekly"}]"#,
        )
        .unwrap();
        fs::write(
            home_claude.join("tcer_upload.json"),
            br#"{"last_projects":["TCER"],"hidden_dirs":[]}"#,
        )
        .unwrap();
        fs::write(home_claude.join("settings.json"), br#"{"keep":true}"#).unwrap();
        fs::write(old_py_cache.join("a.json"), b"{}").unwrap();
        fs::write(old_rs_cache.join("b.json"), b"{}").unwrap();

        let db_file = active_dir.join(DB_FILENAME);
        let mut conn = Connection::open(&db_file).unwrap();
        configure_conn(&conn).unwrap();
        init_schema(&conn).unwrap();

        let ok = verify_and_finalize_migration_before_cleanup(&mut conn, &active_dir, &home_dir)
            .unwrap();
        assert!(ok);
        delete_legacy_files_on_disk(&active_dir, &home_dir, Some(&appdata_dir));
        conn.execute(
            "INSERT OR REPLACE INTO meta (key, value) VALUES (?1, '1')",
            params![CLEANUP_META_KEY],
        )
        .unwrap();

        // Verify all data safely arrived in portable tcer.db.
        let rep_cnt: i64 = conn
            .query_row("SELECT COUNT(*) FROM llm_reports", [], |r| r.get(0))
            .unwrap();
        assert_eq!(rep_cnt, 1);
        let kv_cnt: i64 = conn
            .query_row("SELECT COUNT(*) FROM kv_config", [], |r| r.get(0))
            .unwrap();
        assert_eq!(kv_cnt, 2);

        // Verify all legacy TCER trash was cleaned up cleanly.
        assert!(!active_dir.join("tcer_ui.json").exists());
        assert!(!home_tcer.exists(), "empty ~/.tcer should be removed");
        assert!(!home_claude.join("tcer_upload.json").exists());
        assert!(
            home_claude.join("settings.json").is_file(),
            "non-TCER files in ~/.claude must never be touched"
        );
        assert!(
            !appdata_dir.join("tcer").exists(),
            "AppData/Roaming/tcer cache dir should be removed"
        );

        // Second call is a no-op because CLEANUP_META_KEY is already set.
        assert!(!verify_and_finalize_migration_before_cleanup(
            &mut conn,
            &active_dir,
            &home_dir
        )
        .unwrap());

        drop(conn);
        let _ = fs::remove_dir_all(&root);
    }
}

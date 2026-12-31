//! Thread-safe two-tier (in-memory LRU + single-file SQLite disk) scan cache.
//!
//! Ported from `tcer/core/file_cache.py`. Entries invalidate automatically when
//! a file's `(mtime_ns, size)` (or extra subagent/WAL signature) changes, or
//! when the TCER crate version / pricing & baseline config fingerprint changes.
//!
//! Disk tier stores zstd-compressed entries inside a single SQLite file
//! (`%TEMP%/tcer-cache/scan-cache.db` by default, or `$TCER_CACHE_DIR/scan-cache.db`),
//! capped at 200 MB with automatic purge of stale version entries on upgrade.

use once_cell::sync::Lazy;
use rusqlite::{Connection, OptionalExtension, params};
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::any::Any;
use std::collections::{HashMap, VecDeque};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

// Invalidate scans that skipped malformed UTF-16 events and T3 item types.
const DISK_FORMAT_VERSION: u32 = 3;
const DISK_MAX_BYTES: u64 = 200 * 1024 * 1024;
const DISK_DB_FILENAME: &str = "scan-cache.db";
const MAX_ENTRIES: usize = 256;

static DISK_ENABLED: AtomicBool = AtomicBool::new(true);
static WRITES_SINCE_PRUNE: AtomicUsize = AtomicUsize::new(0);

static CODE_FINGERPRINT: Lazy<String> = Lazy::new(|| {
    let mut hasher = Sha256::new();
    hasher.update(b"tcer-core-rust-v3:");
    hasher.update(crate::VERSION.as_bytes());
    hasher.update(include_bytes!("../config/model_pricing.json"));
    hasher.update(include_bytes!("../config/composite_baselines.json"));
    hex_encode(&hasher.finalize())
});

struct MemCache {
    map: HashMap<String, Arc<dyn Any + Send + Sync>>,
    order: VecDeque<String>,
}

impl MemCache {
    fn new() -> Self {
        Self {
            map: HashMap::new(),
            order: VecDeque::new(),
        }
    }

    fn get(&mut self, key: &str) -> Option<Arc<dyn Any + Send + Sync>> {
        let val = self.map.get(key)?.clone();
        if self.order.back().map(|s| s.as_str()) != Some(key) {
            if let Some(pos) = self.order.iter().position(|k| k == key) {
                self.order.remove(pos);
            }
            self.order.push_back(key.to_string());
        }
        Some(val)
    }

    fn insert(&mut self, key: String, val: Arc<dyn Any + Send + Sync>) {
        if self.map.contains_key(&key) {
            if let Some(pos) = self.order.iter().position(|k| k == &key) {
                self.order.remove(pos);
            }
        } else if self.map.len() >= MAX_ENTRIES {
            if let Some(oldest) = self.order.pop_front() {
                self.map.remove(&oldest);
            }
        }
        self.order.push_back(key.clone());
        self.map.insert(key, val);
    }
}

static MEM_CACHE: Lazy<Mutex<MemCache>> = Lazy::new(|| Mutex::new(MemCache::new()));
static DISK_CONN: Lazy<Mutex<Option<(PathBuf, Connection)>>> = Lazy::new(|| Mutex::new(None));

#[derive(Serialize, Deserialize)]
struct DiskEnvelope<T> {
    version: u32,
    value: T,
}

fn hex_encode(bytes: &[u8]) -> String {
    let mut out = String::with_capacity(bytes.len() * 2);
    for b in bytes {
        use std::fmt::Write as _;
        let _ = write!(&mut out, "{b:02x}");
    }
    out
}

fn now_secs() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}

fn current_db_fingerprint() -> String {
    format!("{DISK_FORMAT_VERSION}:{}", *CODE_FINGERPRINT)
}

/// Enable or bypass the persistent disk cache tier (audit / differential tests).
pub fn set_disk_enabled(enabled: bool) {
    DISK_ENABLED.store(enabled, Ordering::Relaxed);
}

pub fn is_disk_enabled() -> bool {
    DISK_ENABLED.load(Ordering::Relaxed)
}

/// Release decoded file results without invalidating directory indexes
/// (notably the child paths used by live monitoring) or touching disk.
pub fn release_memory() {
    let old = MEM_CACHE
        .lock()
        .ok()
        .map(|mut guard| std::mem::replace(&mut *guard, MemCache::new()));
    drop(old);
}

/// Drop all in-memory cached scan results and static directory/SQLite indexes.
pub fn clear() {
    release_memory();
    if let Ok(mut guard) = DISK_CONN.lock() {
        *guard = None;
    }
    crate::paths::reset_claude_roots_cache();
    crate::paths::reset_peek_cwd_cache();
    crate::readers::antigravity::reset_summaries_cache();
    crate::readers::codex::reset_thread_index_cache();
}

/// Return `(entries, max_entries)` for diagnostics and tests.
pub fn stats() -> (usize, usize) {
    let len = MEM_CACHE.lock().map(|g| g.map.len()).unwrap_or(0);
    (len, MAX_ENTRIES)
}

/// File `(mtime_ns, size)` signature, or `None` if unreadable / missing.
pub fn stat_signature(path: &Path) -> Option<(i128, u64)> {
    let meta = fs::metadata(path).ok()?;
    let mtime_ns = meta
        .modified()
        .ok()
        .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
        .map(|d| d.as_nanos() as i128)
        .unwrap_or(0);
    Some((mtime_ns, meta.len()))
}

/// Track writes SQLite has committed to `-wal` before checkpointing.
pub fn sqlite_wal_signature(path: &Path) -> Option<(i128, u64)> {
    let mut wal_os = path.as_os_str().to_os_string();
    wal_os.push("-wal");
    stat_signature(&PathBuf::from(wal_os))
}

/// Combined SQLite `(db_sig, wal_sig)` signature for invalidation checks.
pub fn sqlite_db_signature(path: &Path) -> (Option<(i128, u64)>, Option<(i128, u64)>) {
    (stat_signature(path), sqlite_wal_signature(path))
}

fn normalized_abs_key(path: &Path) -> String {
    let abs = if path.is_absolute() {
        path.to_path_buf()
    } else {
        std::env::current_dir()
            .map(|cwd| cwd.join(path))
            .unwrap_or_else(|_| path.to_path_buf())
    };
    let s = abs.to_string_lossy();
    crate::parse_util::normcase_path(&s)
}

fn disk_dir() -> Option<PathBuf> {
    let d = if let Ok(env) = std::env::var("TCER_CACHE_DIR") {
        if !env.is_empty() {
            PathBuf::from(env)
        } else {
            default_disk_dir()
        }
    } else {
        default_disk_dir()
    };
    fs::create_dir_all(&d).ok()?;
    Some(d)
}

fn default_disk_dir() -> PathBuf {
    std::env::temp_dir().join("tcer-cache")
}

fn open_cache_db_with_fingerprint(db_path: &Path, fp: &str) -> rusqlite::Result<Connection> {
    let conn = Connection::open(db_path)?;
    conn.busy_timeout(Duration::from_secs(2))?;
    // Ephemeral rebuildable cache: DELETE journal keeps strictly 1 file (no -wal/-shm),
    // synchronous = OFF keeps writes fast. Any corruption is self-healing on next open.
    conn.execute_batch(
        "PRAGMA journal_mode = DELETE;\
         PRAGMA synchronous = OFF;\
         PRAGMA temp_store = MEMORY;\
         CREATE TABLE IF NOT EXISTS cache_meta (\
             key TEXT PRIMARY KEY,\
             value TEXT NOT NULL\
         );\
         CREATE TABLE IF NOT EXISTS scan_entries (\
             cache_key TEXT PRIMARY KEY,\
             payload BLOB NOT NULL,\
             size_bytes INTEGER NOT NULL,\
             accessed_at INTEGER NOT NULL\
         );\
         CREATE INDEX IF NOT EXISTS idx_scan_entries_accessed \
             ON scan_entries (accessed_at ASC);",
    )?;
    let stored_fp: Option<String> = conn
        .query_row(
            "SELECT value FROM cache_meta WHERE key = 'fingerprint'",
            [],
            |r| r.get(0),
        )
        .optional()?;
    if stored_fp.as_deref() != Some(fp) {
        conn.execute("DELETE FROM scan_entries", [])?;
        conn.execute(
            "INSERT OR REPLACE INTO cache_meta (key, value) VALUES ('fingerprint', ?1)",
            params![fp],
        )?;
        let _ = conn.execute_batch("VACUUM;");
    }
    Ok(conn)
}

fn with_disk_conn<T, F>(dir: &Path, f: F) -> Option<T>
where
    F: FnOnce(&Connection) -> rusqlite::Result<T>,
{
    let db_path = dir.join(DISK_DB_FILENAME);
    let mut guard = DISK_CONN.lock().ok()?;
    let need_open = match guard.as_ref() {
        Some((p, _)) => p != &db_path || !db_path.is_file(),
        None => true,
    };
    if need_open {
        *guard = None;
        let fp = current_db_fingerprint();
        let conn = match open_cache_db_with_fingerprint(&db_path, &fp) {
            Ok(c) => c,
            Err(_) => {
                let _ = fs::remove_file(&db_path);
                open_cache_db_with_fingerprint(&db_path, &fp).ok()?
            }
        };
        *guard = Some((db_path, conn));
    }
    let (_, conn) = guard.as_ref()?;
    match f(conn) {
        Ok(v) => Some(v),
        Err(_) => {
            *guard = None;
            None
        }
    }
}

fn disk_key(mem_key: &str) -> String {
    let mut hasher = Sha256::new();
    hasher.update(DISK_FORMAT_VERSION.to_le_bytes());
    hasher.update(CODE_FINGERPRINT.as_bytes());
    hasher.update(b":");
    hasher.update(mem_key.as_bytes());
    hex_encode(&hasher.finalize())
}

fn disk_read<T: DeserializeOwned>(dir: &Path, dkey: &str) -> Option<T> {
    let raw: Vec<u8> = with_disk_conn(dir, |conn| {
        conn.query_row(
            "SELECT payload FROM scan_entries WHERE cache_key = ?1",
            params![dkey],
            |row| row.get(0),
        )
        .optional()
    })??;
    let json_bytes = zstd::stream::decode_all(raw.as_slice()).ok()?;
    match serde_json::from_slice::<DiskEnvelope<T>>(&json_bytes) {
        Ok(env) if env.version == DISK_FORMAT_VERSION => Some(env.value),
        _ => {
            let _ = with_disk_conn(dir, |conn| {
                conn.execute("DELETE FROM scan_entries WHERE cache_key = ?1", params![dkey])
            });
            None
        }
    }
}

fn prune_conn(conn: &Connection, max_bytes: u64) -> rusqlite::Result<()> {
    let total: i64 = conn.query_row(
        "SELECT COALESCE(SUM(size_bytes), 0) FROM scan_entries",
        [],
        |r| r.get(0),
    )?;
    if (total as u64) <= max_bytes {
        return Ok(());
    }
    let target = (max_bytes as f64 * 0.8) as u64;
    let mut to_remove: Vec<String> = Vec::new();
    let mut cur = total as u64;
    {
        let mut stmt = conn.prepare(
            "SELECT cache_key, size_bytes FROM scan_entries ORDER BY accessed_at ASC, rowid ASC",
        )?;
        let rows = stmt.query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, i64>(1)?)))?;
        for row in rows.flatten() {
            if cur <= target {
                break;
            }
            cur = cur.saturating_sub(row.1.max(0) as u64);
            to_remove.push(row.0);
        }
    }
    if !to_remove.is_empty() {
        let mut del = conn.prepare("DELETE FROM scan_entries WHERE cache_key = ?1")?;
        for k in &to_remove {
            let _ = del.execute(params![k]);
        }
        let _ = conn.execute_batch("VACUUM;");
    }
    Ok(())
}

fn disk_write<T: Serialize>(dir: &Path, dkey: &str, value: &T) {
    let env = DiskEnvelope {
        version: DISK_FORMAT_VERSION,
        value,
    };
    let Ok(json_bytes) = serde_json::to_vec(&env) else {
        return;
    };
    let Ok(compressed) = zstd::stream::encode_all(json_bytes.as_slice(), 1) else {
        return;
    };
    let size = compressed.len() as i64;
    let ts = now_secs();
    let should_prune = {
        let count = WRITES_SINCE_PRUNE.fetch_add(1, Ordering::Relaxed) + 1;
        if count >= 256 {
            WRITES_SINCE_PRUNE.store(0, Ordering::Relaxed);
            true
        } else {
            false
        }
    };
    let _ = with_disk_conn(dir, |conn| {
        conn.execute(
            "INSERT OR REPLACE INTO scan_entries (cache_key, payload, size_bytes, accessed_at) \
             VALUES (?1, ?2, ?3, ?4)",
            params![dkey, compressed, size, ts],
        )?;
        if should_prune {
            let _ = prune_conn(conn, DISK_MAX_BYTES);
        }
        Ok(())
    });
}

/// Return cached value for `(path signature, extra)` or compute via `factory` and store.
///
/// If `factory` returns `Err(e)` (e.g. cooperative cancellation or IO error), the partial
/// result is never cached. If `path` cannot be stat'd, `factory` runs uncached.
pub fn get_or_try_compute<T, E, F>(path: &Path, extra: &str, factory: F) -> Result<T, E>
where
    T: Clone + Serialize + DeserializeOwned + Send + Sync + 'static,
    F: FnOnce() -> Result<T, E>,
{
    let Some((mtime_ns, size)) = stat_signature(path) else {
        return factory();
    };
    let resolved = normalized_abs_key(path);
    let mem_key = format!(
        "{}|{}|{}|{}|{}",
        std::any::type_name::<T>(),
        resolved,
        mtime_ns,
        size,
        extra
    );

    // Do not serialize large per-session clones across unrelated Rayon workers.
    let hit = MEM_CACHE.lock().ok().and_then(|mut g| g.get(&mem_key));
    if let Some(typed) = hit.and_then(|v| v.downcast::<T>().ok()) {
        return Ok((*typed).clone());
    }

    let mut disk_ctx: Option<(PathBuf, String)> = None;
    if is_disk_enabled() {
        if let Some(dir) = disk_dir() {
            let dkey = disk_key(&mem_key);
            if let Some(val) = disk_read::<T>(&dir, &dkey) {
                let cached = Arc::new(val.clone());
                if let Ok(mut guard) = MEM_CACHE.lock() {
                    guard.insert(mem_key, cached);
                }
                return Ok(val);
            }
            disk_ctx = Some((dir, dkey));
        }
    }

    let value = factory()?;
    let cached = Arc::new(value.clone());
    if let Ok(mut guard) = MEM_CACHE.lock() {
        guard.insert(mem_key, cached);
    }
    if let Some((dir, dkey)) = disk_ctx {
        disk_write(&dir, &dkey, &value);
    }
    Ok(value)
}

/// Infallible convenience wrapper around [`get_or_try_compute`].
pub fn get_or_compute<T, F>(path: &Path, extra: &str, factory: F) -> T
where
    T: Clone + Serialize + DeserializeOwned + Send + Sync + 'static,
    F: FnOnce() -> T,
{
    match get_or_try_compute::<T, (), _>(path, extra, || Ok(factory())) {
        Ok(v) => v,
        Err(()) => unreachable!(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_single_sqlite_cache_roundtrip_fingerprint_purge_and_prune() {
        let dir = std::env::temp_dir().join(format!("tcer_sqlite_cache_test_{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();

        let db = dir.join(DISK_DB_FILENAME);
        {
            let conn = open_cache_db_with_fingerprint(&db, "fp-v1").unwrap();
            conn.execute(
                "INSERT INTO scan_entries (cache_key, payload, size_bytes, accessed_at) VALUES (?1, ?2, ?3, ?4)",
                params!["k1", vec![1u8; 64], 64i64, 10i64],
            )
            .unwrap();
            conn.execute(
                "INSERT INTO scan_entries (cache_key, payload, size_bytes, accessed_at) VALUES (?1, ?2, ?3, ?4)",
                params!["k2", vec![2u8; 64], 64i64, 20i64],
            )
            .unwrap();
            // Prune to max 100 bytes -> evicts oldest k1, keeps k2
            prune_conn(&conn, 100).unwrap();
            let remaining: Vec<String> = {
                let mut stmt = conn
                    .prepare("SELECT cache_key FROM scan_entries ORDER BY cache_key")
                    .unwrap();
                stmt.query_map([], |r| r.get(0)).unwrap().flatten().collect()
            };
            assert_eq!(remaining, vec!["k2".to_string()]);
        }

        // Opening with a new fingerprint automatically purges stale entries.
        {
            let conn = open_cache_db_with_fingerprint(&db, "fp-v2").unwrap();
            let cnt: i64 = conn
                .query_row("SELECT COUNT(*) FROM scan_entries", [], |r| r.get(0))
                .unwrap();
            assert_eq!(cnt, 0);
        }

        // Roundtrip compressed write/read produces strictly 1 db file (no .json, no -wal/-shm).
        disk_write(&dir, "roundtrip_key", &vec!["hello".to_string(), "tcer".to_string()]);
        let loaded: Option<Vec<String>> = disk_read(&dir, "roundtrip_key");
        assert_eq!(loaded, Some(vec!["hello".to_string(), "tcer".to_string()]));
        let names: Vec<String> = fs::read_dir(&dir)
            .unwrap()
            .flatten()
            .map(|e| e.file_name().to_string_lossy().into_owned())
            .collect();
        assert_eq!(names, vec![DISK_DB_FILENAME.to_string()]);

        // Release connection before removing temp dir on Windows.
        if let Ok(mut guard) = DISK_CONN.lock() {
            *guard = None;
        }
        let _ = fs::remove_dir_all(&dir);
    }
}

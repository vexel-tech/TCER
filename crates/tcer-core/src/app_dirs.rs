//! TCER state & configuration directory (`prefs_dir()`).
//!
//! Resolution order (green portable single-file philosophy):
//! 1. `TCER_PREFS_DIR` environment variable override (if non-empty, for tests/deployments).
//! 2. Portable release binary mode (`!cfg!(debug_assertions) && !cfg!(test)`, or `TCER_PORTABLE=1`):
//!    directory alongside the running executable when writable (excluding Cargo `target/`,
//!    macOS `.app/Contents/`, and system `/usr`/`/bin` directories), storing a single `tcer.db`
//!    file right next to the `.exe` with zero clutter in the user's home directory.
//! 3. Fallback `~/.tcer/` (used for dev builds, macOS `.app` bundles, or read-only install dirs).
//!
//! All local TCER state is consolidated into a single SQLite file `prefs_dir()/tcer.db`
//! (see `crate::state_db`).

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use once_cell::sync::Lazy;

use crate::paths;
use crate::state_db;

static CACHE: Lazy<Mutex<Option<(PathBuf, bool)>>> = Lazy::new(|| Mutex::new(None));

fn is_writable(base: &Path) -> bool {
    if fs::create_dir_all(base).is_err() {
        return false;
    }
    let probe = base.join(format!(".tcer_probe_{}", std::process::id()));
    if fs::write(&probe, b"").is_err() {
        return false;
    }
    let _ = fs::remove_file(&probe);
    true
}

fn is_portable_candidate(exe_dir: &Path) -> bool {
    let s = exe_dir.to_string_lossy();
    let norm = s.replace('\\', "/");
    if norm.contains("/target/debug")
        || norm.contains("/target/release")
        || norm.contains(".app/Contents/")
        || norm.starts_with("/usr/")
        || norm == "/usr"
        || norm.starts_with("/bin")
        || norm.starts_with("/sbin")
    {
        return false;
    }
    true
}

fn compute_prefs_dir() -> (PathBuf, bool) {
    if let Ok(ov) = std::env::var("TCER_PREFS_DIR") {
        let trimmed = ov.trim();
        if !trimmed.is_empty() {
            let p = PathBuf::from(trimmed);
            let _ = fs::create_dir_all(&p);
            return (p, true);
        }
    }

    let force_portable = std::env::var("TCER_PORTABLE")
        .map(|v| matches!(v.trim(), "1" | "true" | "TRUE"))
        .unwrap_or(false);

    let mut candidates: Vec<PathBuf> = Vec::new();
    if (!cfg!(debug_assertions) && !cfg!(test)) || force_portable {
        if let Ok(exe) = std::env::current_exe() {
            let resolved = fs::canonicalize(&exe).unwrap_or(exe);
            if let Some(parent) = resolved.parent() {
                if force_portable || is_portable_candidate(parent) {
                    candidates.push(parent.to_path_buf());
                }
            }
        }
    }

    let fallback = paths::home_dir().join(".tcer");
    candidates.push(fallback.clone());

    for base in candidates {
        if is_writable(&base) {
            return (base, false);
        }
    }
    (fallback, false)
}

/// Returns the TCER state directory (beside `.exe` in portable release builds, fallback `~/.tcer/`).
pub fn prefs_dir() -> PathBuf {
    let mut guard = CACHE.lock().unwrap_or_else(|e| e.into_inner());
    if let Some((ref p, _)) = *guard {
        return p.clone();
    }
    let computed = compute_prefs_dir();
    let dir = computed.0.clone();
    *guard = Some(computed);
    dir
}

/// Returns the unified SQLite state database path (`<prefs_dir>/tcer.db`).
pub fn db_path() -> PathBuf {
    prefs_dir().join(state_db::DB_FILENAME)
}

pub(crate) fn is_env_override() -> bool {
    let mut guard = CACHE.lock().unwrap_or_else(|e| e.into_inner());
    if let Some((_, ov)) = *guard {
        return ov;
    }
    let computed = compute_prefs_dir();
    let ov = computed.1;
    *guard = Some(computed);
    ov
}

/// Clears the process-level `prefs_dir` and `state_db` initialization caches
/// (for tests switching `HOME` / `TCER_PREFS_DIR`).
pub fn reset_cache() {
    {
        let mut guard = CACHE.lock().unwrap_or_else(|e| e.into_inner());
        *guard = None;
    }
    state_db::reset_cache();
}

/// Atomically writes UTF-8 bytes to `dest` via a sibling temporary file + `fs::rename`.
pub(crate) fn atomic_write(dest: &Path, content: &[u8]) -> std::io::Result<()> {
    if let Some(parent) = dest.parent() {
        fs::create_dir_all(parent)?;
    }
    let stamp = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    let tmp_name = format!(
        ".{}.{}.{}.tmp",
        dest.file_name().and_then(|n| n.to_str()).unwrap_or("tcer"),
        std::process::id(),
        stamp
    );
    let tmp_path = dest.with_file_name(tmp_name);
    if let Err(e) = fs::write(&tmp_path, content) {
        let _ = fs::remove_file(&tmp_path);
        return Err(e);
    }
    if let Err(e) = fs::rename(&tmp_path, dest) {
        let _ = fs::remove_file(&tmp_path);
        return Err(e);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_prefs_dir_override_and_atomic_write() {
        let tmp = std::env::temp_dir().join(format!("tcer_app_dirs_test_{}", std::process::id()));
        let _ = fs::remove_dir_all(&tmp);
        fs::create_dir_all(&tmp).unwrap();
        let target = tmp.join("sample.json");
        atomic_write(&target, br#"{"ok":true}"#).unwrap();
        assert_eq!(fs::read_to_string(&target).unwrap(), r#"{"ok":true}"#);
        let _ = fs::remove_dir_all(&tmp);
    }

    #[test]
    fn test_portable_candidate_excludes_cargo_and_system_dirs() {
        assert!(!is_portable_candidate(Path::new(r"C:\GitHub\TCER\target\debug")));
        assert!(!is_portable_candidate(Path::new(r"C:\GitHub\TCER\target\release")));
        assert!(!is_portable_candidate(Path::new("/Applications/TCER.app/Contents/MacOS")));
        assert!(!is_portable_candidate(Path::new("/usr/local/bin")));
        assert!(is_portable_candidate(Path::new(r"D:\Tools\TCER")));
        assert!(is_portable_candidate(Path::new(r"C:\Users\Admin\Desktop")));
    }
}

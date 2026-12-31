//! TCER configuration storage directory (`prefs_dir()`).
//!
//! Resolution order:
//! 1. `TCER_PREFS_DIR` environment variable override (if non-empty, for tests/deployments).
//! 2. Portable release binary mode (`!cfg!(debug_assertions)` or `TCER_PORTABLE=1`):
//!    directory alongside the running executable when writable (excluding Cargo `target/`,
//!    macOS `.app/Contents/`, and system `/usr`/`/bin` directories).
//! 3. Fallback `~/.tcer/`.
//!
//! One-time migration (skipped when `TCER_PREFS_DIR` is explicitly overridden):
//! - When portable mode resolves to a directory other than `~/.tcer/`, copy any missing TCER
//!   data/config files (`tcer_*.json`) from `~/.tcer/` without deleting originals.
//! - If legacy `~/.claude/tcer_ui.json` or `~/.claude/tcer_upload.json` exists and the destination
//!   file still does not, copy it across without deleting `~/.claude` files.

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use once_cell::sync::Lazy;

use crate::paths;

const PORTABLE_DATA_FILES: &[&str] = &[
    "tcer_ui.json",
    "tcer_upload.json",
    "tcer_llm.json",
    "tcer_llm_reports.json",
    "tcer_typesafe_cache.json",
    "tcer_typesafe_usage.json",
    "tcer_hidden.json",
];

const LEGACY_CLAUDE_FILES: &[&str] = &["tcer_ui.json", "tcer_upload.json"];

static CACHE: Lazy<Mutex<Option<PathBuf>>> = Lazy::new(|| Mutex::new(None));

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

fn copy_missing_files(src_dir: &Path, dst_dir: &Path, files: &[&str]) {
    if !src_dir.is_dir() {
        return;
    }
    let same_dir = match (fs::canonicalize(src_dir), fs::canonicalize(dst_dir)) {
        (Ok(a), Ok(b)) => a == b,
        _ => src_dir == dst_dir,
    };
    if same_dir {
        return;
    }
    for &name in files {
        let src = src_dir.join(name);
        let dst = dst_dir.join(name);
        if src.is_file() && !dst.exists() {
            if let Ok(bytes) = fs::read(&src) {
                let _ = fs::create_dir_all(dst_dir);
                let _ = fs::write(&dst, bytes);
            }
        }
    }
}

fn migrate_legacy(new_dir: &Path) {
    let home = paths::home_dir();
    migrate_from_home(&home, new_dir);
}

fn migrate_from_home(home: &Path, new_dir: &Path) {
    copy_missing_files(&home.join(".tcer"), new_dir, PORTABLE_DATA_FILES);
    copy_missing_files(&home.join(".claude"), new_dir, LEGACY_CLAUDE_FILES);
}

/// Returns the TCER configuration directory, cached per process.
pub fn prefs_dir() -> PathBuf {
    let mut guard = CACHE.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(ref p) = *guard {
        return p.clone();
    }
    let (dir, is_env_override) = compute_prefs_dir();
    if !is_env_override {
        migrate_legacy(&dir);
    }
    *guard = Some(dir.clone());
    dir
}

/// Clears the process-level `prefs_dir` cache (for tests switching `HOME` / `TCER_PREFS_DIR`).
pub fn reset_cache() {
    let mut guard = CACHE.lock().unwrap_or_else(|e| e.into_inner());
    *guard = None;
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
    fn test_migrate_from_home_copies_missing_tcer_and_legacy_files() {
        let root = std::env::temp_dir().join(format!(
            "tcer_app_dirs_migrate_test_{}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&root);
        let fake_home = root.join("home");
        let dot_tcer = fake_home.join(".tcer");
        let dot_claude = fake_home.join(".claude");
        let portable_dir = root.join("portable");
        fs::create_dir_all(&dot_tcer).unwrap();
        fs::create_dir_all(&dot_claude).unwrap();
        fs::create_dir_all(&portable_dir).unwrap();

        fs::write(dot_tcer.join("tcer_llm_reports.json"), br#"[{"id":"r1"}]"#).unwrap();
        fs::write(dot_tcer.join("tcer_llm.json"), br#"{"model":"gpt-5"}"#).unwrap();
        fs::write(dot_tcer.join("tcer_hidden.json"), br#"[]"#).unwrap();
        fs::write(dot_tcer.join("tcer_ui.json"), br#"{"from":"tcer"}"#).unwrap();
        fs::write(dot_claude.join("tcer_upload.json"), br#"{"from":"claude"}"#).unwrap();

        // Pre-existing file in portable dir must not be overwritten.
        fs::write(portable_dir.join("tcer_ui.json"), br#"{"from":"portable"}"#).unwrap();

        migrate_from_home(&fake_home, &portable_dir);

        assert_eq!(
            fs::read_to_string(portable_dir.join("tcer_llm_reports.json")).unwrap(),
            r#"[{"id":"r1"}]"#
        );
        assert_eq!(
            fs::read_to_string(portable_dir.join("tcer_llm.json")).unwrap(),
            r#"{"model":"gpt-5"}"#
        );
        assert_eq!(
            fs::read_to_string(portable_dir.join("tcer_hidden.json")).unwrap(),
            r#"[]"#
        );
        assert_eq!(
            fs::read_to_string(portable_dir.join("tcer_ui.json")).unwrap(),
            r#"{"from":"portable"}"#
        );
        assert_eq!(
            fs::read_to_string(portable_dir.join("tcer_upload.json")).unwrap(),
            r#"{"from":"claude"}"#
        );
        // Originals in ~/.tcer remain untouched.
        assert!(dot_tcer.join("tcer_llm_reports.json").is_file());

        let _ = fs::remove_dir_all(&root);
    }
}

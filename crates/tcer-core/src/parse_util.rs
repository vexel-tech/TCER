//! Shared cross-reader parsing and OS-independent path utilities.
//!
//! Ported 1:1 from `tcer/core/parse_util.py`.

use once_cell::sync::Lazy;
use regex::Regex;
use serde_json::Value;
use std::path::Path;

/// Conservative explicit user-correction regex (matched only within first 200 chars).
static CORRECTION_RE: Lazy<Regex> = Lazy::new(|| {
    Regex::new(
        r"(?i)不对|错了|不是这样|重来|重新来|重新做|撤销|回退|回滚|别这么|别这样|\bundo\b|\brevert\b|\bwrong\b|\bredo\b",
    )
    .expect("valid CORRECTION_RE")
});

/// True when user message is a slash command or sent via command palette (`<command-name>`).
pub fn is_slash_command(txt: &str) -> bool {
    txt.starts_with('/') || txt.starts_with("<command-name>")
}

/// True when first 200 Unicode characters of user message contain explicit correction phrasing.
pub fn is_correction(txt: &str) -> bool {
    let prefix: String = txt.chars().take(200).collect();
    CORRECTION_RE.is_match(&prefix)
}

/// Forgiving integer coercion matching Python `parse_util.as_int`:
/// None / bool / unparseable -> 0.
pub fn as_int(v: &Value) -> i64 {
    match v {
        Value::Null | Value::Bool(_) => 0,
        Value::Number(n) => {
            if let Some(i) = n.as_i64() {
                i
            } else if let Some(u) = n.as_u64() {
                u as i64
            } else if let Some(f) = n.as_f64() {
                f as i64
            } else {
                0
            }
        }
        Value::String(s) => s.trim().parse::<i64>().unwrap_or(0),
        _ => 0,
    }
}

/// Return the first non-empty string slice from `values`, or `None`.
pub fn first_str<'a>(values: &[Option<&'a str>]) -> Option<&'a str> {
    values.iter().flatten().copied().find(|s| !s.is_empty())
}

/// True when `id` is a safe single path component (non-empty, not `.` or `..`,
/// contains no `/`, `\`, `:`, or NUL, and parses as a single `Component::Normal`).
pub fn is_safe_single_component(id: &str) -> bool {
    if id.is_empty()
        || id == "."
        || id == ".."
        || id.contains(['/', '\\', ':', '\0'])
    {
        return false;
    }
    let mut comps = Path::new(id).components();
    matches!(comps.next(), Some(std::path::Component::Normal(_))) && comps.next().is_none()
}

/// Strip Windows verbatim prefix (`\\?\C:\...` -> `C:\...`, `\\?\UNC\srv\sh` -> `\\srv\sh`).
pub fn strip_windows_verbatim(p: &str) -> String {
    if let Some(rest) = p.strip_prefix(r"\\?\UNC\").or_else(|| p.strip_prefix(r"\\?\unc\")) {
        format!(r"\\{rest}")
    } else if let Some(rest) = p.strip_prefix(r"\\?\") {
        rest.to_string()
    } else {
        p.to_string()
    }
}

/// True when `p` starts with a Windows drive prefix (`C:\...` / `C:/...` / `C:` / `\\?\C:\...`).
pub fn is_windows_path(p: &str) -> bool {
    let stripped = p.strip_prefix(r"\\?\").unwrap_or(p);
    let b = stripped.as_bytes();
    b.len() >= 2 && b[0].is_ascii_alphabetic() && b[1] == b':'
}

/// Python `ntpath.normpath` semantics for Windows drive paths (host-OS independent).
fn norm_ntpath(p: &str) -> String {
    let clean = p.strip_prefix(r"\\?\").unwrap_or(p);
    let replaced = clean.replace('/', "\\");
    let drive = &replaced[..2];
    let rest = &replaced[2..];
    let rooted = rest.starts_with('\\');

    let mut comps: Vec<&str> = Vec::new();
    for part in rest.split('\\') {
        if part.is_empty() || part == "." {
            continue;
        }
        if part == ".." {
            if let Some(&last) = comps.last() {
                if last != ".." {
                    comps.pop();
                    continue;
                }
            }
            if !rooted {
                comps.push("..");
            }
        } else {
            comps.push(part);
        }
    }

    if rooted {
        format!("{}\\{}", drive, comps.join("\\"))
    } else if comps.is_empty() {
        format!("{}.", drive)
    } else {
        format!("{}{}", drive, comps.join("\\"))
    }
}

/// Python `posixpath.normpath` semantics for POSIX paths.
fn norm_posixpath(p: &str) -> String {
    if p.is_empty() {
        return ".".to_string();
    }
    let leading_slashes = p.bytes().take_while(|&b| b == b'/').count();
    // POSIX rule: 2 leading slashes stay "//", 1 or >=3 collapse to "/"
    let initial_slashes = if leading_slashes == 2 {
        2
    } else if leading_slashes > 0 {
        1
    } else {
        0
    };

    let mut comps: Vec<&str> = Vec::new();
    for part in p.split('/') {
        if part.is_empty() || part == "." {
            continue;
        }
        if part == ".." {
            if initial_slashes == 0 && comps.is_empty() {
                comps.push("..");
            } else if comps.last().copied() == Some("..") {
                comps.push("..");
            } else if !comps.is_empty() {
                comps.pop();
            }
        } else {
            comps.push(part);
        }
    }

    let mut out = "/".repeat(initial_slashes);
    out.push_str(&comps.join("/"));
    if out.is_empty() {
        ".".to_string()
    } else {
        out
    }
}

/// Host-OS-independent path normalization (`ntpath.normpath` for Windows drive paths).
pub fn norm_path(p: &str) -> String {
    if is_windows_path(p) {
        norm_ntpath(p)
    } else if cfg!(windows) {
        // Non-drive path on Windows host
        let replaced = p.replace('/', "\\");
        if replaced.is_empty() {
            ".".to_string()
        } else {
            norm_posixpath(&p.replace('\\', "/")).replace('/', "\\")
        }
    } else {
        norm_posixpath(p)
    }
}

/// Normalize a session `cwd` without resolving Windows drive paths on non-Windows hosts.
pub fn normalize_cwd(cwd: Option<&str>) -> Option<String> {
    let c = cwd?;
    if c.is_empty() {
        return Some(String::new());
    }
    if is_windows_path(c) {
        let p = norm_path(c);
        let mut chars = p.chars();
        let first = chars.next().unwrap().to_ascii_uppercase();
        return Some(format!("{}{}", first, chars.as_str()));
    }
    match std::fs::canonicalize(Path::new(c)) {
        Ok(resolved) => Some(resolved.to_string_lossy().into_owned()),
        Err(_) => Some(c.to_string()),
    }
}

/// Host-OS-independent `normcase + normpath` (used as `RealProject` aggregation key).
pub fn normcase_path(p: &str) -> String {
    if is_windows_path(p) {
        norm_ntpath(p).to_lowercase()
    } else if cfg!(windows) {
        norm_path(p).to_lowercase()
    } else {
        norm_posixpath(p)
    }
}

/// Host-OS-independent basename (`C:\repo\app` -> `app`, bare `C:\` -> `""`, `src\lib.rs` -> `lib.rs`).
pub fn basename_of(p: &str) -> String {
    let s = strip_windows_verbatim(p);
    if is_windows_path(&s) {
        let normed = norm_ntpath(&s);
        let rest = &normed[2..];
        let trimmed = rest.strip_prefix('\\').unwrap_or(rest);
        if trimmed.is_empty() {
            String::new()
        } else {
            trimmed.rsplit('\\').next().unwrap_or("").to_string()
        }
    } else if s.starts_with(r"\\") || (s.contains('\\') && !s.contains('/')) {
        let trimmed = s.trim_end_matches('\\');
        if let Some(unc_rest) = trimmed.strip_prefix(r"\\") {
            let parts: Vec<&str> = unc_rest.split('\\').filter(|x| !x.is_empty()).collect();
            // `\\server\share` is a UNC root; `\\server\share\dir` has basename `dir`
            if parts.len() <= 2 {
                return parts.get(1).copied().unwrap_or("").to_string();
            }
            return parts.last().copied().unwrap_or("").to_string();
        }
        trimmed.rsplit('\\').next().unwrap_or("").to_string()
    } else {
        let normed = norm_posixpath(&s);
        if normed == "/" || normed == "//" {
            String::new()
        } else {
            normed.rsplit('/').next().unwrap_or("").to_string()
        }
    }
}

/// True if path has a parent directory (excludes bare roots like `C:\` or `/`).
pub fn has_parent_dir(p: &str) -> bool {
    if is_windows_path(p) {
        let normed = norm_ntpath(p);
        let rest = &normed[2..];
        !matches!(rest, "" | "\\" | "/")
    } else {
        Path::new(p).components().count() > 1
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_windows_and_posix_paths() {
        assert!(is_windows_path(r"C:\GitHub\TCER"));
        assert!(is_windows_path(r"\\?\C:\GitHub\TCER"));
        assert!(is_windows_path("c:/github/tcer"));
        assert!(!is_windows_path("/home/user/TCER"));

        assert_eq!(norm_path(r"C:/GitHub//TCER\sub\.."), r"C:\GitHub\TCER");
        assert_eq!(norm_path(r"\\?\C:\GitHub\TCER\"), r"C:\GitHub\TCER");
        assert_eq!(normcase_path("C:/GitHub/TCER/"), r"c:\github\tcer");
        assert_eq!(normcase_path(r"c:\github\TCER"), r"c:\github\tcer");
        assert_eq!(normalize_cwd(Some(r"c:\github\TCER\")).as_deref(), Some(r"C:\github\TCER"));

        assert_eq!(basename_of(r"C:\repo\app"), "app");
        assert_eq!(basename_of(r"\\?\C:\repo\app\"), "app");
        assert_eq!(basename_of(r"crates\tcer-core\src\lib.rs"), "lib.rs");
        assert_eq!(basename_of(r"\\wsl$\Ubuntu\home\dev\TCER"), "TCER");
        assert_eq!(basename_of(r"C:\repo\app\"), "app");
        assert_eq!(basename_of(r"C:\"), "");
        assert_eq!(basename_of("/"), "");
        assert_eq!(basename_of("/home/user/TCER/"), "TCER");

        assert!(!has_parent_dir(r"C:\"));
        assert!(has_parent_dir(r"C:\repo"));
        assert!(!has_parent_dir("/"));
        assert!(has_parent_dir("/repo"));

        assert!(is_safe_single_component("sess-42"));
        assert!(is_safe_single_component("中文会话_01"));
        assert!(!is_safe_single_component(""));
        assert!(!is_safe_single_component("."));
        assert!(!is_safe_single_component(".."));
        assert!(!is_safe_single_component("../etc"));
        assert!(!is_safe_single_component(r"..\etc"));
        assert!(!is_safe_single_component("C:foo"));
    }

    #[test]
    fn test_correction_and_slash() {
        assert!(is_slash_command("/compact"));
        assert!(is_slash_command("<command-name>review</command-name>"));
        assert!(!is_slash_command("hello /world"));

        assert!(is_correction("这样不对，请重新做"));
        assert!(is_correction("Please UNDO that change"));
        assert!(!is_correction("looks great, continue"));
        // After 200 CJK chars, correction word should NOT trigger
        let padded = format!("{}不对", "好".repeat(205));
        assert!(!is_correction(&padded));
    }
}

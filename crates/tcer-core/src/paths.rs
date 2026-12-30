//! Cross-platform discovery of AI coding agent data directories and project hashes.
//!
//! Ported from `tcer/core/paths.py` across the 6 Native Execution Harnesses
//! (`claude`, `codex`, `opencode`, `omp`, `pi`, `antigravity`) and the
//! Orchestration Flow plane (`t3`), with `devin` removed.

use crate::models::ProjectRef;
use chrono::{Local, NaiveDate, TimeZone};
use once_cell::sync::Lazy;
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::UNIX_EPOCH;

const HASH_REPLACE: &[char] = &['\\', '/', '.', ':'];

/// Cross-platform user home directory matching Python `Path.home()` (respects `HOME`/`USERPROFILE` overrides in tests).
pub fn home_dir() -> PathBuf {
    #[cfg(windows)]
    {
        if let Some(up) = std::env::var_os("USERPROFILE") {
            if !up.is_empty() {
                return PathBuf::from(up);
            }
        }
        if let Some(h) = std::env::var_os("HOME") {
            if !h.is_empty() {
                return PathBuf::from(h);
            }
        }
    }
    #[cfg(not(windows))]
    {
        if let Some(h) = std::env::var_os("HOME") {
            if !h.is_empty() {
                return PathBuf::from(h);
            }
        }
        if let Some(up) = std::env::var_os("USERPROFILE") {
            if !up.is_empty() {
                return PathBuf::from(up);
            }
        }
    }
    PathBuf::from(".")
}

/// Identity key for collapsing Claude project-hash folder names (casefolded on Windows).
pub fn project_hash_key(name: &str) -> String {
    if cfg!(windows) {
        name.to_lowercase()
    } else {
        name.to_string()
    }
}

/// Canonical `~/.claude` independent of `CLAUDE_CONFIG_DIR` (used by `#47` `claude purge` rule).
pub fn canonical_claude_dir() -> PathBuf {
    home_dir().join(".claude")
}

/// Active Claude config directory (`$CLAUDE_CONFIG_DIR` or `~/.claude`).
pub fn claude_dir() -> PathBuf {
    if let Ok(override_dir) = std::env::var("CLAUDE_CONFIG_DIR") {
        if !override_dir.is_empty() {
            return PathBuf::from(override_dir);
        }
    }
    canonical_claude_dir()
}

/// Return `<claude_dir>/projects`.
pub fn projects_dir() -> PathBuf {
    claude_dir().join("projects")
}

/// True if `project_path` (`<root>/projects/<hash>`) lives under a non-canonical Claude config root.
pub fn is_custom_claude_root(project_path: &Path) -> bool {
    let Some(root) = project_path.parent().and_then(|p| p.parent()) else {
        return false;
    };
    let canon_target = fs::canonicalize(root)
        .unwrap_or_else(|_| root.to_path_buf())
        .to_string_lossy()
        .into_owned();
    let canon_default = fs::canonicalize(claude_dir())
        .unwrap_or_else(|_| claude_dir())
        .to_string_lossy()
        .into_owned();
    crate::parse_util::normcase_path(&canon_target)
        != crate::parse_util::normcase_path(&canon_default)
}

/// Config root owning a Claude `ProjectRef`.
pub fn ref_root(r: &ProjectRef) -> Option<PathBuf> {
    if let Some(root) = &r.config_root {
        return Some(root.clone());
    }
    r.path
        .as_ref()
        .and_then(|p| p.parent())
        .and_then(|p| p.parent())
        .map(Path::to_path_buf)
}

fn has_any_nested_jsonl(projs: &Path) -> bool {
    let Ok(rd) = fs::read_dir(projs) else {
        return false;
    };
    for entry in rd.flatten() {
        let p = entry.path();
        if !p.is_dir() {
            continue;
        }
        if let Ok(sub) = fs::read_dir(&p) {
            for f in sub.flatten() {
                let fp = f.path();
                if fp.extension().and_then(|e| e.to_str()) == Some("jsonl") && fp.is_file() {
                    return true;
                }
            }
        }
    }
    false
}

fn looks_like_claude_config(d: &Path) -> bool {
    let name_low = d
        .file_name()
        .map(|s| s.to_string_lossy().to_lowercase())
        .unwrap_or_default();
    if name_low.contains("workbuddy") || name_low.contains("codebuddy") {
        return false;
    }
    let projs = d.join("projects");
    if !projs.is_dir() {
        return false;
    }
    has_any_nested_jsonl(&projs)
}

static CLAUDE_ROOTS_CACHE: Lazy<Mutex<HashMap<(String, String), Vec<PathBuf>>>> =
    Lazy::new(|| Mutex::new(HashMap::new()));

/// Clear cached Claude sibling config-root scan (used in tests).
pub fn reset_claude_roots_cache() {
    if let Ok(mut guard) = CLAUDE_ROOTS_CACHE.lock() {
        guard.clear();
    }
}

/// All Claude config roots visible to TCER: canonical dir plus sibling dirs matching `projects/<hash>/*.jsonl`.
pub fn claude_config_dirs() -> Vec<PathBuf> {
    let key = (
        home_dir().to_string_lossy().into_owned(),
        std::env::var("CLAUDE_CONFIG_DIR").unwrap_or_default(),
    );
    if let Ok(guard) = CLAUDE_ROOTS_CACHE.lock() {
        if let Some(cached) = guard.get(&key) {
            return cached.clone();
        }
    }

    let canonical = claude_dir();
    let mut candidates: Vec<PathBuf> = Vec::new();
    if let Some(parent) = canonical.parent() {
        if let Ok(rd) = fs::read_dir(parent) {
            for entry in rd.flatten() {
                let p = entry.path();
                if p.is_dir() {
                    candidates.push(p);
                }
            }
        }
    }
    if !candidates.contains(&canonical) {
        candidates.push(canonical);
    }

    let mut roots: Vec<PathBuf> = Vec::new();
    let mut seen: HashSet<PathBuf> = HashSet::new();
    for cand in candidates {
        if !cand.is_dir() {
            continue;
        }
        let rp = fs::canonicalize(&cand).unwrap_or_else(|_| cand.clone());
        if seen.contains(&rp) {
            continue;
        }
        if looks_like_claude_config(&cand) {
            seen.insert(rp);
            roots.push(cand);
        }
    }
    roots.sort_by_key(|p| p.to_string_lossy().to_lowercase());
    if let Ok(mut guard) = CLAUDE_ROOTS_CACHE.lock() {
        guard.insert(key, roots.clone());
    }
    roots
}

/// Codex config root (`$CODEX_HOME` or `~/.codex`).
pub fn codex_dir() -> PathBuf {
    if let Ok(v) = std::env::var("CODEX_HOME") {
        if !v.is_empty() {
            return PathBuf::from(v);
        }
    }
    home_dir().join(".codex")
}

pub fn codex_sessions_dir() -> PathBuf {
    codex_dir().join("sessions")
}

/// OpenCode data directory (`$OPENCODE_DATA_DIR` / `$OPENCODE_DATA_HOME` / `$XDG_DATA_HOME/opencode` / `~/.local/share/opencode`).
pub fn opencode_dir() -> PathBuf {
    for env in ["OPENCODE_DATA_DIR", "OPENCODE_DATA_HOME"] {
        if let Ok(v) = std::env::var(env) {
            if !v.is_empty() {
                return PathBuf::from(v);
            }
        }
    }
    if let Ok(xdg) = std::env::var("XDG_DATA_HOME") {
        if !xdg.is_empty() {
            return PathBuf::from(xdg).join("opencode");
        }
    }
    home_dir().join(".local").join("share").join("opencode")
}

/// Oh My Pi (`omp`) config root (`$HOME/$OMP_CONFIG_DIR` or `$OMP_HOME` or `~/.omp`).
pub fn omp_dir() -> PathBuf {
    for env in ["OMP_CONFIG_DIR", "PI_CONFIG_DIR"] {
        if let Ok(cfg) = std::env::var(env) {
            if !cfg.is_empty() {
                let cand = home_dir().join(&cfg);
                let pi_root = home_dir().join(".pi");
                if crate::parse_util::normcase_path(&cand.to_string_lossy())
                    != crate::parse_util::normcase_path(&pi_root.to_string_lossy())
                {
                    return cand;
                }
            }
        }
    }
    if let Ok(v) = std::env::var("OMP_HOME") {
        if !v.is_empty() {
            return PathBuf::from(v);
        }
    }
    home_dir().join(".omp")
}

pub fn omp_agent_dir() -> PathBuf {
    for env in ["OMP_CODING_AGENT_DIR", "OMP_AGENT_DIR"] {
        if let Ok(v) = std::env::var(env) {
            if !v.is_empty() {
                return PathBuf::from(v);
            }
        }
    }
    omp_dir().join("agent")
}

pub fn omp_sessions_dir() -> PathBuf {
    let omp_s = omp_agent_dir().join("sessions");
    let pi_s = pi_sessions_dir();
    if crate::parse_util::normcase_path(&omp_s.to_string_lossy())
        == crate::parse_util::normcase_path(&pi_s.to_string_lossy())
    {
        return omp_dir().join("__dedup_shared_with_pi__");
    }
    omp_s
}

/// Pi (`earendil-works/pi`) config root (`~/.pi`).
pub fn pi_dir() -> PathBuf {
    home_dir().join(".pi")
}

pub fn pi_agent_dir() -> PathBuf {
    if let Ok(v) = std::env::var("PI_CODING_AGENT_DIR") {
        if !v.is_empty() {
            return PathBuf::from(v);
        }
    }
    pi_dir().join("agent")
}

pub fn pi_sessions_dir() -> PathBuf {
    pi_agent_dir().join("sessions")
}

/// Antigravity CLI root (`$ANTIGRAVITY_DIR` / `$ANTIGRAVITY_CLI_DIR` / `$GEMINI_CLI_DIR` / `~/.gemini/antigravity-cli`).
pub fn antigravity_dir() -> PathBuf {
    for env in ["ANTIGRAVITY_DIR", "ANTIGRAVITY_CLI_DIR", "GEMINI_CLI_DIR"] {
        if let Ok(v) = std::env::var(env) {
            if !v.is_empty() {
                return PathBuf::from(v);
            }
        }
    }
    home_dir().join(".gemini").join("antigravity-cli")
}

pub fn antigravity_conversations_dir() -> PathBuf {
    antigravity_dir().join("conversations")
}

fn antigravity_env_override() -> bool {
    ["ANTIGRAVITY_DIR", "ANTIGRAVITY_CLI_DIR", "GEMINI_CLI_DIR"]
        .iter()
        .any(|e| std::env::var(e).map(|v| !v.is_empty()).unwrap_or(false))
}

/// All Antigravity data roots (CLI + App + IDE + `~/.config/antigravity` + cc-switch + T3 embedded ACP; excludes `antigravity-backup`).
pub fn antigravity_roots() -> Vec<PathBuf> {
    let mut roots = vec![antigravity_dir()];
    if antigravity_env_override() {
        return roots;
    }
    let home = home_dir();
    for cand in [
        home.join(".gemini").join("antigravity"),
        home.join(".gemini").join("antigravity-ide"),
        home.join(".config").join("antigravity"),
    ] {
        if !roots.contains(&cand) {
            roots.push(cand);
        }
    }
    if let Ok(rd) = fs::read_dir(home.join(".cc-switch").join("agy")) {
        let mut dirs: Vec<PathBuf> = rd.flatten().map(|e| e.path()).filter(|p| p.is_dir()).collect();
        dirs.sort();
        for p in dirs {
            let cand = p.join("antigravity-cli");
            if cand.is_dir() && !roots.contains(&cand) {
                roots.push(cand);
            }
        }
    }
    if let Ok(rd) = fs::read_dir(
        home.join(".t3")
            .join("userdata")
            .join("providers")
            .join("antigravity"),
    ) {
        let mut dirs: Vec<PathBuf> = rd.flatten().map(|e| e.path()).filter(|p| p.is_dir()).collect();
        dirs.sort();
        for p in dirs {
            let cand = p.join("antigravity-acp");
            if cand.is_dir() && !roots.contains(&cand) {
                roots.push(cand);
            }
        }
    }
    roots
}

/// T3 Code statev2 SQLite path (`$T3_STATE_DB` or `~/.t3/userdata/statev2.sqlite`) if present on disk.
pub fn t3_state_db() -> Option<PathBuf> {
    if let Ok(env) = std::env::var("T3_STATE_DB") {
        if !env.is_empty() {
            let p = PathBuf::from(env);
            return if p.is_file() { Some(p) } else { None };
        }
    }
    let cand = home_dir().join(".t3").join("userdata").join("statev2.sqlite");
    if cand.is_file() {
        Some(cand)
    } else {
        None
    }
}

/// Encode a working directory path into Claude's project-hash folder name (`\`, `/`, `.`, `:` -> `-`).
pub fn encode_hash(cwd: &str) -> String {
    let mut out = String::with_capacity(cwd.len());
    for ch in cwd.chars() {
        if HASH_REPLACE.contains(&ch) {
            out.push('-');
        } else {
            out.push(ch);
        }
    }
    out
}

pub fn count_jsonl_recursive(dir: &Path) -> usize {
    let mut count = 0usize;
    let mut stack = vec![dir.to_path_buf()];
    while let Some(cur) = stack.pop() {
        let Ok(rd) = fs::read_dir(&cur) else {
            continue;
        };
        for entry in rd.flatten() {
            let p = entry.path();
            if p.is_dir() {
                stack.push(p);
            } else if p.extension().and_then(|e| e.to_str()) == Some("jsonl") {
                count += 1;
            }
        }
    }
    count
}

/// Return every project-hash directory across all Claude config roots, sorted by `(root_name, hash_name)`.
pub fn list_projects() -> Vec<PathBuf> {
    let mut out: Vec<PathBuf> = Vec::new();
    for root in claude_config_dirs() {
        let base = root.join("projects");
        if !base.is_dir() {
            continue;
        }
        let Ok(rd) = fs::read_dir(&base) else {
            continue;
        };
        let mut children: Vec<PathBuf> = rd.flatten().map(|e| e.path()).filter(|p| p.is_dir()).collect();
        children.sort_by_key(|p| {
            p.file_name()
                .map(|n| n.to_string_lossy().to_lowercase())
                .unwrap_or_default()
        });

        // Only a case collision needs a recursive count. The common case
        // already has an unambiguous directory, regardless of its size.
        let mut groups: BTreeMap<String, Vec<PathBuf>> = BTreeMap::new();
        for d in children {
            let name = d.file_name().unwrap_or_default().to_string_lossy();
            groups.entry(project_hash_key(&name)).or_default().push(d);
        }
        for mut dirs in groups.into_values() {
            if dirs.len() > 1 {
                dirs.sort_by_cached_key(|p| std::cmp::Reverse(count_jsonl_recursive(p)));
            }
            out.push(dirs.remove(0));
        }
    }
    out.sort_by_key(|p| {
        let root_low = p
            .parent()
            .and_then(|x| x.parent())
            .and_then(|x| x.file_name())
            .map(|n| n.to_string_lossy().to_lowercase())
            .unwrap_or_default();
        let name_low = p
            .file_name()
            .map(|n| n.to_string_lossy().to_lowercase())
            .unwrap_or_default();
        (root_low, name_low)
    });
    out
}

/// Convert `YYYY-MM-DD` to epoch ms at local 00:00:00.
pub fn since_date_to_ms(date_str: Option<&str>) -> Option<i64> {
    let s = date_str?.trim();
    if s.is_empty() {
        return None;
    }
    let date = NaiveDate::parse_from_str(s, "%Y-%m-%d").ok()?;
    let naive_dt = date.and_hms_opt(0, 0, 0)?;
    let local_dt = Local
        .from_local_datetime(&naive_dt)
        .earliest()
        .or_else(|| Local.from_local_datetime(&naive_dt).latest())?;
    Some(local_dt.timestamp_millis())
}

fn file_mtime_ms(p: &Path) -> Option<i64> {
    let meta = fs::metadata(p).ok()?;
    let mod_time = meta.modified().ok()?;
    let dur = mod_time.duration_since(UNIX_EPOCH).ok()?;
    Some((dur.as_nanos() / 1_000_000) as i64)
}

pub fn max_mtime_ms<'a, I>(paths: I) -> Option<i64>
where
    I: IntoIterator<Item = &'a PathBuf>,
{
    let mut latest: Option<i64> = None;
    for p in paths {
        if let Some(ms) = file_mtime_ms(p) {
            latest = Some(latest.map_or(ms, |prev| prev.max(ms)));
        }
        let is_sqlite = p
            .extension()
            .and_then(|e| e.to_str())
            .is_some_and(|e| e.eq_ignore_ascii_case("db") || e.eq_ignore_ascii_case("sqlite"));
        if is_sqlite {
            let mut wal_os = p.as_os_str().to_os_string();
            wal_os.push("-wal");
            let wal = PathBuf::from(wal_os);
            if fs::metadata(&wal).map(|m| m.len() > 0).unwrap_or(false) {
                if let Some(ms) = file_mtime_ms(&wal) {
                    latest = Some(latest.map_or(ms, |prev| prev.max(ms)));
                }
            }
        }
    }
    latest
}

/// True if `r` currently has at least one session the analyzer can open.
pub fn project_has_sessions(r: &ProjectRef) -> bool {
    match r.source.as_str() {
        "claude" => {
            let roots = ref_root(r).map(|rt| vec![rt]);
            !crate::readers::claude::discover_jsonl(Some(&r.key), roots.as_deref()).is_empty()
        }
        "codex" | "omp" | "pi" => !r.session_paths.is_empty(),
        "opencode" => !crate::readers::opencode::sessions_for_ref(r).is_empty(),
        "antigravity" => !crate::readers::antigravity::discover_sessions_for_ref(r).is_empty(),
        "t3" => crate::readers::t3_has_sessions(r),
        _ => false,
    }
}

/// Epoch ms of `r`'s most-recent session activity (excluding Claude `journal.jsonl`).
pub fn project_latest_activity_ms(r: &ProjectRef) -> Option<i64> {
    match r.source.as_str() {
        "claude" => {
            let roots = ref_root(r).map(|rt| vec![rt]);
            let files: Vec<PathBuf> =
                crate::readers::claude::discover_jsonl(Some(&r.key), roots.as_deref())
                    .into_iter()
                    .filter(|f| f.file_name().and_then(|n| n.to_str()) != Some("journal.jsonl"))
                    .collect();
            max_mtime_ms(&files)
        }
        "codex" | "omp" | "pi" => max_mtime_ms(&r.session_paths),
        "antigravity" => {
            let sessions = crate::readers::antigravity::discover_sessions_for_ref(r);
            max_mtime_ms(&sessions)
        }
        "opencode" => crate::readers::opencode::latest_activity_ms_for_ref(r),
        "t3" => crate::readers::t3_latest_activity_ms(r),
        _ => None,
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ProjectStatus {
    pub has_sessions: bool,
    pub latest_activity_ms: Option<i64>,
    pub approx_sessions: usize,
}

impl ProjectStatus {
    pub(crate) fn from_count(count: usize, latest: Option<i64>) -> Self {
        Self { has_sessions: count > 0, latest_activity_ms: latest, approx_sessions: count }
    }
}

/// One directory listing per config root, including case aliases on Windows.
/// Resolve symlinks and deduplicate session files exactly as the reader does.
fn claude_project_dirs(root: &Path) -> HashMap<String, Vec<PathBuf>> {
    let mut dirs = HashMap::<String, Vec<PathBuf>>::new();
    if let Ok(rd) = fs::read_dir(root.join("projects")) {
        for entry in rd.flatten() {
            if entry.path().is_dir() {
                let key = project_hash_key(&entry.file_name().to_string_lossy());
                dirs.entry(key).or_default().push(entry.path());
            }
        }
    }
    dirs
}

/// Counts and timestamps come from the same discovery pass. All indexes here
/// are scoped to this call so they never mask changes between refreshes.
pub fn scan_project_summaries(refs: &[ProjectRef]) -> Vec<ProjectStatus> {
    use crate::readers::{antigravity, claude, opencode, t3};
    let mut roots = HashMap::new();
    let mut agy_groups = None;
    let mut t3_dbs = HashMap::new();
    let mut opencode_dbs = HashMap::new();
    refs.iter().map(|r| {
        match r.source.as_str() {
            "claude" => {
                let files = if let Some(root) = ref_root(r).filter(|_| !r.key.is_empty()) {
                    let groups = roots.entry(root.clone()).or_insert_with(|| claude_project_dirs(&root));
                    if let Some(dirs) = groups.get(&project_hash_key(&r.key)) {
                        claude::discover_in_dirs(dirs)
                    } else {
                        claude::discover_jsonl(Some(&r.key), Some(&[root]))
                    }
                } else {
                    let roots = ref_root(r).map(|p| vec![p]);
                    claude::discover_jsonl(Some(&r.key), roots.as_deref())
                };
                let valid = files.iter().filter(|p| p.file_name().and_then(|n| n.to_str()) != Some("journal.jsonl"));
                ProjectStatus {
                    has_sessions: !files.is_empty(),
                    latest_activity_ms: max_mtime_ms(valid.clone()),
                    approx_sessions: valid.filter(|p| !claude::is_subagent(p)).count(),
                }
            }
            "codex" | "omp" | "pi" => ProjectStatus::from_count(
                r.session_paths.len(), max_mtime_ms(&r.session_paths),
            ),
            "antigravity" => {
                let paths = if r.session_paths.is_empty() {
                    let groups = agy_groups.get_or_insert_with(antigravity::workspace_sessions);
                    groups.get(r.cwd.as_deref().unwrap_or("")).map_or(&[][..], Vec::as_slice)
                } else {
                    &r.session_paths
                };
                let sessions = paths.iter().filter(|p| p.is_file());
                ProjectStatus::from_count(sessions.clone().count(), max_mtime_ms(sessions))
            }
            "t3" if r.path.is_some() => {
                let db = r.path.as_deref().unwrap();
                let statuses = t3_dbs.entry(db).or_insert_with(|| t3::project_statuses(db));
                if let Some(statuses) = statuses {
                    return statuses.get(r.key.strip_prefix("t3::").unwrap_or(&r.key)).copied().unwrap_or_default();
                }
                single_database_status(r)
            }
            "opencode" if r.path.is_some() && r.key.splitn(3, "::").count() == 3 => {
                let db = r.path.as_deref().unwrap();
                let statuses = opencode_dbs.entry(db).or_insert_with(|| opencode::project_statuses(db));
                if let Some(status) = statuses.as_ref().and_then(|s| s.get(&r.key)) {
                    return *status;
                }
                single_database_status(r)
            }
            "t3" | "opencode" => single_database_status(r),
            _ => ProjectStatus::default(),
        }
    }).collect()
}

fn single_database_status(r: &ProjectRef) -> ProjectStatus {
    let count = if r.source == "t3" {
        crate::readers::t3::sessions_for_ref(r).len()
    } else {
        crate::readers::opencode::sessions_for_ref(r).len()
    };
    ProjectStatus::from_count(count, project_latest_activity_ms(r))
}

pub fn scan_projects_status(refs: &[ProjectRef]) -> (BTreeSet<usize>, BTreeMap<usize, Option<i64>>) {
    let mut empty = BTreeSet::new();
    let mut activity = BTreeMap::new();
    for (i, status) in scan_project_summaries(refs).into_iter().enumerate() {
        if !status.has_sessions {
            empty.insert(i);
        }
        activity.insert(i, status.latest_activity_ms);
    }
    (empty, activity)
}

static PEEK_CWD_CACHE: Lazy<Mutex<HashMap<PathBuf, (Vec<(String, i128, u64)>, Option<String>)>>> =
    Lazy::new(|| Mutex::new(HashMap::new()));

/// Clear cached Claude project CWD peeks (called by `cache::clear()`).
pub fn reset_peek_cwd_cache() {
    if let Ok(mut guard) = PEEK_CWD_CACHE.lock() {
        guard.clear();
    }
}

fn extract_cwd_from_chunk(text: &str) -> Option<String> {
    let mut search = text;
    while let Some(pos) = search.find("\"cwd\"") {
        let after_key = search[pos + 5..].trim_start();
        if let Some(after_colon) = after_key.strip_prefix(':') {
            let val_start = after_colon.trim_start();
            if val_start.starts_with('"') {
                // Parse the JSON string literal accurately via serde_json
                let mut end_idx = 1usize;
                let bytes = val_start.as_bytes();
                let mut escaped = false;
                while end_idx < bytes.len() {
                    let b = bytes[end_idx];
                    if escaped {
                        escaped = false;
                    } else if b == b'\\' {
                        escaped = true;
                    } else if b == b'"' {
                        if let Ok(parsed) = serde_json::from_str::<String>(&val_start[..=end_idx]) {
                            let trimmed = parsed.trim();
                            if !trimmed.is_empty() {
                                return Some(trimmed.to_string());
                            }
                        }
                        break;
                    }
                    end_idx += 1;
                }
            }
        }
        search = &search[pos + 5..];
    }
    None
}

fn peek_claude_project_cwd(dir: &Path) -> Option<String> {
    use std::io::Read;
    let mut candidates: Vec<(PathBuf, String, i128, u64)> = Vec::new();
    if let Ok(rd) = fs::read_dir(dir) {
        for entry in rd.flatten() {
            let p = entry.path();
            let fname = p
                .file_name()
                .and_then(|s| s.to_str())
                .unwrap_or("")
                .to_string();
            if !fname.ends_with(".jsonl") || fname == "journal.jsonl" {
                continue;
            }
            let Ok(meta) = entry.metadata().and_then(|m| {
                if m.is_symlink() { fs::metadata(&p) } else { Ok(m) }
            }) else {
                continue;
            };
            if meta.is_file() {
                let mt = meta.modified().ok().and_then(|t| t.duration_since(UNIX_EPOCH).ok())
                    .map_or(0, |d| d.as_nanos() as i128);
                candidates.push((p, fname, mt, meta.len()));
            }
        }
    }
    candidates.sort_by(|a, b| b.2.cmp(&a.2).then_with(|| a.1.cmp(&b.1)));
    let sig: Vec<(String, i128, u64)> = candidates
        .iter()
        .take(4)
        .map(|(_, f, mt, sz)| (f.clone(), *mt, *sz))
        .collect();

    if let Ok(guard) = PEEK_CWD_CACHE.lock() {
        if let Some((cached_sig, cached_cwd)) = guard.get(dir) {
            if cached_sig == &sig {
                return cached_cwd.clone();
            }
        }
    }
    let mut found: Option<String> = None;
    for (p, _, _, _) in candidates.iter().take(4) {
        let Ok(f) = fs::File::open(p) else {
            continue;
        };
        let mut buf = Vec::with_capacity(16_384);
        if f.take(16_384).read_to_end(&mut buf).is_ok() {
            let chunk = String::from_utf8_lossy(&buf);
            if let Some(cwd) = extract_cwd_from_chunk(&chunk) {
                found = Some(cwd);
                break;
            }
        }
    }
    if let Ok(mut guard) = PEEK_CWD_CACHE.lock() {
        guard.insert(dir.to_path_buf(), (sig, found.clone()));
    }
    found
}

fn humanize_claude_slug(slug: &str) -> String {
    let trimmed = slug.trim_matches('-');
    if trimmed.is_empty() {
        return slug.to_string();
    }
    if slug.starts_with('-') || slug.contains("--") {
        if let Some(last) = trimmed.rsplit('-').find(|s| !s.is_empty()) {
            return last.to_string();
        }
    }
    slug.to_string()
}

/// Enumerate source-aware `ProjectRef`s (`source` in `"all"`, `"native"`, `"orchestration"`, or a specific source ID).
pub fn list_project_refs(source: &str) -> Vec<ProjectRef> {
    let mut refs: Vec<ProjectRef> = Vec::new();
    let include_native = matches!(source, "all" | "native");
    let include_orch = matches!(source, "all" | "orchestration");

    if include_native || source == "claude" {
        let mut claude_refs = Vec::new();
        for d in list_projects() {
            let name = d
                .file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_default();
            let config_root = d.parent().and_then(|p| p.parent()).map(Path::to_path_buf);
            let cwd = peek_claude_project_cwd(&d);
            let display_name = match cwd.as_deref() {
                Some(c) => {
                    let base = crate::parse_util::basename_of(c);
                    if base.is_empty() {
                        name.clone()
                    } else {
                        base
                    }
                }
                None => humanize_claude_slug(&name),
            };
            claude_refs.push(ProjectRef {
                source: "claude".to_string(),
                key: name,
                display_name,
                cwd,
                path: Some(d),
                session_paths: Vec::new(),
                config_root,
            });
        }
        let mut counts: std::collections::HashMap<String, usize> = std::collections::HashMap::new();
        for r in &claude_refs {
            *counts.entry(r.display_name.to_lowercase()).or_insert(0) += 1;
        }
        for r in &mut claude_refs {
            if counts.get(&r.display_name.to_lowercase()).copied().unwrap_or(0) > 1 {
                if let Some(ref c) = r.cwd {
                    let norm_c = crate::parse_util::norm_path(c);
                    let trimmed = norm_c.trim_end_matches(['/', '\\']);
                    if let Some((parent_part, _)) = trimmed.rsplit_once(['/', '\\']) {
                        let parent = crate::parse_util::basename_of(parent_part);
                        if !parent.is_empty() {
                            r.display_name = format!("{parent}/{}", r.display_name);
                        }
                    }
                }
            }
        }
        refs.extend(claude_refs);
    }
    if include_native || source == "codex" {
        refs.extend(crate::readers::codex::list_project_refs());
    }
    if include_native || source == "opencode" {
        refs.extend(crate::readers::opencode::list_project_refs());
    }
    if include_native || source == "omp" {
        refs.extend(crate::readers::omp::list_project_refs());
    }
    if include_native || source == "pi" {
        refs.extend(crate::readers::pi::list_project_refs());
    }
    if include_native || source == "antigravity" {
        refs.extend(crate::readers::antigravity::list_project_refs());
    }
    if include_orch || source == "t3" {
        refs.extend(crate::readers::t3_list_project_refs());
    }

    refs.sort_by(|a, b| {
        a.source
            .cmp(&b.source)
            .then_with(|| a.display_name.to_lowercase().cmp(&b.display_name.to_lowercase()))
    });
    refs
}

/// Resolve a user-supplied Claude project name/hash to its directory.
pub fn resolve_project(project: &str) -> Option<PathBuf> {
    let dirs = list_projects();
    for d in &dirs {
        if d.file_name().and_then(|n| n.to_str()) == Some(project) {
            return Some(d.clone());
        }
    }
    let want = project_hash_key(project);
    for d in &dirs {
        let name = d
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default();
        if project_hash_key(&name) == want {
            return Some(d.clone());
        }
    }
    let needle = project.to_lowercase();
    let matches: Vec<&PathBuf> = dirs
        .iter()
        .filter(|d| {
            d.file_name()
                .map(|n| n.to_string_lossy().to_lowercase().contains(&needle))
                .unwrap_or(false)
        })
        .collect();
    if matches.len() == 1 {
        return Some(matches[0].clone());
    }
    if matches.len() > 1 {
        let suffix = format!("-{needle}");
        let tail_matches: Vec<&&PathBuf> = matches
            .iter()
            .filter(|d| {
                d.file_name()
                    .map(|n| n.to_string_lossy().to_lowercase().ends_with(&suffix))
                    .unwrap_or(false)
            })
            .collect();
        if tail_matches.len() == 1 {
            return Some((*tail_matches[0]).clone());
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_max_mtime_ms_includes_newer_sqlite_wal() {
        let dir = std::env::temp_dir().join(format!(
            "tcer_paths_wal_test_{}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let db_path = dir.join("conv.db");
        fs::write(&db_path, b"sqlite-main").unwrap();
        let main_ms = max_mtime_ms(&[db_path.clone()]).expect("main mtime");

        std::thread::sleep(std::time::Duration::from_millis(25));
        let wal_path = dir.join("conv.db-wal");
        fs::write(&wal_path, b"wal-frame-bytes").unwrap();
        let with_wal_ms = max_mtime_ms(&[db_path.clone()]).expect("wal mtime");
        assert!(
            with_wal_ms >= main_ms,
            "expected WAL sidecar mtime ({with_wal_ms}) >= main db mtime ({main_ms})"
        );
        let wal_only_ms = file_mtime_ms(&wal_path).expect("wal direct mtime");
        assert_eq!(with_wal_ms, wal_only_ms.max(main_ms));

        let _ = fs::remove_dir_all(&dir);
    }
}

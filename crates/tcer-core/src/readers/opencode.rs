//! OpenCode (`~/.local/share/opencode/opencode.db`) SQLite local-session reader.
//!
//! Ported 1:1 from `tcer/core/opencode_reader.py`:
//! - Multi-directory + Windows WSL (`\\wsl$`, `\\wsl.localhost`) database discovery
//! - Read-only SQLite connections with 5s `busy_timeout`
//! - `session.directory` preference over placeholder `project.worktree` (`/` / `.`)
//! - Recursive `session.parent_id` subagent folding + orphan promotion (`_TOP_LEVEL`)
//! - `tokens_reasoning` folded into billable `output_tokens` + mixed-model residual bucketing
//! - Single-turn vs multi-turn `peak_input_tokens` invariant (`AGENTS.md` #1)
//! - `summary_*` LOC counters priority with `apply_patch` / `filediff` / camelCase tool-part replay fallback

use crate::loc::{merge_session_locs, LocAccumulator, SessionLoc};
use crate::models::{ProjectRef, SessionMeta, TokenUsage, ToolOp, TurnStat};
use crate::parse_util::{as_int, basename_of, first_str};
use crate::paths::{home_dir, opencode_dir};
use crate::pricing;
use crate::readers::{parse_timestamp_ms, truncate_summary};
use once_cell::sync::Lazy;
use regex::Regex;
use rusqlite::types::ValueRef;
use rusqlite::{params, Connection, OpenFlags};
use serde_json::{json, Value};
use std::collections::{HashMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::time::Duration;

pub const NO_PROJECT_KEY: &str = "__opencode_no_project__";
pub const NO_PROJECT_LABEL: &str = "OpenCode 未知项目";

static PATCH_FILE_RE: Lazy<Regex> =
    Lazy::new(|| Regex::new(r"^\*\*\* (Add|Update|Delete) File: (.+?)\s*$").unwrap());
static PATCH_MOVE_RE: Lazy<Regex> =
    Lazy::new(|| Regex::new(r"^\*\*\* Move to: (.+?)\s*$").unwrap());
static PATH_LIKE_NAME_RE: Lazy<Regex> =
    Lazy::new(|| Regex::new(r"^([A-Za-z]:[\\/].*|/.*)$").unwrap());

fn connect_ro(path: &Path) -> rusqlite::Result<Connection> {
    let resolved = fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
    let flags = OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX;
    let con = Connection::open_with_flags(&resolved, flags)
        .or_else(|_| Connection::open(&resolved))?;
    let _ = con.busy_timeout(Duration::from_millis(5000));
    Ok(con)
}

fn has_table(con: &Connection, name: &str) -> bool {
    con.query_row(
        "SELECT 1 FROM sqlite_master WHERE type = 'table' AND name = ?1",
        params![name],
        |_| Ok(()),
    )
    .is_ok()
}

fn has_tables(path: &Path, required: &[&str]) -> bool {
    let Ok(con) = connect_ro(path) else {
        return false;
    };
    required.iter().all(|name| has_table(&con, name))
}

fn dedupe_paths(paths: Vec<PathBuf>) -> Vec<PathBuf> {
    let mut out = Vec::new();
    let mut seen = HashSet::new();
    for d in paths {
        let key = fs::canonicalize(&d).unwrap_or_else(|_| d.clone());
        if seen.insert(key) {
            out.push(d);
        }
    }
    out
}

fn wsl_data_dirs() -> Vec<PathBuf> {
    if !cfg!(windows) {
        return Vec::new();
    }
    let mut dirs = Vec::new();
    let mut seen_distros = HashSet::new();
    let subdirs = [
        PathBuf::from(".local").join("share").join("opencode"),
        PathBuf::from(".opencode"),
    ];
    for prefix in [r"\\wsl$", r"\\wsl.localhost"] {
        let root = PathBuf::from(prefix);
        if !root.is_dir() {
            continue;
        }
        let Ok(rd) = fs::read_dir(&root) else {
            continue;
        };
        for entry in rd.flatten() {
            let distro = entry.path();
            if !distro.is_dir() {
                continue;
            }
            let resolved = fs::canonicalize(&distro).unwrap_or_else(|_| distro.clone());
            if !seen_distros.insert(resolved) {
                continue;
            }
            let home_root = distro.join("home");
            let Ok(users) = fs::read_dir(&home_root) else {
                continue;
            };
            for uentry in users.flatten() {
                let uhome = uentry.path();
                if !uhome.is_dir() {
                    continue;
                }
                for sub in &subdirs {
                    let cand = uhome.join(sub);
                    if cand.is_dir() {
                        dirs.push(cand);
                    }
                }
            }
        }
    }
    dirs
}

pub fn data_dirs() -> Vec<PathBuf> {
    let mut overrides = Vec::new();
    for env in ["OPENCODE_DATA_DIR", "OPENCODE_DATA_HOME"] {
        if let Ok(v) = std::env::var(env) {
            if !v.is_empty() {
                overrides.push(v);
            }
        }
    }
    if !overrides.is_empty() {
        let mut parts = Vec::new();
        for val in overrides {
            for seg in val.split(',') {
                let trimmed = seg.trim();
                if !trimmed.is_empty() {
                    parts.push(PathBuf::from(trimmed));
                }
            }
        }
        return dedupe_paths(parts);
    }

    let home = home_dir();
    let mut dirs = vec![opencode_dir()];
    if let Ok(xdg) = std::env::var("XDG_DATA_HOME") {
        if !xdg.is_empty() {
            dirs.push(PathBuf::from(xdg).join("opencode"));
        }
    }
    dirs.push(home.join(".local").join("share").join("opencode"));
    dirs.push(home.join(".opencode"));
    if let Ok(local_app) = std::env::var("LOCALAPPDATA") {
        if !local_app.is_empty() {
            let la = PathBuf::from(local_app);
            dirs.push(la.join("opencode"));
            dirs.push(la.join("opencode").join("data"));
        }
    }
    if let Ok(appdata) = std::env::var("APPDATA") {
        if !appdata.is_empty() {
            let ad = PathBuf::from(appdata);
            dirs.push(ad.join("opencode"));
            dirs.push(ad.join("opencode").join("data"));
        }
    }
    dirs.extend(wsl_data_dirs());
    dedupe_paths(dirs)
}

fn collect_db_candidates(dir: &Path, require_opencode_prefix_for_db: bool, out: &mut Vec<PathBuf>) {
    let Ok(rd) = fs::read_dir(dir) else {
        return;
    };
    for entry in rd.flatten() {
        let p = entry.path();
        if !p.is_file() {
            continue;
        }
        let Some(name) = p.file_name().and_then(|n| n.to_str()) else {
            continue;
        };
        let is_sqlite = name.ends_with(".sqlite") || name.ends_with(".sqlite3");
        let is_db = if require_opencode_prefix_for_db {
            name.starts_with("opencode") && name.ends_with(".db")
        } else {
            name.ends_with(".db")
        };
        if is_db || is_sqlite {
            out.push(p);
        }
    }
}

/// Discover candidate OpenCode SQLite databases containing a `session` table.
pub fn discover_databases() -> Vec<PathBuf> {
    let mut out = Vec::new();
    let mut seen = HashSet::new();
    for base in data_dirs() {
        if !base.is_dir() {
            continue;
        }
        let mut candidates = Vec::new();
        collect_db_candidates(&base, true, &mut candidates);
        let storage = base.join("storage");
        if storage.is_dir() {
            collect_db_candidates(&storage, false, &mut candidates);
        }
        candidates.sort();
        for p in candidates {
            let rp = fs::canonicalize(&p).unwrap_or_else(|_| p.clone());
            if !seen.contains(&rp) && has_tables(&p, &["session"]) {
                seen.insert(rp);
                out.push(p);
            }
        }
    }
    out
}

fn is_useless_worktree(path: Option<&str>) -> bool {
    let Some(p) = path.map(str::trim).filter(|s| !s.is_empty()) else {
        return true;
    };
    let replaced = p.replace('\\', "/");
    matches!(replaced.as_str(), "/" | "\\" | "." | "./")
}

fn effective_cwd(session_dir: Option<&str>, project_worktree: Option<&str>) -> Option<String> {
    if let Some(sd) = session_dir {
        if !is_useless_worktree(Some(sd)) {
            return Some(sd.to_string());
        }
    }
    if let Some(pw) = project_worktree {
        if !is_useless_worktree(Some(pw)) {
            return Some(pw.to_string());
        }
    }
    session_dir
        .filter(|s| !s.is_empty())
        .or_else(|| project_worktree.filter(|s| !s.is_empty()))
        .map(str::to_string)
}

pub fn make_project_key(db_name: &str, project_id: &str, cwd: Option<&str>) -> String {
    format!("{}::{}::{}", db_name, project_id, cwd.unwrap_or(""))
}

pub fn parse_project_key(key: &str) -> (String, Option<String>) {
    if key.contains("::") {
        let parts: Vec<&str> = key.splitn(3, "::").collect();
        if parts.len() >= 3 {
            let pid = if parts[1].is_empty() {
                NO_PROJECT_KEY.to_string()
            } else {
                parts[1].to_string()
            };
            let cwd = if parts[2].is_empty() {
                None
            } else {
                Some(parts[2].to_string())
            };
            return (pid, cwd);
        }
        if parts.len() == 2 {
            let pid = if parts[1].is_empty() {
                NO_PROJECT_KEY.to_string()
            } else {
                parts[1].to_string()
            };
            return (pid, None);
        }
    }
    if let Some((_, rest)) = key.split_once(':') {
        let pid = if rest.is_empty() {
            NO_PROJECT_KEY.to_string()
        } else {
            rest.to_string()
        };
        return (pid, None);
    }
    (key.to_string(), None)
}

fn display_name(name: Option<&str>, cwd: Option<&str>) -> String {
    if let Some(n) = name.map(str::trim).filter(|s| !s.is_empty()) {
        if PATH_LIKE_NAME_RE.is_match(n) {
            let base = basename_of(n);
            return if base.is_empty() { n.to_string() } else { base };
        }
        return n.to_string();
    }
    if let Some(c) = cwd.filter(|s| !s.is_empty()) {
        let base = basename_of(c);
        return if base.is_empty() { c.to_string() } else { base };
    }
    NO_PROJECT_LABEL.to_string()
}

fn cell_to_json(v: ValueRef<'_>) -> Value {
    match v {
        ValueRef::Null => Value::Null,
        ValueRef::Integer(i) => json!(i),
        ValueRef::Real(f) => json!(f),
        ValueRef::Text(b) => Value::String(String::from_utf8_lossy(b).into_owned()),
        ValueRef::Blob(b) => Value::String(String::from_utf8_lossy(b).into_owned()),
    }
}

fn row_to_map(row: &rusqlite::Row<'_>, col_names: &[String]) -> HashMap<String, Value> {
    let mut map = HashMap::with_capacity(col_names.len());
    for (idx, name) in col_names.iter().enumerate() {
        if let Ok(vref) = row.get_ref(idx) {
            map.insert(name.clone(), cell_to_json(vref));
        }
    }
    map
}

fn parse_json_col(val: Option<&Value>) -> Value {
    match val {
        Some(v @ (Value::Object(_) | Value::Array(_))) => v.clone(),
        Some(Value::String(s)) if !s.is_empty() => {
            serde_json::from_str::<Value>(s).unwrap_or_else(|_| json!({}))
        }
        _ => json!({}),
    }
}

fn row_project_identity(
    pid_opt: Option<&str>,
    sdir_opt: Option<&str>,
    pwt_opt: Option<&str>,
) -> (String, Option<String>) {
    let project_id = pid_opt
        .filter(|s| !s.is_empty())
        .unwrap_or(NO_PROJECT_KEY)
        .to_string();
    let cwd = effective_cwd(sdir_opt, pwt_opt);
    (project_id, cwd)
}

fn row_matches_ref_target(
    target_pid: &str,
    target_cwd: Option<&str>,
    has_key_delimiter: bool,
    row_pid_opt: Option<&str>,
    row_sdir_opt: Option<&str>,
    row_pwt_opt: Option<&str>,
) -> bool {
    let (row_pid, row_cwd) = row_project_identity(row_pid_opt, row_sdir_opt, row_pwt_opt);
    if !target_pid.is_empty() && row_pid != target_pid {
        return false;
    }
    if has_key_delimiter {
        row_cwd.as_deref().unwrap_or("") == target_cwd.unwrap_or("")
    } else if let Some(tc) = target_cwd.filter(|c| !is_useless_worktree(Some(c))) {
        row_cwd.as_deref() == Some(tc)
    } else {
        true
    }
}

/// Enumerate OpenCode projects across all discovered databases.
pub fn list_project_refs() -> Vec<ProjectRef> {
    let mut refs: Vec<ProjectRef> = Vec::new();
    let mut seen_idx: HashMap<(PathBuf, String), usize> = HashMap::new();
    for db in discover_databases() {
        let Ok(con) = connect_ro(&db) else {
            continue;
        };
        let has_proj = has_table(&con, "project");
        let sql = if has_proj {
            "SELECT s.project_id, s.directory AS session_dir, p.worktree AS project_worktree, \
             p.name AS project_name, COUNT(*) AS n \
             FROM session s LEFT JOIN project p ON p.id = s.project_id \
             WHERE (s.parent_id IS NULL OR s.parent_id NOT IN (SELECT id FROM session)) \
             GROUP BY s.project_id, s.directory, p.worktree, p.name \
             ORDER BY s.directory"
        } else {
            "SELECT COALESCE(project_id, directory, '__opencode_no_project__') AS project_id, \
             directory AS session_dir, NULL AS project_worktree, NULL AS project_name, COUNT(*) AS n \
             FROM session \
             WHERE (parent_id IS NULL OR parent_id NOT IN (SELECT id FROM session)) \
             GROUP BY project_id, directory ORDER BY directory"
        };
        let Ok(mut stmt) = con.prepare(sql) else {
            continue;
        };
        let db_name = db
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_else(|| "opencode.db".to_string());
        let rows_iter = stmt.query_map([], |row| {
            let pid: Option<String> = row.get(0).ok();
            let sdir: Option<String> = row.get(1).ok();
            let pwt: Option<String> = row.get(2).ok();
            let pname: Option<String> = row.get(3).ok();
            Ok((pid, sdir, pwt, pname))
        });
        let Ok(rows) = rows_iter else {
            continue;
        };
        for item in rows.flatten() {
            let (pid_opt, sdir_opt, pwt_opt, pname_opt) = item;
            let (project_id, cwd) =
                row_project_identity(pid_opt.as_deref(), sdir_opt.as_deref(), pwt_opt.as_deref());
            let use_pname = pname_opt
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty() && !matches!(s.to_lowercase().as_str(), "global" | "default"));
            let label_src = use_pname.or(cwd.as_deref());
            let key = make_project_key(&db_name, &project_id, cwd.as_deref());
            let disp = display_name(label_src, cwd.as_deref());
            let dedup_key = (db.clone(), key.clone());
            if let Some(&existing_i) = seen_idx.get(&dedup_key) {
                if refs[existing_i].display_name == NO_PROJECT_LABEL && disp != NO_PROJECT_LABEL {
                    refs[existing_i].display_name = disp;
                }
                if refs[existing_i].cwd.is_none() && cwd.is_some() {
                    refs[existing_i].cwd = cwd;
                }
                continue;
            }
            seen_idx.insert(dedup_key, refs.len());
            refs.push(ProjectRef {
                source: "opencode".to_string(),
                key,
                display_name: disp,
                cwd,
                path: Some(db.clone()),
                session_paths: Vec::new(),
                config_root: None,
            });
        }
    }
    refs
}

pub fn resolve_project(project: &str) -> Option<ProjectRef> {
    let refs = list_project_refs();
    for r in &refs {
        if r.key == project {
            return Some(r.clone());
        }
    }
    let needle = project.to_lowercase();
    let matches: Vec<&ProjectRef> = refs
        .iter()
        .filter(|r| {
            r.key.to_lowercase().contains(&needle)
                || r.display_name.to_lowercase().contains(&needle)
                || r.cwd
                    .as_ref()
                    .map(|c| c.to_lowercase().contains(&needle))
                    .unwrap_or(false)
        })
        .collect();
    if matches.len() == 1 {
        Some(matches[0].clone())
    } else {
        None
    }
}

/// Compute all sidebar counts and timestamps with one read-only statement.
/// Use the same root selection, project identity and timestamp parser as the
/// individual readers, including orphaned sessions and global projects.
pub(crate) fn project_statuses(db: &Path) -> Option<HashMap<String, crate::paths::ProjectStatus>> {
    let con = connect_ro(db).ok()?;
    let sql = if has_table(&con, "project") {
        "SELECT s.project_id, s.directory, p.worktree, s.time_created, s.id \
         FROM session s LEFT JOIN project p ON p.id = s.project_id \
         WHERE (s.parent_id IS NULL OR s.parent_id NOT IN (SELECT id FROM session))"
    } else {
        "SELECT COALESCE(project_id, directory, '__opencode_no_project__'), directory, NULL, time_created, id \
         FROM session WHERE (parent_id IS NULL OR parent_id NOT IN (SELECT id FROM session))"
    };
    let mut stmt = con.prepare(sql).ok()?;
    let mut rows = stmt.query([]).ok()?;
    let mut result = HashMap::<String, crate::paths::ProjectStatus>::new();
    let name = db.file_name()?.to_str()?;
    while let Some(row) = rows.next().ok()? {
        let pid: Option<String> = row.get(0).ok();
        let dir: Option<String> = row.get(1).ok();
        let tree: Option<String> = row.get(2).ok();
        let (project, cwd) = row_project_identity(pid.as_deref(), dir.as_deref(), tree.as_deref());
        let key = make_project_key(name, &project, cwd.as_deref());
        let status = result.entry(key).or_default();
        row.get::<_, String>(4).ok()?;
        status.has_sessions = true;
        status.approx_sessions += 1;
        let ts = cell_to_json(row.get_ref(3).ok()?);
        status.latest_activity_ms = status.latest_activity_ms.max(parse_timestamp_ms(Some(&ts)));
    }
    Some(result)
}

pub fn sessions_for_ref(r: &ProjectRef) -> Vec<String> {
    let Some(db_path) = r.path.as_deref() else {
        return Vec::new();
    };
    let Ok(con) = connect_ro(db_path) else {
        return Vec::new();
    };
    let has_key_delim = r.key.split("::").count() >= 3;
    let (project_id, key_cwd) = parse_project_key(&r.key);
    let cwd = key_cwd.as_deref().or(r.cwd.as_deref());
    let has_proj = has_table(&con, "project");

    let sql = if has_proj {
        "SELECT s.id, s.project_id, s.directory, p.worktree \
         FROM session s LEFT JOIN project p ON p.id = s.project_id \
         WHERE (s.parent_id IS NULL OR s.parent_id NOT IN (SELECT id FROM session)) \
         ORDER BY s.time_created, s.id"
    } else {
        "SELECT id, COALESCE(project_id, directory, '__opencode_no_project__'), directory, NULL \
         FROM session \
         WHERE (parent_id IS NULL OR parent_id NOT IN (SELECT id FROM session)) \
         ORDER BY time_created, id"
    };
    let Ok(mut stmt) = con.prepare(sql) else {
        return Vec::new();
    };
    let Ok(rows) = stmt.query_map([], |row| {
        Ok((
            row.get::<_, String>(0)?,
            row.get::<_, Option<String>>(1).ok().flatten(),
            row.get::<_, Option<String>>(2).ok().flatten(),
            row.get::<_, Option<String>>(3).ok().flatten(),
        ))
    }) else {
        return Vec::new();
    };

    let mut ids = Vec::new();
    for (id, rpid, rsdir, rpwt) in rows.flatten() {
        if row_matches_ref_target(
            &project_id,
            cwd,
            has_key_delim,
            rpid.as_deref(),
            rsdir.as_deref(),
            rpwt.as_deref(),
        ) {
            ids.push(id);
        }
    }
    ids
}

pub fn sessions_for_project(project: &str) -> Vec<String> {
    resolve_project(project)
        .map(|r| sessions_for_ref(&r))
        .unwrap_or_default()
}

pub fn latest_activity_ms_for_ref(r: &ProjectRef) -> Option<i64> {
    let db_path = r.path.as_deref()?;
    let con = connect_ro(db_path).ok()?;
    let has_key_delim = r.key.split("::").count() >= 3;
    let (project_id, key_cwd) = parse_project_key(&r.key);
    let cwd = key_cwd.as_deref().or(r.cwd.as_deref());
    let has_proj = has_table(&con, "project");

    let sql = if has_proj {
        "SELECT s.project_id, s.directory, p.worktree, s.time_created \
         FROM session s LEFT JOIN project p ON p.id = s.project_id \
         WHERE (s.parent_id IS NULL OR s.parent_id NOT IN (SELECT id FROM session))"
    } else {
        "SELECT COALESCE(project_id, directory, '__opencode_no_project__'), directory, NULL, time_created \
         FROM session \
         WHERE (parent_id IS NULL OR parent_id NOT IN (SELECT id FROM session))"
    };
    let mut stmt = con.prepare(sql).ok()?;
    let rows = stmt
        .query_map([], |row| {
            Ok((
                row.get::<_, Option<String>>(0).ok().flatten(),
                row.get::<_, Option<String>>(1).ok().flatten(),
                row.get::<_, Option<String>>(2).ok().flatten(),
                cell_to_json(row.get_ref(3)?),
            ))
        })
        .ok()?;
    let mut best: Option<i64> = None;
    for (rpid, rsdir, rpwt, ts_val) in rows.flatten() {
        if row_matches_ref_target(
            &project_id,
            cwd,
            has_key_delim,
            rpid.as_deref(),
            rsdir.as_deref(),
            rpwt.as_deref(),
        ) {
            if let Some(ms) = parse_timestamp_ms(Some(&ts_val)) {
                best = Some(best.map_or(ms, |b| b.max(ms)));
            }
        }
    }
    best
}

pub fn latest_activity_ms(project: &str) -> Option<i64> {
    resolve_project(project).and_then(|r| latest_activity_ms_for_ref(&r))
}

fn fetch_single_row_map(
    con: &Connection,
    sql: &str,
    session_id: &str,
) -> Option<HashMap<String, Value>> {
    let mut stmt = con.prepare(sql).ok()?;
    let cols: Vec<String> = stmt.column_names().into_iter().map(str::to_string).collect();
    stmt.query_row(params![session_id], |row| Ok(row_to_map(row, &cols)))
        .ok()
}

fn fetch_rows_maps(
    con: &Connection,
    sql: &str,
    session_id: &str,
) -> Vec<HashMap<String, Value>> {
    let Ok(mut stmt) = con.prepare(sql) else {
        return Vec::new();
    };
    let cols: Vec<String> = stmt.column_names().into_iter().map(str::to_string).collect();
    let Ok(rows) = stmt.query_map(params![session_id], |row| Ok(row_to_map(row, &cols))) else {
        return Vec::new();
    };
    rows.flatten().collect()
}

fn permission_label(perm: &Value) -> Option<String> {
    if let Some(s) = perm.as_str() {
        return Some(s.to_string());
    }
    if let Some(m) = perm.as_object() {
        for key in ["mode", "type", "name"] {
            if let Some(s) = m.get(key).and_then(|v| v.as_str()) {
                return Some(s.to_string());
            }
        }
    }
    None
}

pub fn read_session_meta(db_path: &Path, session_id: &str) -> Option<SessionMeta> {
    let con = connect_ro(db_path).ok()?;
    let sql = if has_table(&con, "project") {
        "SELECT s.*, p.worktree AS project_worktree, p.name AS project_name \
         FROM session s LEFT JOIN project p ON p.id = s.project_id WHERE s.id = ?1"
    } else {
        "SELECT s.*, NULL AS project_worktree, NULL AS project_name FROM session s WHERE s.id = ?1"
    };
    let row = fetch_single_row_map(&con, sql, session_id)?;
    let model_json = parse_json_col(row.get("model"));
    let provider = model_json.as_object().and_then(|m| {
        first_str(&[
            m.get("providerID").and_then(|v| v.as_str()),
            m.get("provider_id").and_then(|v| v.as_str()),
        ])
        .map(str::to_string)
    });
    let perm_json = match row.get("permission") {
        Some(Value::String(s)) => serde_json::from_str::<Value>(s)
            .unwrap_or_else(|_| Value::String(s.clone())),
        Some(v) => v.clone(),
        None => Value::Null,
    };
    let title = row
        .get("title")
        .and_then(|v| v.as_str())
        .filter(|s| !s.is_empty())
        .map(str::to_string);
    let cwd = first_str(&[
        row.get("directory").and_then(|v| v.as_str()),
        row.get("project_worktree").and_then(|v| v.as_str()),
    ])
    .map(str::to_string);
    let cli_version = row
        .get("version")
        .and_then(|v| v.as_str())
        .filter(|s| !s.is_empty())
        .map(str::to_string);
    let is_subagent = row
        .get("parent_id")
        .map(|v| !v.is_null() && v.as_str() != Some(""))
        .unwrap_or(false);

    Some(SessionMeta {
        session_id: Some(session_id.to_string()),
        cwd,
        title,
        path: db_path.to_path_buf(),
        is_subagent,
        entrypoint: Some("opencode".to_string()),
        source: "opencode".to_string(),
        cli_version,
        model_provider: provider,
        approval_policy: permission_label(&perm_json),
        ..SessionMeta::default()
    })
}

pub fn subagent_ids(db_path: &Path, session_id: &str) -> Vec<String> {
    let Ok(con) = connect_ro(db_path) else {
        return Vec::new();
    };
    descendant_ids(&con, session_id)
}

fn descendant_ids(con: &Connection, session_id: &str) -> Vec<String> {
    let sql = "WITH RECURSIVE d(id) AS ( \
                 SELECT id FROM session WHERE parent_id = ?1 \
                 UNION \
                 SELECT s.id FROM session s JOIN d ON s.parent_id = d.id \
               ) \
               SELECT s.id FROM session s JOIN d ON s.id = d.id \
               ORDER BY s.time_created, s.id";
    let Ok(mut stmt) = con.prepare(sql) else {
        return Vec::new();
    };
    let Ok(rows) = stmt.query_map(params![session_id], |row| row.get::<_, String>(0)) else {
        return Vec::new();
    };
    rows.flatten()
        .filter(|id| id != session_id)
        .collect()
}

pub fn aggregate_usage(db_path: &Path, session_id: &str) -> Option<TokenUsage> {
    let mut u = aggregate_single(db_path, session_id, false)?;
    for child in subagent_ids(db_path, session_id) {
        if let Some(cu) = aggregate_single(db_path, &child, true) {
            u = u.merge(&cu);
        }
    }
    Some(u)
}

fn session_model_key(row: &HashMap<String, Value>) -> String {
    let model = parse_json_col(row.get("model"));
    if let Some(m) = model.as_object() {
        let provider = first_str(&[
            m.get("providerID").and_then(|v| v.as_str()),
            m.get("provider_id").and_then(|v| v.as_str()),
        ]);
        let mid = first_str(&[
            m.get("id").and_then(|v| v.as_str()),
            m.get("modelID").and_then(|v| v.as_str()),
            m.get("model_id").and_then(|v| v.as_str()),
        ]);
        if let (Some(p), Some(id_s)) = (provider, mid) {
            return pricing::normalize(&format!("{p}/{id_s}"));
        }
        if let Some(id_s) = mid {
            return pricing::normalize(id_s);
        }
    }
    String::new()
}

fn message_model_key(data: &Value) -> String {
    let Some(m) = data.as_object() else {
        return String::new();
    };
    let provider = first_str(&[
        m.get("providerID").and_then(|v| v.as_str()),
        m.get("provider_id").and_then(|v| v.as_str()),
    ]);
    let mid = first_str(&[
        m.get("modelID").and_then(|v| v.as_str()),
        m.get("model_id").and_then(|v| v.as_str()),
        m.get("model").and_then(|v| v.as_str()),
    ]);
    if let (Some(p), Some(id_s)) = (provider, mid) {
        return pricing::normalize(&format!("{p}/{id_s}"));
    }
    mid.map(pricing::normalize).unwrap_or_default()
}

fn is_user_text_part(data: &Value) -> bool {
    let Some(m) = data.as_object() else {
        return false;
    };
    if m.get("type").and_then(|v| v.as_str()) != Some("text") {
        return false;
    }
    let truthy = |v: Option<&Value>| match v {
        None | Some(Value::Null) => false,
        Some(Value::Bool(b)) => *b,
        Some(Value::Number(n)) => n.as_i64().unwrap_or(0) != 0,
        Some(Value::String(s)) => !s.is_empty(),
        _ => true,
    };
    if truthy(m.get("synthetic")) || truthy(m.get("ignored")) {
        return false;
    }
    m.get("text")
        .and_then(|v| v.as_str())
        .map(|s| !s.trim().is_empty())
        .unwrap_or(false)
}

pub fn aggregate_single(db_path: &Path, session_id: &str, is_subagent: bool) -> Option<TokenUsage> {
    let con = connect_ro(db_path).ok()?;
    let session = fetch_single_row_map(&con, "SELECT * FROM session WHERE id = ?1", session_id)?;
    let messages = if has_table(&con, "message") {
        fetch_rows_maps(
            &con,
            "SELECT * FROM message WHERE session_id = ?1 ORDER BY time_created, id",
            session_id,
        )
    } else {
        Vec::new()
    };
    let raw_parts = if has_table(&con, "part") {
        fetch_rows_maps(
            &con,
            "SELECT * FROM part WHERE session_id = ?1 ORDER BY time_created, id",
            session_id,
        )
    } else {
        Vec::new()
    };

    let mut u = TokenUsage::default();
    u.started_at = parse_timestamp_ms(session.get("time_created"));
    u.ended_at = parse_timestamp_ms(session.get("time_updated")).or(u.started_at);
    if let (Some(s), Some(e)) = (u.started_at, u.ended_at) {
        if s != 0 && e != 0 {
            u.session_duration_ms = Some((e - s).max(0));
        }
    }

    let model_key = session_model_key(&session);
    if !model_key.is_empty() {
        u.models.insert(model_key.clone());
    }

    if let Some(rev) = session.get("revert").filter(|v| !v.is_null()) {
        let rev_str = match rev {
            Value::String(s) => s.trim().to_string(),
            other => other.to_string(),
        };
        if !matches!(rev_str.as_str(), "" | "null" | "{}" | "[]") {
            u.revert_events += 1;
        }
    }

    if let Some(cost_val) = session.get("cost") {
        let reported = cost_val
            .as_f64()
            .or_else(|| cost_val.as_str().and_then(|s| s.parse::<f64>().ok()))
            .unwrap_or(0.0);
        if reported > 0.0 {
            u.reported_cost_usd = Some(reported);
        }
    }

    let parts: Vec<(HashMap<String, Value>, Value)> = raw_parts
        .into_iter()
        .map(|p| {
            let d = parse_json_col(p.get("data"));
            (p, d)
        })
        .collect();

    let question_messages: HashSet<String> = parts
        .iter()
        .filter(|(_, d)| is_user_text_part(d))
        .filter_map(|(p, _)| val_to_id_str(p.get("message_id")))
        .collect();

    let mut turn_by_message: HashMap<String, i64> = HashMap::new();
    let mut user_turn_by_message: HashMap<String, i64> = HashMap::new();
    let mut msg_bucket_order: Vec<String> = Vec::new();
    let mut msg_buckets: HashMap<String, [i64; 4]> = HashMap::new();
    let mut assistant_seen = 0i64;

    for msg in &messages {
        let data = parse_json_col(msg.get("data"));
        let raw_role = msg
            .get("data")
            .and_then(|v| v.as_str())
            .filter(|&s| s == "user" || s == "assistant");
        let role = first_str(&[data.get("role").and_then(|v| v.as_str()), raw_role]).unwrap_or("");
        let mid = val_to_id_str(msg.get("id")).unwrap_or_default();

        if role == "user" {
            if !is_subagent && question_messages.contains(&mid) {
                u.user_msgs += 1;
            }
        } else if role == "assistant" {
            assistant_seen += 1;
            turn_by_message.insert(mid.clone(), assistant_seen - 1);
            user_turn_by_message.insert(mid.clone(), u.user_msgs);
            let mk_msg = message_model_key(&data);
            let mkey = if !mk_msg.is_empty() {
                mk_msg
            } else {
                model_key.clone()
            };
            if !mkey.is_empty() {
                u.models.insert(mkey.clone());
            }
            if let Some(tok) = data.get("tokens").and_then(|v| v.as_object()) {
                let cache = tok.get("cache").and_then(|v| v.as_object());
                let cr = cache.and_then(|c| c.get("read")).map(as_int).unwrap_or(0);
                let cw = cache.and_then(|c| c.get("write")).map(as_int).unwrap_or(0);
                let inp = tok.get("input").map(as_int).unwrap_or(0);
                let step_in = inp + cr + cw;
                if step_in > 0 {
                    u.peak_input_tokens = u.peak_input_tokens.max(step_in);
                }
                let out = tok.get("output").map(as_int).unwrap_or(0)
                    + tok.get("reasoning").map(as_int).unwrap_or(0);
                if let Some(mt) = data.get("time").and_then(|v| v.as_object()) {
                    let completed = mt.get("completed").map(as_int).unwrap_or(0);
                    if completed > 0 {
                        let created = mt.get("created").map(as_int).unwrap_or(0);
                        let streamed = mt.get("streamed").map(as_int).unwrap_or(0);
                        let end = if streamed > created {
                            streamed
                        } else {
                            completed
                        };
                        if created > 0 && end > created {
                            u.add_est_gen_sample(out, Some(end - created));
                        }
                    }
                }
                if inp + cr + cw + out > 0 && !mkey.is_empty() {
                    if !msg_buckets.contains_key(&mkey) {
                        msg_bucket_order.push(mkey.clone());
                    }
                    let b = msg_buckets.entry(mkey).or_insert([0; 4]);
                    b[0] += inp;
                    b[1] += cw;
                    b[2] += cr;
                    b[3] += out;
                }
            }
        }
    }

    // Add session-level tokens (`tokens_reasoning` folded into `output_tokens`)
    let i = session.get("tokens_input").map(as_int).unwrap_or(0);
    let o_visible = session.get("tokens_output").map(as_int).unwrap_or(0);
    let cr = session.get("tokens_cache_read").map(as_int).unwrap_or(0);
    let cw = session.get("tokens_cache_write").map(as_int).unwrap_or(0);
    let reasoning = session.get("tokens_reasoning").map(as_int).unwrap_or(0);
    let o = o_visible + reasoning;
    u.input_tokens += i;
    u.output_tokens += o;
    u.cache_read_input_tokens += cr;
    u.cache_creation_input_tokens += cw;
    u.reasoning_output_tokens += reasoning;
    if i + o + cr + cw != 0 {
        u.assistant_msgs = u.assistant_msgs.max(1);
        if msg_buckets.len() > 1 {
            let mut rem = [i, cw, cr, o];
            for mk in &msg_bucket_order {
                if let Some(b) = msg_buckets.get(mk) {
                    let take = [
                        b[0].min(rem[0].max(0)),
                        b[1].min(rem[1].max(0)),
                        b[2].min(rem[2].max(0)),
                        b[3].min(rem[3].max(0)),
                    ];
                    if take.iter().any(|&v| v > 0) {
                        u.bucket(mk).add(take[0], take[1], take[2], take[3], 0);
                    }
                    for idx in 0..4 {
                        rem[idx] = (rem[idx] - take[idx]).max(0);
                    }
                }
            }
            if rem.iter().any(|&v| v != 0) {
                let fallback_mk = if !model_key.is_empty() {
                    model_key.as_str()
                } else {
                    msg_bucket_order[0].as_str()
                };
                u.bucket(fallback_mk).add(rem[0], rem[1], rem[2], rem[3], 0);
            }
        } else {
            u.bucket(&model_key).add(i, cw, cr, o, 0);
        }
    }
    if assistant_seen > 0 {
        u.assistant_msgs = u.assistant_msgs.max(assistant_seen);
    }

    let mut call_to_tool: HashMap<String, String> = HashMap::new();
    for (part, data) in &parts {
        let ptype = first_str(&[
            data.get("type").and_then(|v| v.as_str()),
            data.get("kind").and_then(|v| v.as_str()),
        ])
        .unwrap_or("");
        let mid = val_to_id_str(part.get("message_id")).unwrap_or_default();
        let turn = turn_by_message
            .get(&mid)
            .copied()
            .unwrap_or_else(|| (assistant_seen - 1).max(0));

        match ptype {
            "reasoning" => {
                u.thinking_count += 1;
                if let Some(t) = data.get("time").and_then(|v| v.as_object()) {
                    let start = t.get("start").map(as_int).unwrap_or(0);
                    let end = t.get("end").map(as_int).unwrap_or(0);
                    if start > 0 && end > start {
                        u.reasoning_ms_total += end - start;
                    }
                }
            }
            "file" => {
                if data
                    .get("mime")
                    .and_then(|v| v.as_str())
                    .map(|m| m.to_lowercase().starts_with("image/"))
                    .unwrap_or(false)
                {
                    u.image_count += 1;
                }
            }
            "tool" | "tool-invocation" | "tool-call" => {
                let name = first_str(&[
                    data.get("tool").and_then(|v| v.as_str()),
                    data.get("toolName").and_then(|v| v.as_str()),
                    data.get("name").and_then(|v| v.as_str()),
                    data.get("title").and_then(|v| v.as_str()),
                ])
                .unwrap_or("Tool");
                let (tool, path) = classify_tool(name, data);
                *u.tool_calls.entry(tool.clone()).or_insert(0) += 1;
                u.tool_ops.push(ToolOp::new(turn, tool.clone(), path));
                if let Some(cid) = first_str(&[
                    data.get("callID").and_then(|v| v.as_str()),
                    data.get("call_id").and_then(|v| v.as_str()),
                    data.get("toolCallId").and_then(|v| v.as_str()),
                    data.get("id").and_then(|v| v.as_str()),
                ]) {
                    call_to_tool.insert(cid.to_string(), tool.clone());
                }
                if part_is_error(data) {
                    u.tool_errors += 1;
                    *u.tool_errors_by_tool.entry(tool).or_insert(0) += 1;
                }
            }
            "tool-result" | "tool-output" => {
                let cid = first_str(&[
                    data.get("callID").and_then(|v| v.as_str()),
                    data.get("call_id").and_then(|v| v.as_str()),
                    data.get("toolCallId").and_then(|v| v.as_str()),
                ])
                .unwrap_or("");
                let tool = call_to_tool
                    .get(cid)
                    .cloned()
                    .unwrap_or_else(|| "Tool".to_string());
                if part_is_error(data) {
                    u.tool_errors += 1;
                    *u.tool_errors_by_tool.entry(tool).or_insert(0) += 1;
                }
            }
            "step-finish" | "step_finish" => {
                if let Some(tok) = data.get("tokens").and_then(|v| v.as_object()) {
                    let si = tok.get("input").map(as_int).unwrap_or(0);
                    let so = tok.get("output").map(as_int).unwrap_or(0)
                        + tok.get("reasoning").map(as_int).unwrap_or(0);
                    let cache = tok.get("cache").and_then(|v| v.as_object());
                    let scr = cache.and_then(|c| c.get("read")).map(as_int).unwrap_or(0);
                    let scw = cache.and_then(|c| c.get("write")).map(as_int).unwrap_or(0);
                    let step_in = si + scr + scw;
                    if step_in > 0 {
                        u.peak_input_tokens = u.peak_input_tokens.max(step_in);
                    }
                    if si + so + scr + scw > 0 {
                        let ut = user_turn_by_message
                            .get(&mid)
                            .copied()
                            .unwrap_or(u.user_msgs);
                        u.turn_stats.push(TurnStat {
                            turn,
                            ts: parse_timestamp_ms(part.get("time_created")),
                            input_tokens: si,
                            cache_write: scw,
                            cache_read: scr,
                            output_tokens: so,
                            duration_ms: None,
                            tool_calls: 0,
                            errors: 0,
                            model: model_key.clone(),
                            user_turn: Some(if ut > 0 { ut } else { 1 }),
                        });
                    }
                }
            }
            "compaction" => {
                u.compaction_count += 1;
            }
            _ => {}
        }
    }

    // Backfill session totals from `step-finish` parts when session-level summary columns are 0
    if i + o + cr + cw == 0 && !u.turn_stats.is_empty() {
        let mut s_in = 0i64;
        let mut s_cw = 0i64;
        let mut s_cr = 0i64;
        let mut s_out = 0i64;
        for ts in &u.turn_stats {
            s_in += ts.input_tokens;
            s_cw += ts.cache_write;
            s_cr += ts.cache_read;
            s_out += ts.output_tokens;
        }
        if s_in + s_cw + s_cr + s_out > 0 {
            u.input_tokens += s_in;
            u.cache_creation_input_tokens += s_cw;
            u.cache_read_input_tokens += s_cr;
            u.output_tokens += s_out;
            u.assistant_msgs = u.assistant_msgs.max(1);
            u.bucket(&model_key).add(s_in, s_cw, s_cr, s_out, 0);
        }
    }

    if u.peak_input_tokens <= 0 && u.total_input() > 0 && u.assistant_msgs <= 1 {
        u.peak_input_tokens = u.total_input();
    }

    Some(u)
}

fn val_to_id_str(v: Option<&Value>) -> Option<String> {
    match v? {
        Value::Null => None,
        Value::String(s) => Some(s.clone()),
        other => Some(other.to_string()),
    }
}

pub fn read_user_messages_timed(db_path: &Path, session_id: &str) -> Vec<(String, Option<i64>)> {
    let Ok(con) = connect_ro(db_path) else {
        return Vec::new();
    };
    if !has_table(&con, "message") {
        return Vec::new();
    }
    let rows = fetch_rows_maps(
        &con,
        "SELECT m.data AS message_data, p.data AS part_data, m.time_created AS message_time \
         FROM message m LEFT JOIN part p ON p.message_id = m.id \
         WHERE m.session_id = ?1 ORDER BY m.time_created, p.id",
        session_id,
    );
    let mut messages = Vec::new();
    for row in rows {
        let msg_data = parse_json_col(row.get("message_data"));
        let raw_role = row
            .get("message_data")
            .and_then(|v| v.as_str())
            .filter(|&s| s == "user" || s == "assistant");
        let role = msg_data
            .get("role")
            .and_then(|v| v.as_str())
            .or(raw_role)
            .unwrap_or("");
        if role != "user" {
            continue;
        }
        let part_data = parse_json_col(row.get("part_data"));
        if is_user_text_part(&part_data) {
            if let Some(txt) = part_data.get("text").and_then(|v| v.as_str()) {
                messages.push((
                    truncate_summary(txt.trim(), 500),
                    parse_timestamp_ms(row.get("message_time")),
                ));
            }
        }
    }
    messages
}

pub fn read_user_messages(db_path: &Path, session_id: &str) -> Vec<String> {
    read_user_messages_timed(db_path, session_id)
        .into_iter()
        .map(|(t, _)| t)
        .collect()
}

pub fn read_conversation(db_path: &Path, session_id: &str) -> Vec<Value> {
    let Ok(con) = connect_ro(db_path) else {
        return Vec::new();
    };
    if !has_table(&con, "message") || !has_table(&con, "part") {
        return Vec::new();
    }
    let msg_rows = fetch_rows_maps(
        &con,
        "SELECT id, data FROM message WHERE session_id = ?1 ORDER BY time_created, id",
        session_id,
    );
    let part_rows = fetch_rows_maps(
        &con,
        "SELECT message_id, data, time_created, id FROM part WHERE session_id = ?1 ORDER BY time_created, id",
        session_id,
    );

    let mut role_by_msg: HashMap<String, String> = HashMap::new();
    for m in msg_rows {
        let data = parse_json_col(m.get("data"));
        let raw_role = m
            .get("data")
            .and_then(|v| v.as_str())
            .filter(|&s| s == "user" || s == "assistant");
        let role = first_str(&[data.get("role").and_then(|v| v.as_str()), raw_role])
            .unwrap_or("assistant");
        if let Some(id_s) = val_to_id_str(m.get("id")) {
            role_by_msg.insert(id_s, role.to_string());
        }
    }

    let mut convo = Vec::new();
    for part in part_rows {
        let data = parse_json_col(part.get("data"));
        let ptype = first_str(&[
            data.get("type").and_then(|v| v.as_str()),
            data.get("kind").and_then(|v| v.as_str()),
        ])
        .unwrap_or("");
        let mid = val_to_id_str(part.get("message_id")).unwrap_or_default();
        let role = role_by_msg
            .get(&mid)
            .map(|s| s.as_str())
            .unwrap_or("assistant");
        let ts = parse_timestamp_ms(part.get("time_created"));

        match ptype {
            "text" => {
                if role == "user" && !is_user_text_part(&data) {
                    continue;
                }
                if let Some(txt) = data
                    .get("text")
                    .and_then(|v| v.as_str())
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                {
                    convo.push(json!({
                        "role": role,
                        "type": "text",
                        "text": txt,
                        "ts": ts,
                    }));
                }
            }
            "reasoning" => {
                if let Some(txt) = first_str(&[
                    data.get("text").and_then(|v| v.as_str()),
                    data.get("reasoning").and_then(|v| v.as_str()),
                    data.get("content").and_then(|v| v.as_str()),
                ])
                .map(str::trim)
                .filter(|s| !s.is_empty())
                {
                    convo.push(json!({
                        "role": "assistant",
                        "type": "thinking",
                        "text": txt,
                        "ts": ts,
                    }));
                }
            }
            "tool" | "tool-invocation" | "tool-call" => {
                let name = first_str(&[
                    data.get("tool").and_then(|v| v.as_str()),
                    data.get("toolName").and_then(|v| v.as_str()),
                    data.get("name").and_then(|v| v.as_str()),
                    data.get("title").and_then(|v| v.as_str()),
                ])
                .unwrap_or("Tool");
                let (tool, _) = classify_tool(name, &data);
                let call_id = first_str(&[
                    data.get("callID").and_then(|v| v.as_str()),
                    data.get("call_id").and_then(|v| v.as_str()),
                    data.get("toolCallId").and_then(|v| v.as_str()),
                    data.get("id").and_then(|v| v.as_str()),
                ]);
                let norm_inp = normalize_tool_input(&data);
                let inp = if norm_inp.as_object().map_or(false, |m| !m.is_empty()) {
                    norm_inp
                } else {
                    data.get("input")
                        .filter(|v| v.is_object())
                        .or_else(|| data.get("args").filter(|v| v.is_object()))
                        .cloned()
                        .unwrap_or_else(|| json!({}))
                };
                convo.push(json!({
                    "role": "assistant",
                    "type": "tool_use",
                    "name": tool,
                    "id": call_id,
                    "input": inp,
                    "ts": ts,
                }));
                if let Some(st) = data.get("state").and_then(|v| v.as_object()) {
                    let status = st.get("status").and_then(|v| v.as_str()).unwrap_or("");
                    if matches!(status, "completed" | "error") {
                        let res = if status == "completed" {
                            st.get("output")
                        } else {
                            st.get("error")
                        };
                        let text = match res {
                            Some(Value::String(s)) => s.clone(),
                            Some(other) => serde_json::to_string(other).unwrap_or_default(),
                            None => "null".to_string(),
                        };
                        convo.push(json!({
                            "role": "tool",
                            "type": "tool_result",
                            "tool_use_id": call_id,
                            "is_error": status == "error",
                            "text": text,
                            "ts": ts,
                        }));
                    }
                }
            }
            "tool-result" | "tool-output" => {
                let call_id = first_str(&[
                    data.get("callID").and_then(|v| v.as_str()),
                    data.get("call_id").and_then(|v| v.as_str()),
                    data.get("toolCallId").and_then(|v| v.as_str()),
                ]);
                let out = data
                    .get("output")
                    .filter(|v| !v.is_null())
                    .or_else(|| data.get("result").filter(|v| !v.is_null()))
                    .or_else(|| data.get("content"));
                let text = match out {
                    Some(Value::String(s)) => s.clone(),
                    Some(other) => serde_json::to_string(other).unwrap_or_default(),
                    None => "null".to_string(),
                };
                convo.push(json!({
                    "role": "tool",
                    "type": "tool_result",
                    "tool_use_id": call_id,
                    "is_error": part_is_error(&data),
                    "text": text,
                    "ts": ts,
                }));
            }
            _ => {}
        }
    }
    convo
}

pub fn loc_scan(db_path: &Path, session_id: &str) -> Option<(SessionLoc, bool)> {
    let (own, mut signal) = loc_scan_single(db_path, session_id)?;
    let children = subagent_ids(db_path, session_id);
    if children.is_empty() {
        return Some((own, signal));
    }
    let mut slocs = vec![own];
    for child in children {
        if let Some((sl, sig)) = loc_scan_single(db_path, &child) {
            slocs.push(sl);
            signal = signal || sig;
        }
    }
    Some((merge_session_locs(&slocs), signal))
}

pub fn loc_scan_single(db_path: &Path, session_id: &str) -> Option<(SessionLoc, bool)> {
    let con = connect_ro(db_path).ok()?;
    let row = fetch_single_row_map(&con, "SELECT * FROM session WHERE id = ?1", session_id)?;
    let parts = if has_table(&con, "part") {
        fetch_rows_maps(
            &con,
            "SELECT data FROM part WHERE session_id = ?1 ORDER BY time_created, id",
            session_id,
        )
    } else {
        Vec::new()
    };

    let added = row.get("summary_additions").map(as_int).unwrap_or(0);
    let deleted = row.get("summary_deletions").map(as_int).unwrap_or(0);
    let files = row.get("summary_files").map(as_int).unwrap_or(0);
    if added != 0 || deleted != 0 || files != 0 {
        let diffs = parse_json_col(row.get("summary_diffs"));
        let mut edit_counts = std::collections::BTreeMap::new();
        if let Some(arr) = diffs.as_array() {
            for item in arr {
                if let Some(m) = item.as_object() {
                    if let Some(p) = first_str(&[
                        m.get("path").and_then(|v| v.as_str()),
                        m.get("file").and_then(|v| v.as_str()),
                        m.get("filename").and_then(|v| v.as_str()),
                    ]) {
                        *edit_counts.entry(p.to_string()).or_insert(0) += 1;
                    }
                }
            }
        }
        let high_churn_files = edit_counts.values().filter(|&&c| c >= 3).count() as i64;
        return Some((
            SessionLoc {
                added,
                deleted,
                unseen_writes: 0,
                rework_deleted: 0,
                high_churn_files,
                file_edit_counts: edit_counts,
                ..SessionLoc::default()
            },
            true,
        ));
    }

    let mut acc = LocAccumulator::new();
    let mut saw_edit = false;
    for part in parts {
        let data = parse_json_col(part.get("data"));
        let ptype = first_str(&[
            data.get("type").and_then(|v| v.as_str()),
            data.get("kind").and_then(|v| v.as_str()),
        ])
        .unwrap_or("");
        if !matches!(ptype, "tool" | "tool-invocation" | "tool-call") {
            continue;
        }
        let Some(name) = first_str(&[
            data.get("tool").and_then(|v| v.as_str()),
            data.get("toolName").and_then(|v| v.as_str()),
            data.get("name").and_then(|v| v.as_str()),
            data.get("title").and_then(|v| v.as_str()),
        ]) else {
            continue;
        };
        let (tool, _) = classify_tool(name, &data);
        if !matches!(
            tool.as_str(),
            "Write" | "Edit" | "MultiEdit" | "NotebookEdit"
        ) {
            continue;
        }
        saw_edit = true;
        let status = data
            .get("state")
            .and_then(|v| v.as_object())
            .and_then(|st| st.get("status"))
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .to_lowercase();
        if !matches!(status.as_str(), "" | "completed") {
            continue;
        }
        for (call_name, inp, is_new) in edit_calls(name, &tool, &data) {
            acc.on_tool_use(&call_name, &inp, None);
            if is_new && call_name == "Write" {
                let fp = inp.get("file_path").and_then(|v| v.as_str()).unwrap_or("");
                acc.note_write_original(fp, "");
            }
        }
    }
    Some((acc.finish(), saw_edit))
}

pub fn session_loc_full(db_path: &Path, session_id: &str) -> SessionLoc {
    loc_scan(db_path, session_id)
        .map(|(sl, _)| sl)
        .unwrap_or_default()
}

pub fn has_loc_signal(db_path: &Path, session_id: &str) -> bool {
    loc_scan(db_path, session_id)
        .map(|(_, sig)| sig)
        .unwrap_or(false)
}

fn synthetic_lines(n: i64) -> String {
    if n <= 0 {
        String::new()
    } else {
        "x\n".repeat(n as usize)
    }
}

fn parse_patch_text(text: Option<&Value>) -> Vec<(String, String, i64, i64)> {
    let Some(s) = text.and_then(|v| v.as_str()) else {
        return Vec::new();
    };
    let mut out: Vec<(String, String, i64, i64)> = Vec::new();
    for raw_line in s.lines() {
        let line = raw_line.trim_end_matches('\r');
        if let Some(caps) = PATCH_FILE_RE.captures(line) {
            let op = caps
                .get(1)
                .map(|m| m.as_str().to_lowercase())
                .unwrap_or_default();
            let fp = caps.get(2).map(|m| m.as_str().to_string()).unwrap_or_default();
            out.push((fp, op, 0, 0));
            continue;
        }
        let Some(last) = out.last_mut() else {
            continue;
        };
        if let Some(mv) = PATCH_MOVE_RE.captures(line) {
            if let Some(m) = mv.get(1) {
                last.0 = m.as_str().to_string();
            }
        } else if line.starts_with('+') {
            last.2 += 1;
        } else if line.starts_with('-') {
            last.3 += 1;
        }
    }
    out
}

fn edit_calls(raw_name: &str, tool: &str, data: &Value) -> Vec<(String, Value, bool)> {
    let state = data.get("state").and_then(|v| v.as_object());
    let meta = state
        .and_then(|s| s.get("metadata"))
        .and_then(|v| v.as_object());
    let lower = raw_name.trim().to_lowercase();

    if matches!(lower.as_str(), "apply_patch" | "patch") {
        let mut entries: Vec<(String, String, i64, i64)> = Vec::new();
        if let Some(files) = meta
            .and_then(|m| m.get("files"))
            .and_then(|v| v.as_array())
            .filter(|a| !a.is_empty())
        {
            for f in files {
                let Some(fm) = f.as_object() else {
                    continue;
                };
                if let Some(fp) = first_str(&[
                    fm.get("movePath").and_then(|v| v.as_str()),
                    fm.get("filePath").and_then(|v| v.as_str()),
                    fm.get("relativePath").and_then(|v| v.as_str()),
                ]) {
                    let ftype = fm
                        .get("type")
                        .and_then(|v| v.as_str())
                        .unwrap_or("update")
                        .to_string();
                    entries.push((
                        fp.to_string(),
                        ftype,
                        fm.get("additions").map(as_int).unwrap_or(0),
                        fm.get("deletions").map(as_int).unwrap_or(0),
                    ));
                }
            }
        } else {
            let patch_txt = state
                .and_then(|s| s.get("input"))
                .and_then(|v| v.as_object())
                .and_then(|inp| inp.get("patchText"));
            entries = parse_patch_text(patch_txt);
        }

        let mut calls = Vec::new();
        for (fp, ftype, adds, dels) in entries {
            if ftype == "add" {
                calls.push((
                    "Write".to_string(),
                    json!({"file_path": fp, "content": synthetic_lines(adds)}),
                    true,
                ));
            } else {
                calls.push((
                    "Edit".to_string(),
                    json!({
                        "file_path": fp,
                        "new_string": synthetic_lines(adds),
                        "old_string": synthetic_lines(dels),
                    }),
                    false,
                ));
            }
        }
        return calls;
    }

    let inp = normalize_tool_input(data);
    if tool == "Edit" {
        if let Some(fd) = meta
            .and_then(|m| m.get("filediff"))
            .and_then(|v| v.as_object())
        {
            if fd.contains_key("additions") || fd.contains_key("deletions") {
                if let Some(fp) = first_str(&[
                    fd.get("file").and_then(|v| v.as_str()),
                    inp.get("file_path").and_then(|v| v.as_str()),
                ]) {
                    return vec![(
                        "Edit".to_string(),
                        json!({
                            "file_path": fp,
                            "new_string": synthetic_lines(fd.get("additions").map(as_int).unwrap_or(0)),
                            "old_string": synthetic_lines(fd.get("deletions").map(as_int).unwrap_or(0)),
                        }),
                        false,
                    )];
                }
            }
        }
    }

    let is_new = tool == "Write"
        && meta
            .and_then(|m| m.get("exists"))
            .and_then(|v| v.as_bool())
            == Some(false);
    vec![(tool.to_string(), inp, is_new)]
}

pub fn classify_tool(name: &str, data: &Value) -> (String, String) {
    let lower = name.trim().to_lowercase();
    let path = path_hint(data);
    let mapped = match lower.as_str() {
        "read" | "view" => Some("Read"),
        "write" | "create" => Some("Write"),
        "edit" | "patch" | "apply_patch" => Some("Edit"),
        "grep" | "search" => Some("Grep"),
        "glob" | "list" | "ls" => Some("Glob"),
        "bash" | "terminal" | "shell" | "pwsh" | "powershell" | "cmd" | "run" | "execute" => {
            Some("Bash")
        }
        "todowrite" | "todo_write" => Some("TodoWrite"),
        "todoread" | "todo_read" => Some("TodoRead"),
        "webfetch" | "web_fetch" => Some("WebFetch"),
        "websearch" | "web_search" => Some("WebSearch"),
        "question" | "askuserquestion" => Some("AskUserQuestion"),
        "task" | "subagent" => Some("Task"),
        "skill" => Some("Skill"),
        _ => None,
    };
    if let Some(m) = mapped {
        return (m.to_string(), path);
    }
    for canon in [
        "Read",
        "Edit",
        "Write",
        "Grep",
        "Glob",
        "Bash",
        "Task",
        "WebSearch",
        "WebFetch",
        "TodoWrite",
    ] {
        if lower == canon.to_lowercase() {
            return (canon.to_string(), path);
        }
    }
    (name.to_string(), path)
}

fn path_hint(data: &Value) -> String {
    let Some(m) = data.as_object() else {
        return String::new();
    };
    for key in [
        "path",
        "file",
        "filePath",
        "filepath",
        "file_path",
        "filename",
        "directory",
        "cwd",
    ] {
        if let Some(val) = m.get(key).and_then(|v| v.as_str()).filter(|s| !s.is_empty()) {
            return val.to_string();
        }
    }
    if let Some(inp) = m.get("input").filter(|v| v.is_object()) {
        let p = path_hint(inp);
        if !p.is_empty() {
            return p;
        }
    }
    if let Some(st) = m.get("state").filter(|v| v.is_object()) {
        return path_hint(st);
    }
    String::new()
}

fn normalize_tool_input(data: &Value) -> Value {
    let raw_obj = data
        .get("state")
        .and_then(|v| v.as_object())
        .and_then(|s| s.get("input"))
        .and_then(|v| v.as_object())
        .or_else(|| data.get("input").and_then(|v| v.as_object()))
        .or_else(|| data.get("args").and_then(|v| v.as_object()))
        .or_else(|| data.as_object());
    let Some(raw) = raw_obj else {
        return json!({});
    };
    let mut out = raw.clone();
    let fp = first_str(&[
        raw.get("file_path").and_then(|v| v.as_str()),
        raw.get("filePath").and_then(|v| v.as_str()),
        raw.get("filepath").and_then(|v| v.as_str()),
        raw.get("path").and_then(|v| v.as_str()),
        raw.get("file").and_then(|v| v.as_str()),
        raw.get("filename").and_then(|v| v.as_str()),
        data.get("path").and_then(|v| v.as_str()),
        data.get("filePath").and_then(|v| v.as_str()),
    ]);
    if let Some(p) = fp {
        out.insert("file_path".to_string(), Value::String(p.to_string()));
    }
    if !out.contains_key("old_string") {
        if let Some(v) = raw.get("oldString") {
            out.insert("old_string".to_string(), v.clone());
        }
    }
    if !out.contains_key("new_string") {
        if let Some(v) = raw.get("newString") {
            out.insert("new_string".to_string(), v.clone());
        }
    }
    if !out.contains_key("content") {
        for k in ["contents", "text", "code"] {
            if let Some(s) = raw.get(k).and_then(|v| v.as_str()) {
                out.insert("content".to_string(), Value::String(s.to_string()));
                break;
            }
        }
    }
    Value::Object(out)
}

fn json_truthy(v: Option<&Value>) -> bool {
    match v {
        None | Some(Value::Null) => false,
        Some(Value::Bool(b)) => *b,
        Some(Value::Number(n)) => n.as_f64().map_or(false, |f| f != 0.0),
        Some(Value::String(s)) => !s.is_empty(),
        Some(Value::Array(a)) => !a.is_empty(),
        Some(Value::Object(m)) => !m.is_empty(),
    }
}

fn part_is_error(data: &Value) -> bool {
    let Some(m) = data.as_object() else {
        return false;
    };
    if json_truthy(m.get("error")) || json_truthy(m.get("isError")) || json_truthy(m.get("is_error"))
    {
        return true;
    }
    if let Some(state) = m.get("state") {
        if let Some(sm) = state.as_object() {
            let st = first_str(&[
                sm.get("status").and_then(|v| v.as_str()),
                sm.get("state").and_then(|v| v.as_str()),
            ])
            .unwrap_or("")
            .to_lowercase();
            if matches!(st.as_str(), "error" | "failed" | "failure") {
                return true;
            }
            if json_truthy(sm.get("error")) {
                return true;
            }
            return false;
        }
        if let Some(s) = state.as_str() {
            if matches!(s.to_lowercase().as_str(), "error" | "failed" | "failure") {
                return true;
            }
        }
    }
    let st = m
        .get("status")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .to_lowercase();
    matches!(st.as_str(), "error" | "failed" | "failure")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_opencode_mixed_directory_and_null_partition() {
        let tmp = std::env::temp_dir().join(format!(
            "tcer_opencode_partition_test_{}.db",
            std::process::id()
        ));
        let _ = fs::remove_file(&tmp);
        {
            let con = Connection::open(&tmp).unwrap();
            con.execute_batch(
                "CREATE TABLE project (id TEXT PRIMARY KEY, worktree TEXT, name TEXT);
                 CREATE TABLE session (
                     id TEXT PRIMARY KEY,
                     project_id TEXT,
                     parent_id TEXT,
                     directory TEXT,
                     time_created INTEGER,
                     tokens_input INTEGER,
                     tokens_output INTEGER,
                     tokens_cache_read INTEGER,
                     tokens_cache_write INTEGER,
                     tokens_reasoning INTEGER
                 );
                 CREATE TABLE message (id TEXT PRIMARY KEY, session_id TEXT, time_created INTEGER, data TEXT);
                 CREATE TABLE part (id TEXT PRIMARY KEY, session_id TEXT, message_id TEXT, time_created INTEGER, data TEXT);",
            )
            .unwrap();
            con.execute(
                "INSERT INTO project (id, worktree, name) VALUES ('p1', '/repo/alpha', 'alpha'), ('p2', '/repo/alpha', 'alpha-fork')",
                [],
            )
            .unwrap();
            con.execute(
                "INSERT INTO session (id, project_id, parent_id, directory, time_created, tokens_input, tokens_output, tokens_cache_read, tokens_cache_write, tokens_reasoning)
                 VALUES
                 ('s1', 'p1', NULL, '/repo/alpha', 1000, 500, 200, 0, 0, 0),
                 ('s2', 'p1', NULL, NULL,          2000, 300, 100, 0, 0, 0),
                 ('s3', 'p2', NULL, '/repo/alpha', 3000, 900, 400, 0, 0, 0);",
                [],
            )
            .unwrap();
            // Mixed-model reverted session s1: message sums exceed session summary (500 in, 200 out)
            con.execute(
                "INSERT INTO message (id, session_id, time_created, data) VALUES
                 ('m1', 's1', 1001, '{\"role\":\"assistant\",\"modelID\":\"claude-opus-4-6\",\"tokens\":{\"input\":400,\"output\":150}}'),
                 ('m2', 's1', 1002, '{\"role\":\"assistant\",\"modelID\":\"claude-sonnet-4-6\",\"tokens\":{\"input\":400,\"output\":150}}');",
                [],
            )
            .unwrap();
        }

        let db_name = tmp.file_name().unwrap().to_string_lossy().into_owned();
        let pref_p1 = ProjectRef {
            source: "opencode".to_string(),
            key: make_project_key(&db_name, "p1", Some("/repo/alpha")),
            display_name: "alpha".to_string(),
            cwd: Some("/repo/alpha".to_string()),
            path: Some(tmp.clone()),
            session_paths: Vec::new(),
            config_root: None,
        };
        let pref_p2 = ProjectRef {
            source: "opencode".to_string(),
            key: make_project_key(&db_name, "p2", Some("/repo/alpha")),
            display_name: "alpha-fork".to_string(),
            cwd: Some("/repo/alpha".to_string()),
            path: Some(tmp.clone()),
            session_paths: Vec::new(),
            config_root: None,
        };
        assert_eq!(sessions_for_ref(&pref_p1), vec!["s1", "s2"]);
        assert_eq!(sessions_for_ref(&pref_p2), vec!["s3"]);

        let u1 = aggregate_usage(&tmp, "s1").unwrap();
        let sum_in: i64 = u1.per_model.values().map(|b| b.input_tokens).sum();
        let sum_out: i64 = u1.per_model.values().map(|b| b.output_tokens).sum();
        assert_eq!(sum_in, 500);
        assert_eq!(sum_out, 200);

        let _ = fs::remove_file(&tmp);
    }
}

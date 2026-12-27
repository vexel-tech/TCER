//! Session and project deletion SSOT (`core/delete.py` port, `AGENTS.md` #47).
//!
//! Four modes (`official` / `physical` / `hidden` / `unsupported`), Devin removed:
//! - `claude` project-level: `official` -> `claude purge -y <cwd>` (strips `CLAUDE_CONFIG_DIR`
//!   when targeting canonical `~/.claude`, sets it on custom roots).
//! - `claude` single-session: `physical` -> `<sid>.jsonl` + `<sid>/` + `file-history/<sid>/` +
//!   `tasks/<sid>/` + `debug/<sid>.txt` (never touches `session-env/` or `shell-snapshots/`).
//! - `codex`: `official` -> `codex delete --force <uuid>` (fallback: thread-family rollouts + `.zst` + `session_index.jsonl`).
//! - `antigravity` CLI root (`~/.gemini/antigravity-cli`): `official` -> `agy conversations clean --yes <ids...>`
//!   batched `<= 200`, preserving `brain/` per official behavior, requeueing `not found` up to 3 times.
//! - `antigravity` non-CLI roots (Desktop App / IDE / T3 embedded ACP / cc-switch): `unsupported`.
//! - `omp` / `pi`: `physical` -> `<stem>.jsonl` + `<stem>/` + `history.db` rows.
//! - `opencode`: `physical` -> RW SQLite transaction cascading descendants + `event`/`event_sequence`.
//! - `t3`: `hidden` -> `hidden_store` (`tcer_hidden.json`).

use std::collections::{HashMap, HashSet, VecDeque};
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::Duration;

use once_cell::sync::Lazy;
use regex::Regex;
use rusqlite::{Connection, OpenFlags, params_from_iter};
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::app_dirs::atomic_write;
use crate::hidden_store;
use crate::models::{ProjectRef, SessionMeta};
use crate::parse_util::normcase_path;
use crate::paths;
use crate::readers::{antigravity, claude, codex, omp, opencode, pi, t3};

pub const OFFICIAL: &str = "official";
pub const PHYSICAL: &str = "physical";
pub const HIDDEN: &str = "hidden";
pub const UNSUPPORTED: &str = "unsupported";

const AGY_BATCH: usize = 200;
const AGY_RETRIES: usize = 3;

static UNKNOWN_SUBCOMMAND_RE: Lazy<Regex> = Lazy::new(|| {
    Regex::new(
        r"(?i)unknown command|unknown subcommand|unrecognized subcommand|invalid subcommand|unrecognized command|unknown option|unknown shorthand",
    )
    .expect("valid regex")
});

static UUID_RE: Lazy<Regex> = Lazy::new(|| {
    Regex::new(r"^[0-9a-fA-F]{8}-[0-9a-fA-F]{4}-[0-9a-fA-F]{4}-[0-9a-fA-F]{4}-[0-9a-fA-F]{12}$")
        .expect("valid regex")
});
static UUID_FIND_RE: Lazy<Regex> = Lazy::new(|| {
    Regex::new(r"[0-9a-fA-F]{8}-[0-9a-fA-F]{4}-[0-9a-fA-F]{4}-[0-9a-fA-F]{4}-[0-9a-fA-F]{12}")
        .expect("valid regex")
});

static CMD_META_RE: Lazy<Regex> = Lazy::new(|| Regex::new(r"[&|<>^()]").expect("valid regex"));
static CMD_UNPASSABLE_RE: Lazy<Regex> =
    Lazy::new(|| Regex::new(r#"[%"\r\n]"#).expect("valid regex"));

static OMP_SID_RE: Lazy<Regex> = Lazy::new(|| {
    Regex::new(r"_([0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12})\.jsonl$")
        .expect("valid regex")
});

static AGY_DELETED_RE: Lazy<Regex> =
    Lazy::new(|| Regex::new(r"(?i)Deleted\s+(\d+)\s+conversation").expect("valid regex"));
static AGY_NOT_FOUND_RE: Lazy<Regex> =
    Lazy::new(|| Regex::new(r#"(?i)conversation\s+"([^"]+)"\s+not\s+found"#).expect("valid regex"));
static CLAUDE_PURGE_MISS_RE: Lazy<Regex> =
    Lazy::new(|| Regex::new(r"(?i)No Claude Code project data found").expect("valid regex"));

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct SessionIdentity {
    pub source: String,
    pub key: String,
    pub path: Option<PathBuf>,
    pub title: String,
    pub project: String,
    pub config_root: Option<PathBuf>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct DeleteResult {
    pub source: String,
    pub mode: String,
    pub key: String,
    pub removed: Vec<PathBuf>,
    pub rows: usize,
    pub warnings: Vec<String>,
    pub children: usize,
    pub backend: String,
    pub command: String,
    pub reason: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct DeleteError {
    pub key: String,
    pub message: String,
}

// ---------------------------------------------------------------------------
// CLI resolution & Windows .cmd shim safety
// ---------------------------------------------------------------------------

pub fn which_cli(name: &str) -> Option<String> {
    let path_var = std::env::var_os("PATH")?;
    #[cfg(windows)]
    let exts: Vec<String> = std::env::var("PATHEXT")
        .unwrap_or_else(|_| ".COM;.EXE;.BAT;.CMD".to_string())
        .split(';')
        .filter(|s| !s.is_empty())
        .map(|s| s.to_string())
        .collect();
    #[cfg(not(windows))]
    let exts: Vec<String> = vec![String::new()];

    for dir in std::env::split_paths(&path_var) {
        if dir.as_os_str().is_empty() {
            continue;
        }
        let direct = dir.join(name);
        if is_executable_file(&direct) {
            return Some(direct.to_string_lossy().into_owned());
        }
        for ext in &exts {
            if !ext.is_empty() {
                let cand = dir.join(format!("{name}{ext}"));
                if is_executable_file(&cand) {
                    return Some(cand.to_string_lossy().into_owned());
                }
            }
        }
    }
    None
}

fn is_executable_file(p: &Path) -> bool {
    let Ok(md) = fs::metadata(p) else {
        return false;
    };
    if !md.is_file() {
        return false;
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        md.permissions().mode() & 0o111 != 0
    }
    #[cfg(not(unix))]
    {
        true
    }
}

fn same_dir(a: Option<&Path>, b: Option<&Path>) -> bool {
    let (Some(pa), Some(pb)) = (a, b) else {
        return false;
    };
    normcase_path(&pa.to_string_lossy()) == normcase_path(&pb.to_string_lossy())
}

fn cmd_name(exe: &str) -> String {
    let fname = exe.rsplit(['/', '\\']).next().unwrap_or(exe);
    match fname.rsplit_once('.') {
        Some((stem, _)) if !stem.is_empty() => stem.to_string(),
        _ => fname.to_string(),
    }
}

pub fn display_command(argv: &[String]) -> String {
    if argv.is_empty() {
        return String::new();
    }
    let mut parts = vec![cmd_name(&argv[0])];
    for a in &argv[1..] {
        if a.contains(' ') {
            parts.push(format!("\"{a}\""));
        } else {
            parts.push(a.clone());
        }
    }
    parts.join(" ")
}

pub fn is_cmd_shim(exe: &str) -> bool {
    let low = exe.to_lowercase();
    low.ends_with(".cmd") || low.ends_with(".bat")
}

pub fn cmd_shim_command_line(argv: &[String]) -> String {
    let quoted: Vec<String> = argv
        .iter()
        .map(|a| {
            let trimmed = a.trim_end_matches('\\');
            let trailing_bs = a.len() - trimmed.len();
            format!("\"{}{}\"", a, "\\".repeat(trailing_bs))
        })
        .collect();
    let comspec = std::env::var("COMSPEC")
        .ok()
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "cmd.exe".to_string());
    format!("{comspec} /d /v:off /s /c \"{}\"", quoted.join(" "))
}

pub fn official_unpassable(argv: &[String]) -> String {
    let Some(first) = argv.first() else {
        return String::new();
    };
    if !is_cmd_shim(first) {
        return String::new();
    }
    for a in argv {
        if CMD_UNPASSABLE_RE.is_match(a) {
            return format!(
                "{} 是 npm 的 .cmd 垫片，路径或参数里的 % 或引号没法安全传给 cmd.exe",
                cmd_name(first)
            );
        }
    }
    String::new()
}

#[derive(Debug)]
enum OfficialExecErr {
    Unpassable(String),
    Io(String),
}

fn run_official(
    argv: &[String],
    env_override: Option<&HashMap<String, String>>,
) -> Result<(i32, String), OfficialExecErr> {
    let why = official_unpassable(argv);
    if !why.is_empty() {
        return Err(OfficialExecErr::Unpassable(format!(
            "无法执行官方命令：{why}"
        )));
    }
    let mut cmd = if cfg!(windows)
        && is_cmd_shim(&argv[0])
        && argv.iter().any(|a| CMD_META_RE.is_match(a))
    {
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            let comspec = std::env::var("COMSPEC")
                .ok()
                .filter(|s| !s.is_empty())
                .unwrap_or_else(|| "cmd.exe".to_string());
            let quoted: Vec<String> = argv
                .iter()
                .map(|a| {
                    let trimmed = a.trim_end_matches('\\');
                    let trailing_bs = a.len() - trimmed.len();
                    format!("\"{}{}\"", a, "\\".repeat(trailing_bs))
                })
                .collect();
            let mut c = Command::new(comspec);
            c.raw_arg(format!("/d /v:off /s /c \"{}\"", quoted.join(" ")));
            c.creation_flags(0x0800_0000); // CREATE_NO_WINDOW
            c
        }
        #[cfg(not(windows))]
        {
            let mut c = Command::new(&argv[0]);
            c.args(&argv[1..]);
            c
        }
    } else {
        let mut c = Command::new(&argv[0]);
        c.args(&argv[1..]);
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            c.creation_flags(0x0800_0000); // CREATE_NO_WINDOW
        }
        c
    };

    cmd.stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());

    if let Some(env_map) = env_override {
        cmd.env_clear();
        cmd.envs(env_map);
    }

    let out = cmd
        .output()
        .map_err(|e| OfficialExecErr::Io(e.to_string()))?;
    let mut combined = out.stdout;
    combined.extend_from_slice(&out.stderr);
    let code = out.status.code().unwrap_or(1);
    Ok((code, String::from_utf8_lossy(&combined).into_owned()))
}

fn brief_output(text: &str, limit: usize) -> String {
    let joined: Vec<&str> = text
        .lines()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .collect();
    let s = joined.join(" / ");
    let chars: Vec<char> = s.chars().collect();
    if chars.len() <= limit {
        s
    } else {
        chars[chars.len() - limit..].iter().collect()
    }
}

// ---------------------------------------------------------------------------
// Mode classification
// ---------------------------------------------------------------------------

fn agy_cli_root() -> PathBuf {
    paths::home_dir().join(".gemini").join("antigravity-cli")
}

fn is_agy_cli_session(path: Option<&Path>) -> bool {
    let Some(p) = path else {
        return false;
    };
    let cli_root = agy_cli_root();
    if !same_dir(Some(&paths::antigravity_dir()), Some(&cli_root)) {
        return false;
    }
    same_dir(p.parent(), Some(&cli_root.join("conversations")))
}

fn agy_root_kind(path: Option<&Path>) -> &'static str {
    let Some(p) = path else {
        return "其它数据根";
    };
    let parts: Vec<String> = p
        .components()
        .map(|c| c.as_os_str().to_string_lossy().to_lowercase())
        .collect();
    if parts.iter().any(|x| x == "antigravity-acp") && parts.iter().any(|x| x == ".t3") {
        "T3 Code 托管的 Antigravity 实例"
    } else if parts.iter().any(|x| x == "antigravity-ide") {
        "Antigravity IDE"
    } else if parts.iter().any(|x| x == ".cc-switch") {
        "cc-switch 隔离终端的 Antigravity"
    } else if parts.iter().any(|x| x == "antigravity") {
        "Antigravity 桌面应用"
    } else {
        "其它数据根"
    }
}

pub fn unsupported_reason(identity: &SessionIdentity) -> String {
    let src = if identity.source.is_empty() {
        "claude"
    } else {
        identity.source.as_str()
    };
    if src == "antigravity" {
        let kind = agy_root_kind(identity.path.as_deref());
        if kind.starts_with("T3 Code") {
            return concat!(
                "该会话由 T3 Code 托管的 Antigravity 实例产生，数据在 T3 的 provider 目录下。\n",
                "Antigravity CLI 的清理命令只管理它自己的会话目录，T3 删除线程时也不会清理",
                "这类会话——目前没有官方删除途径。\n",
                "TCER 不会绕过它们直接删文件（删了只会在 Antigravity 的目录库里留下失效条目），",
                "会话照常显示。"
            )
            .to_string();
        }
        if kind == "Antigravity 桌面应用" {
            return concat!(
                "该会话属于 Antigravity 桌面应用的数据。\n",
                "Antigravity 没有为桌面应用的会话提供命令行删除途径；桌面应用启动时会用内部",
                "镜像重建会话目录库，直接删文件只会留下失效的目录条目。\n",
                "需要删除时，请在 Antigravity 桌面应用的会话列表中操作，TCER 会随之不再显示。"
            )
            .to_string();
        }
        return format!(
            concat!(
                "该会话位于{kind}的数据目录。\n",
                "Antigravity CLI 的清理命令只管理 CLI 自己的会话目录",
                "（~/.gemini/antigravity-cli），覆盖不到这里，没有官方删除途径。\n",
                "TCER 不会绕过它直接删文件，会话照常显示。"
            ),
            kind = kind
        );
    }
    "该会话没有官方删除途径，TCER 不会直接删除它的数据。".to_string()
}

pub fn deletion_mode(identity: &SessionIdentity) -> &'static str {
    let src = if identity.source.is_empty() {
        "claude"
    } else {
        identity.source.as_str()
    };
    match src {
        "t3" => HIDDEN,
        "codex" => OFFICIAL,
        "antigravity" => {
            if is_agy_cli_session(identity.path.as_deref()) {
                OFFICIAL
            } else {
                UNSUPPORTED
            }
        }
        _ => PHYSICAL,
    }
}

fn codex_thread_id_from_head(path: &Path) -> String {
    if !path.is_file() {
        return String::new();
    }
    if let Some(pl) = codex::head_payload(path, 16) {
        if let Some(id) = pl
            .get("id")
            .or_else(|| pl.get("session_id"))
            .and_then(|v| v.as_str())
            .filter(|s| !s.is_empty())
        {
            return id.to_string();
        }
    }
    if let Some(name) = path.file_name().and_then(|s| s.to_str()) {
        if let Some(m) = UUID_FIND_RE.find_iter(name).last() {
            return m.as_str().to_string();
        }
    }
    String::new()
}

fn codex_uuid(identity: &SessionIdentity) -> String {
    let mut target = identity.key.clone();
    if !UUID_RE.is_match(&target) {
        if let Some(ref p) = identity.path {
            target = codex_thread_id_from_head(p);
        }
    }
    if UUID_RE.is_match(&target) {
        target
    } else {
        String::new()
    }
}

fn official_argv_cached(
    identity: &SessionIdentity,
    cache: &mut HashMap<String, Option<String>>,
) -> Option<Vec<String>> {
    let mut lookup = |name: &str| -> Option<String> {
        cache
            .entry(name.to_string())
            .or_insert_with(|| which_cli(name))
            .clone()
    };
    let src = if identity.source.is_empty() {
        "claude"
    } else {
        identity.source.as_str()
    };
    match src {
        "codex" => {
            let target = codex_uuid(identity);
            if target.is_empty() {
                return None;
            }
            let exe = lookup("codex")?;
            Some(vec![exe, "delete".into(), "--force".into(), target])
        }
        "antigravity" => {
            if identity.key.is_empty() || !is_agy_cli_session(identity.path.as_deref()) {
                return None;
            }
            let exe = lookup("agy")?;
            Some(vec![
                exe,
                "conversations".into(),
                "clean".into(),
                "--yes".into(),
                identity.key.clone(),
            ])
        }
        _ => None,
    }
}

pub fn official_command(identity: &SessionIdentity) -> String {
    let mut cache = HashMap::new();
    official_argv_cached(identity, &mut cache)
        .map(|argv| display_command(&argv))
        .unwrap_or_default()
}

pub fn official_unavailable_reason(identity: &SessionIdentity) -> String {
    let mut cache = HashMap::new();
    if deletion_mode(identity) != OFFICIAL || official_argv_cached(identity, &mut cache).is_some() {
        return String::new();
    }
    match identity.source.as_str() {
        "codex" => {
            if which_cli("codex").is_none() {
                "本机没有可用的 codex delete 命令（未安装或版本过旧）".to_string()
            } else {
                "该线程的 id 不是 UUID，Codex 的免确认删除（codex delete --force）只接受 UUID"
                    .to_string()
            }
        }
        "antigravity" => "本机没有可用的 agy 命令".to_string(),
        _ => "本机没有可用的官方命令".to_string(),
    }
}

pub fn effective_modes(
    identities: &[SessionIdentity],
    project_ref: Option<&ProjectRef>,
) -> Vec<String> {
    let mut cache = HashMap::new();
    let mut purge_cwds: HashSet<String> = HashSet::new();
    if let Some(r) = project_ref {
        let src = if r.source.is_empty() {
            "claude"
        } else {
            r.source.as_str()
        };
        if src == "claude" {
            for (cwd, _) in group_claude_by_cwd(identities) {
                if claude_purge_argv(&cwd).is_some() {
                    purge_cwds.insert(cwd);
                }
            }
        }
    }
    let mut out = Vec::with_capacity(identities.len());
    for ident in identities {
        let mut mode = deletion_mode(ident);
        if ident.source == "claude" && !purge_cwds.is_empty() {
            if purge_cwds.contains(&claude_session_cwd(ident.path.as_deref())) {
                mode = OFFICIAL;
            }
        } else if mode == OFFICIAL && official_argv_cached(ident, &mut cache).is_none() {
            mode = PHYSICAL;
        }
        out.push(mode.to_string());
    }
    out
}

pub fn identity_from_meta(meta: &SessionMeta, project: &str) -> SessionIdentity {
    let source = if meta.source.is_empty() {
        "claude".to_string()
    } else {
        meta.source.clone()
    };
    let key = meta.session_id.clone().unwrap_or_else(|| {
        meta.path
            .file_stem()
            .and_then(|s| s.to_str())
            .unwrap_or_default()
            .to_string()
    });
    SessionIdentity {
        source,
        key,
        path: if meta.path.as_os_str().is_empty() {
            None
        } else {
            Some(meta.path.clone())
        },
        title: meta.title.clone().unwrap_or_default(),
        project: project.to_string(),
        config_root: None,
    }
}

// ---------------------------------------------------------------------------
// SQLite & filesystem helpers
// ---------------------------------------------------------------------------

fn connect_rw(path: &Path) -> rusqlite::Result<Connection> {
    let resolved = fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
    let con = Connection::open_with_flags(
        &resolved,
        OpenFlags::SQLITE_OPEN_READ_WRITE | OpenFlags::SQLITE_OPEN_NO_MUTEX,
    )?;
    let _ = con.busy_timeout(Duration::from_secs(10));
    Ok(con)
}

fn has_table(con: &Connection, name: &str) -> bool {
    con.query_row(
        "SELECT 1 FROM sqlite_master WHERE type='table' AND name=?1",
        [name],
        |_| Ok(()),
    )
    .is_ok()
}

fn rmdir_if_empty(p: &Path, removed: &mut Vec<PathBuf>) {
    if p.is_dir() && fs::remove_dir(p).is_ok() {
        removed.push(p.to_path_buf());
    }
}

fn rm_tree_quiet(p: &Path, removed: &mut Vec<PathBuf>, warnings: &mut Vec<String>) {
    if p.is_dir() {
        match fs::remove_dir_all(p) {
            Ok(()) => removed.push(p.to_path_buf()),
            Err(e) => {
                let name = p
                    .file_name()
                    .and_then(|s| s.to_str())
                    .unwrap_or("dir");
                warnings.push(format!("{name} 清理失败: {e}"));
            }
        }
    }
}

fn delete_rows_in(
    con: &Connection,
    table: &str,
    col: &str,
    ids: &[String],
    warnings: &mut Vec<String>,
) -> usize {
    if ids.is_empty() || !has_table(con, table) {
        return 0;
    }
    let marks = vec!["?"; ids.len()].join(",");
    let sql = format!("DELETE FROM \"{table}\" WHERE {col} IN ({marks})");
    match con.execute(&sql, params_from_iter(ids.iter())) {
        Ok(n) => n,
        Err(e) => {
            warnings.push(format!("{table}: {e}"));
            0
        }
    }
}

// ---------------------------------------------------------------------------
// 1. Claude / omp / pi JSONL family deletion
// ---------------------------------------------------------------------------

fn collect_jsonl_filenames(dir: &Path, out: &mut Vec<String>) {
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    for e in entries.flatten() {
        let p = e.path();
        if p.is_dir() {
            collect_jsonl_filenames(&p, out);
        } else if p.extension().and_then(|x| x.to_str()) == Some("jsonl") {
            if let Some(name) = p.file_name().and_then(|n| n.to_str()) {
                out.push(name.to_string());
            }
        }
    }
}

fn omp_session_ids(main: &Path, session_dir: &Path) -> Vec<String> {
    let mut names = Vec::new();
    if let Some(n) = main.file_name().and_then(|s| s.to_str()) {
        names.push(n.to_string());
    }
    if session_dir.is_dir() {
        collect_jsonl_filenames(session_dir, &mut names);
    }
    let mut ids: HashSet<String> = HashSet::new();
    for name in names {
        if let Some(cap) = OMP_SID_RE.captures(&name) {
            if let Some(m) = cap.get(1) {
                ids.insert(m.as_str().to_string());
            }
        }
    }
    let mut sorted: Vec<String> = ids.into_iter().collect();
    sorted.sort();
    sorted
}

fn purge_omp_history(agent_dir: &Path, session_ids: &[String], warnings: &mut Vec<String>) -> usize {
    if session_ids.is_empty() {
        return 0;
    }
    let db = agent_dir.join("history.db");
    if !db.is_file() {
        return 0;
    }
    let mut con = match connect_rw(&db) {
        Ok(c) => c,
        Err(e) => {
            warnings.push(format!("history.db: {e}"));
            return 0;
        }
    };
    let Ok(tx) = con.transaction() else {
        warnings.push("history.db: transaction failed".to_string());
        return 0;
    };
    let mut n = 0usize;
    for tbl in ["session_recaps", "session_titles", "history"] {
        n += delete_rows_in(&tx, tbl, "session_id", session_ids, warnings);
    }
    let _ = tx.commit();
    n
}

fn delete_jsonl_family(identity: &SessionIdentity) -> Result<DeleteResult, String> {
    let mut res = DeleteResult {
        source: identity.source.clone(),
        mode: PHYSICAL.to_string(),
        key: identity.key.clone(),
        backend: "manual".to_string(),
        ..Default::default()
    };
    let Some(ref path) = identity.path else {
        return Err(format!("no path for session {}", identity.key));
    };

    let (sid, main, session_dir) = if identity.source == "claude" {
        claude::session_artifacts(path)
    } else {
        if path.extension().and_then(|e| e.to_str()) != Some("jsonl") {
            return Err(format!("not a session jsonl: {}", path.display()));
        }
        let parent = path.parent().ok_or_else(|| "invalid path parent".to_string())?;
        let parent_name = parent
            .file_name()
            .and_then(|s| s.to_str())
            .unwrap_or_default();
        let maybe_parent_main = parent
            .parent()
            .map(|gp| gp.join(format!("{parent_name}.jsonl")));
        if let Some(pm) = maybe_parent_main.filter(|p| p.is_file()) {
            (parent_name.to_string(), pm, parent.to_path_buf())
        } else {
            let stem = path
                .file_stem()
                .and_then(|s| s.to_str())
                .unwrap_or_default()
                .to_string();
            let sdir = parent.join(&stem);
            (stem, path.clone(), sdir)
        }
    };
    if !crate::parse_util::is_safe_single_component(&sid) {
        return Err(format!(
            "refusing to delete unsafe session identifier '{}' ({})",
            sid,
            path.display()
        ));
    }
    res.key = sid.clone();

    let omp_ids = if identity.source == "claude" {
        Vec::new()
    } else {
        omp_session_ids(&main, &session_dir)
    };

    if main.is_file() {
        fs::remove_file(&main).map_err(|e| e.to_string())?;
        res.removed.push(main.clone());
    }
    if !session_dir.as_os_str().is_empty() && session_dir.is_dir() {
        fs::remove_dir_all(&session_dir).map_err(|e| e.to_string())?;
        res.removed.push(session_dir);
        res.children = 1;
    }

    if identity.source == "claude" {
        if let Some(proj_dir) = main.parent() {
            if let Some(root) = proj_dir.parent().and_then(|p| p.parent()) {
                rm_tree_quiet(
                    &root.join("file-history").join(&sid),
                    &mut res.removed,
                    &mut res.warnings,
                );
                rm_tree_quiet(
                    &root.join("tasks").join(&sid),
                    &mut res.removed,
                    &mut res.warnings,
                );
                let dbg = root.join("debug").join(format!("{sid}.txt"));
                if dbg.is_file() {
                    match fs::remove_file(&dbg) {
                        Ok(()) => res.removed.push(dbg),
                        Err(e) => res.warnings.push(format!("debug 清理失败: {e}")),
                    }
                }
            }
            rmdir_if_empty(proj_dir, &mut res.removed);
        }
    } else {
        if let Some(enc_dir) = main.parent() {
            if let Some(agent_dir) = enc_dir.parent().and_then(|p| p.parent()) {
                res.rows += purge_omp_history(agent_dir, &omp_ids, &mut res.warnings);
            }
            rmdir_if_empty(enc_dir, &mut res.removed);
        }
    }

    Ok(res)
}

// ---------------------------------------------------------------------------
// 2. Codex official & fallback deletion
// ---------------------------------------------------------------------------

fn delete_codex_official(identity: &SessionIdentity) -> Result<Option<DeleteResult>, String> {
    let target = codex_uuid(identity);
    if target.is_empty() {
        return Ok(None);
    }
    let Some(exe) = which_cli("codex") else {
        return Ok(None);
    };
    let argv = vec![exe, "delete".into(), "--force".into(), target.clone()];
    let (code, out) = run_official(&argv, None).map_err(|e| match e {
        OfficialExecErr::Unpassable(m) | OfficialExecErr::Io(m) => m,
    })?;
    if code == 0 {
        return Ok(Some(DeleteResult {
            source: "codex".to_string(),
            mode: OFFICIAL.to_string(),
            key: target,
            backend: "official".to_string(),
            command: display_command(&argv),
            rows: 1,
            ..Default::default()
        }));
    }
    if UNKNOWN_SUBCOMMAND_RE.is_match(&out) {
        return Ok(None);
    }
    Err(format!(
        "codex delete 失败（退出码 {code}）：{}\n如果这个线程在 Codex 自己的会话列表里已经不存在，官方命令处理不了它；TCER 不会绕过 Codex 直接删它的文件。",
        brief_output(&out, 300)
    ))
}

fn delete_codex_manual(identity: &SessionIdentity) -> Result<DeleteResult, String> {
    let mut res = DeleteResult {
        source: "codex".to_string(),
        mode: PHYSICAL.to_string(),
        key: identity.key.clone(),
        backend: "manual".to_string(),
        ..Default::default()
    };
    let base = paths::codex_sessions_dir();
    let mut target = identity.key.clone();
    if target.is_empty() {
        if let Some(ref p) = identity.path {
            target = codex_thread_id_from_head(p);
        }
    }
    if target.is_empty() {
        return Err("cannot resolve codex thread id for deletion".to_string());
    }
    res.key = target.clone();

    let mut tid_files: HashMap<String, Vec<PathBuf>> = HashMap::new();
    let mut parent_of: HashMap<String, String> = HashMap::new();

    for p in codex::discover_sessions() {
        let pl = codex::head_payload(&p, 16);
        let tid = pl
            .as_ref()
            .and_then(|v| v.get("id").or_else(|| v.get("session_id")))
            .and_then(|v| v.as_str())
            .filter(|s| !s.is_empty())
            .map(str::to_string)
            .or_else(|| {
                p.file_name()
                    .and_then(|s| s.to_str())
                    .and_then(|n| UUID_FIND_RE.find_iter(n).last().map(|m| m.as_str().to_string()))
            })
            .unwrap_or_default();
        if tid.is_empty() {
            continue;
        }
        tid_files.entry(tid.clone()).or_default().push(p);
        if let Some(par) = codex::parent_thread_id_of(pl.as_ref()) {
            if par != tid {
                parent_of.entry(tid).or_insert(par);
            }
        }
    }

    if !tid_files.contains_key(&target) {
        return Err(format!("codex thread '{target}' not found on disk"));
    }

    let mut family: HashSet<String> = HashSet::from([target.clone()]);
    let mut queue = VecDeque::from([target]);
    while let Some(cur) = queue.pop_front() {
        for (tid, par) in &parent_of {
            if par == &cur && family.insert(tid.clone()) {
                queue.push_back(tid.clone());
            }
        }
    }
    res.children = family.len().saturating_sub(1);

    let mut sorted_family: Vec<String> = family.iter().cloned().collect();
    sorted_family.sort();
    for tid in sorted_family {
        if let Some(files) = tid_files.get(&tid) {
            for p in files {
                let mut companions = vec![p.clone()];
                let name = p
                    .file_name()
                    .and_then(|s| s.to_str())
                    .unwrap_or_default();
                if name.ends_with(".jsonl") {
                    companions.push(p.with_file_name(format!("{name}.zst")));
                } else if let Some(plain) = name.strip_suffix(".zst") {
                    companions.push(p.with_file_name(plain));
                }
                for f in companions {
                    if f.is_file() && !res.removed.contains(&f) {
                        fs::remove_file(&f).map_err(|e| e.to_string())?;
                        res.removed.push(f);
                    }
                }
            }
        }
    }

    let snapshot_removed = res.removed.clone();
    for p in snapshot_removed {
        let mut cur_opt = p.parent();
        for _ in 0..3 {
            let Some(d) = cur_opt else {
                break;
            };
            if d == base || !d.is_dir() {
                break;
            }
            if fs::remove_dir(d).is_ok() {
                res.removed.push(d.to_path_buf());
                cur_opt = d.parent();
            } else {
                break;
            }
        }
    }

    if let Some(codex_root) = base.parent() {
        let idx = codex_root.join("session_index.jsonl");
        if idx.is_file() {
            match fs::read_to_string(&idx) {
                Ok(raw) => {
                    let mut kept = String::new();
                    for line in raw.split_inclusive('\n') {
                        let s = line.trim();
                        if s.is_empty() {
                            continue;
                        }
                        if let Ok(Value::Object(obj)) = serde_json::from_str::<Value>(s) {
                            if let Some(id_str) = obj.get("id").and_then(|v| v.as_str()) {
                                if family.contains(id_str) {
                                    continue;
                                }
                            }
                        }
                        kept.push_str(line);
                    }
                    if let Err(e) = atomic_write(&idx, kept.as_bytes()) {
                        res.warnings.push(format!("session_index 清扫失败: {e}"));
                    }
                }
                Err(e) => res.warnings.push(format!("session_index 清扫失败: {e}")),
            }
        }
    }

    Ok(res)
}

// ---------------------------------------------------------------------------
// 3. OpenCode RW SQLite deletion
// ---------------------------------------------------------------------------

fn delete_opencode(identity: &SessionIdentity) -> Result<DeleteResult, String> {
    let mut res = DeleteResult {
        source: "opencode".to_string(),
        mode: PHYSICAL.to_string(),
        key: identity.key.clone(),
        backend: "manual".to_string(),
        ..Default::default()
    };
    let Some(ref db_path) = identity.path.as_ref().filter(|p| p.is_file()) else {
        return Err(format!("opencode db not found for session {}", identity.key));
    };

    let mut con = connect_rw(db_path).map_err(|e| e.to_string())?;
    let mut ids = vec![identity.key.clone()];
    let mut queue = VecDeque::from([identity.key.clone()]);
    while let Some(cur_id) = queue.pop_front() {
        if let Ok(mut stmt) = con.prepare("SELECT id FROM session WHERE parent_id = ?1") {
            if let Ok(rows) = stmt.query_map([&cur_id], |r| r.get::<_, String>(0)) {
                for cid in rows.flatten() {
                    if !ids.contains(&cid) {
                        ids.push(cid.clone());
                        queue.push_back(cid);
                    }
                }
            }
        }
    }
    res.children = ids.len().saturating_sub(1);

    let tx = con.transaction().map_err(|e| e.to_string())?;
    let mut n = 0usize;
    n += delete_rows_in(&tx, "event", "aggregate_id", &ids, &mut res.warnings);
    n += delete_rows_in(
        &tx,
        "event_sequence",
        "aggregate_id",
        &ids,
        &mut res.warnings,
    );
    n += delete_rows_in(&tx, "part", "session_id", &ids, &mut res.warnings);
    n += delete_rows_in(&tx, "message", "session_id", &ids, &mut res.warnings);
    for aux in [
        "todo",
        "session_share",
        "session_input",
        "session_context_epoch",
        "session_message",
    ] {
        n += delete_rows_in(&tx, aux, "session_id", &ids, &mut res.warnings);
    }
    n += delete_rows_in(&tx, "session", "id", &ids, &mut res.warnings);
    tx.commit().map_err(|e| e.to_string())?;
    res.rows = n;
    Ok(res)
}

// ---------------------------------------------------------------------------
// 4. Antigravity official batch & fallback deletion
// ---------------------------------------------------------------------------

struct AgyOfficialOutcome {
    results: Vec<DeleteResult>,
    fallback: Vec<(SessionIdentity, String)>,
    errors: Vec<DeleteError>,
}

fn agy_foreign_roots() -> Vec<PathBuf> {
    let cli_root = agy_cli_root();
    paths::antigravity_roots()
        .into_iter()
        .filter(|r| !same_dir(Some(r), Some(&cli_root)))
        .collect()
}

fn agy_foreign_copies(cid: &str, roots: &[PathBuf]) -> Vec<String> {
    roots
        .iter()
        .filter(|root| root.join("conversations").join(format!("{cid}.db")).is_file())
        .map(|root| {
            format!(
                "数据根 {} 下仍有该会话的副本：没有官方删除途径，未删除",
                root.display()
            )
        })
        .collect()
}

fn keys_label(items: &[SessionIdentity]) -> String {
    let shown: Vec<String> = items
        .iter()
        .take(3)
        .map(|i| i.key.chars().take(8).collect())
        .collect();
    let head = shown.join("、");
    if items.len() <= 3 {
        head
    } else {
        format!("{head} 等 {} 个", items.len())
    }
}

fn delete_antigravity_official(identities: &[SessionIdentity]) -> Option<AgyOfficialOutcome> {
    let exe = which_cli("agy")?;
    let mut results = Vec::new();
    let mut fallback = Vec::new();
    let mut errors = Vec::new();
    let foreign_roots = agy_foreign_roots();

    let mut queue: VecDeque<(SessionIdentity, usize)> =
        identities.iter().cloned().map(|i| (i, 0usize)).collect();

    while !queue.is_empty() {
        let take_n = queue.len().min(AGY_BATCH);
        let batch: Vec<(SessionIdentity, usize)> = queue.drain(..take_n).collect();
        let mut argv = vec![
            exe.clone(),
            "conversations".into(),
            "clean".into(),
            "--yes".into(),
        ];
        for (ident, _) in &batch {
            argv.push(ident.key.clone());
        }

        let (code, out) = match run_official(&argv, None) {
            Ok(pair) => pair,
            Err(OfficialExecErr::Unpassable(msg)) => {
                let batch_idents: Vec<SessionIdentity> =
                    batch.into_iter().map(|(i, _)| i).collect();
                errors.push(DeleteError {
                    key: keys_label(&batch_idents),
                    message: msg,
                });
                continue;
            }
            Err(OfficialExecErr::Io(msg)) => {
                let mut all_rem: Vec<SessionIdentity> =
                    batch.into_iter().map(|(i, _)| i).collect();
                all_rem.extend(queue.into_iter().map(|(i, _)| i));
                errors.push(DeleteError {
                    key: keys_label(&all_rem),
                    message: msg,
                });
                break;
            }
        };

        if code == 0 {
            let shown = display_command(&argv);
            let reported = AGY_DELETED_RE
                .captures(&out)
                .and_then(|c| c.get(1))
                .and_then(|m| m.as_str().parse::<usize>().ok());
            let batch_len = batch.len();
            for (ident, _) in batch {
                let mut warnings = Vec::new();
                if let Some(rep) = reported.filter(|&r| r < batch_len) {
                    warnings.push(format!(
                        "官方命令报告删除 {rep} 个会话，少于传入的 {batch_len} 个"
                    ));
                }
                warnings.extend(agy_foreign_copies(&ident.key, &foreign_roots));
                results.push(DeleteResult {
                    source: "antigravity".to_string(),
                    mode: OFFICIAL.to_string(),
                    key: ident.key,
                    backend: "official".to_string(),
                    command: shown.clone(),
                    rows: 1,
                    warnings,
                    ..Default::default()
                });
            }
            continue;
        }

        let failed = format!(
            "agy conversations clean 失败（退出码 {code}）：{}",
            brief_output(&out, 300)
        );
        if UNKNOWN_SUBCOMMAND_RE.is_match(&out) {
            if results.is_empty() {
                return None;
            }
            let batch_idents: Vec<SessionIdentity> = batch.into_iter().map(|(i, _)| i).collect();
            errors.push(DeleteError {
                key: keys_label(&batch_idents),
                message: failed,
            });
            break;
        }

        let batch_keys: HashSet<String> = batch.iter().map(|(i, _)| i.key.clone()).collect();
        let missing: HashSet<String> = AGY_NOT_FOUND_RE
            .captures_iter(&out)
            .filter_map(|c| c.get(1).map(|m| m.as_str().to_string()))
            .filter(|k| batch_keys.contains(k))
            .collect();

        if missing.is_empty() {
            let batch_idents: Vec<SessionIdentity> = batch.into_iter().map(|(i, _)| i).collect();
            errors.push(DeleteError {
                key: keys_label(&batch_idents),
                message: failed,
            });
            continue;
        }

        let mut requeue = Vec::new();
        let mut stuck = Vec::new();
        for (ident, tries) in batch {
            if missing.contains(&ident.key) {
                fallback.push((
                    ident,
                    "agy 的会话索引里没有这个会话，已由 TCER 直接删除".to_string(),
                ));
            } else if tries >= AGY_RETRIES {
                stuck.push(ident);
            } else {
                requeue.push((ident, tries + 1));
            }
        }
        if !stuck.is_empty() {
            errors.push(DeleteError {
                key: keys_label(&stuck),
                message: failed,
            });
        }
        for item in requeue.into_iter().rev() {
            queue.push_front(item);
        }
    }

    Some(AgyOfficialOutcome {
        results,
        fallback,
        errors,
    })
}

fn delete_antigravity_summaries(root: &Path, cid: &str, warnings: &mut Vec<String>) -> usize {
    let db = root.join("conversation_summaries.db");
    if !db.is_file() {
        return 0;
    }
    let mut con = match connect_rw(&db) {
        Ok(c) => c,
        Err(e) => {
            warnings.push(format!("summaries 打开失败: {e}"));
            return 0;
        }
    };
    let Ok(tx) = con.transaction() else {
        warnings.push("summaries: transaction failed".to_string());
        return 0;
    };
    let mut n = 0usize;
    let ids = vec![cid.to_string()];
    n += delete_rows_in(&tx, "conversation_summaries", "conversation_id", &ids, warnings);
    if has_table(&tx, "conversation_parents") {
        match tx.execute(
            "DELETE FROM \"conversation_parents\" WHERE conversation_id = ?1 OR parent_id = ?1",
            [cid],
        ) {
            Ok(c) => n += c,
            Err(e) => warnings.push(format!("conversation_parents: {e}")),
        }
    }
    if has_table(&tx, "conversations_fts") {
        match tx.execute(
            "DELETE FROM \"conversations_fts\" WHERE conversation_id = ?1",
            [cid],
        ) {
            Ok(c) => n += c,
            Err(e) => warnings.push(format!("conversations_fts: {e}")),
        }
    }
    let _ = tx.commit();
    n
}

fn delete_antigravity_manual(identity: &SessionIdentity) -> Result<DeleteResult, String> {
    let mut res = DeleteResult {
        source: "antigravity".to_string(),
        mode: PHYSICAL.to_string(),
        key: identity.key.clone(),
        backend: "manual".to_string(),
        ..Default::default()
    };
    let mut cid = identity.key.clone();
    if cid.is_empty() {
        if let Some(ref p) = identity.path {
            cid = p
                .file_stem()
                .and_then(|s| s.to_str())
                .unwrap_or_default()
                .to_string();
        }
    }
    if !crate::parse_util::is_safe_single_component(&cid) {
        return Err(format!("refusing to delete unsafe antigravity conversation id '{cid}'"));
    }
    res.key = cid.clone();

    let mut family: HashSet<String> = HashSet::from([cid.clone()]);
    if let Some(ref p) = identity.path.as_ref().filter(|p| p.is_file()) {
        for sub in antigravity::subagent_dbs(p) {
            if let Some(stem) = sub
                .file_stem()
                .and_then(|s| s.to_str())
                .filter(|s| crate::parse_util::is_safe_single_component(s))
            {
                family.insert(stem.to_string());
            }
        }
    }
    res.children = family.len().saturating_sub(1);

    let roots: Vec<PathBuf> = match identity
        .path
        .as_ref()
        .and_then(|p| p.parent())
        .and_then(|p| p.parent())
    {
        Some(r) => vec![r.to_path_buf()],
        None => paths::antigravity_roots(),
    };

    let mut found_any = false;
    let mut sorted_family: Vec<String> = family.into_iter().collect();
    sorted_family.sort();

    for member in sorted_family {
        for root in &roots {
            let conv = root.join("conversations").join(format!("{member}.db"));
            let base_files = [
                conv.clone(),
                conv.with_file_name(format!("{member}.db-wal")),
                conv.with_file_name(format!("{member}.db-shm")),
            ];
            let mut hit = false;
            for f in base_files {
                if f.is_file() {
                    fs::remove_file(&f).map_err(|e| e.to_string())?;
                    res.removed.push(f);
                    hit = true;
                }
            }
            if hit {
                found_any = true;
            }
            for dir_art in [
                root.join("brain").join(&member),
                root.join("scratch").join("teamwork").join(&member),
            ] {
                rm_tree_quiet(&dir_art, &mut res.removed, &mut res.warnings);
            }
            for file_art in [
                root.join("annotations").join(format!("{member}.pbtxt")),
                root.join("implicit").join(format!("{member}.pb")),
                root.join("presence").join(format!("{member}.lock")),
            ] {
                if file_art.is_file() {
                    match fs::remove_file(&file_art) {
                        Ok(()) => res.removed.push(file_art),
                        Err(e) => res.warnings.push(format!("{member}: {e}")),
                    }
                }
            }
            res.rows += delete_antigravity_summaries(root, &member, &mut res.warnings);
        }
    }

    if !found_any && res.rows == 0 && res.removed.is_empty() {
        return Err(format!("antigravity conversation '{cid}' not found on disk"));
    }
    antigravity::reset_summaries_cache();
    Ok(res)
}

// ---------------------------------------------------------------------------
// 5. T3 Code hide-only deletion
// ---------------------------------------------------------------------------

fn delete_t3(identity: &SessionIdentity) -> DeleteResult {
    hidden_store::hide_session("t3", &identity.key, &identity.project, &identity.title);
    DeleteResult {
        source: "t3".to_string(),
        mode: HIDDEN.to_string(),
        key: identity.key.clone(),
        ..Default::default()
    }
}

// ---------------------------------------------------------------------------
// 6. Claude project-level official `claude purge -y <cwd>`
// ---------------------------------------------------------------------------

fn claude_session_cwd(path: Option<&Path>) -> String {
    let Some(p) = path else {
        return String::new();
    };
    claude::read_session_meta(p).cwd.unwrap_or_default()
}

fn group_claude_by_cwd(idents: &[SessionIdentity]) -> Vec<(String, Vec<SessionIdentity>)> {
    let mut order: Vec<String> = Vec::new();
    let mut groups: HashMap<String, Vec<SessionIdentity>> = HashMap::new();
    for ident in idents {
        let cwd = claude_session_cwd(ident.path.as_deref());
        if !groups.contains_key(&cwd) {
            order.push(cwd.clone());
        }
        groups.entry(cwd).or_default().push(ident.clone());
    }
    order
        .into_iter()
        .filter_map(|k| groups.remove(&k).map(|v| (k, v)))
        .collect()
}

pub fn claude_default_root() -> PathBuf {
    paths::home_dir().join(".claude")
}

fn claude_purge_argv(cwd: &str) -> Option<Vec<String>> {
    if cwd.is_empty() {
        return None;
    }
    let exe = which_cli("claude")?;
    let argv = vec![exe, "purge".into(), "-y".into(), cwd.to_string()];
    if official_unpassable(&argv).is_empty() {
        Some(argv)
    } else {
        None
    }
}

/// Computes subprocess environment for `claude purge`, enforcing `AGENTS.md` #47:
/// NEVER pass `CLAUDE_CONFIG_DIR` when targeting canonical `~/.claude`!
pub fn claude_purge_env(root: Option<&Path>) -> Option<HashMap<String, String>> {
    let r = root?;
    let cur = std::env::var("CLAUDE_CONFIG_DIR").ok();
    if let Some(ref c) = cur.as_ref().filter(|s| !s.is_empty()) {
        if same_dir(Some(Path::new(c)), Some(r)) {
            return None;
        }
    }
    let default_root = claude_default_root();
    if !same_dir(Some(r), Some(&default_root)) {
        let mut env: HashMap<String, String> = std::env::vars().collect();
        env.insert(
            "CLAUDE_CONFIG_DIR".to_string(),
            r.to_string_lossy().into_owned(),
        );
        return Some(env);
    }
    if cur.as_deref().unwrap_or("").is_empty() {
        return None;
    }
    let mut env: HashMap<String, String> = std::env::vars().collect();
    env.remove("CLAUDE_CONFIG_DIR");
    Some(env)
}

pub fn project_official_commands(project_ref: &ProjectRef, idents: &[SessionIdentity]) -> Vec<String> {
    let src = if project_ref.source.is_empty() {
        "claude"
    } else {
        project_ref.source.as_str()
    };
    if src != "claude" {
        return Vec::new();
    }
    let mut out = Vec::new();
    for (cwd, _) in group_claude_by_cwd(idents) {
        if let Some(argv) = claude_purge_argv(&cwd) {
            out.push(display_command(&argv));
        }
    }
    out
}

fn delete_claude_manually(
    members: &[SessionIdentity],
    why: &str,
    results: &mut Vec<DeleteResult>,
    errors: &mut Vec<DeleteError>,
) {
    for ident in members {
        match delete_jsonl_family(ident) {
            Ok(mut res) => {
                res.reason = why.to_string();
                results.push(res);
            }
            Err(message) => errors.push(DeleteError {
                key: ident.key.clone(),
                message,
            }),
        }
    }
}

fn delete_claude_project(
    project_ref: &ProjectRef,
    idents: &[SessionIdentity],
    results: &mut Vec<DeleteResult>,
    errors: &mut Vec<DeleteError>,
) -> Vec<SessionIdentity> {
    if which_cli("claude").is_none() {
        return idents.to_vec();
    }
    let root = paths::ref_root(project_ref);
    let env_ov = claude_purge_env(root.as_deref());
    let mut leftover = Vec::new();
    let groups = group_claude_by_cwd(idents);

    for (n, (cwd, members)) in groups.iter().enumerate() {
        let Some(argv) = claude_purge_argv(cwd) else {
            if cwd.is_empty() {
                leftover.extend(members.iter().cloned());
                continue;
            }
            let raw_argv = vec![
                which_cli("claude").unwrap_or_default(),
                "purge".into(),
                "-y".into(),
                cwd.clone(),
            ];
            let why = official_unpassable(&raw_argv);
            delete_claude_manually(
                members,
                &format!("{why}，已由 TCER 直接删除"),
                results,
                errors,
            );
            continue;
        };

        let (code, out) = match run_official(&argv, env_ov.as_ref()) {
            Ok(pair) => pair,
            Err(OfficialExecErr::Unpassable(m) | OfficialExecErr::Io(m)) => {
                errors.push(DeleteError {
                    key: cwd.clone(),
                    message: m,
                });
                continue;
            }
        };

        if UNKNOWN_SUBCOMMAND_RE.is_match(&out) {
            leftover.extend(members.iter().cloned());
            for (_, later) in &groups[n + 1..] {
                leftover.extend(later.iter().cloned());
            }
            break;
        }
        if CLAUDE_PURGE_MISS_RE.is_match(&out) {
            delete_claude_manually(
                members,
                "claude purge 没有找到该路径的项目数据，已由 TCER 直接删除",
                results,
                errors,
            );
            continue;
        }
        if code == 0 {
            results.push(DeleteResult {
                source: "claude".to_string(),
                mode: OFFICIAL.to_string(),
                key: cwd.clone(),
                backend: "official".to_string(),
                command: display_command(&argv),
                rows: members.len(),
                ..Default::default()
            });
            continue;
        }
        errors.push(DeleteError {
            key: cwd.clone(),
            message: format!("claude purge 失败（退出码 {code}）：{}", brief_output(&out, 300)),
        });
    }

    leftover
}

// ---------------------------------------------------------------------------
// Unified entry points
// ---------------------------------------------------------------------------

fn unsupported_result(identity: &SessionIdentity) -> DeleteResult {
    let src = if identity.source.is_empty() {
        "claude".to_string()
    } else {
        identity.source.clone()
    };
    DeleteResult {
        source: src,
        mode: UNSUPPORTED.to_string(),
        key: identity.key.clone(),
        reason: unsupported_reason(identity),
        ..Default::default()
    }
}

fn official_fallback_reason(identity: &SessionIdentity) -> String {
    let static_why = official_unavailable_reason(identity);
    let why = if !static_why.is_empty() {
        static_why
    } else {
        match identity.source.as_str() {
            "codex" => "本机的 codex 没有 delete 子命令（版本过旧）".to_string(),
            "antigravity" => "本机的 agy 没有 conversations clean 子命令（版本过旧）".to_string(),
            _ => "本机没有可用的官方命令".to_string(),
        }
    };
    format!("{why}，已由 TCER 直接删除")
}

fn delete_one(identity: &SessionIdentity) -> Result<DeleteResult, String> {
    let src = if identity.source.is_empty() {
        "claude"
    } else {
        identity.source.as_str()
    };
    match src {
        "claude" | "omp" | "pi" => delete_jsonl_family(identity),
        "codex" => {
            if let Some(res) = delete_codex_official(identity)? {
                return Ok(res);
            }
            let mut res = delete_codex_manual(identity)?;
            res.reason = official_fallback_reason(identity);
            Ok(res)
        }
        "opencode" => delete_opencode(identity),
        "antigravity" => delete_antigravity_manual(identity),
        "t3" => Ok(delete_t3(identity)),
        other => Err(format!("unknown source for deletion: {other}")),
    }
}

pub fn delete_sessions(
    identities: &[SessionIdentity],
) -> (Vec<DeleteResult>, Vec<DeleteError>) {
    let mut results = Vec::new();
    let mut errors = Vec::new();
    let mut single = Vec::new();
    let mut agy_batch = Vec::new();

    for ident in identities {
        if deletion_mode(ident) == UNSUPPORTED {
            results.push(unsupported_result(ident));
        } else if ident.source == "antigravity" {
            agy_batch.push(ident.clone());
        } else {
            single.push(ident.clone());
        }
    }

    for ident in single {
        match delete_one(&ident) {
            Ok(r) => results.push(r),
            Err(message) => errors.push(DeleteError {
                key: ident.key,
                message,
            }),
        }
    }

    if !agy_batch.is_empty() {
        let fallback: Vec<(SessionIdentity, String)> = match delete_antigravity_official(&agy_batch)
        {
            None => agy_batch
                .into_iter()
                .map(|i| {
                    let why = official_fallback_reason(&i);
                    (i, why)
                })
                .collect(),
            Some(outcome) => {
                results.extend(outcome.results);
                errors.extend(outcome.errors);
                outcome.fallback
            }
        };
        for (ident, why) in fallback {
            match delete_antigravity_manual(&ident) {
                Ok(mut res) => {
                    res.reason = why;
                    results.push(res);
                }
                Err(message) => errors.push(DeleteError {
                    key: ident.key,
                    message,
                }),
            }
        }
    }

    (results, errors)
}

pub fn delete_session_identity(identity: &SessionIdentity) -> Result<DeleteResult, String> {
    let (mut results, mut errors) = delete_sessions(std::slice::from_ref(identity));
    if let Some(err) = errors.pop() {
        return Err(err.message);
    }
    results
        .pop()
        .ok_or_else(|| "empty delete_sessions result".to_string())
}

pub fn delete_project_sessions(
    project_ref: &ProjectRef,
    idents_opt: Option<&[SessionIdentity]>,
) -> (Vec<DeleteResult>, Vec<DeleteError>) {
    let owned;
    let idents: &[SessionIdentity] = match idents_opt {
        Some(s) => s,
        None => {
            owned = session_identities(project_ref);
            &owned
        }
    };
    let mut results = Vec::new();
    let mut errors = Vec::new();
    let mut todo = Vec::new();

    for ident in idents {
        if deletion_mode(ident) == UNSUPPORTED {
            results.push(unsupported_result(ident));
        } else {
            todo.push(ident.clone());
        }
    }

    let src = if project_ref.source.is_empty() {
        "claude"
    } else {
        project_ref.source.as_str()
    };
    if !todo.is_empty() && src == "claude" {
        todo = delete_claude_project(project_ref, &todo, &mut results, &mut errors);
    }
    let (more_res, more_err) = delete_sessions(&todo);
    results.extend(more_res);
    errors.extend(more_err);
    (results, errors)
}

pub fn visible_session_count(project_ref: &ProjectRef) -> usize {
    let idents = session_identities(project_ref);
    if idents.is_empty() {
        return 0;
    }
    let src = if project_ref.source.is_empty() {
        "claude"
    } else {
        project_ref.source.as_str()
    };
    let hidden = hidden_store::hidden_keys(src);
    if hidden.is_empty() {
        idents.len()
    } else {
        idents.into_iter().filter(|i| !hidden.contains(&i.key)).count()
    }
}

pub fn session_identities(project_ref: &ProjectRef) -> Vec<SessionIdentity> {
    let src = if project_ref.source.is_empty() {
        "claude"
    } else {
        project_ref.source.as_str()
    };
    match src {
        "claude" => {
            let root = paths::ref_root(project_ref);
            let roots_slice = root.map(|r| vec![r]);
            let files =
                claude::discover_jsonl(Some(&project_ref.key), roots_slice.as_deref());
            files
                .into_iter()
                .filter(|f| {
                    !claude::is_subagent(f)
                        && f.file_name().and_then(|s| s.to_str()) != Some("journal.jsonl")
                })
                .map(|f| SessionIdentity {
                    source: "claude".to_string(),
                    key: f
                        .file_stem()
                        .and_then(|s| s.to_str())
                        .unwrap_or_default()
                        .to_string(),
                    path: Some(f),
                    title: String::new(),
                    project: project_ref.key.clone(),
                    config_root: project_ref.config_root.clone(),
                })
                .collect()
        }
        "codex" => {
            let mut out = Vec::new();
            for f in codex::sessions_for_ref(project_ref) {
                let mut key = codex::read_session_meta(&f).session_id.unwrap_or_default();
                if key.is_empty() {
                    key = codex_thread_id_from_head(&f);
                }
                if !key.is_empty() {
                    out.push(SessionIdentity {
                        source: "codex".to_string(),
                        key,
                        path: Some(f),
                        title: String::new(),
                        project: project_ref.key.clone(),
                        config_root: None,
                    });
                }
            }
            out
        }
        "omp" | "pi" => {
            let files = if src == "omp" {
                omp::sessions_for_ref(project_ref)
            } else {
                pi::sessions_for_ref(project_ref)
            };
            files
                .into_iter()
                .map(|f| {
                    let meta = if src == "omp" {
                        omp::read_session_meta(&f)
                    } else {
                        pi::read_session_meta(&f)
                    };
                    let key = meta.session_id.unwrap_or_else(|| {
                        f.file_stem()
                            .and_then(|s| s.to_str())
                            .unwrap_or_default()
                            .to_string()
                    });
                    SessionIdentity {
                        source: src.to_string(),
                        key,
                        path: Some(f),
                        title: meta.title.unwrap_or_default(),
                        project: project_ref.key.clone(),
                        config_root: None,
                    }
                })
                .collect()
        }
        "opencode" => opencode::sessions_for_ref(project_ref)
            .into_iter()
            .map(|sid| SessionIdentity {
                source: "opencode".to_string(),
                key: sid,
                path: project_ref.path.clone(),
                title: String::new(),
                project: project_ref.key.clone(),
                config_root: None,
            })
            .collect(),
        "antigravity" => antigravity::discover_sessions_for_ref(project_ref)
            .into_iter()
            .map(|p| SessionIdentity {
                source: "antigravity".to_string(),
                key: p
                    .file_stem()
                    .and_then(|s| s.to_str())
                    .unwrap_or_default()
                    .to_string(),
                path: Some(p),
                title: String::new(),
                project: project_ref.key.clone(),
                config_root: None,
            })
            .collect(),
        "t3" => t3::sessions_for_ref(project_ref)
            .into_iter()
            .map(|tid| SessionIdentity {
                source: "t3".to_string(),
                key: tid,
                path: project_ref.path.clone(),
                title: String::new(),
                project: project_ref.key.clone(),
                config_root: None,
            })
            .collect(),
        _ => Vec::new(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_cmd_shim_quoting_and_unpassable_detection() {
        let argv = vec![
            r"C:\Users\dev\AppData\Roaming\npm\claude.cmd".to_string(),
            "purge".to_string(),
            "-y".to_string(),
            r"D:\R&D\TCER\".to_string(),
        ];
        assert!(official_unpassable(&argv).is_empty());
        let line = cmd_shim_command_line(&argv);
        assert!(line.contains(r#""D:\R&D\TCER\\""#));

        let bad_argv = vec![
            r"C:\npm\claude.cmd".to_string(),
            "purge".to_string(),
            "-y".to_string(),
            r"D:\100%rust\TCER".to_string(),
        ];
        assert!(!official_unpassable(&bad_argv).is_empty());
    }

    #[test]
    fn test_deletion_modes_for_t3_and_antigravity_non_cli() {
        let t3_ident = SessionIdentity {
            source: "t3".into(),
            key: "t3-thread-1".into(),
            ..Default::default()
        };
        assert_eq!(deletion_mode(&t3_ident), HIDDEN);

        let agy_app = SessionIdentity {
            source: "antigravity".into(),
            key: "conv-1".into(),
            path: Some(PathBuf::from("/home/dev/.gemini/antigravity/conversations/conv-1.db")),
            ..Default::default()
        };
        assert_eq!(deletion_mode(&agy_app), UNSUPPORTED);
        assert!(unsupported_reason(&agy_app).contains("Antigravity 桌面应用"));
    }
}

//! Global external session artifacts index (`core/artifacts.py` port).
//!
//! Indexes session-scoped files stored outside project workspaces:
//! - Antigravity `brain/<cid>/` (folding subagents into root conversation) and
//!   `scratch/teamwork/<cid>/`, collapsing `.system_generated/` subtrees into aggregated
//!   `internal` / `media` rows so tens of thousands of runtime chunks don't flood the UI.
//! - Claude Code `~/.claude/plans/` (reverse-linked via `planFilePath` attachments) and
//!   `~/.claude/file-history/<sid>/`.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::UNIX_EPOCH;

use once_cell::sync::Lazy;
use regex::bytes::Regex as BytesRegex;
use serde::{Deserialize, Serialize};

use crate::parse_util::normcase_path;
use crate::paths;
use crate::readers::antigravity;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct Artifact {
    pub source: String,
    pub session_id: String,
    pub session_title: String,
    pub project: String,
    pub path: PathBuf,
    pub kind: String,
    pub zone: String,
    pub size: u64,
    pub mtime_ns: i64,
    pub count: usize,
}

pub const KINDS: &[&str] = &[
    "plan", "report", "doc", "worker", "media", "code", "data", "backup", "upload", "internal",
    "other",
];

const PLAN_NAMES: &[&str] = &[
    "plan",
    "walkthrough",
    "implementation_plan",
    "design",
    "blueprint",
];

const REPORT_NAMES: &[&str] = &[
    "research",
    "report",
    "audit",
    "review",
    "analysis",
    "summary",
    "handoff",
    "deliver",
    "finding",
    "investigation",
    "调研",
    "报告",
];

const MEDIA_EXTS: &[&str] = &[
    ".png", ".jpg", ".jpeg", ".gif", ".webp", ".svg", ".mp4", ".mov", ".webm", ".ico", ".bmp",
    ".tif", ".tiff", ".woff", ".woff2", ".ttf", ".otf", ".avif", ".mp3", ".wav", ".pdf",
];

const CODE_EXTS: &[&str] = &[
    ".py", ".js", ".ts", ".tsx", ".jsx", ".mjs", ".cjs", ".css", ".scss", ".less", ".html", ".sh",
    ".bat", ".ps1", ".sql", ".go", ".rs", ".java", ".c", ".h", ".cpp", ".hpp", ".cs", ".rb",
    ".php", ".kt", ".swift", ".vue", ".lua", ".r", ".pl", ".ex", ".exs", ".toml", ".ini", ".cfg",
    ".ipynb", ".proto", ".gradle", ".cmake",
];

const DATA_EXTS: &[&str] = &[
    ".json", ".jsonl", ".csv", ".tsv", ".xml", ".yaml", ".yml", ".log", ".patch", ".diff", ".db",
    ".sqlite", ".ndjson", ".lock", ".env", ".properties",
];

const DOC_EXTS: &[&str] = &[".md", ".txt", ".rst", ".adoc"];

fn classify(rel_parts: &[String], name: &str) -> &'static str {
    let lower_parts: Vec<String> = rel_parts.iter().map(|p| p.to_lowercase()).collect();
    let (stem, ext) = match name.rsplit_once('.') {
        Some((s, e)) => (s.to_lowercase(), format!(".{}", e.to_lowercase())),
        None => (name.to_lowercase(), String::new()),
    };
    if lower_parts.iter().any(|p| p == ".user_uploaded") {
        return "upload";
    }
    if lower_parts.iter().any(|p| p == ".tempmediastorage") {
        return "internal";
    }
    if lower_parts.iter().any(|p| p == "scratch") {
        return "worker";
    }
    if name.to_lowercase().ends_with(".metadata.json") {
        return "data";
    }
    if PLAN_NAMES.iter().any(|k| stem.contains(k)) {
        return "plan";
    }
    if REPORT_NAMES.iter().any(|k| stem.contains(k)) {
        return "report";
    }
    if MEDIA_EXTS.contains(&ext.as_str()) {
        return "media";
    }
    if CODE_EXTS.contains(&ext.as_str()) {
        return "code";
    }
    if DATA_EXTS.contains(&ext.as_str()) {
        return "data";
    }
    if DOC_EXTS.contains(&ext.as_str()) {
        return "doc";
    }
    "other"
}

fn walk_files(base: &Path, out: &mut Vec<PathBuf>) {
    let Ok(entries) = fs::read_dir(base) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        let Ok(ft) = entry.file_type() else {
            continue;
        };
        if ft.is_dir() {
            walk_files(&path, out);
        } else if ft.is_file() {
            out.push(path);
        }
    }
}

fn stat_size_mtime(path: &Path) -> Option<(u64, i64)> {
    let md = fs::metadata(path).ok()?;
    let mtime_ns = md
        .modified()
        .ok()
        .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
        .map(|d| d.as_nanos() as i64)
        .unwrap_or(0);
    Some((md.len(), mtime_ns))
}

fn root_of(cid: &str, parents: &HashMap<String, String>) -> String {
    let mut seen: HashSet<&str> = HashSet::new();
    let mut cur = cid;
    while let Some(next) = parents.get(cur) {
        if !seen.insert(cur) || seen.len() >= 20 {
            break;
        }
        cur = next.as_str();
    }
    cur.to_string()
}

fn collect_antigravity() -> Vec<Artifact> {
    let mut ref_by_cid: HashMap<String, String> = HashMap::new();
    for r in antigravity::list_project_refs() {
        for p in &r.session_paths {
            if let Some(stem) = p.file_stem().and_then(|s| s.to_str()) {
                ref_by_cid
                    .entry(stem.to_lowercase())
                    .or_insert_with(|| r.display_name.clone());
            }
        }
    }
    let (parents, _) = antigravity::parent_index_full();
    let roots = paths::antigravity_roots();
    let mut out = Vec::new();

    for root in roots {
        for (base, zone) in [
            (root.join("brain"), "brain"),
            (root.join("scratch").join("teamwork"), "teamwork"),
        ] {
            if !base.is_dir() {
                continue;
            }
            let Ok(entries) = fs::read_dir(&base) else {
                continue;
            };
            for entry in entries.flatten() {
                let cid_dir = entry.path();
                if !cid_dir.is_dir() {
                    continue;
                }
                let Some(cid) = cid_dir.file_name().and_then(|s| s.to_str()) else {
                    continue;
                };
                let owner = root_of(cid, &parents);
                let project = ref_by_cid
                    .get(&owner.to_lowercase())
                    .or_else(|| ref_by_cid.get(&cid.to_lowercase()))
                    .cloned()
                    .unwrap_or_default();
                let mut title = antigravity::session_title(&owner);
                if title.is_empty() && owner != cid {
                    title = antigravity::session_title(cid);
                }

                let mut files = Vec::new();
                walk_files(&cid_dir, &mut files);
                let mut sys_groups: BTreeMap<Vec<String>, (usize, u64, i64, PathBuf)> =
                    BTreeMap::new();

                for f in files {
                    let Ok(rel_path) = f.strip_prefix(&cid_dir) else {
                        continue;
                    };
                    let rel_parts: Vec<String> = rel_path
                        .components()
                        .map(|c| c.as_os_str().to_string_lossy().into_owned())
                        .collect();
                    let Some((sz, mt)) = stat_size_mtime(&f) else {
                        continue;
                    };
                    if rel_parts
                        .first()
                        .map(|s| s.eq_ignore_ascii_case(".system_generated"))
                        .unwrap_or(false)
                    {
                        let key_len = if rel_parts.len() > 2
                            && rel_parts[1].eq_ignore_ascii_case("logs")
                            && (rel_parts[2].eq_ignore_ascii_case("chunks")
                                || rel_parts[2].eq_ignore_ascii_case("media"))
                        {
                            3
                        } else if rel_parts.len() > 1 {
                            2
                        } else {
                            rel_parts.len()
                        };
                        let key: Vec<String> = rel_parts[..key_len].to_vec();
                        let mut sub = cid_dir.clone();
                        for seg in &key {
                            sub.push(seg);
                        }
                        let grp = sys_groups.entry(key).or_insert((0, 0, 0, sub));
                        grp.0 += 1;
                        grp.1 += sz;
                        grp.2 = grp.2.max(mt);
                        continue;
                    }
                    let fname = f
                        .file_name()
                        .and_then(|s| s.to_str())
                        .unwrap_or_default();
                    let kind = if zone == "teamwork" {
                        "worker"
                    } else {
                        classify(&rel_parts, fname)
                    };
                    out.push(Artifact {
                        source: "antigravity".to_string(),
                        session_id: owner.clone(),
                        session_title: title.clone(),
                        project: project.clone(),
                        path: f,
                        kind: kind.to_string(),
                        zone: zone.to_string(),
                        size: sz,
                        mtime_ns: mt,
                        count: 1,
                    });
                }

                for (key, (n, total, mt, sub)) in sys_groups {
                    let kind = if key
                        .last()
                        .map(|s| s.eq_ignore_ascii_case("media"))
                        .unwrap_or(false)
                    {
                        "media"
                    } else {
                        "internal"
                    };
                    out.push(Artifact {
                        source: "antigravity".to_string(),
                        session_id: owner.clone(),
                        session_title: title.clone(),
                        project: project.clone(),
                        path: sub,
                        kind: kind.to_string(),
                        zone: zone.to_string(),
                        size: total,
                        mtime_ns: mt,
                        count: n,
                    });
                }
            }
        }
    }
    out
}

static PLAN_RE: Lazy<BytesRegex> = Lazy::new(|| {
    BytesRegex::new(r#""planFilePath"\s*:\s*"((?:[^"\\]|\\.)*)""#).expect("valid regex")
});

type PlanCacheMap = HashMap<String, ((i64, u64), Vec<String>)>;
static PLAN_LINKS: Lazy<Mutex<PlanCacheMap>> = Lazy::new(|| Mutex::new(HashMap::new()));

fn scan_plan_links(jsonl: &Path) -> Vec<String> {
    let key = normcase_path(&jsonl.to_string_lossy());
    let Some((sz, mt)) = stat_size_mtime(jsonl) else {
        return Vec::new();
    };
    let sig = (mt, sz);
    {
        let guard = PLAN_LINKS.lock().unwrap_or_else(|e| e.into_inner());
        if let Some((cached_sig, plans)) = guard.get(&key) {
            if *cached_sig == sig {
                return plans.clone();
            }
        }
    }
    let Ok(data) = fs::read(jsonl) else {
        return Vec::new();
    };
    let mut plans = Vec::new();
    if data.windows(12).any(|w| w == b"planFilePath") {
        for cap in PLAN_RE.captures_iter(&data) {
            if let Some(m) = cap.get(1) {
                let mut quoted = Vec::with_capacity(m.as_bytes().len() + 2);
                quoted.push(b'"');
                quoted.extend_from_slice(m.as_bytes());
                quoted.push(b'"');
                if let Ok(decoded) = serde_json::from_slice::<String>(&quoted) {
                    plans.push(normcase_path(&decoded));
                }
            }
        }
    }
    let mut guard = PLAN_LINKS.lock().unwrap_or_else(|e| e.into_inner());
    guard.insert(key, (sig, plans.clone()));
    plans
}

fn collect_claude() -> Vec<Artifact> {
    let mut out = Vec::new();
    let roots = paths::claude_config_dirs();

    let mut sid2proj: HashMap<String, String> = HashMap::new();
    let mut jsonls: Vec<PathBuf> = Vec::new();

    for root in &roots {
        let projs = root.join("projects");
        let Ok(hdirs) = fs::read_dir(&projs) else {
            continue;
        };
        for hd_entry in hdirs.flatten() {
            let hd = hd_entry.path();
            if !hd.is_dir() {
                continue;
            }
            let hd_name = hd
                .file_name()
                .and_then(|s| s.to_str())
                .unwrap_or_default()
                .to_string();
            let Ok(files) = fs::read_dir(&hd) else {
                continue;
            };
            for f_entry in files.flatten() {
                let p = f_entry.path();
                if p.extension().and_then(|e| e.to_str()) == Some("jsonl") && p.is_file() {
                    if let Some(stem) = p.file_stem().and_then(|s| s.to_str()) {
                        sid2proj.entry(stem.to_string()).or_insert_with(|| hd_name.clone());
                    }
                    jsonls.push(p);
                }
            }
        }
    }

    let mut plan2sid: HashMap<String, String> = HashMap::new();
    let mut scanned_links = false;
    for root in &roots {
        let plans_dir = root.join("plans");
        if !plans_dir.is_dir() {
            continue;
        }
        let mut plan_files = Vec::new();
        walk_files(&plans_dir, &mut plan_files);
        if plan_files.is_empty() {
            continue;
        }
        if !scanned_links {
            scanned_links = true;
            for j in &jsonls {
                if let Some(stem) = j.file_stem().and_then(|s| s.to_str()) {
                    for p in scan_plan_links(j) {
                        plan2sid.entry(p).or_insert_with(|| stem.to_string());
                    }
                }
            }
        }
        for f in plan_files {
            let key = normcase_path(&f.to_string_lossy());
            let sid = plan2sid.get(&key).cloned().unwrap_or_default();
            let Some((sz, mt)) = stat_size_mtime(&f) else {
                continue;
            };
            let proj = sid2proj.get(&sid).cloned().unwrap_or_default();
            out.push(Artifact {
                source: "claude".to_string(),
                session_id: sid,
                session_title: String::new(),
                project: proj,
                path: f,
                kind: "plan".to_string(),
                zone: "plans".to_string(),
                size: sz,
                mtime_ns: mt,
                count: 1,
            });
        }
    }

    for root in &roots {
        let fh = root.join("file-history");
        let Ok(sid_dirs) = fs::read_dir(&fh) else {
            continue;
        };
        for sd_entry in sid_dirs.flatten() {
            let sd = sd_entry.path();
            if !sd.is_dir() {
                continue;
            }
            let sid = sd
                .file_name()
                .and_then(|s| s.to_str())
                .unwrap_or_default()
                .to_string();
            let proj = sid2proj.get(&sid).cloned().unwrap_or_default();
            let mut files = Vec::new();
            walk_files(&sd, &mut files);
            for f in files {
                let Some((sz, mt)) = stat_size_mtime(&f) else {
                    continue;
                };
                out.push(Artifact {
                    source: "claude".to_string(),
                    session_id: sid.clone(),
                    session_title: String::new(),
                    project: proj.clone(),
                    path: f,
                    kind: "backup".to_string(),
                    zone: "file-history".to_string(),
                    size: sz,
                    mtime_ns: mt,
                    count: 1,
                });
            }
        }
    }

    out
}

/// Collects all external session artifacts across Antigravity and Claude Code, sorted by `mtime_ns` descending.
pub fn collect(mut progress: Option<&mut dyn FnMut(&str, usize)>) -> Vec<Artifact> {
    let mut out = collect_antigravity();
    if let Some(ref mut cb) = progress {
        cb("antigravity", out.len());
    }
    out.extend(collect_claude());
    if let Some(ref mut cb) = progress {
        cb("claude", out.len());
    }
    out.sort_by_key(|a| std::cmp::Reverse(a.mtime_ns));
    out
}

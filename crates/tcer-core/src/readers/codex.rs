//! Codex (`~/.codex`) local-session reader (`.jsonl` and `.jsonl.zst` cold rollouts).
//!
//! Ported 1:1 from `tcer/core/codex_reader.py`:
//! - Head-only `session_meta` discovery + thread-id snapshot deduplication (resume keeps max `(mtime_ns, size)`)
//! - Recursive sub-agent rollout folding (`parent_thread_id` / `source.subagent.thread_spawn.parent_thread_id`)
//! - `total_token_usage` monotonic delta metering (`last_token_usage` fallback on reset; `cache_write` subset of `input`)
//! - `RequestTimer` for `est_output_tps`
//! - `apply_patch` (`response_item`) + `patch_apply_end.changes` (`event_msg` fallback) self-rework LOC replay
//! - Deleted-file filtering in `sessions_for_project` (`AGENTS.md` #27/#47)

use crate::loc::{is_code, is_doc_file, is_test_file, merge_session_locs, nlines, SessionLoc};
use crate::models::{ProjectRef, SessionMeta, TokenUsage, ToolOp, TurnStat};
use crate::parse_util::{as_int, basename_of, first_str, normalize_cwd};
use crate::paths::{codex_dir, codex_sessions_dir, encode_hash};
use crate::pricing;
use crate::readers::{parse_json_line_lossy, parse_timestamp_ms, truncate_summary};
use crate::user_input::is_machine_orchestration_text;
use once_cell::sync::Lazy;
use regex::Regex;
use serde_json::{json, Value};
use std::collections::{BTreeMap, HashMap, HashSet};
use std::fs::{self, File};
use std::io::{BufRead, BufReader, Read};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::UNIX_EPOCH;

pub const NO_CWD_KEY: &str = "__codex_no_cwd__";
pub const NO_CWD_LABEL: &str = "Codex 无工作目录";
const SAME_FLUSH_SLACK_MS: i64 = 100;
const TOKEN_FIELDS: &[&str] = &[
    "input_tokens",
    "cached_input_tokens",
    "cache_write_input_tokens",
    "output_tokens",
    "reasoning_output_tokens",
];

static EXIT_RE_1: Lazy<Regex> =
    Lazy::new(|| Regex::new(r"Process exited with code\s+(-?\d+)").unwrap());
static EXIT_RE_2: Lazy<Regex> = Lazy::new(|| Regex::new(r"\bExit code:\s*(-?\d+)").unwrap());
static FILENAME_SID_RE: Lazy<Regex> = Lazy::new(|| {
    Regex::new(
        r"rollout-\d{4}-\d{2}-\d{2}T\d{2}-\d{2}-\d{2}-([^_]+?)(?:_[^.]+)?\.jsonl(?:\.zst)?$",
    )
    .unwrap()
});

/// Rust always supports `.jsonl.zst` via the `zstd` crate.
pub fn zstd_supported() -> bool {
    true
}

pub fn open_reader(path: &Path) -> Option<Box<dyn BufRead>> {
    let file = File::open(path).ok()?;
    let is_zst = path
        .file_name()
        .map(|n| n.to_string_lossy().ends_with(".zst"))
        .unwrap_or(false);
    if is_zst {
        let dec = zstd::stream::read::Decoder::new(BufReader::with_capacity(64 * 1024, file)).ok()?;
        Some(Box::new(BufReader::with_capacity(64 * 1024, dec)))
    } else {
        Some(Box::new(BufReader::with_capacity(64 * 1024, file)))
    }
}

/// Iterate parsed JSON objects from a Codex `.jsonl` or `.jsonl.zst` rollout.
pub fn iter_events<F>(path: &Path, mut callback: F)
where
    F: FnMut(Value) -> bool,
{
    let Some(mut reader) = open_reader(path) else {
        return;
    };
    let mut buf = Vec::with_capacity(8192);
    let mut ordinal = 0u64;
    let mut history_start = 0u64;
    loop {
        if buf.capacity() > 131_072 {
            buf = Vec::with_capacity(8192);
        } else {
            buf.clear();
        }
        let Ok(n) = reader.read_until(b'\n', &mut buf) else {
            break;
        };
        if n == 0 {
            break;
        }
        let trimmed = trim_ascii_bytes(&buf);
        if trimmed.is_empty() {
            continue;
        }
        // Preserve the child's own header at ordinal 0. The copied prefix can
        // contain the parent's session_meta, prompts, tool calls and edits.
        let current = ordinal;
        ordinal += 1;
        if current > 0 && current < history_start {
            continue;
        }
        let Some(obj) = parse_json_line_lossy(trimmed) else {
            continue;
        };
        if current == 0 {
            history_start = child_history_start(&obj);
        }
        if !obj.is_object() {
            continue;
        }
        if !callback(obj) {
            break;
        }
    }
}

pub(crate) fn child_history_start(header: &Value) -> u64 {
    if header.get("type").and_then(Value::as_str) != Some("session_meta")
        || parent_thread_id(header.get("payload")).is_none()
    {
        return 0;
    }
    header["payload"]["subagent_history_start_ordinal"].as_u64().unwrap_or(0)
}

fn trim_ascii_bytes(mut s: &[u8]) -> &[u8] {
    while let Some(&first) = s.first() {
        if first.is_ascii_whitespace() {
            s = &s[1..];
        } else {
            break;
        }
    }
    while let Some(&last) = s.last() {
        if last.is_ascii_whitespace() {
            s = &s[..s.len() - 1];
        } else {
            break;
        }
    }
    s
}

#[derive(Debug, Clone)]
pub struct CodexUserMsg {
    pub text: String,
    pub images: i64,
    pub local_images: i64,
}

fn list_len(v: Option<&Value>) -> i64 {
    v.and_then(|x| x.as_array()).map(|a| a.len() as i64).unwrap_or(0)
}

fn message_text(content: Option<&Value>) -> String {
    let Some(c) = content else {
        return String::new();
    };
    if let Some(s) = c.as_str() {
        return s.to_string();
    }
    let Some(arr) = c.as_array() else {
        return String::new();
    };
    let mut parts = Vec::new();
    for it in arr {
        let Some(map) = it.as_object() else {
            continue;
        };
        for key in ["text", "input_text", "output_text"] {
            if let Some(v) = map.get(key).and_then(|x| x.as_str()).filter(|s| !s.is_empty()) {
                parts.push(v.to_string());
                break;
            }
        }
    }
    parts.join("\n")
}

fn parse_user_message(obj: &Value) -> Option<CodexUserMsg> {
    let pl = obj.get("payload")?.as_object()?;
    let typ = obj.get("type").and_then(|v| v.as_str()).unwrap_or("");
    let (text, images, local_images) = if typ == "event_msg"
        && pl.get("type").and_then(|v| v.as_str()) == Some("user_message")
    {
        let txt = pl
            .get("message")
            .and_then(|v| v.as_str())
            .map(|s| s.trim().to_string())
            .unwrap_or_default();
        (
            txt,
            list_len(pl.get("images")),
            list_len(pl.get("local_images")),
        )
    } else if typ == "response_item"
        && pl.get("type").and_then(|v| v.as_str()) == Some("message")
        && pl.get("role").and_then(|v| v.as_str()) == Some("user")
    {
        let raw_content = pl.get("content");
        let kinds = pl
            .get("internal_chat_message_metadata_passthrough")
            .and_then(|v| v.as_object())
            .and_then(|m| m.get("content_item_kinds"))
            .and_then(|v| v.as_array())
            .filter(|k| !k.is_empty());

        let filtered_content: Value;
        let content_ref: Option<&Value> = if let Some(ks) = kinds {
            if !ks
                .iter()
                .any(|k| k.as_str().map(|s| s.starts_with("user.")).unwrap_or(false))
            {
                return None;
            }
            if let Some(arr) = raw_content.and_then(|v| v.as_array()) {
                if arr.len() == ks.len() {
                    let kept: Vec<Value> = arr
                        .iter()
                        .zip(ks.iter())
                        .filter(|(_, k)| {
                            k.as_str().map(|s| s.starts_with("user.")).unwrap_or(false)
                        })
                        .map(|(c, _)| c.clone())
                        .collect();
                    filtered_content = Value::Array(kept);
                    Some(&filtered_content)
                } else {
                    raw_content
                }
            } else {
                raw_content
            }
        } else {
            raw_content
        };

        let txt = message_text(content_ref).trim().to_string();
        if kinds.is_none()
            && [
                "# AGENTS.md instructions for ",
                "<environment_context>",
                "<permissions instructions>",
                "<skills_instructions>",
                "<recommended_plugins>",
                "<turn_aborted>",
                "<subagent_notification>",
                "A previous language model has been working",
                "Another language model started to solve this problem",
            ]
            .iter()
            .any(|p| txt.starts_with(p))
        {
            return None;
        }
        let imgs = content_ref
            .and_then(|v| v.as_array())
            .map(|arr| {
                arr.iter()
                    .filter(|c| {
                        c.as_object()
                            .and_then(|m| m.get("type"))
                            .and_then(|v| v.as_str())
                            == Some("input_image")
                    })
                    .count() as i64
            })
            .unwrap_or(0);
        (txt, imgs, 0)
    } else {
        return None;
    };

    if !text.is_empty() && is_machine_orchestration_text(&text) {
        return None;
    }
    if text.is_empty() && images == 0 && local_images == 0 {
        return None;
    }
    Some(CodexUserMsg {
        text: if text.is_empty() {
            "[图片消息]".to_string()
        } else {
            text
        },
        images,
        local_images,
    })
}

/// Pair duplicate `response_item` / `event_msg` user message representations without swallowing genuine repeats.
pub fn events_with_user_messages<F>(path: &Path, mut callback: F)
where
    F: FnMut(Value, Option<CodexUserMsg>) -> bool,
{
    paired_events(path, |obj, msg, _| callback(obj, msg));
}

fn paired_events(path: &Path, mut callback: impl FnMut(Value, Option<CodexUserMsg>, usize) -> bool) {
    let mut seen_ids: HashSet<String> = HashSet::new();
    let mut pending: Option<(String, String)> = None;
    execution_events(path, |obj, wrapped| {
        let mut msg = parse_user_message(&obj);
        let otype = obj
            .get("type")
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .to_string();
        if let Some(ref m) = msg {
            let mid = obj
                .get("payload")
                .and_then(|v| v.as_object())
                .and_then(|pl| pl.get("id"))
                .and_then(|v| v.as_str())
                .filter(|s| !s.is_empty());
            let duplicate = mid.map(|id| seen_ids.contains(id)).unwrap_or(false);
            if let Some(id) = mid {
                seen_ids.insert(id.to_string());
            }
            let key = (otype.clone(), m.text.clone());
            if duplicate {
                msg = None;
            } else if let Some((ref p_type, ref p_text)) = pending {
                if p_type != &key.0 && p_text == &key.1 {
                    msg = None;
                    pending = None;
                } else {
                    pending = Some(key);
                }
            } else {
                pending = Some(key);
            }
        } else if let Some(pl) = obj.get("payload").and_then(|v| v.as_object()) {
            let ptype = pl.get("type").and_then(|v| v.as_str()).unwrap_or("");
            let prole = pl.get("role").and_then(|v| v.as_str()).unwrap_or("");
            let clears = (otype == "response_item" && prole != "developer" && ptype != "message")
                || prole == "assistant"
                || matches!(
                    ptype,
                    "task_complete"
                        | "turn_complete"
                        | "turn_aborted"
                        | "agent_message"
                        | "token_count"
                );
            if clears {
                pending = None;
            }
        }
        callback(obj, msg, wrapped)
    });
}

/// Recursively collect Codex session `.jsonl` and `.jsonl.zst` files (skipping `.zst` if plain `.jsonl` sibling exists).
pub fn discover_sessions() -> Vec<PathBuf> {
    let base = codex_sessions_dir();
    if !base.is_dir() {
        return Vec::new();
    }
    let mut jsonls = Vec::new();
    let mut zsts = Vec::new();
    let mut stack = vec![base];
    while let Some(cur) = stack.pop() {
        let Ok(rd) = fs::read_dir(&cur) else {
            continue;
        };
        for entry in rd.flatten() {
            let p = entry.path();
            if p.is_dir() {
                stack.push(p);
            } else if let Some(name) = p.file_name().and_then(|n| n.to_str()) {
                if name.ends_with(".jsonl") {
                    jsonls.push(p);
                } else if name.ends_with(".jsonl.zst") {
                    let plain = p.with_file_name(&name[..name.len() - 4]);
                    if !plain.exists() {
                        zsts.push(p);
                    }
                }
            }
        }
    }
    jsonls.extend(zsts);
    jsonls.sort();
    jsonls
}

static INDEX_TITLES_CACHE: Lazy<Mutex<Option<(String, (i128, u64), Arc<HashMap<String, String>>)>>> =
    Lazy::new(|| Mutex::new(None));

fn index_titles() -> Arc<HashMap<String, String>> {
    let p = codex_dir().join("session_index.jsonl");
    let pstr = p.to_string_lossy().into_owned();
    let Some(sig) = crate::cache::stat_signature(&p) else {
        if let Ok(mut g) = INDEX_TITLES_CACHE.lock() {
            *g = None;
        }
        return Arc::default();
    };
    if let Ok(g) = INDEX_TITLES_CACHE.lock() {
        if let Some((ref cp, csig, ref map)) = *g {
            if cp == &pstr && csig == sig {
                return map.clone();
            }
        }
    }
    let mut titles = HashMap::new();
    if let Ok(mut fh) = File::open(&p) {
        let mut raw = Vec::new();
        if fh.read_to_end(&mut raw).is_ok() {
            let text = String::from_utf8_lossy(&raw);
            for line in text.lines() {
                let Ok(obj) = serde_json::from_str::<Value>(line) else {
                    continue;
                };
                if let (Some(sid), Some(title)) = (
                    obj.get("id").and_then(|v| v.as_str()),
                    obj.get("thread_name").and_then(|v| v.as_str()),
                ) {
                    let trimmed = title.trim();
                    if !trimmed.is_empty() {
                        titles.insert(sid.to_string(), trimmed.to_string());
                    }
                }
            }
        }
    }
    let titles = Arc::new(titles);
    if let Ok(mut g) = INDEX_TITLES_CACHE.lock() {
        *g = Some((pstr, sig, titles.clone()));
    }
    titles
}

pub(crate) fn head_payload(path: &Path, max_lines: usize) -> Option<Value> {
    let mut reader = open_reader(path)?;
    let mut buf = Vec::with_capacity(2048);
    for _ in 0..max_lines {
        buf.clear();
        let Ok(n) = reader.read_until(b'\n', &mut buf) else {
            break;
        };
        if n == 0 {
            break;
        }
        let trimmed = trim_ascii_bytes(&buf);
        if trimmed.is_empty() {
            continue;
        }
        let Some(obj) = parse_json_line_lossy(trimmed) else {
            continue;
        };
        if obj.get("type").and_then(|v| v.as_str()) == Some("session_meta") {
            if let Some(pl) = obj.get("payload").filter(|v| v.is_object()) {
                return Some(pl.clone());
            }
        }
    }
    None
}

fn session_head_meta(path: &Path) -> Option<(Option<String>, Option<String>)> {
    let pl = head_payload(path, 16)?;
    let sid = first_str(&[
        pl.get("id").and_then(|v| v.as_str()),
        pl.get("session_id").and_then(|v| v.as_str()),
    ])
    .map(str::to_string);
    let cwd = normalize_cwd(pl.get("cwd").and_then(|v| v.as_str()));
    Some((sid, cwd))
}

fn parent_thread_id(pl: Option<&Value>) -> Option<String> {
    let map = pl?.as_object()?;
    if let Some(pid) = map
        .get("parent_thread_id")
        .and_then(|v| v.as_str())
        .filter(|s| !s.is_empty())
    {
        return Some(pid.to_string());
    }
    map.get("source")
        .and_then(|v| v.as_object())
        .and_then(|s| s.get("subagent"))
        .and_then(|v| v.as_object())
        .and_then(|sub| sub.get("thread_spawn"))
        .and_then(|v| v.as_object())
        .and_then(|sp| sp.get("parent_thread_id"))
        .and_then(|v| v.as_str())
        .filter(|s| !s.is_empty())
        .map(str::to_string)
}

pub fn parent_thread_id_of(payload: Option<&Value>) -> Option<String> {
    parent_thread_id(payload)
}

fn sessions_dir_signature(base: &Path) -> Vec<(String, i128, u64)> {
    let mut sig = Vec::new();
    let mut stack = vec![base.to_path_buf()];
    while let Some(d) = stack.pop() {
        let Ok(meta) = fs::metadata(&d) else {
            continue;
        };
        let mtime = meta
            .modified()
            .ok()
            .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
            .map(|dur| dur.as_nanos() as i128)
            .unwrap_or(0);
        sig.push((d.to_string_lossy().into_owned(), mtime, 0));
        if let Ok(rd) = fs::read_dir(&d) {
            for e in rd.flatten() {
                let p = e.path();
                if p.is_dir() {
                    stack.push(p);
                } else if p
                    .file_name()
                    .and_then(|n| n.to_str())
                    .is_some_and(|s| s.ends_with(".jsonl") || s.ends_with(".jsonl.zst"))
                {
                    if let Ok(fmeta) = e.metadata() {
                        let fmtime = fmeta
                            .modified()
                            .ok()
                            .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
                            .map(|dur| dur.as_nanos() as i128)
                            .unwrap_or(0);
                        sig.push((p.to_string_lossy().into_owned(), fmtime, fmeta.len()));
                    }
                }
            }
        }
    }
    sig.sort();
    sig
}

type ThreadIndexTuple = (
    (String, Vec<(String, i128, u64)>),
    HashMap<String, Vec<PathBuf>>,
    HashMap<PathBuf, Option<String>>,
);

static THREAD_INDEX_CACHE: Lazy<Mutex<Option<ThreadIndexTuple>>> = Lazy::new(|| Mutex::new(None));

pub fn reset_thread_index_cache() {
    if let Ok(mut g) = THREAD_INDEX_CACHE.lock() {
        *g = None;
    }
}

/// Reuse the last discovery snapshot for metadata-only live polling. Never
/// enumerate or read the user's source tree to watch an execution log.
pub fn known_children(paths: &[PathBuf]) -> Vec<PathBuf> {
    let Ok(guard) = THREAD_INDEX_CACHE.lock() else { return Vec::new() };
    let Some((_, children, by_path)) = guard.as_ref() else { return Vec::new() };
    paths.iter()
        .filter(|p| by_path.get(*p).is_some_and(Option::is_some))
        .flat_map(|p| children_in_index(p, children, by_path))
        .collect()
}

pub fn thread_index() -> (
    HashMap<String, Vec<PathBuf>>,
    HashMap<PathBuf, Option<String>>,
) {
    let base = codex_sessions_dir();
    let sig = (
        base.to_string_lossy().into_owned(),
        sessions_dir_signature(&base),
    );
    if let Ok(g) = THREAD_INDEX_CACHE.lock() {
        if let Some((ref csig, ref children, ref tid_map)) = *g {
            if csig == &sig {
                return (children.clone(), tid_map.clone());
            }
        }
    }

    let paths = discover_sessions();
    let mut tid_by_path: HashMap<PathBuf, Option<String>> = HashMap::new();
    let mut parent_by_path: HashMap<PathBuf, Option<String>> = HashMap::new();
    for p in &paths {
        let pl = head_payload(p, 16);
        let tid = pl.as_ref().and_then(|v| {
            first_str(&[
                v.get("id").and_then(|x| x.as_str()),
                v.get("session_id").and_then(|x| x.as_str()),
            ])
            .map(str::to_string)
        });
        let par = parent_thread_id(pl.as_ref());
        tid_by_path.insert(p.clone(), tid);
        parent_by_path.insert(p.clone(), par);
    }

    let mut kept = dedupe_by_session_id(&paths, &tid_by_path);
    kept.sort();
    let known: HashSet<String> = kept
        .iter()
        .filter_map(|p| tid_by_path.get(p).and_then(|t| t.clone()))
        .collect();
    let mut children: HashMap<String, Vec<PathBuf>> = HashMap::new();
    for p in &kept {
        if let Some(Some(par)) = parent_by_path.get(p) {
            let own_tid = tid_by_path.get(p).and_then(|t| t.as_deref());
            if known.contains(par) && Some(par.as_str()) != own_tid {
                children.entry(par.clone()).or_default().push(p.clone());
            }
        }
    }

    if let Ok(mut g) = THREAD_INDEX_CACHE.lock() {
        *g = Some((sig, children.clone(), tid_by_path.clone()));
    }
    (children, tid_by_path)
}

/// All descendant sub-agent rollout files folded into `path`.
pub fn folded_children(path: &Path) -> Vec<PathBuf> {
    let (children, tid_by_path) = thread_index();
    children_in_index(path, &children, &tid_by_path)
}

pub(crate) fn children_in_index(
    path: &Path,
    children: &HashMap<String, Vec<PathBuf>>,
    tid_by_path: &HashMap<PathBuf, Option<String>>,
) -> Vec<PathBuf> {
    let tid = tid_by_path
        .get(path)
        .and_then(|t| t.clone())
        .or_else(|| {
            head_payload(path, 16).and_then(|pl| {
                first_str(&[
                    pl.get("id").and_then(|x| x.as_str()),
                    pl.get("session_id").and_then(|x| x.as_str()),
                ])
                .map(str::to_string)
            })
        });
    let Some(root_tid) = tid.filter(|s| !s.is_empty()) else {
        return Vec::new();
    };
    let mut out = Vec::new();
    let mut seen = HashSet::new();
    seen.insert(root_tid.clone());
    let mut queue = std::collections::VecDeque::new();
    queue.push_back(root_tid);
    while let Some(cur) = queue.pop_front() {
        if let Some(cs) = children.get(&cur) {
            for c in cs {
                let cid = tid_by_path.get(c).and_then(|t| t.clone());
                if let Some(ref id_s) = cid {
                    if !seen.insert(id_s.clone()) {
                        continue;
                    }
                    queue.push_back(id_s.clone());
                }
                if c != path {
                    out.push(c.clone());
                }
            }
        }
    }
    out
}

fn dedupe_by_session_id(
    paths: &[PathBuf],
    sid_by_path: &HashMap<PathBuf, Option<String>>,
) -> Vec<PathBuf> {
    let mut order: Vec<String> = Vec::new();
    let mut best: HashMap<String, (PathBuf, (i128, u64))> = HashMap::new();
    for p in paths {
        let sid = sid_by_path
            .get(p)
            .and_then(|s| s.clone())
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| format!("__noid__{}", p.to_string_lossy()));
        let rank = crate::cache::stat_signature(p).unwrap_or((0, 0));
        match best.get(&sid) {
            None => {
                order.push(sid.clone());
                best.insert(sid, (p.clone(), rank));
            }
            Some((_, prev_rank)) => {
                if rank > *prev_rank {
                    best.insert(sid, (p.clone(), rank));
                }
            }
        }
    }
    order
        .into_iter()
        .filter_map(|sid| best.remove(&sid).map(|(p, _)| p))
        .collect()
}

fn display_name_for_cwd(cwd: Option<&str>) -> String {
    let Some(c) = cwd.filter(|s| !s.is_empty()) else {
        return NO_CWD_LABEL.to_string();
    };
    let base = basename_of(c);
    if base.is_empty() {
        c.to_string()
    } else {
        base
    }
}

/// Group Codex sessions by normalized working directory for the unified project list.
pub fn list_project_refs() -> Vec<ProjectRef> {
    let paths = discover_sessions();
    let mut sid_by_path: HashMap<PathBuf, Option<String>> = HashMap::new();
    let mut cwd_by_path: HashMap<PathBuf, Option<String>> = HashMap::new();
    for p in &paths {
        if let Some((sid, cwd)) = session_head_meta(p) {
            sid_by_path.insert(p.clone(), sid);
            cwd_by_path.insert(p.clone(), cwd);
        } else {
            let meta = read_session_meta(p);
            sid_by_path.insert(p.clone(), meta.session_id);
            cwd_by_path.insert(p.clone(), normalize_cwd(meta.cwd.as_deref()));
        }
    }

    let deduped = dedupe_by_session_id(&paths, &sid_by_path);
    let (children, _) = thread_index();
    let folded: HashSet<PathBuf> = children.values().flatten().cloned().collect();
    let main_paths: Vec<PathBuf> = deduped.into_iter().filter(|p| !folded.contains(p)).collect();

    let mut group_order: Vec<String> = Vec::new();
    let mut groups: HashMap<String, Vec<PathBuf>> = HashMap::new();
    let mut cwd_by_key: HashMap<String, Option<String>> = HashMap::new();
    for p in main_paths {
        let cwd = cwd_by_path.get(&p).and_then(|c| c.clone());
        let key = match cwd.as_deref() {
            Some(c) if !c.is_empty() => encode_hash(c),
            _ => NO_CWD_KEY.to_string(),
        };
        if !groups.contains_key(&key) {
            group_order.push(key.clone());
            cwd_by_key.insert(key.clone(), cwd);
        }
        groups.entry(key).or_default().push(p);
    }

    let mut refs = Vec::new();
    for key in group_order {
        let mut group_paths = groups.remove(&key).unwrap_or_default();
        group_paths.sort();
        let cwd = cwd_by_key.remove(&key).flatten();
        let display_name = display_name_for_cwd(cwd.as_deref());
        let path = cwd.as_ref().map(PathBuf::from);
        refs.push(ProjectRef {
            source: "codex".to_string(),
            key,
            display_name,
            cwd,
            path,
            session_paths: group_paths,
            config_root: None,
        });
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

pub fn sessions_for_ref(r: &ProjectRef) -> Vec<PathBuf> {
    r.session_paths
        .iter()
        .filter(|p| p.is_file())
        .cloned()
        .collect()
}

pub fn sessions_for_project(project: &str) -> Vec<PathBuf> {
    resolve_project(project)
        .map(|r| sessions_for_ref(&r))
        .unwrap_or_default()
}

fn json_label(v: Option<&Value>) -> Option<String> {
    let val = v?;
    match val {
        Value::Null | Value::Bool(_) => None,
        Value::String(s) if !s.is_empty() => Some(s.clone()),
        Value::String(_) => None,
        Value::Number(n) => Some(n.to_string()),
        Value::Object(map) => {
            for key in ["mode", "type", "kind", "name"] {
                if let Some(s) = map.get(key).and_then(|x| x.as_str()).filter(|s| !s.is_empty()) {
                    return Some(s.to_string());
                }
            }
            // Sort keys deterministically like Python `sort_keys=True`
            let sorted: BTreeMap<String, Value> =
                map.iter().map(|(k, v)| (k.clone(), v.clone())).collect();
            serde_json::to_string(&sorted).ok()
        }
        _ => serde_json::to_string(val).ok(),
    }
}

fn session_id_from_filename(path: &Path) -> Option<String> {
    let name = path.file_name()?.to_string_lossy();
    if let Some(caps) = FILENAME_SID_RE.captures(&name) {
        if let Some(m) = caps.get(1) {
            return Some(m.as_str().to_string());
        }
    }
    path.file_stem().map(|s| s.to_string_lossy().into_owned())
}

/// Extract lightweight Codex session metadata (stops early once `session_meta`, `turn_context`, and title are found, up to 512 events).
pub fn read_session_meta(path: &Path) -> SessionMeta {
    let mut session_id: Option<String> = None;
    let mut cwd: Option<String> = None;
    let mut originator: Option<String> = None;
    let mut source_label: Option<String> = None;
    let mut cli_version: Option<String> = None;
    let mut model_provider: Option<String> = None;
    let mut thread_source: Option<String> = None;
    let mut git_branch: Option<String> = None;
    let mut git_commit: Option<String> = None;
    let mut git_repository: Option<String> = None;
    let mut approval_policy: Option<String> = None;
    let mut sandbox_policy: Option<String> = None;
    let mut permission_profile: Option<String> = None;
    let mut collaboration_mode: Option<String> = None;
    let mut reasoning_effort: Option<String> = None;
    let mut fallback_title: Option<String> = None;
    let mut got_meta = false;
    let mut got_turn_ctx = false;
    let mut got_title = false;
    let mut is_subagent = false;
    let mut n = 0usize;

    events_with_user_messages(path, |obj, user_msg| {
        n += 1;
        let typ = obj.get("type").and_then(|v| v.as_str()).unwrap_or("");
        if let Some(payload) = obj.get("payload").and_then(|v| v.as_object()) {
            if typ == "session_meta" {
                if let Some(id_s) = first_str(&[
                    payload.get("id").and_then(|v| v.as_str()),
                    payload.get("session_id").and_then(|v| v.as_str()),
                ]) {
                    session_id = Some(id_s.to_string());
                }
                if let Some(c) = payload.get("cwd").and_then(|v| v.as_str()) {
                    cwd = Some(c.to_string());
                }
                if let Some(o) = payload.get("originator").and_then(|v| v.as_str()) {
                    originator = Some(o.to_string());
                }
                match payload.get("source") {
                    Some(Value::String(s)) => source_label = Some(s.clone()),
                    Some(Value::Object(m)) if !m.is_empty() => {
                        if let Some((k, _)) = m.iter().next() {
                            source_label = Some(k.clone());
                        }
                        if m.contains_key("subagent") {
                            is_subagent = true;
                        }
                    }
                    _ => {}
                }
                if payload
                    .get("parent_thread_id")
                    .and_then(|v| v.as_str())
                    .filter(|s| !s.is_empty())
                    .is_some()
                {
                    is_subagent = true;
                }
                if let Some(v) = payload.get("cli_version").and_then(|v| v.as_str()) {
                    cli_version = Some(v.to_string());
                }
                if let Some(v) = payload.get("model_provider").and_then(|v| v.as_str()) {
                    model_provider = Some(v.to_string());
                }
                if let Some(v) = payload.get("thread_source").and_then(|v| v.as_str()) {
                    thread_source = Some(v.to_string());
                }
                if let Some(git) = payload.get("git").and_then(|v| v.as_object()) {
                    if let Some(v) = git.get("branch").and_then(|v| v.as_str()) {
                        git_branch = Some(v.to_string());
                    }
                    if let Some(v) = git.get("commit_hash").and_then(|v| v.as_str()) {
                        git_commit = Some(v.to_string());
                    }
                    if let Some(v) = git.get("repository_url").and_then(|v| v.as_str()) {
                        git_repository = Some(v.to_string());
                    }
                }
                got_meta = true;
            } else if typ == "turn_context" {
                approval_policy = json_label(payload.get("approval_policy")).or(approval_policy.take());
                sandbox_policy = json_label(payload.get("sandbox_policy")).or(sandbox_policy.take());
                permission_profile =
                    json_label(payload.get("permission_profile")).or(permission_profile.take());
                collaboration_mode =
                    json_label(payload.get("collaboration_mode")).or(collaboration_mode.take());
                reasoning_effort = json_label(payload.get("effort")).or(reasoning_effort.take());
                got_turn_ctx = true;
            } else if typ == "event_msg"
                && payload.get("type").and_then(|v| v.as_str()) == Some("thread_settings_applied")
            {
                if let Some(ts_obj) = payload.get("thread_settings").and_then(|v| v.as_object()) {
                    if approval_policy.is_none() {
                        approval_policy = json_label(ts_obj.get("approval_policy"));
                    }
                    if permission_profile.is_none() {
                        permission_profile = json_label(ts_obj.get("permission_profile"));
                    }
                    if collaboration_mode.is_none() {
                        collaboration_mode = json_label(ts_obj.get("collaboration_mode"));
                    }
                    if reasoning_effort.is_none() {
                        reasoning_effort = json_label(ts_obj.get("reasoning_effort"));
                    }
                }
            }
        }
        if let Some(um) = user_msg {
            if fallback_title.is_none() {
                fallback_title = Some(truncate_summary(&um.text, 80));
                got_title = true;
            }
        }
        !((got_meta && got_turn_ctx && got_title) || n >= 512)
    });

    if session_id.is_none() {
        session_id = session_id_from_filename(path);
    }
    let title = session_id
        .as_deref()
        .and_then(|sid| index_titles().get(sid).cloned())
        .or(fallback_title);
    let entrypoint = originator.or(source_label);

    SessionMeta {
        session_id,
        cwd,
        title,
        path: path.to_path_buf(),
        is_subagent,
        entrypoint,
        source: "codex".to_string(),
        cli_version,
        model_provider,
        thread_source,
        git_branch,
        git_commit,
        git_repository,
        approval_policy,
        sandbox_policy,
        permission_profile,
        collaboration_mode,
        reasoning_effort,
    }
}

#[derive(Default)]
struct RequestTimer {
    last_boundary: Option<i64>,
    last_token_count: Option<i64>,
    request_start: Option<i64>,
    last_model_output: Option<i64>,
    tool_output_after_model_output: Option<i64>,
    usage_record: Option<(i64, i64, i64, i64)>,
}

impl RequestTimer {
    fn observe(&mut self, obj: &Value, ts: Option<i64>) {
        let Some(t) = ts else {
            return;
        };
        let typ = obj.get("type").and_then(|v| v.as_str()).unwrap_or("");
        let payload = obj.get("payload").and_then(|v| v.as_object());
        let pt = payload
            .and_then(|p| p.get("type"))
            .and_then(|v| v.as_str())
            .unwrap_or("");
        if typ == "turn_context" {
            self.boundary(t);
        } else if typ == "response_item" {
            if let Some(pl) = payload {
                if pt == "message" {
                    if pl.get("role").and_then(|v| v.as_str()) == Some("assistant") {
                        self.model_output(t);
                    } else {
                        self.boundary(t);
                    }
                } else if pt == "reasoning" {
                    self.model_output(t);
                } else if pt.ends_with("_output") {
                    self.boundary(t);
                    if self.last_model_output.is_some() {
                        self.tool_output_after_model_output = Some(t);
                    }
                } else if pt.ends_with("_call") {
                    self.model_output(t);
                }
            }
        } else if typ == "token_usage_record" {
            if let Some(usage) = payload
                .and_then(|p| p.get("usage"))
                .and_then(|v| v.as_object())
            {
                let inp = usage.get("input_tokens").map(as_int).unwrap_or(0);
                let cached = usage
                    .get("cached_input_tokens")
                    .or_else(|| usage.get("cache_read_input_tokens"))
                    .map(as_int)
                    .unwrap_or(0);
                let out = usage.get("output_tokens").map(as_int).unwrap_or(0);
                self.usage_record = Some((t, inp, cached, out));
            } else {
                self.usage_record = None;
            }
        } else if typ == "event_msg"
            && matches!(pt, "task_started" | "turn_started" | "turn_aborted")
        {
            self.reset(t);
        }
    }

    fn boundary(&mut self, ts: i64) {
        self.last_boundary = Some(self.last_boundary.map_or(ts, |b| b.max(ts)));
    }

    fn model_output(&mut self, ts: i64) {
        if self.request_start.is_none() {
            if let Some(ltc) = self.last_token_count {
                if ts - ltc <= SAME_FLUSH_SLACK_MS {
                    return;
                }
            }
            self.request_start = self.last_boundary;
        }
        self.last_model_output = Some(ts);
        self.tool_output_after_model_output = None;
    }

    fn reset(&mut self, ts: i64) {
        self.boundary(ts);
        self.request_start = None;
        self.last_model_output = None;
        self.tool_output_after_model_output = None;
        self.usage_record = None;
    }

    fn finish(
        &mut self,
        token_count_ms: Option<i64>,
        last: Option<&serde_json::Map<String, Value>>,
    ) -> Option<i64> {
        let start = self.request_start.or(self.last_boundary);
        let mut record_end = None;
        if let Some((rts, ri, rc, ro)) = self.usage_record {
            let matches_last = match last {
                None => true,
                Some(l) => {
                    ri == l.get("input_tokens").map(as_int).unwrap_or(0)
                        && rc == l.get("cached_input_tokens").map(as_int).unwrap_or(0)
                        && ro == l.get("output_tokens").map(as_int).unwrap_or(0)
                }
            };
            if matches_last {
                record_end = Some(rts);
            }
        }
        let waited_for_tools = match self.tool_output_after_model_output {
            Some(to_ts) => token_count_ms.map_or(true, |tc| tc - to_ts <= SAME_FLUSH_SLACK_MS),
            None => false,
        };
        let end = if record_end.is_some() {
            record_end
        } else if waited_for_tools {
            self.last_model_output
        } else {
            token_count_ms
        };
        if let Some(tc) = token_count_ms {
            self.boundary(tc);
        }
        self.last_token_count = token_count_ms;
        self.request_start = None;
        self.last_model_output = None;
        self.tool_output_after_model_output = None;
        self.usage_record = None;
        Some(end? - start?)
    }
}

/// Aggregate Codex usage from a main rollout, recursively folding its sub-agent threads.
pub fn aggregate_usage(path: &Path) -> TokenUsage {
    aggregate_with_children(path, &folded_children(path))
}

pub(crate) fn aggregate_with_children(path: &Path, subs: &[PathBuf]) -> TokenUsage {
    let mut u = aggregate_single(path);
    for sub in subs {
        let mut su = aggregate_single(sub);
        su.user_msgs = 0;
        su.image_count = 0;
        su.local_image_count = 0;
        u = u.merge(&su);
    }
    u
}

fn set_max_opt(slot: &mut Option<i64>, val: Option<&Value>) {
    let n = val.map(as_int).unwrap_or(0);
    if n <= 0 {
        return;
    }
    *slot = Some(slot.map_or(n, |cur| cur.max(n)));
}

fn add_rate_limit(u: &mut TokenUsage, rate_limits: Option<&Value>) {
    let Some(rl) = rate_limits.and_then(|v| v.as_object()) else {
        return;
    };
    u.rate_limit_snapshots += 1;
    if let Some(name) = first_str(&[
        rl.get("limit_name").and_then(|v| v.as_str()),
        rl.get("limit_id").and_then(|v| v.as_str()),
    ]) {
        u.rate_limit_names.insert(name.to_string());
    }
    let reached = rl
        .get("rate_limit_reached_type")
        .map(|v| !v.is_null() && v.as_bool() != Some(false) && v.as_str() != Some(""))
        .unwrap_or(false);
    if reached {
        u.rate_limit_reached_count += 1;
    }
    for key in ["primary", "secondary"] {
        if let Some(pct) = rl
            .get(key)
            .and_then(|v| v.as_object())
            .and_then(|w| w.get("used_percent"))
            .filter(|v| !v.is_boolean())
            .and_then(|v| v.as_f64())
        {
            if pct > 0.0 {
                let frac = pct / 100.0;
                u.rate_limit_peak_used = Some(u.rate_limit_peak_used.map_or(frac, |p| p.max(frac)));
            }
        }
    }
}

fn add_token_usage_counts(
    u: &mut TokenUsage,
    cached: i64,
    raw_input: i64,
    cw: i64,
    o: i64,
    reasoning: i64,
    model: &str,
    turn: i64,
    ts: Option<i64>,
) {
    let i = (raw_input - cached - cw).max(0);
    let cr = cached;
    if i + cr + cw + o == 0 {
        u.empty_usage_skipped += 1;
        return;
    }
    let before = (
        u.input_tokens,
        u.cache_read_input_tokens,
        u.cache_creation_input_tokens,
        u.output_tokens,
    );
    u.assistant_msgs += 1;
    u.input_tokens += i;
    u.cache_read_input_tokens += cr;
    u.cache_creation_input_tokens += cw;
    u.output_tokens += o;
    u.reasoning_output_tokens += reasoning;
    u.peak_input_tokens = u.peak_input_tokens.max(i + cr + cw);
    u.bucket(model).add(i, cw, cr, o, 0);
    let after = (
        u.input_tokens,
        u.cache_read_input_tokens,
        u.cache_creation_input_tokens,
        u.output_tokens,
    );
    if after != before {
        u.turn_stats.push(TurnStat {
            turn,
            ts,
            input_tokens: after.0 - before.0,
            cache_write: after.2 - before.2,
            cache_read: after.1 - before.1,
            output_tokens: after.3 - before.3,
            duration_ms: None,
            tool_calls: 0,
            errors: 0,
            model: model.to_string(),
            user_turn: Some(u.user_msgs),
        });
    }
}

pub fn aggregate_single(path: &Path) -> TokenUsage {
    usage_single_with(path, |_, _| true)
}

fn usage_single_with(path: &Path, mut observe: impl FnMut(&Value, usize) -> bool) -> TokenUsage {
    let mut u = TokenUsage::default();
    let mut current_model = String::new();
    let mut turn_idx = 0i64;
    let mut call_id_to_name: HashMap<String, String> = HashMap::new();
    let mut active_duration_ms = 0i64;
    let mut prev_total: [i64; 5] = [0; 5];
    let mut saw_task_started = false;
    let mut timer = RequestTimer::default();

    paired_events(path, |obj, user_msg, wrapped| {
        if !observe(&obj, wrapped) {
            return false;
        }
        if let Some(um) = user_msg {
            u.user_msgs += 1;
            u.image_count += um.images;
            u.local_image_count += um.local_images;
        }
        let ts = parse_timestamp_ms(obj.get("timestamp"));
        if let Some(t) = ts {
            u.started_at = Some(u.started_at.map_or(t, |s| s.min(t)));
            u.ended_at = Some(u.ended_at.map_or(t, |e| e.max(t)));
        }

        let typ = obj.get("type").and_then(|v| v.as_str()).unwrap_or("");
        timer.observe(&obj, ts);
        let payload = obj.get("payload").and_then(|v| v.as_object());

        if typ == "turn_context" {
            if let Some(pl) = payload {
                if let Some(m) = pl
                    .get("model")
                    .and_then(|v| v.as_str())
                    .filter(|s| !s.is_empty())
                {
                    current_model = pricing::normalize(m);
                    u.models.insert(current_model.clone());
                }
                set_max_opt(&mut u.model_context_window, pl.get("model_context_window"));
            }
            return true;
        }

        if typ == "event_msg" {
            if let Some(pl) = payload {
                match pl.get("type").and_then(|v| v.as_str()).unwrap_or("") {
                    "user_message" => {}
                    "task_started" | "turn_started" => {
                        u.task_count += 1;
                        if saw_task_started {
                            turn_idx += 1;
                        }
                        saw_task_started = true;
                        set_max_opt(&mut u.model_context_window, pl.get("model_context_window"));
                        if let Some(started) = parse_timestamp_ms(pl.get("started_at")) {
                            u.started_at = Some(u.started_at.map_or(started, |s| s.min(started)));
                        }
                    }
                    "task_complete" | "turn_complete" => {
                        u.completed_task_count += 1;
                        if let Some(completed) = parse_timestamp_ms(pl.get("completed_at")) {
                            u.ended_at = Some(u.ended_at.map_or(completed, |e| e.max(completed)));
                        }
                        let dur = pl.get("duration_ms").map(as_int).unwrap_or(0);
                        active_duration_ms += dur;
                        if dur != 0 {
                            if let Some(last) = u.turn_stats.last_mut() {
                                if last.duration_ms.is_none() {
                                    last.duration_ms = Some(dur);
                                }
                            }
                        }
                        let ttft = pl.get("time_to_first_token_ms").map(as_int).unwrap_or(0);
                        if ttft > 0 {
                            u.time_to_first_token_ms =
                                Some(u.time_to_first_token_ms.map_or(ttft, |p| p.min(ttft)));
                            u.ttft_ms_samples.push(ttft);
                        }
                    }
                    "turn_aborted" => {
                        u.aborted_task_count += 1;
                        active_duration_ms += pl.get("duration_ms").map(as_int).unwrap_or(0);
                        let reason = first_str(&[pl.get("reason").and_then(|v| v.as_str())])
                            .unwrap_or("unknown");
                        *u.abort_reasons.entry(reason.to_string()).or_insert(0) += 1;
                    }
                    "context_compacted" => {
                        u.compaction_event_count += 1;
                    }
                    "web_search_end" => {
                        u.web_search_end_count += 1;
                    }
                    "thread_settings_applied" => {
                        if let Some(m) = pl
                            .get("thread_settings")
                            .and_then(|v| v.as_object())
                            .and_then(|ts_obj| ts_obj.get("model"))
                            .and_then(|v| v.as_str())
                            .filter(|s| !s.is_empty())
                        {
                            current_model = pricing::normalize(m);
                            u.models.insert(current_model.clone());
                        }
                    }
                    "patch_apply_end" => {
                        u.patch_apply_count += 1;
                        if pl.get("success").and_then(|v| v.as_bool()) == Some(true)
                            || pl.get("status").and_then(|v| v.as_str()) == Some("success")
                        {
                            u.patch_apply_success_count += 1;
                        }
                    }
                    "token_count" => {
                        let info = pl.get("info").and_then(|v| v.as_object());
                        if let Some(inf) = info {
                            set_max_opt(
                                &mut u.model_context_window,
                                inf.get("model_context_window"),
                            );
                        }
                        add_rate_limit(&mut u, pl.get("rate_limits"));
                        let usage = info
                            .and_then(|inf| inf.get("last_token_usage"))
                            .and_then(|v| v.as_object());
                        let total = info
                            .and_then(|inf| inf.get("total_token_usage"))
                            .and_then(|v| v.as_object());

                        if let Some(tot) = total {
                            let cur_vals: [i64; 5] = std::array::from_fn(|idx| {
                                tot.get(TOKEN_FIELDS[idx]).map(as_int).unwrap_or(0)
                            });
                            let deltas: [i64; 5] =
                                std::array::from_fn(|idx| cur_vals[idx] - prev_total[idx]);
                            if deltas.iter().all(|&v| v >= 0) {
                                prev_total = cur_vals;
                                if deltas.iter().any(|&v| v != 0) {
                                    let out_before = u.output_tokens;
                                    add_token_usage_counts(
                                        &mut u,
                                        deltas[1],
                                        deltas[0],
                                        deltas[2],
                                        deltas[3],
                                        deltas[4],
                                        &current_model,
                                        turn_idx,
                                        ts,
                                    );
                                    let dur = timer.finish(ts, usage);
                                    u.add_est_gen_sample(u.output_tokens - out_before, dur);
                                    if !saw_task_started {
                                        turn_idx += 1;
                                    }
                                }
                                return true;
                            }
                            prev_total = cur_vals;
                        }
                        if let Some(usg) = usage {
                            let out_before = u.output_tokens;
                            add_token_usage_counts(
                                &mut u,
                                usg.get("cached_input_tokens").map(as_int).unwrap_or(0),
                                usg.get("input_tokens").map(as_int).unwrap_or(0),
                                usg.get("cache_write_input_tokens").map(as_int).unwrap_or(0),
                                usg.get("output_tokens").map(as_int).unwrap_or(0),
                                usg.get("reasoning_output_tokens").map(as_int).unwrap_or(0),
                                &current_model,
                                turn_idx,
                                ts,
                            );
                            let dur = timer.finish(ts, Some(usg));
                            u.add_est_gen_sample(u.output_tokens - out_before, dur);
                            if !saw_task_started {
                                turn_idx += 1;
                            }
                        }
                    }
                    _ => {}
                }
            }
            return true;
        }

        let Some(pl) = payload.filter(|_| typ == "response_item") else {
            if typ == "compacted" {
                u.compaction_count += 1;
            }
            return true;
        };

        match pl.get("type").and_then(|v| v.as_str()).unwrap_or("") {
            "function_call" => {
                if let Some(name) = pl.get("name").and_then(|v| v.as_str()) {
                    let (tool_name, path_hint) = classify_tool(name, pl.get("arguments"));
                    *u.tool_calls.entry(tool_name.clone()).or_insert(0) += 1;
                    if let Some(cid) = pl.get("call_id").and_then(|v| v.as_str()) {
                        call_id_to_name.insert(cid.to_string(), tool_name.clone());
                    }
                    u.tool_ops.push(ToolOp::new(turn_idx, tool_name, path_hint));
                }
            }
            "function_call_output" if is_goal_injection(pl) => return true,
            "function_call_output" | "custom_tool_call_output" | "local_shell_call_output" => {
                let out_s = output_text(pl.get("output"));
                let is_err = match exit_code(&out_s) {
                    Some(code) => code != 0,
                    None => output_is_error(&out_s),
                };
                if is_err {
                    u.tool_errors += 1;
                    if let Some(last) = u.turn_stats.last_mut() {
                        last.errors += 1;
                    }
                    let cid = pl
                        .get("call_id")
                        .or_else(|| pl.get("id"))
                        .and_then(|v| v.as_str());
                    if let Some(c) = cid {
                        if let Some(tname) = call_id_to_name.get(c) {
                            *u.tool_errors_by_tool.entry(tname.clone()).or_insert(0) += 1;
                        }
                    }
                }
            }
            "local_shell_call" => {
                let cmd_s = pl
                    .get("action")
                    .and_then(|v| v.as_object())
                    .and_then(|a| a.get("command"))
                    .and_then(|v| v.as_array())
                    .map(|arr| {
                        arr.iter()
                            .map(|c| match c {
                                Value::String(s) => s.clone(),
                                other => other.to_string(),
                            })
                            .collect::<Vec<_>>()
                            .join(" ")
                    })
                    .unwrap_or_default();
                let arg_obj = json!({"cmd": cmd_s});
                let (tool_name, path_hint) = classify_shell_command(&cmd_s, Some(&arg_obj));
                *u.tool_calls.entry(tool_name.clone()).or_insert(0) += 1;
                if let Some(cid) = pl
                    .get("call_id")
                    .or_else(|| pl.get("id"))
                    .and_then(|v| v.as_str())
                {
                    call_id_to_name.insert(cid.to_string(), tool_name.clone());
                }
                u.tool_ops.push(ToolOp::new(turn_idx, tool_name, path_hint));
            }
            "reasoning" => {
                u.thinking_count += 1;
            }
            "web_search_call" => {
                u.web_search_count += 1;
            }
            "custom_tool_call" => {
                let (tool_name, path_hint) = match pl
                    .get("name")
                    .and_then(|v| v.as_str())
                    .filter(|s| !s.is_empty())
                {
                    Some(name) => {
                        let args = pl
                            .get("input")
                            .filter(|v| !v.is_null() && v.as_str() != Some(""))
                            .or_else(|| pl.get("arguments"));
                        classify_tool(name, args)
                    }
                    None => ("CustomTool".to_string(), String::new()),
                };
                *u.tool_calls.entry(tool_name.clone()).or_insert(0) += 1;
                if let Some(cid) = pl
                    .get("call_id")
                    .or_else(|| pl.get("id"))
                    .and_then(|v| v.as_str())
                {
                    call_id_to_name.insert(cid.to_string(), tool_name.clone());
                }
                u.tool_ops.push(ToolOp::new(turn_idx, tool_name, path_hint));
            }
            _ => {}
        }
        true
    });

    if !u.turn_stats.is_empty() && !u.tool_ops.is_empty() {
        let mut calls_by_turn: HashMap<i64, i64> = HashMap::new();
        for op in &u.tool_ops {
            *calls_by_turn.entry(op.turn).or_insert(0) += 1;
        }
        for stat in &mut u.turn_stats {
            if let Some(count) = calls_by_turn.remove(&stat.turn) {
                stat.tool_calls += count;
            }
        }
        if let Some(last) = u.turn_stats.last_mut() {
            last.tool_calls += calls_by_turn.values().sum::<i64>();
        }
    }

    if u.web_search_count == 0 && u.web_search_end_count != 0 {
        u.web_search_count = u.web_search_end_count;
    }
    if u.compaction_count == 0 && u.compaction_event_count != 0 {
        u.compaction_count = u.compaction_event_count;
    }
    if active_duration_ms > 0 {
        u.session_duration_ms = Some(active_duration_ms);
    } else if let (Some(s), Some(e)) = (u.started_at, u.ended_at) {
        if s != 0 && e != 0 {
            u.session_duration_ms = Some(e - s);
        }
    }
    u
}

pub fn read_user_messages_timed(path: &Path) -> Vec<(String, Option<i64>)> {
    let mut out = Vec::new();
    events_with_user_messages(path, |obj, msg| {
        if let Some(m) = msg {
            out.push((
                truncate_summary(&m.text, 500),
                parse_timestamp_ms(obj.get("timestamp")),
            ));
        }
        true
    });
    out
}

pub fn read_user_messages(path: &Path) -> Vec<String> {
    read_user_messages_timed(path)
        .into_iter()
        .map(|(t, _)| t)
        .collect()
}

fn reasoning_text(pl: &serde_json::Map<String, Value>) -> String {
    if let Some(summary) = pl.get("summary").and_then(|v| v.as_array()) {
        let parts: Vec<String> = summary
            .iter()
            .filter_map(|s| {
                if let Some(m) = s.as_object() {
                    m.get("text").and_then(|v| v.as_str()).map(str::to_string)
                } else {
                    s.as_str().map(str::to_string)
                }
            })
            .filter(|p| !p.is_empty())
            .collect();
        let joined = parts.join("\n");
        if !joined.trim().is_empty() {
            return joined;
        }
    }
    match pl.get("content") {
        Some(Value::String(s)) => s.clone(),
        Some(v @ Value::Array(_)) => message_text(Some(v)),
        _ => String::new(),
    }
}

fn tool_input(arguments: Option<&Value>) -> Value {
    match arguments {
        Some(v @ Value::Object(_)) => v.clone(),
        Some(Value::String(s)) => {
            serde_json::from_str::<Value>(s).unwrap_or_else(|_| json!({"raw": s}))
        }
        _ => json!({}),
    }
}

/// Codex can inject the current goal as a standalone item with its own id,
/// without a corresponding tool request or call_id.
pub(crate) fn is_goal_injection(pl: &serde_json::Map<String, Value>) -> bool {
    pl.get("namespace").and_then(Value::as_str) == Some("agent")
        && pl.get("name").and_then(Value::as_str) == Some("goal_objective")
        && pl.get("call_id").and_then(Value::as_str).is_none_or(str::is_empty)
}

/// Extract ordered conversation blocks from a Codex session JSONL.
pub fn read_conversation(path: &Path) -> Vec<Value> {
    let mut convo = Vec::new();
    let mut user_turn = 0i64;
    events_with_user_messages(path, |obj, user_msg| {
        let ts = parse_timestamp_ms(obj.get("timestamp"));
        if let Some(um) = user_msg {
            user_turn += 1;
            convo.push(json!({
                "role": "user",
                "type": "text",
                "text": um.text,
                "ts": ts,
                "user_turn": user_turn,
            }));
        }
        if obj.get("type").and_then(|v| v.as_str()) != Some("response_item") {
            return true;
        }
        let Some(pl) = obj.get("payload").and_then(|v| v.as_object()) else {
            return true;
        };
        let ptype = pl.get("type").and_then(|v| v.as_str()).unwrap_or("");
        match ptype {
            "message" => {
                if pl.get("role").and_then(|v| v.as_str()) == Some("assistant") {
                    let text = message_text(pl.get("content"));
                    let trimmed = text.trim();
                    if !trimmed.is_empty() {
                        convo.push(json!({
                            "role": "assistant",
                            "type": "text",
                            "text": trimmed,
                            "ts": ts,
                        }));
                    }
                }
            }
            "reasoning" => {
                let text = reasoning_text(pl);
                let trimmed = text.trim();
                if !trimmed.is_empty() {
                    convo.push(json!({
                        "role": "assistant",
                        "type": "thinking",
                        "text": trimmed,
                        "ts": ts,
                    }));
                }
            }
            "function_call" | "custom_tool_call" | "local_shell_call" => {
                if ptype == "local_shell_call" {
                    let cmd_s = pl
                        .get("action")
                        .and_then(|v| v.as_object())
                        .and_then(|a| a.get("command"))
                        .and_then(|v| v.as_array())
                        .map(|arr| {
                            arr.iter()
                                .map(|c| match c {
                                    Value::String(s) => s.clone(),
                                    other => other.to_string(),
                                })
                                .collect::<Vec<_>>()
                                .join(" ")
                        })
                        .unwrap_or_default();
                    let arg_obj = json!({"cmd": cmd_s});
                    let (tool_name, _) = classify_shell_command(&cmd_s, Some(&arg_obj));
                    convo.push(json!({
                        "role": "assistant",
                        "type": "tool_use",
                        "name": tool_name,
                        "id": pl.get("call_id").or_else(|| pl.get("id")).cloned().unwrap_or(Value::Null),
                        "input": arg_obj,
                        "ts": ts,
                    }));
                } else {
                    let name_opt = pl.get("name").and_then(|v| v.as_str());
                    let tool_name = match (ptype, name_opt) {
                        ("function_call", Some(n)) => classify_tool(n, pl.get("arguments")).0,
                        (_, Some(n)) if !n.is_empty() => n.to_string(),
                        _ => "CustomTool".to_string(),
                    };
                    let raw_args = if ptype == "function_call" {
                        pl.get("arguments")
                    } else {
                        pl.get("input")
                    };
                    convo.push(json!({
                        "role": "assistant",
                        "type": "tool_use",
                        "name": tool_name,
                        "id": pl.get("call_id").cloned().unwrap_or(Value::Null),
                        "input": tool_input(raw_args),
                        "ts": ts,
                    }));
                }
            }
            "function_call_output" if is_goal_injection(pl) => return true,
            "function_call_output" | "custom_tool_call_output" | "local_shell_call_output" => {
                let output = pl.get("output");
                let text = match output {
                    Some(v @ Value::Array(_)) => output_text(Some(v)),
                    Some(Value::String(s)) => s.clone(),
                    Some(other) => serde_json::to_string(other).unwrap_or_default(),
                    None => "null".to_string(),
                };
                let code = exit_code(&text);
                convo.push(json!({
                    "role": "tool",
                    "type": "tool_result",
                    "tool_use_id": pl.get("call_id").or_else(|| pl.get("id")).cloned().unwrap_or(Value::Null),
                    "is_error": code.map_or_else(|| output_is_error(&text), |c| c != 0),
                    "text": text,
                    "ts": ts,
                }));
            }
            _ => {}
        }
        true
    });
    convo
}

/// `(SessionLoc, has_signal)` for a main Codex rollout merged with folded sub-agent rollouts.
pub fn loc_scan(path: &Path) -> (SessionLoc, bool) {
    loc_with_children(path, &folded_children(path))
}

pub(crate) fn loc_with_children(path: &Path, subs: &[PathBuf]) -> (SessionLoc, bool) {
    let (sloc, has_signal) = loc_scan_single(path);
    if subs.is_empty() {
        return (sloc, has_signal);
    }
    let mut slocs = Vec::new();
    if has_signal {
        slocs.push(sloc);
    }
    let mut any_signal = has_signal;
    for sub in subs {
        let (sl, hs) = loc_scan_single(sub);
        if hs {
            slocs.push(sl);
            any_signal = true;
        }
    }
    if slocs.is_empty() {
        return (SessionLoc::default(), false);
    }
    (merge_session_locs(&slocs), any_signal)
}

// Some exec rollouts contain JavaScript wrappers around literal patches.
// Only recognize explicit calls and exact pass-through functions. No eval.
static PATCH_ALIAS: Lazy<Regex> = Lazy::new(|| Regex::new(
    r#"(?m)(?:^|[;\n])\s*store\(["'](\w+)["'],\s*\x60async (\w+)\s*=>\s*(?:text\(await tools\.apply_patch\((\w+)\)\)|\{const r=await tools\.apply_patch\((\w+)\);text\(r\)\})\x60\)"#
).unwrap());
static EXEC_PATCH: Lazy<Regex> = Lazy::new(|| Regex::new(
    r#"(?m)(?:^|[;\n])\s*(?:text\(\s*await tools\.apply_patch|await eval\(load\(["'](\w+)["']\)\))\(\s*(String\.raw)?\x60(\*\*\* Begin Patch\r?\n(?:[^\x60\\]|\\(?s:.))*?)\x60\s*\)"#
).unwrap());

fn literal_patch(body: &str, raw: bool) -> Option<String> {
    if !body.trim_end().ends_with("*** End Patch") || body.contains("\x24{") {
        return None;
    }
    if raw {
        return Some(body.to_owned());
    }
    let mut chars = body.chars();
    let mut patch = String::with_capacity(body.len());
    while let Some(ch) = chars.next() {
        if ch != '\\' {
            patch.push(ch);
            continue;
        }
        patch.push(match chars.next()? {
            'n' => '\n',
            'r' => '\r',
            't' => '\t',
            c @ ('\\' | '"' | '\'' | '\x60' | '$') => c,
            _ => return None,
        });
    }
    Some(patch)
}

fn execution_events(path: &Path, mut callback: impl FnMut(Value, usize) -> bool) {
    let mut aliases = HashSet::<String>::new();
    iter_events(path, |mut event| {
        let mut count = 0;
        if event["type"] == "response_item" && event["payload"]["type"] == "custom_tool_call"
            && event["payload"]["name"] == "exec"
        {
            let input = event["payload"]["input"].as_str().unwrap_or("");
            if input.contains("store(") {
                aliases.retain(|name| !input.contains(&format!("store('{name}'"))
                    && !input.contains(&format!("store(\"{name}\"")));
                for cap in PATCH_ALIAS.captures_iter(input) {
                    if cap.get(3).or_else(|| cap.get(4)).is_some_and(|arg| arg.as_str() == &cap[2]) {
                        aliases.insert(cap[1].to_owned());
                    }
                }
            }
            if input.contains("*** Begin Patch") {
                let patches: Vec<_> = EXEC_PATCH.captures_iter(input).filter_map(|cap| {
                    if cap.get(1).is_some_and(|name| !aliases.contains(name.as_str())) {
                        return None;
                    }
                    literal_patch(&cap[3], cap.get(2).is_some())
                }).collect();
                if !patches.is_empty() && patches.len() == input.matches("*** Begin Patch").count() {
                    count = patches.len();
                    event["payload"]["name"] = json!("apply_patch");
                    event["payload"]["input"] = Value::String(patches.join("\n"));
                }
            }
        }
        callback(event, count)
    });
}

type PatchDeltas = (Option<String>, Vec<(String, i64, i64)>);

#[derive(Default)]
struct PatchReplay {
    patch_calls: Vec<PatchDeltas>,
    failed_calls: HashSet<String>,
    confirmed_calls: HashSet<String>,
    wrapped: HashMap<String, usize>,
    fallback: Vec<PatchDeltas>,
}

impl PatchReplay {
    fn observe(&mut self, obj: &Value, wrapped_count: usize) {
        let Self { patch_calls, failed_calls, confirmed_calls, wrapped, fallback } = self;
        let Some(pl) = obj.get("payload").and_then(|v| v.as_object()) else {
            return;
        };
        let typ = obj.get("type").and_then(|v| v.as_str()).unwrap_or("");
        let cid = pl
            .get("call_id")
            .or_else(|| pl.get("id"))
            .and_then(|v| v.as_str())
            .filter(|s| !s.is_empty())
            .map(str::to_string);

        if typ == "event_msg" {
            if pl.get("type").and_then(|v| v.as_str()) != Some("patch_apply_end") {
                return;
            }
            if pl.get("success").and_then(|v| v.as_bool()) == Some(false)
                || pl.get("status").and_then(|v| v.as_str()) == Some("failed")
            {
                if let Some(c) = cid {
                    failed_calls.insert(c);
                }
                return;
            }
            if let Some(c) = &cid {
                confirmed_calls.insert(c.clone());
            }
            fallback.push((cid, patch_apply_end_deltas(pl.get("changes"))));
            return;
        }
        if typ != "response_item" {
            return;
        }
        let ptype = pl.get("type").and_then(|v| v.as_str()).unwrap_or("");
        if matches!(ptype, "function_call_output" | "custom_tool_call_output") {
            let out_s = output_text(pl.get("output"));
            let is_err = match exit_code(&out_s) {
                Some(code) => code != 0,
                None => output_is_error(&out_s),
            };
            if let Some(c) = cid {
                let confirmed = wrapped.get(&c).is_none_or(|&expected| {
                    // Each text(await tools.apply_patch(...)) emits its own
                    // empty-object result. A completed outer script alone is insufficient.
                    out_s.starts_with("Script completed")
                        && pl.get("output").and_then(Value::as_array).is_some_and(|items| {
                            items.iter().filter(|item| item["text"] == "{}").count() == expected
                        })
                });
                if is_err
                    || pl.get("success").and_then(|v| v.as_bool()) == Some(false)
                    || pl.get("status").and_then(|v| v.as_str()) == Some("failed")
                {
                    failed_calls.insert(c);
                } else if confirmed {
                    confirmed_calls.insert(c);
                }
            }
            return;
        }
        if pl.get("name").and_then(|v| v.as_str()) != Some("apply_patch") {
            return;
        }
        let patch = match ptype {
            "function_call" => extract_patch(pl.get("arguments")),
            "custom_tool_call" => {
                let args = pl
                    .get("input")
                    .filter(|v| !v.is_null() && v.as_str() != Some(""))
                    .or_else(|| pl.get("arguments"));
                extract_patch(args)
            }
            _ => String::new(),
        };
        if !patch.is_empty() {
            if let Some(c) = &cid {
                if wrapped_count > 0 {
                    wrapped.insert(c.clone(), wrapped_count);
                }
            }
            patch_calls.push((cid, patch_file_deltas(&patch)));
        }
    }

    fn finish(self) -> (SessionLoc, bool) {
        let Self { patch_calls, failed_calls, confirmed_calls, fallback, .. } = self;
        let mut deltas = Vec::new();
        let mut replayed = HashSet::new();
        for (cid, changes) in patch_calls {
            let Some(id) = cid else { continue };
            if !changes.is_empty() && confirmed_calls.contains(&id)
                && !failed_calls.contains(&id) && replayed.insert(id)
            {
                deltas.extend(changes);
            }
        }
        let has_response_patch = !replayed.is_empty();
        for (cid, changes) in fallback {
            if cid.map_or(!has_response_patch, |id| !failed_calls.contains(&id) && replayed.insert(id)) {
                deltas.extend(changes);
            }
        }
        let has_signal = !deltas.is_empty();

        let mut added = 0i64;
        let mut deleted = 0i64;
        let mut rework = 0i64;
        let mut file_edit_counts: BTreeMap<String, i64> = BTreeMap::new();
        let mut session_authored: HashMap<String, i64> = HashMap::new();
        let mut test_added = 0i64;
        let mut test_deleted = 0i64;
        let mut doc_added = 0i64;
        let mut doc_deleted = 0i64;

        for (fp, a, d) in deltas {
            if !is_code(&fp) {
                continue;
            }
            added += a;
            deleted += d;
            let auth_before = session_authored.get(&fp).copied().unwrap_or(0);
            let rework_part = d.min(auth_before);
            rework += rework_part;
            session_authored.insert(fp.clone(), (auth_before - rework_part + a).max(0));
            *file_edit_counts.entry(fp.clone()).or_insert(0) += 1;
            if is_test_file(&fp) {
                test_added += a;
                test_deleted += d;
            } else if is_doc_file(&fp) {
                doc_added += a;
                doc_deleted += d;
            }
        }

        let high_churn_files = file_edit_counts.values().filter(|&&c| c >= 3).count() as i64;
        (
            SessionLoc {
                added,
                deleted,
                unseen_writes: 0,
                rework_deleted: rework,
                high_churn_files,
                test_added,
                test_deleted,
                doc_added,
                doc_deleted,
                file_edit_counts,
            },
            has_signal,
        )
    }
}

pub fn loc_scan_single(path: &Path) -> (SessionLoc, bool) {
    let mut replay = PatchReplay::default();
    execution_events(path, |obj, wrapped| {
        replay.observe(&obj, wrapped);
        true
    });
    replay.finish()
}

type FileScan = (TokenUsage, (SessionLoc, bool));

/// Cache each physical rollout separately. A child append must never require
/// decoding the (possibly hundreds of MB) unchanged parent all over again.
pub fn scan_file(path: &Path, cancel: Option<&AtomicBool>) -> Option<FileScan> {
    let cancelled = || cancel.is_some_and(|flag| flag.load(Ordering::Relaxed));
    if cancelled() {
        return None;
    }
    crate::cache::get_or_try_compute(path, "codex_usage_loc_v1", || {
        let mut replay = PatchReplay::default();
        let usage = usage_single_with(path, |event, wrapped| {
            if cancelled() {
                return false;
            }
            replay.observe(event, wrapped);
            true
        });
        if cancelled() {
            return Err(());
        }
        Ok((usage, replay.finish()))
    }).ok()
}

pub(crate) fn scan_with_children(
    path: &Path,
    children: &[PathBuf],
    cancel: Option<&AtomicBool>,
) -> Option<FileScan> {
    let (main, (loc, signal)) = scan_file(path, cancel)?;
    if children.is_empty() {
        return Some((main, (loc, signal)));
    }
    let mut usages = Vec::with_capacity(children.len() + 1);
    usages.push(main);
    let mut locs = Vec::new();
    if signal {
        locs.push(loc);
    }
    for child in children {
        let (mut child_usage, (loc, signal)) = scan_file(child, cancel)?;
        child_usage.user_msgs = 0;
        child_usage.image_count = 0;
        child_usage.local_image_count = 0;
        usages.push(child_usage);
        if signal {
            locs.push(loc);
        }
    }
    Some((TokenUsage::merge_many(&usages), (merge_session_locs(&locs), !locs.is_empty())))
}

pub fn session_loc_full(path: &Path) -> SessionLoc {
    loc_scan(path).0
}

pub fn has_loc_signal(path: &Path) -> bool {
    loc_scan(path).1
}

pub fn classify_tool(name: &str, arguments: Option<&Value>) -> (String, String) {
    let mapped = match name {
        "apply_patch" => Some("Edit"),
        "shell_command" => Some("Bash"),
        "write_stdin" => Some("Bash"),
        "update_plan" => Some("TodoWrite"),
        "request_user_input" | "request_user_input_async" => Some("AskUserQuestion"),
        "view_image" => Some("Read"),
        _ => None,
    };
    if let Some(m) = mapped {
        if m == "Edit" {
            return (m.to_string(), path_from_apply_patch(arguments));
        }
        return (m.to_string(), path_hint(arguments));
    }
    if name == "exec" {
        let cmd = shell_command_from_exec(arguments);
        return classify_shell_command(&cmd, arguments);
    }
    if !matches!(name, "exec_command" | "shell_command") {
        return (name.to_string(), path_hint(arguments));
    }
    let mut cmd = String::new();
    let parsed_obj;
    let args_obj = match arguments {
        Some(Value::Object(m)) => Some(m),
        Some(Value::String(s)) => {
            parsed_obj = serde_json::from_str::<Value>(s).ok();
            parsed_obj.as_ref().and_then(|v| v.as_object())
        }
        _ => None,
    };
    if let Some(m) = args_obj {
        if let Some(s) = first_str(&[
            m.get("cmd").and_then(|v| v.as_str()),
            m.get("command").and_then(|v| v.as_str()),
        ]) {
            cmd = s.to_string();
        }
    }
    classify_shell_command(&cmd, arguments)
}

fn classify_shell_command(cmd: &str, arguments: Option<&Value>) -> (String, String) {
    let lowered = cmd.trim().to_lowercase();
    let first = lowered.split_whitespace().next().unwrap_or("");
    if lowered.starts_with("apply_patch")
        || lowered.starts_with("applypatch")
        || lowered.contains("*** begin patch")
    {
        return ("Edit".to_string(), path_from_apply_patch(arguments));
    }
    if matches!(first, "rg" | "grep" | "select-string") {
        return ("Grep".to_string(), String::new());
    }
    if matches!(first, "find" | "get-childitem" | "dir" | "ls") || lowered.contains("rg --files") {
        return ("Glob".to_string(), String::new());
    }
    if matches!(first, "cat" | "type" | "get-content" | "sed" | "head" | "tail") {
        return ("Read".to_string(), path_hint(arguments));
    }
    ("Bash".to_string(), path_hint(arguments))
}

/// Deterministic linear scanner for `tools.shell_command({..., command: "..."})`.
fn shell_command_from_exec(arguments: Option<&Value>) -> String {
    let Some(src) = arguments.and_then(|v| v.as_str()).filter(|s| !s.is_empty()) else {
        return String::new();
    };
    let needle = "tools.shell_command(";
    let Some(pos) = src.find(needle) else {
        return String::new();
    };
    let after = src[pos + needle.len()..].trim_start();
    if !after.starts_with('{') {
        return String::new();
    }
    let body = &after[1..];
    let bytes = body.as_bytes();
    let mut i = 0usize;
    while i < bytes.len() {
        // Look for `command` key (optionally quoted with `"` or `'`)
        if let Some(idx) = body[i..].find("command") {
            let kpos = i + idx;
            let prev = if kpos > 0 { Some(bytes[kpos - 1]) } else { None };
            let mut after_key = kpos + "command".len();
            if matches!(prev, Some(b'"' | b'\'')) {
                if bytes.get(after_key).copied() == prev {
                    after_key += 1;
                } else {
                    i = kpos + 7;
                    continue;
                }
            } else if prev.map_or(false, |b| b.is_ascii_alphanumeric() || b == b'_') {
                i = kpos + 7;
                continue;
            }
            while after_key < bytes.len() && bytes[after_key].is_ascii_whitespace() {
                after_key += 1;
            }
            if bytes.get(after_key) != Some(&b':') {
                i = after_key;
                continue;
            }
            after_key += 1;
            while after_key < bytes.len() && bytes[after_key].is_ascii_whitespace() {
                after_key += 1;
            }
            let Some(&quote) = bytes.get(after_key) else {
                break;
            };
            if quote != b'"' && quote != b'\'' {
                i = after_key;
                continue;
            }
            let start = after_key + 1;
            let mut cur = start;
            while cur < bytes.len() {
                if bytes[cur] == b'\\' {
                    cur += 2;
                    continue;
                }
                if bytes[cur] == quote {
                    let raw = &body[start..cur];
                    return raw
                        .replace("\\\"", "\"")
                        .replace("\\'", "'")
                        .replace("\\n", "\n")
                        .replace("\\t", "\t")
                        .replace("\\\\", "\\");
                }
                cur += 1;
            }
            break;
        } else {
            break;
        }
    }
    String::new()
}

fn path_hint(arguments: Option<&Value>) -> String {
    let parsed;
    let map = match arguments {
        Some(Value::Object(m)) => m,
        Some(Value::String(s)) => {
            parsed = match serde_json::from_str::<Value>(s) {
                Ok(v) => v,
                Err(_) => return String::new(),
            };
            match parsed.as_object() {
                Some(m) => m,
                None => return String::new(),
            }
        }
        _ => return String::new(),
    };
    for key in ["file_path", "path"] {
        if let Some(val) = map.get(key).and_then(|v| v.as_str()) {
            return val.to_string();
        }
    }
    String::new()
}

fn path_from_apply_patch(arguments: Option<&Value>) -> String {
    let patch = extract_patch(arguments);
    if patch.is_empty() {
        return path_hint(arguments);
    }
    for line in patch.lines() {
        let line = line.trim_end_matches('\r');
        for prefix in ["*** Update File: ", "*** Add File: ", "*** Delete File: "] {
            if let Some(rest) = line.strip_prefix(prefix) {
                let fp = rest.trim();
                if !fp.is_empty() {
                    return fp.to_string();
                }
            }
        }
    }
    String::new()
}

fn extract_patch(arguments: Option<&Value>) -> String {
    let parsed;
    let map = match arguments {
        Some(Value::String(s)) => {
            if s.contains("*** Begin Patch") {
                match serde_json::from_str::<Value>(s) {
                    Ok(Value::Object(m)) => {
                        parsed = Value::Object(m);
                        parsed.as_object().unwrap()
                    }
                    _ => return s.clone(),
                }
            } else {
                match serde_json::from_str::<Value>(s) {
                    Ok(v @ Value::Object(_)) => {
                        parsed = v;
                        parsed.as_object().unwrap()
                    }
                    _ => return String::new(),
                }
            }
        }
        Some(Value::Object(m)) => m,
        _ => return String::new(),
    };
    for key in ["patch", "input", "cmd"] {
        if let Some(val) = map.get(key).and_then(|v| v.as_str()) {
            if val.contains("*** Begin Patch") {
                return val.to_string();
            }
        }
    }
    String::new()
}

fn patch_apply_end_deltas(changes: Option<&Value>) -> Vec<(String, i64, i64)> {
    let mut deltas = Vec::new();
    let Some(map) = changes.and_then(|v| v.as_object()) else {
        return deltas;
    };
    for (fp, d) in map {
        let Some(dmap) = d.as_object() else {
            continue;
        };
        match dmap.get("type").and_then(|v| v.as_str()) {
            Some("update") => {
                let Some(ud) = dmap.get("unified_diff").and_then(|v| v.as_str()) else {
                    continue;
                };
                let mut added = 0i64;
                let mut deleted = 0i64;
                for line in ud.lines() {
                    if line.starts_with('+') && !line.starts_with("+++") {
                        added += 1;
                    } else if line.starts_with('-') && !line.starts_with("---") {
                        deleted += 1;
                    }
                }
                deltas.push((fp.clone(), added, deleted));
            }
            Some("add") => {
                let n = dmap
                    .get("content")
                    .and_then(|v| v.as_str())
                    .filter(|s| !s.is_empty())
                    .map(nlines)
                    .unwrap_or(0);
                deltas.push((fp.clone(), n, 0));
            }
            Some("delete") => {
                let n = dmap
                    .get("content")
                    .and_then(|v| v.as_str())
                    .filter(|s| !s.is_empty())
                    .map(nlines)
                    .unwrap_or(0);
                deltas.push((fp.clone(), 0, n));
            }
            _ => {}
        }
    }
    deltas
}

fn patch_file_deltas(patch: &str) -> Vec<(String, i64, i64)> {
    let mut deltas = Vec::new();
    let mut current: Option<String> = None;
    let mut added = 0i64;
    let mut deleted = 0i64;
    for raw_line in patch.lines() {
        let line = raw_line.trim_end_matches('\r');
        if let Some(rest) = line
            .strip_prefix("*** Add File: ")
            .or_else(|| line.strip_prefix("*** Update File: "))
            .or_else(|| line.strip_prefix("*** Delete File: "))
        {
            if let Some(cur) = current.take() {
                deltas.push((cur, added, deleted));
            }
            current = Some(rest.trim().to_string());
            added = 0;
            deleted = 0;
        } else if current.is_some() {
            if line.starts_with('+') && !line.starts_with("+++") {
                added += 1;
            } else if line.starts_with('-') && !line.starts_with("---") {
                deleted += 1;
            }
        }
    }
    if let Some(cur) = current {
        deltas.push((cur, added, deleted));
    }
    deltas
}

fn output_text(output: Option<&Value>) -> String {
    match output {
        Some(Value::String(s)) => s.clone(),
        Some(Value::Array(arr)) => arr
            .iter()
            .filter_map(|it| it.as_object())
            .filter_map(|m| m.get("text").and_then(|v| v.as_str()))
            .collect::<Vec<_>>()
            .join("\n"),
        _ => String::new(),
    }
}

pub fn exit_code(output: &str) -> Option<i64> {
    for rx in [&*EXIT_RE_1, &*EXIT_RE_2] {
        if let Some(caps) = rx.captures(output) {
            if let Some(m) = caps.get(1) {
                if let Ok(code) = m.as_str().parse::<i64>() {
                    return Some(code);
                }
            }
        }
    }
    None
}

pub fn output_is_error(output: &str) -> bool {
    let head = output.trim_start().as_bytes();
    [
        "execution error",
        "script failed",
        "apply_patch verification failed",
        "patch rejected",
        "error:",
        "failed:",
        "traceback (most recent call last)",
    ]
    .iter()
    .any(|p| head.get(..p.len()).is_some_and(|v| v.eq_ignore_ascii_case(p.as_bytes())))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn folded_scan_refreshes_only_changed_rollouts_and_obeys_cancellation() {
        let dir = std::env::temp_dir().join(format!("tcer-codex-fold-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let root = dir.join("root.jsonl");
        let child = dir.join("child.jsonl");
        let event = |n: i64| json!({
            "type":"event_msg", "payload":{"type":"token_count",
                "info":{"total_token_usage":{"input_tokens":n,"output_tokens":10}}}
        }).to_string();
        std::fs::write(&root, event(100)).unwrap();
        std::fs::write(&child, event(50)).unwrap();
        let flag = AtomicBool::new(true);
        let scan = || scan_with_children(&root, std::slice::from_ref(&child), Some(&flag));
        assert!(scan().is_none());
        flag.store(false, Ordering::Relaxed);
        assert_eq!(scan().unwrap().0.total(), 170);
        std::fs::write(&child, format!("{}\n{}", event(50), event(80))).unwrap();
        let (usage, loc) = scan().unwrap();
        assert_eq!(usage.total(), 200);
        assert_eq!(usage, aggregate_with_children(&root, std::slice::from_ref(&child)));
        assert_eq!(loc, loc_with_children(&root, std::slice::from_ref(&child)));
        flag.store(true, Ordering::Relaxed);
        assert!(scan().is_none());
        std::fs::remove_file(root).unwrap();
        std::fs::remove_file(child).unwrap();
        std::fs::remove_dir(dir).unwrap();
    }

    #[test]
    fn test_codex_turn_stat_cache_write_conservation() {
        let tmp = std::env::temp_dir().join(format!(
            "tcer_codex_cw_test_{}.jsonl",
            std::process::id()
        ));
        let lines = [
            json!({
                "timestamp": "2026-12-20T11:00:00Z",
                "type": "session_meta",
                "payload": {"id": "cw-test-1", "cwd": "/work/TCER"}
            }),
            json!({
                "timestamp": "2026-12-20T11:00:01Z",
                "type": "turn_context",
                "payload": {"model": "gpt-5.2-codex"}
            }),
            json!({
                "timestamp": "2026-12-20T11:00:02Z",
                "type": "event_msg",
                "payload": {"type": "task_started", "started_at": "2026-12-20T11:00:02Z"}
            }),
            json!({
                "timestamp": "2026-12-20T11:00:03Z",
                "type": "event_msg",
                "payload": {
                    "type": "token_count",
                    "info": {
                        "total_token_usage": {
                            "input_tokens": 2000,
                            "cached_input_tokens": 1200,
                            "cache_write_input_tokens": 200,
                            "output_tokens": 350,
                            "reasoning_output_tokens": 100
                        }
                    }
                }
            }),
        ];
        let body = lines
            .iter()
            .map(|v| serde_json::to_string(v).unwrap())
            .collect::<Vec<_>>()
            .join("\n")
            + "\n";
        std::fs::write(&tmp, body).unwrap();
        let u = aggregate_single(&tmp);
        let _ = std::fs::remove_file(&tmp);

        assert_eq!(u.input_tokens, 600);
        assert_eq!(u.cache_read_input_tokens, 1200);
        assert_eq!(u.cache_creation_input_tokens, 200);
        assert_eq!(u.output_tokens, 350);
        assert_eq!(u.turn_stats.len(), 1);
        let ts = &u.turn_stats[0];
        assert_eq!(ts.cache_write, 200);
        let ts_total = ts.input_tokens + ts.cache_write + ts.cache_read + ts.output_tokens;
        assert_eq!(ts_total, u.total());
    }
}

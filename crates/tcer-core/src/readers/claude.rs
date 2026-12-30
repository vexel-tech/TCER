//! Claude Code (`~/.claude`) JSONL discovery, single-pass token/LOC scanning,
//! metadata head/tail sampling, and lazy dialogue/conversation extraction.
//!
//! Ported 1:1 from `tcer/core/reader.py`.

use crate::cache;
use crate::loc::{is_code, is_edit_tool, LocAccumulator, SessionLoc};
use crate::models::{SessionMeta, TokenUsage, ToolOp, TurnStat};
use crate::parse_util::{as_int, is_correction, is_slash_command};
use crate::paths::{claude_config_dirs, project_hash_key};
use crate::pricing;
use crate::readers::{
    extract_text, parse_json_line_lossy, parse_timestamp_ms, truncate_summary, TITLE_MAX_CHARS,
};
use crate::user_input::{
    classify_claude_record, classify_text_blocks, clip, SLASH as UI_SLASH, USER_TEXT_MAX,
};
use serde_json::{json, Value};
use std::collections::{HashMap, HashSet};
use std::fs::{self, File};
use std::io::{BufRead, BufReader, Read, Seek, SeekFrom};
use std::path::{Component, Path, PathBuf};

const NON_EVENT_TYPES: &[&str] = &["api-request-blob", "api-request-route"];
const MAX_CHAIN_HOPS: usize = 32;

fn collect_jsonl_files(dir: &Path, out: &mut Vec<PathBuf>) {
    let mut stack = vec![dir.to_path_buf()];
    while let Some(cur) = stack.pop() {
        let Ok(rd) = fs::read_dir(&cur) else {
            continue;
        };
        for entry in rd.flatten() {
            let p = entry.path();
            if entry.file_type().map_or_else(|_| p.is_dir(), |t| {
                t.is_dir() || (t.is_symlink() && p.is_dir())
            }) {
                stack.push(p);
            } else if p.extension().and_then(|e| e.to_str()) == Some("jsonl") {
                let safe_stem = p
                    .file_stem()
                    .and_then(|s| s.to_str())
                    .is_some_and(crate::parse_util::is_safe_single_component);
                if safe_stem {
                    out.push(p);
                }
            }
        }
    }
}

/// Recursively collect every `*.jsonl` under a Claude project hash (or all projects).
pub fn discover_jsonl(project_hash: Option<&str>, roots: Option<&[PathBuf]>) -> Vec<PathBuf> {
    let owned_roots;
    let scan_roots: &[PathBuf] = match roots {
        Some(r) => r,
        None => {
            owned_roots = claude_config_dirs();
            &owned_roots
        }
    };

    let mut dirs = Vec::new();
    for root in scan_roots {
        let projs = root.join("projects");
        if !projs.is_dir() {
            continue;
        }
        if let Some(ph) = project_hash.filter(|s| !s.is_empty()) {
            let mut targets: Vec<PathBuf> = Vec::new();
            let exact = projs.join(ph);
            if exact.is_dir() {
                targets.push(exact);
            }
            if cfg!(windows) {
                let want = project_hash_key(ph);
                if let Ok(rd) = fs::read_dir(&projs) {
                    for entry in rd.flatten() {
                        let d = entry.path();
                        let d_name = entry.file_name();
                        if project_hash_key(&d_name.to_string_lossy()) == want
                            && !targets.contains(&d) && d.is_dir()
                        {
                            targets.push(d);
                        }
                    }
                }
            }
            dirs.extend(targets);
        } else {
            dirs.push(projs);
        }
    }
    discover_in_dirs(&dirs)
}

pub(crate) fn discover_in_dirs(dirs: &[PathBuf]) -> Vec<PathBuf> {
    let mut files = Vec::new();
    for dir in dirs {
        collect_jsonl_files(dir, &mut files);
    }
    files.sort();
    let mut out: Vec<PathBuf> = Vec::new();
    let mut seen: HashSet<String> = HashSet::new();
    for f in files {
        let is_link = fs::symlink_metadata(&f)
            .map(|m| m.file_type().is_symlink())
            .unwrap_or(false);
        let key = if is_link {
            let rp = fs::canonicalize(&f).unwrap_or_else(|_| f.clone());
            crate::parse_util::normcase_path(&rp.to_string_lossy())
        } else {
            crate::parse_util::normcase_path(&f.to_string_lossy())
        };
        if seen.insert(key) {
            out.push(f);
        }
    }
    out
}

/// True if `path` lives under a `subagents/` directory.
pub fn is_subagent(path: &Path) -> bool {
    path.components().any(|c| match c {
        Component::Normal(os) => os == "subagents",
        _ => false,
    })
}

/// Return the parent session ID a JSONL belongs to (`<sessionId>/subagents/agent-*.jsonl` -> `<sessionId>`).
pub fn parent_session_id(path: &Path) -> String {
    let parts: Vec<String> = path
        .components()
        .filter_map(|c| match c {
            Component::Normal(os) => Some(os.to_string_lossy().into_owned()),
            _ => None,
        })
        .collect();
    if let Some(idx) = parts.iter().position(|p| p == "subagents") {
        if idx > 0 {
            return parts[idx - 1].clone();
        }
    }
    path.file_stem()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_default()
}

/// Resolve a Claude session's on-disk identity `(session_id, main_jsonl, session_dir)` from any of its paths.
pub fn session_artifacts(any_path: &Path) -> (String, PathBuf, PathBuf) {
    if is_subagent(any_path) {
        let session_dir = any_path
            .parent()
            .and_then(|p| p.parent())
            .unwrap_or(any_path)
            .to_path_buf();
        let proj_dir = session_dir.parent().unwrap_or(&session_dir);
        let sid = session_dir
            .file_name()
            .map(|s| s.to_string_lossy().into_owned())
            .unwrap_or_default();
        if !crate::parse_util::is_safe_single_component(&sid) {
            return (String::new(), PathBuf::new(), PathBuf::new());
        }
        let main = proj_dir.join(format!("{sid}.jsonl"));
        (sid, main, session_dir)
    } else {
        let proj_dir = any_path.parent().unwrap_or(any_path);
        let sid = any_path
            .file_stem()
            .map(|s| s.to_string_lossy().into_owned())
            .unwrap_or_default();
        if !crate::parse_util::is_safe_single_component(&sid) {
            return (String::new(), any_path.to_path_buf(), PathBuf::new());
        }
        let main = any_path.to_path_buf();
        let session_dir = proj_dir.join(&sid);
        (sid, main, session_dir)
    }
}

/// Permanently delete a single Claude session (`<sid>.jsonl` + `<sid>/` directory tree).
pub fn delete_session(any_path: &Path) -> std::io::Result<Vec<PathBuf>> {
    let (sid, main, session_dir) = session_artifacts(any_path);
    if !crate::parse_util::is_safe_single_component(&sid) {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            format!("unsafe session identifier for deletion: {}", any_path.display()),
        ));
    }
    let mut removed = Vec::new();
    if main.is_file() {
        fs::remove_file(&main)?;
        removed.push(main);
    }
    if !session_dir.as_os_str().is_empty() && session_dir.is_dir() {
        fs::remove_dir_all(&session_dir)?;
        removed.push(session_dir);
    }
    Ok(removed)
}

fn raw_line_is_non_event(buf: &[u8]) -> bool {
    let head = &buf[..buf.len().min(512)];
    let has_tag = head
        .windows(18)
        .any(|w| w == b"\"api-request-blob\"")
        || head
            .windows(19)
            .any(|w| w == b"\"api-request-route\"");
    has_tag
        && serde_json::from_slice::<SlimTypeProbe>(buf)
            .ok()
            .and_then(|p| p.r#type)
            .is_some_and(|t| NON_EVENT_TYPES.contains(&t.as_str()))
}

#[derive(serde::Deserialize)]
struct SlimTypeProbe {
    #[serde(default)]
    r#type: Option<String>,
}

#[derive(serde::Deserialize)]
struct SlimAttachment {
    #[serde(default)]
    r#type: Option<String>,
}

#[derive(serde::Deserialize)]
struct SlimHookInfo {
    #[serde(default, rename = "durationMs")]
    duration_ms: Option<Value>,
}

#[derive(serde::Deserialize)]
struct SlimApiError {
    #[serde(default)]
    status: Option<Value>,
}

#[derive(serde::Deserialize)]
struct SlimToolUseResult {
    #[serde(default, rename = "filePath")]
    file_path: Option<String>,
    #[serde(default, rename = "originalFile")]
    original_file: Option<String>,
    #[serde(default, rename = "userModified")]
    user_modified: Option<bool>,
    #[serde(default, rename = "structuredPatch")]
    structured_patch: Option<Value>,
}

#[derive(serde::Deserialize)]
struct SlimContentItem {
    #[serde(default)]
    r#type: Option<String>,
    #[serde(default)]
    id: Option<String>,
    #[serde(default)]
    name: Option<String>,
    #[serde(default)]
    server_name: Option<String>,
    #[serde(default)]
    tool_use_id: Option<String>,
    #[serde(default)]
    is_error: Option<bool>,
    #[serde(default)]
    text: Option<String>,
    #[serde(default)]
    input: Option<Value>,
}

#[derive(serde::Deserialize)]
#[serde(untagged)]
enum SlimContent {
    Str(String),
    Arr(Vec<SlimContentItem>),
    Other(serde::de::IgnoredAny),
}

#[derive(serde::Deserialize)]
struct SlimMessage {
    #[serde(default)]
    role: Option<String>,
    #[serde(default)]
    id: Option<String>,
    #[serde(default)]
    model: Option<String>,
    #[serde(default)]
    stop_reason: Option<Value>,
    #[serde(default)]
    usage: Option<Value>,
    #[serde(default)]
    content: Option<SlimContent>,
}

#[derive(serde::Deserialize)]
struct SlimClaudeScanLine {
    #[serde(default)]
    r#type: Option<String>,
    #[serde(default)]
    subtype: Option<String>,
    #[serde(default)]
    uuid: Option<String>,
    #[serde(default, rename = "parentUuid")]
    parent_uuid: Option<String>,
    #[serde(default)]
    timestamp: Option<Value>,
    #[serde(default, rename = "isMeta")]
    is_meta: Option<bool>,
    #[serde(default, rename = "isCompactSummary")]
    is_compact_summary: Option<bool>,
    #[serde(default, rename = "isSidechain")]
    is_sidechain: Option<bool>,
    #[serde(default, rename = "userType")]
    user_type: Option<String>,
    #[serde(default)]
    origin: Option<Value>,
    #[serde(default, rename = "apiBlockIndex")]
    api_block_index: Option<Value>,
    #[serde(default)]
    content: Option<String>,
    #[serde(default, rename = "startTime")]
    start_time: Option<Value>,
    #[serde(default, rename = "totalDuration")]
    total_duration: Option<i64>,
    #[serde(default, rename = "totalCostUSD")]
    total_cost_usd: Option<Value>,
    #[serde(default, rename = "hasUnknownModelCost")]
    has_unknown_model_cost: Option<bool>,
    #[serde(default)]
    attachment: Option<SlimAttachment>,
    #[serde(default)]
    mode: Option<String>,
    #[serde(default, rename = "hookCount")]
    hook_count: Option<Value>,
    #[serde(default, rename = "hookErrors")]
    hook_errors: Option<Value>,
    #[serde(default, rename = "hookInfos")]
    hook_infos: Option<Vec<SlimHookInfo>>,
    #[serde(default, rename = "durationMs")]
    duration_ms: Option<Value>,
    #[serde(default)]
    error: Option<SlimApiError>,
    #[serde(default, rename = "compactMetadata")]
    compact_metadata: Option<Value>,
    #[serde(default, rename = "attributionMcpServer")]
    attribution_mcp_server: Option<String>,
    #[serde(default, rename = "attributionMcpTool")]
    attribution_mcp_tool: Option<String>,
    #[serde(default, rename = "toolUseResult")]
    tool_use_result: Option<SlimToolUseResult>,
    #[serde(default)]
    message: Option<SlimMessage>,
}

fn parse_slim_scan_line(buf: &[u8]) -> Option<Value> {
    if buf.len() <= 4096 {
        return parse_json_line_lossy(buf);
    }
    let slim: SlimClaudeScanLine = match serde_json::from_slice(buf) {
        Ok(s) => s,
        Err(_) => return parse_json_line_lossy(buf),
    };
    if let Some(ref t) = slim.r#type {
        if NON_EVENT_TYPES.contains(&t.as_str()) {
            return None;
        }
    }
    let mut map = serde_json::Map::new();
    if let Some(v) = slim.r#type {
        map.insert("type".into(), Value::String(v));
    }
    if let Some(v) = slim.subtype {
        map.insert("subtype".into(), Value::String(v));
    }
    if let Some(v) = slim.uuid {
        map.insert("uuid".into(), Value::String(v));
    }
    if let Some(v) = slim.parent_uuid {
        map.insert("parentUuid".into(), Value::String(v));
    }
    if let Some(v) = slim.timestamp {
        map.insert("timestamp".into(), v);
    }
    if let Some(v) = slim.is_meta {
        map.insert("isMeta".into(), Value::Bool(v));
    }
    if let Some(v) = slim.is_compact_summary {
        map.insert("isCompactSummary".into(), Value::Bool(v));
    }
    if let Some(v) = slim.is_sidechain {
        map.insert("isSidechain".into(), Value::Bool(v));
    }
    if let Some(v) = slim.user_type {
        map.insert("userType".into(), Value::String(v));
    }
    if let Some(v) = slim.origin {
        map.insert("origin".into(), v);
    }
    if let Some(v) = slim.api_block_index {
        map.insert("apiBlockIndex".into(), v);
    }
    if let Some(v) = slim.content {
        map.insert("content".into(), Value::String(v));
    }
    if let Some(v) = slim.start_time {
        map.insert("startTime".into(), v);
    }
    if let Some(v) = slim.total_duration {
        map.insert("totalDuration".into(), v.into());
    }
    if let Some(v) = slim.total_cost_usd {
        map.insert("totalCostUSD".into(), v);
    }
    if let Some(v) = slim.has_unknown_model_cost {
        map.insert("hasUnknownModelCost".into(), Value::Bool(v));
    }
    if let Some(att) = slim.attachment {
        if let Some(at) = att.r#type {
            map.insert("attachment".into(), json!({ "type": at }));
        }
    }
    if let Some(v) = slim.mode {
        map.insert("mode".into(), Value::String(v));
    }
    if let Some(v) = slim.hook_count {
        map.insert("hookCount".into(), v);
    }
    if let Some(v) = slim.hook_errors {
        map.insert("hookErrors".into(), v);
    }
    if let Some(infos) = slim.hook_infos {
        let arr: Vec<Value> = infos
            .into_iter()
            .map(|i| json!({ "durationMs": i.duration_ms }))
            .collect();
        map.insert("hookInfos".into(), Value::Array(arr));
    }
    if let Some(v) = slim.duration_ms {
        map.insert("durationMs".into(), v);
    }
    if let Some(err) = slim.error {
        map.insert("error".into(), json!({ "status": err.status }));
    }
    if let Some(v) = slim.compact_metadata {
        map.insert("compactMetadata".into(), v);
    }
    if let Some(v) = slim.attribution_mcp_server {
        map.insert("attributionMcpServer".into(), Value::String(v));
    }
    if let Some(v) = slim.attribution_mcp_tool {
        map.insert("attributionMcpTool".into(), Value::String(v));
    }
    if let Some(tur) = slim.tool_use_result {
        let mut tmap = serde_json::Map::new();
        if let Some(fp) = tur.file_path {
            tmap.insert("filePath".into(), Value::String(fp));
        }
        if let Some(of) = tur.original_file {
            tmap.insert("originalFile".into(), Value::String(of));
        }
        if let Some(um) = tur.user_modified {
            tmap.insert("userModified".into(), Value::Bool(um));
        }
        if let Some(sp) = tur.structured_patch {
            tmap.insert("structuredPatch".into(), sp);
        }
        if !tmap.is_empty() {
            map.insert("toolUseResult".into(), Value::Object(tmap));
        }
    }
    if let Some(msg) = slim.message {
        let is_assistant = msg.role.as_deref() == Some("assistant");
        let mut mmap = serde_json::Map::new();
        if let Some(r) = msg.role {
            mmap.insert("role".into(), Value::String(r));
        }
        if let Some(id) = msg.id {
            mmap.insert("id".into(), Value::String(id));
        }
        if let Some(m) = msg.model {
            mmap.insert("model".into(), Value::String(m));
        }
        if let Some(sr) = msg.stop_reason {
            mmap.insert("stop_reason".into(), sr);
        }
        if let Some(u) = msg.usage {
            mmap.insert("usage".into(), u);
        }
        if let Some(c) = msg.content {
            match c {
                SlimContent::Str(s) => {
                    if !is_assistant {
                        mmap.insert("content".into(), Value::String(s));
                    }
                }
                SlimContent::Arr(items) => {
                    let mut out_items = Vec::with_capacity(items.len());
                    for it in items {
                        let mut imap = serde_json::Map::new();
                        let itype = it.r#type.unwrap_or_default();
                        if is_assistant && itype == "text" {
                            continue;
                        }
                        if !itype.is_empty() {
                            imap.insert("type".into(), Value::String(itype.clone()));
                        }
                        if let Some(id) = it.id {
                            imap.insert("id".into(), Value::String(id));
                        }
                        if let Some(nm) = it.name {
                            imap.insert("name".into(), Value::String(nm));
                        }
                        if let Some(sn) = it.server_name {
                            imap.insert("server_name".into(), Value::String(sn));
                        }
                        if let Some(tid) = it.tool_use_id {
                            imap.insert("tool_use_id".into(), Value::String(tid));
                        }
                        if let Some(ie) = it.is_error {
                            imap.insert("is_error".into(), Value::Bool(ie));
                        }
                        if !is_assistant {
                            if let Some(txt) = it.text {
                                imap.insert("text".into(), Value::String(txt));
                            }
                        }
                        if let Some(inp) = it.input {
                            imap.insert("input".into(), inp);
                        }
                        out_items.push(Value::Object(imap));
                    }
                    mmap.insert("content".into(), Value::Array(out_items));
                }
                SlimContent::Other(_) => {}
            }
        }
        map.insert("message".into(), Value::Object(mmap));
    }
    Some(Value::Object(map))
}

fn iter_scan_messages<F>(path: &Path, mut callback: F)
where
    F: FnMut(Value) -> bool,
{
    let Ok(file) = File::open(path) else {
        return;
    };
    let mut reader = BufReader::with_capacity(64 * 1024, file);
    let mut buf = Vec::with_capacity(8192);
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
        if raw_line_is_non_event(&buf) {
            continue;
        }
        let Some(obj) = parse_slim_scan_line(&buf) else {
            continue;
        };
        let Some(map) = obj.as_object() else {
            continue;
        };
        if let Some(t) = map.get("type").and_then(|v| v.as_str()) {
            if NON_EVENT_TYPES.contains(&t) {
                continue;
            }
        }
        if !callback(obj) {
            break;
        }
    }
}

/// Iterate parsed JSON objects in a Claude session JSONL, skipping non-event archive records.
pub fn iter_messages<F>(path: &Path, keep_meta: bool, mut callback: F)
where
    F: FnMut(Value) -> bool,
{
    let Ok(file) = File::open(path) else {
        return;
    };
    let mut reader = BufReader::with_capacity(64 * 1024, file);
    let mut buf = Vec::with_capacity(8192);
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
        if raw_line_is_non_event(&buf) {
            continue;
        }
        let Some(obj) = parse_json_line_lossy(&buf) else {
            continue;
        };
        let Some(map) = obj.as_object() else {
            continue;
        };
        if map.get("isMeta").and_then(|v| v.as_bool()) == Some(true) && !keep_meta {
            continue;
        }
        if let Some(t) = map.get("type").and_then(|v| v.as_str()) {
            if NON_EVENT_TYPES.contains(&t) {
                continue;
            }
        }
        if !callback(obj) {
            break;
        }
    }
}

/// Record `"<Tool>:<variant>"` for `Skill`, `Task`, and `Agent` calls.
pub fn record_tool_variant(u: &mut TokenUsage, tool_name: &str, inp: &Value) {
    let keys: &[&str] = match tool_name {
        "Skill" => &["skill", "name", "command"],
        "Task" | "Agent" => &["subagent_type", "agent_type"],
        _ => return,
    };
    let Some(map) = inp.as_object() else {
        return;
    };
    for &key in keys {
        if let Some(val) = map.get(key).and_then(|v| v.as_str()) {
            let trimmed = val.trim();
            if !trimmed.is_empty() {
                let label = format!("{tool_name}:{trimmed}");
                *u.tool_variants.entry(label).or_insert(0) += 1;
                return;
            }
        }
    }
}

fn mcp_block_tool_name(item: &serde_json::Map<String, Value>) -> String {
    let Some(name) = item
        .get("name")
        .and_then(|v| v.as_str())
        .filter(|s| !s.is_empty())
    else {
        return "mcp".to_string();
    };
    if let Some(server) = item
        .get("server_name")
        .and_then(|v| v.as_str())
        .filter(|s| !s.is_empty())
    {
        format!("mcp__{server}__{name}")
    } else {
        name.to_string()
    }
}

/// Sum token usage across all assistant turns in one Claude session file (uncached path for audit parity).
pub fn aggregate_usage(path: &Path, include_user_texts: bool) -> TokenUsage {
    scan_session(path, false, include_user_texts, false, None).0
}

/// Read Claude user questions with per-line timestamps (`(clipped_text, ts_ms)`).
pub fn read_user_messages_timed(path: &Path) -> Vec<(String, Option<i64>)> {
    let mut messages = Vec::new();
    iter_messages(path, false, |obj| {
        if let Some(ui) = classify_claude_record(&obj) {
            if ui.is_question() {
                messages.push((
                    clip(&ui.text, USER_TEXT_MAX),
                    parse_timestamp_ms(obj.get("timestamp")),
                ));
            }
        }
        true
    });
    messages
}

pub fn read_user_messages(path: &Path) -> Vec<String> {
    read_user_messages_timed(path)
        .into_iter()
        .map(|(t, _)| t)
        .collect()
}

/// Interleaved dialogue timeline for LLM semantic analysis (`detail` in `"standard" | "rich" | "full"`).
pub fn read_dialogue(path: &Path, detail: &str) -> Vec<String> {
    let mut lines: Vec<String> = Vec::new();
    let mut seen_texts: HashSet<String> = HashSet::new();
    let mut seen_tools: HashSet<String> = HashSet::new();
    let mut seen_results: HashSet<String> = HashSet::new();
    let mut tool_names: HashMap<String, String> = HashMap::new();
    let rich = matches!(detail, "rich" | "full");
    let n_obs = if detail == "full" { 800 } else { 400 };
    let n_misc = if detail == "full" { 400 } else { 200 };

    iter_messages(path, false, |obj| {
        let Some(msg) = obj.get("message").and_then(|v| v.as_object()) else {
            return true;
        };
        let role = msg.get("role").and_then(|v| v.as_str()).unwrap_or("");
        let content = msg.get("content");

        if role == "user" {
            if let Some(ui) = classify_claude_record(&obj) {
                if ui.is_question() {
                    lines.push(format!("[用户] {}", ui.text));
                    return true;
                }
            }
            if let Some(arr) = content.and_then(|v| v.as_array()) {
                for it in arr {
                    let Some(it_map) = it.as_object() else {
                        continue;
                    };
                    if it_map.get("type").and_then(|v| v.as_str()) != Some("tool_result") {
                        continue;
                    }
                    let rid = it_map
                        .get("tool_use_id")
                        .and_then(|v| v.as_str())
                        .filter(|s| !s.is_empty());
                    if let Some(r) = rid {
                        if !seen_results.insert(r.to_string()) {
                            continue;
                        }
                    }
                    let is_err = it_map.get("is_error").and_then(|v| v.as_bool()) == Some(true);
                    let c_text = match it_map.get("content") {
                        Some(Value::String(s)) => s.trim().to_string(),
                        Some(Value::Array(xs)) => xs
                            .iter()
                            .filter_map(|x| x.as_object())
                            .filter_map(|x| x.get("text").and_then(|v| v.as_str()))
                            .filter(|s| !s.is_empty())
                            .collect::<Vec<_>>()
                            .join(" ")
                            .trim()
                            .to_string(),
                        _ => String::new(),
                    };
                    let low = c_text.to_lowercase();
                    let is_fail = is_err
                        || [
                            "error:",
                            "failed",
                            "traceback",
                            "command failed",
                            "exit code",
                            "exception:",
                            "tool_use_error",
                        ]
                        .iter()
                        .any(|kw| low.contains(kw));
                    if is_fail && !c_text.is_empty() {
                        let char_count = c_text.chars().count();
                        let slice: String = c_text.chars().take(250).collect();
                        let mut summary = slice.replace('\r', "").trim().to_string();
                        if char_count > 250 {
                            summary.push('…');
                        }
                        lines.push(format!("[工具反馈:报错] {summary}"));
                    } else if rich && !c_text.is_empty() {
                        let tname = rid
                            .and_then(|r| tool_names.get(r))
                            .map(|s| s.as_str())
                            .unwrap_or("");
                        let limit = if matches!(
                            tname,
                            "Grep"
                                | "Glob"
                                | "Read"
                                | "NotebookRead"
                                | "Bash"
                                | "mcp__tools__report_pc_loc"
                        ) {
                            n_obs
                        } else {
                            n_misc
                        };
                        let char_count = c_text.chars().count();
                        let slice: String = c_text.chars().take(limit).collect();
                        let mut summary = slice.replace('\r', "").trim().to_string();
                        if char_count > limit {
                            summary.push('…');
                        }
                        let label = if !tname.is_empty() {
                            format!("[工具反馈:{tname}]")
                        } else {
                            "[工具反馈:输出]".to_string()
                        };
                        lines.push(format!("{label} {summary}"));
                    }
                }
            }
        } else if role == "assistant" {
            if let Some(arr) = content.and_then(|v| v.as_array()) {
                let mid = msg
                    .get("id")
                    .and_then(|v| v.as_str())
                    .filter(|s| !s.is_empty())
                    .map(str::to_string);
                let mut texts: Vec<String> = Vec::new();
                let flush_text = |texts: &mut Vec<String>, lines: &mut Vec<String>| {
                    if !texts.is_empty() {
                        let joined = texts.join("\n");
                        let trimmed = joined.trim();
                        if !trimmed.is_empty() {
                            lines.push(format!("[AI] {trimmed}"));
                        }
                        texts.clear();
                    }
                };

                for it in arr {
                    let Some(it_map) = it.as_object() else {
                        continue;
                    };
                    match it_map.get("type").and_then(|v| v.as_str()) {
                        Some("text") => {
                            if let Some(ref m) = mid {
                                if seen_texts.contains(m) {
                                    continue;
                                }
                            }
                            let t = it_map
                                .get("text")
                                .and_then(|v| v.as_str())
                                .unwrap_or("")
                                .trim();
                            if !t.is_empty() {
                                texts.push(t.to_string());
                            }
                        }
                        Some("tool_use") => {
                            flush_text(&mut texts, &mut lines);
                            let tid = it_map
                                .get("id")
                                .and_then(|v| v.as_str())
                                .filter(|s| !s.is_empty());
                            let tname = it_map
                                .get("name")
                                .and_then(|v| v.as_str())
                                .unwrap_or("");
                            if let Some(id_s) = tid {
                                if !seen_tools.insert(id_s.to_string()) {
                                    continue;
                                }
                                if !tname.is_empty() {
                                    tool_names.insert(id_s.to_string(), tname.to_string());
                                }
                            }
                            let inp = it_map.get("input").and_then(|v| v.as_object());
                            let arg = inp
                                .and_then(|m| {
                                    m.get("file_path")
                                        .or_else(|| m.get("path"))
                                        .or_else(|| m.get("notebook_path"))
                                })
                                .and_then(|v| v.as_str())
                                .unwrap_or("");
                            match tname {
                                "Edit" => {
                                    let old_s = inp
                                        .and_then(|m| m.get("old_string"))
                                        .and_then(|v| v.as_str());
                                    let new_s = inp
                                        .and_then(|m| m.get("new_string"))
                                        .and_then(|v| v.as_str());
                                    if old_s.is_some() || new_s.is_some() {
                                        let mut parts = vec![format!("[工具] Edit {arg}:")];
                                        if let Some(o) = old_s.filter(|s| !s.is_empty()) {
                                            parts.push(format!("  - 原代码:\n{o}"));
                                        }
                                        if let Some(n) = new_s.filter(|s| !s.is_empty()) {
                                            parts.push(format!("  + 新代码:\n{n}"));
                                        }
                                        lines.push(parts.join("\n"));
                                    } else if arg.is_empty() {
                                        lines.push("[工具] Edit".to_string());
                                    } else {
                                        lines.push(format!("[工具] Edit {arg}"));
                                    }
                                }
                                "Write" => {
                                    let cnt =
                                        inp.and_then(|m| m.get("content")).and_then(|v| v.as_str());
                                    if let Some(c) = cnt {
                                        lines.push(format!("[工具] Write {arg}:\n{c}"));
                                    } else if arg.is_empty() {
                                        lines.push("[工具] Write".to_string());
                                    } else {
                                        lines.push(format!("[工具] Write {arg}"));
                                    }
                                }
                                "MultiEdit" => {
                                    let edits =
                                        inp.and_then(|m| m.get("edits")).and_then(|v| v.as_array());
                                    if let Some(eds) = edits.filter(|e| !e.is_empty()) {
                                        let mut parts = vec![format!("[工具] MultiEdit {arg}:")];
                                        for ed in eds {
                                            if let Some(em) = ed.as_object() {
                                                if let Some(o) = em
                                                    .get("old_string")
                                                    .and_then(|v| v.as_str())
                                                    .filter(|s| !s.is_empty())
                                                {
                                                    parts.push(format!("  - 原代码:\n{o}"));
                                                }
                                                if let Some(n) = em
                                                    .get("new_string")
                                                    .and_then(|v| v.as_str())
                                                    .filter(|s| !s.is_empty())
                                                {
                                                    parts.push(format!("  + 新代码:\n{n}"));
                                                }
                                            }
                                        }
                                        lines.push(parts.join("\n"));
                                    } else if arg.is_empty() {
                                        lines.push("[工具] MultiEdit".to_string());
                                    } else {
                                        lines.push(format!("[工具] MultiEdit {arg}"));
                                    }
                                }
                                "Bash" => {
                                    let cmd = inp
                                        .and_then(|m| m.get("command"))
                                        .and_then(|v| v.as_str())
                                        .filter(|s| !s.is_empty());
                                    if let Some(c) = cmd {
                                        lines.push(format!("[工具] Bash {c}"));
                                    } else {
                                        lines.push("[工具] Bash".to_string());
                                    }
                                }
                                _ => {
                                    if arg.is_empty() {
                                        lines.push(format!("[工具] {tname}"));
                                    } else {
                                        lines.push(format!("[工具] {tname} {arg}"));
                                    }
                                }
                            }
                        }
                        _ => {}
                    }
                }
                flush_text(&mut texts, &mut lines);
                if let Some(m) = mid {
                    seen_texts.insert(m);
                }
            }
        }
        true
    });
    lines
}

#[derive(Clone)]
struct BookedResponse {
    i: i64,
    cw: i64,
    cr: i64,
    o: i64,
    cw1h: i64,
    think: i64,
    bucket: String,
    stat_idx: Option<usize>,
}

struct ChainNode {
    parent_uuid: Option<String>,
    raw_ts: Option<Value>,
    is_attachment: bool,
}

struct ResponseTiming {
    first_parent: Option<String>,
    first_block_zero: bool,
    latest_ts_ms: Option<i64>,
    saw_stop_reason: bool,
}

fn resolve_request_start_ms(
    chain: &HashMap<String, ChainNode>,
    first_parent: Option<&str>,
) -> Option<i64> {
    let mut cursor = first_parent?;
    for _ in 0..MAX_CHAIN_HOPS {
        if cursor.is_empty() {
            return None;
        }
        let node = chain.get(cursor)?;
        if !node.is_attachment {
            return parse_timestamp_ms(node.raw_ts.as_ref());
        }
        cursor = node.parent_uuid.as_deref()?;
    }
    None
}

fn add_usage_delta(u: &mut TokenUsage, rec: &mut BookedResponse, usage: &Value) {
    let Some(umap) = usage.as_object() else {
        return;
    };
    if umap.get("estimated").and_then(|v| v.as_bool()) == Some(true) {
        return;
    }
    let cw_new = umap.get("cache_creation_input_tokens").map(as_int).unwrap_or(0);
    let cw1h_new = umap
        .get("cache_creation")
        .and_then(|v| v.as_object())
        .and_then(|cc| cc.get("ephemeral_1h_input_tokens"))
        .map(|v| as_int(v).min(cw_new))
        .unwrap_or(0);
    let think_new = umap
        .get("output_tokens_details")
        .and_then(|v| v.as_object())
        .and_then(|d| d.get("thinking_tokens"))
        .map(as_int)
        .unwrap_or(0);

    let di = umap.get("input_tokens").map(as_int).unwrap_or(0) - rec.i;
    let dcw = cw_new - rec.cw;
    let dcr = umap.get("cache_read_input_tokens").map(as_int).unwrap_or(0) - rec.cr;
    let do_ = umap.get("output_tokens").map(as_int).unwrap_or(0) - rec.o;
    let dcw1h = cw1h_new - rec.cw1h;
    let dthink = think_new - rec.think;

    if di <= 0 && dcw <= 0 && dcr <= 0 && do_ <= 0 && dcw1h <= 0 && dthink <= 0 {
        return;
    }
    let di = di.max(0);
    let dcw = dcw.max(0);
    let dcr = dcr.max(0);
    let do_ = do_.max(0);
    let dcw1h = dcw1h.max(0);
    let dthink = dthink.max(0);

    rec.i += di;
    rec.cw += dcw;
    rec.cr += dcr;
    rec.o += do_;
    rec.cw1h += dcw1h;
    rec.think += dthink;

    u.input_tokens += di;
    u.cache_creation_input_tokens += dcw;
    u.cache_read_input_tokens += dcr;
    u.output_tokens += do_;
    u.cache_write_1h_tokens += dcw1h;
    u.reasoning_output_tokens += dthink;
    u.bucket(&rec.bucket).add(di, dcw, dcr, do_, dcw1h);
    if let Some(idx) = rec.stat_idx {
        if let Some(stat) = u.turn_stats.get_mut(idx) {
            stat.input_tokens += di;
            stat.cache_write += dcw;
            stat.cache_read += dcr;
            stat.output_tokens += do_;
        }
    }
    u.peak_input_tokens = u.peak_input_tokens.max(rec.i + rec.cw + rec.cr);
}

// Only the command name belongs in a session title. Arguments and local
// command output can contain private information and are never prompts.
fn local_command_name(obj: &Value) -> Option<String> {
    if obj.get("type")?.as_str()? != "system"
        || obj.get("subtype")?.as_str()? != "local_command"
        || obj.get("isMeta").and_then(Value::as_bool) == Some(true)
        || obj.get("isSidechain").and_then(Value::as_bool) == Some(true)
    {
        return None;
    }
    let content = obj.get("content")?.as_str()?.trim_start();
    if !content.starts_with("<command-") {
        return None;
    }
    let input = classify_text_blocks(&[content], 0, false);
    if input.kind != UI_SLASH {
        return None;
    }
    slash_title(&input.text)
}

fn slash_title(text: &str) -> Option<String> {
    let name = text.split_whitespace().next()?.trim_start_matches('/');
    (!name.is_empty()).then(|| format!("/{name}"))
}

fn cost_state_span(obj: &Value) -> Option<(i64, i64)> {
    let start = obj.get("startTime")?.as_i64()?;
    let duration = obj.get("totalDuration")?.as_i64()?;
    if start < 1_000_000_000_000 || duration < 0 {
        return None;
    }
    Some((start, start.checked_add(duration)?))
}

/// Single-pass Claude session scan returning `(TokenUsage, Option<SessionLoc>)`.
pub fn scan_session(
    path: &Path,
    with_loc: bool,
    include_user_texts: bool,
    use_cache: bool,
    cancel_check: Option<&dyn Fn() -> bool>,
) -> (TokenUsage, Option<SessionLoc>) {
    let extra = format!("claude_scan_v3|{with_loc}|{include_user_texts}");
    let res = if use_cache {
        cache::get_or_try_compute(path, &extra, || {
            scan_session_uncached(path, with_loc, include_user_texts, cancel_check)
        })
    } else {
        scan_session_uncached(path, with_loc, include_user_texts, cancel_check)
    };
    res.unwrap_or_else(|_| (TokenUsage::default(), with_loc.then(SessionLoc::default)))
}

fn scan_session_uncached(
    path: &Path,
    with_loc: bool,
    include_user_texts: bool,
    cancel_check: Option<&dyn Fn() -> bool>,
) -> Result<(TokenUsage, Option<SessionLoc>), ()> {
    let mut u = TokenUsage::default();
    let mut loc_acc = with_loc.then(LocAccumulator::new);
    let mut seen: HashSet<String> = HashSet::new();
    let mut booked: HashMap<String, BookedResponse> = HashMap::new();
    let mut booked_order: Vec<String> = Vec::new();
    let mut seen_tool_uses: HashSet<(&'static str, String)> = HashSet::new();
    let mut seen_tool_results: HashSet<String> = HashSet::new();
    let mut call_id_to_name: HashMap<String, String> = HashMap::new();

    // Preserves insertion order for unanswered pending edits flushed at EOF
    let mut pending_edits: Vec<(String, String, Value, i64)> = Vec::new();
    let mut orig_fp: Option<String> = None;
    let mut orig_txt: Option<String> = None;

    let mut turn_idx = 0i64;
    let is_sub = is_subagent(path);
    let mut current_turn = 0i64;
    let mut reported_max = 0.0f64;
    let mut reported_unknown = false;
    let mut command_times: Option<(i64, i64)> = None;
    let mut session_span = None;
    let mut command_ids = HashSet::new();
    // Older Claude versions put command input in a user message. Newer ones
    // also use system.local_command. Deduplicate before extending the interval.
    let mut record_command = |obj: &Value, usage: &mut TokenUsage| {
        if let Some(id) = obj.get("uuid").and_then(Value::as_str).filter(|s| !s.is_empty()) {
            if !command_ids.insert(id.to_owned()) {
                return;
            }
        }
        usage.slash_command_count += 1;
        if let Some(t) = parse_timestamp_ms(obj.get("timestamp")) {
            let (first, last) = command_times.get_or_insert((t, t));
            *first = (*first).min(t);
            *last = (*last).max(t);
        }
    };
    let mut chain: HashMap<String, ChainNode> = HashMap::new();
    let mut timings: HashMap<String, ResponseTiming> = HashMap::new();
    let mut cancelled = false;

    iter_scan_messages(path, |obj| {
        if let Some(chk) = cancel_check {
            if chk() {
                cancelled = true;
                return false;
            }
        }
        let otype = obj.get("type").and_then(|v| v.as_str()).unwrap_or("");
        if let Some(uid) = obj
            .get("uuid")
            .and_then(|v| v.as_str())
            .filter(|s| !s.is_empty())
        {
            chain.insert(
                uid.to_string(),
                ChainNode {
                    parent_uuid: obj
                        .get("parentUuid")
                        .and_then(|v| v.as_str())
                        .map(str::to_string),
                    raw_ts: obj.get("timestamp").cloned(),
                    is_attachment: otype == "attachment",
                },
            );
        }
        if obj.get("isMeta").and_then(|v| v.as_bool()) == Some(true) {
            return true;
        }

        // Apply 1-row delayed originalFile F1 correction
        if let Some(acc) = loc_acc.as_mut() {
            if let (Some(fp), Some(txt)) = (orig_fp.take(), orig_txt.take()) {
                acc.note_write_original(&fp, &txt);
            } else {
                orig_fp = None;
                orig_txt = None;
            }
        }

        match otype {
            "cost-state" => {
                if !is_sub {
                    if let Some(span) = cost_state_span(&obj) {
                        session_span = Some(span);
                    }
                    if let Some(tc) = obj.get("totalCostUSD") {
                        if !tc.is_boolean() {
                            if let Some(f) = tc.as_f64() {
                                reported_max = reported_max.max(f);
                            }
                        }
                    }
                    reported_unknown = obj
                        .get("hasUnknownModelCost")
                        .and_then(|v| v.as_bool())
                        .unwrap_or(false);
                }
                return true;
            }
            "queue-operation" => {
                u.queued_input_count += 1;
                return true;
            }
            "attachment" => {
                let sub = obj
                    .get("attachment")
                    .and_then(|v| v.as_object())
                    .and_then(|a| a.get("type"))
                    .and_then(|v| v.as_str());
                match sub {
                    Some("plan_mode" | "plan_mode_reentry") => u.plan_mode_count += 1,
                    Some("read_truncation_notice") => u.read_truncation_count += 1,
                    _ => {}
                }
                return true;
            }
            "mode" => {
                if matches!(
                    obj.get("mode").and_then(|v| v.as_str()),
                    Some("plan" | "plan_mode")
                ) {
                    u.plan_mode_count += 1;
                }
                return true;
            }
            "system" => {
                match obj.get("subtype").and_then(|v| v.as_str()) {
                    Some("local_command") if !is_sub && local_command_name(&obj).is_some() => {
                        record_command(&obj, &mut u);
                    }
                    Some("stop_hook_summary") => {
                        u.hook_run_count += obj.get("hookCount").map(as_int).unwrap_or(0);
                        if let Some(errs) = obj.get("hookErrors") {
                            if let Some(arr) = errs.as_array() {
                                u.hook_error_count += arr.len() as i64;
                            } else {
                                u.hook_error_count += as_int(errs);
                            }
                        }
                        if let Some(infos) = obj.get("hookInfos").and_then(|v| v.as_array()) {
                            for info in infos {
                                if let Some(im) = info.as_object() {
                                    u.hook_duration_ms_total +=
                                        im.get("durationMs").map(as_int).unwrap_or(0);
                                }
                            }
                        }
                    }
                    Some("turn_duration") => {
                        let dur = obj.get("durationMs").map(as_int).unwrap_or(0);
                        if dur != 0 {
                            if let Some(last) = u.turn_stats.last_mut() {
                                if last.duration_ms.is_none() {
                                    last.duration_ms = Some(dur);
                                }
                            }
                        }
                    }
                    Some("api_error") => {
                        let status = obj
                            .get("error")
                            .and_then(|v| v.as_object())
                            .and_then(|e| e.get("status"))
                            .map(as_int)
                            .unwrap_or(0);
                        if status == 429 {
                            u.rate_limit_reached_count += 1;
                            u.rate_limit_names.insert("api-429".to_string());
                        }
                    }
                    Some("compact_boundary") => {
                        u.compaction_count += 1;
                        u.compaction_turns.push(turn_idx);
                        if let Some(cm) = obj.get("compactMetadata").and_then(|v| v.as_object()) {
                            let pre = cm.get("preTokens").map(as_int).unwrap_or(0);
                            let post = cm.get("postTokens").map(as_int).unwrap_or(0);
                            let dropped =
                                cm.get("cumulativeDroppedTokens").map(as_int).unwrap_or(0);
                            if dropped != 0 {
                                u.compaction_discarded_tokens =
                                    u.compaction_discarded_tokens.max(dropped);
                            } else {
                                u.compaction_discarded_tokens += (pre - post).max(0);
                            }
                            u.compaction_pre_tokens_max = u.compaction_pre_tokens_max.max(pre);
                            u.compaction_duration_ms_total +=
                                cm.get("durationMs").map(as_int).unwrap_or(0);
                            if let Some(trig) = cm
                                .get("trigger")
                                .and_then(|v| v.as_str())
                                .filter(|s| !s.is_empty())
                            {
                                *u.compaction_triggers.entry(trig.to_string()).or_insert(0) += 1;
                            }
                        }
                    }
                    _ => {}
                }
                return true;
            }
            _ => {}
        }

        // Top-level MCP attribution (Claude 2.1.207+)
        if let Some(srv) = obj
            .get("attributionMcpServer")
            .and_then(|v| v.as_str())
            .filter(|s| !s.is_empty())
        {
            let key_attr = match obj
                .get("attributionMcpTool")
                .and_then(|v| v.as_str())
                .filter(|s| !s.is_empty())
            {
                Some(t) => format!("{srv}/{t}"),
                None => srv.to_string(),
            };
            *u.mcp_calls_by_attr.entry(key_attr).or_insert(0) += 1;
        }

        if let Some(tur) = obj.get("toolUseResult").and_then(|v| v.as_object()) {
            if loc_acc.is_some() && tur.contains_key("originalFile") {
                orig_fp = tur
                    .get("filePath")
                    .and_then(|v| v.as_str())
                    .map(str::to_string);
                orig_txt = tur
                    .get("originalFile")
                    .and_then(|v| v.as_str())
                    .map(str::to_string);
            }
            if tur.get("userModified").and_then(|v| v.as_bool()) == Some(true) {
                u.user_modified_count += 1;
            }
            if let (Some(sp), Some(fp_sp)) = (
                tur.get("structuredPatch").and_then(|v| v.as_array()),
                tur.get("filePath").and_then(|v| v.as_str()),
            ) {
                if is_code(fp_sp) {
                    for hunk in sp {
                        if let Some(lines) = hunk
                            .as_object()
                            .and_then(|h| h.get("lines"))
                            .and_then(|v| v.as_array())
                        {
                            for ln in lines {
                                if let Some(s) = ln.as_str() {
                                    if s.starts_with('+') {
                                        u.patch_diff_added += 1;
                                    } else if s.starts_with('-') {
                                        u.patch_diff_deleted += 1;
                                    }
                                }
                            }
                        }
                    }
                }
            }
        }

        let Some(msg) = obj.get("message").and_then(|v| v.as_object()) else {
            return true;
        };
        let role = msg.get("role").and_then(|v| v.as_str()).unwrap_or("");

        if role == "user" {
            let content = msg.get("content");
            if let Some(arr) = content.and_then(|v| v.as_array()) {
                for it in arr {
                    if it
                        .as_object()
                        .and_then(|m| m.get("type"))
                        .and_then(|v| v.as_str())
                        == Some("image")
                    {
                        u.image_count += 1;
                    }
                }
            }
            if !is_sub {
                if let Some(ui) = classify_claude_record(&obj) {
                    if ui.kind == UI_SLASH {
                        record_command(&obj, &mut u);
                    } else if ui.is_question() {
                        let txt = &ui.text;
                        if is_slash_command(txt) {
                            u.slash_command_count += 1;
                        } else if is_correction(txt) {
                            u.correction_msg_count += 1;
                        }
                        u.user_msgs += 1;
                        if u.first_prompt_chars == 0 {
                            u.first_prompt_chars = txt.chars().count() as i64;
                        }
                        if include_user_texts {
                            u.user_message_texts.push(clip(txt, USER_TEXT_MAX));
                        }
                    }
                }
            }
            if let Some(arr) = content.and_then(|v| v.as_array()) {
                for item in arr {
                    let Some(imap) = item.as_object() else {
                        continue;
                    };
                    if imap.get("type").and_then(|v| v.as_str()) != Some("tool_result") {
                        continue;
                    }
                    let tid = imap.get("tool_use_id").and_then(|v| v.as_str());
                    if let Some(t) = tid {
                        if seen_tool_results.contains(t) {
                            continue;
                        }
                        if !t.is_empty() {
                            seen_tool_results.insert(t.to_string());
                        }
                    }
                    let is_err = imap
                        .get("is_error")
                        .and_then(|v| v.as_bool())
                        .unwrap_or(false);
                    if let (Some(acc), Some(t)) = (loc_acc.as_mut(), tid) {
                        if let Some(pos) = pending_edits.iter().position(|(id, _, _, _)| id == t) {
                            let (_, ename, einp, eturn) = pending_edits.remove(pos);
                            if !is_err {
                                acc.on_tool_use(&ename, &einp, Some(eturn));
                            }
                        }
                    }
                    if is_err {
                        u.tool_errors += 1;
                        if let Some(last) = u.turn_stats.last_mut() {
                            last.errors += 1;
                        }
                        if let Some(t) = tid {
                            if let Some(tname) = call_id_to_name.get(t) {
                                *u.tool_errors_by_tool.entry(tname.clone()).or_insert(0) += 1;
                            }
                        }
                    }
                }
            }
        } else if role == "assistant" {
            let mid = msg
                .get("id")
                .and_then(|v| v.as_str())
                .filter(|s| !s.is_empty());
            let mut ets = None;
            if let Some(m) = mid {
                ets = parse_timestamp_ms(obj.get("timestamp"));
                let stop_ok = msg
                    .get("stop_reason")
                    .map(|v| !v.is_null() && v.as_str() != Some(""))
                    .unwrap_or(false);
                match timings.get_mut(m) {
                    None => {
                        let abi_zero = match obj.get("apiBlockIndex") {
                            None | Some(Value::Null) => true,
                            Some(v) => as_int(v) == 0,
                        };
                        timings.insert(
                            m.to_string(),
                            ResponseTiming {
                                first_parent: obj
                                    .get("parentUuid")
                                    .and_then(|v| v.as_str())
                                    .map(str::to_string),
                                first_block_zero: abi_zero,
                                latest_ts_ms: ets,
                                saw_stop_reason: stop_ok,
                            },
                        );
                    }
                    Some(tm) => {
                        if let Some(t) = ets {
                            if tm.latest_ts_ms.map_or(true, |prev| t > prev) {
                                tm.latest_ts_ms = Some(t);
                            }
                        }
                        if !tm.saw_stop_reason && stop_ok {
                            tm.saw_stop_reason = true;
                        }
                    }
                }
            }

            let is_dup = mid.map(|m| seen.contains(m)).unwrap_or(false);
            if !is_dup {
                let ts = ets.or_else(|| parse_timestamp_ms(obj.get("timestamp")));
                if let Some(t) = ts {
                    u.started_at = Some(u.started_at.map_or(t, |s| s.min(t)));
                    u.ended_at = Some(u.ended_at.map_or(t, |e| e.max(t)));
                }
                let usage_val = msg.get("usage");
                let umap = usage_val.and_then(|v| v.as_object());
                let model = msg
                    .get("model")
                    .and_then(|v| v.as_str())
                    .filter(|s| !s.is_empty());

                let mut i = umap
                    .and_then(|m| m.get("input_tokens"))
                    .map(as_int)
                    .unwrap_or(0);
                let mut cw = umap
                    .and_then(|m| m.get("cache_creation_input_tokens"))
                    .map(as_int)
                    .unwrap_or(0);
                let mut cr = umap
                    .and_then(|m| m.get("cache_read_input_tokens"))
                    .map(as_int)
                    .unwrap_or(0);
                let mut o = umap
                    .and_then(|m| m.get("output_tokens"))
                    .map(as_int)
                    .unwrap_or(0);
                let mut cw1h = umap
                    .and_then(|m| m.get("cache_creation"))
                    .and_then(|v| v.as_object())
                    .and_then(|cc| cc.get("ephemeral_1h_input_tokens"))
                    .map(|v| as_int(v).min(cw))
                    .unwrap_or(0);
                let mut think = umap
                    .and_then(|m| m.get("output_tokens_details"))
                    .and_then(|v| v.as_object())
                    .and_then(|d| d.get("thinking_tokens"))
                    .map(as_int)
                    .unwrap_or(0);

                let is_estimated = umap
                    .and_then(|m| m.get("estimated"))
                    .and_then(|v| v.as_bool())
                    == Some(true);
                if is_estimated {
                    i = 0;
                    cw = 0;
                    cr = 0;
                    o = 0;
                    cw1h = 0;
                    think = 0;
                }

                if i + cw + cr + o == 0 {
                    u.empty_usage_skipped += 1;
                    if let Some(m) = mid {
                        seen.remove(m);
                    }
                    // Still credit model identity if present and non-synthetic without locking message.id
                    if let Some(m) = model.filter(|&m| m != "<synthetic>") {
                        u.models.insert(m.to_string());
                    }
                } else {
                    current_turn = turn_idx;
                    turn_idx += 1;
                    if let Some(m) = mid {
                        seen.insert(m.to_string());
                    }
                    if think != 0 {
                        u.reasoning_output_tokens += think;
                    }
                    u.assistant_msgs += 1;
                    u.input_tokens += i;
                    u.cache_creation_input_tokens += cw;
                    u.cache_read_input_tokens += cr;
                    u.output_tokens += o;
                    u.cache_write_1h_tokens += cw1h;
                    u.peak_input_tokens = u.peak_input_tokens.max(i + cw + cr);
                    let stat = TurnStat {
                        turn: current_turn,
                        ts,
                        input_tokens: i,
                        cache_write: cw,
                        cache_read: cr,
                        output_tokens: o,
                        duration_ms: None,
                        tool_calls: 0,
                        errors: 0,
                        user_turn: Some(if u.user_msgs > 0 { u.user_msgs } else { 1 }),
                        model: match model {
                            Some(m) if m != "<synthetic>" => pricing::normalize(m),
                            _ => String::new(),
                        },
                    };
                    let stat_idx = Some(u.turn_stats.len());
                    u.turn_stats.push(stat);

                    if let Some(stu) = umap
                        .and_then(|m| m.get("server_tool_use"))
                        .and_then(|v| v.as_object())
                    {
                        u.web_search_count += stu
                            .get("web_search_requests")
                            .map(as_int)
                            .unwrap_or(0)
                            + stu.get("web_fetch_requests").map(as_int).unwrap_or(0);
                    }

                    let bucket_key = match model {
                        Some(m) if m != "<synthetic>" => {
                            u.models.insert(m.to_string());
                            pricing::normalize(m)
                        }
                        _ => String::new(),
                    };
                    u.bucket(&bucket_key).add(i, cw, cr, o, cw1h);
                    if let Some(m) = mid {
                        if !booked.contains_key(m) {
                            booked_order.push(m.to_string());
                        }
                        booked.insert(
                            m.to_string(),
                            BookedResponse {
                                i,
                                cw,
                                cr,
                                o,
                                cw1h,
                                think,
                                bucket: bucket_key,
                                stat_idx,
                            },
                        );
                    }
                }
            } else if let Some(m) = mid {
                if let Some(rec) = booked.get_mut(m) {
                    if let Some(usage_val) = msg.get("usage") {
                        add_usage_delta(&mut u, rec, usage_val);
                    }
                }
            }

            if let Some(arr) = msg.get("content").and_then(|v| v.as_array()) {
                for item in arr {
                    let Some(imap) = item.as_object() else {
                        continue;
                    };
                    match imap.get("type").and_then(|v| v.as_str()) {
                        Some("tool_use") => {
                            let tuid = imap
                                .get("id")
                                .and_then(|v| v.as_str())
                                .filter(|s| !s.is_empty());
                            if let Some(id_s) = tuid {
                                if !seen_tool_uses.insert(("tool_use", id_s.to_string())) {
                                    continue;
                                }
                            }
                            if let Some(tool_name) = imap.get("name").and_then(|v| v.as_str()) {
                                *u.tool_calls.entry(tool_name.to_string()).or_insert(0) += 1;
                                if let Some(cid) = imap.get("id").and_then(|v| v.as_str()) {
                                    call_id_to_name.insert(cid.to_string(), tool_name.to_string());
                                }
                                let inp_val = imap
                                    .get("input")
                                    .filter(|v| v.is_object())
                                    .cloned()
                                    .unwrap_or_else(|| json!({}));
                                let fp = inp_val
                                    .get("file_path")
                                    .and_then(|v| v.as_str())
                                    .filter(|s| !s.is_empty())
                                    .or_else(|| {
                                        inp_val
                                            .get("notebook_path")
                                            .and_then(|v| v.as_str())
                                            .filter(|s| !s.is_empty())
                                    })
                                    .unwrap_or("");
                                u.tool_ops.push(ToolOp::new(current_turn, tool_name, fp));
                                record_tool_variant(&mut u, tool_name, &inp_val);
                                if let Some(last) = u.turn_stats.last_mut() {
                                    if last.turn == current_turn {
                                        last.tool_calls += 1;
                                    }
                                }
                                if let Some(acc) = loc_acc.as_mut() {
                                    if is_edit_tool(tool_name) {
                                        if let Some(cid) = tuid {
                                            pending_edits.push((
                                                cid.to_string(),
                                                tool_name.to_string(),
                                                inp_val,
                                                current_turn,
                                            ));
                                        } else {
                                            acc.on_tool_use(
                                                tool_name,
                                                &inp_val,
                                                Some(current_turn),
                                            );
                                        }
                                    } else {
                                        acc.on_tool_use(tool_name, &inp_val, Some(current_turn));
                                    }
                                }
                            }
                        }
                        Some("server_tool_use") => {
                            let stid = imap
                                .get("id")
                                .and_then(|v| v.as_str())
                                .filter(|s| !s.is_empty());
                            if let Some(id_s) = stid {
                                if !seen_tool_uses.insert(("server_tool_use", id_s.to_string())) {
                                    continue;
                                }
                            }
                            if let Some(st_name) = imap
                                .get("name")
                                .and_then(|v| v.as_str())
                                .filter(|s| !s.is_empty())
                            {
                                *u.tool_calls.entry(st_name.to_string()).or_insert(0) += 1;
                                if let Some(id_s) = stid {
                                    call_id_to_name.insert(id_s.to_string(), st_name.to_string());
                                }
                                u.tool_ops.push(ToolOp::new(current_turn, st_name, ""));
                                if let Some(last) = u.turn_stats.last_mut() {
                                    if last.turn == current_turn {
                                        last.tool_calls += 1;
                                    }
                                }
                            }
                        }
                        Some("mcp_tool_use") => {
                            let mid_tool = imap
                                .get("id")
                                .and_then(|v| v.as_str())
                                .filter(|s| !s.is_empty());
                            if let Some(id_s) = mid_tool {
                                if !seen_tool_uses.insert(("mcp_tool_use", id_s.to_string())) {
                                    continue;
                                }
                            }
                            let mc_name = mcp_block_tool_name(imap);
                            *u.tool_calls.entry(mc_name.clone()).or_insert(0) += 1;
                            if let Some(id_s) = mid_tool {
                                call_id_to_name.insert(id_s.to_string(), mc_name.clone());
                            }
                            u.tool_ops.push(ToolOp::new(current_turn, mc_name, ""));
                            if let Some(last) = u.turn_stats.last_mut() {
                                if last.turn == current_turn {
                                    last.tool_calls += 1;
                                }
                            }
                        }
                        Some("mcp_tool_result") => {
                            let tid = imap.get("tool_use_id").and_then(|v| v.as_str());
                            if let Some(t) = tid {
                                if seen_tool_results.contains(t) {
                                    continue;
                                }
                                if !t.is_empty() {
                                    seen_tool_results.insert(t.to_string());
                                }
                            }
                            if imap
                                .get("is_error")
                                .and_then(|v| v.as_bool())
                                .unwrap_or(false)
                            {
                                u.tool_errors += 1;
                                if let Some(last) = u.turn_stats.last_mut() {
                                    last.errors += 1;
                                }
                                if let Some(t) = tid {
                                    if let Some(tname) = call_id_to_name.get(t) {
                                        *u.tool_errors_by_tool.entry(tname.clone()).or_insert(0) +=
                                            1;
                                    }
                                }
                            }
                        }
                        Some("thinking") => {
                            u.thinking_count += 1;
                        }
                        _ => {}
                    }
                }
            }
        }
        true
    });

    if cancelled {
        return Err(());
    }

    if let Some(acc) = loc_acc.as_mut() {
        if let (Some(fp), Some(txt)) = (orig_fp.take(), orig_txt.take()) {
            acc.note_write_original(&fp, &txt);
        }
        for (_, ename, einp, eturn) in pending_edits {
            acc.on_tool_use(&ename, &einp, Some(eturn));
        }
        u.turn_net_locs = acc.turn_records.clone();
    }

    if reported_max > 0.0 && !reported_unknown {
        u.reported_cost_usd = Some(reported_max);
    }

    for mid in &booked_order {
        let Some(rec) = booked.get(mid) else {
            continue;
        };
        let Some(tm) = timings.get(mid) else {
            continue;
        };
        if !tm.saw_stop_reason || !tm.first_block_zero {
            continue;
        }
        let Some(start) = resolve_request_start_ms(&chain, tm.first_parent.as_deref()) else {
            continue;
        };
        let Some(end) = tm.latest_ts_ms else {
            continue;
        };
        u.add_est_gen_sample(rec.o, Some(end - start));
    }

    // A local-only session has no assistant timestamps. Only use the wall
    // clock interval when it actually encloses the recorded commands.
    if u.started_at.is_none() && u.assistant_msgs == 0 && u.user_msgs == 0 {
        if let Some((first, last)) = command_times {
            let (start, end) = session_span
                .filter(|&(start, end)| start <= first && end >= last)
                .unwrap_or((first, last));
            u.started_at = Some(start);
            u.ended_at = Some(end);
        }
    }

    if let (Some(s), Some(e)) = (u.started_at, u.ended_at) {
        if s != 0 && e != 0 {
            u.session_duration_ms = Some(e - s);
        }
    }

    let sloc = loc_acc.map(|acc| acc.finish());
    Ok((u, sloc))
}

/// Extract ordered conversation blocks from a Claude session JSONL (team server / popup schema).
pub fn read_conversation(path: &Path) -> Vec<Value> {
    let mut convo: Vec<Value> = Vec::new();
    iter_messages(path, false, |obj| {
        let Some(msg) = obj.get("message").and_then(|v| v.as_object()) else {
            return true;
        };
        let role = msg.get("role").and_then(|v| v.as_str()).unwrap_or("");
        let ts = parse_timestamp_ms(obj.get("timestamp"));
        let content = msg.get("content");

        if role == "user" {
            if let Some(ui) = classify_claude_record(&obj) {
                if ui.is_question() {
                    convo.push(json!({
                        "role": "user",
                        "type": "text",
                        "text": ui.text,
                        "ts": ts,
                    }));
                }
            }
            if let Some(arr) = content.and_then(|v| v.as_array()) {
                for item in arr {
                    let Some(imap) = item.as_object() else {
                        continue;
                    };
                    if imap.get("type").and_then(|v| v.as_str()) == Some("tool_result") {
                        convo.push(json!({
                            "role": "tool",
                            "type": "tool_result",
                            "tool_use_id": imap.get("tool_use_id").cloned().unwrap_or(Value::Null),
                            "is_error": imap.get("is_error").and_then(|v| v.as_bool()).unwrap_or(false),
                            "text": extract_text(imap.get("content")),
                            "ts": ts,
                        }));
                    }
                }
            }
        } else if role == "assistant" {
            match content {
                Some(Value::String(s)) => {
                    let txt = s.trim();
                    if !txt.is_empty() {
                        convo.push(json!({
                            "role": "assistant",
                            "type": "text",
                            "text": txt,
                            "ts": ts,
                        }));
                    }
                }
                Some(Value::Array(arr)) => {
                    for item in arr {
                        let Some(imap) = item.as_object() else {
                            continue;
                        };
                        match imap.get("type").and_then(|v| v.as_str()) {
                            Some("text") => {
                                let txt = imap
                                    .get("text")
                                    .and_then(|v| v.as_str())
                                    .unwrap_or("")
                                    .trim();
                                if !txt.is_empty() {
                                    convo.push(json!({
                                        "role": "assistant",
                                        "type": "text",
                                        "text": txt,
                                        "ts": ts,
                                    }));
                                }
                            }
                            Some("thinking") => {
                                let txt = imap
                                    .get("thinking")
                                    .and_then(|v| v.as_str())
                                    .filter(|s| !s.is_empty())
                                    .or_else(|| imap.get("text").and_then(|v| v.as_str()))
                                    .unwrap_or("")
                                    .trim();
                                if !txt.is_empty() {
                                    convo.push(json!({
                                        "role": "assistant",
                                        "type": "thinking",
                                        "text": txt,
                                        "ts": ts,
                                    }));
                                }
                            }
                            Some("tool_use") => {
                                convo.push(json!({
                                    "role": "assistant",
                                    "type": "tool_use",
                                    "name": imap.get("name").cloned().unwrap_or(Value::Null),
                                    "id": imap.get("id").cloned().unwrap_or(Value::Null),
                                    "input": imap.get("input").cloned().unwrap_or(Value::Null),
                                    "ts": ts,
                                }));
                            }
                            _ => {}
                        }
                    }
                }
                _ => {}
            }
        }
        true
    });
    convo
}

/// Extract Claude session metadata via head/tail sampling (`head_n = 60, tail_n = 30`).
pub fn read_session_meta(path: &Path) -> SessionMeta {
    cache::get_or_compute(path, "claude_meta_v4", || read_session_meta_uncached(path))
}

fn last_ai_title(lines: &[String]) -> Option<String> {
    let mut title = None;
    for line in lines {
        if !line.contains("ai-title") {
            continue;
        }
        let Ok(obj) = serde_json::from_str::<Value>(line) else {
            continue;
        };
        if obj.get("type").and_then(|v| v.as_str()) == Some("ai-title") {
            if let Some(t) = obj.get("aiTitle").and_then(|v| v.as_str()) {
                let trimmed = t.trim();
                if !trimmed.is_empty() {
                    title = Some(trimmed.to_string());
                }
            }
        }
    }
    title
}

fn read_head_tail_lines(path: &Path, head_n: usize, tail_n: usize) -> (Vec<String>, Vec<String>) {
    let Ok(meta) = fs::metadata(path) else {
        return (Vec::new(), Vec::new());
    };
    let size = meta.len();
    if size < 16_384 {
        let Ok(bytes) = fs::read(path) else {
            return (Vec::new(), Vec::new());
        };
        let text = String::from_utf8_lossy(&bytes);
        let all_lines: Vec<String> = text
            .lines()
            .map(|l| l.trim_end_matches('\r').to_string())
            .collect();
        let head = all_lines.iter().take(head_n).cloned().collect();
        let skip = all_lines.len().saturating_sub(tail_n);
        let tail = all_lines.into_iter().skip(skip).collect();
        return (head, tail);
    }

    let mut head = Vec::with_capacity(head_n);
    if let Ok(fh) = File::open(path) {
        let mut reader = BufReader::new(fh);
        let mut buf = Vec::new();
        for _ in 0..head_n {
            buf.clear();
            let Ok(n) = reader.read_until(b'\n', &mut buf) else {
                break;
            };
            if n == 0 {
                head.push(String::new());
                continue;
            }
            let s = String::from_utf8_lossy(&buf);
            head.push(s.trim_end_matches(['\n', '\r']).to_string());
        }
    }

    let seek_pos = size.saturating_sub(16_384);
    let Ok(mut fb) = File::open(path) else {
        return (head, Vec::new());
    };
    if fb.seek(SeekFrom::Start(seek_pos)).is_err() {
        return (head, Vec::new());
    }
    let mut reader = BufReader::new(fb);
    if seek_pos > 0 {
        let mut discard = Vec::new();
        let _ = reader.read_until(b'\n', &mut discard);
    }
    let mut raw = Vec::new();
    let _ = reader.read_to_end(&mut raw);
    if !raw.windows(8).any(|w| w == b"ai-title") {
        return (head, Vec::new());
    }
    let text = String::from_utf8_lossy(&raw);
    let tail_lines: Vec<String> = text
        .lines()
        .map(|l| l.trim_end_matches('\r').to_string())
        .collect();
    let skip = tail_lines.len().saturating_sub(tail_n);
    let tail = tail_lines.into_iter().skip(skip).collect();
    (head, tail)
}

pub fn read_session_meta_uncached(path: &Path) -> SessionMeta {
    let (head, tail) = read_head_tail_lines(path, 60, 30);
    let mut session_id: Option<String> = None;
    let mut cwd: Option<String> = None;
    let mut entrypoint: Option<String> = None;
    let mut cli_version: Option<String> = None;
    let mut git_branch: Option<String> = None;
    let mut reasoning_effort: Option<String> = None;
    let mut permission_mode: Option<String> = None;

    let tail_title = last_ai_title(&tail);
    let mut head_title: Option<String> = None;
    let mut fallback_title: Option<String> = None;
    let mut command_title = None;

    for (i, line) in head.iter().enumerate() {
        if session_id.is_some()
            && cwd.is_some()
            && entrypoint.is_some()
            && cli_version.is_some()
            && git_branch.is_some()
            && reasoning_effort.is_some()
            && permission_mode.is_some()
            && (fallback_title.is_some() || head_title.is_some())
        {
            if let Some(t) = last_ai_title(&head[i..]) {
                head_title = Some(t);
            }
            break;
        }
        let Ok(obj) = serde_json::from_str::<Value>(line) else {
            continue;
        };
        let Some(map) = obj.as_object() else {
            continue;
        };
        let otype = map.get("type").and_then(|v| v.as_str()).unwrap_or("");
        if NON_EVENT_TYPES.contains(&otype) {
            continue;
        }
        if otype == "ai-title" {
            if let Some(t) = map.get("aiTitle").and_then(|v| v.as_str()) {
                let trimmed = t.trim();
                if !trimmed.is_empty() {
                    head_title = Some(trimmed.to_string());
                }
            }
        }
        if session_id.is_none() {
            if let Some(sid) = map.get("sessionId").and_then(|v| v.as_str()) {
                session_id = Some(sid.to_string());
            }
        }
        if cwd.is_none() {
            if let Some(c) = map.get("cwd").and_then(|v| v.as_str()) {
                cwd = Some(c.to_string());
            }
        }
        if entrypoint.is_none() {
            if let Some(ep) = map.get("entrypoint").and_then(|v| v.as_str()) {
                entrypoint = Some(ep.to_string());
            }
        }
        if cli_version.is_none() {
            if let Some(v) = map
                .get("version")
                .and_then(|v| v.as_str())
                .filter(|s| !s.is_empty())
            {
                cli_version = Some(v.to_string());
            }
        }
        if git_branch.is_none() {
            if let Some(v) = map
                .get("gitBranch")
                .and_then(|v| v.as_str())
                .filter(|s| !s.is_empty())
            {
                git_branch = Some(v.to_string());
            }
        }
        if reasoning_effort.is_none() {
            if let Some(v) = map
                .get("effort")
                .and_then(|v| v.as_str())
                .filter(|s| !s.is_empty())
            {
                reasoning_effort = Some(v.to_string());
            }
        }
        if permission_mode.is_none() {
            if let Some(v) = map
                .get("permissionMode")
                .and_then(|v| v.as_str())
                .filter(|s| !s.is_empty())
            {
                permission_mode = Some(v.to_string());
            }
        }
        if command_title.is_none() && otype == "system" {
            command_title = local_command_name(&obj);
        }
        if fallback_title.is_none()
            && head_title.is_none()
            && otype == "user"
            && map.get("isMeta").and_then(Value::as_bool) != Some(true)
        {
            if let Some(ui) = classify_claude_record(&obj) {
                if ui.is_question() {
                    fallback_title = Some(ui.text);
                } else if ui.kind == UI_SLASH && command_title.is_none() {
                    command_title = slash_title(&ui.text);
                }
            }
        }
    }

    let title = tail_title
        .or(head_title)
        .or(fallback_title)
        .or(command_title)
        .map(|t| truncate_summary(&t, TITLE_MAX_CHARS))
        .filter(|s| !s.is_empty());

    SessionMeta {
        session_id,
        cwd,
        title,
        path: path.to_path_buf(),
        is_subagent: is_subagent(path),
        entrypoint,
        source: "claude".to_string(),
        cli_version,
        git_branch,
        reasoning_effort,
        permission_profile: permission_mode,
        ..SessionMeta::default()
    }
}

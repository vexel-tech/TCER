//! Session transcript reader tool helpers (`core/tool_summary.py` port).
//!
//! Pure functions for tool kind normalization, title extraction, preview truncation,
//! path shortening, agent display styles, and duration/token compact formatters.

use std::collections::BTreeMap;

use once_cell::sync::Lazy;
use regex::{Regex, RegexBuilder};
use serde::{Deserialize, Serialize};
use serde_json::Value;

pub const KIND_SHELL: &str = "shell";
pub const KIND_READ: &str = "read";
pub const KIND_SEARCH: &str = "search";
pub const KIND_EDIT: &str = "edit";
pub const KIND_WRITE: &str = "write";
pub const KIND_WEB: &str = "web";
pub const KIND_MCP: &str = "mcp";
pub const KIND_AGENT: &str = "agent";
pub const KIND_ASK: &str = "ask";
pub const KIND_TODO: &str = "todo";
pub const KIND_OTHER: &str = "other";

pub const TOOL_KINDS: &[&str] = &[
    KIND_SHELL,
    KIND_READ,
    KIND_SEARCH,
    KIND_EDIT,
    KIND_WRITE,
    KIND_WEB,
    KIND_MCP,
    KIND_AGENT,
    KIND_ASK,
    KIND_TODO,
    KIND_OTHER,
];

pub const ST_SUCCESS: &str = "success";
pub const ST_ERROR: &str = "error";
pub const ST_INTERRUPTED: &str = "interrupted";
pub const ST_PENDING: &str = "pending";
pub const ST_UNKNOWN: &str = "unknown";

pub const EV_ABORTED: &str = "aborted";
pub const EV_COMPACTION: &str = "compaction";
pub const EV_MODEL_CHANGE: &str = "model_change";
pub const EV_THINKING_LEVEL: &str = "thinking_level";
pub const EV_HOOK: &str = "hook";
pub const EV_PR_LINK: &str = "pr_link";
pub const EV_SLASH: &str = "slash_command";
pub const EV_INFO: &str = "info";
pub const EV_ERROR: &str = "error";
pub const EV_SUB_AGENT: &str = "sub_agent";
pub const EV_OTHER: &str = "other";

pub const PREVIEW_LINES: usize = 12;
pub const PREVIEW_CHARS: usize = 1200;
pub const INPUT_PREVIEW_CHARS: usize = 400;
pub const THINKING_PREVIEW_CHARS: usize = 400;
pub const TITLE_CHARS: usize = 200;
pub const INLINE_TEXT_MAX_CHARS: usize = 8 * 1024;
pub const EVENT_PREVIEW_CHARS: usize = 400;
pub const LEGACY_CALL_PREFIX: &str = "legacy:";

pub const PATH_KEYS: &[&str] = &[
    "file_path",
    "filePath",
    "path",
    "absolute_path",
    "file",
    "filename",
    "dir_path",
];

/// Lazy reference for loading truncated full content on demand without holding large blobs in RAM.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct ContentRef {
    pub kind: String, // "jsonl" | "jsonl_idx" | "sqlite" | "file"
    pub path: String,
    #[serde(default)]
    pub offset: u64,
    #[serde(default)]
    pub index: i64,
    #[serde(default)]
    pub pointer: String,
    #[serde(default)]
    pub source: String,
    #[serde(default)]
    pub table: String,
    #[serde(default)]
    pub row_id: String,
    #[serde(default = "default_data_col")]
    pub column: String,
}

fn default_data_col() -> String {
    "data".to_string()
}

impl ContentRef {
    pub fn jsonl(path: impl Into<String>, offset: u64, pointer: impl Into<String>) -> Self {
        Self {
            kind: "jsonl".to_string(),
            path: path.into(),
            offset,
            index: -1,
            pointer: pointer.into(),
            column: "data".to_string(),
            ..Default::default()
        }
    }

    pub fn jsonl_idx(
        source: impl Into<String>,
        path: impl Into<String>,
        index: usize,
        pointer: impl Into<String>,
    ) -> Self {
        Self {
            kind: "jsonl_idx".to_string(),
            path: path.into(),
            offset: 0,
            index: index as i64,
            pointer: pointer.into(),
            source: source.into(),
            column: "data".to_string(),
            ..Default::default()
        }
    }

    pub fn sqlite_part(
        path: impl Into<String>,
        part_id: impl Into<String>,
        pointer: impl Into<String>,
    ) -> Self {
        Self {
            kind: "sqlite".to_string(),
            path: path.into(),
            offset: 0,
            index: -1,
            pointer: pointer.into(),
            table: "part".to_string(),
            row_id: part_id.into(),
            column: "data".to_string(),
            ..Default::default()
        }
    }

    pub fn file(path: impl Into<String>) -> Self {
        Self {
            kind: "file".to_string(),
            path: path.into(),
            index: -1,
            column: "data".to_string(),
            ..Default::default()
        }
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct DiffFileEntry {
    pub path: String,
    pub op: String,
    pub added: usize,
    pub removed: usize,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct CallDiff {
    pub files: Vec<DiffFileEntry>,
    pub added: usize,
    pub removed: usize,
    pub full: Option<ContentRef>,
}

pub fn single_file_diff(path: &str, op: &str, added: usize, removed: usize) -> CallDiff {
    CallDiff {
        files: vec![DiffFileEntry {
            path: path.to_string(),
            op: op.to_string(),
            added,
            removed,
        }],
        added,
        removed,
        full: None,
    }
}

pub fn diff_summary(files: Vec<DiffFileEntry>) -> CallDiff {
    let added = files.iter().map(|f| f.added).sum();
    let removed = files.iter().map(|f| f.removed).sum();
    CallDiff {
        files,
        added,
        removed,
        full: None,
    }
}

pub fn status_cn(status: &str) -> &'static str {
    match status {
        ST_SUCCESS => "成功",
        ST_ERROR => "失败",
        ST_INTERRUPTED => "已中断",
        ST_PENDING => "进行中",
        _ => "未知",
    }
}

pub fn verb_cn(verb_key: &str) -> &str {
    match verb_key {
        "verb.run" => "运行",
        "verb.read" => "读取",
        "verb.search" => "搜索",
        "verb.edit" => "修改",
        "verb.write" => "写入",
        "verb.web" => "网页",
        "verb.mcp" => "MCP",
        "verb.agent" => "子代理",
        "verb.ask" => "提问",
        "verb.todo" => "待办",
        "verb.other" => "工具",
        "verb.output" => "工具输出",
        other => other,
    }
}

// ---------------------------------------------------------------------------
// Text & line helpers
// ---------------------------------------------------------------------------

pub fn split_lines_lf(text: &str) -> Vec<&str> {
    if text.is_empty() {
        return Vec::new();
    }
    let mut parts: Vec<&str> = text.split('\n').collect();
    if parts.last() == Some(&"") {
        parts.pop();
    }
    for p in &mut parts {
        if let Some(stripped) = p.strip_suffix('\r') {
            *p = stripped;
        }
    }
    parts
}

pub fn count_lines(text: &str) -> usize {
    if text.is_empty() {
        return 0;
    }
    let n = text.as_bytes().iter().filter(|&&b| b == b'\n').count();
    if text.ends_with('\n') { n } else { n + 1 }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct Preview {
    pub text: String,
    pub total_len: usize,
    pub line_count: usize,
    pub truncated: bool,
}

fn char_byte_offset(text: &str, max_chars: usize) -> (usize, usize) {
    let mut count = 0usize;
    let mut cut_byte = text.len();
    for (b_idx, _) in text.char_indices() {
        if count == max_chars {
            cut_byte = b_idx;
        }
        count += 1;
    }
    (count, cut_byte)
}

pub fn preview_with(text: &str, max_lines: usize, max_chars: usize) -> Preview {
    let (total_len, char_cut_byte) = char_byte_offset(text, max_chars);
    let line_count = count_lines(text);
    let mut end_byte = text.len();
    if max_lines == 0 {
        end_byte = 0;
    } else if max_lines < 1_000_000_000 {
        let mut seen_nl = 0usize;
        for (idx, b) in text.bytes().enumerate() {
            if b == b'\n' {
                seen_nl += 1;
                if seen_nl == max_lines {
                    end_byte = idx;
                    break;
                }
            }
        }
    }
    if char_cut_byte < end_byte {
        end_byte = char_cut_byte;
    }
    let truncated = if end_byte < text.len() {
        !text[end_byte..].trim_end_matches(['\r', '\n']).is_empty()
    } else {
        false
    };
    let kept = text[..end_byte]
        .trim_end_matches(['\r', '\n'])
        .to_string();
    Preview {
        text: kept,
        total_len,
        line_count,
        truncated,
    }
}

pub fn preview(text: &str) -> Preview {
    preview_with(text, PREVIEW_LINES, PREVIEW_CHARS)
}

pub fn preview_chars(text: &str, max_chars: usize) -> Preview {
    preview_with(text, 1_000_000_000, max_chars)
}

pub fn one_line_title(text: &str) -> String {
    let trimmed = text.trim();
    let lines = split_lines_lf(trimmed);
    let first = lines.first().copied().unwrap_or("").trim_end();
    let more = lines.iter().skip(1).any(|ln| !ln.trim().is_empty());
    let first_chars = first.chars().count();
    let mut title: String = first.chars().take(TITLE_CHARS).collect();
    if more || first_chars > TITLE_CHARS {
        title.push('…');
    }
    title
}

pub fn line_change_counts(old: &str, new: &str) -> (usize, usize) {
    let a = split_lines_lf(old);
    let b = split_lines_lf(new);
    let mut prefix = 0usize;
    for (x, y) in a.iter().zip(b.iter()) {
        if x != y {
            break;
        }
        prefix += 1;
    }
    let ra = &a[prefix..];
    let rb = &b[prefix..];
    let mut suffix = 0usize;
    for (x, y) in ra.iter().rev().zip(rb.iter().rev()) {
        if x != y {
            break;
        }
        suffix += 1;
    }
    (
        b.len().saturating_sub(prefix + suffix),
        a.len().saturating_sub(prefix + suffix),
    )
}

pub fn count_diff_lines(diff: &str) -> (usize, usize) {
    let mut added = 0usize;
    let mut removed = 0usize;
    for line in split_lines_lf(diff) {
        if line.starts_with("+++") || line.starts_with("---") {
            continue;
        }
        if line.starts_with('+') {
            added += 1;
        } else if line.starts_with('-') {
            removed += 1;
        }
    }
    (added, removed)
}

pub fn split_mcp_name(raw_name: &str) -> Option<(String, String)> {
    let rest = raw_name.strip_prefix("mcp__")?;
    let (server, tool) = rest.split_once("__")?;
    if server.is_empty() || tool.is_empty() {
        return None;
    }
    Some((server.to_string(), tool.to_string()))
}

pub fn refine_shell_kind(command: &str) -> &'static str {
    let first = command.split_whitespace().next().unwrap_or("");
    let prog = first.rsplit('/').next().unwrap_or(first);
    if matches!(prog, "rg" | "grep" | "fd" | "find" | "ls") {
        KIND_SEARCH
    } else {
        KIND_SHELL
    }
}

// ---------------------------------------------------------------------------
// Tool kind normalization & title extraction
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NormalizedTool {
    pub kind: String,
    pub server: Option<String>,
}

fn claude_kind(raw_name: &str) -> &'static str {
    match raw_name {
        "Bash" => KIND_SHELL,
        "Read" => KIND_READ,
        "Grep" | "Glob" | "ToolSearch" | "ListAgents" => KIND_SEARCH,
        "Edit" | "MultiEdit" | "NotebookEdit" => KIND_EDIT,
        "Write" => KIND_WRITE,
        "WebFetch" | "WebSearch" => KIND_WEB,
        "Agent" | "Task" | "SendMessage" | "TaskStop" => KIND_AGENT,
        "AskUserQuestion" => KIND_ASK,
        "TodoWrite" => KIND_TODO,
        _ => KIND_OTHER,
    }
}

fn codex_kind(raw_name: &str) -> Option<&'static str> {
    Some(match raw_name {
        "exec" | "exec_command" | "shell" | "local_shell" | "write_stdin" | "CommandExecution" => {
            KIND_SHELL
        }
        "read_file" => KIND_READ,
        "apply_patch" | "FileChange" => KIND_EDIT,
        "write_file" => KIND_WRITE,
        "web_search" | "web_search_call" | "open_page" | "WebSearch" => KIND_WEB,
        "McpToolCall" => KIND_MCP,
        "spawn_agent" | "send_message" | "agent_message" | "SubAgentActivity" | "create_thread" => {
            KIND_AGENT
        }
        "request_user_input_async" => KIND_ASK,
        "update_plan" => KIND_TODO,
        _ => return None,
    })
}

fn gemini_kind(raw_name: &str) -> Option<&'static str> {
    Some(match raw_name {
        "run_shell_command" => KIND_SHELL,
        "read_file" | "read_many_files" => KIND_READ,
        "grep_search" | "glob" | "list_directory" | "search_file_content" => KIND_SEARCH,
        "replace" | "edit" => KIND_EDIT,
        "write_file" => KIND_WRITE,
        "web_fetch" | "google_web_search" => KIND_WEB,
        "ask_user" => KIND_ASK,
        "write_todos" => KIND_TODO,
        _ => return None,
    })
}

fn opencode_kind(raw_name: &str) -> Option<&'static str> {
    Some(match raw_name {
        "bash" => KIND_SHELL,
        "read" => KIND_READ,
        "grep" | "glob" | "list" | "ast_grep_search" | "codesearch" => KIND_SEARCH,
        "edit" | "patch" => KIND_EDIT,
        "write" => KIND_WRITE,
        "webfetch" | "websearch" => KIND_WEB,
        "task" | "background_output" | "background_cancel" => KIND_AGENT,
        "question" => KIND_ASK,
        "todowrite" | "todoread" => KIND_TODO,
        "invalid" => KIND_OTHER,
        _ => return None,
    })
}

fn pi_kind(raw_name: &str) -> &'static str {
    match raw_name {
        "bash" | "bashExecution" => KIND_SHELL,
        "read" => KIND_READ,
        "grep" | "find" | "ls" => KIND_SEARCH,
        "edit" => KIND_EDIT,
        "write" => KIND_WRITE,
        "fetch" => KIND_WEB,
        _ => KIND_OTHER,
    }
}

fn generic_kind(raw_name: &str) -> &'static str {
    let name = raw_name.to_lowercase();
    if name.starts_with("web") {
        KIND_WEB
    } else if ["shell", "bash", "exec", "terminal"]
        .iter()
        .any(|k| name.contains(k))
    {
        KIND_SHELL
    } else if name.starts_with("read") {
        KIND_READ
    } else if ["grep", "glob", "search"].iter().any(|k| name.contains(k)) {
        KIND_SEARCH
    } else if ["edit", "patch"].iter().any(|k| name.contains(k)) {
        KIND_EDIT
    } else if name.starts_with("write") {
        KIND_WRITE
    } else {
        KIND_OTHER
    }
}

pub fn normalize_tool(source: &str, raw_name: &str, namespace: Option<&str>) -> NormalizedTool {
    if let Some(ns) = namespace.and_then(|s| s.strip_prefix("mcp__")) {
        return NormalizedTool {
            kind: KIND_MCP.to_string(),
            server: Some(ns.trim_end_matches('_').to_string()),
        };
    }
    if let Some((srv, _)) = split_mcp_name(raw_name) {
        return NormalizedTool {
            kind: KIND_MCP.to_string(),
            server: Some(srv),
        };
    }
    match source {
        "claude" => NormalizedTool {
            kind: claude_kind(raw_name).to_string(),
            server: None,
        },
        "codex" => {
            let k = codex_kind(raw_name).unwrap_or_else(|| {
                if raw_name.starts_with("web.") {
                    KIND_WEB
                } else {
                    KIND_OTHER
                }
            });
            NormalizedTool {
                kind: k.to_string(),
                server: None,
            }
        }
        "gemini" => {
            if let Some(k) = gemini_kind(raw_name) {
                NormalizedTool {
                    kind: k.to_string(),
                    server: None,
                }
            } else if let Some((srv, _)) = raw_name.split_once('/') {
                NormalizedTool {
                    kind: KIND_MCP.to_string(),
                    server: Some(srv.to_string()),
                }
            } else {
                NormalizedTool {
                    kind: KIND_OTHER.to_string(),
                    server: None,
                }
            }
        }
        "opencode" => {
            if let Some(k) = opencode_kind(raw_name) {
                NormalizedTool {
                    kind: k.to_string(),
                    server: None,
                }
            } else if let Some((srv, _)) = raw_name.split_once('_') {
                NormalizedTool {
                    kind: KIND_MCP.to_string(),
                    server: Some(srv.to_string()),
                }
            } else {
                NormalizedTool {
                    kind: KIND_OTHER.to_string(),
                    server: None,
                }
            }
        }
        "pi" => NormalizedTool {
            kind: pi_kind(raw_name).to_string(),
            server: None,
        },
        _ => NormalizedTool {
            kind: generic_kind(raw_name).to_string(),
            server: None,
        },
    }
}

pub fn title_read(path: &str, offset: Option<u64>, limit: Option<u64>) -> (String, Option<String>) {
    let detail = match (offset, limit) {
        (Some(off), Some(lim)) if lim > 0 => Some(format!(":{off}-{}", off + lim - 1)),
        (Some(off), None) => Some(format!(":{off}")),
        (None, Some(lim)) if lim > 0 => Some(format!(":1-{lim}")),
        _ => None,
    };
    (one_line_title(path), detail)
}

pub fn title_search(pattern: &str, path: Option<&str>) -> String {
    match path.filter(|s| !s.is_empty()) {
        Some(p) => one_line_title(&format!("{pattern} in {p}")),
        None => one_line_title(pattern),
    }
}

pub fn title_web(items: &[String]) -> String {
    one_line_title(&items.join(", "))
}

pub fn title_mcp(server: &str, tool: &str) -> String {
    one_line_title(&format!("{server}.{tool}"))
}

pub fn title_todo(count: usize) -> String {
    format!("{count} 项")
}

pub fn first_string_field(inp: Option<&Value>) -> Option<String> {
    let obj = inp?.as_object()?;
    for v in obj.values() {
        if let Some(s) = v.as_str() {
            if !s.trim().is_empty() {
                return Some(one_line_title(s));
            }
        }
    }
    None
}

pub fn str_field<'a>(inp: Option<&'a Value>, keys: &[&str]) -> Option<&'a str> {
    let obj = inp?.as_object()?;
    for &k in keys {
        if let Some(s) = obj.get(k).and_then(|v| v.as_str()) {
            if !s.trim().is_empty() {
                return Some(s);
            }
        }
    }
    None
}

pub fn str_allow_empty<'a>(inp: Option<&'a Value>, keys: &[&str]) -> Option<&'a str> {
    let obj = inp?.as_object()?;
    for &k in keys {
        if let Some(s) = obj.get(k).and_then(|v| v.as_str()) {
            return Some(s);
        }
    }
    None
}

pub fn u64_field(inp: Option<&Value>, keys: &[&str]) -> Option<u64> {
    let obj = inp?.as_object()?;
    for &k in keys {
        let Some(v) = obj.get(k) else {
            continue;
        };
        if v.is_boolean() {
            continue;
        }
        if let Some(n) = v.as_u64() {
            return Some(n);
        }
        if let Some(i) = v.as_i64().filter(|&x| x >= 0) {
            return Some(i as u64);
        }
        if let Some(f) = v.as_f64().filter(|&x| x >= 0.0) {
            return Some(f as u64);
        }
        if let Some(s) = v.as_str() {
            if let Ok(n) = s.trim().parse::<u64>() {
                return Some(n);
            }
        }
    }
    None
}

pub fn title_from_input(
    kind: &str,
    raw_name: &str,
    server: Option<&str>,
    inp: Option<&Value>,
) -> (String, Option<String>) {
    let detail_of = |keys: &[&str]| -> Option<String> { str_field(inp, keys).map(one_line_title) };

    match kind {
        KIND_SHELL => {
            let cmd = str_field(inp, &["command", "cmd", "script"]);
            (
                cmd.map(one_line_title).unwrap_or_default(),
                detail_of(&["description"]),
            )
        }
        KIND_READ => {
            if let Some(path) = str_field(inp, PATH_KEYS) {
                return title_read(
                    path,
                    u64_field(inp, &["offset", "start_line"]),
                    u64_field(inp, &["limit"]),
                );
            }
            let items: Vec<String> = inp
                .and_then(|v| v.get("paths"))
                .and_then(|v| v.as_array())
                .map(|arr| {
                    arr.iter()
                        .filter_map(|x| x.as_str().map(str::to_string))
                        .collect()
                })
                .unwrap_or_default();
            (title_web(&items), None)
        }
        KIND_SEARCH => {
            let path = str_field(inp, &["path", "dir_path", "directory", "cwd"]);
            if let Some(pat) = str_field(inp, &["pattern", "query", "regex", "glob", "include"]) {
                (title_search(pat, path), None)
            } else {
                (path.map(one_line_title).unwrap_or_default(), None)
            }
        }
        KIND_EDIT | KIND_WRITE => {
            let path = str_field(inp, PATH_KEYS);
            (path.map(one_line_title).unwrap_or_default(), None)
        }
        KIND_WEB => {
            let mut items: Vec<String> = Vec::new();
            if let Some(obj) = inp.and_then(|v| v.as_object()) {
                for key in ["urls", "queries"] {
                    if let Some(arr) = obj.get(key).and_then(|v| v.as_array()) {
                        for x in arr {
                            if let Some(s) = x.as_str() {
                                items.push(s.to_string());
                            }
                        }
                    }
                }
            }
            if items.is_empty() {
                if let Some(one) = str_field(inp, &["url", "query", "prompt"]) {
                    items.push(one.to_string());
                }
            }
            (title_web(&items), None)
        }
        KIND_MCP => {
            let srv = server.unwrap_or("");
            let tool = if let Some((_, t)) = split_mcp_name(raw_name) {
                t
            } else if !srv.is_empty() && raw_name.starts_with(srv) {
                let stripped = raw_name[srv.len()..].trim_start_matches(['_', '/', '.']);
                if stripped.is_empty() {
                    raw_name.to_string()
                } else {
                    stripped.to_string()
                }
            } else {
                raw_name.to_string()
            };
            (title_mcp(srv, &tool), first_string_field(inp))
        }
        KIND_AGENT => {
            let v = str_field(inp, &["description", "task_name", "prompt", "message"]);
            (
                v.map(one_line_title).unwrap_or_default(),
                detail_of(&["subagent_type", "agent", "model"]),
            )
        }
        KIND_ASK => {
            let mut question: Option<&str> = None;
            if let Some(qs) = inp
                .and_then(|v| v.get("questions"))
                .and_then(|v| v.as_array())
                .and_then(|a| a.first())
            {
                if let Some(s) = qs.as_str() {
                    question = Some(s);
                } else if let Some(s) = qs.get("question").and_then(|v| v.as_str()) {
                    question = Some(s);
                }
            }
            if question.is_none() {
                question = str_field(inp, &["question", "prompt"]);
            }
            (question.map(one_line_title).unwrap_or_default(), None)
        }
        KIND_TODO => {
            let title = inp
                .and_then(|v| v.get("todos"))
                .and_then(|v| v.as_array())
                .map(|a| title_todo(a.len()))
                .unwrap_or_default();
            (title, None)
        }
        _ => (one_line_title(raw_name), first_string_field(inp)),
    }
}

pub fn claude_tool_title(
    raw_name: &str,
    kind: &str,
    server: Option<&str>,
    inp: Option<&Value>,
) -> (String, String, Option<String>) {
    let s = |key: &str| -> Option<&str> { str_field(inp, &[key]) };
    if kind == KIND_MCP {
        let (srv, tool) = split_mcp_name(raw_name)
            .unwrap_or_else(|| (server.unwrap_or("").to_string(), raw_name.to_string()));
        return (
            kind.to_string(),
            title_mcp(&srv, &tool),
            first_string_field(inp),
        );
    }
    match raw_name {
        "Bash" => {
            let cmd = s("command").unwrap_or("");
            let d = s("description").map(one_line_title);
            (
                refine_shell_kind(cmd).to_string(),
                one_line_title(cmd),
                d,
            )
        }
        "Read" => {
            let (title, detail) = title_read(
                s("file_path").unwrap_or(""),
                u64_field(inp, &["offset"]),
                u64_field(inp, &["limit"]),
            );
            (kind.to_string(), title, detail)
        }
        "Grep" => (
            kind.to_string(),
            title_search(s("pattern").unwrap_or(""), s("path").or_else(|| s("glob"))),
            s("output_mode").map(str::to_string),
        ),
        "Glob" => (
            kind.to_string(),
            title_search(s("pattern").unwrap_or(""), s("path")),
            None,
        ),
        "ToolSearch" => (
            kind.to_string(),
            title_search(s("query").unwrap_or(""), None),
            None,
        ),
        "Edit" | "MultiEdit" | "Write" => (
            kind.to_string(),
            one_line_title(s("file_path").unwrap_or("")),
            None,
        ),
        "NotebookEdit" => (
            kind.to_string(),
            one_line_title(s("notebook_path").unwrap_or("")),
            None,
        ),
        "WebFetch" => (
            kind.to_string(),
            title_web(&[s("url").unwrap_or("").to_string()]),
            None,
        ),
        "WebSearch" => (
            kind.to_string(),
            title_web(&[s("query").unwrap_or("").to_string()]),
            None,
        ),
        "Agent" | "Task" => (
            kind.to_string(),
            one_line_title(s("description").or_else(|| s("prompt")).unwrap_or("")),
            s("model").map(str::to_string),
        ),
        "AskUserQuestion" => {
            let q = inp
                .and_then(|v| v.get("questions"))
                .and_then(|v| v.as_array())
                .and_then(|a| a.first())
                .and_then(|o| o.get("question"))
                .and_then(|v| v.as_str())
                .unwrap_or("");
            (kind.to_string(), one_line_title(q), None)
        }
        "TodoWrite" => {
            let n = inp
                .and_then(|v| v.get("todos"))
                .and_then(|v| v.as_array())
                .map(|a| a.len())
                .unwrap_or(0);
            (kind.to_string(), title_todo(n), None)
        }
        _ if kind == KIND_AGENT => (
            kind.to_string(),
            first_string_field(inp).unwrap_or_else(|| one_line_title(raw_name)),
            None,
        ),
        _ => (
            kind.to_string(),
            one_line_title(raw_name),
            first_string_field(inp),
        ),
    }
}

pub fn diff_from_input(kind: &str, inp: Option<&Value>) -> Option<CallDiff> {
    let v = inp?;
    if !v.is_object() {
        return None;
    }
    let path = str_field(inp, PATH_KEYS)?;
    let pair = |item: &Value| -> Option<(usize, usize)> {
        if !item.is_object() {
            return None;
        }
        let old = str_allow_empty(Some(item), &["old_string", "oldString", "old_str", "oldText"])?;
        let new = str_allow_empty(Some(item), &["new_string", "newString", "new_str", "newText"])?;
        Some((count_lines(new), count_lines(old)))
    };

    if kind == KIND_EDIT {
        let (a, r) = if let Some(edits) = v.get("edits").and_then(|x| x.as_array()) {
            let mut sum_a = 0usize;
            let mut sum_r = 0usize;
            for e in edits {
                if let Some((ea, er)) = pair(e) {
                    sum_a += ea;
                    sum_r += er;
                }
            }
            (sum_a, sum_r)
        } else {
            pair(v)?
        };
        return Some(single_file_diff(path, "update", a, r));
    }
    if kind == KIND_WRITE {
        let content = str_allow_empty(inp, &["content", "contents", "text"])?;
        return Some(single_file_diff(path, "add", count_lines(content), 0));
    }
    None
}

pub fn parse_exit_code(text: &str) -> Option<i64> {
    let s = text.trim_start();
    let first = s.split('\n').next().unwrap_or("").trim_end_matches('\r');
    let rest = first.strip_prefix("Error: ").unwrap_or(first);
    let code_str = rest.strip_prefix("Exit code ")?;
    code_str.trim().parse::<i64>().ok()
}

// ---------------------------------------------------------------------------
// Agent Styles
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AgentStyle {
    pub id: String,
    pub assistant_glyph: String,
    pub user_glyph: String,
    pub step_glyphs: BTreeMap<String, String>,
    pub result_frame: String,
    pub result_connector: String,
    pub thinking_glyph: String,
    pub thinking_label: String,
    pub title_format: String,
    pub verbs: BTreeMap<String, String>,
    pub merge_read_search_runs: bool,
    pub merge_mcp_same_server_runs: bool,
    pub show_diff_counts: bool,
    pub show_step_cost: bool,
    pub show_exit_code: String,
    pub mono_titles: bool,
}

fn glyphs(s: &str, e: &str, p: &str, i: &str) -> BTreeMap<String, String> {
    BTreeMap::from([
        (ST_SUCCESS.to_string(), s.to_string()),
        (ST_ERROR.to_string(), e.to_string()),
        (ST_PENDING.to_string(), p.to_string()),
        (ST_INTERRUPTED.to_string(), i.to_string()),
    ])
}

pub fn source_style_id(source_or_style: &str) -> &'static str {
    match source_or_style.to_lowercase().as_str() {
        "claude" => "claude",
        "codex" => "codex",
        "opencode" => "opencode",
        "pi" | "omp" => "pi",
        "gemini" => "gemini",
        _ => "generic",
    }
}

pub fn get_style(source_or_style: &str) -> AgentStyle {
    match source_style_id(source_or_style) {
        "claude" => AgentStyle {
            id: "claude".into(),
            assistant_glyph: "⏺".into(),
            user_glyph: ">".into(),
            step_glyphs: glyphs("⏺", "⏺", "⏺", "⏺"),
            result_frame: "tree".into(),
            result_connector: "⎿".into(),
            thinking_glyph: "✻".into(),
            thinking_label: "思考中…".into(),
            title_format: "call".into(),
            verbs: BTreeMap::new(),
            merge_read_search_runs: false,
            merge_mcp_same_server_runs: true,
            show_diff_counts: true,
            show_step_cost: false,
            show_exit_code: "nonzero".into(),
            mono_titles: true,
        },
        "codex" => AgentStyle {
            id: "codex".into(),
            assistant_glyph: "•".into(),
            user_glyph: "›".into(),
            step_glyphs: glyphs("•", "•", "•", "•"),
            result_frame: "tree".into(),
            result_connector: "└".into(),
            thinking_glyph: "•".into(),
            thinking_label: "推理".into(),
            title_format: "verb".into(),
            verbs: BTreeMap::from([
                (KIND_SHELL.into(), "Ran".into()),
                (KIND_READ.into(), "Read".into()),
                (KIND_SEARCH.into(), "Search".into()),
                (KIND_EDIT.into(), "Edited".into()),
                (KIND_WRITE.into(), "Added".into()),
                (KIND_WEB.into(), "Searched".into()),
                (KIND_MCP.into(), "Called".into()),
                (KIND_AGENT.into(), "Spawned agent".into()),
                (KIND_ASK.into(), "Asked".into()),
                (KIND_TODO.into(), "Updated plan".into()),
            ]),
            merge_read_search_runs: true,
            merge_mcp_same_server_runs: false,
            show_diff_counts: true,
            show_step_cost: false,
            show_exit_code: "nonzero".into(),
            mono_titles: false,
        },
        "gemini" => AgentStyle {
            id: "gemini".into(),
            assistant_glyph: "✦".into(),
            user_glyph: ">".into(),
            step_glyphs: glyphs("✓", "x", "o", "-"),
            result_frame: "box".into(),
            result_connector: String::new(),
            thinking_glyph: "✦".into(),
            thinking_label: "想法".into(),
            title_format: "verb".into(),
            verbs: BTreeMap::from([
                (KIND_SHELL.into(), "Shell".into()),
                (KIND_READ.into(), "ReadFile".into()),
                (KIND_SEARCH.into(), "Search".into()),
                (KIND_EDIT.into(), "Edit".into()),
                (KIND_WRITE.into(), "WriteFile".into()),
                (KIND_WEB.into(), "WebFetch".into()),
                (KIND_MCP.into(), "MCP".into()),
                (KIND_AGENT.into(), "Agent".into()),
                (KIND_ASK.into(), "Ask".into()),
                (KIND_TODO.into(), "Todos".into()),
            ]),
            merge_read_search_runs: false,
            merge_mcp_same_server_runs: false,
            show_diff_counts: true,
            show_step_cost: false,
            show_exit_code: "nonzero".into(),
            mono_titles: true,
        },
        "opencode" => AgentStyle {
            id: "opencode".into(),
            assistant_glyph: String::new(),
            user_glyph: String::new(),
            step_glyphs: glyphs("✓", "✗", "~", "✗"),
            result_frame: "tree".into(),
            result_connector: "│".into(),
            thinking_glyph: String::new(),
            thinking_label: "Thought".into(),
            title_format: "icon".into(),
            verbs: BTreeMap::from([
                (KIND_SHELL.into(), String::new()),
                (KIND_READ.into(), "Read".into()),
                (KIND_SEARCH.into(), "Grep".into()),
                (KIND_EDIT.into(), "Edit".into()),
                (KIND_WRITE.into(), "Wrote".into()),
                (KIND_WEB.into(), "WebFetch".into()),
                (KIND_AGENT.into(), "Task".into()),
                (KIND_ASK.into(), "Asked".into()),
                (KIND_TODO.into(), "Todos".into()),
            ]),
            merge_read_search_runs: false,
            merge_mcp_same_server_runs: false,
            show_diff_counts: true,
            show_step_cost: true,
            show_exit_code: "nonzero".into(),
            mono_titles: true,
        },
        "pi" => AgentStyle {
            id: "pi".into(),
            assistant_glyph: String::new(),
            user_glyph: String::new(),
            step_glyphs: glyphs("●", "●", "●", "●"),
            result_frame: "none".into(),
            result_connector: String::new(),
            thinking_glyph: String::new(),
            thinking_label: "Thinking…".into(),
            title_format: "verb".into(),
            verbs: BTreeMap::from([
                (KIND_SHELL.into(), "bash".into()),
                (KIND_READ.into(), "read".into()),
                (KIND_SEARCH.into(), "grep".into()),
                (KIND_EDIT.into(), "edit".into()),
                (KIND_WRITE.into(), "write".into()),
                (KIND_WEB.into(), "fetch".into()),
            ]),
            merge_read_search_runs: false,
            merge_mcp_same_server_runs: false,
            show_diff_counts: true,
            show_step_cost: false,
            show_exit_code: "nonzero".into(),
            mono_titles: true,
        },
        _ => AgentStyle {
            id: "generic".into(),
            assistant_glyph: "•".into(),
            user_glyph: String::new(),
            step_glyphs: glyphs("•", "•", "•", "•"),
            result_frame: "tree".into(),
            result_connector: "└".into(),
            thinking_glyph: "•".into(),
            thinking_label: "思考".into(),
            title_format: "verb".into(),
            verbs: BTreeMap::from([
                (KIND_SHELL.into(), "verb.run".into()),
                (KIND_READ.into(), "verb.read".into()),
                (KIND_SEARCH.into(), "verb.search".into()),
                (KIND_EDIT.into(), "verb.edit".into()),
                (KIND_WRITE.into(), "verb.write".into()),
                (KIND_WEB.into(), "verb.web".into()),
                (KIND_MCP.into(), "verb.mcp".into()),
                (KIND_AGENT.into(), "verb.agent".into()),
                (KIND_ASK.into(), "verb.ask".into()),
                (KIND_TODO.into(), "verb.todo".into()),
                (KIND_OTHER.into(), "verb.other".into()),
            ]),
            merge_read_search_runs: false,
            merge_mcp_same_server_runs: false,
            show_diff_counts: true,
            show_step_cost: false,
            show_exit_code: "nonzero".into(),
            mono_titles: true,
        },
    }
}

pub fn is_failure_status(status: &str) -> bool {
    matches!(status, ST_ERROR | ST_INTERRUPTED)
}

pub fn status_glyph<'a>(status: &str, style: &'a AgentStyle) -> &'a str {
    let key = if status == ST_UNKNOWN {
        ST_SUCCESS
    } else {
        status
    };
    style
        .step_glyphs
        .get(key)
        .map(String::as_str)
        .unwrap_or("•")
}

pub fn status_tone(status: &str) -> &'static str {
    match status {
        ST_SUCCESS => "success",
        ST_ERROR => "danger",
        ST_INTERRUPTED => "warning",
        ST_PENDING => "muted",
        _ => "neutral",
    }
}

// ---------------------------------------------------------------------------
// Duration, token, and path formatters
// ---------------------------------------------------------------------------

fn trim_num(x: f64, digits: usize) -> String {
    let s = format!("{x:.digits$}");
    if s.contains('.') {
        s.trim_end_matches('0').trim_end_matches('.').to_string()
    } else {
        s
    }
}

pub fn format_duration(ms: f64) -> String {
    if ms < 1000.0 {
        return format!("{}ms", ms.round() as i64);
    }
    let seconds = ms / 1000.0;
    if seconds < 10.0 {
        return format!("{}s", trim_num(seconds, 1));
    }
    let total = (seconds + 0.5).floor() as i64;
    if total < 60 {
        return format!("{total}s");
    }
    if total < 3600 {
        let m = total / 60;
        let s = total % 60;
        return if s > 0 {
            format!("{m}m{s}s")
        } else {
            format!("{m}m")
        };
    }
    let h = total / 3600;
    let m = (total % 3600) / 60;
    if m > 0 {
        format!("{h}h{m}m")
    } else {
        format!("{h}h")
    }
}

pub fn format_tokens(tokens: f64) -> String {
    if tokens < 1000.0 {
        return format!("{}", tokens as i64);
    }
    if tokens < 1_000_000.0 {
        return format!("{}k", trim_num(tokens / 1000.0, 1));
    }
    format!("{}M", trim_num(tokens / 1_000_000.0, 1))
}

static HOME_RE: Lazy<Regex> = Lazy::new(|| {
    // Capture trailing `/` or `\` instead of lookahead, then re-emit it in replacement.
    Regex::new(r#"(^|[\s"'(])(?:/(?:Users|home)/[^/\s"']+|[A-Za-z]:[\\/]Users[\\/][^\\/\s"']+)([\\/])"#)
        .expect("valid home regex")
});

fn root_pattern(root: &str) -> String {
    let mut out = String::new();
    for ch in root.chars() {
        if ch == '/' || ch == '\\' {
            out.push_str(r"[\\/]");
        } else {
            out.push_str(&regex::escape(&ch.to_string()));
        }
    }
    out
}

pub fn shorten_path(text: &str, project_dir: Option<&str>) -> String {
    let mut result = text.to_string();
    let root = project_dir.unwrap_or("").trim_end_matches(['/', '\\']);
    if !root.is_empty() {
        let pat = root_pattern(root);
        let ci = root.as_bytes().get(1) == Some(&b':') || root.contains('\\');
        if let Ok(re_sub) = RegexBuilder::new(&format!(r"{pat}[\\/]"))
            .case_insensitive(ci)
            .build()
        {
            result = re_sub.replace_all(&result, "").into_owned();
        }
        // Replace standalone root occurrences not followed by `[\w.-]`
        if let Ok(re_exact) = RegexBuilder::new(&pat).case_insensitive(ci).build() {
            let mut rebuilt = String::with_capacity(result.len());
            let mut last = 0usize;
            for m in re_exact.find_iter(&result) {
                rebuilt.push_str(&result[last..m.start()]);
                let next_ch = result[m.end()..].chars().next();
                let is_wordish = next_ch
                    .map(|c| c.is_alphanumeric() || matches!(c, '_' | '.' | '-'))
                    .unwrap_or(false);
                if is_wordish {
                    rebuilt.push_str(m.as_str());
                } else {
                    rebuilt.push('.');
                }
                last = m.end();
            }
            rebuilt.push_str(&result[last..]);
            result = rebuilt;
        }
    }
    HOME_RE.replace_all(&result, "${1}~${2}").into_owned()
}

pub fn dumps_compact(v: &Value) -> String {
    serde_json::to_string(v).unwrap_or_default()
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct StepTitle {
    pub icon: String,
    pub verb: String,
    pub target: String,
    pub detail: Option<String>,
    pub text: String,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct MergedTitle {
    pub icon: String,
    pub verb: String,
    pub target: String,
    pub detail: Option<String>,
    pub text: String,
    pub count: usize,
    pub reads: usize,
    pub searches: usize,
    pub subtitle: String,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct StepDiffCounts {
    pub added: usize,
    pub removed: usize,
    pub files: usize,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct StepMeta {
    pub status: String,
    pub glyph: String,
    pub tone: String,
    pub exit_code: Option<i64>,
    pub duration_ms: Option<i64>,
    pub line_count: Option<usize>,
    pub diff: Option<StepDiffCounts>,
    pub tokens: Option<i64>,
    pub cost_usd: Option<f64>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct EventDisplay {
    pub label: String,
    pub detail: Option<String>,
    pub tone: String,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct TurnSummary {
    pub step_count: usize,
    pub command_count: usize,
    pub files_changed: usize,
    pub error_count: usize,
    pub thinking_count: usize,
    pub duration_ms: Option<i64>,
    pub kind_counts: BTreeMap<String, usize>,
    pub tokens: Option<i64>,
    pub cost_usd: Option<f64>,
}

pub fn format_step_meta_text(meta: &StepMeta) -> String {
    let mut parts: Vec<String> = Vec::new();
    if is_failure_status(&meta.status) {
        parts.push(status_cn(&meta.status).to_string());
    }
    if let Some(code) = meta.exit_code {
        parts.push(format!("exit {code}"));
    }
    if let Some(ref d) = meta.diff {
        parts.push(format!("+{} −{}", d.added, d.removed));
    }
    if let Some(dur) = meta.duration_ms.filter(|&d| d > 0) {
        parts.push(format_duration(dur as f64));
    }
    if let Some(tok) = meta.tokens {
        parts.push(format!("{} tok", format_tokens(tok as f64)));
    }
    if let Some(cost) = meta.cost_usd {
        parts.push(format!("${cost:.4}"));
    }
    parts.join(" · ")
}

pub fn format_turn_summary(
    summary: &TurnSummary,
    hidden_failures: usize,
    no_final: bool,
    aborted: bool,
    steps_override: Option<usize>,
) -> String {
    let n_steps = steps_override.unwrap_or(summary.step_count);
    let mut parts = vec![format!("执行过程 · {n_steps} 步")];
    if summary.command_count > 0 {
        parts.push(format!("{} 个命令", summary.command_count));
    }
    if summary.files_changed > 0 {
        parts.push(format!("改了 {} 个文件", summary.files_changed));
    }
    if summary.error_count > 0 {
        parts.push(format!("{} 个失败", summary.error_count));
    }
    if let Some(dur) = summary.duration_ms.filter(|&d| d > 0) {
        parts.push(format!("耗时 {}", format_duration(dur as f64)));
    }
    if let Some(tok) = summary.tokens.filter(|&t| t > 0) {
        parts.push(format!("{} tok", format_tokens(tok as f64)));
    }
    if let Some(cost) = summary.cost_usd.filter(|&c| c > 0.0) {
        parts.push(format!("${cost:.4}"));
    }
    if hidden_failures > 0 {
        parts.push(format!("还有 {hidden_failures} 个失败"));
    }
    if no_final && !aborted {
        parts.push("这一轮没有最终回复".to_string());
    }
    parts.join(" · ")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_shorten_path_and_preview() {
        assert_eq!(
            shorten_path("/workspace/TCER/src/lib.rs", Some("/workspace/TCER")),
            "src/lib.rs"
        );
        assert_eq!(
            shorten_path("/workspace/TCER", Some("/workspace/TCER")),
            "."
        );
        assert_eq!(
            shorten_path("/home/alice/notes/todo.md", None),
            "~/notes/todo.md"
        );
        let p = preview_with("l1\nl2\nl3\n", 2, 100);
        assert_eq!(p.text, "l1\nl2");
        assert!(p.truncated);
        assert_eq!(p.line_count, 3);
    }
}

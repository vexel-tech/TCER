//! S1 Corpus ingestion layer (`concepts/ingest.py`).
//!
//! Splits uploaded `conversation` blocks into speaker-stratified `Item`s (`user`,
//! `assistant`, `subagent_prompt`, `edit`, `read`), strips injected harness blocks,
//! applies 11-rule PII redaction before storage, enforces dual-path subagent
//! isolation, and extracts context-file (`CLAUDE.md` / `AGENTS.md`) observations.

use std::collections::{HashMap, HashSet};

use chrono::DateTime;
use once_cell::sync::Lazy;
use regex::{Captures, Regex};
use serde_json::{Map, Value, json};
use tcer_core::parse_util::is_slash_command;
use tcer_core::user_input::is_machine_orchestration_text;

pub const MAX_UTTERANCE_CHARS: usize = 4000;

const INJECTED_TAG_NAMES: &[&str] = &[
    "system-reminder",
    "command-name",
    "command-message",
    "command-args",
    "local-command-stdout",
    "local-command-stderr",
    "local-command-caveat",
    "environment_context",
    "user_instructions",
    "ide_selection",
    "ide_opened_file",
    "bash-input",
    "bash-stdout",
    "bash-stderr",
    "t3_code_instructions",
];

const INJECTED_PREFIXES: &[&str] = &[
    "# AGENTS.md instructions for",
    "Caveat: The messages below were generated",
    "This session is being continued from a previous conversation",
    "[Request interrupted by user",
];

const SUBAGENT_TOOLS: &[&str] = &[
    "task",
    "agent",
    "spawn_agent",
    "subagent",
    "run_subagent",
    "sidekick",
    "invoke_subagent",
    "delegate_task",
];

const EDIT_TOOLS: &[&str] = &[
    "edit",
    "write",
    "multiedit",
    "notebookedit",
    "notebook_edit",
    "apply_patch",
    "patch",
    "ast_edit",
    "create",
    "create_file",
    "edit_file",
    "write_file",
    "write_to_file",
    "replace_file_content",
    "multi_replace_file_content",
    "search_replace",
    "str_replace_editor",
    "file_change",
];

const WRITE_FULL_TOOLS: &[&str] = &[
    "write",
    "create",
    "create_file",
    "write_file",
    "write_to_file",
];

const READ_TOOLS: &[&str] = &["read", "view", "read_file", "view_file"];

const PROMPT_KEYS: &[&str] = &[
    "prompt",
    "Prompt",
    "brief",
    "task",
    "message",
    "description",
    "Description",
];

const PATH_KEYS: &[&str] = &[
    "file_path",
    "filePath",
    "TargetFile",
    "target_file",
    "AbsolutePath",
    "absolute_path",
    "Path",
    "path",
    "notebook_path",
];

const WRITE_TEXT_KEYS: &[&str] = &[
    "CodeContent",
    "code_content",
    "Content",
    "content",
    "ReplacementContent",
    "replacement_content",
    "Replacement",
    "new_string",
    "patch",
    "diff",
];

const CONTEXT_BASENAMES: &[&str] = &[
    "claude.md",
    "agents.md",
    "gemini.md",
    ".cursorrules",
    ".clinerules",
    ".windsurfrules",
    "copilot-instructions.md",
];

const CONTEXT_PATH_PARTS: &[&str] = &["/.claude/rules/", "/.agent/rules/", "/.cursor/rules/"];

static FENCE_RE: Lazy<Regex> =
    Lazy::new(|| Regex::new(r"```[^\n]*\n([\s\S]*?)(?:```|\z)").unwrap());
static IDENT_RE: Lazy<Regex> =
    Lazy::new(|| Regex::new(r"[A-Za-z_][A-Za-z0-9_]{2,}").unwrap());
static PATCH_HEADER_RE: Lazy<Regex> =
    Lazy::new(|| Regex::new(r"\*\*\*\s+(?:Update|Add)\s+File:\s*([^\r\n]+)").unwrap());
static USER_INSTR_BLOCK_RE: Lazy<Regex> =
    Lazy::new(|| Regex::new(r"(?is)<user_instructions\b[^>]*>(.*?)</user_instructions>").unwrap());
static SYS_REMINDER_BLOCK_RE: Lazy<Regex> =
    Lazy::new(|| Regex::new(r"(?is)<system-reminder\b[^>]*>(.*?)</system-reminder>").unwrap());
static HSPACE_RE: Lazy<Regex> = Lazy::new(|| Regex::new(r"[ \t]+").unwrap());
static MULTI_NL_RE: Lazy<Regex> = Lazy::new(|| Regex::new(r"\n{3,}").unwrap());

// Pre-digit PII redaction regexes (rules 1–5 + extended secret tokens)
static REDACT_PEM_KEY: Lazy<Regex> = Lazy::new(|| {
    Regex::new(r"(?s)-----BEGIN [A-Z0-9 ]*PRIVATE KEY-----.*?-----END [A-Z0-9 ]*PRIVATE KEY-----")
        .unwrap()
});
static REDACT_OPENAI_KEY: Lazy<Regex> =
    Lazy::new(|| Regex::new(r"\b(?:sk|pk|rk)-[A-Za-z0-9_\-]{16,}\b").unwrap());
static REDACT_TCER_KEY: Lazy<Regex> =
    Lazy::new(|| Regex::new(r"\btcer_[A-Za-z0-9_\-]{16,}\b").unwrap());
static REDACT_GOOGLE_KEY: Lazy<Regex> =
    Lazy::new(|| Regex::new(r"\bAIza[0-9A-Za-z_\-]{35}\b").unwrap());
static REDACT_JWT_TOKEN: Lazy<Regex> = Lazy::new(|| {
    Regex::new(r"\beyJ[A-Za-z0-9_\-]{10,}\.[A-Za-z0-9_\-]{10,}\.[A-Za-z0-9_\-]{10,}\b").unwrap()
});
static REDACT_BEARER: Lazy<Regex> =
    Lazy::new(|| Regex::new(r"(?i)\bbearer\s+[A-Za-z0-9._\-]{16,}").unwrap());
static REDACT_GH_SLACK_KEY: Lazy<Regex> = Lazy::new(|| {
    Regex::new(r"\b(?:ghp|gho|ghs|ghu|ghr|github_pat|xox[abprs])_[A-Za-z0-9_\-]{10,}\b").unwrap()
});
static REDACT_AWS_KEY: Lazy<Regex> =
    Lazy::new(|| Regex::new(r"\bAKIA[0-9A-Z]{16}\b").unwrap());
static REDACT_KV_SECRET: Lazy<Regex> = Lazy::new(|| {
    Regex::new(
        r#"(?i)\b(?:api[_-]?key|secret|token|password|passwd|access[_-]?key)\s*[:=]\s*["']?[^\s"'`,;]{6,}["']?"#,
    )
    .unwrap()
});
static REDACT_EMAIL: Lazy<Regex> =
    Lazy::new(|| Regex::new(r"[A-Za-z0-9._%+\-]+@[A-Za-z0-9.\-]+\.[A-Za-z]{2,}").unwrap());

// Post-digit private IPv4 redaction regexes (rules 9–11)
static REDACT_IP_10_127: Lazy<Regex> =
    Lazy::new(|| Regex::new(r"\b(?:10|127)\.\d{1,3}\.\d{1,3}\.\d{1,3}\b").unwrap());
static REDACT_IP_192: Lazy<Regex> =
    Lazy::new(|| Regex::new(r"\b192\.168\.\d{1,3}\.\d{1,3}\b").unwrap());
static REDACT_IP_172: Lazy<Regex> =
    Lazy::new(|| Regex::new(r"\b172\.(?:1[6-9]|2\d|3[01])\.\d{1,3}\.\d{1,3}\b").unwrap());
static REDACT_PLACEHOLDER_RE: Lazy<Regex> = Lazy::new(|| {
    Regex::new(r"\[(?:密钥|邮箱|证件号|身份证号|手机号|卡号|银行卡号|内网IP)\]").unwrap()
});

#[derive(Debug, Clone)]
pub struct Item {
    pub kind: String, // "user" | "assistant" | "subagent_prompt" | "edit" | "read"
    pub block_idx: usize,
    pub user_turn: i64,
    pub ts: Option<i64>,
    pub text: String,
    pub tool: String,
    pub path: String,
    pub subagent_type: Option<String>,
}

#[derive(Debug, Clone)]
pub struct ContextObservation {
    pub channel: String,
    pub file_hint: String,
    pub complete_body: i64,
    pub text: String,
    pub ts: Option<i64>,
}

pub fn base_tool_name(name: &str) -> String {
    let low = name.trim().to_lowercase();
    if let Some(rest) = low.strip_prefix("mcp__") {
        if let Some((_, tool)) = rest.split_once("__") {
            if !tool.is_empty() {
                return tool.to_string();
            }
        }
    }
    if let Some(rest) = low.strip_prefix("mcp_t3-code_") {
        return rest.to_string();
    }
    if let Some(rest) = low.strip_prefix("mcp_t3_code_") {
        return rest.to_string();
    }
    low
}

fn first_nonempty_str(inp: &Map<String, Value>, keys: &[&str]) -> String {
    for &k in keys {
        if let Some(s) = inp.get(k).and_then(|v| v.as_str()) {
            if !s.trim().is_empty() {
                return s.to_string();
            }
        }
    }
    String::new()
}

fn extract_tool_path(inp: &Map<String, Value>) -> String {
    let p = first_nonempty_str(inp, PATH_KEYS);
    if !p.is_empty() {
        return p.trim().to_string();
    }
    for k in ["patch", "diff", "command", "input"] {
        if let Some(v) = inp.get(k).and_then(|x| x.as_str()) {
            if v.contains("***") {
                if let Some(cap) = PATCH_HEADER_RE.captures(v) {
                    if let Some(m) = cap.get(1) {
                        return m.as_str().trim().to_string();
                    }
                }
            }
        }
    }
    String::new()
}

pub fn is_context_path(path: &str) -> bool {
    if path.is_empty() {
        return false;
    }
    let norm = format!("/{}", path.replace('\\', "/").trim_start_matches('/'));
    let low = norm.to_lowercase();
    let base = low.rsplit('/').next().unwrap_or("");
    if CONTEXT_BASENAMES.contains(&base) {
        return true;
    }
    CONTEXT_PATH_PARTS.iter().any(|seg| low.contains(seg))
}

pub fn norm_context_hint(path: &str) -> String {
    let norm = path.replace('\\', "/").trim().to_string();
    for seg in CONTEXT_PATH_PARTS {
        if let Some(idx) = find_ascii_case_insensitive(&norm, seg) {
            if let Some(tail) = norm.get(idx + 1..) {
                return tail.to_string();
            }
        }
    }
    let base = norm.rsplit('/').next().unwrap_or(&norm);
    if base.is_empty() {
        norm
    } else {
        base.to_string()
    }
}

fn iso_to_ms(v: Option<&Value>) -> Option<i64> {
    match v? {
        Value::Number(n) => {
            let x = n.as_i64().or_else(|| n.as_f64().map(|f| f as i64))?;
            Some(if x > 10_000_000_000 { x } else { x * 1000 })
        }
        Value::String(raw) => {
            let s = raw.trim();
            if s.is_empty() {
                return None;
            }
            if s.bytes().all(|b| b.is_ascii_digit()) {
                let x = s.parse::<i64>().ok()?;
                return Some(if x > 10_000_000_000 { x } else { x * 1000 });
            }
            let iso = if let Some(stripped) = s.strip_suffix('Z') {
                format!("{stripped}+00:00")
            } else {
                s.to_string()
            };
            DateTime::parse_from_rfc3339(&iso)
                .ok()
                .map(|dt| dt.timestamp_millis())
        }
        _ => None,
    }
}

fn ts_seconds(v: Option<&Value>) -> Option<i64> {
    let x = match v? {
        Value::Number(n) => n.as_i64().or_else(|| n.as_f64().map(|f| f as i64))?,
        Value::String(s) => s.trim().parse::<i64>().ok()?,
        _ => return None,
    };
    Some(if x > 10_000_000_000 { x / 1000 } else { x })
}

pub fn normalize_block(raw: &Value) -> Option<Map<String, Value>> {
    let b = raw.as_object()?;
    if b.get("type")
        .and_then(|v| v.as_str())
        .is_some_and(|s| !s.is_empty())
    {
        return Some(b.clone());
    }
    let role = b.get("role").and_then(|v| v.as_str()).unwrap_or("");
    let ts_val = match b.get("ts") {
        Some(v) if !v.is_null() => v.clone(),
        _ => iso_to_ms(b.get("timestamp"))
            .map(Value::from)
            .unwrap_or(Value::Null),
    };
    let subagent = b
        .get("subagent")
        .and_then(|v| v.as_bool())
        .unwrap_or(false);

    if role == "user" && b.contains_key("content") {
        let txt = b.get("content").and_then(|v| v.as_str()).unwrap_or("");
        return json!({
            "role": "user",
            "type": "text",
            "text": txt,
            "ts": ts_val,
            "subagent": subagent,
        })
        .as_object()
        .cloned();
    }
    if role == "assistant" && b.contains_key("tool_call") {
        let inp = match b.get("tool_args") {
            Some(Value::Object(m)) => Value::Object(m.clone()),
            Some(Value::String(s)) if !s.trim().is_empty() => serde_json::from_str::<Value>(s)
                .ok()
                .filter(|v| v.is_object())
                .unwrap_or_else(|| json!({})),
            _ => json!({}),
        };
        return json!({
            "role": "assistant",
            "type": "tool_use",
            "name": b.get("tool_call").and_then(|v| v.as_str()).unwrap_or(""),
            "id": b.get("call_id").cloned().unwrap_or(Value::Null),
            "input": inp,
            "ts": ts_val,
            "subagent": subagent,
        })
        .as_object()
        .cloned();
    }
    if role == "tool_result" {
        let is_err = match b.get("exit_code") {
            None | Some(Value::Null) => false,
            Some(Value::Bool(x)) => *x,
            Some(Value::Number(n)) => n.as_i64().unwrap_or(0) != 0,
            Some(Value::String(s)) => !s.is_empty() && s != "0",
            _ => true,
        };
        return json!({
            "role": "tool",
            "type": "tool_result",
            "tool_use_id": b.get("call_id").cloned().unwrap_or(Value::Null),
            "is_error": is_err,
            "text": b.get("content").and_then(|v| v.as_str()).unwrap_or(""),
            "ts": ts_val,
            "subagent": subagent,
        })
        .as_object()
        .cloned();
    }
    Some(b.clone())
}

/// Deterministic linear-time stripper for `<tag ...>...</tag>` across `INJECTED_TAG_NAMES`
/// (case-insensitive, replacing backreference regex `_INJECTED_BLOCK_RE` from Python).
fn strip_injected_xml_blocks(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let bytes = text.as_bytes();
    let mut pos = 0usize;

    while pos < bytes.len() {
        let Some(rel_lt) = text[pos..].find('<') else {
            out.push_str(&text[pos..]);
            break;
        };
        let lt = pos + rel_lt;
        out.push_str(&text[pos..lt]);

        let after_lt = &text[lt + 1..];
        let mut matched_end: Option<usize> = None;

        for &tag in INJECTED_TAG_NAMES {
            if after_lt.len() < tag.len() + 1 {
                continue;
            }
            if !after_lt.is_char_boundary(tag.len())
                || !after_lt[..tag.len()].eq_ignore_ascii_case(tag)
            {
                continue;
            }
            let next_b = after_lt.as_bytes()[tag.len()];
            if !(next_b == b'>' || next_b.is_ascii_whitespace()) {
                continue;
            }
            let Some(rel_gt) = after_lt[tag.len()..].find('>') else {
                continue;
            };
            let open_end = lt + 1 + tag.len() + rel_gt + 1;
            // Search case-insensitively for `</tag>`
            let close_pat = format!("</{tag}>");
            if let Some(close_rel) = find_ascii_case_insensitive(&text[open_end..], &close_pat) {
                matched_end = Some(open_end + close_rel + close_pat.len());
                break;
            }
        }

        if let Some(end_idx) = matched_end {
            out.push(' ');
            pos = end_idx;
        } else {
            out.push('<');
            pos = lt + 1;
        }
    }
    out
}

fn find_ascii_case_insensitive(haystack: &str, needle_lower: &str) -> Option<usize> {
    let hb = haystack.as_bytes();
    let nb = needle_lower.as_bytes();
    if nb.is_empty() || hb.len() < nb.len() {
        return None;
    }
    for i in 0..=(hb.len() - nb.len()) {
        if hb[i..i + nb.len()]
            .iter()
            .zip(nb.iter())
            .all(|(h, n)| h.to_ascii_lowercase() == *n)
        {
            return Some(i);
        }
    }
    None
}

pub fn strip_injected(text: &str) -> String {
    if is_machine_orchestration_text(text) {
        return String::new();
    }
    let stripped = strip_injected_xml_blocks(text);
    let t = stripped.trim();
    if t.is_empty() || is_machine_orchestration_text(t) {
        return String::new();
    }
    for p in INJECTED_PREFIXES {
        if t.starts_with(p) {
            return String::new();
        }
    }
    t.to_string()
}

/// Lookaround-free digit-boundary PII redactor matching Python rules 6, 7, 8 in exact order:
/// 6. `(?<!\d)\d{17}[\dXx](?!\d)` -> `[证件号]`
/// 7. `(?<!\d)\d{16,19}(?!\d)` -> `[卡号]`
/// 8. `(?<!\d)1[3-9]\d{9}(?!\d)` -> `[手机号]`
fn redact_cn_id(text: &str) -> String {
    let bytes = text.as_bytes();
    let mut out = String::with_capacity(text.len());
    let mut i = 0usize;
    while i < bytes.len() {
        let prev_is_digit = i > 0 && bytes[i - 1].is_ascii_digit();
        if !prev_is_digit && i + 18 <= bytes.len() {
            let first17 = bytes[i..i + 17].iter().all(|b| b.is_ascii_digit());
            let c18 = bytes[i + 17];
            let ok18 = c18.is_ascii_digit() || c18 == b'X' || c18 == b'x';
            let next_is_digit = i + 18 < bytes.len() && bytes[i + 18].is_ascii_digit();
            if first17 && ok18 && !next_is_digit {
                out.push_str("[证件号]");
                i += 18;
                continue;
            }
        }
        let ch = text[i..].chars().next().unwrap();
        out.push(ch);
        i += ch.len_utf8();
    }
    out
}

fn redact_digit_runs(text: &str, mode_card: bool) -> String {
    let bytes = text.as_bytes();
    let mut out = String::with_capacity(text.len());
    let mut i = 0usize;
    while i < bytes.len() {
        if bytes[i].is_ascii_digit() {
            let start = i;
            while i < bytes.len() && bytes[i].is_ascii_digit() {
                i += 1;
            }
            let run_len = i - start;
            if mode_card {
                if (16..=19).contains(&run_len) {
                    out.push_str("[卡号]");
                } else {
                    out.push_str(&text[start..i]);
                }
            } else if run_len == 11 && bytes[start] == b'1' && (b'3'..=b'9').contains(&bytes[start + 1]) {
                out.push_str("[手机号]");
            } else {
                out.push_str(&text[start..i]);
            }
        } else {
            let ch = text[i..].chars().next().unwrap();
            out.push(ch);
            i += ch.len_utf8();
        }
    }
    out
}

pub fn redact(text: &str) -> String {
    let s = REDACT_PEM_KEY.replace_all(text, "[密钥]");
    let s = REDACT_TCER_KEY.replace_all(&s, "[密钥]");
    let s = REDACT_OPENAI_KEY.replace_all(&s, "[密钥]");
    let s = REDACT_GOOGLE_KEY.replace_all(&s, "[密钥]");
    let s = REDACT_JWT_TOKEN.replace_all(&s, "[密钥]");
    let s = REDACT_BEARER.replace_all(&s, "[密钥]");
    let s = REDACT_GH_SLACK_KEY.replace_all(&s, "[密钥]");
    let s = REDACT_AWS_KEY.replace_all(&s, "[密钥]");
    let s = REDACT_KV_SECRET.replace_all(&s, "[密钥]");
    let s = REDACT_EMAIL.replace_all(&s, "[邮箱]");
    let s = redact_cn_id(&s);
    let s = redact_digit_runs(&s, true);
    let s = redact_digit_runs(&s, false);
    let s = REDACT_IP_10_127.replace_all(&s, "[内网IP]");
    let s = REDACT_IP_192.replace_all(&s, "[内网IP]");
    let s = REDACT_IP_172.replace_all(&s, "[内网IP]");
    s.into_owned()
}

pub fn split_camel_word(s: &str) -> Vec<&str> {
    if s.is_empty() {
        return Vec::new();
    }
    let bytes = s.as_bytes();
    let mut parts = Vec::new();
    let mut start = 0usize;
    for i in 1..bytes.len() {
        let prev = bytes[i - 1];
        let curr = bytes[i];
        if (prev.is_ascii_lowercase() || prev.is_ascii_digit()) && curr.is_ascii_uppercase() {
            parts.push(&s[start..i]);
            start = i;
        }
    }
    parts.push(&s[start..]);
    parts
}

fn code_to_identifiers(code: &str) -> String {
    let mut seen: Vec<String> = Vec::new();
    for pm in REDACT_PLACEHOLDER_RE.find_iter(code) {
        let tok = pm.as_str().to_string();
        if !seen.contains(&tok) {
            seen.push(tok);
        }
    }
    let stripped = REDACT_PLACEHOLDER_RE.replace_all(code, " ");
    for m in IDENT_RE.find_iter(&stripped) {
        let w = m.as_str().replace('_', " ");
        let mut sub_tokens = Vec::new();
        for chunk in w.split_whitespace() {
            for p in split_camel_word(chunk) {
                let pt = p.trim();
                if !pt.is_empty() {
                    sub_tokens.push(pt);
                }
            }
        }
        let piece = sub_tokens.join(" ");
        if !piece.is_empty() && !seen.contains(&piece) {
            seen.push(piece);
        }
        if seen.len() >= 60 {
            break;
        }
    }
    seen.join(" ")
}

pub fn clean_text(text: &str) -> String {
    let t = strip_injected(text);
    if t.is_empty() {
        return String::new();
    }
    // Redline R5: redact raw text BEFORE splitting fenced code into identifiers so secrets,
    // passwords, tokens, and emails inside Markdown code blocks cannot fragment past regexes.
    let t = redact(&t);
    let t = FENCE_RE.replace_all(&t, |caps: &Captures<'_>| {
        let inner = caps.get(1).map(|m| m.as_str()).unwrap_or("");
        format!(" {} ", code_to_identifiers(inner))
    });
    let t = redact(&t);
    let t = HSPACE_RE.replace_all(&t, " ");
    let t = MULTI_NL_RE.replace_all(&t, "\n\n");
    let trimmed = t.trim();
    let char_count = trimmed.chars().count();
    if char_count > MAX_UTTERANCE_CHARS {
        let mut truncated: String = trimmed.chars().take(MAX_UTTERANCE_CHARS).collect();
        truncated.push('…');
        truncated
    } else {
        trimmed.to_string()
    }
}

fn char_prefix(s: &str, max_chars: usize) -> String {
    s.chars().take(max_chars).collect()
}

pub fn split_conversation(blocks: &[Value]) -> Vec<Item> {
    let mut items = Vec::new();
    let mut turn: i64 = -1;
    let mut prev_user = false;
    let mut dispatched_fps: HashSet<String> = HashSet::new();
    let mut skip_sub_turn = false;

    for (idx, raw_b) in blocks.iter().enumerate() {
        let Some(b) = normalize_block(raw_b) else {
            continue;
        };
        if b.get("subagent").and_then(|v| v.as_bool()) == Some(true) {
            continue;
        }
        let role = b.get("role").and_then(|v| v.as_str()).unwrap_or("");
        let typ = b.get("type").and_then(|v| v.as_str()).unwrap_or("");
        let ts = ts_seconds(b.get("ts"));

        if role == "user" && typ == "text" {
            let raw = b.get("text").and_then(|v| v.as_str()).unwrap_or("");
            if is_slash_command(raw.trim()) {
                prev_user = false;
                skip_sub_turn = false;
                continue;
            }
            let t = clean_text(raw);
            if t.is_empty() {
                continue;
            }
            let raw_sub_absent = raw_b
                .as_object()
                .and_then(|m| m.get("subagent"))
                .is_none_or(|v| v.is_null());
            if raw_sub_absent && dispatched_fps.contains(&char_prefix(&t, 200)) {
                skip_sub_turn = true;
                prev_user = false;
                continue;
            }
            skip_sub_turn = false;
            if !prev_user {
                turn += 1;
            }
            prev_user = true;
            items.push(Item {
                kind: "user".to_string(),
                block_idx: idx,
                user_turn: turn,
                ts,
                text: t,
                tool: String::new(),
                path: String::new(),
                subagent_type: None,
            });
            continue;
        }

        if skip_sub_turn {
            continue;
        }
        if role != "user" {
            prev_user = false;
        }

        if role == "assistant" && typ == "text" {
            let raw = b.get("text").and_then(|v| v.as_str()).unwrap_or("");
            let t = clean_text(raw);
            if !t.is_empty() {
                items.push(Item {
                    kind: "assistant".to_string(),
                    block_idx: idx,
                    user_turn: turn,
                    ts,
                    text: t,
                    tool: String::new(),
                    path: String::new(),
                    subagent_type: None,
                });
            }
        } else if role == "assistant" && typ == "tool_use" {
            let name = b.get("name").and_then(|v| v.as_str()).unwrap_or("");
            let base = base_tool_name(name);
            let empty_map = Map::new();
            let inp = b
                .get("input")
                .and_then(|v| v.as_object())
                .unwrap_or(&empty_map);

            let is_sub_dispatch = SUBAGENT_TOOLS.contains(&base.as_str())
                || (base == "swarm"
                    && inp
                        .get("action")
                        .and_then(|v| v.as_str())
                        .is_some_and(|a| a.eq_ignore_ascii_case("add")));

            if is_sub_dispatch {
                let prompt = first_nonempty_str(inp, PROMPT_KEYS);
                let t = clean_text(&prompt);
                if !t.is_empty() {
                    dispatched_fps.insert(char_prefix(&t, 200));
                    let st = inp
                        .get("subagent_type")
                        .and_then(|v| v.as_str())
                        .or_else(|| inp.get("TypeName").and_then(|v| v.as_str()))
                        .map(ToString::to_string);
                    items.push(Item {
                        kind: "subagent_prompt".to_string(),
                        block_idx: idx,
                        user_turn: turn,
                        ts,
                        text: t,
                        tool: name.to_string(),
                        path: String::new(),
                        subagent_type: st,
                    });
                }
            } else if EDIT_TOOLS.contains(&base.as_str()) {
                let path = extract_tool_path(inp);
                items.push(Item {
                    kind: "edit".to_string(),
                    block_idx: idx,
                    user_turn: turn,
                    ts,
                    text: String::new(),
                    tool: name.to_string(),
                    path,
                    subagent_type: None,
                });
            } else if READ_TOOLS.contains(&base.as_str()) {
                let path = extract_tool_path(inp);
                items.push(Item {
                    kind: "read".to_string(),
                    block_idx: idx,
                    user_turn: turn,
                    ts,
                    text: String::new(),
                    tool: name.to_string(),
                    path,
                    subagent_type: None,
                });
            }
        }
    }
    items
}

pub fn extract_context_observations(
    blocks: &[Value],
    fallback_ts: Option<i64>,
) -> Vec<ContextObservation> {
    let mut pending_reads: HashMap<String, (String, bool, Option<i64>)> = HashMap::new();
    let mut unnamed_reads: Vec<(String, bool, Option<i64>)> = Vec::new();
    let mut found: HashMap<(String, String), ContextObservation> = HashMap::new();
    let mut order: Vec<(String, String)> = Vec::new();
    let mut dispatched_fps: HashSet<String> = HashSet::new();
    let mut skip_sub_turn = false;

    let mut upsert_obs = |obs: ContextObservation, prefer_complete: bool| {
        let key = (obs.channel.clone(), obs.file_hint.clone());
        if let Some(prev) = found.get(&key) {
            if prefer_complete && obs.complete_body < prev.complete_body {
                return;
            }
        } else {
            order.push(key.clone());
        }
        found.insert(key, obs);
    };

    for raw_b in blocks {
        let Some(b) = normalize_block(raw_b) else {
            continue;
        };
        if b.get("subagent").and_then(|v| v.as_bool()) == Some(true) {
            continue;
        }
        let role = b.get("role").and_then(|v| v.as_str()).unwrap_or("");
        let typ = b.get("type").and_then(|v| v.as_str()).unwrap_or("");
        let ts = ts_seconds(b.get("ts")).or(fallback_ts);

        if role == "user" && typ == "text" {
            let raw = b.get("text").and_then(|v| v.as_str()).unwrap_or("");
            if is_slash_command(raw.trim()) {
                skip_sub_turn = false;
                continue;
            }
            let raw_sub_absent = raw_b
                .as_object()
                .and_then(|m| m.get("subagent"))
                .is_none_or(|v| v.is_null());
            let cleaned = clean_text(raw);
            if raw_sub_absent && !cleaned.is_empty() && dispatched_fps.contains(&char_prefix(&cleaned, 200)) {
                skip_sub_turn = true;
                continue;
            }
            skip_sub_turn = false;
            if raw.trim_start().starts_with("# AGENTS.md instructions") {
                upsert_obs(
                    ContextObservation {
                        channel: "injected_header".to_string(),
                        file_hint: "AGENTS.md".to_string(),
                        complete_body: 0,
                        text: raw.to_string(),
                        ts,
                    },
                    false,
                );
            }
            for re in [&*USER_INSTR_BLOCK_RE, &*SYS_REMINDER_BLOCK_RE] {
                for caps in re.captures_iter(raw) {
                    let seg = caps.get(1).map(|m| m.as_str()).unwrap_or("");
                    let low = seg.to_lowercase();
                    if low.contains("agents.md")
                        || low.contains("claude.md")
                        || seg.contains("## 团队术语")
                    {
                        let hint = if low.contains("claude.md") && !low.contains("agents.md") {
                            "CLAUDE.md"
                        } else {
                            "AGENTS.md"
                        };
                        upsert_obs(
                            ContextObservation {
                                channel: "injected_header".to_string(),
                                file_hint: hint.to_string(),
                                complete_body: 0,
                                text: seg.to_string(),
                                ts,
                            },
                            false,
                        );
                    }
                }
            }
        } else if skip_sub_turn {
            continue;
        } else if role == "assistant" && typ == "tool_use" {
            let base = base_tool_name(b.get("name").and_then(|v| v.as_str()).unwrap_or(""));
            let empty_map = Map::new();
            let inp = b
                .get("input")
                .and_then(|v| v.as_object())
                .unwrap_or(&empty_map);
            let is_sub_dispatch = SUBAGENT_TOOLS.contains(&base.as_str())
                || (base == "swarm"
                    && inp
                        .get("action")
                        .and_then(|v| v.as_str())
                        .is_some_and(|a| a.eq_ignore_ascii_case("add")));
            if is_sub_dispatch {
                let prompt = first_nonempty_str(inp, PROMPT_KEYS);
                let t = clean_text(&prompt);
                if !t.is_empty() {
                    dispatched_fps.insert(char_prefix(&t, 200));
                }
                continue;
            }
            let path = extract_tool_path(inp);
            if !is_context_path(&path) {
                continue;
            }
            let hint = norm_context_hint(&path);
            if READ_TOOLS.contains(&base.as_str()) {
                let has_offset = ["offset", "StartLine", "start_line"].iter().any(|k| {
                    match inp.get(*k) {
                        None | Some(Value::Null) => false,
                        Some(Value::String(s)) => !s.is_empty() && s != "0" && s != "1",
                        Some(Value::Number(n)) => {
                            let i = n.as_i64().unwrap_or(0);
                            i != 0 && i != 1
                        }
                        _ => true,
                    }
                });
                let has_limit = ["limit", "EndLine", "end_line"].iter().any(|k| {
                    match inp.get(*k) {
                        None | Some(Value::Null) => false,
                        Some(Value::String(s)) => !s.is_empty() && s != "0",
                        Some(Value::Number(n)) => n.as_i64().unwrap_or(0) != 0,
                        _ => true,
                    }
                });
                let partial = has_offset || has_limit;
                let cid = b
                    .get("id")
                    .and_then(|v| v.as_str())
                    .unwrap_or("")
                    .to_string();
                if !cid.is_empty() {
                    pending_reads.insert(cid, (hint, !partial, ts));
                } else {
                    unnamed_reads.push((hint, !partial, ts));
                }
            } else if EDIT_TOOLS.contains(&base.as_str()) {
                let body = first_nonempty_str(inp, WRITE_TEXT_KEYS);
                if !body.is_empty() {
                    let is_full = WRITE_FULL_TOOLS.contains(&base.as_str());
                    upsert_obs(
                        ContextObservation {
                            channel: "edit_tool".to_string(),
                            file_hint: hint,
                            complete_body: if is_full { 1 } else { 0 },
                            text: body,
                            ts,
                        },
                        false,
                    );
                }
            }
        } else if role == "tool" && typ == "tool_result" {
            if b.get("is_error").and_then(|v| v.as_bool()) == Some(true) {
                continue;
            }
            let cid = b
                .get("tool_use_id")
                .and_then(|v| v.as_str())
                .unwrap_or("");
            let rec = if !cid.is_empty() {
                pending_reads.remove(cid)
            } else if !unnamed_reads.is_empty() {
                Some(unnamed_reads.remove(0))
            } else {
                None
            };
            let Some((hint, full_req, r_ts)) = rec else {
                continue;
            };
            let txt = b
                .get("text")
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .trim();
            if txt.is_empty() {
                continue;
            }
            let head_low: String = txt.chars().take(240).collect::<String>().to_lowercase();
            let truncated = head_low.contains("truncated") || head_low.contains("partial read");
            let complete = if full_req && !truncated { 1 } else { 0 };
            upsert_obs(
                ContextObservation {
                    channel: "read_tool".to_string(),
                    file_hint: hint,
                    complete_body: complete,
                    text: txt.to_string(),
                    ts: ts.or(r_ts),
                },
                true,
            );
        }
    }

    order
        .into_iter()
        .filter_map(|k| found.remove(&k))
        .collect()
}

//! Per-source forensic transcript adapters (`core/transcript_sources.py` port).
//!
//! Parses main-session-only conversation records across all 7 active sources:
//! `claude`, `codex`, `omp`, `pi`, `opencode`, `antigravity`, and `t3` (Devin removed).
//! Subagent conversations are deliberately NOT inlined into the main transcript body
//! (they appear as `agent` steps), while header token/cost totals reuse `readers` folded usage.

use std::collections::{HashMap, HashSet};
use std::fs::File;
use std::io::{BufRead, BufReader};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};

use once_cell::sync::Lazy;
use regex::Regex;
use serde_json::{Map, Value};

use crate::format as fmt;
use crate::metrics;
use crate::models::TokenUsage;
use crate::parse_util::{as_int, normcase_path};
use crate::readers::antigravity::ProtoVal;
use crate::readers::{antigravity, claude, codex, omp, opencode, parse_timestamp_ms, pi, t3};
use crate::tool_summary::{
    self as ts, CallDiff, ContentRef, DiffFileEntry, EVENT_PREVIEW_CHARS, INLINE_TEXT_MAX_CHARS,
    INPUT_PREVIEW_CHARS, THINKING_PREVIEW_CHARS,
};
use crate::transcript::{
    Block, EventBlock, ImageRef, Message, MessageMeta, StepBlock, TextBlock, ThinkingBlock,
    ToolCallBlock, ToolResultBlock, Transcript, TranscriptCancelled, assign_turn_ids, build_turns,
    resume_command,
};
use crate::user_input;

static REMINDER_RE: Lazy<Regex> = Lazy::new(|| {
    Regex::new(r"(?s)<system-reminder>.*?(?:</system-reminder>|\z)").expect("valid regex")
});

fn check_cancel(cancel: Option<&AtomicBool>) -> Result<(), String> {
    if cancel.map(|c| c.load(Ordering::Relaxed)).unwrap_or(false) {
        Err(TranscriptCancelled.to_string())
    } else {
        Ok(())
    }
}

pub fn strip_system_reminders(text: &str) -> String {
    if !text.contains("<system-reminder>") {
        return text.to_string();
    }
    REMINDER_RE.replace_all(text, "").trim().to_string()
}

fn opt_str(v: Option<&Value>) -> Option<String> {
    v.and_then(|x| x.as_str())
        .filter(|s| !s.is_empty())
        .map(str::to_string)
}

fn pos_int(v: Option<&Value>) -> Option<i64> {
    let val = v?;
    if val.is_boolean() {
        return None;
    }
    val.as_i64()
        .or_else(|| val.as_f64().map(|f| f as i64))
        .filter(|&n| n > 0)
}

pub fn compaction_quant_text(pre: Option<&Value>, post: Option<&Value>) -> String {
    match (pos_int(pre), pos_int(post)) {
        (Some(p), Some(q)) if p > q => format!(
            "压缩前 {} → 压缩后 {} tok（丢弃 {}）",
            fmt::fmt_int(Some(p)),
            fmt::fmt_int(Some(q)),
            fmt::fmt_int(Some(p - q))
        ),
        (Some(p), _) => format!("压缩前 {} tok", fmt::fmt_int(Some(p))),
        _ => String::new(),
    }
}

fn make_text_block(text: &str, content_ref: Option<ContentRef>) -> Block {
    if let Some(r) = content_ref {
        if text.chars().count() > INLINE_TEXT_MAX_CHARS {
            return Block::Text(TextBlock {
                text: ts::preview(text).text,
                full: Some(r),
            });
        }
    }
    Block::Text(TextBlock {
        text: text.to_string(),
        full: None,
    })
}

fn make_summary_event(kind: &str, text: &str, content_ref: Option<ContentRef>) -> EventBlock {
    let trimmed = text.trim();
    let p = ts::preview_chars(trimmed, EVENT_PREVIEW_CHARS);
    if !p.truncated {
        EventBlock {
            kind: kind.to_string(),
            text: Some(p.text),
            url: None,
            full: None,
        }
    } else if let Some(r) = content_ref {
        EventBlock {
            kind: kind.to_string(),
            text: Some(p.text),
            url: None,
            full: Some(r),
        }
    } else {
        EventBlock {
            kind: kind.to_string(),
            text: Some(format!("{}…", p.text)),
            url: None,
            full: None,
        }
    }
}

fn make_thinking(
    text: &str,
    summary: Option<String>,
    duration_ms: Option<i64>,
    content_ref: Option<ContentRef>,
    redacted: Option<bool>,
) -> ThinkingBlock {
    let p = ts::preview_chars(text.trim_end(), THINKING_PREVIEW_CHARS);
    ThinkingBlock {
        text: p.text,
        summary,
        redacted: redacted.unwrap_or_else(|| text.trim().is_empty()),
        duration_ms,
        full: if p.truncated { content_ref } else { None },
    }
}

#[allow(clippy::too_many_arguments)]
fn make_result(
    call_id: &str,
    status: &str,
    text: &str,
    content_ref: Option<ContentRef>,
    exit_code: Option<i64>,
    duration_ms: Option<i64>,
    images: Vec<ImageRef>,
    saved_path: Option<String>,
) -> ToolResultBlock {
    let p = ts::preview(text);
    ToolResultBlock {
        call_id: call_id.to_string(),
        status: status.to_string(),
        preview: p.text,
        total_len: p.total_len,
        line_count: p.line_count,
        truncated: p.truncated,
        full: if p.truncated { content_ref } else { None },
        exit_code,
        duration_ms,
        images,
        saved_path,
    }
}

fn make_tool_call(
    style: &str,
    call_id: &str,
    raw_name: &str,
    inp: Option<&Value>,
    input_ref: Option<ContentRef>,
    namespace: Option<&str>,
    with_diff: bool,
) -> ToolCallBlock {
    let n = ts::normalize_tool(style, raw_name, namespace);
    let mut kind = n.kind;
    let (mut title, detail) = ts::title_from_input(&kind, raw_name, n.server.as_deref(), inp);
    if title.is_empty() {
        title = ts::one_line_title(raw_name);
    }
    if kind == ts::KIND_SHELL {
        if let Some(cmd) = ts::str_field(inp, &["command", "cmd", "script"]) {
            kind = ts::refine_shell_kind(cmd).to_string();
        }
    }
    let pj = match inp {
        None | Some(Value::Null) => String::new(),
        Some(Value::String(s)) => s.clone(),
        Some(other) => ts::dumps_compact(other),
    };
    let p = ts::preview_chars(&pj, INPUT_PREVIEW_CHARS);
    let diff = if with_diff {
        ts::diff_from_input(&kind, inp)
    } else {
        None
    };
    ToolCallBlock {
        id: call_id.to_string(),
        raw_name: raw_name.to_string(),
        kind,
        title,
        detail,
        server: n.server,
        input_preview: p.text,
        input_total_len: p.total_len,
        input_full: if p.truncated { input_ref } else { None },
        diff,
        by_user: false,
    }
}

fn image_ref_b64(
    data_len: usize,
    media_type: Option<&str>,
    ref_loc: Option<ContentRef>,
    alt: Option<String>,
) -> ImageRef {
    ImageRef {
        media_type: media_type.unwrap_or("image/png").to_string(),
        size: data_len / 4 * 3,
        alt,
        source: "inline".to_string(),
        path: None,
        ref_loc,
    }
}

fn finalize_transcript(
    src: &str,
    path: &Path,
    session_id: Option<String>,
    raw_messages: Vec<Message>,
    title: Option<String>,
    cwd: Option<String>,
    warnings: Vec<String>,
) -> Transcript {
    let mut messages: Vec<Message> = raw_messages.into_iter().filter(|m| !m.is_empty()).collect();
    assign_turn_ids(&mut messages);
    let style = ts::source_style_id(src).to_string();
    let turns = build_turns(&messages, &style);

    let mut models: Vec<String> = Vec::new();
    let mut seen_models: HashSet<String> = HashSet::new();
    let mut questions = 0usize;
    let mut calls = 0usize;
    let mut started: Option<i64> = None;
    let mut ended: Option<i64> = None;

    for m in &messages {
        if let Some(t) = m.ts {
            started = Some(started.map_or(t, |s| s.min(t)));
            ended = Some(ended.map_or(t, |e| e.max(t)));
        }
        if m.injected {
            continue;
        }
        if m.role == "assistant" {
            if let Some(ref mdl) = m
                .meta
                .as_ref()
                .and_then(|mm| mm.model.as_ref())
                .filter(|s| !s.is_empty())
            {
                if seen_models.insert((*mdl).clone()) {
                    models.push((*mdl).clone());
                }
            }
        }
        if m.role == "user" && m.blocks.iter().any(|b| b.has_nonempty_text()) {
            questions += 1;
        }
        for b in &m.blocks {
            if let Block::ToolCall(tc) = b {
                if !tc.by_user {
                    calls += 1;
                }
            }
        }
    }

    let last_model = messages
        .iter()
        .rev()
        .filter(|m| m.role == "assistant" && !m.injected)
        .find_map(|m| m.meta.as_ref().and_then(|mm| mm.model.clone()));

    let resume_cmd = resume_command(src, session_id.as_deref(), Some(path));
    Transcript {
        source: src.to_string(),
        path: path.to_string_lossy().into_owned(),
        session_id,
        title,
        cwd,
        started_ts: started,
        ended_ts: ended,
        models,
        model: last_model,
        question_count: questions,
        tool_call_count: calls,
        resume_command: resume_cmd,
        style,
        messages,
        turns,
        warnings,
        ..Default::default()
    }
}

// ---------------------------------------------------------------------------
// 1. Claude adapter
// ---------------------------------------------------------------------------

fn structured_patch_counts(sp: Option<&Value>) -> (usize, usize) {
    let mut added = 0usize;
    let mut removed = 0usize;
    if let Some(arr) = sp.and_then(|v| v.as_array()) {
        for hunk in arr {
            if let Some(lines) = hunk.get("lines").and_then(|v| v.as_array()) {
                for ln in lines.iter().filter_map(|v| v.as_str()) {
                    if ln.starts_with('+') {
                        added += 1;
                    } else if ln.starts_with('-') {
                        removed += 1;
                    }
                }
            }
        }
    }
    (added, removed)
}

fn tag_content<'a>(text: &'a str, tag: &str) -> Option<&'a str> {
    let open = format!("<{tag}>");
    let close = format!("</{tag}>");
    let i = text.find(&open)?;
    let start = i + open.len();
    let end = text[start..]
        .find(&close)
        .map(|j| start + j)
        .unwrap_or(text.len());
    Some(&text[start..end])
}

fn merge_meta(target: Option<MessageMeta>, nxt: Option<MessageMeta>) -> Option<MessageMeta> {
    match (target, nxt) {
        (t, None) => t,
        (None, Some(n)) => Some(n),
        (Some(mut t), Some(n)) => {
            if let Some(v) = n.model {
                t.model = Some(v);
            }
            let max_opt = |a: Option<i64>, b: Option<i64>| match (a, b) {
                (Some(x), Some(y)) => Some(x.max(y)),
                (None, Some(y)) => Some(y),
                (x, None) => x,
            };
            t.input_tokens = max_opt(t.input_tokens, n.input_tokens);
            t.output_tokens = max_opt(t.output_tokens, n.output_tokens);
            t.cache_read_tokens = max_opt(t.cache_read_tokens, n.cache_read_tokens);
            t.cache_write_tokens = max_opt(t.cache_write_tokens, n.cache_write_tokens);
            t.reasoning_tokens = max_opt(t.reasoning_tokens, n.reasoning_tokens);
            if let Some(c) = n.cost_usd {
                t.cost_usd = Some(c);
            }
            if let Some(d) = n.duration_ms {
                t.duration_ms = Some(d);
            }
            if let Some(sr) = n.stop_reason {
                t.stop_reason = Some(sr);
            }
            Some(t)
        }
    }
}

struct ClaudeTranscriptBuilder<'a> {
    path: &'a Path,
    path_str: String,
    cancel: Option<&'a AtomicBool>,
    messages: Vec<Message>,
    last_api_id: Option<String>,
    seen_api_ids: HashSet<String>,
    api_msg_indices: HashMap<String, usize>,
    seen_blocks: HashMap<String, HashSet<String>>,
    seen_tool_use: HashSet<String>,
    seen_tool_result: HashSet<String>,
    // call_id -> (msg_idx, block_idx, raw_name, call_ts)
    calls: HashMap<String, (usize, usize, String, Option<i64>)>,
    pr_urls: HashSet<String>,
    compact_quant: String,
    last_user_bash: Option<(usize, String)>, // (msg_idx, call_id)
    session_dir_norm: Option<String>,
}

impl<'a> ClaudeTranscriptBuilder<'a> {
    fn new(path: &'a Path, cancel: Option<&'a AtomicBool>) -> Self {
        let (_, _, sdir) = claude::session_artifacts(path);
        let session_dir_norm = Some(normcase_path(&sdir.to_string_lossy()));
        Self {
            path,
            path_str: path.to_string_lossy().into_owned(),
            cancel,
            messages: Vec::new(),
            last_api_id: None,
            seen_api_ids: HashSet::new(),
            api_msg_indices: HashMap::new(),
            seen_blocks: HashMap::new(),
            seen_tool_use: HashSet::new(),
            seen_tool_result: HashSet::new(),
            calls: HashMap::new(),
            pr_urls: HashSet::new(),
            compact_quant: String::new(),
            last_user_bash: None,
            session_dir_norm,
        }
    }

    fn run(mut self) -> Result<Vec<Message>, String> {
        let Ok(file) = File::open(self.path) else {
            return Ok(Vec::new());
        };
        let mut rdr = BufReader::new(file);
        let mut buf = Vec::new();
        let mut off = 0u64;
        let mut n = 0usize;

        loop {
            buf.clear();
            let Ok(read_n) = rdr.read_until(b'\n', &mut buf) else {
                break;
            };
            if read_n == 0 {
                break;
            }
            if n % 512 == 0 {
                check_cancel(self.cancel)?;
            }
            n += 1;
            let line_off = off;
            off += read_n as u64;

            let trimmed = String::from_utf8_lossy(&buf);
            let s = trimmed.trim();
            if s.is_empty() {
                continue;
            }
            let Some(obj) = crate::readers::parse_json_line_lossy(s.as_bytes()) else {
                continue;
            };
            if !obj.is_object() {
                continue;
            }
            if obj.get("isSidechain").and_then(|v| v.as_bool()) == Some(true)
                || obj.get("isMeta").and_then(|v| v.as_bool()) == Some(true)
            {
                continue;
            }
            let ts_val = parse_timestamp_ms(obj.get("timestamp"));
            let typ = obj.get("type").and_then(|v| v.as_str());
            match typ {
                Some("system") => self.handle_system(&obj, ts_val, line_off),
                Some("pr-link") => self.handle_pr_link(&obj, ts_val),
                Some("user") | Some("assistant") | None => {
                    let Some(msg) = obj.get("message").and_then(|v| v.as_object()) else {
                        continue;
                    };
                    let role = msg
                        .get("role")
                        .and_then(|v| v.as_str())
                        .or(typ)
                        .unwrap_or("");
                    if obj.get("isCompactSummary").and_then(|v| v.as_bool()) == Some(true) {
                        self.handle_compact_summary(msg.get("content"), ts_val, line_off);
                    } else if role == "user" {
                        self.handle_user(&obj, msg, ts_val, line_off);
                    } else if role == "assistant" {
                        self.handle_assistant(&obj, msg, ts_val, line_off);
                    }
                }
                _ => {}
            }
        }
        Ok(self.messages)
    }

    fn push_msg(
        &mut self,
        role: &str,
        ts_val: Option<i64>,
        mid: Option<String>,
        blocks: Vec<Block>,
        injected: bool,
        api_id: Option<String>,
        meta: Option<MessageMeta>,
    ) -> usize {
        let idx = self.messages.len();
        self.messages.push(Message {
            role: role.to_string(),
            ts: ts_val,
            id: mid,
            turn_id: None,
            injected,
            blocks,
            meta,
        });
        self.last_api_id = api_id;
        idx
    }

    fn push_event(&mut self, ts_val: Option<i64>, kind: &str, text: Option<String>, url: Option<String>) {
        self.push_msg(
            "system",
            ts_val,
            None,
            vec![Block::Event(EventBlock {
                kind: kind.to_string(),
                text,
                url,
                full: None,
            })],
            false,
            None,
            None,
        );
    }

    fn handle_system(&mut self, obj: &Value, ts_val: Option<i64>, off: u64) {
        let sub = obj.get("subtype").and_then(|v| v.as_str()).unwrap_or("");
        match sub {
            "stop_hook_summary" => {
                if let Some(errs) = obj.get("hookErrors").and_then(|v| v.as_array()) {
                    let items: Vec<String> = errs
                        .iter()
                        .map(|e| match e.as_str() {
                            Some(s) => s.trim().to_string(),
                            None => ts::dumps_compact(e),
                        })
                        .filter(|s| !s.is_empty())
                        .collect();
                    if !items.is_empty() {
                        self.push_event(ts_val, ts::EV_HOOK, Some(items.join("\n")), None);
                    }
                }
            }
            "compact_boundary" => {
                let mut text = obj
                    .get("content")
                    .and_then(|v| v.as_str())
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .unwrap_or("Conversation compacted")
                    .to_string();
                let quant = obj
                    .get("compactMetadata")
                    .map(|cm| compaction_quant_text(cm.get("preTokens"), cm.get("postTokens")))
                    .unwrap_or_default();
                self.compact_quant = quant.clone();
                if !quant.is_empty() {
                    text = format!("{text} · {quant}");
                }
                self.push_event(ts_val, ts::EV_COMPACTION, Some(text), None);
            }
            "local_command" => {
                if let Some(c) = obj.get("content").and_then(|v| v.as_str()) {
                    let u = user_input::classify_text_blocks(&[c], 0, false);
                    let uuid = opt_str(obj.get("uuid"));
                    if u.kind == user_input::SLASH {
                        self.push_msg(
                            "user",
                            ts_val,
                            uuid,
                            vec![Block::Event(EventBlock {
                                kind: ts::EV_SLASH.to_string(),
                                text: Some(u.text),
                                url: None,
                                full: None,
                            })],
                            false,
                            None,
                            None,
                        );
                    } else if !c.trim().is_empty() {
                        let blk = make_text_block(
                            c,
                            Some(ContentRef::jsonl(&self.path_str, off, "/content")),
                        );
                        self.push_msg("user", ts_val, uuid, vec![blk], true, None, None);
                    }
                }
            }
            _ => {}
        }
    }

    fn handle_pr_link(&mut self, obj: &Value, ts_val: Option<i64>) {
        let Some(url) = opt_str(obj.get("prUrl")) else {
            return;
        };
        if !self.pr_urls.insert(url.clone()) {
            return;
        }
        let text = match obj.get("prNumber") {
            Some(Value::Number(n)) => format!("PR #{n}"),
            Some(Value::String(s)) if !s.is_empty() => format!("PR #{s}"),
            _ => "PR".to_string(),
        };
        self.push_event(ts_val, ts::EV_PR_LINK, Some(text), Some(url));
    }

    fn handle_compact_summary(&mut self, content: Option<&Value>, ts_val: Option<i64>, off: u64) {
        let summary = match content {
            Some(Value::String(s)) => s.clone(),
            Some(Value::Array(arr)) => arr
                .iter()
                .filter(|it| it.get("type").and_then(|v| v.as_str()) == Some("text"))
                .filter_map(|it| it.get("text").and_then(|v| v.as_str()))
                .collect::<Vec<_>>()
                .join("\n"),
            _ => String::new(),
        };
        if summary.trim().is_empty() {
            return;
        }
        let r = ContentRef::jsonl(&self.path_str, off, "/message/content");
        let mut block = make_summary_event(ts::EV_COMPACTION, &summary, Some(r.clone()));
        if let Some(last) = self.messages.last_mut() {
            if last.role == "system"
                && last.blocks.len() == 1
                && matches!(&last.blocks[0], Block::Event(eb) if eb.kind == ts::EV_COMPACTION)
            {
                if !self.compact_quant.is_empty() {
                    let combined = format!("{}\n\n{summary}", self.compact_quant);
                    block = make_summary_event(ts::EV_COMPACTION, &combined, Some(r));
                    self.compact_quant.clear();
                }
                last.blocks[0] = Block::Event(block);
                return;
            }
        }
        self.push_msg(
            "system",
            ts_val,
            None,
            vec![Block::Event(block)],
            false,
            None,
            None,
        );
    }

    fn claude_input_diff(raw_name: &str, inp: Option<&Value>) -> Option<CallDiff> {
        fn s<'a>(m: &'a Map<String, Value>, k: &str) -> &'a str {
            m.get(k).and_then(|v| v.as_str()).unwrap_or("")
        }
        let obj = inp?.as_object()?;
        let path = obj.get("file_path").and_then(|v| v.as_str()).unwrap_or("");
        if path.is_empty() {
            return None;
        }
        match raw_name {
            "Edit" => {
                let (a, r) = ts::line_change_counts(s(obj, "old_string"), s(obj, "new_string"));
                Some(ts::single_file_diff(path, "update", a, r))
            }
            "MultiEdit" => {
                let edits = obj.get("edits").and_then(|v| v.as_array())?;
                let mut a = 0usize;
                let mut r = 0usize;
                for e in edits {
                    if let Some(em) = e.as_object() {
                        let (x, y) =
                            ts::line_change_counts(s(em, "old_string"), s(em, "new_string"));
                        a += x;
                        r += y;
                    }
                }
                Some(ts::single_file_diff(path, "update", a, r))
            }
            "Write" => Some(ts::single_file_diff(
                path,
                "add",
                ts::count_lines(s(obj, "content")),
                0,
            )),
            _ => None,
        }
    }

    fn handle_assistant(
        &mut self,
        obj: &Value,
        msg: &Map<String, Value>,
        ts_val: Option<i64>,
        off: u64,
    ) {
        let mid = opt_str(msg.get("id"));
        let model = msg.get("model").and_then(|v| v.as_str());
        let synthetic = model == Some("<synthetic>");
        let thinking_ms = obj
            .get("thinkingDurationMs")
            .filter(|v| !v.is_boolean())
            .and_then(|v| v.as_i64().or_else(|| v.as_f64().map(|f| f as i64)))
            .filter(|&x| x >= 0);

        let replay = mid
            .as_ref()
            .map(|id| self.seen_api_ids.contains(id) && self.last_api_id.as_ref() != Some(id))
            .unwrap_or(false);

        let mut blocks: Vec<Block> = Vec::new();
        let mut events: Vec<String> = Vec::new();
        let mut pending_call_regs: Vec<(String, usize, String)> = Vec::new();

        fn push_text_helper(
            text: &str,
            mid: &Option<String>,
            replay: bool,
            synthetic: bool,
            seen_blocks: &mut HashMap<String, HashSet<String>>,
            events: &mut Vec<String>,
            blocks: &mut Vec<Block>,
        ) {
            if text.trim().is_empty() {
                return;
            }
            if let Some(api_id) = mid {
                let set = seen_blocks.entry(api_id.clone()).or_default();
                let key = format!("t:{text}");
                if replay && set.contains(&key) {
                    return;
                }
                set.insert(key);
            }
            if synthetic {
                events.push(text.to_string());
            } else {
                blocks.push(Block::Text(TextBlock {
                    text: text.to_string(),
                    full: None,
                }));
            }
        }

        match msg.get("content") {
            Some(Value::String(s)) => push_text_helper(
                s,
                &mid,
                replay,
                synthetic,
                &mut self.seen_blocks,
                &mut events,
                &mut blocks,
            ),
            Some(Value::Array(arr)) => {
                for (i, item) in arr.iter().enumerate() {
                    let Some(it_obj) = item.as_object() else {
                        continue;
                    };
                    let it_type = it_obj.get("type").and_then(|v| v.as_str()).unwrap_or("");
                    match it_type {
                        "text" => {
                            if let Some(t) = it_obj.get("text").and_then(|v| v.as_str()) {
                                push_text_helper(
                                    t,
                                    &mid,
                                    replay,
                                    synthetic,
                                    &mut self.seen_blocks,
                                    &mut events,
                                    &mut blocks,
                                );
                            }
                        }
                        "thinking" | "redacted_thinking" => {
                            let text = it_obj
                                .get("thinking")
                                .and_then(|v| v.as_str())
                                .unwrap_or("");
                            let has_sig = opt_str(it_obj.get("signature")).is_some();
                            let redacted =
                                it_type == "redacted_thinking" || (text.trim().is_empty() && has_sig);
                            if text.trim().is_empty() && !redacted {
                                continue;
                            }
                            if let Some(ref api_id) = mid {
                                let set = self.seen_blocks.entry(api_id.clone()).or_default();
                                let key = format!("k:{has_sig}:{text}");
                                if replay && set.contains(&key) {
                                    continue;
                                }
                                set.insert(key);
                            }
                            blocks.push(Block::Thinking(make_thinking(
                                text,
                                None,
                                thinking_ms,
                                Some(ContentRef::jsonl(
                                    &self.path_str,
                                    off,
                                    format!("/message/content/{i}/thinking"),
                                )),
                                Some(redacted),
                            )));
                        }
                        "tool_use" | "server_tool_use" => {
                            let cid = it_obj
                                .get("id")
                                .and_then(|v| v.as_str())
                                .unwrap_or("")
                                .to_string();
                            if !cid.is_empty() && !self.seen_tool_use.insert(cid.clone()) {
                                continue;
                            }
                            let raw = it_obj
                                .get("name")
                                .and_then(|v| v.as_str())
                                .unwrap_or("unknown");
                            let inp = it_obj.get("input");
                            let pj = inp.map(ts::dumps_compact).unwrap_or_default();
                            let p = ts::preview_chars(&pj, INPUT_PREVIEW_CHARS);
                            let n_tool = ts::normalize_tool("claude", raw, None);
                            let (kind, title, detail) = ts::claude_tool_title(
                                raw,
                                &n_tool.kind,
                                n_tool.server.as_deref(),
                                inp,
                            );
                            let diff = Self::claude_input_diff(raw, inp);
                            let tc_blk = ToolCallBlock {
                                id: cid.clone(),
                                raw_name: raw.to_string(),
                                kind,
                                title,
                                detail,
                                server: n_tool.server,
                                input_preview: p.text,
                                input_total_len: p.total_len,
                                input_full: if p.truncated {
                                    Some(ContentRef::jsonl(
                                        &self.path_str,
                                        off,
                                        format!("/message/content/{i}/input"),
                                    ))
                                } else {
                                    None
                                },
                                diff,
                                by_user: false,
                            };
                            let local_idx = blocks.len();
                            blocks.push(Block::ToolCall(tc_blk));
                            if !cid.is_empty() {
                                pending_call_regs.push((cid, local_idx, raw.to_string()));
                            }
                        }
                        _ => {}
                    }
                }
            }
            _ => {}
        }

        for text in events {
            self.push_event(ts_val, ts::EV_INFO, Some(text), None);
        }
        if blocks.is_empty() {
            return;
        }

        let meta = Self::extract_claude_meta(msg, if synthetic { None } else { model });
        let uuid = opt_str(obj.get("uuid"));

        let (msg_idx, block_base) = if let Some(ref api_id) = mid {
            let can_append = self
                .messages
                .last()
                .map(|l| l.role == "assistant")
                .unwrap_or(false)
                && self.last_api_id.as_ref() == Some(api_id);
            if can_append {
                let last_idx = self.messages.len() - 1;
                let base = self.messages[last_idx].blocks.len();
                self.messages[last_idx].blocks.extend(blocks);
                let prev_m = self.messages[last_idx].meta.take();
                self.messages[last_idx].meta = merge_meta(prev_m, meta);
                (last_idx, base)
            } else if let Some(&first_idx) = self.api_msg_indices.get(api_id) {
                let prev_m = self.messages[first_idx].meta.take();
                let model_only = meta.as_ref().and_then(|m| {
                    m.model.as_ref().map(|mdl| MessageMeta {
                        model: Some(mdl.clone()),
                        ..Default::default()
                    })
                });
                self.messages[first_idx].meta = merge_meta(prev_m, meta);
                let idx = self.push_msg(
                    "assistant",
                    ts_val,
                    uuid,
                    blocks,
                    false,
                    Some(api_id.clone()),
                    model_only,
                );
                (idx, 0)
            } else {
                let idx = self.push_msg(
                    "assistant",
                    ts_val,
                    uuid,
                    blocks,
                    false,
                    Some(api_id.clone()),
                    meta,
                );
                self.api_msg_indices.insert(api_id.clone(), idx);
                (idx, 0)
            }
        } else {
            let idx = self.push_msg("assistant", ts_val, uuid, blocks, false, None, meta);
            (idx, 0)
        };

        for (cid, local_bi, raw_name) in pending_call_regs {
            self.calls
                .insert(cid, (msg_idx, block_base + local_bi, raw_name, ts_val));
        }

        if let Some(api_id) = mid {
            self.seen_api_ids.insert(api_id.clone());
            self.last_api_id = Some(api_id);
        }
    }

    fn extract_claude_meta(msg: &Map<String, Value>, model: Option<&str>) -> Option<MessageMeta> {
        let usage = msg
            .get("usage")
            .filter(|u| u.get("estimated").and_then(|v| v.as_bool()) != Some(true));
        let tok = |k: &str| usage.and_then(|u| pos_int(u.get(k)));
        let meta = MessageMeta {
            model: model.filter(|s| !s.is_empty()).map(str::to_string),
            input_tokens: tok("input_tokens"),
            output_tokens: tok("output_tokens"),
            cache_read_tokens: tok("cache_read_input_tokens"),
            cache_write_tokens: tok("cache_creation_input_tokens"),
            stop_reason: opt_str(msg.get("stop_reason")),
            ..Default::default()
        };
        if meta.is_empty() { None } else { Some(meta) }
    }

    fn handle_user(
        &mut self,
        obj: &Value,
        msg: &Map<String, Value>,
        ts_val: Option<i64>,
        off: u64,
    ) {
        let content = msg.get("content");
        let tur = obj.get("toolUseResult").filter(|v| v.is_object());
        let mut texts: Vec<String> = Vec::new();
        let mut result_items: Vec<(usize, Value)> = Vec::new();
        let mut images: Vec<Block> = Vec::new();

        match content {
            Some(Value::String(s)) => texts.push(s.clone()),
            Some(Value::Array(arr)) => {
                for (i, it) in arr.iter().enumerate() {
                    let Some(it_obj) = it.as_object() else {
                        continue;
                    };
                    match it_obj.get("type").and_then(|v| v.as_str()).unwrap_or("") {
                        "text" => {
                            if let Some(t) = it_obj.get("text").and_then(|v| v.as_str()) {
                                texts.push(t.to_string());
                            }
                        }
                        "image" => {
                            if let Some(src) = it_obj.get("source").and_then(|v| v.as_object()) {
                                if src.get("type").and_then(|v| v.as_str()) == Some("base64") {
                                    if let Some(data) = src.get("data").and_then(|v| v.as_str()) {
                                        let mt = src.get("media_type").and_then(|v| v.as_str());
                                        images.push(Block::Image {
                                            image: image_ref_b64(
                                                data.len(),
                                                mt,
                                                Some(ContentRef::jsonl(
                                                    &self.path_str,
                                                    off,
                                                    format!("/message/content/{i}/source/data"),
                                                )),
                                                None,
                                            ),
                                        });
                                    }
                                }
                            }
                        }
                        "tool_result" => result_items.push((i, it.clone())),
                        _ => {}
                    }
                }
            }
            _ => {}
        }

        let Some(u) = user_input::classify_claude_record(obj) else {
            return;
        };
        let single_tur = if result_items.len() == 1 { tur } else { None };
        let mut blocks: Vec<Block> = Vec::new();
        for (i, it) in &result_items {
            if let Some(tr_blk) = self.build_claude_tool_result(it, *i, single_tur, ts_val, off) {
                blocks.push(Block::ToolResult(tr_blk));
            }
        }

        let uuid = opt_str(obj.get("uuid"));
        let mut injected = false;
        let mut new_user_bash_cid: Option<String> = None;

        match u.kind {
            user_input::QUESTION => blocks.push(Block::Text(TextBlock {
                text: u.text,
                full: None,
            })),
            user_input::SLASH => blocks.push(Block::Event(EventBlock {
                kind: ts::EV_SLASH.into(),
                text: Some(u.text),
                url: None,
                full: None,
            })),
            user_input::ABORTED => blocks.push(Block::Event(EventBlock {
                kind: ts::EV_ABORTED.into(),
                text: Some(u.text),
                url: None,
                full: None,
            })),
            user_input::BASH => {
                let first = texts
                    .iter()
                    .find(|t| !t.trim().is_empty())
                    .map(String::as_str)
                    .unwrap_or("");
                let cid = format!("user-bash-{}", uuid.as_deref().unwrap_or(""));
                let p = ts::preview_chars(&u.text, INPUT_PREVIEW_CHARS);
                blocks.push(Block::ToolCall(ToolCallBlock {
                    id: cid.clone(),
                    raw_name: "Bash".into(),
                    kind: ts::refine_shell_kind(&u.text).to_string(),
                    title: ts::one_line_title(&u.text),
                    input_preview: p.text,
                    input_total_len: p.total_len,
                    by_user: true,
                    ..Default::default()
                }));
                if let Some(res) = Self::bash_result_from_tags(&cid, first) {
                    blocks.push(Block::ToolResult(res));
                }
                new_user_bash_cid = Some(cid);
            }
            user_input::BASH_OUTPUT => {
                let joined = texts.join("\n");
                if self.attach_bash_output(&joined) {
                    if blocks.is_empty() {
                        return;
                    }
                } else {
                    injected = true;
                    blocks.push(Block::Text(TextBlock {
                        text: texts.join("\n\n"),
                        full: None,
                    }));
                }
            }
            user_input::INJECTED => {
                injected = true;
                match content {
                    Some(Value::String(s)) => {
                        blocks.push(make_text_block(
                            s,
                            Some(ContentRef::jsonl(&self.path_str, off, "/message/content")),
                        ));
                    }
                    Some(Value::Array(arr)) => {
                        for (ix, it) in arr.iter().enumerate() {
                            if it.get("type").and_then(|v| v.as_str()) == Some("text") {
                                if let Some(t) = it.get("text").and_then(|v| v.as_str()) {
                                    blocks.push(make_text_block(
                                        t,
                                        Some(ContentRef::jsonl(
                                            &self.path_str,
                                            off,
                                            format!("/message/content/{ix}/text"),
                                        )),
                                    ));
                                }
                            }
                        }
                    }
                    _ => {}
                }
            }
            user_input::COMPACT => {
                self.handle_compact_summary(content, ts_val, off);
                if blocks.is_empty() {
                    return;
                }
            }
            _ => {}
        }

        blocks.extend(images);
        if blocks.is_empty() {
            return;
        }
        let all_results = blocks.iter().all(|b| matches!(b, Block::ToolResult(_)));
        let role = if all_results { "tool" } else { "user" };
        let m_idx = self.push_msg(role, ts_val, uuid, blocks, injected, None, None);

        if let Some(cid) = new_user_bash_cid {
            self.last_user_bash = Some((m_idx, cid));
        } else if u.kind != user_input::BASH_OUTPUT {
            self.last_user_bash = None;
        }
    }

    fn bash_result_from_tags(cid: &str, text: &str) -> Option<ToolResultBlock> {
        let out = tag_content(text, "bash-stdout");
        let err = tag_content(text, "bash-stderr");
        if out.is_none() && err.is_none() {
            return None;
        }
        let out_s = out.unwrap_or("").trim_end();
        let err_s = err.unwrap_or("").trim_end();
        let combined = match (out_s.is_empty(), err_s.is_empty()) {
            (false, true) => out_s.to_string(),
            (true, false) => err_s.to_string(),
            _ => format!("{out_s}\n{err_s}"),
        };
        let st = if err_s.is_empty() {
            ts::ST_SUCCESS
        } else {
            ts::ST_UNKNOWN
        };
        Some(make_result(
            cid,
            st,
            &combined,
            None,
            None,
            None,
            Vec::new(),
            None,
        ))
    }

    fn attach_bash_output(&mut self, text: &str) -> bool {
        let Some((m_idx, ref cid)) = self.last_user_bash else {
            return false;
        };
        let cid_cloned = cid.clone();
        let Some(m) = self.messages.get_mut(m_idx) else {
            return false;
        };
        if m.blocks
            .iter()
            .any(|b| matches!(b, Block::ToolResult(tr) if tr.call_id == cid_cloned))
        {
            return false;
        }
        let Some(res) = Self::bash_result_from_tags(&cid_cloned, text) else {
            return false;
        };
        m.blocks.push(Block::ToolResult(res));
        true
    }

    fn in_session_dir(&self, saved: &str) -> bool {
        let Some(ref dir_norm) = self.session_dir_norm else {
            return false;
        };
        let p = Path::new(saved);
        if !p.is_file() {
            return false;
        }
        let s_norm = normcase_path(saved);
        s_norm.starts_with(&format!("{dir_norm}/"))
            || s_norm.starts_with(&format!("{dir_norm}\\"))
    }

    fn build_claude_tool_result(
        &mut self,
        item: &Value,
        index: usize,
        tur: Option<&Value>,
        ts_val: Option<i64>,
        off: u64,
    ) -> Option<ToolResultBlock> {
        let call_id = item
            .get("tool_use_id")
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .to_string();
        if !call_id.is_empty() && !self.seen_tool_result.insert(call_id.clone()) {
            return None;
        }
        let base = format!("/message/content/{index}/content");
        let mut images: Vec<ImageRef> = Vec::new();
        let mut pointer: Option<String> = None;
        let mut text = String::new();

        match item.get("content") {
            Some(Value::String(s)) => {
                text = s.clone();
                pointer = Some(base);
            }
            Some(Value::Array(arr)) => {
                let mut parts: Vec<(usize, &str)> = Vec::new();
                for (j, part) in arr.iter().enumerate() {
                    let Some(p_obj) = part.as_object() else {
                        continue;
                    };
                    match p_obj.get("type").and_then(|v| v.as_str()).unwrap_or("") {
                        "text" => {
                            if let Some(t) = p_obj.get("text").and_then(|v| v.as_str()) {
                                parts.push((j, t));
                            }
                        }
                        "image" => {
                            if let Some(src) = p_obj.get("source").and_then(|v| v.as_object()) {
                                if src.get("type").and_then(|v| v.as_str()) == Some("base64") {
                                    if let Some(data) = src.get("data").and_then(|v| v.as_str()) {
                                        images.push(image_ref_b64(
                                            data.len(),
                                            src.get("media_type").and_then(|v| v.as_str()),
                                            Some(ContentRef::jsonl(
                                                &self.path_str,
                                                off,
                                                format!("{base}/{j}/source/data"),
                                            )),
                                            None,
                                        ));
                                    }
                                }
                            }
                        }
                        _ => {}
                    }
                }
                if parts.len() == 1 {
                    text = parts[0].1.to_string();
                    pointer = Some(format!("{base}/{}/text", parts[0].0));
                } else if !parts.is_empty() {
                    text = parts.into_iter().map(|(_, t)| t).collect::<Vec<_>>().join("\n");
                    pointer = Some(base);
                }
            }
            _ => {}
        }

        if text.contains("<system-reminder>") {
            text = strip_system_reminders(&text);
        }
        let p = ts::preview(&text);
        let is_error = item.get("is_error").and_then(|v| v.as_bool()) == Some(true);
        let interrupted = tur
            .and_then(|t| t.get("interrupted"))
            .and_then(|v| v.as_bool())
            == Some(true);
        let status = if interrupted {
            ts::ST_INTERRUPTED
        } else if is_error {
            ts::ST_ERROR
        } else {
            ts::ST_SUCCESS
        };

        let slot = if call_id.is_empty() {
            None
        } else {
            self.calls.get(&call_id).cloned()
        };
        let is_shell = slot
            .as_ref()
            .map(|(_, _, rn, _)| rn == "Bash")
            .unwrap_or(false);
        let mut exit_code = ts::parse_exit_code(&text);
        if exit_code.is_none() {
            let background = tur
                .and_then(|t| t.get("backgroundTaskId"))
                .filter(|v| !v.is_null())
                .is_some();
            if is_shell && status == ts::ST_SUCCESS && !background {
                exit_code = Some(0);
            }
        }
        let duration_ms = match (is_shell, slot.as_ref().and_then(|s| s.3), ts_val) {
            (true, Some(c_ts), Some(r_ts)) if r_ts >= c_ts => Some(r_ts - c_ts),
            _ => None,
        };
        let saved = tur.and_then(|t| opt_str(t.get("persistedOutputPath")));
        let full = if p.truncated {
            if let Some(ref sp) = saved.as_ref().filter(|s| self.in_session_dir(s)) {
                Some(ContentRef::file((*sp).clone()))
            } else {
                pointer.map(|ptr| ContentRef::jsonl(&self.path_str, off, ptr))
            }
        } else {
            None
        };

        if let Some((m_idx, b_idx, _, _)) = slot {
            self.backfill_claude_call(m_idx, b_idx, status, tur);
        }

        Some(ToolResultBlock {
            call_id,
            status: status.to_string(),
            preview: p.text,
            total_len: p.total_len,
            line_count: p.line_count,
            truncated: p.truncated,
            full,
            exit_code,
            duration_ms,
            images,
            saved_path: saved,
        })
    }

    fn backfill_claude_call(
        &mut self,
        msg_idx: usize,
        block_idx: usize,
        status: &str,
        tur: Option<&Value>,
    ) {
        let Some(Block::ToolCall(call)) = self
            .messages
            .get_mut(msg_idx)
            .and_then(|m| m.blocks.get_mut(block_idx))
        else {
            return;
        };
        match call.raw_name.as_str() {
            "Edit" | "MultiEdit" | "Write" => {
                if status != ts::ST_SUCCESS {
                    call.diff = None;
                    return;
                }
                let Some(t) = tur else {
                    return;
                };
                let op = match t.get("type").and_then(|v| v.as_str()) {
                    Some("create") => Some("add"),
                    Some("update") => Some("update"),
                    _ => None,
                };
                let path = t.get("filePath").and_then(|v| v.as_str());
                let (a, r) = structured_patch_counts(t.get("structuredPatch"));
                let patch = if a + r > 0 { Some((a, r)) } else { None };
                if op.is_none() && patch.is_none() {
                    return;
                }
                let d = call
                    .diff
                    .get_or_insert_with(|| ts::single_file_diff("", "update", 0, 0));
                if d.files.is_empty() {
                    d.files.push(DiffFileEntry {
                        path: String::new(),
                        op: "update".into(),
                        added: 0,
                        removed: 0,
                    });
                }
                if let Some(o) = op {
                    d.files[0].op = o.to_string();
                }
                if let Some(p) = path {
                    d.files[0].path = p.to_string();
                }
                if let Some((pa, pr)) = patch {
                    d.files[0].added = pa;
                    d.files[0].removed = pr;
                }
                d.added = d.files[0].added;
                d.removed = d.files[0].removed;
            }
            "Agent" | "Task" => {
                if call.detail.is_none() {
                    if let Some(rm) = tur.and_then(|t| opt_str(t.get("resolvedModel"))) {
                        call.detail = Some(rm);
                    }
                }
            }
            _ => {}
        }
    }
}

// ---------------------------------------------------------------------------
// 2. Codex adapter
// ---------------------------------------------------------------------------

const VSCODE_CTX: &str = "# Context from my IDE setup:";
const CODEX_MARKER: &str = "my request for codex";

static EXEC_CMD_RE: Lazy<Regex> = Lazy::new(|| {
    Regex::new(r#"exec_command\(\s*\{\s*"?cmd"?\s*:\s*("(?:[^"\\]|\\.)*")"#).expect("valid regex")
});
static EXEC_WORKDIR_RE: Lazy<Regex> = Lazy::new(|| {
    Regex::new(r#""?workdir"?\s*:\s*("(?:[^"\\]|\\.)*")"#).expect("valid regex")
});
static EXEC_MCP_RE: Lazy<Regex> =
    Lazy::new(|| Regex::new(r"tools\.(mcp__[A-Za-z0-9_\-]+)\s*\(").expect("valid regex"));

fn is_image_wrapper(text: &str) -> bool {
    text == "</image>"
        || (text.starts_with("<image ") && text.ends_with('>') && !text.contains('\n'))
}

fn codex_ide_prompt(text: &str) -> Option<String> {
    let norm = text.replace("\r\n", "\n");
    let lines: Vec<&str> = norm.split('\n').collect();
    let mut prompt: Option<String> = None;
    for (i, line) in lines.iter().enumerate() {
        let s = line.trim();
        if !s.starts_with('#') {
            continue;
        }
        let heading = s.trim_start_matches('#').trim_start();
        if !heading.to_lowercase().starts_with(CODEX_MARKER) {
            continue;
        }
        let suffix = heading[CODEX_MARKER.len()..].trim_start();
        let inline = if suffix.is_empty() {
            ""
        } else if suffix.starts_with([':', '：', '-', '—']) {
            suffix
                .trim_start_matches([' ', '\t', ':', '：', '-', '—'])
                .trim()
        } else {
            continue;
        };
        if !inline.is_empty() {
            prompt = Some(inline.to_string());
        } else {
            let following = lines[i + 1..].join("\n").trim().to_string();
            prompt = if following.is_empty() {
                None
            } else {
                Some(following)
            };
        }
    }
    prompt
}

fn decode_js_string(lit: &str) -> String {
    if let Ok(s) = serde_json::from_str::<String>(lit) {
        return s;
    }
    if let Ok(s) = serde_json::from_str::<String>(&lit.replace("\\'", "'")) {
        return s;
    }
    lit.trim_matches('"').to_string()
}

fn is_shell_program(p: &str) -> bool {
    let base = p.rsplit('/').next().unwrap_or(p);
    matches!(base, "zsh" | "bash" | "sh" | "fish" | "dash")
}

pub fn codex_command(value: Option<&Value>) -> String {
    match value {
        Some(Value::String(raw)) => {
            let s = raw.trim_start();
            let mut it = s.splitn(3, ' ');
            if let (Some(p0), Some(p1), Some(p2)) = (it.next(), it.next(), it.next()) {
                if is_shell_program(p0) && matches!(p1, "-lc" | "-c") {
                    let rest = p2.trim();
                    for q in ['\'', '"'] {
                        if rest.len() >= 2 && rest.starts_with(q) && rest.ends_with(q) {
                            return rest[1..rest.len() - 1].to_string();
                        }
                    }
                    return rest.to_string();
                }
            }
            raw.clone()
        }
        Some(Value::Array(arr)) => {
            let parts: Vec<&str> = arr.iter().filter_map(|v| v.as_str()).collect();
            if parts.len() == 3
                && is_shell_program(parts[0])
                && matches!(parts[1], "-lc" | "-c" | "-l -c")
            {
                return parts[2].to_string();
            }
            parts.join(" ")
        }
        _ => String::new(),
    }
}

fn strip_output_header(text: &str) -> (String, Option<i64>, Option<i64>, bool) {
    let mut exit_code: Option<i64> = None;
    let mut duration: Option<i64> = None;
    let mut failed = false;
    let mut rest = text;

    for _ in 0..8 {
        let (raw_line, after_opt) = match rest.split_once('\n') {
            Some((l, a)) => (l, Some(a)),
            None => (rest, None),
        };
        let line = raw_line.trim_end_matches('\r');
        if line == "Output:" {
            return (
                after_opt.unwrap_or("").to_string(),
                exit_code,
                duration,
                failed,
            );
        }
        if let Some(st) = line.strip_prefix("Script ") {
            if st.contains("fail") || st.contains("error") {
                failed = true;
            }
        } else if let Some(wt) = line.strip_prefix("Wall time") {
            let s = wt.trim_start_matches(':').trim();
            if let Some(sec_str) = s.strip_suffix("seconds") {
                if let Ok(sec) = sec_str.trim().parse::<f64>() {
                    duration = Some((sec * 1000.0).round() as i64);
                }
            }
        } else if let Some(code_s) = line
            .strip_prefix("Process exited with code ")
            .or_else(|| line.strip_prefix("Exit code: "))
        {
            if let Ok(ec) = code_s.trim().parse::<i64>() {
                exit_code = Some(ec);
            }
        } else if !(line.starts_with("Chunk ID:")
            || line.starts_with("Original token count:")
            || line.starts_with("Process running with session ID"))
        {
            break;
        }
        match after_opt {
            Some(a) if !a.is_empty() => rest = a,
            _ => break,
        }
    }
    (text.to_string(), None, None, false)
}

fn legacy_shell_output(text: &str) -> Option<(String, Option<i64>, Option<i64>)> {
    if !text.trim_start().starts_with(r#"{"output""#) {
        return None;
    }
    let d: Value = serde_json::from_str(text).ok()?;
    let out = d.get("output")?.as_str()?.to_string();
    let meta = d.get("metadata");
    let ec = meta
        .and_then(|m| m.get("exit_code"))
        .filter(|v| !v.is_boolean())
        .and_then(|v| v.as_i64());
    let ds = meta
        .and_then(|m| m.get("duration_seconds"))
        .filter(|v| !v.is_boolean())
        .and_then(|v| v.as_f64())
        .map(|s| (s * 1000.0).round() as i64);
    Some((out, ec, ds))
}

fn apply_patch_rejected(output: &str) -> bool {
    let o = output.trim_start();
    o.starts_with("apply_patch verification failed") || o.starts_with("patch rejected")
}

pub fn parse_apply_patch(patch: &str) -> Vec<DiffFileEntry> {
    let mut files: Vec<DiffFileEntry> = Vec::new();
    for line in ts::split_lines_lf(patch) {
        if let Some(p) = line.strip_prefix("*** Add File:") {
            files.push(DiffFileEntry {
                path: p.trim().to_string(),
                op: "add".into(),
                added: 0,
                removed: 0,
            });
            continue;
        }
        if let Some(p) = line.strip_prefix("*** Update File:") {
            files.push(DiffFileEntry {
                path: p.trim().to_string(),
                op: "update".into(),
                added: 0,
                removed: 0,
            });
            continue;
        }
        if let Some(p) = line.strip_prefix("*** Delete File:") {
            files.push(DiffFileEntry {
                path: p.trim().to_string(),
                op: "delete".into(),
                added: 0,
                removed: 0,
            });
            continue;
        }
        if let Some(p) = line.strip_prefix("*** Move to:") {
            if let Some(last) = files.last_mut() {
                last.op = "rename".into();
                last.path = p.trim().to_string();
            }
            continue;
        }
        if line.starts_with("*** End Patch") {
            break;
        }
        if line.starts_with("***") {
            continue;
        }
        if let Some(last) = files.last_mut() {
            if line.starts_with('+') {
                last.added += 1;
            } else if line.starts_with('-') && last.op != "add" {
                last.removed += 1;
            }
        }
    }
    files
}

fn codex_msg_text(content: Option<&Value>) -> String {
    match content {
        Some(Value::String(s)) => s.clone(),
        Some(Value::Array(arr)) => arr
            .iter()
            .filter_map(|it| it.get("text").and_then(|v| v.as_str()))
            .collect::<Vec<_>>()
            .join("\n"),
        _ => String::new(),
    }
}

struct CodexTranscriptBuilder<'a> {
    path: &'a Path,
    path_str: String,
    cancel: Option<&'a AtomicBool>,
    messages: Vec<Message>,
    turn_id: Option<String>,
    last_model: Option<String>,
    pending_model: Option<(String, Option<i64>)>,
    prev_tok: [i64; 5],
    pending_tok: [i64; 5], // inp, out, cr, cw, reas
    calls: HashMap<String, (usize, usize, String)>, // call_id -> (msg_idx, blk_idx, flavor)
    open_calls: Vec<String>,
    last_compaction_idx: Option<usize>,
    session_id: Option<String>,
    cwd: Option<String>,
    n: usize,
}

impl<'a> CodexTranscriptBuilder<'a> {
    fn new(path: &'a Path, cancel: Option<&'a AtomicBool>) -> Self {
        Self {
            path,
            path_str: path.to_string_lossy().into_owned(),
            cancel,
            messages: Vec::new(),
            turn_id: None,
            last_model: None,
            pending_model: None,
            prev_tok: [0; 5],
            pending_tok: [0; 5],
            calls: HashMap::new(),
            open_calls: Vec::new(),
            last_compaction_idx: None,
            session_id: None,
            cwd: None,
            n: 0,
        }
    }

    fn content_ref(&self, pointer: &str) -> ContentRef {
        ContentRef::jsonl_idx("codex", &self.path_str, self.n, pointer)
    }

    fn add_tok_to_meta(
        m: &mut Message,
        inp: i64,
        out: i64,
        cr: i64,
        cw: i64,
        reas: i64,
        model: Option<&str>,
    ) {
        let meta = m.meta.get_or_insert_with(|| MessageMeta {
            model: model.map(str::to_string),
            ..Default::default()
        });
        if meta.model.is_none() {
            meta.model = model.map(str::to_string);
        }
        if inp > 0 {
            meta.input_tokens = Some(meta.input_tokens.unwrap_or(0) + inp);
        }
        if out > 0 {
            meta.output_tokens = Some(meta.output_tokens.unwrap_or(0) + out);
        }
        if cr > 0 {
            meta.cache_read_tokens = Some(meta.cache_read_tokens.unwrap_or(0) + cr);
        }
        if cw > 0 {
            meta.cache_write_tokens = Some(meta.cache_write_tokens.unwrap_or(0) + cw);
        }
        if reas > 0 {
            meta.reasoning_tokens = Some(meta.reasoning_tokens.unwrap_or(0) + reas);
        }
    }

    fn flush_model(&mut self) {
        if let Some((mdl, ts_val)) = self.pending_model.take() {
            self.messages.push(Message {
                role: "system".into(),
                ts: ts_val,
                id: None,
                turn_id: self.turn_id.clone(),
                injected: false,
                blocks: vec![Block::Event(EventBlock {
                    kind: ts::EV_MODEL_CHANGE.into(),
                    text: Some(mdl),
                    url: None,
                    full: None,
                })],
                meta: None,
            });
        }
    }

    fn push(&mut self, role: &str, ts_val: Option<i64>, mid: Option<String>, blocks: Vec<Block>, injected: bool) -> usize {
        self.flush_model();
        self.last_compaction_idx = None;
        let idx = self.messages.len();
        self.messages.push(Message {
            role: role.to_string(),
            ts: ts_val,
            id: mid,
            turn_id: self.turn_id.clone(),
            injected,
            blocks,
            meta: None,
        });
        idx
    }

    fn push_assistant(
        &mut self,
        ts_val: Option<i64>,
        mid: Option<String>,
        blocks: Vec<Block>,
    ) -> (usize, usize) {
        self.flush_model();
        let can_merge = self
            .messages
            .last()
            .map(|last| {
                last.role == "assistant"
                    && last.turn_id == self.turn_id
                    && !last.blocks.is_empty()
                    && last.blocks.iter().all(|b| matches!(b, Block::Thinking(_)))
            })
            .unwrap_or(false);

        let (m_idx, blk_base) = if can_merge {
            let idx = self.messages.len() - 1;
            let base = self.messages[idx].blocks.len();
            self.messages[idx].blocks.extend(blocks);
            if ts_val.is_some() {
                self.messages[idx].ts = ts_val;
            }
            if mid.is_some() {
                self.messages[idx].id = mid;
            }
            self.last_compaction_idx = None;
            (idx, base)
        } else {
            let idx = self.push("assistant", ts_val, mid, blocks, false);
            if let Some(ref mdl) = self.last_model {
                self.messages[idx].meta = Some(MessageMeta {
                    model: Some(mdl.clone()),
                    ..Default::default()
                });
            }
            (idx, 0)
        };

        if self.pending_tok.iter().any(|&v| v != 0) {
            let [inp, out, cr, cw, reas] = self.pending_tok;
            self.pending_tok = [0; 5];
            Self::add_tok_to_meta(
                &mut self.messages[m_idx],
                inp,
                out,
                cr,
                cw,
                reas,
                self.last_model.as_deref(),
            );
        }
        (m_idx, blk_base)
    }

    fn start_turn(&mut self, turn: String) {
        if self.turn_id.as_deref() != Some(turn.as_str()) {
            self.pending_tok = [0; 5];
            self.turn_id = Some(turn);
        }
        self.flush_model();
    }

    fn note_model(&mut self, model: String, ts_val: Option<i64>) {
        if let Some(ref prev) = self.last_model {
            if prev != &model {
                self.pending_model = Some((model.clone(), ts_val));
            }
        }
        self.last_model = Some(model);
    }

    fn compaction_event(&mut self, ts_val: Option<i64>, summary_block: Option<EventBlock>) {
        if let Some(idx) = self.last_compaction_idx {
            if let Some(sb) = summary_block {
                if let Some(Block::Event(eb)) = self.messages.get_mut(idx).and_then(|m| m.blocks.first_mut()) {
                    if eb.text.is_none() {
                        *eb = sb;
                    }
                }
            }
            return;
        }
        let blk = summary_block.unwrap_or(EventBlock {
            kind: ts::EV_COMPACTION.into(),
            text: None,
            url: None,
            full: None,
        });
        let idx = self.push("system", ts_val, None, vec![Block::Event(blk)], false);
        self.last_compaction_idx = Some(idx);
    }

    fn abort_turn(&mut self, ts_val: Option<i64>, reason: String) {
        let open: Vec<String> = self.open_calls.drain(..).collect();
        for cid in open {
            self.calls.remove(&cid);
            let res = make_result(
                &cid,
                ts::ST_INTERRUPTED,
                "",
                None,
                None,
                None,
                Vec::new(),
                None,
            );
            self.push("tool", ts_val, None, vec![Block::ToolResult(res)], false);
        }
        self.push(
            "system",
            ts_val,
            None,
            vec![Block::Event(EventBlock {
                kind: ts::EV_ABORTED.into(),
                text: Some(reason),
                url: None,
                full: None,
            })],
            false,
        );
    }

    fn register_call(
        &mut self,
        ts_val: Option<i64>,
        mid: Option<String>,
        call: ToolCallBlock,
        flavor: &str,
    ) {
        let cid = call.id.clone();
        let (m_idx, blk_base) = self.push_assistant(ts_val, mid, vec![Block::ToolCall(call)]);
        if !cid.is_empty() {
            self.open_calls.retain(|x| x != &cid);
            self.open_calls.push(cid.clone());
            self.calls.insert(cid, (m_idx, blk_base, flavor.to_string()));
        }
    }

    fn run(&mut self) -> Result<(), String> {
        let mut cancel_err: Option<String> = None;
        let mut idx = 0usize;
        codex::events_with_user_messages(self.path, |obj, umsg_opt| {
            if cancel_err.is_some() {
                return false;
            }
            self.n = idx;
            if idx % 32 == 0 {
                if let Err(e) = check_cancel(self.cancel) {
                    cancel_err = Some(e);
                    return false;
                }
            }
            idx += 1;
            let Some(pl) = obj.get("payload").and_then(|v| v.as_object()) else {
                return true;
            };
            let ts_val = parse_timestamp_ms(obj.get("timestamp"));
            let top = obj.get("type").and_then(|v| v.as_str()).unwrap_or("");
            match top {
                "session_meta" => {
                    if self.session_id.is_none() {
                        self.session_id =
                            opt_str(pl.get("id")).or_else(|| opt_str(pl.get("session_id")));
                    }
                    if self.cwd.is_none() {
                        self.cwd = opt_str(pl.get("cwd"));
                    }
                }
                "turn_context" => {
                    if let Some(tid) = opt_str(pl.get("turn_id")) {
                        self.start_turn(tid);
                    }
                    if let Some(mdl) = opt_str(pl.get("model")) {
                        self.last_model = Some(mdl);
                    }
                }
                "compacted" => {
                    let blk = pl
                        .get("message")
                        .and_then(|v| v.as_str())
                        .filter(|s| !s.trim().is_empty())
                        .map(|msg| {
                            make_summary_event(
                                ts::EV_COMPACTION,
                                msg,
                                Some(self.content_ref("/payload/message")),
                            )
                        });
                    self.compaction_event(ts_val, blk);
                }
                "event_msg" => {
                    let umsg_text = umsg_opt.map(|u| u.text);
                    self.handle_event_msg(pl, ts_val, umsg_text);
                }
                "response_item" => {
                    let umsg_text = umsg_opt.map(|u| u.text);
                    self.handle_response_item(pl, ts_val, umsg_text);
                }
                _ => {}
            }
            true
        });
        if let Some(err) = cancel_err {
            return Err(err);
        }
        Ok(())
    }

    fn push_question(&mut self, mut text: String, ts_val: Option<i64>, mid: Option<String>) {
        if text.starts_with(VSCODE_CTX) {
            if let Some(extracted) = codex_ide_prompt(&text) {
                text = extracted;
            }
        }
        self.push(
            "user",
            ts_val,
            mid,
            vec![Block::Text(TextBlock { text, full: None })],
            false,
        );
    }

    fn handle_event_msg(
        &mut self,
        pl: &Map<String, Value>,
        ts_val: Option<i64>,
        umsg_text: Option<String>,
    ) {
        let sub = pl.get("type").and_then(|v| v.as_str()).unwrap_or("");
        match sub {
            "user_message" => {
                if let Some(txt) = umsg_text {
                    self.push_question(txt, ts_val, opt_str(pl.get("id")));
                }
            }
            "task_started" => {
                if let Some(tid) = opt_str(pl.get("turn_id")) {
                    self.start_turn(tid);
                }
            }
            "turn_aborted" => {
                let reason = match pl.get("reason") {
                    Some(Value::String(s)) if !s.is_empty() => s.clone(),
                    Some(v) if !v.is_null() => ts::dumps_compact(v),
                    _ => "interrupted".to_string(),
                };
                self.abort_turn(ts_val, reason);
            }
            "thread_settings_applied" => {
                if let Some(mdl) = pl
                    .get("thread_settings")
                    .and_then(|v| v.get("model"))
                    .and_then(|v| v.as_str())
                    .filter(|s| !s.is_empty())
                {
                    self.note_model(mdl.to_string(), ts_val);
                }
            }
            "context_compacted" => self.compaction_event(ts_val, None),
            "patch_apply_end" => self.handle_patch_end(pl),
            "token_count" => self.handle_token_count(pl),
            _ => {}
        }
    }

    fn handle_token_count(&mut self, pl: &Map<String, Value>) {
        const KEYS: [&str; 5] = [
            "input_tokens",
            "cached_input_tokens",
            "cache_write_input_tokens",
            "output_tokens",
            "reasoning_output_tokens",
        ];
        let info = pl.get("info").and_then(|v| v.as_object());
        let usage = info
            .and_then(|i| i.get("last_token_usage"))
            .and_then(|v| v.as_object());
        let total = info
            .and_then(|i| i.get("total_token_usage"))
            .and_then(|v| v.as_object());

        let vals: Option<[i64; 5]> = if let Some(tot) = total {
            let cur: [i64; 5] =
                std::array::from_fn(|i| tot.get(KEYS[i]).map(as_int).unwrap_or(0));
            let delta: [i64; 5] = std::array::from_fn(|i| cur[i] - self.prev_tok[i]);
            self.prev_tok = cur;
            if delta.iter().all(|&v| v >= 0) {
                if delta.iter().any(|&v| v != 0) {
                    Some(delta)
                } else {
                    None
                }
            } else {
                usage.map(|u| std::array::from_fn(|i| u.get(KEYS[i]).map(as_int).unwrap_or(0)))
            }
        } else {
            usage.map(|u| std::array::from_fn(|i| u.get(KEYS[i]).map(as_int).unwrap_or(0)))
        };

        let Some(rec) = vals else {
            return;
        };
        let cr_tok = rec[1];
        let cw_tok = rec[2];
        let inp_tok = (rec[0] - cr_tok - cw_tok).max(0);
        let out_tok = rec[3];
        let reas_tok = rec[4];
        if inp_tok + cr_tok + cw_tok + out_tok <= 0 {
            return;
        }
        let cur_tid = self.turn_id.clone();
        let cur_mdl = self.last_model.clone();
        for m in self.messages.iter_mut().rev() {
            if m.turn_id != cur_tid {
                break;
            }
            if m.role == "assistant" && !m.injected {
                Self::add_tok_to_meta(
                    m,
                    inp_tok,
                    out_tok,
                    cr_tok,
                    cw_tok,
                    reas_tok,
                    cur_mdl.as_deref(),
                );
                return;
            }
        }
        self.pending_tok[0] += inp_tok;
        self.pending_tok[1] += out_tok;
        self.pending_tok[2] += cr_tok;
        self.pending_tok[3] += cw_tok;
        self.pending_tok[4] += reas_tok;
    }

    fn handle_response_item(
        &mut self,
        pl: &Map<String, Value>,
        ts_val: Option<i64>,
        umsg_text: Option<String>,
    ) {
        let sub = pl.get("type").and_then(|v| v.as_str()).unwrap_or("");
        match sub {
            "message" => {
                let role = pl.get("role").and_then(|v| v.as_str()).unwrap_or("");
                let mid = opt_str(pl.get("id"));
                if role == "user" {
                    if let Some(txt) = umsg_text {
                        self.push_question(txt, ts_val, mid);
                    } else {
                        let text = codex_msg_text(pl.get("content")).trim().to_string();
                        if !text.is_empty() && !is_image_wrapper(&text) {
                            let blk = make_text_block(
                                &text,
                                Some(self.content_ref("/payload/content")),
                            );
                            self.push("user", ts_val, mid, vec![blk], true);
                        }
                    }
                } else if role == "assistant" {
                    let text = codex_msg_text(pl.get("content"));
                    if !text.trim().is_empty() {
                        let (m_idx, _) = self.push_assistant(
                            ts_val,
                            mid,
                            vec![Block::Text(TextBlock { text, full: None })],
                        );
                        if let Some(phase) = opt_str(pl.get("phase")) {
                            let meta = self.messages[m_idx]
                                .meta
                                .get_or_insert_with(MessageMeta::default);
                            meta.stop_reason = Some(phase);
                        }
                    }
                } else {
                    let text = codex_msg_text(pl.get("content"));
                    if !text.trim().is_empty() {
                        let blk =
                            make_text_block(&text, Some(self.content_ref("/payload/content")));
                        self.push("system", ts_val, mid, vec![blk], true);
                    }
                }
            }
            "reasoning" => self.handle_reasoning(pl, ts_val),
            "function_call" => self.handle_function_call(pl, ts_val),
            "custom_tool_call" => self.handle_custom_call(pl, ts_val),
            "local_shell_call" => self.handle_local_shell(pl, ts_val),
            "function_call_output" if codex::is_goal_injection(pl) => {}
            "function_call_output" | "custom_tool_call_output" | "local_shell_call_output" => {
                self.handle_output(pl, ts_val)
            }
            "web_search_call" => self.handle_web_search(pl, ts_val),
            "compaction" => self.compaction_event(ts_val, None),
            "agent_message" => self.handle_agent_message(pl, ts_val),
            _ => {}
        }
    }

    fn handle_reasoning(&mut self, pl: &Map<String, Value>, ts_val: Option<i64>) {
        let joined = |v: Option<&Value>| -> String {
            match v {
                Some(Value::Array(arr)) => arr
                    .iter()
                    .filter_map(|x| {
                        x.as_str()
                            .or_else(|| x.get("text").and_then(|t| t.as_str()))
                    })
                    .filter(|s| !s.is_empty())
                    .collect::<Vec<_>>()
                    .join("\n\n"),
                Some(Value::String(s)) => s.clone(),
                _ => String::new(),
            }
        };
        let summary = joined(pl.get("summary"));
        let content = joined(pl.get("content"));
        let redacted = summary.trim().is_empty() && content.trim().is_empty();
        if redacted {
            let skip = self
                .messages
                .last()
                .map(|last| {
                    last.role == "assistant"
                        && last.turn_id == self.turn_id
                        && matches!(last.blocks.last(), Some(Block::Thinking(thk)) if thk.redacted)
                })
                .unwrap_or(false);
            if skip {
                return;
            }
        }
        let blk = make_thinking(
            &content,
            if summary.trim().is_empty() {
                None
            } else {
                Some(summary)
            },
            None,
            Some(self.content_ref("/payload/content")),
            Some(redacted),
        );
        self.push_assistant(ts_val, opt_str(pl.get("id")), vec![Block::Thinking(blk)]);
    }

    fn handle_function_call(&mut self, pl: &Map<String, Value>, ts_val: Option<i64>) {
        let name = opt_str(pl.get("name")).unwrap_or_else(|| "unknown".into());
        let ns = pl.get("namespace").and_then(|v| v.as_str());
        let raw_args = pl.get("arguments").and_then(|v| v.as_str()).unwrap_or("");
        let args: Option<Value> = if raw_args.is_empty() {
            None
        } else {
            serde_json::from_str(raw_args).ok()
        };
        let call_id = opt_str(pl.get("call_id"))
            .or_else(|| opt_str(pl.get("id")))
            .unwrap_or_default();
        let n = ts::normalize_tool("codex", &name, ns);
        let mut kind = n.kind;
        let mut detail: Option<String> = None;
        let mut flavor = "other";

        let sa = |key: &str| -> Option<&str> { ts::str_field(args.as_ref(), &[key]) };
        let title = if kind == ts::KIND_MCP {
            flavor = "mcp";
            detail = ts::first_string_field(args.as_ref());
            ts::title_mcp(n.server.as_deref().unwrap_or("mcp"), &name)
        } else if kind == ts::KIND_SHELL && name == "write_stdin" {
            if let Some(ch) = sa("chars") {
                ts::one_line_title(ch)
            } else if let Some(sid) = args.as_ref().and_then(|a| a.get("session_id")) {
                format!("session {sid}")
            } else {
                ts::one_line_title(&name)
            }
        } else if kind == ts::KIND_SHELL {
            flavor = "shell";
            let cmdv = args
                .as_ref()
                .and_then(|a| a.get("cmd").or_else(|| a.get("command")));
            let cmd = codex_command(cmdv);
            detail = sa("workdir").map(str::to_string);
            kind = ts::refine_shell_kind(&cmd).to_string();
            ts::one_line_title(&cmd)
        } else if kind == ts::KIND_ASK {
            let mut q: Option<&str> = None;
            if let Some(first_q) = args
                .as_ref()
                .and_then(|a| a.get("questions"))
                .and_then(|v| v.as_array())
                .and_then(|arr| arr.first())
            {
                for k in ["title", "question", "header"] {
                    if let Some(s) = first_q.get(k).and_then(|v| v.as_str()) {
                        q = Some(s);
                        break;
                    }
                }
            }
            q.or_else(|| sa("question"))
                .map(ts::one_line_title)
                .unwrap_or_else(|| ts::one_line_title(&name))
        } else if kind == ts::KIND_AGENT {
            detail = sa("model").map(str::to_string);
            ["task_name", "description", "agent_type", "target", "name"]
                .into_iter()
                .find_map(sa)
                .map(ts::one_line_title)
                .unwrap_or_else(|| ts::one_line_title(&name))
        } else if kind == ts::KIND_TODO {
            let len = args
                .as_ref()
                .and_then(|a| a.get("plan").or_else(|| a.get("todos")))
                .and_then(|v| v.as_array())
                .map(|arr| arr.len())
                .unwrap_or(0);
            ts::title_todo(len)
        } else if matches!(
            kind.as_str(),
            ts::KIND_READ | ts::KIND_WRITE | ts::KIND_EDIT
        ) {
            if let Some(path) = sa("path").or_else(|| sa("file_path")) {
                if kind == ts::KIND_READ {
                    let (t, d) = ts::title_read(
                        path,
                        ts::u64_field(args.as_ref(), &["offset"]),
                        ts::u64_field(args.as_ref(), &["limit"]),
                    );
                    detail = d;
                    t
                } else {
                    ts::one_line_title(path)
                }
            } else {
                ts::one_line_title(&name)
            }
        } else if kind == ts::KIND_WEB {
            sa("query")
                .or_else(|| sa("url"))
                .or_else(|| sa("q"))
                .map(|q| ts::title_web(&[q.to_string()]))
                .unwrap_or_else(|| ts::one_line_title(&name))
        } else {
            detail = ts::first_string_field(args.as_ref());
            ts::one_line_title(&name)
        };

        let p = ts::preview_chars(raw_args, INPUT_PREVIEW_CHARS);
        let call = ToolCallBlock {
            id: call_id,
            raw_name: name,
            kind,
            title,
            detail,
            server: n.server,
            input_preview: p.text,
            input_total_len: p.total_len,
            input_full: if p.truncated {
                Some(self.content_ref("/payload/arguments"))
            } else {
                None
            },
            diff: None,
            by_user: false,
        };
        self.register_call(ts_val, opt_str(pl.get("id")), call, flavor);
    }

    fn handle_custom_call(&mut self, pl: &Map<String, Value>, ts_val: Option<i64>) {
        let name = opt_str(pl.get("name")).unwrap_or_else(|| "unknown".into());
        let inp = pl.get("input").and_then(|v| v.as_str()).unwrap_or("");
        let call_id = opt_str(pl.get("call_id"))
            .or_else(|| opt_str(pl.get("id")))
            .unwrap_or_default();
        let p = ts::preview_chars(inp, INPUT_PREVIEW_CHARS);
        let mut kind = if name == "exec" {
            ts::KIND_SHELL.to_string()
        } else {
            ts::KIND_OTHER.to_string()
        };
        let mut title = ts::one_line_title(&name);
        let mut detail = None;
        let mut server = None;
        let mut diff: Option<CallDiff> = None;
        let mut flavor = "other";

        if name == "exec" {
            flavor = "exec";
            let cmds: Vec<String> = EXEC_CMD_RE
                .captures_iter(inp)
                .filter_map(|c| c.get(1).map(|m| decode_js_string(m.as_str())))
                .filter(|s| !s.trim().is_empty())
                .collect();
            detail = EXEC_WORKDIR_RE
                .captures(inp)
                .and_then(|c| c.get(1))
                .map(|m| decode_js_string(m.as_str()));
            let mcp_split = EXEC_MCP_RE
                .captures(inp)
                .and_then(|c| c.get(1))
                .and_then(|m| ts::split_mcp_name(m.as_str()));
            if cmds.is_empty() {
                if let Some((srv, tool)) = mcp_split {
                    kind = ts::KIND_MCP.into();
                    title = ts::title_mcp(&srv, &tool);
                    server = Some(srv);
                } else {
                    title = ts::one_line_title(inp);
                }
            } else {
                kind = ts::refine_shell_kind(&cmds[0]).to_string();
                title = ts::one_line_title(&cmds[0]);
                if cmds.len() > 1 && !title.ends_with('…') {
                    title.push('…');
                }
            }
        } else if name == "apply_patch" {
            flavor = "apply_patch";
            let files: Vec<_> = inp
                .split("\n*** Begin Patch")
                .flat_map(parse_apply_patch)
                .collect();
            kind = if !files.is_empty() && files.iter().all(|f| f.op == "add") {
                ts::KIND_WRITE.into()
            } else {
                ts::KIND_EDIT.into()
            };
            title = if files.len() == 1 {
                ts::one_line_title(&files[0].path)
            } else if !files.is_empty() {
                ts::one_line_title(&format!("{} 等 {} 个文件", files[0].path, files.len()))
            } else {
                String::new()
            };
            if title.is_empty() {
                title = ts::one_line_title(&name);
            }
            let mut d = ts::diff_summary(files);
            if p.truncated {
                d.full = Some(self.content_ref("/payload/input"));
            }
            diff = Some(d);
        } else {
            let n = ts::normalize_tool("codex", &name, None);
            kind = n.kind;
            server = n.server;
        }

        let call = ToolCallBlock {
            id: call_id,
            raw_name: name,
            kind,
            title,
            detail,
            server,
            input_preview: p.text,
            input_total_len: p.total_len,
            input_full: if p.truncated {
                Some(self.content_ref("/payload/input"))
            } else {
                None
            },
            diff,
            by_user: false,
        };
        self.register_call(ts_val, opt_str(pl.get("id")), call, flavor);
    }

    fn handle_local_shell(&mut self, pl: &Map<String, Value>, ts_val: Option<i64>) {
        let action = pl.get("action");
        let cmd = codex_command(action.and_then(|a| a.get("command")));
        let call_id = opt_str(pl.get("call_id"))
            .or_else(|| opt_str(pl.get("id")))
            .unwrap_or_default();
        let wd = action.and_then(|a| opt_str(a.get("working_directory")));
        let pj = action.map(ts::dumps_compact).unwrap_or_else(|| "{}".into());
        let p = ts::preview_chars(&pj, INPUT_PREVIEW_CHARS);
        let call = ToolCallBlock {
            id: call_id,
            raw_name: "local_shell".into(),
            kind: ts::refine_shell_kind(&cmd).to_string(),
            title: ts::one_line_title(&cmd),
            detail: wd,
            input_preview: p.text,
            input_total_len: p.total_len,
            input_full: if p.truncated {
                Some(self.content_ref("/payload/action"))
            } else {
                None
            },
            ..Default::default()
        };
        self.register_call(ts_val, opt_str(pl.get("id")), call, "shell");
    }

    fn handle_web_search(&mut self, pl: &Map<String, Value>, ts_val: Option<i64>) {
        let cid = opt_str(pl.get("id")).unwrap_or_else(|| format!("ws_{}", self.messages.len()));
        let action = pl.get("action").filter(|v| v.is_object());
        let mut title = String::new();
        if let Some(act) = action {
            let items: Vec<String> = act
                .get("queries")
                .and_then(|v| v.as_array())
                .map(|arr| {
                    arr.iter()
                        .filter_map(|q| q.as_str().map(str::trim))
                        .filter(|s| !s.is_empty())
                        .map(str::to_string)
                        .collect()
                })
                .unwrap_or_default();
            if !items.is_empty() {
                title = ts::title_web(&items);
            } else if let Some(q) = act
                .get("query")
                .and_then(|v| v.as_str())
                .filter(|s| !s.trim().is_empty())
            {
                title = ts::title_web(&[q.to_string()]);
            } else if let Some(url) = act
                .get("url")
                .and_then(|v| v.as_str())
                .filter(|s| !s.trim().is_empty())
            {
                let item = match act
                    .get("pattern")
                    .and_then(|v| v.as_str())
                    .filter(|s| !s.trim().is_empty())
                {
                    Some(pat) => format!("{pat} in {url}"),
                    None => url.to_string(),
                };
                title = ts::title_web(&[item]);
            }
        }
        let pj = action.map(ts::dumps_compact).unwrap_or_default();
        let p = ts::preview_chars(&pj, INPUT_PREVIEW_CHARS);
        let call = ToolCallBlock {
            id: cid.clone(),
            raw_name: "web_search".into(),
            kind: ts::KIND_WEB.into(),
            title: if title.is_empty() {
                "web_search".into()
            } else {
                title
            },
            input_preview: p.text,
            input_total_len: p.total_len,
            ..Default::default()
        };
        let status = match pl.get("status").and_then(|v| v.as_str()).unwrap_or("") {
            "failed" | "error" => ts::ST_ERROR,
            "cancelled" | "canceled" | "interrupted" => ts::ST_INTERRUPTED,
            _ => ts::ST_SUCCESS,
        };
        let res = make_result(&cid, status, "", None, None, None, Vec::new(), None);
        self.push_assistant(
            ts_val,
            Some(cid),
            vec![Block::ToolCall(call), Block::ToolResult(res)],
        );
    }

    fn handle_output(&mut self, pl: &Map<String, Value>, ts_val: Option<i64>) {
        let call_id = opt_str(pl.get("call_id")).unwrap_or_default();
        let mut images: Vec<ImageRef> = Vec::new();
        let mut exit_code: Option<i64> = None;
        let mut duration: Option<i64> = None;
        let mut failed = false;

        let text = match pl.get("output") {
            Some(Value::String(s)) => {
                if let Some((t, ec, du)) = legacy_shell_output(s) {
                    exit_code = ec;
                    duration = du;
                    t
                } else {
                    let (t, ec, du, fl) = strip_output_header(s);
                    exit_code = ec;
                    duration = du;
                    failed = fl;
                    t
                }
            }
            Some(Value::Array(arr)) => {
                let mut pieces = Vec::new();
                for it in arr {
                    let Some(it_obj) = it.as_object() else {
                        continue;
                    };
                    let it_type = it_obj.get("type").and_then(|v| v.as_str()).unwrap_or("");
                    if matches!(it_type, "input_image" | "image") {
                        if let Some(url) = it_obj.get("image_url").and_then(|v| v.as_str()) {
                            images.push(image_ref_b64(url.len(), Some("image/png"), None, None));
                        }
                        continue;
                    }
                    if let Some(t) = it_obj.get("text").and_then(|v| v.as_str()) {
                        let (body, ec, du, fl) = strip_output_header(t);
                        if exit_code.is_none() {
                            exit_code = ec;
                        }
                        if duration.is_none() {
                            duration = du;
                        }
                        failed = failed || fl;
                        if !body.is_empty() {
                            pieces.push(body);
                        }
                    }
                }
                pieces.join("")
            }
            None | Some(Value::Null) => String::new(),
            Some(other) => other.to_string(),
        };

        let entry = self.calls.remove(&call_id);
        self.open_calls.retain(|x| x != &call_id);
        let mut status = if failed || exit_code.map(|c| c != 0).unwrap_or(false) {
            ts::ST_ERROR
        } else {
            ts::ST_SUCCESS
        };

        if let Some((m_idx, b_idx, flavor)) = entry {
            if flavor == "apply_patch"
                && (status == ts::ST_ERROR || apply_patch_rejected(&text)
                    || (exit_code.is_none() && codex::output_is_error(&text)))
            {
                status = ts::ST_ERROR;
                if let Some(Block::ToolCall(call)) = self
                    .messages
                    .get_mut(m_idx)
                    .and_then(|m| m.blocks.get_mut(b_idx))
                {
                    if let Some(ref mut d) = call.diff {
                        d.added = 0;
                        d.removed = 0;
                        for f in &mut d.files {
                            f.added = 0;
                            f.removed = 0;
                        }
                    }
                }
            }
        }

        let block = make_result(
            &call_id,
            status,
            &text,
            Some(self.content_ref("/payload/output")),
            exit_code,
            duration,
            images,
            None,
        );
        self.push("tool", ts_val, None, vec![Block::ToolResult(block)], false);
    }

    fn handle_patch_end(&mut self, pl: &Map<String, Value>) {
        let Some(cid) = opt_str(pl.get("call_id")) else {
            return;
        };
        let Some(changes) = pl.get("changes").and_then(|v| v.as_object()) else {
            return;
        };
        let mut found_loc: Option<(usize, usize)> = None;
        let low = self.messages.len().saturating_sub(200);
        for mi in (low..self.messages.len()).rev() {
            for (bi, b) in self.messages[mi].blocks.iter().enumerate() {
                if let Block::ToolCall(tc) = b {
                    if tc.id == cid {
                        found_loc = Some((mi, bi));
                        break;
                    }
                }
            }
            if found_loc.is_some() {
                break;
            }
        }
        let Some((mi, bi)) = found_loc else {
            return;
        };
        let Some(Block::ToolCall(call)) = self.messages[mi].blocks.get_mut(bi) else {
            return;
        };
        if call.raw_name != "apply_patch" {
            return;
        }
        let Some(ref cur_diff) = call.diff else {
            return;
        };
        if cur_diff.added + cur_diff.removed == 0
            && cur_diff.files.iter().any(|f| f.added + f.removed == 0)
        {
            return;
        }
        let mut files = Vec::new();
        for (path, ch) in changes {
            let Some(ch_obj) = ch.as_object() else {
                continue;
            };
            let (a, r) = ch_obj
                .get("unified_diff")
                .and_then(|v| v.as_str())
                .map(ts::count_diff_lines)
                .unwrap_or((0, 0));
            let mut op = match ch_obj.get("type").and_then(|v| v.as_str()) {
                Some("add") => "add",
                Some("delete") => "delete",
                _ => "update",
            };
            if ch_obj
                .get("move_path")
                .and_then(|v| v.as_str())
                .filter(|s| !s.is_empty())
                .is_some()
            {
                op = "rename";
            }
            files.push(DiffFileEntry {
                path: path.clone(),
                op: op.to_string(),
                added: a,
                removed: r,
            });
        }
        if !files.is_empty() {
            let prev_full = cur_diff.full.clone();
            let all_add = files.iter().all(|f| f.op == "add");
            let mut new_diff = ts::diff_summary(files);
            new_diff.full = prev_full;
            call.diff = Some(new_diff);
            call.kind = if all_add {
                ts::KIND_WRITE.into()
            } else {
                ts::KIND_EDIT.into()
            };
        }
    }

    fn handle_agent_message(&mut self, pl: &Map<String, Value>, ts_val: Option<i64>) {
        let text = codex_msg_text(pl.get("content")).trim().to_string();
        let (first, rest) = match text.split_once('\n') {
            Some((f, r)) => (f.trim(), r.trim()),
            None => (text.as_str(), ""),
        };
        let author = opt_str(pl.get("author")).unwrap_or_default();
        let ev_text = if author.is_empty() {
            first.to_string()
        } else {
            format!("{author}: {first}")
        };
        let mut blocks = vec![Block::Event(EventBlock {
            kind: ts::EV_SUB_AGENT.into(),
            text: Some(ev_text),
            url: None,
            full: None,
        })];
        if !rest.is_empty() {
            blocks.push(Block::Text(TextBlock {
                text: rest.to_string(),
                full: None,
            }));
        }
        self.push("system", ts_val, opt_str(pl.get("id")), blocks, false);
    }
}

// ---------------------------------------------------------------------------
// 3. omp / Pi adapter
// ---------------------------------------------------------------------------

fn omp_kind_override(name: &str) -> Option<&'static str> {
    Some(match name {
        "read" => ts::KIND_READ,
        "write" => ts::KIND_WRITE,
        "edit" | "ast_edit" => ts::KIND_EDIT,
        "grep" | "search" | "glob" | "find" | "ls" | "ast_grep" => ts::KIND_SEARCH,
        "bash" | "eval" | "ssh" | "bashExecution" => ts::KIND_SHELL,
        "todo" => ts::KIND_TODO,
        "task" => ts::KIND_AGENT,
        "web_search" | "fetch" => ts::KIND_WEB,
        "ask" => ts::KIND_ASK,
        _ => return None,
    })
}

fn make_omp_call(
    call_id: &str,
    name: &str,
    args: Option<&Value>,
    ref_args: Option<ContentRef>,
) -> ToolCallBlock {
    let n = ts::normalize_tool("pi", name, None);
    let mut kind = if ts::split_mcp_name(name).is_some() {
        n.kind
    } else {
        omp_kind_override(name)
            .map(str::to_string)
            .unwrap_or(n.kind)
    };
    let server = n.server;
    let (mut title, detail) = ts::title_from_input(&kind, name, server.as_deref(), args);
    if title.is_empty() {
        title = ts::one_line_title(name);
    }
    if kind == ts::KIND_SHELL {
        if let Some(cmd) = ts::str_field(args, &["command", "cmd", "script"]) {
            kind = ts::refine_shell_kind(cmd).to_string();
        }
    }
    let pj = match args {
        None | Some(Value::Null) => String::new(),
        Some(Value::String(s)) => s.clone(),
        Some(other) => ts::dumps_compact(other),
    };
    let p = ts::preview_chars(&pj, INPUT_PREVIEW_CHARS);
    let diff = ts::diff_from_input(&kind, args);
    ToolCallBlock {
        id: call_id.to_string(),
        raw_name: name.to_string(),
        kind,
        title,
        detail,
        server,
        input_preview: p.text,
        input_total_len: p.total_len,
        input_full: if p.truncated { ref_args } else { None },
        diff,
        by_user: false,
    }
}

struct OmpTranscriptBuilder<'a> {
    src: &'a str,
    path: &'a Path,
    path_str: String,
    cancel: Option<&'a AtomicBool>,
    items: Vec<(Option<String>, Vec<Message>)>,
    parent: HashMap<String, Option<String>>,
    latest_id: Option<String>,
    calls: HashMap<String, (usize, usize, usize)>, // cid -> (item_idx, msg_idx, blk_idx)
    header: Option<Value>,
    title: Option<String>,
    has_ids: bool,
}

impl<'a> OmpTranscriptBuilder<'a> {
    fn new(src: &'a str, path: &'a Path, cancel: Option<&'a AtomicBool>) -> Self {
        Self {
            src,
            path,
            path_str: path.to_string_lossy().into_owned(),
            cancel,
            items: Vec::new(),
            parent: HashMap::new(),
            latest_id: None,
            calls: HashMap::new(),
            header: None,
            title: None,
            has_ids: false,
        }
    }

    fn content_ref(&self, n: usize, pointer: &str) -> ContentRef {
        ContentRef::jsonl_idx(self.src, &self.path_str, n, pointer)
    }

    fn run(&mut self) -> Result<Vec<Message>, String> {
        let mut cancel_err: Option<String> = None;
        let mut n = 0usize;
        omp::iter_events(self.path, |ev| {
            if cancel_err.is_some() {
                return false;
            }
            if n % 512 == 0 {
                if let Err(e) = check_cancel(self.cancel) {
                    cancel_err = Some(e);
                    return false;
                }
            }
            let cur_n = n;
            n += 1;
            if !ev.is_object() {
                return true;
            }
            let typ = ev.get("type").and_then(|v| v.as_str()).unwrap_or("");
            if typ == "session" {
                if self.header.is_none() {
                    if let Some(t) = ev
                        .get("title")
                        .and_then(|v| v.as_str())
                        .map(str::trim)
                        .filter(|s| !s.is_empty())
                    {
                        self.title = Some(t.to_string());
                    }
                    self.header = Some(ev);
                }
                return true;
            }
            if matches!(typ, "title" | "title_change") {
                if let Some(t) = ev
                    .get("title")
                    .and_then(|v| v.as_str())
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                {
                    self.title = Some(t.to_string());
                }
            }
            let eid = opt_str(ev.get("id"));
            if let Some(ref id_s) = eid {
                self.has_ids = true;
                self.parent
                    .insert(id_s.clone(), opt_str(ev.get("parentId")));
                self.latest_id = Some(id_s.clone());
            }
            let item_idx = self.items.len();
            let mut pending_calls: Vec<(String, usize, usize)> = Vec::new();
            let msgs = self.parse_entry(&ev, cur_n, item_idx, &mut pending_calls);
            if !msgs.is_empty() {
                for (cid, mi, bi) in pending_calls {
                    self.calls.insert(cid, (item_idx, mi, bi));
                }
                self.items.push((eid, msgs));
            }
            true
        });
        if let Some(err) = cancel_err {
            return Err(err);
        }
        Ok(self.select_branch())
    }

    fn select_branch(&self) -> Vec<Message> {
        let version = self
            .header
            .as_ref()
            .and_then(|h| h.get("version"))
            .and_then(|v| v.as_i64())
            .unwrap_or(1);
        if !self.has_ids || version < 2 {
            return self
                .items
                .iter()
                .flat_map(|(_, ms)| ms.iter().cloned())
                .collect();
        }
        let mut active: HashSet<&str> = HashSet::new();
        let mut cur = self.latest_id.as_deref();
        while let Some(id_s) = cur {
            if !self.parent.contains_key(id_s) || !active.insert(id_s) {
                break;
            }
            cur = self.parent.get(id_s).and_then(|p| p.as_deref());
        }
        self.items
            .iter()
            .filter(|(eid, _)| eid.as_deref().map(|s| active.contains(s)).unwrap_or(false))
            .flat_map(|(_, ms)| ms.iter().cloned())
            .collect()
    }

    fn parse_entry(
        &mut self,
        ev: &Value,
        n: usize,
        _item_idx: usize,
        pending_calls: &mut Vec<(String, usize, usize)>,
    ) -> Vec<Message> {
        let typ = ev.get("type").and_then(|v| v.as_str()).unwrap_or("");
        let ets = parse_timestamp_ms(ev.get("timestamp"));

        match typ {
            "message" => {
                let Some(mm) = ev.get("message").and_then(|v| v.as_object()) else {
                    return Vec::new();
                };
                let ts_val = parse_timestamp_ms(mm.get("timestamp")).or(ets);
                let role = mm.get("role").and_then(|v| v.as_str()).unwrap_or("");
                match role {
                    "user" => self.parse_user(mm, ts_val, ev, n),
                    "assistant" => self.parse_assistant(mm, ts_val, n, pending_calls),
                    "toolResult" => self.parse_tool_result(mm, ts_val, n),
                    "bashExecution" => self.parse_bash_exec(mm, ts_val, ev, n),
                    "branchSummary" | "compactionSummary" => {
                        if let Some(s) = mm
                            .get("summary")
                            .and_then(|v| v.as_str())
                            .filter(|s| !s.trim().is_empty())
                        {
                            vec![Message {
                                role: "system".into(),
                                ts: ts_val,
                                blocks: vec![Block::Event(make_summary_event(
                                    ts::EV_COMPACTION,
                                    s,
                                    Some(self.content_ref(n, "/message/summary")),
                                ))],
                                ..Default::default()
                            }]
                        } else {
                            Vec::new()
                        }
                    }
                    _ => Vec::new(),
                }
            }
            "model_change" => {
                let Some(mdl) = opt_str(ev.get("modelId")).or_else(|| opt_str(ev.get("model")))
                else {
                    return Vec::new();
                };
                let text = match opt_str(ev.get("provider")) {
                    Some(prov) => format!("{prov}/{mdl}"),
                    None => mdl,
                };
                vec![Message {
                    role: "system".into(),
                    ts: ets,
                    blocks: vec![Block::Event(EventBlock {
                        kind: ts::EV_MODEL_CHANGE.into(),
                        text: Some(text),
                        url: None,
                        full: None,
                    })],
                    ..Default::default()
                }]
            }
            "thinking_level_change" => {
                if let Some(lv) = opt_str(ev.get("thinkingLevel")).filter(|s| !s.trim().is_empty())
                {
                    vec![Message {
                        role: "system".into(),
                        ts: ets,
                        blocks: vec![Block::Event(EventBlock {
                            kind: ts::EV_THINKING_LEVEL.into(),
                            text: Some(lv),
                            url: None,
                            full: None,
                        })],
                        ..Default::default()
                    }]
                } else {
                    Vec::new()
                }
            }
            "compaction" | "branch_summary" => {
                let quant =
                    compaction_quant_text(ev.get("tokensBefore"), ev.get("tokensAfter"));
                if let Some(s) = ev
                    .get("summary")
                    .and_then(|v| v.as_str())
                    .filter(|s| !s.trim().is_empty())
                {
                    let text = if quant.is_empty() {
                        s.to_string()
                    } else {
                        format!("{quant}\n\n{s}")
                    };
                    vec![Message {
                        role: "system".into(),
                        ts: ets,
                        blocks: vec![Block::Event(make_summary_event(
                            ts::EV_COMPACTION,
                            &text,
                            Some(self.content_ref(n, "/summary")),
                        ))],
                        ..Default::default()
                    }]
                } else if !quant.is_empty() {
                    vec![Message {
                        role: "system".into(),
                        ts: ets,
                        blocks: vec![Block::Event(EventBlock {
                            kind: ts::EV_COMPACTION.into(),
                            text: Some(quant),
                            url: None,
                            full: None,
                        })],
                        ..Default::default()
                    }]
                } else {
                    Vec::new()
                }
            }
            "custom_message" if ev.get("display").and_then(|v| v.as_bool()) != Some(false) => {
                let text = codex_msg_text(ev.get("content"));
                if !text.trim().is_empty() {
                    vec![Message {
                        role: "system".into(),
                        ts: ets,
                        blocks: vec![Block::Text(TextBlock { text, full: None })],
                        ..Default::default()
                    }]
                } else {
                    Vec::new()
                }
            }
            _ => Vec::new(),
        }
    }

    fn parse_user(
        &self,
        mm: &Map<String, Value>,
        ts_val: Option<i64>,
        ev: &Value,
        n: usize,
    ) -> Vec<Message> {
        let mut blocks: Vec<Block> = Vec::new();
        match mm.get("content") {
            Some(Value::String(s)) if !s.trim().is_empty() => {
                blocks.push(Block::Text(TextBlock {
                    text: s.clone(),
                    full: None,
                }));
            }
            Some(Value::Array(arr)) => {
                for (i, it) in arr.iter().enumerate() {
                    if let Some(s) = it.as_str().filter(|s| !s.trim().is_empty()) {
                        blocks.push(Block::Text(TextBlock {
                            text: s.to_string(),
                            full: None,
                        }));
                    } else if let Some(obj) = it.as_object() {
                        if obj.get("type").and_then(|v| v.as_str()) == Some("image") {
                            if let Some(data) = obj.get("data").and_then(|v| v.as_str()) {
                                let mime = obj
                                    .get("mimeType")
                                    .or_else(|| obj.get("mediaType"))
                                    .and_then(|v| v.as_str());
                                blocks.push(Block::Image {
                                    image: image_ref_b64(
                                        data.len(),
                                        mime,
                                        Some(self.content_ref(
                                            n,
                                            &format!("/message/content/{i}/data"),
                                        )),
                                        None,
                                    ),
                                });
                            }
                        } else if let Some(t) = obj
                            .get("text")
                            .and_then(|v| v.as_str())
                            .filter(|s| !s.trim().is_empty())
                        {
                            blocks.push(Block::Text(TextBlock {
                                text: t.to_string(),
                                full: None,
                            }));
                        }
                    }
                }
            }
            _ => {}
        }
        if blocks.is_empty() {
            return Vec::new();
        }
        let injected = omp::is_agent_attributed(mm);
        if injected {
            blocks = blocks
                .into_iter()
                .map(|b| match b {
                    Block::Text(tb) => {
                        make_text_block(&tb.text, Some(self.content_ref(n, "/message/content")))
                    }
                    other => other,
                })
                .collect();
        }
        vec![Message {
            role: "user".into(),
            ts: ts_val,
            id: opt_str(ev.get("id")),
            turn_id: None,
            injected,
            blocks,
            meta: None,
        }]
    }

    fn parse_assistant(
        &self,
        mm: &Map<String, Value>,
        ts_val: Option<i64>,
        n: usize,
        pending_calls: &mut Vec<(String, usize, usize)>,
    ) -> Vec<Message> {
        let mut blocks: Vec<Block> = Vec::new();
        match mm.get("content") {
            Some(Value::String(s)) if !s.trim().is_empty() => {
                blocks.push(Block::Text(TextBlock {
                    text: s.clone(),
                    full: None,
                }));
            }
            Some(Value::Array(arr)) => {
                for (i, it) in arr.iter().enumerate() {
                    let Some(obj) = it.as_object() else {
                        continue;
                    };
                    match obj.get("type").and_then(|v| v.as_str()).unwrap_or("") {
                        "thinking" => {
                            let text = obj.get("thinking").and_then(|v| v.as_str()).unwrap_or("");
                            let sig = opt_str(obj.get("thinkingSignature"));
                            let redacted = text.trim().is_empty();
                            if redacted && sig.is_none() {
                                continue;
                            }
                            blocks.push(Block::Thinking(make_thinking(
                                text,
                                None,
                                None,
                                Some(self.content_ref(
                                    n,
                                    &format!("/message/content/{i}/thinking"),
                                )),
                                Some(redacted),
                            )));
                        }
                        "text" => {
                            if let Some(t) = obj
                                .get("text")
                                .and_then(|v| v.as_str())
                                .filter(|s| !s.trim().is_empty())
                            {
                                blocks.push(Block::Text(TextBlock {
                                    text: t.to_string(),
                                    full: None,
                                }));
                            }
                        }
                        "toolCall" => {
                            let cid = obj
                                .get("id")
                                .and_then(|v| v.as_str())
                                .unwrap_or("")
                                .to_string();
                            let name = obj
                                .get("name")
                                .and_then(|v| v.as_str())
                                .unwrap_or("unknown");
                            let raw_args = obj.get("arguments");
                            let parsed_args: Option<Value> = match raw_args {
                                Some(Value::String(s)) => serde_json::from_str::<Value>(s)
                                    .ok()
                                    .filter(|v| v.is_object() || v.is_array()),
                                _ => None,
                            };
                            let eff_args = parsed_args.as_ref().or(raw_args);
                            let call = make_omp_call(
                                &cid,
                                name,
                                eff_args,
                                Some(self.content_ref(
                                    n,
                                    &format!("/message/content/{i}/arguments"),
                                )),
                            );
                            let bi = blocks.len();
                            blocks.push(Block::ToolCall(call));
                            if !cid.is_empty() {
                                pending_calls.push((cid, 0, bi));
                            }
                        }
                        _ => {}
                    }
                }
            }
            _ => {}
        }

        let sr = mm.get("stopReason").and_then(|v| v.as_str());
        match sr {
            Some("aborted") => blocks.push(Block::Event(EventBlock {
                kind: ts::EV_ABORTED.into(),
                text: None,
                url: None,
                full: None,
            })),
            Some("length") => blocks.push(Block::Event(EventBlock {
                kind: ts::EV_OTHER.into(),
                text: Some("truncated".into()),
                url: None,
                full: None,
            })),
            Some("error") => blocks.push(Block::Event(EventBlock {
                kind: ts::EV_ERROR.into(),
                text: opt_str(mm.get("errorMessage")),
                url: None,
                full: None,
            })),
            _ => {}
        }

        if blocks.is_empty() {
            pending_calls.clear();
            return Vec::new();
        }

        let usage = mm.get("usage");
        let tok = |k: &str| usage.and_then(|u| pos_int(u.get(k)));
        let cost_usd = usage
            .and_then(|u| u.get("cost"))
            .and_then(|c| c.get("total"))
            .filter(|v| !v.is_boolean())
            .and_then(|v| v.as_f64())
            .filter(|&c| c > 0.0);
        let duration_ms = mm
            .get("duration")
            .or_else(|| mm.get("durationMs"))
            .filter(|v| !v.is_boolean())
            .and_then(|v| v.as_i64().or_else(|| v.as_f64().map(|f| f as i64)))
            .filter(|&d| d >= 0);

        let meta = MessageMeta {
            model: opt_str(mm.get("model")),
            input_tokens: tok("input"),
            output_tokens: tok("output"),
            cache_read_tokens: tok("cacheRead"),
            cache_write_tokens: tok("cacheWrite"),
            reasoning_tokens: tok("reasoning").or_else(|| tok("reasoningTokens")),
            cost_usd,
            duration_ms,
            stop_reason: sr.map(str::to_string),
        };
        vec![Message {
            role: "assistant".into(),
            ts: ts_val,
            blocks,
            meta: if meta.is_empty() { None } else { Some(meta) },
            ..Default::default()
        }]
    }

    fn parse_tool_result(
        &mut self,
        mm: &Map<String, Value>,
        ts_val: Option<i64>,
        n: usize,
    ) -> Vec<Message> {
        let cid = mm
            .get("toolCallId")
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .to_string();
        let details = mm.get("details").and_then(|v| v.as_object());
        let mut texts: Vec<(i32, &str)> = Vec::new();
        let mut images: Vec<ImageRef> = Vec::new();

        match mm.get("content") {
            Some(Value::String(s)) => texts.push((-1, s)),
            Some(Value::Array(arr)) => {
                for (i, it) in arr.iter().enumerate() {
                    let Some(obj) = it.as_object() else {
                        continue;
                    };
                    match obj.get("type").and_then(|v| v.as_str()).unwrap_or("") {
                        "text" => {
                            if let Some(t) = obj.get("text").and_then(|v| v.as_str()) {
                                texts.push((i as i32, t));
                            }
                        }
                        "image" => {
                            if let Some(data) = obj.get("data").and_then(|v| v.as_str()) {
                                images.push(image_ref_b64(
                                    data.len(),
                                    obj.get("mimeType").and_then(|v| v.as_str()),
                                    Some(
                                        self.content_ref(n, &format!("/message/content/{i}/data")),
                                    ),
                                    None,
                                ));
                            }
                        }
                        _ => {}
                    }
                }
            }
            _ => {}
        }

        let ptr = if texts.len() == 1 && texts[0].0 >= 0 {
            format!("/message/content/{}/text", texts[0].0)
        } else {
            "/message/content".to_string()
        };
        let text = texts
            .into_iter()
            .map(|(_, t)| t)
            .collect::<Vec<_>>()
            .join("\n");
        let status = if mm.get("isError").and_then(|v| v.as_bool()) == Some(true) {
            ts::ST_ERROR
        } else {
            ts::ST_SUCCESS
        };
        let exit_code = details
            .and_then(|d| d.get("exitCode"))
            .filter(|v| !v.is_boolean())
            .and_then(|v| v.as_i64());
        let duration_ms = details
            .and_then(|d| d.get("durationMs"))
            .filter(|v| !v.is_boolean())
            .and_then(|v| v.as_i64().or_else(|| v.as_f64().map(|f| f as i64)))
            .filter(|&d| d >= 0);
        let saved_path = details.and_then(|d| opt_str(d.get("fullOutputPath")));

        let block = make_result(
            &cid,
            status,
            &text,
            Some(self.content_ref(n, &ptr)),
            exit_code,
            duration_ms,
            images,
            saved_path,
        );

        if let (Some(&(it_i, m_i, b_i)), Some(diff_str)) = (
            self.calls.get(&cid),
            details.and_then(|d| d.get("diff")).and_then(|v| v.as_str()),
        ) {
            let diff_ref = self.content_ref(n, "/message/details/diff");
            if let Some(Block::ToolCall(call)) = self
                .items
                .get_mut(it_i)
                .and_then(|(_, ms)| ms.get_mut(m_i))
                .and_then(|m| m.blocks.get_mut(b_i))
            {
                if matches!(call.kind.as_str(), ts::KIND_EDIT | ts::KIND_WRITE) {
                    let (a, r) = ts::count_diff_lines(diff_str);
                    let path = call
                        .diff
                        .as_ref()
                        .and_then(|d| d.files.first())
                        .map(|f| f.path.clone())
                        .unwrap_or_else(|| call.title.clone());
                    let op = call
                        .diff
                        .as_ref()
                        .and_then(|d| d.files.first())
                        .map(|f| f.op.clone())
                        .unwrap_or_else(|| "update".into());
                    let mut new_diff = ts::single_file_diff(&path, &op, a, r);
                    new_diff.full = Some(diff_ref);
                    call.diff = Some(new_diff);
                }
            }
        }

        vec![Message {
            role: "tool".into(),
            ts: ts_val,
            blocks: vec![Block::ToolResult(block)],
            ..Default::default()
        }]
    }

    fn parse_bash_exec(
        &self,
        mm: &Map<String, Value>,
        ts_val: Option<i64>,
        ev: &Value,
        n: usize,
    ) -> Vec<Message> {
        let eid = opt_str(ev.get("id")).unwrap_or_else(|| format!("bash-{n}"));
        let cmd = mm.get("command").and_then(|v| v.as_str()).unwrap_or("");
        let out = mm.get("output").and_then(|v| v.as_str()).unwrap_or("");
        let p = ts::preview_chars(cmd, INPUT_PREVIEW_CHARS);
        let call = ToolCallBlock {
            id: eid.clone(),
            raw_name: "bashExecution".into(),
            kind: ts::KIND_SHELL.into(),
            title: ts::one_line_title(cmd),
            input_preview: p.text,
            input_total_len: p.total_len,
            input_full: if p.truncated {
                Some(self.content_ref(n, "/message/command"))
            } else {
                None
            },
            by_user: true,
            ..Default::default()
        };
        let exit_code = mm
            .get("exitCode")
            .filter(|v| !v.is_boolean())
            .and_then(|v| v.as_i64());
        let status = if mm.get("cancelled").and_then(|v| v.as_bool()) == Some(true) {
            ts::ST_INTERRUPTED
        } else if exit_code.map(|c| c != 0).unwrap_or(false) {
            ts::ST_ERROR
        } else {
            ts::ST_SUCCESS
        };
        let res = make_result(
            &eid,
            status,
            out,
            Some(self.content_ref(n, "/message/output")),
            exit_code,
            None,
            Vec::new(),
            opt_str(mm.get("fullOutputPath")),
        );
        vec![Message {
            role: "user".into(),
            ts: ts_val,
            id: Some(eid),
            blocks: vec![Block::ToolCall(call), Block::ToolResult(res)],
            ..Default::default()
        }]
    }
}

// ---------------------------------------------------------------------------
// 4. OpenCode SQLite adapter
// ---------------------------------------------------------------------------

enum OcPartItem {
    UserText(String),
    SingleBlock(Block),
    MultiBlocks(Vec<Block>),
}

fn oc_time_span(state: Option<&Map<String, Value>>) -> Option<i64> {
    let t = state?.get("time")?.as_object()?;
    let s = t.get("start")?.as_f64()?;
    let e = t.get("end")?.as_f64()?;
    if e >= s { Some((e - s) as i64) } else { None }
}

fn oc_total_tokens(tokens: Option<&Value>) -> Option<i64> {
    let obj = tokens?.as_object()?;
    if let Some(tot) = obj
        .get("total")
        .filter(|v| !v.is_boolean())
        .and_then(|v| v.as_i64().or_else(|| v.as_f64().map(|f| f as i64)))
    {
        return Some(tot);
    }
    let cache = obj.get("cache");
    let mut sum = 0i64;
    for v_opt in [
        obj.get("input"),
        obj.get("output"),
        obj.get("reasoning"),
        cache.and_then(|c| c.get("read")),
        cache.and_then(|c| c.get("write")),
    ] {
        if let Some(n) = v_opt
            .filter(|v| !v.is_boolean())
            .and_then(|v| v.as_i64().or_else(|| v.as_f64().map(|f| f as i64)))
        {
            sum += n;
        }
    }
    if sum > 0 { Some(sum) } else { None }
}

fn oc_meta(info: &Map<String, Value>) -> Option<MessageMeta> {
    let tokens = info.get("tokens");
    let cache = tokens.and_then(|t| t.get("cache"));
    let mid = opt_str(info.get("modelID"));
    let pid = opt_str(info.get("providerID"));
    let model = match (pid, mid) {
        (Some(p), Some(m)) => Some(format!("{p}/{m}")),
        (None, Some(m)) => Some(m),
        _ => None,
    };
    let dur = info
        .get("time")
        .and_then(|t| t.as_object())
        .and_then(|tm| {
            let cr = tm.get("created")?.as_f64()?;
            let cp = tm.get("completed")?.as_f64()?;
            if cp >= cr {
                Some((cp - cr) as i64)
            } else {
                None
            }
        });
    let cost_usd = info
        .get("cost")
        .filter(|v| !v.is_boolean())
        .and_then(|v| v.as_f64())
        .filter(|&c| c > 0.0);
    let meta = MessageMeta {
        model,
        input_tokens: tokens.and_then(|t| pos_int(t.get("input"))),
        output_tokens: tokens.and_then(|t| pos_int(t.get("output"))),
        cache_read_tokens: cache.and_then(|c| pos_int(c.get("read"))),
        cache_write_tokens: cache.and_then(|c| pos_int(c.get("write"))),
        reasoning_tokens: tokens.and_then(|t| pos_int(t.get("reasoning"))),
        cost_usd,
        duration_ms: dur,
        stop_reason: opt_str(info.get("finish")),
    };
    if meta.is_empty() { None } else { Some(meta) }
}

fn oc_file_part(db_str: &str, pid: &str, part: &Map<String, Value>) -> Option<Block> {
    let mime = part.get("mime").and_then(|v| v.as_str()).unwrap_or("");
    let url = part.get("url").and_then(|v| v.as_str()).unwrap_or("");
    let fn_opt = opt_str(part.get("filename"));
    if mime.starts_with("image/") {
        if let Some(local_p) = url.strip_prefix("file://") {
            return Some(Block::Image {
                image: ImageRef {
                    media_type: mime.to_string(),
                    size: 0,
                    alt: fn_opt,
                    source: "local_file".into(),
                    path: Some(local_p.to_string()),
                    ref_loc: None,
                },
            });
        }
        if url.starts_with("data:") {
            let data = url.split_once(',').map(|(_, d)| d).unwrap_or("");
            return Some(Block::Image {
                image: image_ref_b64(
                    data.len(),
                    Some(mime),
                    Some(ContentRef::sqlite_part(db_str, pid, "/url")),
                    fn_opt,
                ),
            });
        }
    }
    let text = fn_opt.or_else(|| {
        if url.is_empty() {
            None
        } else {
            Some(url.to_string())
        }
    })?;
    Some(Block::Event(EventBlock {
        kind: ts::EV_OTHER.into(),
        text: Some(text),
        url: None,
        full: None,
    }))
}

fn build_opencode_messages(
    db_path: &Path,
    sid: &str,
    cancel: Option<&AtomicBool>,
) -> Result<Vec<Message>, String> {
    let Ok(con) = t3::connect_ro(db_path) else {
        return Ok(Vec::new());
    };
    if !t3::has_table(&con, "message") || !t3::has_table(&con, "part") {
        return Ok(Vec::new());
    }
    let db_str = db_path.to_string_lossy().into_owned();
    let mut infos: HashMap<String, Map<String, Value>> = HashMap::new();
    let mut roles: HashMap<String, String> = HashMap::new();
    let mut order: Vec<String> = Vec::new();
    let mut created: HashMap<String, Option<i64>> = HashMap::new();

    {
        let Ok(mut stmt) = con.prepare(
            "SELECT id, data, time_created FROM message WHERE session_id = ?1 ORDER BY time_created, id",
        ) else {
            return Ok(Vec::new());
        };
        let Ok(rows) = stmt.query_map([sid], |r| {
            let id: String = r.get(0)?;
            let data = t3::parse_json_col(r.get_ref(1)?);
            let tc = r.get::<_, Option<i64>>(2).ok().flatten();
            Ok((id, data, tc))
        }) else {
            return Ok(Vec::new());
        };
        for (mid, data, tc) in rows.flatten() {
            let info = data.as_object().cloned().unwrap_or_default();
            let role = info
                .get("role")
                .and_then(|v| v.as_str())
                .unwrap_or("assistant")
                .to_string();
            let ts_val = info
                .get("time")
                .and_then(|t| parse_timestamp_ms(t.get("created")))
                .or(tc);
            roles.insert(mid.clone(), role);
            infos.insert(mid.clone(), info);
            created.insert(mid.clone(), ts_val);
            order.push(mid);
        }
    }

    let mut parts_by_msg: HashMap<String, Vec<OcPartItem>> = HashMap::new();
    {
        let Ok(mut stmt) = con.prepare(
            "SELECT id, message_id, data FROM part WHERE session_id = ?1 ORDER BY time_created, id",
        ) else {
            return Ok(Vec::new());
        };
        let Ok(rows) = stmt.query_map([sid], |r| {
            let pid: String = r.get(0)?;
            let mid: String = r.get(1)?;
            let data = t3::parse_json_col(r.get_ref(2)?);
            Ok((pid, mid, data))
        }) else {
            return Ok(Vec::new());
        };

        for (n, row_res) in rows.enumerate() {
            if n % 256 == 0 {
                check_cancel(cancel)?;
            }
            let Ok((pid, mid, data)) = row_res else {
                continue;
            };
            let Some(part) = data.as_object() else {
                continue;
            };
            let role = roles.get(&mid).map(String::as_str).unwrap_or("assistant");
            let ptype = part.get("type").and_then(|v| v.as_str()).unwrap_or("");
            if role == "user" {
                if ptype == "text" {
                    if part.get("synthetic").and_then(|v| v.as_bool()) == Some(true)
                        || part.get("ignored").and_then(|v| v.as_bool()) == Some(true)
                    {
                        continue;
                    }
                    if let Some(t) = part
                        .get("text")
                        .and_then(|v| v.as_str())
                        .map(str::trim)
                        .filter(|s| !s.is_empty())
                    {
                        parts_by_msg
                            .entry(mid)
                            .or_default()
                            .push(OcPartItem::UserText(t.to_string()));
                    }
                } else if ptype == "file" {
                    if let Some(blk) = oc_file_part(&db_str, &pid, part) {
                        parts_by_msg
                            .entry(mid)
                            .or_default()
                            .push(OcPartItem::SingleBlock(blk));
                    }
                }
                continue;
            }

            let item_opt: Option<OcPartItem> = match ptype {
                "text" => {
                    if part.get("synthetic").and_then(|v| v.as_bool()) == Some(true)
                        || part.get("ignored").and_then(|v| v.as_bool()) == Some(true)
                    {
                        None
                    } else {
                        part.get("text")
                            .and_then(|v| v.as_str())
                            .filter(|s| !s.trim().is_empty())
                            .map(|t| {
                                OcPartItem::SingleBlock(Block::Text(TextBlock {
                                    text: t.to_string(),
                                    full: None,
                                }))
                            })
                    }
                }
                "reasoning" => {
                    let text = part.get("text").and_then(|v| v.as_str()).unwrap_or("");
                    let dur = part
                        .get("time")
                        .and_then(|t| t.as_object())
                        .and_then(|tm| {
                            let s = tm.get("start")?.as_f64()?;
                            let e = tm.get("end")?.as_f64()?;
                            if e >= s { Some((e - s) as i64) } else { None }
                        });
                    Some(OcPartItem::SingleBlock(Block::Thinking(make_thinking(
                        text,
                        None,
                        dur,
                        Some(ContentRef::sqlite_part(&db_str, &pid, "/text")),
                        None,
                    ))))
                }
                "step-start" => Some(OcPartItem::SingleBlock(Block::Step(StepBlock {
                    phase: "start".into(),
                    ..Default::default()
                }))),
                "step-finish" => {
                    let cost_usd = part
                        .get("cost")
                        .filter(|v| !v.is_boolean())
                        .and_then(|v| v.as_f64());
                    Some(OcPartItem::SingleBlock(Block::Step(StepBlock {
                        phase: "finish".into(),
                        tokens: oc_total_tokens(part.get("tokens")),
                        cost_usd,
                        reason: opt_str(part.get("reason")),
                    })))
                }
                "tool" => {
                    let name = opt_str(part.get("tool"))
                        .or_else(|| opt_str(part.get("name")))
                        .unwrap_or_else(|| "unknown".into());
                    let cid = opt_str(part.get("callID"))
                        .or_else(|| opt_str(part.get("id")))
                        .unwrap_or_default();
                    let state = part.get("state").and_then(|v| v.as_object());
                    let inp = state
                        .and_then(|st| st.get("input"))
                        .or_else(|| part.get("input"));
                    let meta = state
                        .and_then(|st| st.get("metadata"))
                        .and_then(|v| v.as_object());
                    let st_title = state.and_then(|st| opt_str(st.get("title")));
                    let mut call = make_tool_call(
                        "opencode",
                        &cid,
                        &name,
                        inp,
                        Some(ContentRef::sqlite_part(&db_str, &pid, "/state/input")),
                        None,
                        true,
                    );
                    if let Some(ref st_t) = st_title {
                        if matches!(call.kind.as_str(), ts::KIND_EDIT | ts::KIND_WRITE)
                            || call.title.is_empty()
                        {
                            call.title = ts::one_line_title(st_t);
                        }
                    }
                    if let Some(m_obj) = meta {
                        if matches!(call.kind.as_str(), ts::KIND_EDIT | ts::KIND_WRITE) {
                            let path = ts::str_field(inp, &["filePath", "file_path", "path"])
                                .map(str::to_string)
                                .unwrap_or_else(|| call.title.clone());
                            let op = if call.kind == ts::KIND_WRITE {
                                if m_obj.get("exists").and_then(|v| v.as_bool()) == Some(true) {
                                    "update"
                                } else {
                                    "add"
                                }
                            } else {
                                "update"
                            };
                            let fd = m_obj.get("filediff").and_then(|v| v.as_object());
                            let counts = match (
                                fd.and_then(|f| f.get("additions")).and_then(|v| v.as_u64()),
                                fd.and_then(|f| f.get("deletions")).and_then(|v| v.as_u64()),
                            ) {
                                (Some(a), Some(d)) => Some((a as usize, d as usize)),
                                _ => m_obj
                                    .get("diff")
                                    .and_then(|v| v.as_str())
                                    .map(ts::count_diff_lines),
                            };
                            if let Some((ca, cd)) = counts {
                                let mut d = ts::single_file_diff(&path, op, ca, cd);
                                if m_obj.get("diff").and_then(|v| v.as_str()).is_some() {
                                    d.full = Some(ContentRef::sqlite_part(
                                        &db_str,
                                        &pid,
                                        "/state/metadata/diff",
                                    ));
                                }
                                call.diff = Some(d);
                            } else if let Some(ref mut d) = call.diff {
                                for f in &mut d.files {
                                    f.op = op.to_string();
                                }
                            }
                        }
                    }
                    let status_raw = state
                        .and_then(|st| st.get("status"))
                        .and_then(|v| v.as_str())
                        .unwrap_or("");
                    let error_s = state
                        .and_then(|st| st.get("error"))
                        .and_then(|v| v.as_str())
                        .unwrap_or("");
                    let status = match status_raw {
                        "completed" => ts::ST_SUCCESS,
                        "error" => {
                            if error_s.to_lowercase().contains("abort") {
                                ts::ST_INTERRUPTED
                            } else {
                                ts::ST_ERROR
                            }
                        }
                        "running" | "pending" => ts::ST_PENDING,
                        _ => ts::ST_UNKNOWN,
                    };
                    let output_opt = state
                        .and_then(|st| st.get("output"))
                        .and_then(|v| v.as_str());
                    let (res_txt, ptr) = if let Some(o) =
                        output_opt.filter(|_| status != ts::ST_ERROR || error_s.is_empty())
                    {
                        (o, "/state/output")
                    } else if !error_s.is_empty() {
                        (error_s, "/state/error")
                    } else {
                        ("", "/state/output")
                    };
                    let exit_code = meta
                        .and_then(|m| m.get("exit"))
                        .filter(|v| !v.is_boolean())
                        .and_then(|v| v.as_i64());
                    let res = make_result(
                        &cid,
                        status,
                        res_txt,
                        Some(ContentRef::sqlite_part(&db_str, &pid, ptr)),
                        exit_code,
                        oc_time_span(state),
                        Vec::new(),
                        None,
                    );
                    Some(OcPartItem::MultiBlocks(vec![
                        Block::ToolCall(call),
                        Block::ToolResult(res),
                    ]))
                }
                "agent" => part.get("name").and_then(|v| v.as_str()).map(|nm| {
                    OcPartItem::SingleBlock(Block::Event(EventBlock {
                        kind: ts::EV_OTHER.into(),
                        text: Some(format!("@{nm}")),
                        url: None,
                        full: None,
                    }))
                }),
                "patch" => {
                    let files: Vec<String> = part
                        .get("files")
                        .and_then(|v| v.as_array())
                        .map(|arr| {
                            arr.iter()
                                .filter_map(|x| x.as_str().map(str::to_string))
                                .collect()
                        })
                        .unwrap_or_default();
                    if files.is_empty() {
                        None
                    } else {
                        let cid = opt_str(part.get("id"))
                            .or_else(|| opt_str(part.get("hash")))
                            .unwrap_or_else(|| "patch".into());
                        let mut call = make_tool_call(
                            "opencode",
                            &cid,
                            "patch",
                            part.get("files"),
                            None,
                            None,
                            false,
                        );
                        call.title = ts::one_line_title(&files[0]);
                        call.detail = if files.len() > 1 {
                            Some(format!("{} 个文件", files.len()))
                        } else {
                            None
                        };
                        call.diff = Some(ts::diff_summary(
                            files
                                .iter()
                                .map(|f| DiffFileEntry {
                                    path: f.clone(),
                                    op: "update".into(),
                                    added: 0,
                                    removed: 0,
                                })
                                .collect(),
                        ));
                        let res = make_result(
                            &cid,
                            ts::ST_SUCCESS,
                            &files.join("\n"),
                            None,
                            None,
                            None,
                            Vec::new(),
                            None,
                        );
                        Some(OcPartItem::MultiBlocks(vec![
                            Block::ToolCall(call),
                            Block::ToolResult(res),
                        ]))
                    }
                }
                "file" => oc_file_part(&db_str, &pid, part).map(OcPartItem::SingleBlock),
                _ => None,
            };

            if let Some(item) = item_opt {
                parts_by_msg.entry(mid).or_default().push(item);
            }
        }
    }

    let mut out: Vec<Message> = Vec::new();
    for mid in order {
        let role = roles.get(&mid).cloned().unwrap_or_else(|| "assistant".into());
        let ts_val = created.get(&mid).copied().flatten();
        let items = parts_by_msg.remove(&mid).unwrap_or_default();

        if role == "user" {
            let mut pending_imgs: Vec<Block> = Vec::new();
            let mut last_user_idx: Option<usize> = None;
            for it in items {
                match it {
                    OcPartItem::UserText(t) => {
                        let idx = out.len();
                        out.push(Message {
                            role: "user".into(),
                            ts: ts_val,
                            id: Some(mid.clone()),
                            blocks: vec![Block::Text(TextBlock { text: t, full: None })],
                            ..Default::default()
                        });
                        last_user_idx = Some(idx);
                    }
                    OcPartItem::SingleBlock(b) => pending_imgs.push(b),
                    OcPartItem::MultiBlocks(bs) => pending_imgs.extend(bs),
                }
            }
            if !pending_imgs.is_empty() {
                if let Some(idx) = last_user_idx {
                    out[idx].blocks.extend(pending_imgs);
                } else {
                    out.push(Message {
                        role: "user".into(),
                        ts: ts_val,
                        id: Some(mid.clone()),
                        blocks: pending_imgs,
                        ..Default::default()
                    });
                }
            }
            continue;
        }

        let mut blocks: Vec<Block> = Vec::new();
        for it in items {
            match it {
                OcPartItem::SingleBlock(b) => blocks.push(b),
                OcPartItem::MultiBlocks(bs) => blocks.extend(bs),
                OcPartItem::UserText(_) => {}
            }
        }
        if let Some(info) = infos.get(&mid) {
            if let Some(err) = info.get("error").and_then(|v| v.as_object()) {
                let name = err.get("name").and_then(|v| v.as_str()).unwrap_or("");
                if name == "MessageAbortedError" {
                    blocks.push(Block::Event(EventBlock {
                        kind: ts::EV_ABORTED.into(),
                        text: None,
                        url: None,
                        full: None,
                    }));
                } else {
                    let msg_txt = err
                        .get("data")
                        .and_then(|d| d.get("message"))
                        .and_then(|v| v.as_str())
                        .filter(|s| !s.is_empty())
                        .unwrap_or(name);
                    blocks.push(Block::Event(EventBlock {
                        kind: ts::EV_ERROR.into(),
                        text: if msg_txt.is_empty() {
                            None
                        } else {
                            Some(msg_txt.to_string())
                        },
                        url: None,
                        full: None,
                    }));
                }
            }
            if !blocks.is_empty() {
                let meta = if role == "assistant" {
                    oc_meta(info)
                } else {
                    None
                };
                out.push(Message {
                    role,
                    ts: ts_val,
                    id: Some(mid),
                    blocks,
                    meta,
                    ..Default::default()
                });
            }
        }
    }
    Ok(out)
}

// ---------------------------------------------------------------------------
// 5. Antigravity SQLite + Protobuf adapter
// ---------------------------------------------------------------------------

fn proto_bytes<'a>(fields: &'a [(u64, u8, ProtoVal<'a>)], num: u64) -> Option<&'a [u8]> {
    fields.iter().find_map(|(fnum, _, val)| {
        if *fnum == num {
            if let ProtoVal::Bytes(b) = val {
                return Some(*b);
            }
        }
        None
    })
}

fn agy_text_fields(payload: Option<&[u8]>) -> (String, String) {
    let Some(data) = payload else {
        return (String::new(), String::new());
    };
    let top = antigravity::parse_proto_fields(data);
    let Some(f20) = proto_bytes(&top, 20) else {
        return (String::new(), String::new());
    };
    let sub = antigravity::parse_proto_fields(f20);
    let thought = proto_bytes(&sub, 3)
        .map(|b| String::from_utf8_lossy(b).trim().to_string())
        .unwrap_or_default();
    let said = proto_bytes(&sub, 1)
        .map(|b| String::from_utf8_lossy(b).trim().to_string())
        .unwrap_or_default();
    (thought, said)
}

fn agy_f114(payload: Option<&[u8]>) -> String {
    let Some(data) = payload else {
        return String::new();
    };
    let top = antigravity::parse_proto_fields(data);
    proto_bytes(&top, 114)
        .map(|b| String::from_utf8_lossy(b).trim().to_string())
        .unwrap_or_default()
}

fn agy_f24(payload: Option<&[u8]>) -> String {
    let Some(data) = payload else {
        return String::new();
    };
    let top = antigravity::parse_proto_fields(data);
    let raw = proto_bytes(&top, 24)
        .map(|b| String::from_utf8_lossy(b).into_owned())
        .unwrap_or_default();
    raw.chars()
        .filter(|c| !c.is_control() || matches!(c, '\n' | '\t'))
        .collect::<String>()
        .trim()
        .to_string()
}

fn agy_compaction_summary(payload: Option<&[u8]>) -> String {
    let Some(data) = payload else {
        return String::new();
    };
    let top = antigravity::parse_proto_fields(data);
    let Some(f30) = proto_bytes(&top, 30) else {
        return String::new();
    };
    let sub = antigravity::parse_proto_fields(f30);
    proto_bytes(&sub, 5)
        .map(|b| String::from_utf8_lossy(b).trim().to_string())
        .unwrap_or_default()
}

fn agy_arg_keys(kind: &str) -> &'static [&'static str] {
    match kind {
        ts::KIND_READ => &["AbsolutePath", "absolute_path", "Path", "path", "file_path"],
        ts::KIND_WRITE | ts::KIND_EDIT => &[
            "TargetFile",
            "target_file",
            "AbsolutePath",
            "Path",
            "path",
            "file_path",
        ],
        ts::KIND_SHELL => &["CommandLine", "command_line", "command", "Command"],
        ts::KIND_WEB => &["query", "Query", "url", "Url"],
        ts::KIND_AGENT => &[
            "Role",
            "TaskName",
            "task_name",
            "description",
            "Description",
            "Prompt",
            "name",
            "brief",
        ],
        ts::KIND_ASK => &["question", "Question"],
        _ => &[],
    }
}

fn build_agy_call(
    canon: &str,
    raw_name: &str,
    cid: &str,
    args: Option<&Value>,
    args_json: &str,
) -> ToolCallBlock {
    let n = ts::normalize_tool("claude", canon, None);
    let mut kind = match canon {
        "Read" => ts::KIND_READ.to_string(),
        "Write" => ts::KIND_WRITE.to_string(),
        "Edit" => ts::KIND_EDIT.to_string(),
        "Bash" => ts::KIND_SHELL.to_string(),
        "Task" => ts::KIND_AGENT.to_string(),
        "WebSearch" | "WebFetch" => ts::KIND_WEB.to_string(),
        "Ask" => ts::KIND_ASK.to_string(),
        _ => n.kind,
    };
    let server = n.server;
    let mut title = String::new();
    let mut detail: Option<String> = None;
    let mut diff: Option<CallDiff> = None;

    if kind == ts::KIND_MCP {
        title = ts::split_mcp_name(canon)
            .map(|(s, t)| ts::title_mcp(&s, &t))
            .unwrap_or_else(|| ts::one_line_title(raw_name));
        detail = ts::first_string_field(args);
    } else {
        let v = ts::str_field(args, agy_arg_keys(&kind));
        if let Some(val_s) = v {
            if kind == ts::KIND_READ {
                let s_ln = ts::u64_field(args, &["StartLine", "start_line", "offset"]);
                let e_ln = ts::u64_field(args, &["EndLine", "end_line"]);
                let lim = match (s_ln.or(Some(1)), e_ln) {
                    (Some(s), Some(e)) if e >= s => Some(e - s + 1),
                    _ => ts::u64_field(args, &["limit"]),
                };
                let (t, d) = ts::title_read(val_s, s_ln, lim);
                title = t;
                detail = d;
            } else {
                title = ts::one_line_title(val_s);
            }
        }
        if let Some(d) = ts::str_field(args, &["toolAction", "toolSummary"]) {
            detail = Some(ts::one_line_title(d));
        }
        if let Some(val_s) = v {
            if kind == ts::KIND_WRITE {
                if let Some(content) = ts::str_allow_empty(
                    args,
                    &["CodeContent", "code_content", "Content", "content"],
                ) {
                    diff = Some(ts::single_file_diff(
                        val_s,
                        "add",
                        ts::count_lines(content),
                        0,
                    ));
                }
            } else if kind == ts::KIND_EDIT {
                let old = ts::str_allow_empty(
                    args,
                    &["TargetContent", "target_content", "Target", "old_string"],
                );
                let new = ts::str_allow_empty(
                    args,
                    &[
                        "ReplacementContent",
                        "replacement_content",
                        "Replacement",
                        "new_string",
                    ],
                );
                if let (Some(o), Some(nw)) = (old, new) {
                    let (a, r) = ts::line_change_counts(o, nw);
                    diff = Some(ts::single_file_diff(val_s, "update", a, r));
                }
            }
        }
    }

    if kind == ts::KIND_SHELL && !title.is_empty() {
        kind = ts::refine_shell_kind(&title).to_string();
    }
    if title.is_empty() {
        title = ts::one_line_title(raw_name);
    }
    let p = ts::preview_chars(args_json, INPUT_PREVIEW_CHARS);
    ToolCallBlock {
        id: cid.to_string(),
        raw_name: raw_name.to_string(),
        kind,
        title,
        detail,
        server,
        input_preview: p.text,
        input_total_len: p.total_len,
        input_full: None,
        diff,
        by_user: false,
    }
}

fn build_antigravity_messages(
    path: &Path,
    cancel: Option<&AtomicBool>,
) -> Result<(Vec<Message>, Vec<String>), String> {
    let mut msgs: Vec<Message> = Vec::new();
    let mut warnings: Vec<String> = Vec::new();
    if !path.is_file() {
        return Ok((msgs, warnings));
    }
    let Ok(conn) = antigravity::connect_ro(path) else {
        return Ok((msgs, warnings));
    };

    let mut known_mcp: HashSet<String> = HashSet::new();
    if let Ok(mut mstmt) = conn.prepare("SELECT data FROM metadata") {
        if let Ok(rows) = mstmt.query_map([], |r| r.get::<_, Vec<u8>>(0)) {
            for blob in rows.flatten() {
                known_mcp.extend(antigravity::mcp_servers_in(&blob));
            }
        }
    }

    let mut decoded_gens: Vec<(String, i64, i64, i64, i64)> = Vec::new();
    if let Ok(mut gstmt) = conn.prepare("SELECT data FROM gen_metadata ORDER BY idx ASC") {
        if let Ok(rows) = gstmt.query_map([], |r| r.get::<_, Option<Vec<u8>>>(0)) {
            for gdata in rows.flatten().flatten() {
                let (gm, u_in, t_out, c_in, g_reas) = antigravity::decode_gen_metadata(&gdata);
                if u_in + c_in == 0 && t_out == 0 {
                    continue;
                }
                decoded_gens.push((gm, u_in, t_out, c_in, g_reas));
            }
        }
    }

    let mut gen_pos = 0usize;
    let mut call_order: Vec<String> = Vec::new();
    let mut calls: HashSet<String> = HashSet::new();
    let mut paired: HashSet<String> = HashSet::new();
    let mut batch: Vec<String> = Vec::new();

    if let Ok(mut stmt) = conn.prepare(
        "SELECT idx, step_type, status, metadata, step_payload FROM steps ORDER BY idx ASC",
    ) {
        if let Ok(rows) = stmt.query_map([], |r| {
            Ok((
                r.get::<_, i64>(0)?,
                r.get::<_, i64>(1)?,
                r.get::<_, i64>(2).unwrap_or(0),
                r.get::<_, Option<Vec<u8>>>(3).ok().flatten(),
                r.get::<_, Option<Vec<u8>>>(4).ok().flatten(),
            ))
        }) {
            for (k, row_res) in rows.enumerate() {
                if k % 256 == 0 {
                    check_cancel(cancel)?;
                }
                let Ok((idx, stype, row_status, meta_blob, payload_blob)) = row_res else {
                    continue;
                };
                let ts_val = antigravity::decode_timestamp(meta_blob.as_deref())
                    .map(|sec| (sec * 1000.0) as i64);
                let pl = payload_blob.as_deref();

                match stype {
                    14 => {
                        let txt = antigravity::extract_user_text(pl);
                        if !txt.is_empty() {
                            msgs.push(Message {
                                role: "user".into(),
                                ts: ts_val,
                                id: Some(idx.to_string()),
                                blocks: vec![Block::Text(TextBlock {
                                    text: txt,
                                    full: None,
                                })],
                                ..Default::default()
                            });
                        }
                    }
                    15 => {
                        let mut g_meta: Option<MessageMeta> = None;
                        if let Some((gm, u_in, t_out, c_in, g_reas)) = decoded_gens.get(gen_pos) {
                            let cand = MessageMeta {
                                model: if gm.is_empty() {
                                    None
                                } else {
                                    Some(gm.clone())
                                },
                                input_tokens: if *u_in > 0 { Some(*u_in) } else { None },
                                output_tokens: if *t_out > 0 { Some(*t_out) } else { None },
                                cache_read_tokens: if *c_in > 0 { Some(*c_in) } else { None },
                                reasoning_tokens: if *g_reas > 0 { Some(*g_reas) } else { None },
                                ..Default::default()
                            };
                            if !cand.is_empty() {
                                g_meta = Some(cand);
                            }
                        }
                        gen_pos += 1;

                        let raw_calls = antigravity::extract_tool_calls(pl);
                        let mut blocks: Vec<Block> = Vec::new();
                        let (thought, said) = agy_text_fields(pl);
                        if !thought.is_empty() {
                            blocks.push(Block::Thinking(make_thinking(
                                &thought,
                                None,
                                None,
                                None,
                                Some(false),
                            )));
                        }
                        if !said.is_empty() {
                            blocks.push(Block::Text(TextBlock {
                                text: said,
                                full: None,
                            }));
                        }
                        batch.clear();
                        for (ci, (name, args_json, cid)) in raw_calls.into_iter().enumerate() {
                            let eff_id = if cid.is_empty() {
                                if ci == 0 {
                                    format!("agy-{idx}")
                                } else {
                                    format!("agy-{idx}-{ci}")
                                }
                            } else {
                                cid
                            };
                            let canon = antigravity::canon_tool(&name, &args_json, &known_mcp);
                            let parsed_args = if args_json.is_empty() {
                                None
                            } else {
                                serde_json::from_str::<Value>(&args_json).ok()
                            };
                            let call = build_agy_call(
                                &canon,
                                &name,
                                &eff_id,
                                parsed_args.as_ref(),
                                &args_json,
                            );
                            if calls.insert(eff_id.clone()) {
                                call_order.push(eff_id.clone());
                            }
                            batch.push(eff_id);
                            blocks.push(Block::ToolCall(call));
                        }
                        if !blocks.is_empty() {
                            msgs.push(Message {
                                role: "assistant".into(),
                                ts: ts_val,
                                id: Some(idx.to_string()),
                                blocks,
                                meta: g_meta,
                                ..Default::default()
                            });
                        }
                    }
                    132 => {
                        let (out_text, exit_code) = antigravity::extract_tool_result(pl);
                        let (r_name, r_args, r_cid) = antigravity::extract_result_call(pl);
                        let mut target_id = if !r_cid.is_empty() && calls.contains(&r_cid) {
                            Some(r_cid.clone())
                        } else {
                            None
                        };
                        if target_id.is_none() && !r_name.is_empty() && !r_cid.is_empty() {
                            let canon = antigravity::canon_tool(&r_name, &r_args, &known_mcp);
                            let parsed_args = if r_args.is_empty() {
                                None
                            } else {
                                serde_json::from_str::<Value>(&r_args).ok()
                            };
                            let call = build_agy_call(
                                &canon,
                                &r_name,
                                &r_cid,
                                parsed_args.as_ref(),
                                &r_args,
                            );
                            if calls.insert(r_cid.clone()) {
                                call_order.push(r_cid.clone());
                            }
                            msgs.push(Message {
                                role: "assistant".into(),
                                ts: ts_val,
                                id: Some(format!("{idx}-call")),
                                blocks: vec![Block::ToolCall(call)],
                                ..Default::default()
                            });
                            target_id = Some(r_cid);
                        }
                        if target_id.is_none() {
                            target_id = batch.iter().find(|id| !paired.contains(*id)).cloned();
                        }
                        if target_id.is_none() {
                            target_id = call_order
                                .iter()
                                .rev()
                                .find(|id| !paired.contains(*id))
                                .cloned();
                        }
                        let cid = target_id.unwrap_or_default();
                        if !cid.is_empty() {
                            paired.insert(cid.clone());
                        }
                        let status = if exit_code != 0 {
                            ts::ST_ERROR
                        } else if matches!(row_status, 1 | 2 | 4) {
                            ts::ST_PENDING
                        } else if antigravity::result_failed(row_status, 0) {
                            ts::ST_ERROR
                        } else {
                            ts::ST_SUCCESS
                        };
                        let res = make_result(
                            &cid,
                            status,
                            &out_text,
                            None,
                            Some(exit_code),
                            None,
                            Vec::new(),
                            None,
                        );
                        msgs.push(Message {
                            role: "tool".into(),
                            ts: ts_val,
                            id: Some(idx.to_string()),
                            blocks: vec![Block::ToolResult(res)],
                            ..Default::default()
                        });
                    }
                    101 => {
                        let txt = agy_f114(pl);
                        if !txt.is_empty() {
                            msgs.push(Message {
                                role: "system".into(),
                                ts: ts_val,
                                id: Some(idx.to_string()),
                                injected: true,
                                blocks: vec![make_text_block(&txt, None)],
                                ..Default::default()
                            });
                        }
                    }
                    17 => {
                        let txt = agy_f24(pl);
                        if !txt.is_empty() {
                            msgs.push(Message {
                                role: "system".into(),
                                ts: ts_val,
                                id: Some(idx.to_string()),
                                blocks: vec![Block::Event(EventBlock {
                                    kind: ts::EV_ERROR.into(),
                                    text: Some(txt),
                                    url: None,
                                    full: None,
                                })],
                                ..Default::default()
                            });
                        }
                    }
                    23 => {
                        let summ = agy_compaction_summary(pl);
                        let ev = if summ.is_empty() {
                            EventBlock {
                                kind: ts::EV_COMPACTION.into(),
                                text: None,
                                url: None,
                                full: None,
                            }
                        } else {
                            make_summary_event(ts::EV_COMPACTION, &summ, None)
                        };
                        msgs.push(Message {
                            role: "system".into(),
                            ts: ts_val,
                            id: Some(idx.to_string()),
                            blocks: vec![Block::Event(ev)],
                            ..Default::default()
                        });
                    }
                    _ => {}
                }
            }
        }
    }

    warnings.push(
        "antigravity：结果按字段 5.4 回显的 call_id 配对（缺失时按出现顺序）；思考文本取自步骤 payload 字段 20.3、助手回复取自 20.1（均为推断）".to_string(),
    );
    Ok((msgs, warnings))
}

// ---------------------------------------------------------------------------
// 6. T3 Code conversation converter
// ---------------------------------------------------------------------------

fn convo_to_messages(convo: &[Value], style: &str) -> Vec<Message> {
    let mut msgs = Vec::with_capacity(convo.len());
    for item in convo {
        let role = item
            .get("role")
            .and_then(|v| v.as_str())
            .filter(|s| !s.is_empty())
            .unwrap_or("assistant");
        let ts_val = item.get("ts").and_then(|v| v.as_i64());
        let itype = item.get("type").and_then(|v| v.as_str()).unwrap_or("");
        let mid = opt_str(item.get("id"));

        match itype {
            "compaction" => msgs.push(Message {
                role: "system".into(),
                ts: ts_val,
                blocks: vec![Block::Event(EventBlock {
                    kind: ts::EV_COMPACTION.into(),
                    text: None,
                    url: None,
                    full: None,
                })],
                ..Default::default()
            }),
            "text" => {
                let txt = item.get("text").and_then(|v| v.as_str()).unwrap_or("");
                msgs.push(Message {
                    role: role.to_string(),
                    ts: ts_val,
                    blocks: vec![Block::Text(TextBlock {
                        text: txt.to_string(),
                        full: None,
                    })],
                    ..Default::default()
                });
            }
            "thinking" => {
                let txt = item.get("text").and_then(|v| v.as_str()).unwrap_or("");
                msgs.push(Message {
                    role: "assistant".into(),
                    ts: ts_val,
                    blocks: vec![Block::Thinking(make_thinking(txt, None, None, None, None))],
                    ..Default::default()
                });
            }
            "tool_use" => {
                let cid = item
                    .get("id")
                    .and_then(|v| v.as_str())
                    .unwrap_or("")
                    .to_string();
                let raw = item
                    .get("name")
                    .and_then(|v| v.as_str())
                    .filter(|s| !s.is_empty())
                    .unwrap_or("Tool");
                let call = make_tool_call(style, &cid, raw, item.get("input"), None, None, true);
                msgs.push(Message {
                    role: "assistant".into(),
                    ts: ts_val,
                    id: if cid.is_empty() { None } else { Some(cid) },
                    blocks: vec![Block::ToolCall(call)],
                    ..Default::default()
                });
            }
            "tool_result" => {
                let status = if item.get("is_error").and_then(|v| v.as_bool()) == Some(true) {
                    ts::ST_ERROR
                } else {
                    ts::ST_SUCCESS
                };
                let tuid = item
                    .get("tool_use_id")
                    .and_then(|v| v.as_str())
                    .unwrap_or("");
                let txt = item.get("text").and_then(|v| v.as_str()).unwrap_or("");
                let res = make_result(tuid, status, txt, None, None, None, Vec::new(), None);
                msgs.push(Message {
                    role: "tool".into(),
                    ts: ts_val,
                    id: mid,
                    blocks: vec![Block::ToolResult(res)],
                    ..Default::default()
                });
            }
            _ => {}
        }
    }
    msgs
}

// ---------------------------------------------------------------------------
// Public entry points: `build_transcript` and `apply_usage_header`
// ---------------------------------------------------------------------------

pub fn build_transcript(
    src: &str,
    path: &Path,
    session_id: Option<&str>,
    cancel: Option<&AtomicBool>,
) -> Result<Transcript, String> {
    match src {
        "claude" => {
            let msgs = ClaudeTranscriptBuilder::new(path, cancel).run()?;
            let meta = claude::read_session_meta(path);
            let sid = session_id
                .map(str::to_string)
                .or(meta.session_id)
                .or_else(|| path.file_stem().and_then(|s| s.to_str()).map(str::to_string));
            Ok(finalize_transcript(
                src,
                path,
                sid,
                msgs,
                meta.title,
                meta.cwd,
                Vec::new(),
            ))
        }
        "codex" => {
            let mut b = CodexTranscriptBuilder::new(path, cancel);
            b.run()?;
            let meta = codex::read_session_meta(path);
            let sid = session_id
                .map(str::to_string)
                .or(meta.session_id)
                .or(b.session_id);
            Ok(finalize_transcript(
                src,
                path,
                sid,
                b.messages,
                meta.title,
                meta.cwd.or(b.cwd),
                Vec::new(),
            ))
        }
        "omp" | "pi" => {
            let mut b = OmpTranscriptBuilder::new(src, path, cancel);
            let msgs = b.run()?;
            let meta = if src == "pi" {
                pi::read_session_meta(path)
            } else {
                omp::read_session_meta(path)
            };
            let sid = session_id
                .map(str::to_string)
                .or(meta.session_id)
                .or_else(|| path.file_stem().and_then(|s| s.to_str()).map(str::to_string));
            let hdr_cwd = b.header.as_ref().and_then(|h| opt_str(h.get("cwd")));
            Ok(finalize_transcript(
                src,
                path,
                sid,
                msgs,
                b.title.or(meta.title),
                meta.cwd.or(hdr_cwd),
                Vec::new(),
            ))
        }
        "opencode" => {
            let sid = session_id
                .filter(|s| !s.is_empty())
                .ok_or_else(|| "OpenCode 需要 session_id".to_string())?;
            let msgs = build_opencode_messages(path, sid, cancel)?;
            let (title, cwd) = opencode::read_session_meta(path, sid)
                .map(|m| (m.title, m.cwd))
                .unwrap_or((None, None));
            Ok(finalize_transcript(
                src,
                path,
                Some(sid.to_string()),
                msgs,
                title,
                cwd,
                Vec::new(),
            ))
        }
        "antigravity" => {
            let (msgs, warnings) = build_antigravity_messages(path, cancel)?;
            let meta = antigravity::read_session_meta(path);
            let sid = session_id
                .map(str::to_string)
                .or(meta.session_id)
                .or_else(|| path.file_stem().and_then(|s| s.to_str()).map(str::to_string));
            Ok(finalize_transcript(
                src,
                path,
                sid,
                msgs,
                meta.title,
                meta.cwd,
                warnings,
            ))
        }
        "t3" => {
            let tid = session_id
                .filter(|s| !s.is_empty())
                .ok_or_else(|| "T3 需要 thread_id".to_string())?;
            let convo = t3::read_conversation(path, tid);
            let (title, cwd) = t3::read_session_meta(path, tid)
                .map(|m| (m.title, m.cwd))
                .unwrap_or((None, None));
            let msgs = convo_to_messages(&convo, "t3");
            Ok(finalize_transcript(
                src,
                path,
                Some(tid.to_string()),
                msgs,
                title,
                cwd,
                Vec::new(),
            ))
        }
        other => Err(format!("未知数据源：{other}")),
    }
}

fn collect_claude_subagent_files(dir: &Path, out: &mut Vec<PathBuf>) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    for e in entries.flatten() {
        let p = e.path();
        if p.is_dir() {
            collect_claude_subagent_files(&p, out);
        } else if p.extension().and_then(|x| x.to_str()) == Some("jsonl")
            && p.file_name().and_then(|s| s.to_str()) != Some("journal.jsonl")
            && claude::is_subagent(&p)
        {
            out.push(p);
        }
    }
}

fn usage_of(src: &str, path: &Path, sid: Option<&str>) -> Option<TokenUsage> {
    match src {
        "claude" => {
            if claude::is_subagent(path) {
                return Some(claude::scan_session(path, true, false, true, None).0);
            }
            let (_, main, sdir) = claude::session_artifacts(path);
            let mut files = if main.is_file() {
                vec![main]
            } else {
                vec![path.to_path_buf()]
            };
            if sdir.is_dir() {
                let mut subs = Vec::new();
                collect_claude_subagent_files(&sdir, &mut subs);
                subs.sort();
                files.extend(subs);
            }
            let usages: Vec<TokenUsage> = files
                .iter()
                .map(|f| claude::scan_session(f, true, false, true, None).0)
                .collect();
            Some(TokenUsage::merge_many(usages.iter()))
        }
        "codex" => codex::scan_with_children(path, &codex::folded_children(path), None).map(|s| s.0),
        "opencode" => opencode::aggregate_usage(path, sid.unwrap_or("")),
        "omp" => Some(omp::scan_folded(path).0),
        "pi" => Some(omp::scan_folded(path).0),
        "antigravity" => Some(antigravity::scan_usage_loc(path, None).0),
        "t3" => t3::aggregate_usage(path, sid.unwrap_or("")),
        _ => None,
    }
}

pub fn apply_usage_header(tr: &mut Transcript, src: &str, path: &Path, sid: Option<&str>) {
    let Some(u) = usage_of(src, path, sid) else {
        return;
    };
    let cost = metrics::cost_usd(&u, None);
    tr.input_tokens = Some(u.input_tokens);
    tr.output_tokens = Some(u.output_tokens);
    tr.cache_read_tokens = Some(u.cache_read_input_tokens);
    tr.cache_write_tokens = Some(u.cache_creation_input_tokens);
    tr.total_tokens = Some(u.total());
    tr.cost_usd = Some(cost);
    tr.reported_cost_usd = u.reported_cost_usd.filter(|&c| c > 0.0);
}

#[cfg(test)]
mod tests {
    use crate::transcript::{
        VIEW_ALL, compute_turn_telemetries, find_search_hits, flatten_rows, load_transcript,
        parse_diff, summarize_file_changes, transcript_to_markdown,
    };
    use serde_json::json;

    #[test]
    fn test_claude_transcript_end_to_end() {
        let tmp = std::env::temp_dir().join(format!(
            "tcer_transcript_test_{}.jsonl",
            std::process::id()
        ));
        let lines = [
            json!({
                "type": "user",
                "uuid": "u1",
                "sessionId": "ts-1",
                "cwd": "/workspace/TCER",
                "timestamp": "2026-12-20T12:00:00Z",
                "message": {"role": "user", "content": "请修改 src/lib.rs"}
            }),
            json!({
                "type": "assistant",
                "uuid": "a1",
                "timestamp": "2026-12-20T12:00:02Z",
                "message": {
                    "id": "m1",
                    "role": "assistant",
                    "model": "claude-opus-4-8",
                    "usage": {"input_tokens": 400, "cache_read_input_tokens": 1000, "output_tokens": 120},
                    "content": [
                        {"type": "thinking", "thinking": "先编辑文件"},
                        {"type": "tool_use", "id": "tu1", "name": "Edit", "input": {"file_path": "/workspace/TCER/src/lib.rs", "old_string": "old()", "new_string": "new_a()\nnew_b()"}}
                    ]
                }
            }),
            json!({
                "type": "user",
                "timestamp": "2026-12-20T12:00:03Z",
                "message": {
                    "role": "user",
                    "content": [{"type": "tool_result", "tool_use_id": "tu1", "content": "ok"}]
                }
            }),
            json!({
                "type": "assistant",
                "uuid": "a2",
                "timestamp": "2026-12-20T12:00:05Z",
                "message": {
                    "id": "m2",
                    "role": "assistant",
                    "model": "claude-opus-4-8",
                    "usage": {"input_tokens": 500, "output_tokens": 80},
                    "content": [{"type": "text", "text": "已完成 src/lib.rs 修改。"}]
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

        let tr = load_transcript("claude", &tmp, Some("ts-1"), true, false, None).unwrap();
        let _ = std::fs::remove_file(&tmp);

        assert_eq!(tr.question_count, 1);
        assert_eq!(tr.tool_call_count, 1);
        assert_eq!(tr.turns.len(), 1);
        assert!(tr.turns[0].final_reply.is_some());

        let rows = flatten_rows(&tr.turns, VIEW_ALL, true, None, None, None, false);
        assert!(!rows.is_empty());

        let hits = find_search_hits(&tr.turns, "src/lib.rs").unwrap();
        assert!(hits.total >= 2);

        let telems = compute_turn_telemetries(&tr);
        assert_eq!(telems.len(), 1);
        assert!(telems[0].has_code_change);

        let fchanges = summarize_file_changes(&tr);
        assert_eq!(fchanges.len(), 1);
        assert_eq!(fchanges[0].display_path, "src/lib.rs");

        let md = transcript_to_markdown(&tr, true, "你", None, None);
        assert!(md.contains("Update(src/lib.rs)"));

        let diff_lines = parse_diff("@@ -1,1 +1,2 @@\n-old()\n+new_a()\n+new_b()");
        assert_eq!(diff_lines.len(), 3);
    }
}

//! Session transcript AST, Turn builder, virtual row flattener, search, lazy content loader,
//! diff parser, turn telemetry, file change summary, and Markdown exporter (`core/transcript.py` port).
//!
//! Pure data & display structures — completely decoupled from GUI toolkits and metric CSVs.

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet, VecDeque};
use std::fs::File;
use std::io::{BufRead, BufReader, Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

use chrono::{Datelike, Local, TimeZone};
use once_cell::sync::Lazy;
use regex::Regex;
use rusqlite::{Connection, OpenFlags};
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::cache;
use crate::parse_util::normcase_path;
use crate::pricing;
use crate::readers::{codex, omp};
use crate::tool_summary::{
    self as ts, AgentStyle, CallDiff, ContentRef, DiffFileEntry, EventDisplay, MergedTitle,
    StepDiffCounts, StepMeta, StepTitle, TurnSummary,
};

pub const QUESTION_PREVIEW_CHARS: usize = 80;
pub const SNIPPET_CHARS: usize = 160;
pub const MAX_PINNED_FAILURES: usize = 5;
pub const FAILURE_PREVIEW_LINES: usize = 6;
pub const STEP_PREVIEW_LINES: usize = 12;
pub const VIEW_ALL: &str = "all";
pub const VIEW_CONVERSATION: &str = "conversation";
pub const VIEW_CHANGES: &str = "changes";
pub const FULL_TEXT_CAP: usize = 32 * 1024 * 1024;
const BIG_PREVIEW_LINES: usize = 1_000_000_000;
const LRU_CACHE_MAX: usize = 8;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TranscriptCancelled;

impl std::fmt::Display for TranscriptCancelled {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "transcript loading cancelled")
    }
}

impl std::error::Error for TranscriptCancelled {}

// ---------------------------------------------------------------------------
// Blocks & Messages
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct ImageRef {
    pub media_type: String,
    pub size: usize,
    pub alt: Option<String>,
    pub source: String, // "inline" | "local_file"
    pub path: Option<String>,
    pub ref_loc: Option<ContentRef>,
}

impl Default for ImageRef {
    fn default() -> Self {
        Self {
            media_type: "application/octet-stream".to_string(),
            size: 0,
            alt: None,
            source: "inline".to_string(),
            path: None,
            ref_loc: None,
        }
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct MessageMeta {
    pub model: Option<String>,
    pub input_tokens: Option<i64>,
    pub output_tokens: Option<i64>,
    pub cache_read_tokens: Option<i64>,
    pub cache_write_tokens: Option<i64>,
    pub reasoning_tokens: Option<i64>,
    pub cost_usd: Option<f64>,
    pub duration_ms: Option<i64>,
    pub stop_reason: Option<String>,
}

impl MessageMeta {
    pub fn is_empty(&self) -> bool {
        self.model.is_none()
            && self.input_tokens.is_none()
            && self.output_tokens.is_none()
            && self.cache_read_tokens.is_none()
            && self.cache_write_tokens.is_none()
            && self.reasoning_tokens.is_none()
            && self.cost_usd.is_none()
            && self.duration_ms.is_none()
            && self.stop_reason.is_none()
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct TextBlock {
    pub text: String,
    pub full: Option<ContentRef>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct ThinkingBlock {
    pub text: String,
    pub summary: Option<String>,
    pub redacted: bool,
    pub duration_ms: Option<i64>,
    pub full: Option<ContentRef>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct ToolCallBlock {
    pub id: String,
    pub raw_name: String,
    pub kind: String,
    pub title: String,
    pub detail: Option<String>,
    pub server: Option<String>,
    pub input_preview: String,
    pub input_total_len: usize,
    pub input_full: Option<ContentRef>,
    pub diff: Option<CallDiff>,
    pub by_user: bool,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct ToolResultBlock {
    pub call_id: String,
    pub status: String,
    pub preview: String,
    pub total_len: usize,
    pub line_count: usize,
    pub truncated: bool,
    pub full: Option<ContentRef>,
    pub exit_code: Option<i64>,
    pub duration_ms: Option<i64>,
    pub images: Vec<ImageRef>,
    pub saved_path: Option<String>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct EventBlock {
    pub kind: String,
    pub text: Option<String>,
    pub url: Option<String>,
    pub full: Option<ContentRef>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct StepBlock {
    pub phase: String, // "start" | "finish"
    pub tokens: Option<i64>,
    pub cost_usd: Option<f64>,
    pub reason: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum Block {
    Text(TextBlock),
    Thinking(ThinkingBlock),
    ToolCall(ToolCallBlock),
    ToolResult(ToolResultBlock),
    Image { image: ImageRef },
    Event(EventBlock),
    Step(StepBlock),
}

impl Block {
    pub fn has_nonempty_text(&self) -> bool {
        matches!(self, Block::Text(tb) if !tb.text.trim().is_empty())
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct Message {
    pub role: String, // "user" | "assistant" | "tool" | "system"
    pub ts: Option<i64>,
    pub id: Option<String>,
    pub turn_id: Option<String>,
    pub injected: bool,
    pub blocks: Vec<Block>,
    pub meta: Option<MessageMeta>,
}

impl Message {
    pub fn is_empty(&self) -> bool {
        self.blocks.is_empty()
    }
}

// ---------------------------------------------------------------------------
// Steps & Turns
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct StepCost {
    pub tokens: Option<i64>,
    pub cost_usd: Option<f64>,
    pub reason: Option<String>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct ToolStep {
    pub id: String,
    pub message_index: usize,
    pub call: Option<ToolCallBlock>,
    pub result: Option<ToolResultBlock>,
    pub result_message_index: Option<usize>,
    pub status: String,
    pub cost: Option<StepCost>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct ThinkingStep {
    pub id: String,
    pub message_index: usize,
    pub block: ThinkingBlock,
    pub cost: Option<StepCost>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct NoteStep {
    pub id: String,
    pub message_index: usize,
    pub text: String,
    pub cost: Option<StepCost>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct ImageStep {
    pub id: String,
    pub message_index: usize,
    pub image: ImageRef,
    pub cost: Option<StepCost>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct EventStep {
    pub id: String,
    pub message_index: usize,
    pub block: EventBlock,
    pub body: Option<String>,
    pub cost: Option<StepCost>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct MergedStep {
    pub id: String,
    pub merge_kind: String, // "explored" | "mcp"
    pub children: Vec<ToolStep>,
    pub server: Option<String>,
    pub status: String,
    pub cost: Option<StepCost>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Step {
    Tool(ToolStep),
    Thinking(ThinkingStep),
    Note(NoteStep),
    Image(ImageStep),
    Event(EventStep),
    Merged(MergedStep),
}

impl Step {
    pub fn id(&self) -> &str {
        match self {
            Step::Tool(s) => &s.id,
            Step::Thinking(s) => &s.id,
            Step::Note(s) => &s.id,
            Step::Image(s) => &s.id,
            Step::Event(s) => &s.id,
            Step::Merged(s) => &s.id,
        }
    }

    pub fn set_cost(&mut self, cost: StepCost) {
        match self {
            Step::Tool(s) => s.cost = Some(cost),
            Step::Thinking(s) => s.cost = Some(cost),
            Step::Note(s) => s.cost = Some(cost),
            Step::Image(s) => s.cost = Some(cost),
            Step::Event(s) => s.cost = Some(cost),
            Step::Merged(s) => s.cost = Some(cost),
        }
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct TurnEvent {
    pub id: String,
    pub message_index: usize,
    pub block: EventBlock,
    pub body: Option<String>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct TurnQuestion {
    pub message_index: usize,
    pub text: String,
    pub images: Vec<ImageRef>,
    pub ts: Option<i64>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct TurnFinal {
    pub message_index: usize,
    pub text: String,
    pub images: Vec<ImageRef>,
    pub ts: Option<i64>,
    pub model: Option<String>,
    pub cost: Option<StepCost>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct Turn {
    pub key: String,
    pub index: usize,
    pub first_message_index: usize,
    pub last_message_index: usize,
    pub question: Option<TurnQuestion>,
    pub leading_events: Vec<TurnEvent>,
    pub steps: Vec<Step>,
    pub final_reply: Option<TurnFinal>,
    pub trailing_events: Vec<TurnEvent>,
    pub injected: Vec<usize>,
    pub step_costs: Vec<StepCost>,
    pub aborted: bool,
    pub ts: Option<i64>,
    pub end_ts: Option<i64>,
    pub summary: Option<TurnSummary>,
}

pub fn is_failure_step(step: &Step) -> bool {
    match step {
        Step::Tool(s) => ts::is_failure_status(&s.status),
        Step::Merged(s) => ts::is_failure_status(&s.status),
        _ => false,
    }
}

pub fn is_change_step(step: &Step) -> bool {
    match step {
        Step::Tool(s) => s
            .call
            .as_ref()
            .map(|c| {
                matches!(c.kind.as_str(), ts::KIND_EDIT | ts::KIND_WRITE) || c.diff.is_some()
            })
            .unwrap_or(false),
        _ => false,
    }
}

pub fn is_question_message(m: &Message) -> bool {
    if m.role != "user" || m.injected {
        return false;
    }
    m.blocks.iter().any(|b| match b {
        Block::Image { .. } => true,
        Block::Text(tb) => !tb.text.trim().is_empty(),
        _ => false,
    })
}

pub fn starts_turn(m: &Message) -> bool {
    if m.role != "user" || m.injected {
        return false;
    }
    m.blocks.iter().any(|b| match b {
        Block::Text(tb) => !tb.text.trim().is_empty(),
        Block::Image { .. } => true,
        Block::Event(eb) => eb.kind == ts::EV_SLASH,
        _ => false,
    })
}

pub fn assign_turn_ids(messages: &mut [Message]) {
    let mut turn = 0usize;
    for m in messages {
        if starts_turn(m) {
            turn += 1;
        }
        if m.turn_id.is_none() {
            m.turn_id = Some(format!("t{turn}"));
        }
    }
}

pub fn message_text(m: &Message) -> String {
    m.blocks
        .iter()
        .filter_map(|b| match b {
            Block::Text(tb) => Some(tb.text.as_str()),
            _ => None,
        })
        .collect::<Vec<_>>()
        .join("\n\n")
}

fn join_nonempty_texts<'a, I>(texts: I) -> String
where
    I: IntoIterator<Item = &'a str>,
{
    texts
        .into_iter()
        .filter(|s| !s.trim().is_empty())
        .collect::<Vec<_>>()
        .join("\n\n")
}

// ---------------------------------------------------------------------------
// Step formatting, merging, and turn summarization
// ---------------------------------------------------------------------------

fn verb_for(call: &ToolCallBlock, style: &AgentStyle) -> String {
    let alias = match (style.id.as_str(), call.raw_name.as_str()) {
        ("claude", "Edit" | "MultiEdit") => Some("Update"),
        ("gemini", "google_web_search") => Some("GoogleSearch"),
        ("opencode", "glob") => Some("Glob"),
        ("opencode", "list") => Some("List"),
        ("opencode", "websearch") => Some("WebSearch"),
        _ => None,
    };
    if let Some(a) = alias {
        return a.to_string();
    }
    let Some(verb) = style.verbs.get(&call.kind) else {
        return call.raw_name.clone();
    };
    if verb.starts_with("verb.") {
        ts::verb_cn(verb).to_string()
    } else {
        verb.clone()
    }
}

fn codex_diff_title(call: &ToolCallBlock, verb: String, target: String) -> (String, String) {
    let Some(ref diff) = call.diff else {
        return (verb, target);
    };
    if diff.files.is_empty() {
        return (verb, target);
    }
    let ops: HashSet<&str> = diff.files.iter().map(|f| f.op.as_str()).collect();
    let only = if ops.len() == 1 {
        Some(diff.files[0].op.as_str())
    } else {
        None
    };
    let new_verb = match only {
        Some("add") => "Added",
        Some("delete") => "Deleted",
        _ => "Edited",
    };
    let new_target = if diff.files.len() > 1 {
        format!("{} files", diff.files.len())
    } else {
        target
    };
    (new_verb.to_string(), new_target)
}

fn opencode_icon(kind: &str, raw_name: &str) -> &'static str {
    if raw_name == "websearch" {
        return "◈";
    }
    match kind {
        ts::KIND_SHELL => "$",
        ts::KIND_READ | ts::KIND_ASK => "→",
        ts::KIND_SEARCH => "✱",
        ts::KIND_EDIT | ts::KIND_WRITE => "←",
        ts::KIND_WEB => "%",
        ts::KIND_AGENT => "│",
        _ => "⚙",
    }
}

pub fn format_step_title(
    step: &ToolStep,
    style: &AgentStyle,
    project_dir: Option<&str>,
) -> StepTitle {
    let Some(ref call) = step.call else {
        let v = ts::verb_cn("verb.output").to_string();
        return StepTitle {
            icon: String::new(),
            verb: v.clone(),
            target: String::new(),
            detail: None,
            text: v,
        };
    };
    let mut verb = verb_for(call, style);
    let is_path_kind = matches!(
        call.kind.as_str(),
        ts::KIND_READ | ts::KIND_SEARCH | ts::KIND_EDIT | ts::KIND_WRITE
    );
    let mut target = if is_path_kind {
        ts::shorten_path(&call.title, project_dir)
    } else {
        call.title.clone()
    };
    let mut detail = call.detail.clone();
    if call.kind == ts::KIND_READ {
        if let Some(ref d) = detail {
            if d.starts_with(':') {
                target.push_str(d);
                detail = None;
            }
        }
    }
    if call.kind == ts::KIND_MCP && style.title_format != "icon" {
        let det = detail.take().unwrap_or_default();
        if style.title_format == "call" {
            verb = call.title.clone();
            target = det;
        } else {
            target = format!("{}({det})", call.title);
        }
    }
    if style.id == "codex" && matches!(call.kind.as_str(), ts::KIND_EDIT | ts::KIND_WRITE) {
        let (v2, t2) = codex_diff_title(call, verb, target);
        verb = v2;
        target = t2;
    }
    if target == verb {
        target.clear();
    }
    let mut icon = String::new();
    let text = if style.title_format == "call" {
        if target.is_empty() {
            verb.clone()
        } else {
            format!("{verb}({target})")
        }
    } else if style.title_format == "icon" {
        icon = opencode_icon(&call.kind, &call.raw_name).to_string();
        [icon.as_str(), verb.as_str(), target.as_str()]
            .into_iter()
            .filter(|p| !p.is_empty())
            .collect::<Vec<_>>()
            .join(" ")
    } else if target.is_empty() {
        verb.clone()
    } else {
        format!("{verb} {target}")
    };
    StepTitle {
        icon,
        verb,
        target,
        detail,
        text,
    }
}

pub fn format_merged_title(step: &MergedStep) -> MergedTitle {
    let count = step.children.len();
    let reads = step
        .children
        .iter()
        .filter_map(|c| c.call.as_ref())
        .filter(|c| c.kind == ts::KIND_READ)
        .map(|c| c.title.as_str())
        .collect::<HashSet<_>>()
        .len();
    let searches = step
        .children
        .iter()
        .filter_map(|c| c.call.as_ref())
        .filter(|c| c.kind == ts::KIND_SEARCH)
        .count();
    let (verb, sub) = if step.merge_kind == "explored" {
        (
            "Explored".to_string(),
            format!("查看了 {reads} 个文件、搜索 {searches} 次"),
        )
    } else {
        let srv = step.server.as_deref().unwrap_or("");
        (
            format!("Called {srv} {count} times"),
            format!("调用 {srv} {count} 次"),
        )
    };
    MergedTitle {
        icon: String::new(),
        verb: verb.clone(),
        target: String::new(),
        detail: None,
        text: verb,
        count,
        reads,
        searches,
        subtitle: sub,
    }
}

pub fn format_tool_step_meta(step: &ToolStep, style: &AgentStyle) -> StepMeta {
    let mut meta = StepMeta {
        status: step.status.clone(),
        glyph: ts::status_glyph(&step.status, style).to_string(),
        tone: ts::status_tone(&step.status).to_string(),
        ..Default::default()
    };
    if let Some(ref res) = step.result {
        if let Some(ec) = res.exit_code {
            if style.show_exit_code == "always" || ec != 0 {
                meta.exit_code = Some(ec);
            }
        }
        meta.duration_ms = res.duration_ms;
    }
    let has_diff = if style.show_diff_counts {
        if let Some(ref d) = step.call.as_ref().and_then(|c| c.diff.as_ref()) {
            if d.added + d.removed > 0 {
                meta.diff = Some(StepDiffCounts {
                    added: d.added,
                    removed: d.removed,
                    files: d.files.len(),
                });
                true
            } else {
                false
            }
        } else {
            false
        }
    } else {
        false
    };
    if !has_diff {
        if let Some(ref res) = step.result {
            if res.line_count > 0 {
                meta.line_count = Some(res.line_count);
            }
        }
    }
    if style.show_step_cost {
        if let Some(ref c) = step.cost {
            meta.tokens = c.tokens;
            meta.cost_usd = c.cost_usd;
        }
    }
    meta
}

pub fn format_merged_step_meta(step: &MergedStep, style: &AgentStyle) -> StepMeta {
    let total_dur: i64 = step
        .children
        .iter()
        .filter_map(|c| c.result.as_ref().and_then(|r| r.duration_ms))
        .sum();
    StepMeta {
        status: step.status.clone(),
        glyph: ts::status_glyph(&step.status, style).to_string(),
        tone: ts::status_tone(&step.status).to_string(),
        duration_ms: if total_dur > 0 { Some(total_dur) } else { None },
        ..Default::default()
    }
}

static PR_NUM_RE: Lazy<Regex> = Lazy::new(|| Regex::new(r"#(\d+)").expect("valid regex"));
static PR_URL_NUM_RE: Lazy<Regex> = Lazy::new(|| Regex::new(r"/pull/(\d+)").expect("valid regex"));
static SUBAGENT_RE: Lazy<Regex> =
    Lazy::new(|| Regex::new(r"^([^:\s]{1,40}):\s*([\s\S]*)$").expect("valid regex"));

pub fn describe_event(block: &EventBlock, body: Option<&str>) -> EventDisplay {
    let text = block.text.as_deref().unwrap_or("").trim();
    let extra = body.unwrap_or("").trim();
    let join_two = |a: &str, b: &str| -> Option<String> {
        let parts: Vec<&str> = [a, b].into_iter().filter(|s| !s.is_empty()).collect();
        if parts.is_empty() {
            None
        } else {
            Some(parts.join("\n\n"))
        }
    };

    match block.kind.as_str() {
        ts::EV_ABORTED => EventDisplay {
            label: "已中断".into(),
            detail: None,
            tone: "muted".into(),
        },
        ts::EV_COMPACTION => EventDisplay {
            label: "上下文已压缩".into(),
            detail: join_two(text, extra),
            tone: "accent".into(),
        },
        ts::EV_MODEL_CHANGE => EventDisplay {
            label: format!("模型切换为 {text}"),
            detail: None,
            tone: "muted".into(),
        },
        ts::EV_THINKING_LEVEL => EventDisplay {
            label: format!("思考强度：{text}"),
            detail: None,
            tone: "muted".into(),
        },
        ts::EV_HOOK => EventDisplay {
            label: "Hook 执行出错".into(),
            detail: if text.is_empty() {
                None
            } else {
                Some(text.to_string())
            },
            tone: "danger".into(),
        },
        ts::EV_PR_LINK => {
            let num = PR_NUM_RE
                .captures(block.text.as_deref().unwrap_or(""))
                .or_else(|| PR_URL_NUM_RE.captures(block.url.as_deref().unwrap_or("")))
                .and_then(|c| c.get(1).map(|m| m.as_str().to_string()));
            let label = match num {
                Some(n) => format!("已关联 PR #{n}"),
                None => "已关联 PR".to_string(),
            };
            EventDisplay {
                label,
                detail: None,
                tone: "muted".into(),
            }
        }
        ts::EV_SLASH => EventDisplay {
            label: format!("运行了 {text}"),
            detail: if extra.is_empty() {
                None
            } else {
                Some(extra.to_string())
            },
            tone: "muted".into(),
        },
        ts::EV_SUB_AGENT => {
            let (name, rest) = match SUBAGENT_RE.captures(text) {
                Some(c) => (
                    c.get(1).map(|m| m.as_str()).unwrap_or(text),
                    c.get(2).map(|m| m.as_str()).unwrap_or(""),
                ),
                None => (text, ""),
            };
            EventDisplay {
                label: format!("子代理 {name}"),
                detail: join_two(rest, extra),
                tone: "muted".into(),
            }
        }
        ts::EV_ERROR => EventDisplay {
            label: text.to_string(),
            detail: if extra.is_empty() {
                None
            } else {
                Some(extra.to_string())
            },
            tone: "danger".into(),
        },
        _ => EventDisplay {
            label: text.to_string(),
            detail: if extra.is_empty() {
                None
            } else {
                Some(extra.to_string())
            },
            tone: "muted".into(),
        },
    }
}

fn merge_key_of(step: &Step, style: &AgentStyle) -> String {
    let Step::Tool(ts_step) = step else {
        return String::new();
    };
    if ts_step.status != ts::ST_SUCCESS {
        return String::new();
    }
    let Some(ref call) = ts_step.call else {
        return String::new();
    };
    if style.merge_read_search_runs
        && matches!(call.kind.as_str(), ts::KIND_READ | ts::KIND_SEARCH)
    {
        return "explored".to_string();
    }
    if style.merge_mcp_same_server_runs && call.kind == ts::KIND_MCP {
        if let Some(ref srv) = call.server.as_ref().filter(|s| !s.is_empty()) {
            return format!("mcp:{srv}");
        }
    }
    String::new()
}

pub fn merge_steps(steps: Vec<Step>, style: &AgentStyle) -> Vec<Step> {
    let mut merged: Vec<Step> = Vec::new();
    let mut run: Vec<ToolStep> = Vec::new();
    let mut run_key = String::new();

    let flush = |run: &mut Vec<ToolStep>, run_key: &mut String, merged: &mut Vec<Step>| {
        if run.len() >= 2 {
            let children = std::mem::take(run);
            let id = format!("{}+merged", children[0].id);
            let merge_kind = if *run_key == "explored" {
                "explored".to_string()
            } else {
                "mcp".to_string()
            };
            let server = if *run_key == "explored" {
                None
            } else {
                children[0].call.as_ref().and_then(|c| c.server.clone())
            };
            merged.push(Step::Merged(MergedStep {
                id,
                merge_kind,
                children,
                server,
                status: ts::ST_SUCCESS.to_string(),
                cost: None,
            }));
        } else {
            for ts_step in run.drain(..) {
                merged.push(Step::Tool(ts_step));
            }
        }
        run_key.clear();
    };

    for step in steps {
        let key = merge_key_of(&step, style);
        if !key.is_empty() && key == run_key {
            if let Step::Tool(ts_step) = step {
                run.push(ts_step);
            }
            continue;
        }
        flush(&mut run, &mut run_key, &mut merged);
        if !key.is_empty() {
            if let Step::Tool(ts_step) = step {
                run.push(ts_step);
                run_key = key;
            }
        } else {
            merged.push(step);
        }
    }
    flush(&mut run, &mut run_key, &mut merged);
    merged
}

pub fn tool_steps_of(turn: &Turn) -> Vec<&ToolStep> {
    let mut out = Vec::new();
    for s in &turn.steps {
        match s {
            Step::Merged(ms) => out.extend(ms.children.iter()),
            Step::Tool(ts_step) => out.push(ts_step),
            _ => {}
        }
    }
    out
}

pub fn summarize_turn(turn: &Turn) -> TurnSummary {
    let tools = tool_steps_of(turn);
    let mut kind_counts: BTreeMap<String, usize> = BTreeMap::new();
    let mut files: HashSet<String> = HashSet::new();

    for s in &tools {
        let kind = s
            .call
            .as_ref()
            .map(|c| c.kind.as_str())
            .unwrap_or(ts::KIND_OTHER);
        *kind_counts.entry(kind.to_string()).or_insert(0) += 1;
        let Some(ref call) = s.call else {
            continue;
        };
        if ts::is_failure_status(&s.status) {
            continue;
        }
        if let Some(ref d) = call.diff {
            for f in &d.files {
                files.insert(f.path.clone());
            }
        } else if matches!(kind, ts::KIND_EDIT | ts::KIND_WRITE) {
            files.insert(call.title.clone());
        }
    }

    let start = turn
        .question
        .as_ref()
        .and_then(|q| q.ts)
        .or(turn.ts);
    let span = match (start, turn.end_ts) {
        (Some(s), Some(e)) => e - s,
        _ => 0,
    };
    let step_dur: i64 = tools
        .iter()
        .filter_map(|s| s.result.as_ref().and_then(|r| r.duration_ms))
        .sum();
    let duration_ms = if span > 0 {
        Some(span)
    } else if step_dur > 0 {
        Some(step_dur)
    } else {
        None
    };

    let tok_vals: Vec<i64> = turn.step_costs.iter().filter_map(|c| c.tokens).collect();
    let tokens = if tok_vals.is_empty() {
        None
    } else {
        Some(tok_vals.into_iter().sum())
    };
    let cost_vals: Vec<f64> = turn.step_costs.iter().filter_map(|c| c.cost_usd).collect();
    let cost_usd = if cost_vals.is_empty() {
        None
    } else {
        Some(cost_vals.into_iter().sum())
    };

    TurnSummary {
        step_count: tools.len(),
        command_count: kind_counts.get(ts::KIND_SHELL).copied().unwrap_or(0),
        files_changed: files.len(),
        error_count: tools
            .iter()
            .filter(|s| ts::is_failure_status(&s.status))
            .count(),
        thinking_count: turn
            .steps
            .iter()
            .filter(|s| matches!(s, Step::Thinking(_)))
            .count(),
        duration_ms,
        kind_counts,
        tokens,
        cost_usd,
    }
}

// ---------------------------------------------------------------------------
// build_turns
// ---------------------------------------------------------------------------

fn group_messages(messages: &[Message]) -> Vec<(String, usize, usize)> {
    let mut groups: Vec<(String, usize, usize)> = Vec::new();
    let mut seen: HashMap<String, usize> = HashMap::new();
    let mut auto_turn = 0usize;
    let mut last_id: Option<String> = None;

    for (index, m) in messages.iter().enumerate() {
        let tid = match m.turn_id.as_deref().filter(|s| !s.is_empty()) {
            Some(t) => t.to_string(),
            None => {
                if is_question_message(m) {
                    auto_turn += 1;
                }
                format!("auto-{auto_turn}")
            }
        };
        if let Some(last_grp) = groups.last_mut() {
            if last_id.as_deref() == Some(tid.as_str()) {
                last_grp.2 = index;
                continue;
            }
        }
        last_id = Some(tid.clone());
        let times = seen.get(&tid).copied().unwrap_or(0);
        seen.insert(tid.clone(), times + 1);
        let key = if times == 0 {
            tid
        } else {
            format!("{tid}#{times}")
        };
        groups.push((key, index, index));
    }
    groups
}

fn locate_final(messages: &[Message], start: usize, end: usize) -> Option<(usize, usize)> {
    let mut last_call: Option<(usize, usize)> = None;
    for (i, m) in messages.iter().enumerate().take(end + 1).skip(start) {
        if m.injected {
            continue;
        }
        for (j, b) in m.blocks.iter().enumerate() {
            if matches!(b, Block::ToolCall(_)) {
                last_call = Some((i, j));
            }
        }
    }
    for i in (start..=end).rev() {
        let m = &messages[i];
        if m.role != "assistant" || m.injected {
            continue;
        }
        if let Some((lc_i, _)) = last_call {
            if i < lc_i {
                return None;
            }
        }
        let frm = match last_call {
            Some((lc_i, lc_j)) if i == lc_i => lc_j + 1,
            _ => 0,
        };
        if m.blocks.get(frm..).into_iter().flatten().any(|b| b.has_nonempty_text()) {
            return Some((i, frm));
        }
    }
    None
}

fn build_single_turn(
    messages: &[Message],
    key: String,
    start: usize,
    end: usize,
    turn_index: usize,
    style: &AgentStyle,
) -> Turn {
    let question_index = (start..=end).find(|&i| is_question_message(&messages[i]));
    let final_at = locate_final(messages, start, end);

    let mut turn = Turn {
        key: key.clone(),
        index: turn_index,
        first_message_index: start,
        last_message_index: end,
        ..Default::default()
    };

    let mut steps: Vec<Step> = Vec::new();
    let mut call_step_indices: HashMap<String, usize> = HashMap::new();
    let mut later_calls: HashSet<String> = HashSet::new();
    for m in messages.iter().take(end + 1).skip(start) {
        if m.injected {
            continue;
        }
        for b in &m.blocks {
            if let Block::ToolCall(tc) = b {
                if !tc.id.is_empty() {
                    later_calls.insert(tc.id.clone());
                }
            }
        }
    }

    let mut early_results: HashMap<String, (ToolResultBlock, usize)> = HashMap::new();
    let mut final_cost: Option<StepCost> = None;
    let mut segment_start = 0usize;
    let mut final_images: Vec<ImageRef> = Vec::new();
    let mut final_texts: Vec<String> = Vec::new();

    for (i, m) in messages.iter().enumerate().take(end + 1).skip(start) {
        if let Some(ts_val) = m.ts {
            if turn.ts.is_none() {
                turn.ts = Some(ts_val);
            }
            turn.end_ts = Some(ts_val);
        }
        if m.injected {
            turn.injected.push(i);
            continue;
        }
        let mut last_event_step_idx: Option<usize> = None;
        for (j, b) in m.blocks.iter().enumerate() {
            let sid = format!("{key}:{i}:{j}");
            let in_final = final_at
                .map(|(fi, fj)| i == fi && j >= fj)
                .unwrap_or(false);
            match b {
                Block::Text(tb) => {
                    if in_final {
                        final_texts.push(tb.text.clone());
                        continue;
                    }
                    if question_index == Some(i) || tb.text.trim().is_empty() {
                        continue;
                    }
                    if m.role == "system" {
                        if let Some(ev_idx) = last_event_step_idx {
                            if let Some(Step::Event(es)) = steps.get_mut(ev_idx) {
                                es.body = Some(tb.text.clone());
                                continue;
                            }
                        }
                    }
                    steps.push(Step::Note(NoteStep {
                        id: sid,
                        message_index: i,
                        text: tb.text.clone(),
                        cost: None,
                    }));
                }
                Block::Image { image } => {
                    if question_index == Some(i) {
                        continue;
                    }
                    if in_final {
                        final_images.push(image.clone());
                        continue;
                    }
                    steps.push(Step::Image(ImageStep {
                        id: sid,
                        message_index: i,
                        image: image.clone(),
                        cost: None,
                    }));
                }
                Block::Thinking(thk) => {
                    if thk.text.is_empty() && thk.summary.is_none() && !thk.redacted {
                        continue;
                    }
                    steps.push(Step::Thinking(ThinkingStep {
                        id: sid,
                        message_index: i,
                        block: thk.clone(),
                        cost: None,
                    }));
                }
                Block::ToolCall(tc) => {
                    let mut status = if tc.id.starts_with(ts::LEGACY_CALL_PREFIX) {
                        ts::ST_UNKNOWN.to_string()
                    } else {
                        ts::ST_PENDING.to_string()
                    };
                    let mut res_opt = None;
                    let mut res_mi = None;
                    let will_register =
                        !tc.id.is_empty() && !call_step_indices.contains_key(&tc.id);
                    if will_register {
                        if let Some((er, emi)) = early_results.remove(&tc.id) {
                            status = er.status.clone();
                            res_opt = Some(er);
                            res_mi = Some(emi);
                        }
                    }
                    let idx_now = steps.len();
                    if will_register {
                        call_step_indices.insert(tc.id.clone(), idx_now);
                    }
                    steps.push(Step::Tool(ToolStep {
                        id: sid,
                        message_index: i,
                        call: Some(tc.clone()),
                        result: res_opt,
                        result_message_index: res_mi,
                        status,
                        cost: None,
                    }));
                }
                Block::ToolResult(tr_blk) => {
                    if !tr_blk.call_id.is_empty() {
                        if let Some(&owner_idx) = call_step_indices.get(&tr_blk.call_id) {
                            if let Some(Step::Tool(owner)) = steps.get_mut(owner_idx) {
                                if owner.result.is_none() {
                                    owner.status = tr_blk.status.clone();
                                    owner.result = Some(tr_blk.clone());
                                    owner.result_message_index = Some(i);
                                    continue;
                                }
                            }
                        } else if later_calls.contains(&tr_blk.call_id)
                            && !early_results.contains_key(&tr_blk.call_id)
                        {
                            early_results.insert(tr_blk.call_id.clone(), (tr_blk.clone(), i));
                            continue;
                        }
                    }
                    steps.push(Step::Tool(ToolStep {
                        id: sid,
                        message_index: i,
                        call: None,
                        result: Some(tr_blk.clone()),
                        result_message_index: Some(i),
                        status: tr_blk.status.clone(),
                        cost: None,
                    }));
                }
                Block::Event(eb) => {
                    if eb.kind == ts::EV_ABORTED {
                        turn.aborted = true;
                    }
                    let before_question = match question_index {
                        Some(qi) => i <= qi,
                        None => !steps.iter().any(|s| !matches!(s, Step::Event(_))),
                    };
                    if before_question {
                        turn.leading_events.push(TurnEvent {
                            id: sid,
                            message_index: i,
                            block: eb.clone(),
                            body: None,
                        });
                        continue;
                    }
                    let ev_idx = steps.len();
                    steps.push(Step::Event(EventStep {
                        id: sid,
                        message_index: i,
                        block: eb.clone(),
                        body: None,
                        cost: None,
                    }));
                    last_event_step_idx = Some(ev_idx);
                }
                Block::Step(sb) => {
                    if sb.phase == "start" {
                        segment_start = steps.len();
                        continue;
                    }
                    let cost = StepCost {
                        tokens: sb.tokens,
                        cost_usd: sb.cost_usd,
                        reason: sb.reason.clone(),
                    };
                    turn.step_costs.push(cost.clone());
                    if steps.len() > segment_start {
                        if let Some(last_step) = steps.last_mut() {
                            last_step.set_cost(cost);
                        }
                    } else {
                        final_cost = Some(cost);
                    }
                    segment_start = steps.len();
                }
            }
        }
    }

    // Trailing events after the last non-event step move to `trailing_events`
    let trailing_start = steps
        .iter()
        .rposition(|s| !matches!(s, Step::Event(_)))
        .map(|idx| idx + 1)
        .unwrap_or(0);
    for s in steps.drain(trailing_start..) {
        if let Step::Event(es) = s {
            turn.trailing_events.push(TurnEvent {
                id: es.id,
                message_index: es.message_index,
                block: es.block,
                body: es.body,
            });
        }
    }

    if let Some(qi) = question_index {
        let qm = &messages[qi];
        let q_texts = qm.blocks.iter().filter_map(|b| match b {
            Block::Text(tb) => Some(tb.text.as_str()),
            _ => None,
        });
        let q_imgs = qm
            .blocks
            .iter()
            .filter_map(|b| match b {
                Block::Image { image } => Some(image.clone()),
                _ => None,
            })
            .collect();
        turn.question = Some(TurnQuestion {
            message_index: qi,
            text: join_nonempty_texts(q_texts),
            images: q_imgs,
            ts: qm.ts,
        });
    }

    if let Some((fi, _)) = final_at {
        let fm = &messages[fi];
        turn.final_reply = Some(TurnFinal {
            message_index: fi,
            text: join_nonempty_texts(final_texts.iter().map(String::as_str)),
            images: final_images,
            ts: fm.ts,
            model: fm.meta.as_ref().and_then(|mm| mm.model.clone()),
            cost: final_cost,
        });
    }

    turn.steps = merge_steps(steps, style);
    turn.summary = Some(summarize_turn(&turn));
    turn
}

pub fn build_turns(messages: &[Message], style_or_source: &str) -> Vec<Turn> {
    let style = ts::get_style(style_or_source);
    group_messages(messages)
        .into_iter()
        .enumerate()
        .map(|(idx, (key, s, e))| build_single_turn(messages, key, s, e, idx, &style))
        .collect()
}

// ---------------------------------------------------------------------------
// Outline index, search, and virtual row flattener
// ---------------------------------------------------------------------------

static WS_RE: Lazy<Regex> = Lazy::new(|| Regex::new(r"\s+").expect("valid ws regex"));
static FENCE_RE: Lazy<Regex> = Lazy::new(|| Regex::new(r"```[\s\S]*?```").expect("valid regex"));
static IMG_MD_RE: Lazy<Regex> =
    Lazy::new(|| Regex::new(r"!\[[^\]]*\]\([^)]*\)").expect("valid regex"));
static LINK_MD_RE: Lazy<Regex> =
    Lazy::new(|| Regex::new(r"\[([^\]]*)\]\([^)]*\)").expect("valid regex"));
static MD_MARK_RE: Lazy<Regex> = Lazy::new(|| Regex::new(r"[#>*`~|]+").expect("valid regex"));

fn preview_question_text(text: &str) -> String {
    let flat = WS_RE.replace_all(text, " ");
    let trimmed = flat.trim();
    if trimmed.chars().count() > QUESTION_PREVIEW_CHARS {
        let head: String = trimmed.chars().take(QUESTION_PREVIEW_CHARS).collect();
        format!("{head}…")
    } else {
        trimmed.to_string()
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct TurnIndexEntry {
    pub turn_id: String,
    pub turn_index: usize,
    pub first_message_index: usize,
    pub last_message_index: usize,
    pub question_preview: String,
    pub ts: Option<i64>,
    pub step_count: usize,
    pub error_count: usize,
    pub has_error: bool,
    pub has_final_reply: bool,
    pub aborted: bool,
}

pub fn build_turn_index(turns: &[Turn]) -> Vec<TurnIndexEntry> {
    let mut out = Vec::new();
    for turn in turns {
        let slash = turn
            .leading_events
            .iter()
            .find(|e| e.block.kind == ts::EV_SLASH);
        if turn.question.is_none() && slash.is_none() {
            continue;
        }
        let s = turn
            .summary
            .clone()
            .unwrap_or_else(|| summarize_turn(turn));
        let qtext = turn
            .question
            .as_ref()
            .map(|q| q.text.as_str())
            .filter(|t| !t.is_empty())
            .or_else(|| slash.and_then(|e| e.block.text.as_deref()))
            .unwrap_or("");
        let ts_val = turn
            .question
            .as_ref()
            .and_then(|q| q.ts)
            .or(turn.ts);
        out.push(TurnIndexEntry {
            turn_id: turn.key.clone(),
            turn_index: turn.index,
            first_message_index: turn.first_message_index,
            last_message_index: turn.last_message_index,
            question_preview: preview_question_text(qtext),
            ts: ts_val,
            step_count: s.step_count,
            error_count: s.error_count,
            has_error: s.error_count > 0 || turn.aborted,
            has_final_reply: turn.final_reply.is_some(),
            aborted: turn.aborted,
        });
    }
    out
}

pub fn snippet(text: &str, limit: usize) -> String {
    let s1 = FENCE_RE.replace_all(text, " ");
    let s2 = IMG_MD_RE.replace_all(&s1, " ");
    let s3 = LINK_MD_RE.replace_all(&s2, "$1");
    let s4 = MD_MARK_RE.replace_all(&s3, " ");
    let flat = WS_RE.replace_all(&s4, " ");
    flat.trim().chars().take(limit).collect()
}

pub fn count_matches(text: &str, query: &str) -> usize {
    let needle = query.trim().to_lowercase();
    if needle.is_empty() || text.is_empty() {
        return 0;
    }
    text.to_lowercase().matches(&needle).count()
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct SearchMatch {
    pub turn: usize,
    pub target: String, // "question" | "step" | "final" | "event"
    pub count: usize,
    pub target_id: Option<String>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct SearchHits {
    pub query: String,
    pub total: usize,
    pub matches: Vec<SearchMatch>,
    pub turn_keys: BTreeSet<String>,
    pub step_ids: BTreeSet<String>,
    pub question_keys: BTreeSet<String>,
    pub final_keys: BTreeSet<String>,
}

impl SearchHits {
    pub fn match_at(&self, mut n: usize) -> Option<&SearchMatch> {
        for m in &self.matches {
            if n < m.count {
                return Some(m);
            }
            n -= m.count;
        }
        None
    }
}

pub fn tool_step_search_text(step: &ToolStep) -> String {
    let mut parts: Vec<&str> = Vec::new();
    if let Some(ref c) = step.call {
        if !c.title.is_empty() {
            parts.push(&c.title);
        }
        if let Some(ref d) = c.detail.as_ref().filter(|s| !s.is_empty()) {
            parts.push(d);
        }
        if !c.input_preview.is_empty() {
            parts.push(&c.input_preview);
        }
    }
    if let Some(ref r) = step.result {
        if !r.preview.is_empty() {
            parts.push(&r.preview);
        }
    }
    parts.join("\n")
}

pub fn step_search_text(step: &Step) -> String {
    match step {
        Step::Tool(ts_step) => tool_step_search_text(ts_step),
        Step::Thinking(thk) => [
            thk.block.summary.as_deref().unwrap_or(""),
            thk.block.text.as_str(),
        ]
        .into_iter()
        .filter(|s| !s.is_empty())
        .collect::<Vec<_>>()
        .join("\n"),
        Step::Note(ns) => ns.text.clone(),
        Step::Event(es) => [
            es.block.text.as_deref().unwrap_or(""),
            es.body.as_deref().unwrap_or(""),
        ]
        .into_iter()
        .filter(|s| !s.is_empty())
        .collect::<Vec<_>>()
        .join("\n"),
        _ => String::new(),
    }
}

fn turn_event_text(e: &TurnEvent) -> String {
    [
        e.block.text.as_deref().unwrap_or(""),
        e.body.as_deref().unwrap_or(""),
    ]
    .into_iter()
    .filter(|s| !s.is_empty())
    .collect::<Vec<_>>()
    .join("\n")
}

pub fn find_search_hits(turns: &[Turn], query: &str) -> Option<SearchHits> {
    if query.trim().is_empty() {
        return None;
    }
    let mut hits = SearchHits {
        query: query.to_string(),
        ..Default::default()
    };

    for turn in turns {
        for e in &turn.leading_events {
            let c = count_matches(&turn_event_text(e), query);
            if c > 0 {
                hits.total += c;
                hits.matches.push(SearchMatch {
                    turn: turn.index,
                    target: "event".into(),
                    count: c,
                    target_id: Some(e.id.clone()),
                });
            }
        }
        if let Some(ref q) = turn.question {
            let qc = count_matches(&q.text, query);
            if qc > 0 {
                hits.question_keys.insert(turn.key.clone());
                hits.total += qc;
                hits.matches.push(SearchMatch {
                    turn: turn.index,
                    target: "question".into(),
                    count: qc,
                    target_id: None,
                });
            }
        }
        for s in &turn.steps {
            match s {
                Step::Merged(ms) => {
                    for ch in &ms.children {
                        let c = count_matches(&tool_step_search_text(ch), query);
                        if c > 0 {
                            hits.turn_keys.insert(turn.key.clone());
                            hits.step_ids.insert(ch.id.clone());
                            hits.step_ids.insert(ms.id.clone());
                            hits.total += c;
                            hits.matches.push(SearchMatch {
                                turn: turn.index,
                                target: "step".into(),
                                count: c,
                                target_id: Some(ch.id.clone()),
                            });
                        }
                    }
                }
                other => {
                    let c = count_matches(&step_search_text(other), query);
                    if c > 0 {
                        hits.turn_keys.insert(turn.key.clone());
                        hits.step_ids.insert(other.id().to_string());
                        hits.total += c;
                        hits.matches.push(SearchMatch {
                            turn: turn.index,
                            target: "step".into(),
                            count: c,
                            target_id: Some(other.id().to_string()),
                        });
                    }
                }
            }
        }
        if let Some(ref f) = turn.final_reply {
            let fc = count_matches(&f.text, query);
            if fc > 0 {
                hits.final_keys.insert(turn.key.clone());
                hits.total += fc;
                hits.matches.push(SearchMatch {
                    turn: turn.index,
                    target: "final".into(),
                    count: fc,
                    target_id: None,
                });
            }
        }
        for e in &turn.trailing_events {
            let c = count_matches(&turn_event_text(e), query);
            if c > 0 {
                hits.total += c;
                hits.matches.push(SearchMatch {
                    turn: turn.index,
                    target: "event".into(),
                    count: c,
                    target_id: Some(e.id.clone()),
                });
            }
        }
    }
    Some(hits)
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum TranscriptRow {
    Question {
        key: String,
        turn: usize,
        message_index: usize,
        force_expanded: bool,
    },
    Timeline {
        key: String,
        turn: usize,
        summary: TurnSummary,
        expanded: bool,
        hidden_failures: usize,
        no_final: bool,
        aborted: bool,
        text: String,
    },
    Step {
        key: String,
        turn: usize,
        step: Step,
        depth: usize,
        expanded: bool,
        preview_lines: usize,
        pinned: bool,
    },
    Final {
        key: String,
        turn: usize,
        message_index: usize,
        force_expanded: bool,
    },
    Event {
        key: String,
        turn: usize,
        event_id: String,
        message_index: usize,
        block: EventBlock,
        body: Option<String>,
    },
    Injected {
        key: String,
        turn: usize,
        message_index: usize,
    },
    TurnDivider {
        key: String,
        turn: usize,
    },
}

impl TranscriptRow {
    pub fn turn(&self) -> usize {
        match self {
            TranscriptRow::Question { turn, .. }
            | TranscriptRow::Timeline { turn, .. }
            | TranscriptRow::Step { turn, .. }
            | TranscriptRow::Final { turn, .. }
            | TranscriptRow::Event { turn, .. }
            | TranscriptRow::Injected { turn, .. }
            | TranscriptRow::TurnDivider { turn, .. } => *turn,
        }
    }

    pub fn is_divider(&self) -> bool {
        matches!(self, TranscriptRow::TurnDivider { .. })
    }
}

pub fn is_timeline_expanded(
    turn: &Turn,
    expand_all: bool,
    turn_overrides: Option<&HashMap<String, bool>>,
    search: Option<&SearchHits>,
) -> bool {
    if let Some(ov) = turn_overrides.and_then(|m| m.get(&turn.key)) {
        return *ov;
    }
    expand_all
        || turn.aborted
        || turn.final_reply.is_none()
        || search
            .map(|s| s.turn_keys.contains(&turn.key))
            .unwrap_or(false)
}

fn preview_tail_has_query(step: &Step, visible: usize, query: &str) -> bool {
    let Step::Tool(ts_step) = step else {
        return false;
    };
    let Some(ref res) = ts_step.result else {
        return false;
    };
    if res.preview.is_empty() || query.is_empty() {
        return false;
    }
    let lines = ts::split_lines_lf(&res.preview);
    if lines.len() <= visible {
        return false;
    }
    let tail = lines[visible..].join("\n");
    tail.to_lowercase().contains(&query.to_lowercase())
}

fn emit_step_rows(
    turn: &Turn,
    step: &Step,
    depth: usize,
    pinned: bool,
    step_overrides: Option<&HashMap<String, bool>>,
    search: Option<&SearchHits>,
    out: &mut Vec<TranscriptRow>,
) {
    let ov = step_overrides.and_then(|m| m.get(step.id())).copied();
    let failure = is_failure_step(step);
    let search_hit = search
        .map(|s| s.step_ids.contains(step.id()))
        .unwrap_or(false);
    let expanded = ov.unwrap_or((failure && !pinned) || search_hit);
    let base = if failure && ov.is_none() {
        FAILURE_PREVIEW_LINES
    } else {
        STEP_PREVIEW_LINES
    };
    let preview_lines = if search_hit
        && search
            .map(|s| preview_tail_has_query(step, base, &s.query))
            .unwrap_or(false)
    {
        BIG_PREVIEW_LINES
    } else {
        base
    };

    out.push(TranscriptRow::Step {
        key: format!("{}:step:{}", turn.key, step.id()),
        turn: turn.index,
        step: step.clone(),
        depth,
        expanded,
        preview_lines,
        pinned,
    });

    if let Step::Merged(ms) = step {
        if expanded {
            for ch in &ms.children {
                emit_step_rows(
                    turn,
                    &Step::Tool(ch.clone()),
                    1,
                    false,
                    step_overrides,
                    search,
                    out,
                );
            }
        }
    }
}

pub fn flatten_rows(
    turns: &[Turn],
    view: &str,
    expand_all: bool,
    turn_overrides: Option<&HashMap<String, bool>>,
    step_overrides: Option<&HashMap<String, bool>>,
    search: Option<&SearchHits>,
    show_injected: bool,
) -> Vec<TranscriptRow> {
    let mut rows: Vec<TranscriptRow> = Vec::new();

    for turn in turns {
        let mut own: Vec<TranscriptRow> = Vec::new();
        let make_q = |q: &TurnQuestion| TranscriptRow::Question {
            key: format!("{}:question", turn.key),
            turn: turn.index,
            message_index: q.message_index,
            force_expanded: search
                .map(|s| s.question_keys.contains(&turn.key))
                .unwrap_or(false),
        };
        let make_f = |f: &TurnFinal| TranscriptRow::Final {
            key: format!("{}:final", turn.key),
            turn: turn.index,
            message_index: f.message_index,
            force_expanded: search
                .map(|s| s.final_keys.contains(&turn.key))
                .unwrap_or(false),
        };

        if view == VIEW_CONVERSATION {
            if let Some(ref q) = turn.question {
                own.push(make_q(q));
            }
            if let Some(ref f) = turn.final_reply {
                own.push(make_f(f));
            }
        } else if view == VIEW_CHANGES {
            let changes: Vec<&Step> = turn.steps.iter().filter(|s| is_change_step(s)).collect();
            if !changes.is_empty() {
                if let Some(ref q) = turn.question {
                    own.push(make_q(q));
                }
                for s in changes {
                    emit_step_rows(turn, s, 0, false, step_overrides, search, &mut own);
                }
            }
        } else {
            for e in &turn.leading_events {
                own.push(TranscriptRow::Event {
                    key: format!("{}:event:{}", turn.key, e.id),
                    turn: turn.index,
                    event_id: e.id.clone(),
                    message_index: e.message_index,
                    block: e.block.clone(),
                    body: e.body.clone(),
                });
            }
            if show_injected {
                for &mi in &turn.injected {
                    own.push(TranscriptRow::Injected {
                        key: format!("{}:injected:{mi}", turn.key),
                        turn: turn.index,
                        message_index: mi,
                    });
                }
            }
            if let Some(ref q) = turn.question {
                own.push(make_q(q));
            }

            if !turn.steps.is_empty() {
                if turn.steps.len() == 1 && !is_failure_step(&turn.steps[0]) {
                    emit_step_rows(
                        turn,
                        &turn.steps[0],
                        0,
                        false,
                        step_overrides,
                        search,
                        &mut own,
                    );
                } else {
                    let expanded = is_timeline_expanded(turn, expand_all, turn_overrides, search);
                    let failures: Vec<&Step> =
                        turn.steps.iter().filter(|s| is_failure_step(s)).collect();
                    let pinned_len = if expanded {
                        0
                    } else {
                        failures.len().min(MAX_PINNED_FAILURES)
                    };
                    let hidden_failures = if expanded {
                        0
                    } else {
                        failures.len().saturating_sub(pinned_len)
                    };
                    let summary = turn
                        .summary
                        .clone()
                        .unwrap_or_else(|| summarize_turn(turn));
                    let no_final = turn.final_reply.is_none();
                    let text = ts::format_turn_summary(
                        &summary,
                        hidden_failures,
                        no_final,
                        turn.aborted,
                        None,
                    );
                    own.push(TranscriptRow::Timeline {
                        key: format!("{}:timeline", turn.key),
                        turn: turn.index,
                        summary,
                        expanded,
                        hidden_failures,
                        no_final,
                        aborted: turn.aborted,
                        text,
                    });
                    if expanded {
                        for s in &turn.steps {
                            emit_step_rows(turn, s, 0, false, step_overrides, search, &mut own);
                        }
                    } else {
                        for s in failures.into_iter().take(MAX_PINNED_FAILURES) {
                            emit_step_rows(turn, s, 0, true, step_overrides, search, &mut own);
                        }
                    }
                }
            }

            if let Some(ref f) = turn.final_reply {
                own.push(make_f(f));
            }
            for e in &turn.trailing_events {
                own.push(TranscriptRow::Event {
                    key: format!("{}:event:{}", turn.key, e.id),
                    turn: turn.index,
                    event_id: e.id.clone(),
                    message_index: e.message_index,
                    block: e.block.clone(),
                    body: e.body.clone(),
                });
            }
        }

        if own.is_empty() {
            continue;
        }
        if !rows.is_empty() {
            rows.push(TranscriptRow::TurnDivider {
                key: format!("{}:divider", turn.key),
                turn: turn.index,
            });
        }
        rows.extend(own);
    }

    rows
}

pub fn find_turn_row_index(rows: &[TranscriptRow], turns: &[Turn], turn_key: &str) -> Option<usize> {
    let turn = turns.iter().find(|t| t.key == turn_key)?;
    rows.iter()
        .position(|r| r.turn() == turn.index && !r.is_divider())
}

pub fn find_match_row_index(rows: &[TranscriptRow], m: &SearchMatch) -> Option<usize> {
    for (i, r) in rows.iter().enumerate() {
        if r.turn() != m.turn {
            continue;
        }
        match (m.target.as_str(), r) {
            ("question", TranscriptRow::Question { .. }) => return Some(i),
            ("final", TranscriptRow::Final { .. }) => return Some(i),
            ("step", TranscriptRow::Step { step, .. })
                if Some(step.id()) == m.target_id.as_deref() =>
            {
                return Some(i);
            }
            ("event", TranscriptRow::Event { event_id, .. })
                if Some(event_id.as_str()) == m.target_id.as_deref() =>
            {
                return Some(i);
            }
            ("event", TranscriptRow::Step { step, .. })
                if Some(step.id()) == m.target_id.as_deref() =>
            {
                return Some(i);
            }
            _ => {}
        }
    }
    rows.iter()
        .position(|r| r.turn() == m.turn && !r.is_divider())
}

// ---------------------------------------------------------------------------
// Diff parser & input diff reconstructor
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct DiffLine {
    #[serde(rename = "type")]
    pub line_type: String, // "file" | "gap" | "add" | "del" | "context"
    pub text: String,
    pub path: String,
    pub old_no: Option<i64>,
    pub new_no: Option<i64>,
}

static HUNK_RE: Lazy<Regex> =
    Lazy::new(|| Regex::new(r"^@@ -(\d+)(?:,\d+)? \+(\d+)(?:,\d+)? @@").expect("valid hunk regex"));
static PATCH_FILE_RE: Lazy<Regex> =
    Lazy::new(|| Regex::new(r"^\*\*\* (?:Add|Update|Delete) File: (.+)$").expect("valid regex"));

pub fn parse_diff(text: &str) -> Vec<DiffLine> {
    let mut lines: Vec<DiffLine> = Vec::new();
    let mut old_no: Option<i64> = None;
    let mut new_no: Option<i64> = None;
    let mut hunks = 0usize;
    let normalized = text.replace("\r\n", "\n");
    let all_lines: Vec<&str> = normalized.split('\n').collect();

    let push_file = |lines: &mut Vec<DiffLine>, hunks: &mut usize, path: &str| {
        if let Some(last) = lines.last() {
            if last.line_type == "file" && last.path == path {
                return;
            }
        }
        lines.push(DiffLine {
            line_type: "file".into(),
            path: path.to_string(),
            ..Default::default()
        });
        *hunks = 0;
    };

    for (index, &raw) in all_lines.iter().enumerate() {
        let nxt = all_lines.get(index + 1).copied().unwrap_or("");
        let prv = if index > 0 { all_lines[index - 1] } else { "" };
        let file_old = raw.starts_with("--- ") && nxt.starts_with("+++ ");
        let file_new = raw.starts_with("+++ ") && prv.starts_with("--- ");

        if raw.starts_with("diff --git ") {
            hunks = 0;
            continue;
        }
        if (raw.starts_with("index ") && hunks == 0)
            || file_old
            || raw.starts_with("*** Begin Patch")
            || raw.starts_with("*** End Patch")
            || raw.starts_with("\\ No newline")
        {
            continue;
        }
        if file_new {
            let mut p = &raw[4..];
            if let Some(rest) = p.strip_prefix("b/") {
                p = rest;
            }
            let p = p.trim();
            if !p.is_empty() && p != "/dev/null" {
                push_file(&mut lines, &mut hunks, p);
            }
            continue;
        }
        if let Some(cap) = PATCH_FILE_RE.captures(raw) {
            if let Some(m) = cap.get(1) {
                push_file(&mut lines, &mut hunks, m.as_str().trim());
                old_no = None;
                new_no = None;
            }
            continue;
        }
        if let Some(moved) = raw.strip_prefix("*** Move to: ") {
            push_file(&mut lines, &mut hunks, moved.trim());
            continue;
        }
        if raw.starts_with("@@") {
            if hunks > 0 {
                lines.push(DiffLine {
                    line_type: "gap".into(),
                    ..Default::default()
                });
            }
            hunks += 1;
            if let Some(cap) = HUNK_RE.captures(raw) {
                old_no = cap.get(1).and_then(|m| m.as_str().parse::<i64>().ok());
                new_no = cap.get(2).and_then(|m| m.as_str().parse::<i64>().ok());
            } else {
                old_no = None;
                new_no = None;
            }
            continue;
        }
        if let Some(added_txt) = raw.strip_prefix('+') {
            lines.push(DiffLine {
                line_type: "add".into(),
                text: added_txt.to_string(),
                new_no,
                ..Default::default()
            });
            if let Some(ref mut n) = new_no {
                *n += 1;
            }
            continue;
        }
        if let Some(del_txt) = raw.strip_prefix('-') {
            lines.push(DiffLine {
                line_type: "del".into(),
                text: del_txt.to_string(),
                old_no,
                ..Default::default()
            });
            if let Some(ref mut o) = old_no {
                *o += 1;
            }
            continue;
        }
        if raw.is_empty() && lines.is_empty() {
            continue;
        }
        let ctx_txt = raw.strip_prefix(' ').unwrap_or(raw);
        lines.push(DiffLine {
            line_type: "context".into(),
            text: ctx_txt.to_string(),
            old_no,
            new_no,
            ..Default::default()
        });
        if let Some(ref mut o) = old_no {
            *o += 1;
        }
        if let Some(ref mut n) = new_no {
            *n += 1;
        }
    }

    while lines
        .last()
        .map(|l| l.line_type == "context" && l.text.is_empty())
        .unwrap_or(false)
    {
        lines.pop();
    }
    lines
}

pub fn build_input_diff(call: &ToolCallBlock, load_full: bool) -> Option<String> {
    if !matches!(call.kind.as_str(), ts::KIND_EDIT | ts::KIND_WRITE) {
        return None;
    }
    let inp: Value = if call.input_preview.chars().count() >= call.input_total_len {
        serde_json::from_str(&call.input_preview).ok()?
    } else if load_full {
        let raw = read_content(call.input_full.as_ref(), FULL_TEXT_CAP)?;
        serde_json::from_str(&raw).ok()?
    } else {
        return None;
    };
    if !inp.is_object() {
        return None;
    }

    let mut pairs: Vec<(&str, &str)> = Vec::new();
    let single_slice = std::slice::from_ref(&inp);
    let edits_slice: &[Value] = inp
        .get("edits")
        .and_then(|v| v.as_array())
        .map(Vec::as_slice)
        .unwrap_or(single_slice);

    for e in edits_slice {
        if !e.is_object() {
            continue;
        }
        let o = ts::str_allow_empty(Some(e), &["old_string", "oldString", "oldText", "old_str"]);
        let n = ts::str_allow_empty(Some(e), &["new_string", "newString", "newText", "new_str"]);
        if o.is_some() || n.is_some() {
            pairs.push((o.unwrap_or(""), n.unwrap_or("")));
        }
    }

    if pairs.is_empty() {
        let content = ts::str_allow_empty(Some(&inp), &["content", "file_text", "text"])?;
        pairs.push(("", content));
    }

    let mut chunks = Vec::new();
    for (o, n) in pairs {
        let mut body = Vec::new();
        for ln in ts::split_lines_lf(o) {
            body.push(format!("-{ln}"));
        }
        for ln in ts::split_lines_lf(n) {
            body.push(format!("+{ln}"));
        }
        chunks.push(format!("@@\n{}", body.join("\n")));
    }
    Some(chunks.join("\n"))
}

pub fn extract_diff_new_code(lines: &[DiffLine]) -> String {
    if !lines.iter().any(|l| l.line_type == "add") {
        return String::new();
    }
    lines
        .iter()
        .filter(|l| matches!(l.line_type.as_str(), "add" | "context"))
        .map(|l| l.text.as_str())
        .collect::<Vec<_>>()
        .join("\n")
}

// ---------------------------------------------------------------------------
// Lazy full-text loader (`read_content`)
// ---------------------------------------------------------------------------

fn pointer_get<'a>(obj: &'a Value, pointer: &str) -> Option<&'a Value> {
    if pointer.is_empty() {
        return Some(obj);
    }
    let mut cur = obj;
    for raw_tok in pointer.trim_start_matches('/').split('/') {
        let tok = raw_tok.replace("~1", "/").replace("~0", "~");
        match cur {
            Value::Array(arr) => {
                let idx = tok.parse::<usize>().ok()?;
                cur = arr.get(idx)?;
            }
            Value::Object(map) => {
                cur = map.get(&tok)?;
            }
            _ => return None,
        }
    }
    Some(cur)
}

fn value_to_text(v: &Value) -> Option<String> {
    match v {
        Value::Null => None,
        Value::String(s) => Some(s.clone()),
        Value::Array(arr) => {
            let mut parts = Vec::new();
            for it in arr {
                if let Some(s) = it.as_str() {
                    parts.push(s.to_string());
                } else if let Some(s) = it.get("text").and_then(|x| x.as_str()) {
                    parts.push(s.to_string());
                }
            }
            if !parts.is_empty() {
                Some(parts.join("\n"))
            } else {
                serde_json::to_string_pretty(v).ok()
            }
        }
        other => serde_json::to_string_pretty(other).ok(),
    }
}

pub fn read_content(content_ref: Option<&ContentRef>, limit: usize) -> Option<String> {
    let r = content_ref?;
    let mut txt = match r.kind.as_str() {
        "file" => {
            let f = File::open(&r.path).ok()?;
            let mut buf = Vec::new();
            f.take(limit as u64).read_to_end(&mut buf).ok()?;
            Some(String::from_utf8_lossy(&buf).into_owned())
        }
        "jsonl" => {
            let mut f = File::open(&r.path).ok()?;
            f.seek(SeekFrom::Start(r.offset)).ok()?;
            let mut rdr = BufReader::new(f);
            let mut line = Vec::new();
            rdr.read_until(b'\n', &mut line).ok()?;
            let obj: Value = serde_json::from_slice(&line).ok()?;
            pointer_get(&obj, &r.pointer).and_then(value_to_text)
        }
        "jsonl_idx" => {
            let target_idx = usize::try_from(r.index).ok()?;
            let path = Path::new(&r.path);
            let mut found: Option<Value> = None;
            let mut n = 0usize;
            if r.source == "codex" {
                codex::iter_events(path, |ev| {
                    if n == target_idx {
                        found = Some(ev);
                        return false;
                    }
                    n += 1;
                    true
                });
            } else {
                omp::iter_events(path, |ev| {
                    if n == target_idx {
                        found = Some(ev);
                        return false;
                    }
                    n += 1;
                    true
                });
            }
            found.and_then(|obj| pointer_get(&obj, &r.pointer).and_then(value_to_text))
        }
        "sqlite" => {
            if !matches!(r.table.as_str(), "part" | "session_message" | "message")
                || r.column != "data"
            {
                return None;
            }
            let con = Connection::open_with_flags(
                &r.path,
                OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX,
            )
            .ok()?;
            let sql = format!("SELECT data FROM \"{}\" WHERE id = ?1", r.table);
            let raw_str: String = con.query_row(&sql, [&r.row_id], |row| row.get(0)).ok()?;
            let obj: Value = serde_json::from_str(&raw_str).ok()?;
            pointer_get(&obj, &r.pointer).and_then(value_to_text)
        }
        _ => None,
    }?;

    if txt.len() > limit {
        let mut cut = limit;
        while cut > 0 && !txt.is_char_boundary(cut) {
            cut -= 1;
        }
        txt.truncate(cut);
    }
    Some(txt)
}

// ---------------------------------------------------------------------------
// Transcript root struct, resume commands, and 8-session LRU loader
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct Transcript {
    pub source: String,
    pub path: String,
    pub session_id: Option<String>,
    pub title: Option<String>,
    pub cwd: Option<String>,
    pub started_ts: Option<i64>,
    pub ended_ts: Option<i64>,
    pub models: Vec<String>,
    pub model: Option<String>,
    pub question_count: usize,
    pub tool_call_count: usize,
    pub input_tokens: Option<i64>,
    pub output_tokens: Option<i64>,
    pub cache_read_tokens: Option<i64>,
    pub cache_write_tokens: Option<i64>,
    pub total_tokens: Option<i64>,
    pub cost_usd: Option<f64>,
    pub reported_cost_usd: Option<f64>,
    pub resume_command: Option<String>,
    pub style: String,
    pub messages: Vec<Message>,
    pub turns: Vec<Turn>,
    pub warnings: Vec<String>,
}

impl Transcript {
    /// The desktop renders turns and lazy content references, never the
    /// redundant raw messages. Keep those exclusively in the shared body.
    pub fn for_display(&self) -> Self {
        Self {
            source: self.source.clone(),
            path: self.path.clone(),
            session_id: self.session_id.clone(),
            title: self.title.clone(),
            cwd: self.cwd.clone(),
            started_ts: self.started_ts,
            ended_ts: self.ended_ts,
            models: self.models.clone(),
            model: self.model.clone(),
            question_count: self.question_count,
            tool_call_count: self.tool_call_count,
            input_tokens: self.input_tokens,
            output_tokens: self.output_tokens,
            cache_read_tokens: self.cache_read_tokens,
            cache_write_tokens: self.cache_write_tokens,
            total_tokens: self.total_tokens,
            cost_usd: self.cost_usd,
            reported_cost_usd: self.reported_cost_usd,
            resume_command: self.resume_command.clone(),
            style: self.style.clone(),
            messages: Vec::new(),
            turns: self.turns.clone(),
            warnings: self.warnings.clone(),
        }
    }

    pub fn agent_style(&self) -> AgentStyle {
        ts::get_style(&self.style)
    }

    pub fn index(&self) -> Vec<TurnIndexEntry> {
        build_turn_index(&self.turns)
    }
}

fn shell_quote_posix(s: &str) -> String {
    format!("'{}'", s.replace('\'', "'\\''"))
}

pub fn resume_command(
    source: &str,
    session_id: Option<&str>,
    path: Option<&Path>,
) -> Option<String> {
    let sid = session_id.unwrap_or("").trim();
    match source.to_lowercase().as_str() {
        "claude" if !sid.is_empty() => Some(format!("claude --resume {sid}")),
        "codex" if !sid.is_empty() => Some(format!("codex resume {sid}")),
        "opencode" if !sid.is_empty() => Some(format!("opencode -s {sid}")),
        "pi" => path.map(|p| format!("pi --session {}", shell_quote_posix(&p.to_string_lossy()))),
        "omp" if !sid.is_empty() => Some(format!("omp --resume {sid}")),
        "antigravity" if !sid.is_empty() => Some(format!("agy --conversation={sid}")),
        _ => None,
    }
}

pub fn cd_resume_command(cwd: Option<&str>, command: Option<&str>, shell: &str) -> Option<String> {
    let dir = cwd.filter(|s| !s.is_empty())?;
    let cmd = command.filter(|s| !s.is_empty())?;
    match shell {
        "cmd" => Some(format!("cd /d \"{dir}\" && {cmd}")),
        "powershell" => Some(format!(
            "Set-Location -LiteralPath '{}'; {cmd}",
            dir.replace('\'', "''")
        )),
        _ => Some(format!("cd {} && {cmd}", shell_quote_posix(dir))),
    }
}

type TranscriptCacheKey = (String, String, String, Vec<Option<(i128, u64)>>);
static TRANSCRIPT_LRU: Lazy<Mutex<VecDeque<(TranscriptCacheKey, Arc<Transcript>)>>> =
    Lazy::new(|| Mutex::new(VecDeque::new()));

pub fn clear_cache() {
    let old = {
        let mut guard = TRANSCRIPT_LRU.lock().unwrap_or_else(|e| e.into_inner());
        std::mem::take(&mut *guard)
    };
    drop(old);
}

fn cache_key(source: &str, path: &Path, session_id: Option<&str>) -> TranscriptCacheKey {
    let mut sigs = vec![cache::stat_signature(path)];
    let ext = path.extension().and_then(|e| e.to_str()).unwrap_or("");
    if matches!(ext, "db" | "sqlite") {
        let wal = PathBuf::from(format!("{}-wal", path.to_string_lossy()));
        sigs.push(cache::stat_signature(&wal));
    }
    (
        source.to_string(),
        normcase_path(&path.to_string_lossy()),
        session_id.unwrap_or("").to_string(),
        sigs,
    )
}

pub fn load_transcript(
    source: &str,
    path: &Path,
    session_id: Option<&str>,
    with_usage: bool,
    use_cache: bool,
    cancel: Option<&AtomicBool>,
) -> Result<Transcript, String> {
    let base = load_shared_body(source, path, session_id, use_cache, cancel)?;
    let mut out = Arc::unwrap_or_clone(base);
    if with_usage {
        let sid = out.session_id.clone();
        let src = out.source.clone();
        crate::transcript_sources::apply_usage_header(&mut out, &src, path, sid.as_deref().or(session_id));
    }
    Ok(out)
}

/// A transcript body is independent of the folded usage header. Share it across
/// the inspector, search preview, context analysis and the full reader.
pub fn load_shared_body(
    source: &str,
    path: &Path,
    session_id: Option<&str>,
    use_cache: bool,
    cancel: Option<&AtomicBool>,
) -> Result<Arc<Transcript>, String> {
    let cancelled = || cancel.is_some_and(|c| c.load(Ordering::Relaxed));
    if cancelled() {
        return Err(TranscriptCancelled.to_string());
    }
    let src = if source.is_empty() {
        "claude".to_string()
    } else {
        source.to_lowercase()
    };
    let key = cache_key(&src, path, session_id);
    let cacheable = use_cache && key.3[0].is_some();
    if cacheable {
        let mut guard = TRANSCRIPT_LRU.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(pos) = guard.iter().position(|(k, _)| *k == key) {
            let entry = guard.remove(pos).unwrap();
            let body = Arc::clone(&entry.1);
            guard.push_back(entry);
            return Ok(body);
        }
    }

    let body = Arc::new(crate::transcript_sources::build_transcript(&src, path, session_id, cancel)?);
    if cancelled() {
        return Err(TranscriptCancelled.to_string());
    }
    if cacheable && key == cache_key(&src, path, session_id) {
        let mut guard = TRANSCRIPT_LRU.lock().unwrap_or_else(|e| e.into_inner());
        // Replace previous revisions of a growing session rather than letting
        // them fill the entire LRU. Drop large evicted trees outside the lock.
        let pos = guard.iter().position(|(k, _)| k.0 == key.0 && k.1 == key.1 && k.2 == key.2);
        let evicted = if let Some(pos) = pos {
            guard.remove(pos)
        } else if guard.len() >= LRU_CACHE_MAX {
            guard.pop_front()
        } else {
            None
        };
        guard.push_back((key, Arc::clone(&body)));
        drop(guard);
        drop(evicted);
    }
    Ok(body)
}

// ---------------------------------------------------------------------------
// Markdown export & header time range
// ---------------------------------------------------------------------------

pub fn format_message_time(ts_ms: Option<i64>) -> String {
    let Some(ms) = ts_ms else {
        return String::new();
    };
    let Some(dt) = Local.timestamp_millis_opt(ms).single() else {
        return String::new();
    };
    let now_year = Local::now().year();
    if dt.year() == now_year {
        dt.format("%m-%d %H:%M").to_string()
    } else {
        dt.format("%Y-%m-%d %H:%M").to_string()
    }
}

pub fn format_time_range(started: Option<i64>, ended: Option<i64>) -> String {
    let Some(st) = started else {
        return String::new();
    };
    let s = format_message_time(Some(st));
    let Some(en) = ended.filter(|&e| e != st) else {
        return s;
    };
    let (Some(a), Some(b)) = (
        Local.timestamp_millis_opt(st).single(),
        Local.timestamp_millis_opt(en).single(),
    ) else {
        return s;
    };
    let e_str = if a.date_naive() == b.date_naive() {
        b.format("%H:%M").to_string()
    } else {
        format_message_time(Some(en))
    };
    let dur = ts::format_duration((en - st).max(0) as f64);
    format!("{s} → {e_str} ({dur})")
}

fn indent_body(text: &str, prefix: &str) -> String {
    text.trim()
        .split('\n')
        .enumerate()
        .map(|(i, ln)| {
            if i == 0 {
                ln.to_string()
            } else {
                format!("{prefix}{ln}")
            }
        })
        .collect::<Vec<_>>()
        .join("\n")
}

fn step_md_lines(
    step: &Step,
    style: &AgentStyle,
    project_dir: Option<&str>,
    include_thinking: bool,
    depth: usize,
    out: &mut Vec<String>,
) {
    let pad = "  ".repeat(depth);
    match step {
        Step::Tool(ts_step) => {
            let title = format_step_title(ts_step, style, project_dir);
            let meta = format_tool_step_meta(ts_step, style);
            let mt = ts::format_step_meta_text(&meta);
            let tail = if mt.is_empty() {
                String::new()
            } else {
                format!(" — {mt}")
            };
            out.push(format!("{pad}- {} {}{tail}", meta.glyph, title.text));
        }
        Step::Merged(ms) => {
            let title = format_merged_title(ms);
            let meta = format_merged_step_meta(ms, style);
            let mt = ts::format_step_meta_text(&meta);
            let tail = if mt.is_empty() {
                String::new()
            } else {
                format!(" — {mt}")
            };
            out.push(format!("{pad}- {} {}{tail}", meta.glyph, title.text));
            for ch in &ms.children {
                step_md_lines(
                    &Step::Tool(ch.clone()),
                    style,
                    project_dir,
                    include_thinking,
                    depth + 1,
                    out,
                );
            }
        }
        Step::Thinking(thk) => {
            if !include_thinking {
                return;
            }
            let body = if !thk.block.text.is_empty() {
                thk.block.text.as_str()
            } else {
                thk.block.summary.as_deref().unwrap_or("")
            };
            let glyph = if style.thinking_glyph.is_empty() {
                String::new()
            } else {
                format!("{} ", style.thinking_glyph)
            };
            let tail = if body.is_empty() {
                String::new()
            } else {
                format!(": {}", indent_body(body, &format!("{pad}  ")))
            };
            out.push(format!("{pad}- {glyph}{}{tail}", style.thinking_label));
        }
        Step::Note(ns) => {
            out.push(format!("{pad}- {}", indent_body(&ns.text, &format!("{pad}  "))));
        }
        Step::Image(is) => {
            let alt = is.image.alt.as_deref().unwrap_or("图 1");
            out.push(format!("{pad}- [{alt}]"));
        }
        Step::Event(es) => {
            let d = describe_event(&es.block, es.body.as_deref());
            let tail = match d.detail {
                Some(ref det) if !det.is_empty() => format!(": {}", indent_body(det, "  ")),
                _ => String::new(),
            };
            out.push(format!("{pad}- {}{tail}", d.label));
        }
    }
}

fn event_md_line(e: &TurnEvent) -> String {
    let d = describe_event(&e.block, e.body.as_deref());
    let url = if e.block.kind == ts::EV_PR_LINK {
        e.block.url.as_deref().unwrap_or("")
    } else {
        ""
    };
    let url_part = if url.is_empty() {
        String::new()
    } else {
        format!(" ({url})")
    };
    let tail = match d.detail {
        Some(ref det) if !det.is_empty() => format!("\n>\n> {}", det.replace('\n', "\n> ")),
        _ => String::new(),
    };
    format!("> {}{url_part}{tail}", d.label)
}

pub fn turn_to_markdown(
    turn: &Turn,
    style: &AgentStyle,
    app_name: &str,
    you_label: &str,
    project_dir: Option<&str>,
    include_thinking: bool,
) -> String {
    let mut sections: Vec<String> = turn.leading_events.iter().map(event_md_line).collect();
    let heading = |label: &str, ts_val: Option<i64>| -> String {
        let tm = format_message_time(ts_val);
        if tm.is_empty() {
            format!("**{label}**")
        } else {
            format!("**{label}** {tm}")
        }
    };

    if let Some(ref q) = turn.question {
        let imgs: String = q
            .images
            .iter()
            .enumerate()
            .map(|(i, im)| {
                let alt = im
                    .alt
                    .clone()
                    .unwrap_or_else(|| format!("图 {}", i + 1));
                format!("[{alt}]")
            })
            .collect::<Vec<_>>()
            .join(" ");
        let h = heading(you_label, q.ts);
        let parts: Vec<&str> = [h.as_str(), q.text.as_str(), imgs.as_str()]
            .into_iter()
            .filter(|p| !p.is_empty())
            .collect();
        sections.push(parts.join("\n\n"));
    }

    let mut step_lines = Vec::new();
    for s in &turn.steps {
        step_md_lines(s, style, project_dir, include_thinking, 0, &mut step_lines);
    }
    if !step_lines.is_empty() {
        sections.push(step_lines.join("\n"));
    }

    if let Some(ref f) = turn.final_reply {
        sections.push(format!("{}\n\n{}", heading(app_name, f.ts), f.text));
    }

    sections.extend(turn.trailing_events.iter().map(event_md_line));
    sections.join("\n\n")
}

fn default_app_name(source: &str) -> &'static str {
    match source {
        "claude" => "Claude Code",
        "codex" => "Codex",
        "opencode" => "OpenCode",
        "omp" => "omp",
        "pi" => "Pi",
        "antigravity" => "Antigravity",
        "t3" => "T3 Code",
        _ => "助手",
    }
}

pub fn transcript_to_markdown(
    tr: &Transcript,
    include_thinking: bool,
    you_label: &str,
    app_name: Option<&str>,
    project_dir: Option<&str>,
) -> String {
    let style = tr.agent_style();
    let name = app_name.unwrap_or_else(|| default_app_name(&tr.source));
    let pdir = project_dir.or(tr.cwd.as_deref());
    let body = tr
        .turns
        .iter()
        .map(|t| turn_to_markdown(t, &style, name, you_label, pdir, include_thinking))
        .filter(|s| !s.is_empty())
        .collect::<Vec<_>>()
        .join("\n\n---\n\n");
    let title = tr.title.clone().unwrap_or_else(|| {
        Path::new(&tr.path)
            .file_stem()
            .and_then(|s| s.to_str())
            .unwrap_or("session")
            .to_string()
    });
    format!("# {title}\n\n{body}\n")
}

static BAD_FILENAME_RE: Lazy<Regex> =
    Lazy::new(|| Regex::new(r#"[\\/:*?"<>|\x00-\x1f]"#).expect("valid regex"));

pub fn export_filename(title: Option<&str>, fallback: &str, ext: &str) -> String {
    let cleaned = BAD_FILENAME_RE.replace_all(title.unwrap_or(""), "");
    let collapsed = WS_RE.replace_all(&cleaned, " ");
    let clipped: String = collapsed.trim().chars().take(60).collect();
    let base = clipped.trim();
    let stem = if base.is_empty() { fallback } else { base };
    format!("{stem}{ext}")
}

// ---------------------------------------------------------------------------
// Per-turn telemetry & file change summary (for Forensic Reader MarkerRail)
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct TurnTelemetry {
    pub turn_index: usize,
    pub model: Option<String>,
    pub input_tokens: i64,
    pub output_tokens: i64,
    pub cache_read_tokens: i64,
    pub cache_write_tokens: i64,
    pub total_tokens: i64,
    pub cost_usd: Option<f64>,
    pub cost_share: f64,
    pub token_share: f64,
    pub added: usize,
    pub removed: usize,
    pub files_changed: usize,
    pub atomic_steps: usize,
    pub has_code_change: bool,
    pub is_hotspot: bool,
    pub has_context_shift: bool,
    pub compaction_count: usize,
    pub is_deep_turn: bool,
    pub is_severe_abort: bool,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct FileChangeEntry {
    pub path: String,
    pub display_path: String,
    pub added: usize,
    pub removed: usize,
    pub edit_count: usize,
    pub ops: BTreeSet<String>,
    pub first_turn: usize,
    pub first_step_id: String,
    pub turn_indices: Vec<usize>,
}

pub fn compute_turn_telemetries(tr: &Transcript) -> Vec<TurnTelemetry> {
    let msgs = &tr.messages;
    let n_msgs = msgs.len();
    let mut out: Vec<TurnTelemetry> = Vec::with_capacity(tr.turns.len());
    let mut prev_model: Option<String> = None;

    for turn in &tr.turns {
        let mut inp = 0i64;
        let mut out_t = 0i64;
        let mut cr = 0i64;
        let mut cw = 0i64;
        let mut cost_sum = 0.0f64;
        let mut has_cost = false;
        let mut turn_model = turn.final_reply.as_ref().and_then(|f| f.model.clone());

        if n_msgs > 0 && turn.first_message_index < n_msgs {
            let lo = turn.first_message_index;
            let hi = turn.last_message_index.min(n_msgs - 1);
            for m in &msgs[lo..=hi] {
                if m.injected || m.role != "assistant" {
                    continue;
                }
                let Some(ref mm) = m.meta else {
                    continue;
                };
                if let Some(ref mdl) = mm.model.as_ref().filter(|s| !s.is_empty()) {
                    turn_model = Some((*mdl).clone());
                }
                let mi_i = mm.input_tokens.unwrap_or(0);
                let mi_o = mm.output_tokens.unwrap_or(0);
                let mi_cr = mm.cache_read_tokens.unwrap_or(0);
                let mi_cw = mm.cache_write_tokens.unwrap_or(0);
                inp += mi_i;
                out_t += mi_o;
                cr += mi_cr;
                cw += mi_cw;
                if let Some(c) = mm.cost_usd.filter(|&c| c > 0.0) {
                    cost_sum += c;
                    has_cost = true;
                } else if mi_i + mi_o + mi_cr + mi_cw > 0 {
                    let mdl_lookup = mm
                        .model
                        .as_deref()
                        .or(turn_model.as_deref())
                        .or(tr.model.as_deref())
                        .unwrap_or("");
                    let rates = pricing::resolve(Some(mdl_lookup));
                    cost_sum += (mi_i as f64 * rates.input
                        + mi_cw as f64 * rates.cache_write
                        + mi_cr as f64 * rates.cache_read
                        + mi_o as f64 * rates.output)
                        / 1_000_000.0;
                    has_cost = true;
                }
            }
        }

        let mut total_tok = inp + out_t + cr + cw;
        if total_tok == 0 && !turn.step_costs.is_empty() {
            let sc_tok: i64 = turn.step_costs.iter().filter_map(|sc| sc.tokens).sum();
            let sc_cost: f64 = turn
                .step_costs
                .iter()
                .filter_map(|sc| sc.cost_usd.filter(|&c| c > 0.0))
                .sum();
            total_tok = sc_tok;
            if !has_cost && sc_cost > 0.0 {
                cost_sum = sc_cost;
                has_cost = true;
            }
        }

        let mut added = 0usize;
        let mut removed = 0usize;
        let mut files_set: HashSet<String> = HashSet::new();
        let mut atomic_n = 0usize;
        let mut ctx_shift = false;
        let mut severe_abort = turn.aborted;
        let mut compaction = 0usize;

        for ev in turn.leading_events.iter().chain(turn.trailing_events.iter()) {
            match ev.block.kind.as_str() {
                ts::EV_COMPACTION => {
                    compaction += 1;
                    ctx_shift = true;
                }
                ts::EV_MODEL_CHANGE | ts::EV_SUB_AGENT => ctx_shift = true,
                ts::EV_ABORTED | ts::EV_ERROR => severe_abort = true,
                _ => {}
            }
        }

        fn inspect_tool_step(
            ts_step: &ToolStep,
            atomic_n: &mut usize,
            ctx_shift: &mut bool,
            added: &mut usize,
            removed: &mut usize,
            files_set: &mut HashSet<String>,
        ) {
            *atomic_n += 1;
            if let Some(ref call) = ts_step.call {
                if call.kind == ts::KIND_AGENT {
                    *ctx_shift = true;
                }
                if !ts::is_failure_status(&ts_step.status) {
                    if let Some(ref d) = call.diff {
                        *added += d.added;
                        *removed += d.removed;
                        for f in &d.files {
                            if !f.path.is_empty() {
                                files_set.insert(normcase_path(&f.path.replace('\\', "/")));
                            }
                        }
                    }
                }
            }
        }

        for st in &turn.steps {
            match st {
                Step::Merged(ms) => {
                    for ch in &ms.children {
                        inspect_tool_step(
                            ch,
                            &mut atomic_n,
                            &mut ctx_shift,
                            &mut added,
                            &mut removed,
                            &mut files_set,
                        );
                    }
                }
                Step::Tool(ts_step) => inspect_tool_step(
                    ts_step,
                    &mut atomic_n,
                    &mut ctx_shift,
                    &mut added,
                    &mut removed,
                    &mut files_set,
                ),
                Step::Event(es) => {
                    atomic_n += 1;
                    match es.block.kind.as_str() {
                        ts::EV_COMPACTION => {
                            compaction += 1;
                            ctx_shift = true;
                        }
                        ts::EV_MODEL_CHANGE | ts::EV_SUB_AGENT => ctx_shift = true,
                        ts::EV_ABORTED | ts::EV_ERROR => severe_abort = true,
                        _ => {}
                    }
                }
                _ => {
                    atomic_n += 1;
                }
            }
        }

        if let (Some(prev), Some(cur)) = (prev_model.as_deref(), turn_model.as_deref()) {
            if prev != cur {
                ctx_shift = true;
            }
        }
        if let Some(ref cur) = turn_model {
            prev_model = Some(cur.clone());
        }

        let has_chg = (added + removed > 0) || !files_set.is_empty();
        out.push(TurnTelemetry {
            turn_index: turn.index,
            model: turn_model,
            input_tokens: inp,
            output_tokens: out_t,
            cache_read_tokens: cr,
            cache_write_tokens: cw,
            total_tokens: total_tok,
            cost_usd: if has_cost { Some(cost_sum) } else { None },
            cost_share: 0.0,
            token_share: 0.0,
            added,
            removed,
            files_changed: files_set.len(),
            atomic_steps: atomic_n,
            has_code_change: has_chg,
            is_hotspot: false,
            has_context_shift: ctx_shift,
            compaction_count: compaction,
            is_deep_turn: atomic_n >= 15,
            is_severe_abort: severe_abort,
        });
    }

    let active_turns = out
        .iter()
        .filter(|tl| tl.total_tokens > 0 || tl.cost_usd.unwrap_or(0.0) > 0.0)
        .count();
    let sum_cost: f64 = out.iter().map(|tl| tl.cost_usd.unwrap_or(0.0)).sum();
    let sum_tok: i64 = out.iter().map(|tl| tl.total_tokens).sum();

    for tl in &mut out {
        if sum_cost > 0.0 {
            if let Some(c) = tl.cost_usd {
                tl.cost_share = c / sum_cost;
            }
        }
        if sum_tok > 0 && tl.total_tokens > 0 {
            tl.token_share = tl.total_tokens as f64 / sum_tok as f64;
        }
        if active_turns >= 2 {
            if sum_cost >= 0.02 {
                tl.is_hotspot = tl.cost_share >= 0.25 && tl.cost_usd.unwrap_or(0.0) >= 0.01;
            } else if sum_tok >= 10_000 {
                tl.is_hotspot = tl.token_share >= 0.25 && tl.total_tokens >= 4_000;
            }
        }
    }
    out
}

pub fn summarize_file_changes(tr: &Transcript) -> Vec<FileChangeEntry> {
    let mut order: Vec<String> = Vec::new();
    let mut entries: HashMap<String, FileChangeEntry> = HashMap::new();

    for turn in &tr.turns {
        for ts_step in tool_steps_of(turn) {
            let Some(ref call) = ts_step.call else {
                continue;
            };
            if ts::is_failure_status(&ts_step.status) {
                continue;
            }
            let is_chg = matches!(call.kind.as_str(), ts::KIND_EDIT | ts::KIND_WRITE)
                || call.diff.is_some();
            if !is_chg {
                continue;
            }
            let fallback_files = if call
                .diff
                .as_ref()
                .map(|d| d.files.is_empty())
                .unwrap_or(true)
                && !call.title.is_empty()
            {
                vec![DiffFileEntry {
                    path: call.title.clone(),
                    op: if call.kind == ts::KIND_WRITE {
                        "add".into()
                    } else {
                        "update".into()
                    },
                    added: call.diff.as_ref().map(|d| d.added).unwrap_or(0),
                    removed: call.diff.as_ref().map(|d| d.removed).unwrap_or(0),
                }]
            } else {
                Vec::new()
            };
            let files_slice: &[DiffFileEntry] = call
                .diff
                .as_ref()
                .filter(|d| !d.files.is_empty())
                .map(|d| d.files.as_slice())
                .unwrap_or(&fallback_files);

            for f in files_slice {
                let raw_p = f.path.trim();
                if raw_p.is_empty() {
                    continue;
                }
                let norm_k = normcase_path(&raw_p.replace('\\', "/"));
                if !entries.contains_key(&norm_k) {
                    order.push(norm_k.clone());
                    entries.insert(
                        norm_k.clone(),
                        FileChangeEntry {
                            path: raw_p.to_string(),
                            display_path: ts::shorten_path(raw_p, tr.cwd.as_deref()),
                            first_turn: turn.index,
                            first_step_id: ts_step.id.clone(),
                            ..Default::default()
                        },
                    );
                }
                let ent = entries.get_mut(&norm_k).unwrap();
                ent.added += f.added;
                ent.removed += f.removed;
                ent.edit_count += 1;
                ent.ops.insert(if f.op.is_empty() {
                    "update".into()
                } else {
                    f.op.clone()
                });
                if ent.turn_indices.last().copied() != Some(turn.index) {
                    ent.turn_indices.push(turn.index);
                }
            }
        }
    }

    order
        .into_iter()
        .filter_map(|k| entries.remove(&k))
        .collect()
}

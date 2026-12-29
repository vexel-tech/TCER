//! Raw-data coverage & conservation census across all 7 active sources.
//!
//! Ported from `tcer/core/coverage.py` (Devin removed):
//! - Directly inspects raw JSONL / `.jsonl.zst` / SQLite / Protobuf wire records
//!   without going through reader filters.
//! - Classifies every observed record type, event subtype, content block, usage field,
//!   pricing-sensitive value, and tool name against explicit version-anchored registries
//!   (`HANDLED` / `IGNORED` / `UNKNOWN` / `UNEXPECTED`).
//! - Verifies conservation invariants (`tool_results_have_calls`, `usage_lines_have_id`,
//!   `iterations_consistent`, `output_equals_thinking_plus_reply`, `reader_tokens_match`,
//!   `session_tokens_equal_message_sum`, `usage_conservation`, `reader_tool_calls_match`).

use crate::parse_util::as_int;
use crate::paths::{antigravity_roots, claude_config_dirs, home_dir, t3_state_db};
use crate::readers::antigravity::ProtoVal;
use crate::readers::{antigravity, claude, codex, omp, opencode, pi, t3};
use once_cell::sync::Lazy;
use regex::Regex;
use rusqlite::params;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::collections::{BTreeMap, HashMap, HashSet};
use std::fs::{self, File};
use std::io::{BufRead, BufReader};
use std::path::{Path, PathBuf};

pub const HANDLED: &str = "handled";
pub const IGNORED: &str = "ignored";
pub const UNKNOWN: &str = "unknown";
pub const UNEXPECTED: &str = "unexpected";

pub const CLAUDE_CENSUS_VERSION: &str = "2.1.353";
pub const CODEX_CENSUS_VERSION: &str = "0.180.0";
pub const OMP_CENSUS_VERSION: &str = "19.7.0";
pub const PI_CENSUS_VERSION: &str = "";
pub const OPENCODE_CENSUS_VERSION: &str = "1.19.4";
pub const T3_CENSUS_MIGRATION: i64 = 190;

const EXAMPLES_PER_ISSUE: usize = 3;

static UUID_RE: Lazy<Regex> = Lazy::new(|| {
    Regex::new(r"^[0-9a-fA-F]{8}-[0-9a-fA-F]{4}-[0-9a-fA-F]{4}-[0-9a-fA-F]{4}-[0-9a-fA-F]{12}$")
        .expect("valid uuid regex")
});
static AGY_LOG_VER_RE: Lazy<Regex> =
    Lazy::new(|| Regex::new(r"Language server version:\s*(\S+)").expect("valid agy ver regex"));
static CALLED_T3_RE: Lazy<Regex> =
    Lazy::new(|| Regex::new(r"^called\s+(.+?)\s+from\s+t3-code$").expect("valid t3 tool regex"));

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CoverageEntry {
    pub dim: String,
    pub value: String,
    pub count: usize,
    pub status: String,
    pub note: String,
    pub min_version: String,
    pub max_version: String,
    pub example: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CoverageCheck {
    pub name: String,
    pub ok: bool,
    /// `"warn"` / `"fail"` fail the report; `"info"` is diagnostic.
    pub level: String,
    pub detail: String,
    pub examples: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CoverageReport {
    pub source: String,
    pub files: usize,
    pub lines: usize,
    pub bad_json: usize,
    #[serde(default)]
    pub recovered_json: usize,
    pub max_version: String,
    pub census_version: String,
    pub entries: Vec<CoverageEntry>,
    pub checks: Vec<CoverageCheck>,
}

impl CoverageReport {
    pub fn new(source: &str, census_version: &str) -> Self {
        Self {
            source: source.to_string(),
            files: 0,
            lines: 0,
            bad_json: 0,
            recovered_json: 0,
            max_version: String::new(),
            census_version: census_version.to_string(),
            entries: Vec::new(),
            checks: Vec::new(),
        }
    }

    fn parse_line(&mut self, line: &[u8]) -> Option<Value> {
        let line = line.trim_ascii();
        if line.is_empty() {
            return None;
        }
        self.lines += 1;
        if let Ok(v) = serde_json::from_slice(line) {
            return Some(v);
        }
        let recovered = crate::readers::parse_json_line_lossy(line);
        if recovered.is_some() {
            self.recovered_json += 1;
        } else {
            self.bad_json += 1;
        }
        recovered
    }

    pub fn issues(&self) -> Vec<&CoverageEntry> {
        self.entries
            .iter()
            .filter(|e| e.status == UNKNOWN || e.status == UNEXPECTED)
            .collect()
    }

    pub fn failed_checks(&self) -> Vec<&CoverageCheck> {
        self.checks
            .iter()
            .filter(|c| !c.ok && matches!(c.level.as_str(), "warn" | "fail" | "error"))
            .collect()
    }

    pub fn ok(&self) -> bool {
        self.bad_json == 0 && self.issues().is_empty() && self.failed_checks().is_empty()
    }

    pub fn verdict(&self) -> &'static str {
        if !self.ok() {
            "FAIL"
        } else if self.files == 0 || self.lines == 0 {
            "无样本"
        } else {
            "PASS"
        }
    }

    pub fn newer_than_census(&self) -> bool {
        vkey(&self.max_version) > vkey(&self.census_version)
    }

    pub fn to_json(&self) -> Value {
        json!({
            "source": self.source,
            "files": self.files,
            "lines": self.lines,
            "bad_json": self.bad_json,
            "recovered_json": self.recovered_json,
            "max_version": self.max_version,
            "census_version": self.census_version,
            "ok": self.ok(),
            "has_samples": self.files > 0 && self.lines > 0,
            "entries": self.entries,
            "checks": self.checks,
        })
    }
}

fn vkey(v: &str) -> Vec<i64> {
    let mut out = Vec::new();
    for part in v.split('.') {
        if let Ok(n) = part.parse::<i64>() {
            out.push(n);
        } else {
            break;
        }
    }
    out
}

#[derive(Default)]
struct Tally {
    counts: HashMap<(String, String), usize>,
    vrange: HashMap<(String, String), (String, String)>,
    where_map: HashMap<(String, String), String>,
}

impl Tally {
    fn add_val(&mut self, dim: &str, val: Option<&Value>, version: &str, where_loc: &str) {
        let s = match val {
            Some(Value::String(st)) => st.clone(),
            Some(other) => serde_json::to_string(other).unwrap_or_else(|_| "null".to_string()),
            None => "null".to_string(),
        };
        self.add_str(dim, &s, version, where_loc);
    }

    fn add_str(&mut self, dim: &str, value: &str, version: &str, where_loc: &str) {
        let key = (dim.to_string(), value.to_string());
        *self.counts.entry(key.clone()).or_insert(0) += 1;
        self.where_map
            .entry(key.clone())
            .or_insert_with(|| where_loc.to_string());
        if !version.is_empty() {
            match self.vrange.get_mut(&key) {
                None => {
                    self.vrange
                        .insert(key, (version.to_string(), version.to_string()));
                }
                Some((min_v, max_v)) => {
                    if vkey(version) < vkey(min_v) {
                        *min_v = version.to_string();
                    }
                    if vkey(version) > vkey(max_v) {
                        *max_v = version.to_string();
                    }
                }
            }
        }
    }

    fn sorted_items(&self) -> Vec<((String, String), usize)> {
        let mut items: Vec<_> = self
            .counts
            .iter()
            .map(|(k, &c)| (k.clone(), c))
            .collect();
        items.sort_by(|a, b| {
            a.0 .0
                .cmp(&b.0 .0)
                .then_with(|| b.1.cmp(&a.1))
                .then_with(|| a.0 .1.cmp(&b.0 .1))
        });
        items
    }
}

fn num_i64(v: Option<&Value>) -> i64 {
    let Some(val) = v else {
        return 0;
    };
    if val.is_boolean() {
        return 0;
    }
    val.as_i64()
        .or_else(|| val.as_f64().map(|f| f as i64))
        .unwrap_or(0)
}

fn status_label(s: &str) -> &'static str {
    match s {
        HANDLED => "已处理",
        IGNORED => "已知忽略",
        UNKNOWN => "未知",
        UNEXPECTED => "取值异常",
        _ => "未知",
    }
}

pub fn format_report(rep: &CoverageReport, verbose: bool) -> String {
    let bad_part = if rep.bad_json > 0 || rep.recovered_json > 0 {
        format!(" · 文本修复 {} · JSON 解析失败 {}", rep.recovered_json, rep.bad_json)
    } else {
        String::new()
    };
    let max_v = if rep.max_version.is_empty() {
        "-"
    } else {
        &rep.max_version
    };
    let mut lines = vec![format!(
        "覆盖审计 [{}] 文件 {} · 行 {}{} · 最高版本 {}（普查版本 {}）",
        rep.source, rep.files, rep.lines, bad_part, max_v, rep.census_version
    )];

    let count_st = |target: &str| rep.entries.iter().filter(|e| e.status == target).count();
    lines.push(format!(
        "  登记分类：已处理 {} 项 · 已知忽略 {} 项 · 未知 {} 项 · 取值异常 {} 项",
        count_st(HANDLED),
        count_st(IGNORED),
        count_st(UNKNOWN),
        count_st(UNEXPECTED)
    ));

    let issues = rep.issues();
    if !issues.is_empty() {
        lines.push("  ── 需处理：未登记 / 取值异常 ──".to_string());
        for e in &issues {
            lines.push(format!(
                "    [{}] {} = {} ×{}  版本 {}~{}  首见 {}",
                status_label(&e.status),
                e.dim.trim_end_matches('='),
                e.value,
                e.count,
                if e.min_version.is_empty() { "-" } else { &e.min_version },
                if e.max_version.is_empty() { "-" } else { &e.max_version },
                e.example
            ));
            if !e.note.is_empty() {
                lines.push(format!("        说明：{}", e.note));
            }
        }
    }
    if verbose {
        lines.push("  ── 完整登记 ──".to_string());
        for e in &rep.entries {
            lines.push(format!(
                "    {:<4} {:<28} {:<32} {:>9}  {}",
                status_label(&e.status),
                e.dim,
                e.value,
                e.count,
                e.note
            ));
        }
    }
    lines.push("  ── 守恒检查 ──".to_string());
    for c in &rep.checks {
        let mark = if c.ok {
            "通过"
        } else if matches!(c.level.as_str(), "warn" | "fail" | "error") {
            "失败"
        } else {
            "提示"
        };
        lines.push(format!("    [{mark}] {}: {}", c.name, c.detail));
        if !c.ok {
            for ex in &c.examples {
                lines.push(format!("        - {ex}"));
            }
        }
    }
    let failed = rep.failed_checks();
    let tail = if rep.ok() {
        String::new()
    } else {
        format!(
            "（未知/异常 {} 项，失败检查 {} 项，解析失败 {} 行）",
            issues.len(),
            failed.len(),
            rep.bad_json
        )
    };
    lines.push(format!("  结论：{}{tail}", rep.verdict()));
    lines.join("\n")
}

// ===========================================================================
// 1. Claude coverage census (2.1.353)
// ===========================================================================

fn claude_lookup(dim: &str, val: &str) -> (&'static str, &'static str) {
    match (dim, val) {
        ("type", "assistant") => (HANDLED, "回复：usage/模型/工具调用/思考"),
        ("type", "user") => (HANDLED, "提问（user_input SSOT）/工具结果/图片"),
        ("type", "system") => (HANDLED, "按 subtype 分派"),
        ("type", "attachment") => (HANDLED, "按 attachment.type 分派"),
        ("type", "mode") => (HANDLED, "计划模式"),
        ("type", "cost-state") => (HANDLED, "自报累计成本（取最大值）及本地命令会话时间范围"),
        ("type", "queue-operation") => (HANDLED, "运行中排队输入"),
        (
            "type",
            "api-request-blob"
            | "api-request"
            | "api-request-shape"
            | "api-request-route"
            | "call-started"
            | "last-prompt"
            | "atis-latch"
            | "ai-title"
            | "custom-title"
            | "permission-mode"
            | "file-history-delta"
            | "file-history-snapshot"
            | "agent-name"
            | "tools-used"
            | "started"
            | "result"
            | "fork-context-ref"
            | "summary",
        ) => (IGNORED, "已知非计量事件/存档行"),
        (
            "system.subtype",
            "stop_hook_summary" | "turn_duration" | "api_error" | "compact_boundary",
        ) => (HANDLED, "系统深度信号"),
        ("system.subtype", "local_command") => (HANDLED, "本地斜杠命令计数、标题与时间"),
        (
            "system.subtype",
            "away_summary"
            | "scheduled_task_fire"
            | "informational"
            | "model_refusal_fallback",
        ) => (IGNORED, "非计量系统子事件"),
        (
            "attachment.type",
            "plan_mode" | "plan_mode_reentry" | "read_truncation_notice",
        ) => (HANDLED, "计划模式/读取截断"),
        (
            "attachment.type",
            "total_tokens_reminder"
            | "todo_reminder"
            | "prompt_snapshot"
            | "environment"
            | "skill_listing"
            | "agent_listing_delta"
            | "date"
            | "model"
            | "session_context"
            | "edited_text_file"
            | "instructions"
            | "language"
            | "silent_turn_reminder"
            | "mcp_instructions_delta"
            | "queued_command"
            | "task_reminder"
            | "auto_mode"
            | "nested_memory"
            | "deferred_tools_delta"
            | "file"
            | "plan_mode_exit"
            | "date_change"
            | "compact_file_reference"
            | "command_permissions"
            | "deferred_tools_record"
            | "batching_reminder_sent"
            | "plan_file_reference"
            | "thinking_drop"
            | "invoked_skills"
            | "hook_additional_context"
            | "task_status",
        ) => (IGNORED, "上下文注入/提醒，不产生用量"),
        (
            "block.assistant",
            "tool_use" | "server_tool_use" | "mcp_tool_use" | "mcp_tool_result" | "thinking",
        ) => (HANDLED, "助手内容块"),
        ("block.assistant", "text" | "redacted_thinking" | "tool_result") => {
            (IGNORED, "已知忽略助手内容块")
        }
        ("block.user", "tool_result" | "text" | "image") => (HANDLED, "用户内容块"),
        ("block.user", "document") => (IGNORED, "文档附件"),
        (
            "usage",
            "input_tokens"
            | "output_tokens"
            | "cache_creation_input_tokens"
            | "cache_read_input_tokens"
            | "cache_creation"
            | "output_tokens_details"
            | "server_tool_use"
            | "estimated",
        ) => (HANDLED, "计费/深度 usage 字段"),
        (
            "usage",
            "service_tier" | "speed" | "inference_geo" | "fallback_credit" | "iterations",
        ) => (IGNORED, "受白名单/守恒检查守护"),
        ("usage.cache_creation", "ephemeral_1h_input_tokens") => (HANDLED, "1h 缓存写"),
        ("usage.cache_creation", "ephemeral_5m_input_tokens") => (IGNORED, "5m 基础缓存写"),
        (
            "usage.server_tool_use",
            "web_search_requests" | "web_fetch_requests",
        ) => (HANDLED, "服务端搜索/抓取"),
        ("usage.output_tokens_details", "thinking_tokens") => (HANDLED, "思考 Token"),
        _ => (UNKNOWN, "未登记：reader 未处理，需判断是否影响指标"),
    }
}

fn claude_value_allowed(dim_no_eq: &str, val: &str) -> Option<bool> {
    match dim_no_eq {
        "usage.service_tier" => Some(matches!(val, "\"standard\"" | "null")),
        "usage.speed" => Some(matches!(val, "\"standard\"" | "null")),
        "usage.inference_geo" => Some(matches!(
            val,
            "\"\"" | "\"global\"" | "\"not_available\"" | "null"
        )),
        "usage.fallback_credit" => Some(val == "null"),
        _ => None,
    }
}

pub fn claude_files(roots: Option<&[PathBuf]>) -> Vec<PathBuf> {
    let owned_roots;
    let rlist: &[PathBuf] = match roots {
        Some(r) => r,
        None => {
            owned_roots = claude_config_dirs();
            &owned_roots
        }
    };
    let mut out = Vec::new();
    for root in rlist {
        let base = root.join("projects");
        if !base.is_dir() {
            continue;
        }
        let mut stack = vec![base];
        while let Some(cur) = stack.pop() {
            let Ok(rd) = fs::read_dir(&cur) else {
                continue;
            };
            for e in rd.flatten() {
                let p = e.path();
                if p.is_dir() {
                    stack.push(p);
                } else if p.extension().and_then(|x| x.to_str()) == Some("jsonl") {
                    out.push(p);
                }
            }
        }
    }
    out.sort();
    out
}

pub fn claude_coverage(files: Option<&[PathBuf]>, cross_check_reader: bool) -> CoverageReport {
    let owned;
    let flist: &[PathBuf] = match files {
        Some(f) => f,
        None => {
            owned = claude_files(None);
            &owned
        }
    };
    let mut rep = CoverageReport::new("claude", CLAUDE_CENSUS_VERSION);
    let mut tally = Tally::default();

    let mut orphan_results = Vec::new();
    let mut pending_calls = Vec::new();
    let mut usage_no_id = Vec::new();
    let mut input_shrinks = Vec::new();
    let mut multi_iter = Vec::new();
    let mut missing_parent = Vec::new();
    let mut reader_mismatch = Vec::new();
    let (mut n_orphan, mut n_pending, mut n_no_id, mut n_shrink, mut n_multi) =
        (0usize, 0usize, 0usize, 0usize, 0usize);
    let (mut req_total, mut resp_total) = (0usize, 0usize);
    let mut files_req_gap = Vec::new();

    for path in flist {
        rep.files += 1;
        if path.parent().and_then(|p| p.file_name()).and_then(|n| n.to_str()) == Some("subagents") {
            if let Some(par_dir) = path.parent().and_then(|p| p.parent()) {
                let parent_jsonl = par_dir.with_extension("jsonl");
                if !parent_jsonl.is_file() {
                    missing_parent.push(path.to_string_lossy().into_owned());
                }
            }
        }

        let mut uses: HashMap<String, String> = HashMap::new();
        let mut server_uses: HashSet<String> = HashSet::new();
        let mut server_uses_noid = 0usize;
        let mut mcp_uses: HashSet<String> = HashSet::new();
        let mut mcp_uses_noid = 0usize;
        let mut results: HashSet<String> = HashSet::new();
        let mut results_client: HashSet<String> = HashSet::new();
        let mut results_agent: HashSet<String> = HashSet::new();
        let mut results_mcp: HashSet<String> = HashSet::new();
        let mut first_bill: HashMap<String, (i64, i64, i64)> = HashMap::new();
        let mut resp_ids: HashSet<String> = HashSet::new();
        let mut n_req = 0usize;

        let Ok(file) = File::open(path) else {
            continue;
        };
        let reader = BufReader::new(file);
        for (idx, line_res) in reader.split(b'\n').enumerate() {
            let ln = idx + 1;
            let Ok(raw_line) = line_res else {
                rep.bad_json += 1;
                break;
            };
            let Some(o) = rep.parse_line(&raw_line) else {
                continue;
            };
            let Some(obj) = o.as_object() else {
                continue;
            };
            let where_loc = format!("{}:{ln}", path.display());
            let ver = obj.get("version").and_then(|v| v.as_str()).unwrap_or("");
            if !ver.is_empty() && vkey(ver) > vkey(&rep.max_version) {
                rep.max_version = ver.to_string();
            }
            let t = obj.get("type");
            let t_str = t.and_then(|v| v.as_str()).unwrap_or("");
            tally.add_val("type", t, ver, &where_loc);
            if t_str == "system" {
                tally.add_val("system.subtype", obj.get("subtype"), ver, &where_loc);
            } else if t_str == "attachment" {
                let att_t = obj
                    .get("attachment")
                    .and_then(|a| a.as_object())
                    .and_then(|a| a.get("type"));
                tally.add_val("attachment.type", att_t, ver, &where_loc);
            } else if t_str == "api-request" {
                if let Some(q) = obj.get("querySource").and_then(|v| v.as_str()) {
                    if q == "repl_main_thread" || q == "sdk" || q.starts_with("agent:") {
                        n_req += 1;
                    }
                }
            }
            if (t_str != "user" && t_str != "assistant")
                || obj.get("isMeta").and_then(|v| v.as_bool()) == Some(true)
            {
                continue;
            }
            let Some(msg) = obj.get("message").and_then(|v| v.as_object()) else {
                continue;
            };
            let role = msg.get("role").and_then(|v| v.as_str()).unwrap_or("");
            if let Some(content) = msg.get("content").and_then(|v| v.as_array()) {
                for it in content {
                    let Some(it_obj) = it.as_object() else {
                        continue;
                    };
                    let bt = it_obj.get("type");
                    let bt_str = bt.and_then(|v| v.as_str()).unwrap_or("");
                    tally.add_val(&format!("block.{role}"), bt, ver, &where_loc);
                    if role == "assistant" && bt_str == "tool_use" {
                        if let Some(tid) =
                            it_obj.get("id").and_then(|v| v.as_str()).filter(|s| !s.is_empty())
                        {
                            let nm = it_obj
                                .get("name")
                                .and_then(|v| v.as_str())
                                .unwrap_or("")
                                .to_string();
                            uses.entry(tid.to_string()).or_insert(nm);
                        }
                    } else if role == "assistant" && bt_str == "server_tool_use" {
                        if let Some(tid) =
                            it_obj.get("id").and_then(|v| v.as_str()).filter(|s| !s.is_empty())
                        {
                            server_uses.insert(tid.to_string());
                        } else {
                            server_uses_noid += 1;
                        }
                    } else if role == "assistant" && bt_str == "mcp_tool_use" {
                        if let Some(tid) =
                            it_obj.get("id").and_then(|v| v.as_str()).filter(|s| !s.is_empty())
                        {
                            mcp_uses.insert(tid.to_string());
                        } else {
                            mcp_uses_noid += 1;
                        }
                    } else if bt_str == "tool_result" || bt_str == "mcp_tool_result" {
                        if let Some(tid) = it_obj
                            .get("tool_use_id")
                            .and_then(|v| v.as_str())
                            .filter(|s| !s.is_empty())
                        {
                            results.insert(tid.to_string());
                            if bt_str == "mcp_tool_result" {
                                results_mcp.insert(tid.to_string());
                            } else if role == "assistant" {
                                results_agent.insert(tid.to_string());
                            } else {
                                results_client.insert(tid.to_string());
                            }
                        }
                    }
                }
            }
            if role != "assistant" {
                continue;
            }
            let Some(usage) = msg.get("usage").and_then(|v| v.as_object()) else {
                continue;
            };
            for (k, v) in usage {
                tally.add_str("usage", k, ver, &where_loc);
                let sub_dim = format!("usage.{k}");
                if claude_value_allowed(&sub_dim, "").is_some() {
                    let ser_v = serde_json::to_string(v).unwrap_or_else(|_| "null".to_string());
                    tally.add_str(&format!("{sub_dim}="), &ser_v, ver, &where_loc);
                }
                if let Some(sub_obj) = v.as_object() {
                    if matches!(
                        sub_dim.as_str(),
                        "usage.cache_creation"
                            | "usage.server_tool_use"
                            | "usage.output_tokens_details"
                    ) {
                        for kk in sub_obj.keys() {
                            tally.add_str(&sub_dim, kk, ver, &where_loc);
                        }
                    }
                }
            }
            let bill = (
                num_i64(usage.get("input_tokens")),
                num_i64(usage.get("output_tokens")),
                num_i64(usage.get("cache_read_input_tokens")),
                num_i64(usage.get("cache_creation_input_tokens")),
            );
            let any_bill = bill.0 != 0 || bill.1 != 0 || bill.2 != 0 || bill.3 != 0;
            let is_est = usage.get("estimated").and_then(|v| v.as_bool()) == Some(true);
            if any_bill && !is_est {
                match msg.get("id").and_then(|v| v.as_str()).filter(|s| !s.is_empty()) {
                    None => {
                        n_no_id += 1;
                        if usage_no_id.len() < EXAMPLES_PER_ISSUE {
                            usage_no_id.push(where_loc.clone());
                        }
                    }
                    Some(mid) => {
                        resp_ids.insert(mid.to_string());
                        let ins = (bill.0, bill.2, bill.3);
                        let prev = *first_bill.entry(mid.to_string()).or_insert(ins);
                        if ins.0 < prev.0 || ins.1 < prev.1 || ins.2 < prev.2 {
                            n_shrink += 1;
                            if input_shrinks.len() < EXAMPLES_PER_ISSUE {
                                input_shrinks.push(format!("{where_loc} {mid} {prev:?}→{ins:?}"));
                            }
                        }
                    }
                }
            }
            if let Some(its) = usage.get("iterations").and_then(|v| v.as_array()) {
                if !its.is_empty() {
                    let mut sums = (0i64, 0i64, 0i64, 0i64);
                    for x in its {
                        if let Some(xo) = x.as_object() {
                            sums.0 += num_i64(xo.get("input_tokens"));
                            sums.1 += num_i64(xo.get("output_tokens"));
                            sums.2 += num_i64(xo.get("cache_read_input_tokens"));
                            sums.3 += num_i64(xo.get("cache_creation_input_tokens"));
                        }
                    }
                    if its.len() > 1 || sums != bill {
                        n_multi += 1;
                        if multi_iter.len() < EXAMPLES_PER_ISSUE {
                            multi_iter.push(format!(
                                "{where_loc} len={} sum={sums:?} top={bill:?}",
                                its.len()
                            ));
                        }
                    }
                }
            }
        }

        let regular_ids: HashSet<String> = uses.keys().cloned().collect();
        let any_ids: HashSet<String> = regular_ids
            .union(&server_uses)
            .cloned()
            .collect::<HashSet<_>>()
            .union(&mcp_uses)
            .cloned()
            .collect();
        let mut orphans: HashSet<String> =
            results_client.difference(&regular_ids).cloned().collect();
        orphans.extend(results_agent.difference(&any_ids).cloned());
        orphans.extend(results_mcp.difference(&any_ids).cloned());
        let pend_count = regular_ids.difference(&results).count();
        n_orphan += orphans.len();
        n_pending += pend_count;
        if !orphans.is_empty() && orphan_results.len() < EXAMPLES_PER_ISSUE {
            orphan_results.push(format!("{} ×{}", path.display(), orphans.len()));
        }
        if pend_count > 0 && pending_calls.len() < 10 {
            pending_calls.push(format!("{} ×{pend_count}", path.display()));
        }
        if n_req > 0 {
            req_total += n_req;
            resp_total += resp_ids.len();
            if n_req > resp_ids.len() && files_req_gap.len() < 5 {
                files_req_gap.push(format!(
                    "{} 请求 {n_req} / 回复 {}",
                    path.display(),
                    resp_ids.len()
                ));
            }
        }

        if cross_check_reader {
            let (u, _) = claude::scan_session(path, false, false, false, None);
            let expect = uses.len()
                + server_uses.len()
                + server_uses_noid
                + mcp_uses.len()
                + mcp_uses_noid;
            let got: usize = u.tool_calls.values().map(|&v| v.max(0) as usize).sum();
            if got != expect {
                reader_mismatch.push(format!(
                    "{} reader={got} 独立计数={expect}",
                    path.display()
                ));
            }
        }
    }

    for ((dim, value), cnt) in tally.sorted_items() {
        let (min_v, max_v) = tally
            .vrange
            .get(&(dim.clone(), value.clone()))
            .cloned()
            .unwrap_or_default();
        let (status, note) = if let Some(base_dim) = dim.strip_suffix('=') {
            let allowed = claude_value_allowed(base_dim, &value).unwrap_or(false);
            if allowed {
                (HANDLED, "白名单内")
            } else {
                (UNEXPECTED, "取值超出白名单：可能影响计价，需核实")
            }
        } else {
            claude_lookup(&dim, &value)
        };
        let example = if status == UNKNOWN || status == UNEXPECTED {
            tally
                .where_map
                .get(&(dim.clone(), value.clone()))
                .cloned()
                .unwrap_or_default()
        } else {
            String::new()
        };
        rep.entries.push(CoverageEntry {
            dim,
            value,
            count: cnt,
            status: status.to_string(),
            note: note.to_string(),
            min_version: min_v,
            max_version: max_v,
            example,
        });
    }

    rep.checks.extend([
        CoverageCheck {
            name: "tool_results_have_calls".to_string(),
            ok: n_orphan == 0,
            level: "warn".to_string(),
            detail: format!("找不到对应调用的工具结果 {n_orphan} 个"),
            examples: orphan_results,
        },
        CoverageCheck {
            name: "calls_have_results".to_string(),
            ok: n_pending == 0,
            level: "info".to_string(),
            detail: format!("没有结果的工具调用 {n_pending} 个（进行中/中断的会话属正常）"),
            examples: pending_calls,
        },
        CoverageCheck {
            name: "usage_lines_have_id".to_string(),
            ok: n_no_id == 0,
            level: "warn".to_string(),
            detail: format!("有用量但无 message.id 的行 {n_no_id} 个（无法去重）"),
            examples: usage_no_id,
        },
        CoverageCheck {
            name: "snapshot_input_not_shrinking".to_string(),
            ok: n_shrink == 0,
            level: "info".to_string(),
            detail: format!("同一回复后续行输入/缓存变小 {n_shrink} 次"),
            examples: input_shrinks,
        },
        CoverageCheck {
            name: "iterations_consistent".to_string(),
            ok: n_multi == 0,
            level: "warn".to_string(),
            detail: format!("usage.iterations 多于 1 项或与顶层不符 {n_multi} 次"),
            examples: multi_iter,
        },
        CoverageCheck {
            name: "subagent_parent_exists".to_string(),
            ok: missing_parent.is_empty(),
            level: "warn".to_string(),
            detail: format!("找不到父会话的子代理文件 {} 个", missing_parent.len()),
            examples: missing_parent.into_iter().take(EXAMPLES_PER_ISSUE).collect(),
        },
        CoverageCheck {
            name: "requests_vs_responses".to_string(),
            ok: req_total <= resp_total,
            level: "info".to_string(),
            detail: format!("api-request 记录的请求 {req_total} / 有用量的回复 {resp_total}"),
            examples: files_req_gap,
        },
    ]);
    if cross_check_reader {
        rep.checks.push(CoverageCheck {
            name: "reader_tool_calls_match".to_string(),
            ok: reader_mismatch.is_empty(),
            level: "warn".to_string(),
            detail: format!(
                "reader 工具调用数与独立计数不符的文件 {} 个",
                reader_mismatch.len()
            ),
            examples: reader_mismatch
                .into_iter()
                .take(EXAMPLES_PER_ISSUE)
                .collect(),
        });
    }
    let newer = rep.newer_than_census();
    rep.checks.push(CoverageCheck {
        name: "version_within_census".to_string(),
        ok: !newer,
        level: "info".to_string(),
        detail: format!(
            "数据最高版本 {}，登记表普查版本 {}",
            if rep.max_version.is_empty() {
                "-"
            } else {
                &rep.max_version
            },
            rep.census_version
        ),
        examples: Vec::new(),
    });
    rep
}

// ===========================================================================
// 2. Antigravity coverage census (CLI 1.6.1 / ACP 1.6.1 / App 2.42.0)
// ===========================================================================

fn agy_lookup(dim: &str, val: &str) -> (&'static str, &'static str) {
    match (dim, val) {
        (
            "db.table",
            "steps" | "gen_metadata" | "trajectory_metadata_blob" | "parent_references",
        ) => (HANDLED, "核心会话表"),
        (
            "db.table",
            "trajectory_meta" | "executor_metadata" | "battle_mode_infos",
        ) => (IGNORED, "非计量元数据表"),
        (
            "summaries.table",
            "conversation_summaries" | "conversation_parents",
        ) => (HANDLED, "会话目录与父指针表"),
        (
            "summaries.table",
            "summarystore_meta"
            | "search_schema_version"
            | "conversations_fts"
            | "conversations_fts_data"
            | "conversations_fts_idx"
            | "conversations_fts_content"
            | "conversations_fts_docsize"
            | "conversations_fts_config",
        ) => (IGNORED, "全文索引表"),
        ("step_type", "14" | "15" | "132" | "23") => (HANDLED, "核心步骤类型"),
        ("step_type", "101" | "90" | "17") => (IGNORED, "非计量步骤类型"),
        ("status", "3" | "5") => (HANDLED, "完成状态"),
        ("status", "8" | "6" | "7") => (IGNORED, "瞬态/生成失败状态"),
        ("status.132", "3" | "5" | "7" | "4" | "6" | "2" | "1" | "9") => {
            (HANDLED, "结果裁决状态")
        }
        ("gen.field", "4" | "19") => (HANDLED, "usage 与模型名"),
        (
            "gen.field",
            "1" | "2" | "3" | "8" | "9" | "10" | "11" | "12" | "14" | "16" | "17" | "20" | "21",
        ) => (IGNORED, "生成请求元数据"),
        ("gen.usage", "2" | "3" | "5" | "7" | "9") => (HANDLED, "计费与去重 usage 字段"),
        ("gen.usage", "10" | "1" | "6" | "8" | "11" | "12") => (IGNORED, "子集或辅助标识字段"),
        _ => (UNKNOWN, "未登记：reader 未处理，需判断是否影响指标"),
    }
}

fn agy_tool_status(name: &str, mcp_servers: &HashSet<String>) -> (&'static str, String) {
    let mapped = antigravity::map_static_tool(name);
    if mapped != name {
        return (HANDLED, format!("映射为 {mapped}"));
    }
    if name == "call_mcp_tool" {
        return (HANDLED, "MCP 网关 → mcp__<server>__<tool>".to_string());
    }
    if name == "swarm" {
        return (HANDLED, "action=add → Task；其余原名".to_string());
    }
    if matches!(
        name,
        "manage_task"
            | "read_board"
            | "post_message"
            | "swarm_wait"
            | "webview_browser"
            | "enter_plan_mode"
            | "exit_plan_mode"
            | "schedule"
            | "send_message"
            | "manage_subagents"
            | "define_subagent"
            | "list_plugin_accounts"
            | "search_marketplace"
            | "finish"
            | "update_focus"
            | "update_steps"
            | "run_workflow"
    ) {
        return (HANDLED, "原名计入工具画像（非读写类）".to_string());
    }
    if name.starts_with("mcp_") {
        let canon = antigravity::canon_tool(name, "", mcp_servers);
        if canon != name {
            return (HANDLED, format!("MCP → {canon}"));
        }
        return (
            UNKNOWN,
            "MCP server 边界未知（原名计入）".to_string(),
        );
    }
    (
        UNKNOWN,
        "未登记工具：若是写文件类会漏计 LOC，需判断".to_string(),
    )
}

fn agy_log_version(root: &Path) -> String {
    let mut candidates: Vec<PathBuf> = Vec::new();
    let log_dir = root.join("log");
    if let Ok(rd) = fs::read_dir(&log_dir) {
        let mut logs: Vec<PathBuf> = rd
            .flatten()
            .map(|e| e.path())
            .filter(|p| p.extension().and_then(|x| x.to_str()) == Some("log"))
            .collect();
        logs.sort();
        let skip = logs.len().saturating_sub(5);
        candidates.extend(logs.into_iter().skip(skip));
    }
    let default_desktop = home_dir().join(".gemini").join("antigravity");
    if fs::canonicalize(root).ok() == fs::canonicalize(&default_desktop).ok()
        && default_desktop.exists()
    {
        let electron_log = if cfg!(target_os = "windows") {
            std::env::var_os("APPDATA")
                .map(PathBuf::from)
                .map(|p| p.join("Antigravity").join("logs").join("language_server.log"))
        } else if cfg!(target_os = "macos") {
            Some(
                home_dir()
                    .join("Library")
                    .join("Application Support")
                    .join("Antigravity")
                    .join("logs")
                    .join("language_server.log"),
            )
        } else {
            Some(
                home_dir()
                    .join(".config")
                    .join("Antigravity")
                    .join("logs")
                    .join("language_server.log"),
            )
        };
        if let Some(lp) = electron_log.filter(|p| p.is_file()) {
            candidates.push(lp);
        }
    }

    let mut best = String::new();
    for f in candidates {
        let Ok(file) = File::open(&f) else {
            continue;
        };
        let reader = BufReader::new(file);
        for line in reader.lines().take(40).flatten() {
            if let Some(caps) = AGY_LOG_VER_RE.captures(&line) {
                if let Some(m) = caps.get(1) {
                    if vkey(m.as_str()) > vkey(&best) {
                        best = m.as_str().to_string();
                    }
                }
            }
        }
    }
    best
}

fn find_proto_bytes<'a>(fields: &[(u64, u8, ProtoVal<'a>)], num: u64) -> Option<&'a [u8]> {
    for (f, _, val) in fields {
        if *f == num {
            if let ProtoVal::Bytes(b) = val {
                return Some(*b);
            }
            return None;
        }
    }
    None
}

pub fn antigravity_coverage(
    roots: Option<&[PathBuf]>,
    cross_check_reader: bool,
) -> CoverageReport {
    let owned_roots;
    let rlist: &[PathBuf] = match roots {
        Some(r) => r,
        None => {
            owned_roots = antigravity_roots();
            &owned_roots
        }
    };

    let census_str = "antigravity 2.42.0 / antigravity-acp 1.6.1 / antigravity-cli 1.6.1";
    let mut rep = CoverageReport::new("antigravity", census_str);
    let mut tally = Tally::default();
    let mut versions: BTreeMap<String, String> = BTreeMap::new();
    let mut split_bad = Vec::new();
    let mut uuid_prompts = Vec::new();
    let mut reader_mismatch = Vec::new();
    let mut compaction_no_usage = Vec::new();
    let mut gen_no_id = Vec::new();
    let (mut n_split, mut n_uuid, mut n_empty14, mut n_comp_nouse, mut n_gen_noid) =
        (0usize, 0usize, 0usize, 0usize, 0usize);
    let mut all_cids: HashSet<String> = HashSet::new();
    let mut parents: HashMap<String, String> = HashMap::new();
    let mut tool_where: HashMap<String, String> = HashMap::new();
    let mut tool_servers: HashMap<String, HashSet<String>> = HashMap::new();

    for root in rlist {
        let name = root
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default();
        let v = agy_log_version(root);
        if !v.is_empty() {
            let entry = versions.entry(name).or_default();
            if vkey(&v) > vkey(entry) {
                *entry = v;
            }
        }
        let sp = root.join("conversation_summaries.db");
        if sp.is_file() {
            if let Ok(c) = antigravity::connect_ro(&sp) {
                if let Ok(mut stmt) =
                    c.prepare("select name from sqlite_master where type='table'")
                {
                    if let Ok(rows) = stmt.query_map([], |r| r.get::<_, String>(0)) {
                        for t in rows.flatten() {
                            tally.add_str("summaries.table", &t, "", &sp.to_string_lossy());
                        }
                    }
                }
            }
            parents.extend(antigravity::summaries_parents(root));
        }

        let conv_dir = root.join("conversations");
        let Ok(rd) = fs::read_dir(&conv_dir) else {
            continue;
        };
        let mut dbs: Vec<PathBuf> = rd
            .flatten()
            .map(|e| e.path())
            .filter(|p| p.extension().and_then(|x| x.to_str()) == Some("db"))
            .collect();
        dbs.sort();

        for db in dbs {
            if let Some(stem) = db.file_stem().and_then(|s| s.to_str()) {
                all_cids.insert(stem.to_string());
            }
            rep.files += 1;
            let Ok(conn) = antigravity::connect_ro(&db) else {
                rep.bad_json += 1;
                continue;
            };
            if let Ok(mut stmt) = conn.prepare("select name from sqlite_master where type='table'")
            {
                if let Ok(rows) = stmt.query_map([], |r| r.get::<_, String>(0)) {
                    for t in rows.flatten() {
                        tally.add_str("db.table", &t, "", &db.to_string_lossy());
                    }
                }
            }

            let mut servers: HashSet<String> = HashSet::new();
            if let Ok(mut stmt) = conn.prepare("select idx, data from gen_metadata") {
                if let Ok(rows) = stmt.query_map([], |r| {
                    Ok((r.get::<_, i64>(0)?, r.get::<_, Option<Vec<u8>>>(1)?))
                }) {
                    for (gidx, data_opt) in rows.flatten() {
                        let Some(data) = data_opt.filter(|b| !b.is_empty()) else {
                            continue;
                        };
                        servers.extend(antigravity::mcp_servers_in(&data));
                        let top = antigravity::parse_proto_fields(&data);
                        let Some(inner) = find_proto_bytes(&top, 1) else {
                            continue;
                        };
                        let ifs = antigravity::parse_proto_fields(inner);
                        let where_g = format!("{}:gen#{gidx}", db.display());
                        let seen_fns: HashSet<u64> = ifs.iter().map(|(f, _, _)| *f).collect();
                        for fn_num in seen_fns {
                            tally.add_str("gen.field", &fn_num.to_string(), "", &where_g);
                        }
                        let Some(ub) = find_proto_bytes(&ifs, 4) else {
                            continue;
                        };
                        let uf = antigravity::parse_proto_fields(ub);
                        let seen_ufns: HashSet<u64> = uf.iter().map(|(f, _, _)| *f).collect();
                        for fn_num in seen_ufns {
                            tally.add_str("gen.usage", &fn_num.to_string(), "", &where_g);
                        }
                        let mut g: HashMap<u64, u64> = HashMap::new();
                        for (fn_num, _, val) in &uf {
                            if let ProtoVal::Varint(v) = val {
                                g.insert(*fn_num, *v);
                            }
                        }
                        if let Some(&reply) = g.get(&10) {
                            let out_v = g.get(&3).copied().unwrap_or(0);
                            let think_v = g.get(&9).copied().unwrap_or(0);
                            if out_v != think_v + reply {
                                n_split += 1;
                                if split_bad.len() < EXAMPLES_PER_ISSUE {
                                    split_bad.push(format!(
                                        "{where_g} out={out_v} think={think_v} reply={reply}"
                                    ));
                                }
                            }
                        }
                        let has_tok = g.get(&2).copied().unwrap_or(0) > 0
                            || g.get(&3).copied().unwrap_or(0) > 0
                            || g.get(&5).copied().unwrap_or(0) > 0;
                        if has_tok && find_proto_bytes(&uf, 7).is_none() {
                            n_gen_noid += 1;
                            if gen_no_id.len() < EXAMPLES_PER_ISSUE {
                                gen_no_id.push(where_g);
                            }
                        }
                    }
                }
            }

            let mut calls15: Vec<String> = Vec::new();
            let mut echo132: HashSet<String> = HashSet::new();
            if let Ok(mut stmt) = conn.prepare(
                "select idx, step_type, status, step_payload from steps order by idx",
            ) {
                if let Ok(rows) = stmt.query_map([], |r| {
                    Ok((
                        r.get::<_, i64>(0)?,
                        r.get::<_, i64>(1)?,
                        r.get::<_, i64>(2)?,
                        r.get::<_, Option<Vec<u8>>>(3)?,
                    ))
                }) {
                    for (idx, st, status, pl_opt) in rows.flatten() {
                        rep.lines += 1;
                        let where_s = format!("{}:step#{idx}", db.display());
                        tally.add_str("step_type", &st.to_string(), "", &where_s);
                        tally.add_str(
                            if st == 132 { "status.132" } else { "status" },
                            &status.to_string(),
                            "",
                            &where_s,
                        );
                        let Some(payload) = pl_opt.filter(|b| !b.is_empty()) else {
                            continue;
                        };
                        if st == 15 {
                            for (tn, _args, cid) in antigravity::extract_tool_calls(Some(&payload))
                            {
                                calls15.push(cid);
                                if !tn.is_empty() {
                                    tally.add_str("tool", &tn, "", &where_s);
                                    tool_where.entry(tn.clone()).or_insert_with(|| where_s.clone());
                                    tool_servers
                                        .entry(tn)
                                        .or_default()
                                        .extend(servers.iter().cloned());
                                }
                            }
                        } else if st == 132 {
                            let (tn, _args, cid) = antigravity::extract_result_call(Some(&payload));
                            if !tn.is_empty() && !cid.is_empty() {
                                echo132.insert(cid);
                                if !tool_where.contains_key(&tn) {
                                    tally.add_str("tool", &tn, "", &where_s);
                                    tool_where.insert(tn.clone(), where_s.clone());
                                }
                                tool_servers
                                    .entry(tn)
                                    .or_default()
                                    .extend(servers.iter().cloned());
                            }
                        } else if st == 14 {
                            let txt = antigravity::extract_user_text(Some(&payload));
                            if txt.is_empty() {
                                n_empty14 += 1;
                            } else if UUID_RE.is_match(&txt) {
                                n_uuid += 1;
                                if uuid_prompts.len() < EXAMPLES_PER_ISSUE {
                                    uuid_prompts.push(format!("{where_s} {txt}"));
                                }
                            }
                        } else if st == 23 {
                            let pfields = antigravity::parse_proto_fields(&payload);
                            let has_5_28 = find_proto_bytes(&pfields, 5)
                                .and_then(|f5| {
                                    find_proto_bytes(&antigravity::parse_proto_fields(f5), 28)
                                })
                                .is_some();
                            if !has_5_28 {
                                n_comp_nouse += 1;
                                if compaction_no_usage.len() < EXAMPLES_PER_ISSUE {
                                    compaction_no_usage.push(format!("{where_s} status={status}"));
                                }
                            }
                        }
                    }
                }
            }
            drop(conn);

            if cross_check_reader {
                let c15_ids: HashSet<String> =
                    calls15.iter().filter(|c| !c.is_empty()).cloned().collect();
                let extra_echo = echo132.difference(&c15_ids).count();
                let expect = calls15.len() + extra_echo;
                let got: usize = antigravity::aggregate_single(&db)
                    .tool_calls
                    .values()
                    .map(|&v| v.max(0) as usize)
                    .sum();
                if got != expect {
                    reader_mismatch.push(format!(
                        "{} reader={got} 独立计数={expect}",
                        db.display()
                    ));
                }
            }
        }
    }

    for ((dim, value), cnt) in tally.sorted_items() {
        let (status, note) = if dim == "tool" {
            let empty_srv = HashSet::new();
            let srvs = tool_servers.get(&value).unwrap_or(&empty_srv);
            let (st, nt) = agy_tool_status(&value, srvs);
            (st, nt)
        } else {
            let (st, nt) = agy_lookup(&dim, &value);
            (st, nt.to_string())
        };
        let example = if status == UNKNOWN || status == UNEXPECTED {
            tally
                .where_map
                .get(&(dim.clone(), value.clone()))
                .cloned()
                .unwrap_or_default()
        } else {
            String::new()
        };
        rep.entries.push(CoverageEntry {
            dim,
            value,
            count: cnt,
            status: status.to_string(),
            note,
            min_version: String::new(),
            max_version: String::new(),
            example,
        });
    }

    let mut orphans: Vec<String> = parents
        .iter()
        .filter(|(c, p)| all_cids.contains(*c) && !all_cids.contains(*p))
        .map(|(c, _)| c.clone())
        .collect();
    orphans.sort();
    rep.max_version = if versions.is_empty() {
        "-".to_string()
    } else {
        versions
            .iter()
            .map(|(k, v)| format!("{k} {v}"))
            .collect::<Vec<_>>()
            .join(" / ")
    };

    rep.checks.push(CoverageCheck {
        name: "output_equals_thinking_plus_reply".to_string(),
        ok: n_split == 0,
        level: "warn".to_string(),
        detail: format!("usage 输出 ≠ 思考 + 回复 {n_split} 次"),
        examples: split_bad,
    });
    rep.checks.push(CoverageCheck {
        name: "prompt_text_not_metadata".to_string(),
        ok: n_uuid == 0,
        level: "warn".to_string(),
        detail: format!("提问正文是纯 UUID {n_uuid} 条"),
        examples: uuid_prompts,
    });
    if cross_check_reader {
        rep.checks.push(CoverageCheck {
            name: "reader_tool_calls_match".to_string(),
            ok: reader_mismatch.is_empty(),
            level: "warn".to_string(),
            detail: format!(
                "reader 工具调用数与独立计数不符的会话库 {} 个",
                reader_mismatch.len()
            ),
            examples: reader_mismatch
                .into_iter()
                .take(EXAMPLES_PER_ISSUE)
                .collect(),
        });
    }
    rep.checks.extend([
        CoverageCheck {
            name: "prompt_text_present".to_string(),
            ok: true,
            level: "info".to_string(),
            detail: format!("无正文的用户步骤 {n_empty14} 条"),
            examples: Vec::new(),
        },
        CoverageCheck {
            name: "compaction_has_usage".to_string(),
            ok: n_comp_nouse == 0,
            level: "info".to_string(),
            detail: format!("压缩步骤无用量（5.28 缺失）{n_comp_nouse} 次"),
            examples: compaction_no_usage,
        },
        CoverageCheck {
            name: "gen_usage_has_response_id".to_string(),
            ok: n_gen_noid == 0,
            level: "info".to_string(),
            detail: format!("有用量但无响应 id 的生成 {n_gen_noid} 条"),
            examples: gen_no_id,
        },
        CoverageCheck {
            name: "subagent_parent_exists".to_string(),
            ok: orphans.is_empty(),
            level: "info".to_string(),
            detail: format!("父会话库缺失的子代理 {} 个", orphans.len()),
            examples: orphans.into_iter().take(EXAMPLES_PER_ISSUE).collect(),
        },
        CoverageCheck {
            name: "version_within_census".to_string(),
            ok: true,
            level: "info".to_string(),
            detail: format!("各端版本 {}，普查版本 {}", rep.max_version, rep.census_version),
            examples: Vec::new(),
        },
    ]);
    rep
}

// ===========================================================================
// 3. Codex coverage census
// ===========================================================================

fn codex_lookup(dim: &str, val: &str) -> (&'static str, &'static str) {
    match (dim, val) {
        (
            "type",
            "session_meta"
            | "turn_context"
            | "event_msg"
            | "response_item"
            | "token_usage_record"
            | "compacted",
        ) => (HANDLED, "核心 rollout 行类型"),
        (
            "type",
            "ghost_snapshot" | "turn_diff" | "list_mcp_templates" | "world_state"
            | "inter_agent_communication_metadata",
        ) => (IGNORED, "非计量快照/目录行"),
        (
            "event",
            "user_message"
            | "task_started"
            | "turn_started"
            | "task_complete"
            | "turn_complete"
            | "turn_aborted"
            | "context_compacted"
            | "web_search_end"
            | "patch_apply_end"
            | "token_count"
            | "thread_settings_applied",
        ) => (HANDLED, "核心运行时事件"),
        (
            "event",
            "item_completed"
            | "agent_message"
            | "agent_reasoning"
            | "agent_reasoning_delta"
            | "agent_message_delta"
            | "exec_command_begin"
            | "exec_command_end"
            | "exec_command_output_delta"
            | "exec_output_delta"
            | "patch_apply_begin"
            | "web_search_begin"
            | "turn_aborted_notification"
            | "task_complete_notification",
        ) => (IGNORED, "镜像/流式增量事件"),
        (
            "item",
            "message"
            | "function_call"
            | "function_call_output"
            | "custom_tool_call"
            | "custom_tool_call_output"
            | "local_shell_call"
            | "reasoning"
            | "web_search_call",
        ) => (HANDLED, "模型输出项"),
        ("event", "thread_goal_updated") => (IGNORED, "目标状态更新，无独立用量"),
        ("injection", "agent.goal_objective") => (IGNORED, "目标上下文注入，无工具调用"),
        ("item", "local_shell_call_output") => (HANDLED, "本地命令结果"),
        ("item", "additional_tools" | "item_reference" | "ghost_snapshot" | "agent_message") => {
            (IGNORED, "非工具调用项")
        }
        ("role", "user" | "assistant") => (HANDLED, "对话角色"),
        ("role", "developer" | "system") => (IGNORED, "系统前导角色"),
        (
            "usage",
            "input_tokens"
            | "cached_input_tokens"
            | "cache_write_input_tokens"
            | "output_tokens"
            | "reasoning_output_tokens",
        ) => (HANDLED, "差分计费分量"),
        ("usage", "total_tokens" | "model_context_window") => (IGNORED, "合计或窗口字段"),
        ("token_count", "info" | "rate_limits" | "type") => (HANDLED, "token_count 顶层键"),
        _ => (UNKNOWN, "未登记：reader 未处理，需判断是否影响指标"),
    }
}

fn codex_tool_status(name: &str) -> (&'static str, String) {
    if matches!(
        name,
        "wait" | "send_message" | "spawn_agent" | "list_agents" | "followup_task"
            | "send_message_to_user_async"
    ) {
        return (HANDLED, "协作工具按原名统计，代码变更由实际执行会话回放".into());
    }
    if matches!(
        name,
        "exec" | "exec_command" | "shell_command" | "local_shell_call"
    ) {
        return (HANDLED, "shell 命令经 classify_tool 分派".to_string());
    }
    let (mapped, _) = codex::classify_tool(name, None);
    if mapped != name {
        return (HANDLED, format!("映射为 {mapped}"));
    }
    if matches!(
        name,
        "Read"
            | "Edit"
            | "Write"
            | "Grep"
            | "Glob"
            | "Bash"
            | "WebSearch"
            | "WebFetch"
            | "TodoWrite"
            | "AskUserQuestion"
    ) {
        return (HANDLED, "原名即规范名".to_string());
    }
    if name.starts_with("mcp__") || name.starts_with("mcp_") {
        return (IGNORED, "MCP 原名计入工具画像".to_string());
    }
    (
        UNKNOWN,
        "未登记工具：若是写文件类会漏计 LOC，需判断".to_string(),
    )
}

pub fn codex_coverage(files: Option<&[PathBuf]>, cross_check_reader: bool) -> CoverageReport {
    let owned;
    let flist: &[PathBuf] = match files {
        Some(f) => f,
        None => {
            owned = codex::discover_sessions();
            &owned
        }
    };
    let mut rep = CoverageReport::new("codex", CODEX_CENSUS_VERSION);
    let mut tally = Tally::default();

    let mut orphan_results = Vec::new();
    let mut pending_calls = Vec::new();
    let mut total_resets = Vec::new();
    let mut token_mismatch = Vec::new();
    let mut reader_mismatch = Vec::new();
    let mut no_session_meta = Vec::new();
    let (mut n_orphan, mut n_pending, mut n_reset, mut n_tok_bad) =
        (0usize, 0usize, 0usize, 0usize);
    let mut thread_ids: HashSet<String> = HashSet::new();
    let mut parents: HashMap<String, String> = HashMap::new();

    const TOK_KEYS: [&str; 5] = [
        "input_tokens",
        "cached_input_tokens",
        "cache_write_input_tokens",
        "output_tokens",
        "reasoning_output_tokens",
    ];

    for path in flist {
        rep.files += 1;
        let Some(mut reader) = codex::open_reader(path) else {
            continue;
        };
        let mut uses: HashMap<String, String> = HashMap::new();
        let mut results: HashSet<String> = HashSet::new();
        let mut prev_total = [0i64; 5];
        let mut expect = [0i64; 5];
        let mut saw_meta = false;
        let mut ver = String::new();
        let mut history_start = 0;
        let first_line = rep.lines + 1;

        let mut buf = Vec::new();
        let mut ln = 0usize;
        loop {
            buf.clear();
            let Ok(n) = reader.read_until(b'\n', &mut buf) else {
                rep.bad_json += 1;
                break;
            };
            if n == 0 {
                break;
            }
            ln += 1;
            let Some(o) = rep.parse_line(&buf) else {
                continue;
            };
            let ordinal = (rep.lines - first_line) as u64;
            if ordinal == 0 {
                history_start = codex::child_history_start(&o);
            }
            // Census every raw type, but compare only the child's own work.
            let inherited = ordinal > 0 && ordinal < history_start;
            let Some(obj) = o.as_object() else {
                continue;
            };
            let where_loc = format!("{}:{ln}", path.display());
            let typ_val = obj.get("type");
            let typ = typ_val.and_then(|v| v.as_str()).unwrap_or("");
            tally.add_val("type", typ_val, &ver, &where_loc);
            let Some(pl) = obj.get("payload").and_then(|v| v.as_object()) else {
                continue;
            };
            if typ == "session_meta" && !inherited {
                saw_meta = true;
                if let Some(cv) = pl.get("cli_version").and_then(|v| v.as_str()) {
                    ver = cv.to_string();
                    if !ver.is_empty() && vkey(&ver) > vkey(&rep.max_version) {
                        rep.max_version = ver.clone();
                    }
                }
                let tid = pl
                    .get("id")
                    .and_then(|v| v.as_str())
                    .or_else(|| pl.get("session_id").and_then(|v| v.as_str()))
                    .unwrap_or("");
                if !tid.is_empty() {
                    thread_ids.insert(tid.to_string());
                    if let Some(par) = codex::parent_thread_id_of(obj.get("payload")) {
                        parents.insert(tid.to_string(), par);
                    }
                }
            }
            if typ == "event_msg" {
                let ev_t = pl.get("type");
                tally.add_val("event", ev_t, &ver, &where_loc);
                if ev_t.and_then(|v| v.as_str()) == Some("token_count") {
                    for k in pl.keys() {
                        if k != "type" {
                            tally.add_str("token_count", k, &ver, &where_loc);
                        }
                    }
                    if let Some(info) = pl.get("info").and_then(|v| v.as_object()) {
                        if let Some(last) = info.get("last_token_usage").and_then(|v| v.as_object())
                        {
                            for uk in last.keys() {
                                tally.add_str("usage", uk, &ver, &where_loc);
                            }
                        }
                        if let Some(total) =
                            info.get("total_token_usage").and_then(|v| v.as_object())
                        {
                            for uk in total.keys() {
                                tally.add_str("usage", uk, &ver, &where_loc);
                            }
                            if inherited {
                                continue;
                            }
                            let mut cur = [0i64; 5];
                            let mut delta = [0i64; 5];
                            for (idx_k, k) in TOK_KEYS.iter().enumerate() {
                                cur[idx_k] = total.get(*k).map_or(0, as_int);
                                delta[idx_k] = cur[idx_k] - prev_total[idx_k];
                            }
                            prev_total = cur;
                            if delta.iter().all(|&d| d >= 0) {
                                for idx_k in 0..5 {
                                    expect[idx_k] += delta[idx_k];
                                }
                            } else {
                                n_reset += 1;
                                if total_resets.len() < EXAMPLES_PER_ISSUE {
                                    total_resets.push(where_loc.clone());
                                }
                                if let Some(last) =
                                    info.get("last_token_usage").and_then(|v| v.as_object())
                                {
                                    for (idx_k, k) in TOK_KEYS.iter().enumerate() {
                                        expect[idx_k] += last.get(*k).map_or(0, as_int);
                                    }
                                }
                            }
                        } else if let Some(last) =
                            info.get("last_token_usage").and_then(|v| v.as_object())
                        {
                            if inherited {
                                continue;
                            }
                            for (idx_k, k) in TOK_KEYS.iter().enumerate() {
                                expect[idx_k] += last.get(*k).map_or(0, as_int);
                            }
                        }
                    }
                }
                continue;
            }
            if typ == "token_usage_record" {
                if let Some(us) = pl.get("usage").and_then(|v| v.as_object()) {
                    for uk in us.keys() {
                        tally.add_str("usage", uk, &ver, &where_loc);
                    }
                }
                continue;
            }
            if typ != "response_item" {
                continue;
            }
            let pt_val = pl.get("type");
            let pt = pt_val.and_then(|v| v.as_str()).unwrap_or("");
            tally.add_val("item", pt_val, &ver, &where_loc);
            if pt == "message" {
                tally.add_val("role", pl.get("role"), &ver, &where_loc);
            } else if matches!(
                pt,
                "function_call" | "custom_tool_call" | "local_shell_call"
            ) {
                let cid = pl
                    .get("call_id")
                    .and_then(|v| v.as_str())
                    .or_else(|| pl.get("id").and_then(|v| v.as_str()))
                    .unwrap_or("");
                let nm = if pt == "local_shell_call" {
                    "local_shell_call"
                } else {
                    pl.get("name").and_then(|v| v.as_str()).unwrap_or("")
                };
                if !nm.is_empty() {
                    tally.add_str("tool", nm, &ver, &where_loc);
                }
                if !inherited && !cid.is_empty() {
                    uses.insert(
                        cid.to_string(),
                        if nm.is_empty() { pt } else { nm }.to_string(),
                    );
                }
            } else if pt == "function_call_output" && codex::is_goal_injection(pl) {
                tally.add_str("injection", "agent.goal_objective", &ver, &where_loc);
            } else if matches!(pt, "function_call_output" | "custom_tool_call_output" | "local_shell_call_output") {
                let cid = pl
                    .get("call_id")
                    .and_then(|v| v.as_str())
                    .or_else(|| pl.get("id").and_then(|v| v.as_str()))
                    .unwrap_or("");
                if !inherited && !cid.is_empty() {
                    results.insert(cid.to_string());
                }
            }
        }

        if !saw_meta {
            no_session_meta.push(path.to_string_lossy().into_owned());
        }
        let use_ids: HashSet<String> = uses.keys().cloned().collect();
        let orphans_n = results.difference(&use_ids).count();
        let pend_n = use_ids.difference(&results).count();
        n_orphan += orphans_n;
        n_pending += pend_n;
        if orphans_n > 0 && orphan_results.len() < EXAMPLES_PER_ISSUE {
            orphan_results.push(format!("{} ×{orphans_n}", path.display()));
        }
        if pend_n > 0 && pending_calls.len() < 10 {
            pending_calls.push(format!("{} ×{pend_n}", path.display()));
        }

        if cross_check_reader {
            let u = codex::aggregate_single(path);
            let got_calls: usize = u.tool_calls.values().map(|&v| v.max(0) as usize).sum();
            if got_calls != uses.len() {
                reader_mismatch.push(format!(
                    "{} reader={got_calls} 独立计数={}",
                    path.display(),
                    uses.len()
                ));
            }
            let got_tok = (
                u.input_tokens,
                u.cache_read_input_tokens,
                u.cache_creation_input_tokens,
                u.output_tokens,
                u.reasoning_output_tokens,
            );
            let exp_net = (
                (expect[0] - expect[1] - expect[2]).max(0),
                expect[1],
                expect[2],
                expect[3],
                expect[4],
            );
            if got_tok != exp_net {
                n_tok_bad += 1;
                if token_mismatch.len() < EXAMPLES_PER_ISSUE {
                    token_mismatch.push(format!(
                        "{} reader={got_tok:?} 独立重放={exp_net:?}",
                        path.display()
                    ));
                }
            }
        }
    }

    for ((dim, value), cnt) in tally.sorted_items() {
        let (min_version, max_version) = tally
            .vrange
            .remove(&(dim.clone(), value.clone()))
            .unwrap_or_default();
        let (status, note) = if dim == "tool" {
            codex_tool_status(&value)
        } else {
            let (st, nt) = codex_lookup(&dim, &value);
            (st, nt.to_string())
        };
        let example = if status == UNKNOWN || status == UNEXPECTED {
            tally
                .where_map
                .get(&(dim.clone(), value.clone()))
                .cloned()
                .unwrap_or_default()
        } else {
            String::new()
        };
        rep.entries.push(CoverageEntry {
            dim,
            value,
            count: cnt,
            status: status.to_string(),
            note,
            min_version,
            max_version,
            example,
        });
    }

    let mut missing_parent: Vec<String> = parents
        .iter()
        .filter(|(_, p)| !thread_ids.contains(*p))
        .map(|(tid, p)| format!("{tid} → 父 {p}"))
        .collect();
    missing_parent.sort();

    rep.checks.push(CoverageCheck {
        name: "tool_results_have_calls".to_string(),
        ok: n_orphan == 0,
        level: "warn".to_string(),
        detail: format!("找不到对应调用的工具结果 {n_orphan} 个"),
        examples: orphan_results,
    });
    rep.checks.push(CoverageCheck {
        name: "calls_have_results".to_string(),
        ok: n_pending == 0,
        level: "info".to_string(),
        detail: format!("没有结果的工具调用 {n_pending} 个"),
        examples: pending_calls,
    });
    if cross_check_reader {
        rep.checks.push(CoverageCheck {
            name: "reader_tool_calls_match".to_string(),
            ok: reader_mismatch.is_empty(),
            level: "warn".to_string(),
            detail: format!(
                "reader 工具调用数与独立计数不符的文件 {} 个",
                reader_mismatch.len()
            ),
            examples: reader_mismatch
                .into_iter()
                .take(EXAMPLES_PER_ISSUE)
                .collect(),
        });
    }
    let newer = rep.newer_than_census();
    rep.checks.extend([
        CoverageCheck {
            name: "total_token_usage_monotonic".to_string(),
            ok: n_reset == 0,
            level: "info".to_string(),
            detail: format!("total_token_usage 回退/重置 {n_reset} 次"),
            examples: total_resets,
        },
        CoverageCheck {
            name: "reader_tokens_match".to_string(),
            ok: n_tok_bad == 0,
            level: "warn".to_string(),
            detail: format!("reader Token 累计与独立差分重放不符的文件 {n_tok_bad} 个"),
            examples: token_mismatch,
        },
        CoverageCheck {
            name: "session_meta_present".to_string(),
            ok: no_session_meta.is_empty(),
            level: "info".to_string(),
            detail: format!("无 session_meta 头的文件 {} 个", no_session_meta.len()),
            examples: no_session_meta
                .into_iter()
                .take(EXAMPLES_PER_ISSUE)
                .collect(),
        },
        CoverageCheck {
            name: "subagent_parent_exists".to_string(),
            ok: missing_parent.is_empty(),
            level: "info".to_string(),
            detail: format!("父线程 rollout 缺失的子代理 {} 个", missing_parent.len()),
            examples: missing_parent
                .into_iter()
                .take(EXAMPLES_PER_ISSUE)
                .collect(),
        },
        CoverageCheck {
            name: "version_within_census".to_string(),
            ok: !newer,
            level: "info".to_string(),
            detail: format!(
                "数据最高版本 {}，普查版本 {}",
                if rep.max_version.is_empty() {
                    "-"
                } else {
                    &rep.max_version
                },
                rep.census_version
            ),
            examples: Vec::new(),
        },
    ]);
    rep
}

// ===========================================================================
// 4. omp & Pi coverage census (19.7.0)
// ===========================================================================

fn omp_pi_lookup(dim: &str, val: &str) -> (&'static str, &'static str) {
    match (dim, val) {
        (
            "type",
            "session"
            | "title"
            | "title_change"
            | "model_change"
            | "thinking_level_change"
            | "message"
            | "compaction"
            | "mode_change",
        ) => (HANDLED, "核心会话事件"),
        (
            "type",
            "model_usage"
            | "usage"
            | "branch_summary"
            | "custom"
            | "custom_message"
            | "session_init"
            | "service_tier_change"
            | "ttsr_injection"
            | "credential_pin",
        ) => (IGNORED, "辅助用量或非计量事件"),
        ("role", "user" | "assistant" | "toolResult") => (HANDLED, "核心消息角色"),
        ("role", "developer" | "custom") => (IGNORED, "内部上下文角色"),
        ("block.assistant", "thinking" | "toolCall") => (HANDLED, "助手块"),
        ("block.assistant", "text") => (IGNORED, "回复正文"),
        ("block.user", "text" | "image" | "image_url" | "input_image") => (HANDLED, "用户块"),
        (
            "usage",
            "input"
            | "output"
            | "cacheRead"
            | "cacheWrite"
            | "cacheWrite1h"
            | "totalTokens"
            | "cost"
            | "reasoning"
            | "reasoningTokens",
        ) => (HANDLED, "usage 计费分量"),
        ("usage.cost", "total") => (HANDLED, "会话自报总成本"),
        (
            "usage.cost",
            "input" | "output" | "cacheRead" | "cacheWrite" | "cacheWrite1h",
        ) => (IGNORED, "成本分项"),
        ("stop_reason", "aborted" | "error") => (HANDLED, "中断/错误信号"),
        (
            "stop_reason",
            "stop" | "toolUse" | "length" | "end_turn" | "max_tokens" | "content_filter" | "pause",
        ) => (IGNORED, "常规结束原因"),
        ("snapshot", "promptTokens") => (HANDLED, "峰值输入"),
        (
            "snapshot",
            "nonMessageTokens" | "toolSchemaTokens" | "compactionEpoch",
        ) => (IGNORED, "上下文构成分量"),
        ("service_tier", "null") => (IGNORED, "默认档位"),
        ("mode", "plan") => (HANDLED, "计划模式"),
        ("mode", "plan_paused" | "none") => (IGNORED, "退出计划模式"),
        _ => (UNKNOWN, "未登记：reader 未处理，需判断是否影响指标"),
    }
}

fn omp_tool_status(name: &str) -> (&'static str, String) {
    let mapped = omp::classify_omp_tool(name);
    if mapped != name {
        return (HANDLED, format!("映射为 {mapped}"));
    }
    if matches!(
        name,
        "Read"
            | "Write"
            | "Edit"
            | "Grep"
            | "Glob"
            | "Bash"
            | "Agent"
            | "AskUserQuestion"
            | "ListAgents"
            | "EnterPlanMode"
            | "ExitPlanMode"
            | "advise"
            | "hub"
            | "yield"
            | "wait"
            | "browser"
            | "editor_query"
    ) {
        return (HANDLED, "规范名或内部编排工具".to_string());
    }
    if name.chars().any(char::is_whitespace) {
        return (HANDLED, "非法空格工具名原名计数".to_string());
    }
    if name.starts_with("mcp") {
        return (IGNORED, "MCP 原名计入工具画像".to_string());
    }
    (
        UNKNOWN,
        "未登记工具：若是写文件类会漏计 LOC，需判断".to_string(),
    )
}

pub fn omp_pi_coverage(
    files: &[PathBuf],
    source: &str,
    census_version: &str,
    cross_check_reader: bool,
) -> CoverageReport {
    let mut rep = CoverageReport::new(source, census_version);
    let mut tally = Tally::default();

    let mut orphan_results = Vec::new();
    let mut pending_calls = Vec::new();
    let mut total_bad = Vec::new();
    let mut reasoning_over = Vec::new();
    let mut no_session = Vec::new();
    let mut zero_usage = Vec::new();
    let mut reader_mismatch = Vec::new();
    let (mut n_orphan, mut n_pending, mut n_total_bad, mut n_reason_over, mut n_zero) =
        (0usize, 0usize, 0usize, 0usize, 0usize);

    let stems: HashSet<String> = files
        .iter()
        .filter_map(|p| p.file_stem().map(|s| s.to_string_lossy().into_owned()))
        .collect();
    let file_set: HashSet<PathBuf> = files.iter().cloned().collect();
    let mut sub_files = Vec::new();
    for p in files {
        if let Some(gp) = p.parent().and_then(|par| par.parent()) {
            let has_sibling_jsonl = fs::read_dir(gp).is_ok_and(|rd| {
                rd.flatten()
                    .any(|e| e.path().extension().and_then(|x| x.to_str()) == Some("jsonl"))
            });
            if has_sibling_jsonl {
                sub_files.push(p.clone());
            }
        }
    }

    for path in files {
        rep.files += 1;
        let Ok(file) = File::open(path) else {
            continue;
        };
        let reader = BufReader::new(file);
        let mut uses: HashMap<String, usize> = HashMap::new();
        let mut results: HashMap<String, usize> = HashMap::new();
        let mut saw_session = false;

        for (idx, line_res) in reader.split(b'\n').enumerate() {
            let ln = idx + 1;
            let Ok(raw_line) = line_res else {
                rep.bad_json += 1;
                break;
            };
            let Some(o) = rep.parse_line(&raw_line) else {
                continue;
            };
            let Some(obj) = o.as_object() else {
                continue;
            };
            let where_loc = format!("{}:{ln}", path.display());
            let mut ver = String::new();
            if let Some(rv) = obj
                .get("runtime")
                .and_then(|r| r.get("version"))
                .and_then(|v| v.as_str())
            {
                ver = rv.to_string();
                if vkey(&ver) > vkey(&rep.max_version) {
                    rep.max_version = ver.clone();
                }
            }
            let typ_val = obj.get("type");
            let typ = typ_val.and_then(|v| v.as_str()).unwrap_or("");
            tally.add_val("type", typ_val, &ver, &where_loc);
            if typ == "session" {
                saw_session = true;
                continue;
            }
            if typ == "service_tier_change" {
                tally.add_val("service_tier", obj.get("serviceTier"), &ver, &where_loc);
                continue;
            }
            if typ == "mode_change" {
                let mode_val = obj.get("mode").or_else(|| {
                    obj.get("data")
                        .and_then(|d| d.as_object())
                        .and_then(|d| d.get("mode"))
                });
                tally.add_val("mode", mode_val, &ver, &where_loc);
                continue;
            }
            if typ != "message" {
                continue;
            }
            let Some(mm) = obj.get("message").and_then(|v| v.as_object()) else {
                continue;
            };
            let role_val = mm.get("role");
            let role = role_val.and_then(|v| v.as_str()).unwrap_or("");
            tally.add_val("role", role_val, "", &where_loc);
            if role == "assistant" || role == "user" {
                if let Some(content) = mm.get("content").and_then(|v| v.as_array()) {
                    for b in content {
                        let Some(bo) = b.as_object() else {
                            continue;
                        };
                        let bt = bo.get("type");
                        tally.add_val(&format!("block.{role}"), bt, "", &where_loc);
                        if role == "assistant" && bt.and_then(|v| v.as_str()) == Some("toolCall") {
                            if let Some(nm) =
                                bo.get("name").and_then(|v| v.as_str()).filter(|s| !s.is_empty())
                            {
                                tally.add_str("tool", nm, "", &where_loc);
                            }
                            if let Some(cid) =
                                bo.get("id").and_then(|v| v.as_str()).filter(|s| !s.is_empty())
                            {
                                *uses.entry(cid.to_string()).or_insert(0) += 1;
                            }
                        }
                    }
                }
            }
            if let Some(sr) = mm.get("stopReason").filter(|v| !v.is_null()) {
                tally.add_val("stop_reason", Some(sr), "", &where_loc);
            }
            if let Some(snap) = mm.get("contextSnapshot").and_then(|v| v.as_object()) {
                for k in snap.keys() {
                    tally.add_str("snapshot", k, "", &where_loc);
                }
            }
            if role == "toolResult" {
                if let Some(cid) = mm
                    .get("toolCallId")
                    .and_then(|v| v.as_str())
                    .filter(|s| !s.is_empty())
                {
                    *results.entry(cid.to_string()).or_insert(0) += 1;
                }
            }
            if role != "assistant" {
                continue;
            }
            let Some(usage) = mm.get("usage").and_then(|v| v.as_object()) else {
                continue;
            };
            let mut vals: HashMap<String, i64> = HashMap::new();
            for (k, v) in usage {
                tally.add_str("usage", k, "", &where_loc);
                if k == "cost" {
                    if let Some(co) = v.as_object() {
                        for ck in co.keys() {
                            tally.add_str("usage.cost", ck, "", &where_loc);
                        }
                    }
                } else if !v.is_boolean() {
                    if let Some(iv) = v.as_i64().or_else(|| v.as_f64().map(|f| f as i64)) {
                        vals.insert(k.clone(), iv);
                    }
                }
            }
            let parts = vals.get("input").copied().unwrap_or(0)
                + vals.get("output").copied().unwrap_or(0)
                + vals.get("cacheRead").copied().unwrap_or(0)
                + vals.get("cacheWrite").copied().unwrap_or(0);
            if let Some(&tot) = vals.get("totalTokens") {
                if parts != tot {
                    n_total_bad += 1;
                    if total_bad.len() < EXAMPLES_PER_ISSUE {
                        total_bad.push(format!(
                            "{where_loc} input+output+cacheR+cacheW={parts} total={tot}"
                        ));
                    }
                }
            }
            let any_tok = [
                "input",
                "output",
                "cacheRead",
                "cacheWrite",
                "cacheWrite1h",
                "reasoning",
                "reasoningTokens",
            ]
            .iter()
            .any(|k| vals.get(*k).copied().unwrap_or(0) != 0);
            if any_tok {
                let reason = vals
                    .get("reasoning")
                    .or_else(|| vals.get("reasoningTokens"))
                    .copied()
                    .unwrap_or(0);
                let out_v = vals.get("output").copied().unwrap_or(0);
                if reason > out_v {
                    n_reason_over += 1;
                    if reasoning_over.len() < EXAMPLES_PER_ISSUE {
                        reasoning_over
                            .push(format!("{where_loc} reasoning={reason} > output={out_v}"));
                    }
                }
            } else {
                n_zero += 1;
                if zero_usage.len() < EXAMPLES_PER_ISSUE {
                    zero_usage.push(where_loc);
                }
            }
        }

        if !saw_session {
            no_session.push(path.to_string_lossy().into_owned());
        }
        let mut file_orphans = 0usize;
        for (cid, &rc) in &results {
            let uc = uses.get(cid).copied().unwrap_or(0);
            if rc > uc {
                file_orphans += rc - uc;
            }
        }
        let mut file_pend = 0usize;
        for (cid, &uc) in &uses {
            let rc = results.get(cid).copied().unwrap_or(0);
            if uc > rc {
                file_pend += uc - rc;
            }
        }
        n_orphan += file_orphans;
        n_pending += file_pend;
        if file_orphans > 0 && orphan_results.len() < EXAMPLES_PER_ISSUE {
            orphan_results.push(format!("{} ×{file_orphans}", path.display()));
        }
        if file_pend > 0 && pending_calls.len() < 10 {
            pending_calls.push(format!("{} ×{file_pend}", path.display()));
        }

        if cross_check_reader {
            let u = omp::aggregate_single(path, omp::is_subagent_file(path));
            let got: usize = u.tool_calls.values().map(|&v| v.max(0) as usize).sum();
            let indep: usize = uses.values().sum();
            if got != indep {
                reader_mismatch.push(format!(
                    "{} reader={got} 独立计数={indep}",
                    path.display()
                ));
            }
        }
    }

    let mut missing_parent: Vec<String> = sub_files
        .into_iter()
        .filter(|p| {
            let Some(par) = p.parent() else {
                return false;
            };
            let cand = par.with_extension("jsonl");
            let cand_stem = cand
                .file_stem()
                .map(|s| s.to_string_lossy().into_owned())
                .unwrap_or_default();
            !file_set.contains(&cand) && !stems.contains(&cand_stem)
        })
        .map(|p| p.to_string_lossy().into_owned())
        .collect();
    missing_parent.sort();

    for ((dim, value), cnt) in tally.sorted_items() {
        let (status, note) = if dim == "tool" {
            omp_tool_status(&value)
        } else {
            let (st, nt) = omp_pi_lookup(&dim, &value);
            (st, nt.to_string())
        };
        let example = if status == UNKNOWN || status == UNEXPECTED {
            tally
                .where_map
                .get(&(dim.clone(), value.clone()))
                .cloned()
                .unwrap_or_default()
        } else {
            String::new()
        };
        rep.entries.push(CoverageEntry {
            dim,
            value,
            count: cnt,
            status: status.to_string(),
            note,
            min_version: String::new(),
            max_version: String::new(),
            example,
        });
    }

    rep.checks.push(CoverageCheck {
        name: "tool_results_have_calls".to_string(),
        ok: n_orphan == 0,
        level: "warn".to_string(),
        detail: format!("找不到对应 toolCall 的 toolResult {n_orphan} 个"),
        examples: orphan_results,
    });
    rep.checks.push(CoverageCheck {
        name: "calls_have_results".to_string(),
        ok: n_pending == 0,
        level: "info".to_string(),
        detail: format!("没有 toolResult 的调用 {n_pending} 个"),
        examples: pending_calls,
    });
    if cross_check_reader {
        rep.checks.push(CoverageCheck {
            name: "reader_tool_calls_match".to_string(),
            ok: reader_mismatch.is_empty(),
            level: "warn".to_string(),
            detail: format!(
                "reader 工具调用数与独立计数不符的文件 {} 个",
                reader_mismatch.len()
            ),
            examples: reader_mismatch
                .into_iter()
                .take(EXAMPLES_PER_ISSUE)
                .collect(),
        });
    }
    let newer = !census_version.is_empty() && rep.newer_than_census();
    rep.checks.extend([
        CoverageCheck {
            name: "usage_total_consistency".to_string(),
            ok: n_total_bad == 0,
            level: "warn".to_string(),
            detail: format!(
                "input+output+cacheRead+cacheWrite ≠ totalTokens 的响应 {n_total_bad} 条"
            ),
            examples: total_bad,
        },
        CoverageCheck {
            name: "reasoning_within_output".to_string(),
            ok: n_reason_over == 0,
            level: "info".to_string(),
            detail: format!("reasoning > output 的响应 {n_reason_over} 条"),
            examples: reasoning_over,
        },
        CoverageCheck {
            name: "session_header_present".to_string(),
            ok: no_session.is_empty(),
            level: "warn".to_string(),
            detail: format!("无 session 头的文件 {} 个", no_session.len()),
            examples: no_session.into_iter().take(EXAMPLES_PER_ISSUE).collect(),
        },
        CoverageCheck {
            name: "zero_usage_responses".to_string(),
            ok: true,
            level: "info".to_string(),
            detail: format!("零用量 assistant 响应 {n_zero} 条"),
            examples: zero_usage.into_iter().take(EXAMPLES_PER_ISSUE).collect(),
        },
        CoverageCheck {
            name: "subagent_parent_exists".to_string(),
            ok: missing_parent.is_empty(),
            level: "warn".to_string(),
            detail: format!("找不到主文件的子代理 {} 个", missing_parent.len()),
            examples: missing_parent
                .into_iter()
                .take(EXAMPLES_PER_ISSUE)
                .collect(),
        },
        CoverageCheck {
            name: "version_within_census".to_string(),
            ok: !newer,
            level: "info".to_string(),
            detail: format!(
                "数据最高运行版本 {}，普查版本 {}",
                if rep.max_version.is_empty() {
                    "-"
                } else {
                    &rep.max_version
                },
                if census_version.is_empty() {
                    "未登记"
                } else {
                    census_version
                }
            ),
            examples: Vec::new(),
        },
    ]);
    rep
}

pub fn omp_coverage(files: Option<&[PathBuf]>, cross_check_reader: bool) -> CoverageReport {
    let owned;
    let flist: &[PathBuf] = match files {
        Some(f) => f,
        None => {
            owned = omp::discover_sessions();
            &owned
        }
    };
    omp_pi_coverage(flist, "omp", OMP_CENSUS_VERSION, cross_check_reader)
}

pub fn pi_coverage(files: Option<&[PathBuf]>, cross_check_reader: bool) -> CoverageReport {
    let owned;
    let flist: &[PathBuf] = match files {
        Some(f) => f,
        None => {
            owned = pi::discover_sessions();
            &owned
        }
    };
    omp_pi_coverage(flist, "pi", PI_CENSUS_VERSION, cross_check_reader)
}

// ===========================================================================
// 5. OpenCode coverage census (1.19.4)
// ===========================================================================

fn opencode_lookup(dim: &str, val: &str) -> (&'static str, &'static str) {
    match (dim, val) {
        ("db.table", "session" | "message" | "part" | "project") => (HANDLED, "核心投影表"),
        (
            "db.table",
            "session_v2"
            | "session_message"
            | "account"
            | "account_state"
            | "control_account"
            | "credential"
            | "data_migration"
            | "migration"
            | "event"
            | "event_sequence"
            | "permission"
            | "project_directory"
            | "session_context_epoch"
            | "session_input"
            | "session_share"
            | "todo"
            | "workspace",
        ) => (IGNORED, "非计量元数据/事件原表"),
        ("role", "user" | "assistant") => (HANDLED, "对话角色"),
        (
            "part",
            "text"
            | "reasoning"
            | "file"
            | "tool"
            | "tool-invocation"
            | "tool-call"
            | "tool-result"
            | "tool-output"
            | "step-finish"
            | "step_finish"
            | "compaction",
        ) => (HANDLED, "核心部件类型"),
        ("part", "step-start") => (IGNORED, "步开始指针"),
        ("tokens", "input" | "output" | "reasoning" | "cache") => (HANDLED, "计费分量"),
        ("tokens", "total") => (IGNORED, "合计字段"),
        ("tokens.cache", "read" | "write") => (HANDLED, "缓存读写"),
        _ => (UNKNOWN, "未登记：reader 未处理，需判断是否影响指标"),
    }
}

fn oc_tool_status(name: &str) -> (&'static str, String) {
    let lower = name.trim().to_lowercase();
    let (mapped, _) = opencode::classify_tool(&lower, &json!({}));
    if mapped.to_lowercase() != lower || matches!(
        lower.as_str(),
        "read"
            | "edit"
            | "write"
            | "grep"
            | "glob"
            | "bash"
            | "task"
            | "websearch"
            | "webfetch"
            | "todowrite"
            | "apply_patch"
    ) {
        return (HANDLED, format!("映射为 {mapped}"));
    }
    if name.starts_with("mcp") {
        return (IGNORED, "MCP 原名计入工具画像".to_string());
    }
    (
        UNKNOWN,
        "未登记工具：若是写文件类会漏计 LOC，需判断".to_string(),
    )
}

pub fn opencode_coverage(
    db_paths: Option<&[PathBuf]>,
    cross_check_reader: bool,
) -> CoverageReport {
    let owned;
    let dbs: &[PathBuf] = match db_paths {
        Some(d) => d,
        None => {
            owned = opencode::discover_databases();
            &owned
        }
    };
    let mut rep = CoverageReport::new("opencode", OPENCODE_CENSUS_VERSION);
    let mut tally = Tally::default();

    let mut orphan_results = Vec::new();
    let mut pending_calls = Vec::new();
    let mut token_mismatch = Vec::new();
    let mut reader_mismatch = Vec::new();
    let (mut n_orphan, mut n_pending, mut n_tok_bad) = (0usize, 0usize, 0usize);

    for db in dbs {
        rep.files += 1;
        let Ok(conn) = t3::connect_ro(db) else {
            rep.bad_json += 1;
            continue;
        };
        let mut tables: HashSet<String> = HashSet::new();
        if let Ok(mut stmt) = conn.prepare("select name from sqlite_master where type='table'") {
            if let Ok(rows) = stmt.query_map([], |r| r.get::<_, String>(0)) {
                tables.extend(rows.flatten());
            }
        }
        let mut sorted_tables: Vec<_> = tables.iter().cloned().collect();
        sorted_tables.sort();
        for t in &sorted_tables {
            if t.contains("_fts") || t.starts_with("sqlite_") {
                continue;
            }
            tally.add_str("db.table", t, "", &db.to_string_lossy());
        }
        if !tables.contains("session") || !tables.contains("message") {
            continue;
        }

        let mut sess_cols: HashSet<String> = HashSet::new();
        if let Ok(mut cstmt) = conn.prepare("pragma table_info(session)") {
            if let Ok(crows) = cstmt.query_map([], |r| r.get::<_, String>(1)) {
                sess_cols.extend(crows.flatten());
            }
        }
        let has_tok_cols = sess_cols.contains("tokens_input");

        let mut sess_rows: Vec<(String, [i64; 5])> = Vec::new();
        let sess_sql = if has_tok_cols {
            "select id, coalesce(tokens_input,0), coalesce(tokens_output,0), \
             coalesce(tokens_reasoning,0), coalesce(tokens_cache_read,0), coalesce(tokens_cache_write,0) from session"
        } else {
            "select id, 0, 0, 0, 0, 0 from session"
        };
        if let Ok(mut stmt) = conn.prepare(sess_sql) {
            if let Ok(rows) = stmt.query_map([], |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    [
                        r.get::<_, i64>(1)?,
                        r.get::<_, i64>(2)?,
                        r.get::<_, i64>(3)?,
                        r.get::<_, i64>(4)?,
                        r.get::<_, i64>(5)?,
                    ],
                ))
            }) {
                sess_rows.extend(rows.flatten());
            }
        }

        let mut msgs_by_session: HashMap<String, Vec<(String, Value)>> = HashMap::new();
        if let Ok(mut stmt) = conn.prepare("select id, session_id, data from message") {
            if let Ok(rows) = stmt.query_map([], |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, String>(1)?,
                    t3::parse_json_col(r.get_ref(2)?),
                ))
            }) {
                for (mid, sid, data) in rows.flatten() {
                    rep.lines += 1;
                    msgs_by_session.entry(sid).or_default().push((mid, data));
                }
            }
        }

        let mut parts_by_session: HashMap<String, Vec<(String, Value)>> = HashMap::new();
        if tables.contains("part") {
            if let Ok(mut stmt) = conn.prepare("select id, session_id, data from part") {
                if let Ok(rows) = stmt.query_map([], |r| {
                    Ok((
                        r.get::<_, String>(0)?,
                        r.get::<_, String>(1)?,
                        t3::parse_json_col(r.get_ref(2)?),
                    ))
                }) {
                    for (pid, sid, data) in rows.flatten() {
                        rep.lines += 1;
                        parts_by_session.entry(sid).or_default().push((pid, data));
                    }
                }
            }
        }
        drop(conn);

        for (sid, cols) in sess_rows {
            if let Some(mrows) = msgs_by_session.get(&sid) {
                for (mid, data) in mrows {
                    let where_m = format!("{}:msg#{mid}", db.display());
                    tally.add_val("role", data.get("role"), "", &where_m);
                    if let Some(tok) = data.get("tokens").and_then(|v| v.as_object()) {
                        for (k, v) in tok {
                            tally.add_str("tokens", k, "", &where_m);
                            if k == "cache" {
                                if let Some(co) = v.as_object() {
                                    for ck in co.keys() {
                                        tally.add_str("tokens.cache", ck, "", &where_m);
                                    }
                                }
                            }
                        }
                    }
                }
            }

            let mut uses: HashMap<String, String> = HashMap::new();
            let mut results: HashSet<String> = HashSet::new();
            if let Some(prows) = parts_by_session.get(&sid) {
                for (pid, data) in prows {
                    let where_p = format!("{}:part#{pid}", db.display());
                    let pt_val = data.get("type").or_else(|| data.get("kind"));
                    let pt = pt_val.and_then(|v| v.as_str()).unwrap_or("");
                    tally.add_val("part", pt_val, "", &where_p);
                    if matches!(pt, "step-finish" | "step_finish") {
                        if let Some(tok) = data.get("tokens").and_then(|v| v.as_object()) {
                            for (k, v) in tok {
                                tally.add_str("tokens", k, "", &where_p);
                                if k == "cache" {
                                    if let Some(co) = v.as_object() {
                                        for ck in co.keys() {
                                            tally.add_str("tokens.cache", ck, "", &where_p);
                                        }
                                    }
                                }
                            }
                        }
                    }
                    if matches!(pt, "tool" | "tool-invocation" | "tool-call") {
                        let nm = data
                            .get("tool")
                            .or_else(|| data.get("toolName"))
                            .or_else(|| data.get("name"))
                            .or_else(|| data.get("title"))
                            .and_then(|v| v.as_str())
                            .unwrap_or("");
                        if !nm.is_empty() {
                            tally.add_str("tool", nm, "", &where_p);
                        }
                        let cid = data
                            .get("callID")
                            .or_else(|| data.get("call_id"))
                            .or_else(|| data.get("toolCallId"))
                            .or_else(|| data.get("id"))
                            .and_then(|v| v.as_str())
                            .unwrap_or("");
                        if !cid.is_empty() {
                            uses.insert(cid.to_string(), nm.to_string());
                        }
                    } else if matches!(pt, "tool-result" | "tool-output") {
                        let cid = data
                            .get("callID")
                            .or_else(|| data.get("call_id"))
                            .or_else(|| data.get("toolCallId"))
                            .and_then(|v| v.as_str())
                            .unwrap_or("");
                        if !cid.is_empty() {
                            results.insert(cid.to_string());
                        }
                    }
                }
            }

            let use_ids: HashSet<String> = uses.keys().cloned().collect();
            let orp = results.difference(&use_ids).count();
            let pnd = use_ids.difference(&results).count();
            n_orphan += orp;
            n_pending += pnd;
            if orp > 0 && orphan_results.len() < EXAMPLES_PER_ISSUE {
                orphan_results.push(format!("{}:{sid} ×{orp}", db.display()));
            }
            if pnd > 0 && pending_calls.len() < 10 {
                pending_calls.push(format!("{}:{sid} ×{pnd}", db.display()));
            }

            if has_tok_cols {
                let mut sums = [0i64; 5];
                let mut saw_msg_tokens = false;
                if let Some(mrows) = msgs_by_session.get(&sid) {
                    for (_, data) in mrows {
                        if data.get("role").and_then(|v| v.as_str()) != Some("assistant") {
                            continue;
                        }
                        let Some(tok) = data.get("tokens").and_then(|v| v.as_object()) else {
                            continue;
                        };
                        saw_msg_tokens = true;
                        sums[0] += tok.get("input").map_or(0, as_int);
                        sums[1] += tok.get("output").map_or(0, as_int);
                        sums[2] += tok.get("reasoning").map_or(0, as_int);
                        if let Some(co) = tok.get("cache").and_then(|v| v.as_object()) {
                            sums[3] += co.get("read").map_or(0, as_int);
                            sums[4] += co.get("write").map_or(0, as_int);
                        }
                    }
                }
                if saw_msg_tokens && sums != cols {
                    n_tok_bad += 1;
                    if token_mismatch.len() < EXAMPLES_PER_ISSUE {
                        token_mismatch.push(format!(
                            "{}:{sid} 消息和={sums:?} 会话列={cols:?}",
                            db.display()
                        ));
                    }
                }
            }

            if cross_check_reader {
                if let Some(u) = opencode::aggregate_single(db, &sid, false) {
                    let got: usize = u.tool_calls.values().map(|&v| v.max(0) as usize).sum();
                    if got != uses.len() {
                        reader_mismatch.push(format!(
                            "{}:{sid} reader={got} 独立计数={}",
                            db.display(),
                            uses.len()
                        ));
                    }
                }
            }
        }
    }

    for ((dim, value), cnt) in tally.sorted_items() {
        let (status, note) = if dim == "tool" {
            oc_tool_status(&value)
        } else {
            let (st, nt) = opencode_lookup(&dim, &value);
            (st, nt.to_string())
        };
        let example = if status == UNKNOWN || status == UNEXPECTED {
            tally
                .where_map
                .get(&(dim.clone(), value.clone()))
                .cloned()
                .unwrap_or_default()
        } else {
            String::new()
        };
        rep.entries.push(CoverageEntry {
            dim,
            value,
            count: cnt,
            status: status.to_string(),
            note,
            min_version: String::new(),
            max_version: String::new(),
            example,
        });
    }

    rep.checks.push(CoverageCheck {
        name: "tool_results_have_calls".to_string(),
        ok: n_orphan == 0,
        level: "warn".to_string(),
        detail: format!("找不到对应调用的工具结果 part {n_orphan} 个"),
        examples: orphan_results,
    });
    rep.checks.push(CoverageCheck {
        name: "calls_have_results".to_string(),
        ok: n_pending == 0,
        level: "info".to_string(),
        detail: format!("没有结果 part 的工具调用 {n_pending} 个"),
        examples: pending_calls,
    });
    if cross_check_reader {
        rep.checks.push(CoverageCheck {
            name: "reader_tool_calls_match".to_string(),
            ok: reader_mismatch.is_empty(),
            level: "warn".to_string(),
            detail: format!(
                "reader 工具调用数与独立计数不符的会话 {} 个",
                reader_mismatch.len()
            ),
            examples: reader_mismatch
                .into_iter()
                .take(EXAMPLES_PER_ISSUE)
                .collect(),
        });
    }
    rep.checks.extend([
        CoverageCheck {
            name: "session_tokens_equal_message_sum".to_string(),
            ok: n_tok_bad == 0,
            level: "warn".to_string(),
            detail: format!("会话 token 列 ≠ Σ assistant 消息 tokens 的会话 {n_tok_bad} 个"),
            examples: token_mismatch,
        },
        CoverageCheck {
            name: "version_within_census".to_string(),
            ok: true,
            level: "info".to_string(),
            detail: format!("普查版本 {}（本地 db 无版本列）", rep.census_version),
            examples: Vec::new(),
        },
    ]);
    rep
}

// ===========================================================================
// 6. T3 Orchestration Flow coverage census
// ===========================================================================

fn t3_lookup(dim: &str, val: &str) -> (&'static str, &'static str) {
    match (dim, val) {
        (
            "db.table",
            "projection_projects"
            | "orchestration_v2_projection_threads"
            | "orchestration_v2_projection_provider_turns"
            | "orchestration_v2_projection_turn_items"
            | "orchestration_v2_projection_provider_sessions"
            | "orchestration_v2_projection_subagents",
        ) => (HANDLED, "核心编排投影表"),
        (
            "db.table",
            "orchestration_v2_projection_provider_threads"
            | "orchestration_v2_projection_checkpoints"
            | "orchestration_v2_projection_checkpoint_scopes"
            | "orchestration_v2_projection_context_handoffs"
            | "orchestration_v2_projection_context_transfers"
            | "orchestration_v2_projection_messages"
            | "orchestration_v2_projection_metadata"
            | "orchestration_v2_projection_nodes"
            | "orchestration_v2_projection_plans"
            | "orchestration_v2_projection_provider_session_bindings"
            | "orchestration_v2_projection_runs"
            | "orchestration_v2_projection_run_attempts"
            | "orchestration_v2_projection_runtime_requests"
            | "orchestration_v2_projection_thread_item_counts"
            | "orchestration_v2_projection_turn_item_counts"
            | "orchestration_v2_turn_item_positions"
            | "orchestration_v2_projection_turn_item_ordinal_buckets"
            | "orchestration_v2_thread_launch_workflows"
            | "orchestration_v2_events"
            | "orchestration_v2_command_receipts"
            | "orchestration_v2_effect_outbox"
            | "orchestration_v2_legacy_imports"
            | "orchestration_v2_message_search"
            | "orchestration_v2_message_search_config"
            | "orchestration_v2_message_search_data"
            | "orchestration_v2_message_search_docsize"
            | "orchestration_v2_message_search_idx"
            | "orchestration_v2_message_cjk_search"
            | "orchestration_v2_message_cjk_search_config"
            | "orchestration_v2_message_cjk_search_data"
            | "orchestration_v2_message_cjk_search_docsize"
            | "orchestration_v2_message_cjk_search_idx"
            | "orchestration_events"
            | "orchestration_command_receipts"
            | "effect_sql_migrations"
            | "launch_notices"
            | "provider_auto_update_releases"
            | "auth_sessions"
            | "auth_connect_devices"
            | "auth_pairing_links"
            | "peer_environment_links"
            | "projection_threads"
            | "projection_thread_messages"
            | "projection_thread_sessions"
            | "projection_thread_pull_requests"
            | "provider_session_runtime"
            | "pull_request_files_viewed"
            | "pull_request_review_guides"
            | "scheduled_tasks"
            | "scheduled_task_webhook_deliveries"
            | "scheduled_task_webhook_pending"
            | "scheduled_task_webhook_relay_deliveries"
            | "scheduled_task_webhook_replay_keys"
            | "issue_tracker_bindings"
            | "mcp_app_model_context"
            | "agent_feedback"
            | "issue_tracker_accounts"
            | "task_folders"
            | "workflow_hooks"
            | "workflow_mail"
            | "workflow_marks"
            | "workflow_run_references"
            | "workflow_runs"
            | "workflow_signals"
            | "workflow_steps"
            | "workflow_store"
            | "workflow_triggers"
            | "workflow_waits"
            | "layout_command_approvals"
            | "home_widgets"
            | "workflow_opened_run_receipts"
            | "workflow_pool_places"
            | "pending_settle_scripts"
            | "workflow_run_result_previews",
        ) => (IGNORED, "辅助投影/全文索引/工作流状态表"),
        (
            "item.type",
            "user_message"
            | "assistant_message"
            | "reasoning"
            | "command_execution"
            | "dynamic_tool"
            | "web_search"
            | "compaction"
            | "file_change"
            | "file_search"
            | "todo_list"
            | "plan"
            | "subagent"
            | "handoff"
            | "error"
            | "run_interrupt_request"
            | "user_input_request",
        ) => (HANDLED, "核心编排回合项"),
        (
            "item.type",
            "run_interrupt_result" | "system_notice" | "checkpoint" | "notification",
        ) => (IGNORED, "检查点/系统提示项"),
        (
            "item.status",
            "completed"
            | "failed"
            | "error"
            | "pending"
            | "in_progress"
            | "running"
            | "waiting"
            | "idle"
            | "interrupted"
            | "cancelled",
        ) => (HANDLED, "回合项状态"),
        ("usage.status", "complete" | "partial" | "unavailable") => {
            (HANDLED, "turnTokenUsage 计量状态")
        }
        _ => (UNKNOWN, "未登记：reader 未处理，需判断是否影响指标"),
    }
}

fn t3_provider_status(val: &str) -> (&'static str, String) {
    if val == "import" {
        return (IGNORED, "import:* 导入副本跳过防双计".to_string());
    }
    let low = val.to_lowercase();
    for (base, label) in [
        ("antigravity", "Antigravity 驱动实例"),
        ("acpregistry_devin", "历史 Devin ACP 驱动实例"),
        ("claudeagent", "Claude Agent 驱动实例"),
        ("codex", "Codex 驱动实例"),
    ] {
        if low == base || low.starts_with(&format!("{base}_")) {
            return (HANDLED, label.to_string());
        }
    }
    (UNKNOWN, "未登记 provider 实例".to_string())
}

fn t3_tool_status(name: &str, mcp_tools: &HashMap<String, String>) -> (&'static str, String) {
    if let Some(srv) = mcp_tools.get(name) {
        return (
            HANDLED,
            format!("MCP 集成工具（toolSource=mcp:{srv} → mcp__{srv}__*）"),
        );
    }
    let mut lower = name.trim().to_lowercase();
    if let Some(caps) = CALLED_T3_RE.captures(&lower) {
        if let Some(m) = caps.get(1) {
            lower = m.as_str().replace('-', "_");
        }
    }
    for prefix in ["mcp__t3-code__", "t3-code."] {
        if let Some(rest) = lower.strip_prefix(prefix) {
            lower = rest.to_string();
        }
    }
    lower = lower.replace('-', "_");
    let mapped = t3::canonical_tool("dynamic_tool", &json!({ "toolName": lower }));
    if mapped != lower
        || matches!(
            lower.as_str(),
            "read"
                | "edit"
                | "write"
                | "grep"
                | "glob"
                | "bash"
                | "task"
                | "websearch"
                | "webfetch"
                | "todowrite"
                | "skill"
                | "askuserquestion"
                | "notebookedit"
                | "mcp"
                | "manage_task"
                | "run manage_task"
                | "read shell"
                | "kill shell"
                | "toolsearch"
                | "tool_search"
                | "run mcp_t3_code_tool_search"
                | "listed mcp tools for t3_code"
                | "sendmessage"
                | "send_message"
                | "run send_message"
                | "taskstop"
                | "t3_background_wait"
                | "html_preview"
                | "html_render"
                | "preview_snapshot"
                | "preview_act"
                | "preview_evaluate"
                | "preview_navigate"
                | "preview_resize"
                | "preview_status"
                | "preview_open"
                | "t3_preview_close"
                | "t3_thread_list"
                | "request_secret"
                | "pull_request_list"
                | "run schedule"
                | "run ask_question"
        )
    {
        return (HANDLED, format!("映射/登记为 {mapped}"));
    }
    if lower.starts_with("mcp__") || lower.starts_with("mcp_") {
        return (IGNORED, "MCP 原名计入工具画像".to_string());
    }
    (
        UNKNOWN,
        "未登记工具：若是写文件类会漏计 LOC，需判断".to_string(),
    )
}

pub fn t3_coverage(db_paths: Option<&[PathBuf]>, cross_check_reader: bool) -> CoverageReport {
    let owned: Vec<PathBuf>;
    let dbs: &[PathBuf] = match db_paths {
        Some(d) => d,
        None => {
            owned = t3_state_db().into_iter().collect();
            &owned
        }
    };
    let mut rep = CoverageReport::new("t3", &T3_CENSUS_MIGRATION.to_string());
    let mut tally = Tally::default();
    let mut saw_migrations = false;
    let mut usage_bad = Vec::new();
    let mut tool_bad = Vec::new();
    let mut mcp_tools: HashMap<String, String> = HashMap::new();
    let (mut n_usage_bad, mut n_tool_bad, mut n_import_skipped) = (0usize, 0usize, 0usize);

    for db in dbs {
        rep.files += 1;
        let Ok(con) = t3::connect_ro(db) else {
            rep.bad_json += 1;
            continue;
        };
        let mut tables: HashSet<String> = HashSet::new();
        if let Ok(mut stmt) = con.prepare("select name from sqlite_master where type='table'") {
            if let Ok(rows) = stmt.query_map([], |r| r.get::<_, String>(0)) {
                tables.extend(rows.flatten());
            }
        }
        let mut sorted_tables: Vec<_> = tables.iter().cloned().collect();
        sorted_tables.sort();
        for t in &sorted_tables {
            if t.ends_with("_fts") || t.starts_with("sqlite_") {
                continue;
            }
            tally.add_str("db.table", t, "", &db.to_string_lossy());
        }
        if tables.contains("effect_sql_migrations") {
            if let Ok(Some(mid)) = con.query_row(
                "select max(migration_id) from effect_sql_migrations",
                [],
                |r| r.get::<_, Option<i64>>(0),
            ) {
                saw_migrations = true;
                let ms = mid.to_string();
                if vkey(&ms) > vkey(&rep.max_version) {
                    rep.max_version = ms;
                }
            }
        }
        if !tables.contains(t3::T3_THREADS) {
            continue;
        }

        let mut threads: Vec<(String, Value)> = Vec::new();
        if let Ok(mut stmt) = con.prepare(&format!(
            "select thread_id, payload_json from {}",
            t3::T3_THREADS
        )) {
            if let Ok(rows) = stmt.query_map([], |r| {
                Ok((r.get::<_, String>(0)?, t3::parse_json_col(r.get_ref(1)?)))
            }) {
                threads.extend(rows.flatten());
            }
        }

        for (tid, tp) in threads {
            let where_t = format!("{}:{tid}", db.display());
            if tid.starts_with("import:") {
                n_import_skipped += 1;
                tally.add_str("thread.provider", "import", "", &where_t);
                continue;
            }
            let prov = tp
                .get("providerInstanceId")
                .and_then(|v| v.as_str())
                .or_else(|| tp.get("provider").and_then(|v| v.as_str()))
                .or_else(|| {
                    tp.get("providerInstance")
                        .and_then(|p| p.get("id"))
                        .and_then(|v| v.as_str())
                })
                .unwrap_or("");
            if !prov.is_empty() {
                tally.add_str("thread.provider", prov, "", &where_t);
            }

            let mut ptrows: Vec<Value> = Vec::new();
            if tables.contains(t3::T3_PTURNS) {
                if let Ok(mut stmt) = con.prepare(&format!(
                    "select payload_json from {} where thread_id=?1",
                    t3::T3_PTURNS
                )) {
                    if let Ok(rows) =
                        stmt.query_map(params![&tid], |r| Ok(t3::parse_json_col(r.get_ref(0)?)))
                    {
                        ptrows.extend(rows.flatten());
                    }
                }
            }

            let mut items: Vec<(String, String, Value)> = Vec::new();
            if tables.contains(t3::T3_ITEMS) {
                if let Ok(mut stmt) = con.prepare(&format!(
                    "select type, status, payload_json from {} where thread_id=?1",
                    t3::T3_ITEMS
                )) {
                    if let Ok(rows) = stmt.query_map(params![&tid], |r| {
                        Ok((
                            r.get::<_, Option<String>>(0)?.unwrap_or_default(),
                            r.get::<_, Option<String>>(1)?.unwrap_or_default(),
                            t3::parse_json_col(r.get_ref(2)?),
                        ))
                    }) {
                        items.extend(rows.flatten());
                    }
                }
            }
            rep.lines += ptrows.len() + items.len();

            let mut ind = [0i64; 4];
            for p in &ptrows {
                if let Some(usage) = p.get("turnTokenUsage").and_then(|v| v.as_object()) {
                    let st = usage
                        .get("usageStatus")
                        .and_then(|v| v.as_str())
                        .unwrap_or("");
                    if !st.is_empty() {
                        tally.add_str("usage.status", st, "", &where_t);
                    }
                    if st == "complete" || st == "partial" {
                        let i = usage.get("inputTokens").map_or(0, as_int);
                        let cr = usage.get("cachedInputTokens").map_or(0, as_int);
                        let cw = usage.get("cacheCreationTokens").map_or(0, as_int);
                        ind[0] += (i - cr - cw).max(0);
                        ind[1] += usage.get("outputTokens").map_or(0, as_int);
                        ind[2] += cr;
                        ind[3] += cw;
                    }
                }
            }

            let mut n_tool_items = 0usize;
            let mut completed_compactions = 0;
            for (itype, status, o) in &items {
                tally.add_str("item.type", itype, "", &where_t);
                if !status.is_empty() {
                    tally.add_str("item.status", &status.to_lowercase(), "", &where_t);
                }
                if itype == "compaction" {
                    let state = if status.is_empty() {
                        o.get("status").and_then(Value::as_str).unwrap_or("")
                    } else {
                        status.as_str()
                    };
                    if state.eq_ignore_ascii_case("completed") {
                        completed_compactions += 1;
                    }
                    continue;
                }
                if itype == "web_search" {
                    n_tool_items += 1;
                    continue;
                }
                if matches!(
                    itype.as_str(),
                    "checkpoint"
                        | "notification"
                        | "run_interrupt_result"
                        | "system_notice"
                        | "user_message"
                        | "assistant_message"
                        | "reasoning"
                        | "plan"
                ) {
                    continue;
                }
                let tool = t3::canonical_tool(itype, o);
                if tool.is_empty() {
                    continue;
                }
                n_tool_items += 1;
                if let Some(nm) = o
                    .get("toolName")
                    .or_else(|| o.get("name"))
                    .and_then(|v| v.as_str())
                    .filter(|s| !s.is_empty())
                {
                    if itype == "dynamic_tool" {
                        if let Some(key) = o
                            .get("toolSource")
                            .and_then(|ts| ts.get("key"))
                            .and_then(|v| v.as_str())
                        {
                            if let Some(rest) = key
                                .get(..4)
                                .filter(|p| p.eq_ignore_ascii_case("mcp:"))
                                .and_then(|_| key.get(4..))
                            {
                                let srv = rest.trim();
                                if !srv.is_empty() && !srv.eq_ignore_ascii_case("t3-code") {
                                    mcp_tools.insert(nm.to_string(), srv.to_string());
                                }
                            }
                        }
                    }
                    tally.add_str("tool", nm, "", &where_t);
                }
            }

            if cross_check_reader {
                if let Some(u) = t3::aggregate_single(db, &tid, true) {
                    let got = [
                        u.input_tokens,
                        u.output_tokens,
                        u.cache_read_input_tokens,
                        u.cache_creation_input_tokens,
                    ];
                    if ind != got {
                        n_usage_bad += 1;
                        if usage_bad.len() < EXAMPLES_PER_ISSUE {
                            usage_bad.push(format!("{where_t} 独立={ind:?} reader={got:?}"));
                        }
                    }
                    let got_tools: usize =
                        u.tool_calls.values().map(|&v| v.max(0) as usize).sum();
                    if got_tools != n_tool_items || u.compaction_count != completed_compactions {
                        n_tool_bad += 1;
                        if tool_bad.len() < EXAMPLES_PER_ISSUE {
                            tool_bad.push(format!(
                                "{where_t} 工具 reader={got_tools} 独立={n_tool_items}，压缩 reader={} 独立={completed_compactions}",
                                u.compaction_count
                            ));
                        }
                    }
                } else {
                    n_usage_bad += 1;
                    if usage_bad.len() < EXAMPLES_PER_ISSUE {
                        usage_bad.push(format!("{where_t} 线程读取失败"));
                    }
                }
            }
        }
    }

    for ((dim, value), cnt) in tally.sorted_items() {
        let (status, note) = if dim == "tool" {
            t3_tool_status(&value, &mcp_tools)
        } else if dim == "thread.provider" {
            t3_provider_status(&value)
        } else {
            let (st, nt) = t3_lookup(&dim, &value);
            (st, nt.to_string())
        };
        let example = if status == UNKNOWN || status == UNEXPECTED {
            tally
                .where_map
                .get(&(dim.clone(), value.clone()))
                .cloned()
                .unwrap_or_default()
        } else {
            String::new()
        };
        rep.entries.push(CoverageEntry {
            dim,
            value,
            count: cnt,
            status: status.to_string(),
            note,
            min_version: String::new(),
            max_version: String::new(),
            example,
        });
    }

    let newer = rep.newer_than_census();
    rep.checks.extend([
        CoverageCheck {
            name: "usage_conservation".to_string(),
            ok: n_usage_bad == 0,
            level: "fail".to_string(),
            detail: format!("turnTokenUsage 独立重算与 reader 不符的线程 {n_usage_bad} 个"),
            examples: usage_bad,
        },
        CoverageCheck {
            name: "tool_calls_conservation".to_string(),
            ok: n_tool_bad == 0,
            level: "warn".to_string(),
            detail: format!("工具或压缩项独立计数与 reader 不符的线程 {n_tool_bad} 个"),
            examples: tool_bad,
        },
        CoverageCheck {
            name: "import_threads_skipped".to_string(),
            ok: true,
            level: "info".to_string(),
            detail: format!("import:* 导入副本跳过 {n_import_skipped} 个（防双计）"),
            examples: Vec::new(),
        },
        CoverageCheck {
            name: "version_within_census".to_string(),
            ok: !newer,
            level: "info".to_string(),
            detail: if !saw_migrations {
                "statev2 无版本列，schema 以迁移号为准".to_string()
            } else {
                format!(
                    "statev2 schema 迁移号：数据 migration {}，普查 {}",
                    rep.max_version, T3_CENSUS_MIGRATION
                )
            },
            examples: Vec::new(),
        },
    ]);
    rep
}

/// Run coverage census for a named source (`claude` / `codex` / `opencode` / `omp` / `pi` / `antigravity` / `t3`).
pub fn run_source_coverage(source: &str) -> Option<CoverageReport> {
    match source {
        "claude" => Some(claude_coverage(None, true)),
        "codex" => Some(codex_coverage(None, true)),
        "opencode" => Some(opencode_coverage(None, true)),
        "omp" => Some(omp_coverage(None, true)),
        "pi" => Some(pi_coverage(None, true)),
        "antigravity" => Some(antigravity_coverage(None, true)),
        "t3" => Some(t3_coverage(None, true)),
        _ => None,
    }
}

//! Oh My Pi (`~/.omp`) local-session reader (shared parsing layer for `omp` and upstream `pi`).
//!
//! Ported 1:1 from `tcer/core/omp_reader.py`:
//! - Direct per-response usage accumulation + `cacheWrite1h` & `reasoning`/`reasoningTokens` (capped to `output`)
//! - Sibling `<stem>/` subagent directory folding (`changes.jsonl` excluded)
//! - Advisor/agent-attributed user prompt filtering (`synthetic: true` / `attribution: "agent"`)
//! - `edit` LOC fallback chain (`details.oldText/newText` -> `arguments.edits` -> `perFileResults[*].diff` -> `details.diff` for `snapshotsPruned`)
//! - Deleted-file filtering in `sessions_for_project` (`AGENTS.md` #27/#47)

use crate::cache;
use crate::loc::{is_code, merge_session_locs, LocAccumulator, SessionLoc};
use crate::models::{ProjectRef, SessionMeta, TokenUsage, ToolOp, TurnStat};
use crate::parse_util::{
    as_int, basename_of, first_str, is_correction, is_slash_command, normalize_cwd,
};
use crate::paths::{encode_hash, omp_sessions_dir};
use crate::pricing;
use crate::readers::{parse_json_line_lossy, parse_timestamp_ms, truncate_summary};
use once_cell::sync::Lazy;
use regex::Regex;
use serde_json::{json, Value};
use std::collections::HashMap;
use std::fs::{self, File};
use std::io::{BufRead, BufReader};
use std::path::{Path, PathBuf};

pub const NO_CWD_KEY: &str = "__omp_no_cwd__";
pub const NO_CWD_LABEL: &str = "omp 无工作目录";

static RATE_LIMIT_RE: Lazy<Regex> =
    Lazy::new(|| Regex::new(r"(?i)too many requests|\b429\b").unwrap());
static DIFF_LINE_RE: Lazy<Regex> =
    Lazy::new(|| Regex::new(r"^([+-])\s*\d+(?:\||\s)(.*)$").unwrap());

pub fn classify_omp_tool(name: &str) -> String {
    if name.is_empty() {
        return "Tool".to_string();
    }
    let mapped = match name {
        "read" => "Read",
        "write" => "Write",
        "edit" | "ast_edit" => "Edit",
        "grep" | "search" => "Grep",
        "glob" | "find" => "Glob",
        "bash" | "eval" | "ssh" => "Bash",
        "todo" => "TodoWrite",
        "task" => "Task",
        "web_search" => "WebSearch",
        "ask" => "AskUserQuestion",
        other => other,
    };
    mapped.to_string()
}

pub fn is_agent_attributed(mm: &serde_json::Map<String, Value>) -> bool {
    mm.get("synthetic").and_then(|v| v.as_bool()) == Some(true)
        || mm.get("attribution").and_then(|v| v.as_str()) == Some("agent")
}

pub fn iter_events<F>(path: &Path, mut callback: F)
where
    F: FnMut(Value) -> bool,
{
    let Ok(file) = File::open(path) else {
        return;
    };
    let mut reader = BufReader::new(file);
    let mut buf = Vec::with_capacity(4096);
    loop {
        buf.clear();
        let Ok(n) = reader.read_until(b'\n', &mut buf) else {
            break;
        };
        if n == 0 {
            break;
        }
        let mut slice: &[u8] = &buf;
        while slice.first().map_or(false, |b| b.is_ascii_whitespace()) {
            slice = &slice[1..];
        }
        while slice.last().map_or(false, |b| b.is_ascii_whitespace()) {
            slice = &slice[..slice.len() - 1];
        }
        if slice.is_empty() {
            continue;
        }
        let Some(obj) = parse_json_line_lossy(slice) else {
            continue;
        };
        if !obj.is_object() {
            continue;
        }
        if !callback(obj) {
            break;
        }
    }
}

pub fn collect_events(path: &Path) -> Vec<Value> {
    let mut out = Vec::new();
    iter_events(path, |obj| {
        out.push(obj);
        true
    });
    out
}

pub fn discover_sessions() -> Vec<PathBuf> {
    discover_sessions_in(&omp_sessions_dir(), true)
}

pub(crate) fn discover_sessions_in(base: &Path, exclude_changes: bool) -> Vec<PathBuf> {
    if !base.is_dir() {
        return Vec::new();
    }
    let mut out = Vec::new();
    let mut stack = vec![base.to_path_buf()];
    while let Some(cur) = stack.pop() {
        let Ok(rd) = fs::read_dir(&cur) else {
            continue;
        };
        for entry in rd.flatten() {
            let p = entry.path();
            if p.is_dir() {
                stack.push(p);
            } else if p.extension().and_then(|e| e.to_str()) == Some("jsonl") {
                if exclude_changes && p.file_name().and_then(|n| n.to_str()) == Some("changes.jsonl")
                {
                    continue;
                }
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
    out.sort();
    out
}

pub fn subagent_dir(main_file: &Path) -> PathBuf {
    main_file.with_extension("")
}

pub fn subagent_files(main_file: &Path) -> Vec<PathBuf> {
    let d = subagent_dir(main_file);
    if !d.is_dir() {
        return Vec::new();
    }
    let Ok(rd) = fs::read_dir(&d) else {
        return Vec::new();
    };
    let mut out: Vec<PathBuf> = rd
        .flatten()
        .map(|e| e.path())
        .filter(|p| {
            p.extension().and_then(|e| e.to_str()) == Some("jsonl")
                && p.file_name().and_then(|n| n.to_str()) != Some("changes.jsonl")
        })
        .collect();
    out.sort();
    out
}

pub fn is_subagent_file(f: &Path) -> bool {
    let Some(parent) = f.parent() else {
        return false;
    };
    let Some(grand) = parent.parent() else {
        return false;
    };
    let Some(parent_name) = parent.file_name().and_then(|n| n.to_str()) else {
        return false;
    };
    grand.join(format!("{parent_name}.jsonl")).is_file()
}

pub fn session_line(path: &Path) -> Option<Value> {
    let mut found = None;
    iter_events(path, |obj| {
        if obj.get("type").and_then(|v| v.as_str()) == Some("session") {
            found = Some(obj);
            false
        } else {
            true
        }
    });
    found
}

fn display_name_for_cwd(cwd: Option<&str>, no_cwd_label: &str) -> String {
    let Some(c) = cwd.filter(|s| !s.is_empty()) else {
        return no_cwd_label.to_string();
    };
    let base = basename_of(c);
    if base.is_empty() {
        c.to_string()
    } else {
        base
    }
}

pub(crate) fn list_project_refs_for(
    source_id: &str,
    sessions: Vec<PathBuf>,
    no_cwd_key: &str,
    no_cwd_label: &str,
) -> Vec<ProjectRef> {
    let mut order: Vec<String> = Vec::new();
    let mut groups: HashMap<String, Vec<PathBuf>> = HashMap::new();
    let mut cwd_by_key: HashMap<String, Option<String>> = HashMap::new();
    for p in sessions {
        let raw_cwd = session_line(&p)
            .and_then(|v| v.get("cwd").and_then(|c| c.as_str()).map(str::to_string));
        let cwd = normalize_cwd(raw_cwd.as_deref());
        let key = match cwd.as_deref() {
            Some(c) if !c.is_empty() => encode_hash(c),
            _ => no_cwd_key.to_string(),
        };
        if !groups.contains_key(&key) {
            order.push(key.clone());
            cwd_by_key.insert(key.clone(), cwd);
        }
        groups.entry(key).or_default().push(p);
    }

    let mut refs = Vec::new();
    for key in order {
        let paths = groups.remove(&key).unwrap_or_default();
        let mut main_paths: Vec<PathBuf> = paths
            .into_iter()
            .filter(|p| !is_subagent_file(p))
            .collect();
        main_paths.sort();
        let cwd = cwd_by_key.remove(&key).flatten();
        let display_name = display_name_for_cwd(cwd.as_deref(), no_cwd_label);
        let path = cwd.as_ref().map(PathBuf::from);
        refs.push(ProjectRef {
            source: source_id.to_string(),
            key,
            display_name,
            cwd,
            path,
            session_paths: main_paths,
            config_root: None,
        });
    }
    refs
}

pub fn list_project_refs() -> Vec<ProjectRef> {
    list_project_refs_for("omp", discover_sessions(), NO_CWD_KEY, NO_CWD_LABEL)
}

pub fn resolve_project(project: &str) -> Option<ProjectRef> {
    resolve_project_in(list_project_refs(), project)
}

pub(crate) fn resolve_project_in(refs: Vec<ProjectRef>, project: &str) -> Option<ProjectRef> {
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
    let mut out: Vec<PathBuf> = r
        .session_paths
        .iter()
        .filter(|p| p.is_file() && !is_subagent_file(p))
        .cloned()
        .collect();
    out.sort();
    out
}

pub fn sessions_for_project(project: &str) -> Vec<PathBuf> {
    resolve_project(project)
        .map(|r| sessions_for_ref(&r))
        .unwrap_or_default()
}

pub fn read_session_meta(path: &Path) -> SessionMeta {
    scan_file(path, false).0
}

fn meta_from_events(path: &Path, events: &[Value]) -> SessionMeta {
    let mut session_id: Option<String> = None;
    let mut cwd: Option<String> = None;
    let mut title: Option<String> = None;
    let mut cli_version: Option<String> = None;
    let mut model_provider: Option<String> = None;
    let mut reasoning_effort: Option<String> = None;
    let mut fallback_title: Option<String> = None;

    for obj in events {
        let typ = obj.get("type").and_then(|v| v.as_str()).unwrap_or("");
        match typ {
            "session" => {
                if let Some(id_s) = first_str(&[obj.get("id").and_then(|v| v.as_str())]) {
                    session_id = Some(id_s.to_string());
                }
                if let Some(c) = obj.get("cwd").and_then(|v| v.as_str()) {
                    cwd = Some(c.to_string());
                }
                if let Some(t) = first_str(&[obj.get("title").and_then(|v| v.as_str())]) {
                    title = Some(t.to_string());
                }
                if let Some(ver) = obj.get("version").filter(|v| !v.is_null()) {
                    let vs = match ver {
                        Value::String(s) => s.clone(),
                        other => other.to_string(),
                    };
                    cli_version = Some(format!("session v{vs}"));
                }
            }
            "title" | "title_change" => {
                if let Some(t) = first_str(&[obj.get("title").and_then(|v| v.as_str())]) {
                    title = Some(t.to_string());
                }
            }
            "thinking_level_change" => {
                if let Some(lvl) = first_str(&[obj.get("thinkingLevel").and_then(|v| v.as_str())]) {
                    reasoning_effort = Some(lvl.to_string());
                }
            }
            "message" => {
                let Some(mm) = obj.get("message").and_then(|v| v.as_object()) else {
                    continue;
                };
                match mm.get("role").and_then(|v| v.as_str()) {
                    Some("assistant") if model_provider.is_none() => {
                        model_provider = first_str(&[mm.get("provider").and_then(|v| v.as_str())])
                            .map(str::to_string);
                    }
                    Some("user") if fallback_title.is_none() => {
                        let txt = message_text(mm.get("content"));
                        let trimmed = txt.trim();
                        if !trimmed.is_empty() {
                            fallback_title = Some(truncate_summary(trimmed, 80));
                        }
                    }
                    _ => {}
                }
            }
            _ => {}
        }
    }

    let sid = session_id.unwrap_or_else(|| {
        path.file_stem()
            .map(|s| s.to_string_lossy().into_owned())
            .unwrap_or_default()
    });
    SessionMeta {
        session_id: Some(sid),
        cwd,
        title: title.or(fallback_title),
        path: path.to_path_buf(),
        is_subagent: false,
        entrypoint: Some("omp".to_string()),
        source: "omp".to_string(),
        cli_version,
        model_provider,
        reasoning_effort,
        ..SessionMeta::default()
    }
}

/// Cached one-pass scan of a single omp/pi JSONL file -> `(SessionMeta, TokenUsage, (SessionLoc, has_signal))`.
pub fn scan_file(path: &Path, is_subagent: bool) -> (SessionMeta, TokenUsage, (SessionLoc, bool)) {
    let extra = format!("omp_scan|{is_subagent}");
    cache::get_or_compute(path, &extra, || {
        let events = collect_events(path);
        (
            meta_from_events(path, &events),
            usage_from_events(&events, is_subagent),
            loc_from_events(&events),
        )
    })
}

/// Folded single-pass scan of main session + sibling `<stem>/*.jsonl` subagents.
pub fn scan_folded(path: &Path) -> (TokenUsage, (SessionLoc, bool)) {
    let (_meta, u, (sloc, has_signal)) = scan_file(path, false);
    let subs = subagent_files(path);
    if subs.is_empty() {
        return (u, (sloc, has_signal));
    }
    let mut slocs = Vec::new();
    if has_signal {
        slocs.push(sloc);
    }
    let mut any_signal = has_signal;
    let mut usages = vec![u];
    for sub in subs {
        let (_m, su, (sl, hs)) = scan_file(&sub, true);
        usages.push(su);
        if hs {
            slocs.push(sl);
            any_signal = true;
        }
    }
    let u = TokenUsage::merge_many(&usages);
    if slocs.is_empty() {
        return (u, (SessionLoc::default(), false));
    }
    (u, (merge_session_locs(&slocs), any_signal))
}

/// Uncached independent usage aggregation (used by closed-loop audit cross-verification).
pub fn aggregate_usage(path: &Path) -> TokenUsage {
    let mut u = aggregate_single(path, false);
    for sub in subagent_files(path) {
        u = u.merge(&aggregate_single(&sub, true));
    }
    u
}

pub fn aggregate_single(path: &Path, is_subagent: bool) -> TokenUsage {
    let events = collect_events(path);
    usage_from_events(&events, is_subagent)
}

fn add_turn_usage(
    u: &mut TokenUsage,
    usage: &serde_json::Map<String, Value>,
    model: &str,
    turn: i64,
    ts: Option<i64>,
) {
    let i = usage.get("input").map(as_int).unwrap_or(0);
    let cr = usage.get("cacheRead").map(as_int).unwrap_or(0);
    let cw = usage.get("cacheWrite").map(as_int).unwrap_or(0);
    let o = usage.get("output").map(as_int).unwrap_or(0);
    let cw1h = usage.get("cacheWrite1h").map(as_int).unwrap_or(0);
    let r1 = usage.get("reasoning").map(as_int).unwrap_or(0);
    let reasoning = if r1 != 0 {
        r1
    } else {
        usage.get("reasoningTokens").map(as_int).unwrap_or(0)
    };
    if i + cr + cw + o + cw1h + reasoning == 0 {
        u.empty_usage_skipped += 1;
        return;
    }
    u.assistant_msgs += 1;
    u.input_tokens += i;
    u.cache_read_input_tokens += cr;
    u.cache_creation_input_tokens += cw;
    u.cache_write_1h_tokens += cw1h;
    u.output_tokens += o;
    u.reasoning_output_tokens += reasoning.min(o);
    if !model.is_empty() {
        u.models.insert(model.to_string());
    }
    u.bucket(model).add(i, cw, cr, o, cw1h);
    u.turn_stats.push(TurnStat {
        turn,
        ts,
        input_tokens: i,
        cache_write: cw,
        cache_read: cr,
        output_tokens: o,
        duration_ms: None,
        tool_calls: 0,
        errors: 0,
        user_turn: Some(if u.user_msgs > 0 { u.user_msgs } else { 1 }),
        model: model.to_string(),
    });
}

fn usage_from_events(events: &[Value], is_subagent: bool) -> TokenUsage {
    let mut u = TokenUsage::default();
    let mut current_model = String::new();
    let mut turn_idx = 0i64;
    let mut call_id_to_name: HashMap<String, String> = HashMap::new();
    let mut active_duration_ms = 0i64;
    let mut total_cost = 0.0f64;
    let mut saw_cost = false;

    for obj in events {
        let typ = obj.get("type").and_then(|v| v.as_str()).unwrap_or("");
        let ts = parse_timestamp_ms(obj.get("timestamp"));
        if let Some(t) = ts {
            u.started_at = Some(u.started_at.map_or(t, |s| s.min(t)));
            u.ended_at = Some(u.ended_at.map_or(t, |e| e.max(t)));
        }

        match typ {
            "model_change" => {
                if let Some(m) = first_str(&[
                    obj.get("model").and_then(|v| v.as_str()),
                    obj.get("modelId").and_then(|v| v.as_str()),
                ]) {
                    current_model = pricing::normalize(m);
                }
                continue;
            }
            "compaction" => {
                u.compaction_count += 1;
                u.compaction_turns.push(turn_idx);
                let pre = obj.get("tokensBefore").map(as_int).unwrap_or(0);
                let post = obj.get("tokensAfter").map(as_int).unwrap_or(0);
                if pre != 0 {
                    u.compaction_pre_tokens_max = u.compaction_pre_tokens_max.max(pre);
                    if post != 0 && pre > post {
                        u.compaction_discarded_tokens += pre - post;
                    }
                }
                continue;
            }
            "mode_change" => {
                let mode = first_str(&[
                    obj.get("mode").and_then(|v| v.as_str()),
                    obj.get("data")
                        .and_then(|v| v.as_object())
                        .and_then(|d| d.get("mode"))
                        .and_then(|v| v.as_str()),
                ]);
                if mode == Some("plan") {
                    u.plan_mode_count += 1;
                }
                continue;
            }
            "message" => {}
            _ => continue,
        }

        let Some(mm) = obj.get("message").and_then(|v| v.as_object()) else {
            continue;
        };
        let role = mm.get("role").and_then(|v| v.as_str()).unwrap_or("");

        if role == "user" {
            if is_agent_attributed(mm) {
                continue;
            }
            let text_raw = message_text(mm.get("content"));
            let text = text_raw.trim();
            if !text.is_empty() && !is_subagent {
                u.user_msgs += 1;
                if is_slash_command(text) {
                    u.slash_command_count += 1;
                } else if is_correction(text) {
                    u.correction_msg_count += 1;
                }
                if u.first_prompt_chars == 0 {
                    u.first_prompt_chars = text.chars().count() as i64;
                }
            }
            u.image_count += count_image_blocks(mm.get("content"));
            continue;
        }

        if role == "toolResult" {
            if mm.get("isError").and_then(|v| v.as_bool()) == Some(true) {
                u.tool_errors += 1;
                if let Some(cid) = mm.get("toolCallId").and_then(|v| v.as_str()) {
                    if let Some(tname) = call_id_to_name.get(cid) {
                        *u.tool_errors_by_tool.entry(tname.clone()).or_insert(0) += 1;
                    }
                }
            }
            continue;
        }

        if role != "assistant" {
            continue;
        }

        if let Some(m) = first_str(&[mm.get("model").and_then(|v| v.as_str())]) {
            current_model = pricing::normalize(m);
        }

        match mm.get("stopReason").and_then(|v| v.as_str()) {
            Some("aborted") => {
                u.aborted_task_count += 1;
                let reason = first_str(&[mm.get("errorMessage").and_then(|v| v.as_str())])
                    .unwrap_or("aborted");
                *u.abort_reasons.entry(reason.to_string()).or_insert(0) += 1;
            }
            Some("error") => {
                let err_msg = mm.get("errorMessage").and_then(|v| v.as_str());
                let is_429 = mm.get("errorStatus").map(as_int) == Some(429)
                    || err_msg.map_or(false, |s| RATE_LIMIT_RE.is_match(s));
                if is_429 {
                    u.rate_limit_reached_count += 1;
                    u.rate_limit_names.insert("429".to_string());
                }
            }
            _ => {}
        }

        if let Some(blocks) = mm.get("content").and_then(|v| v.as_array()) {
            for block in blocks {
                let Some(bmap) = block.as_object() else {
                    continue;
                };
                match bmap.get("type").and_then(|v| v.as_str()) {
                    Some("thinking") => u.thinking_count += 1,
                    Some("toolCall") => {
                        let Some(name) = bmap
                            .get("name")
                            .and_then(|v| v.as_str())
                            .filter(|s| !s.is_empty())
                        else {
                            continue;
                        };
                        let tool_name = classify_omp_tool(name);
                        *u.tool_calls.entry(tool_name.clone()).or_insert(0) += 1;
                        if tool_name == "WebSearch" {
                            u.web_search_count += 1;
                        }
                        if let Some(cid) = bmap.get("id").and_then(|v| v.as_str()) {
                            call_id_to_name.insert(cid.to_string(), tool_name.clone());
                        }
                        u.tool_ops.push(ToolOp::new(
                            turn_idx,
                            tool_name,
                            path_hint(bmap.get("arguments")),
                        ));
                    }
                    _ => {}
                }
            }
        }

        let out_before = u.output_tokens;
        if let Some(umap) = mm.get("usage").and_then(|v| v.as_object()) {
            add_turn_usage(&mut u, umap, &current_model, turn_idx, ts);
            if let Some(cost_total) = umap
                .get("cost")
                .and_then(|v| v.as_object())
                .and_then(|c| c.get("total"))
                .filter(|v| !v.is_boolean())
                .and_then(|v| v.as_f64())
            {
                total_cost += cost_total;
                saw_cost = true;
            }
        }

        if let Some(prompt) = mm
            .get("contextSnapshot")
            .and_then(|v| v.as_object())
            .and_then(|s| s.get("promptTokens"))
            .map(as_int)
        {
            if prompt > u.peak_input_tokens {
                u.peak_input_tokens = prompt;
            }
        }

        let d1 = mm.get("duration").map(as_int).unwrap_or(0);
        let dur = if d1 != 0 {
            d1
        } else {
            mm.get("durationMs").map(as_int).unwrap_or(0)
        };
        if dur > 0 {
            active_duration_ms += dur;
            u.add_est_gen_sample(u.output_tokens - out_before, Some(dur));
            if let Some(last) = u.turn_stats.last_mut() {
                if last.duration_ms.is_none() && last.ts == ts {
                    last.duration_ms = Some(dur);
                }
            }
        }

        let ttft = mm.get("ttft").map(as_int).unwrap_or(0);
        if ttft > 0 {
            u.time_to_first_token_ms = Some(u.time_to_first_token_ms.map_or(ttft, |p| p.min(ttft)));
            u.ttft_ms_samples.push(ttft);
        }

        turn_idx += 1;
    }

    if saw_cost {
        u.reported_cost_usd = Some(total_cost);
    }
    if let (Some(s), Some(e)) = (u.started_at, u.ended_at) {
        if s != 0 && e != 0 && e > s {
            u.session_duration_ms = Some(e - s);
        } else if active_duration_ms > 0 {
            u.session_duration_ms = Some(active_duration_ms);
        } else if s != 0 && e != 0 {
            u.session_duration_ms = Some((e - s).max(0));
        }
    } else if active_duration_ms > 0 {
        u.session_duration_ms = Some(active_duration_ms);
    }
    if u.models.is_empty() && !current_model.is_empty() {
        u.models.insert(current_model);
    }
    u
}

pub fn read_user_messages_timed(path: &Path) -> Vec<(String, Option<i64>)> {
    let mut messages = Vec::new();
    iter_events(path, |obj| {
        if obj.get("type").and_then(|v| v.as_str()) != Some("message") {
            return true;
        }
        let Some(mm) = obj.get("message").and_then(|v| v.as_object()) else {
            return true;
        };
        if mm.get("role").and_then(|v| v.as_str()) != Some("user") || is_agent_attributed(mm) {
            return true;
        }
        let txt = message_text(mm.get("content"));
        let trimmed = txt.trim();
        if !trimmed.is_empty() {
            messages.push((
                truncate_summary(trimmed, 500),
                parse_timestamp_ms(obj.get("timestamp")),
            ));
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

pub fn read_conversation(path: &Path) -> Vec<Value> {
    let mut convo = Vec::new();
    iter_events(path, |obj| {
        if obj.get("type").and_then(|v| v.as_str()) != Some("message") {
            return true;
        }
        let ts = parse_timestamp_ms(obj.get("timestamp"));
        let Some(mm) = obj.get("message").and_then(|v| v.as_object()) else {
            return true;
        };
        match mm.get("role").and_then(|v| v.as_str()) {
            Some("user") => {
                if is_agent_attributed(mm) {
                    return true;
                }
                let text = message_text(mm.get("content"));
                let trimmed = text.trim();
                if !trimmed.is_empty() {
                    convo.push(json!({
                        "role": "user",
                        "type": "text",
                        "text": trimmed,
                        "ts": ts,
                    }));
                }
            }
            Some("assistant") => {
                if let Some(blocks) = mm.get("content").and_then(|v| v.as_array()) {
                    for block in blocks {
                        let Some(bmap) = block.as_object() else {
                            continue;
                        };
                        match bmap.get("type").and_then(|v| v.as_str()) {
                            Some("text") => {
                                if let Some(t) =
                                    first_str(&[bmap.get("text").and_then(|v| v.as_str())])
                                {
                                    convo.push(json!({
                                        "role": "assistant",
                                        "type": "text",
                                        "text": t,
                                        "ts": ts,
                                    }));
                                }
                            }
                            Some("thinking") => {
                                if let Some(t) = first_str(&[
                                    bmap.get("thinking").and_then(|v| v.as_str()),
                                    bmap.get("text").and_then(|v| v.as_str()),
                                ]) {
                                    convo.push(json!({
                                        "role": "assistant",
                                        "type": "thinking",
                                        "text": t,
                                        "ts": ts,
                                    }));
                                }
                            }
                            Some("toolCall") => {
                                let name = bmap
                                    .get("name")
                                    .and_then(|v| v.as_str())
                                    .map(classify_omp_tool)
                                    .unwrap_or_else(|| "Tool".to_string());
                                let inp = bmap
                                    .get("arguments")
                                    .filter(|v| v.is_object())
                                    .cloned()
                                    .unwrap_or_else(|| json!({}));
                                convo.push(json!({
                                    "role": "assistant",
                                    "type": "tool_use",
                                    "name": name,
                                    "id": bmap.get("id").cloned().unwrap_or(Value::Null),
                                    "input": inp,
                                    "ts": ts,
                                }));
                            }
                            _ => {}
                        }
                    }
                }
            }
            Some("toolResult") => {
                convo.push(json!({
                    "role": "tool",
                    "type": "tool_result",
                    "tool_use_id": mm.get("toolCallId").cloned().unwrap_or(Value::Null),
                    "is_error": mm.get("isError").and_then(|v| v.as_bool()).unwrap_or(false),
                    "text": toolresult_text(mm.get("content")),
                    "ts": ts,
                }));
            }
            _ => {}
        }
        true
    });
    convo
}

pub fn loc_scan(path: &Path) -> (SessionLoc, bool) {
    let (sloc, has_signal) = loc_scan_single(path);
    let subs = subagent_files(path);
    if subs.is_empty() {
        return (sloc, has_signal);
    }
    let mut slocs = Vec::new();
    if has_signal {
        slocs.push(sloc);
    }
    let mut any_signal = has_signal;
    for sub in subs {
        let (sl, hs) = loc_scan_single(&sub);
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

pub fn loc_scan_single(path: &Path) -> (SessionLoc, bool) {
    let events = collect_events(path);
    loc_from_events(&events)
}

fn loc_from_events(events: &[Value]) -> (SessionLoc, bool) {
    let mut acc = LocAccumulator::new();
    let mut has_signal = false;
    let mut pending: HashMap<String, (&'static str, Value)> = HashMap::new();

    for obj in events {
        if obj.get("type").and_then(|v| v.as_str()) != Some("message") {
            continue;
        }
        let Some(mm) = obj.get("message").and_then(|v| v.as_object()) else {
            continue;
        };
        let role = mm.get("role").and_then(|v| v.as_str()).unwrap_or("");
        if role == "assistant" {
            if let Some(blocks) = mm.get("content").and_then(|v| v.as_array()) {
                for block in blocks {
                    let Some(bmap) = block.as_object() else {
                        continue;
                    };
                    if bmap.get("type").and_then(|v| v.as_str()) != Some("toolCall") {
                        continue;
                    }
                    let kind = match bmap.get("name").and_then(|v| v.as_str()) {
                        Some("write" | "Write") => "write",
                        Some("edit" | "Edit" | "ast_edit") => "edit",
                        _ => "",
                    };
                    if !kind.is_empty() {
                        if let Some(cid) = bmap.get("id").and_then(|v| v.as_str()) {
                            let args = bmap
                                .get("arguments")
                                .filter(|v| v.is_object())
                                .cloned()
                                .unwrap_or_else(|| json!({}));
                            pending.insert(cid.to_string(), (kind, args));
                        }
                    }
                }
            }
            continue;
        }

        if role != "toolResult" || mm.get("isError").and_then(|v| v.as_bool()) == Some(true) {
            continue;
        }
        let Some(cid) = mm.get("toolCallId").and_then(|v| v.as_str()) else {
            continue;
        };
        let Some((kind, args_val)) = pending.remove(cid) else {
            continue;
        };
        let empty_map = serde_json::Map::new();
        let args = args_val.as_object().unwrap_or(&empty_map);
        let details = mm
            .get("details")
            .and_then(|v| v.as_object())
            .unwrap_or(&empty_map);

        if kind == "write" {
            let Some(fp) = first_str(&[
                details.get("resolvedPath").and_then(|v| v.as_str()),
                args.get("path").and_then(|v| v.as_str()),
                args.get("file_path").and_then(|v| v.as_str()),
            ]) else {
                continue;
            };
            has_signal = true;
            if !is_code(fp) {
                continue;
            }
            let content = args.get("content").and_then(|v| v.as_str()).unwrap_or("");
            acc.on_tool_use("Write", &json!({"file_path": fp, "content": content}), None);
        } else {
            let changes = if args.get("old_string").and_then(|v| v.as_str()).is_some()
                || args.get("new_string").and_then(|v| v.as_str()).is_some()
            {
                let fp = first_str(&[
                    args.get("file_path").and_then(|v| v.as_str()),
                    args.get("path").and_then(|v| v.as_str()),
                    details.get("path").and_then(|v| v.as_str()),
                    details.get("resolvedPath").and_then(|v| v.as_str()),
                ])
                .unwrap_or("");
                vec![(
                    fp.to_string(),
                    args.get("old_string")
                        .and_then(|v| v.as_str())
                        .unwrap_or("")
                        .to_string(),
                    args.get("new_string")
                        .and_then(|v| v.as_str())
                        .unwrap_or("")
                        .to_string(),
                )]
            } else {
                edit_changes(args, details)
            };
            if changes.is_empty() {
                continue;
            }
            has_signal = true;
            for (fp, old_text, new_text) in changes {
                if fp.is_empty() || !is_code(&fp) {
                    continue;
                }
                acc.on_tool_use(
                    "Edit",
                    &json!({
                        "file_path": fp,
                        "old_string": old_text,
                        "new_string": new_text,
                    }),
                    None,
                );
            }
        }
    }

    let sloc = if has_signal {
        acc.finish()
    } else {
        SessionLoc::default()
    };
    (sloc, has_signal)
}

pub fn session_loc_full(path: &Path) -> SessionLoc {
    loc_scan(path).0
}

pub fn has_loc_signal(path: &Path) -> bool {
    loc_scan(path).1
}

fn diff_to_texts(diff: Option<&Value>) -> Option<(String, String)> {
    let s = diff?.as_str()?;
    let mut removed = Vec::new();
    let mut added = Vec::new();
    for line in s.split('\n') {
        if let Some(caps) = DIFF_LINE_RE.captures(line) {
            let sign = caps.get(1).map(|m| m.as_str()).unwrap_or("");
            let body = caps.get(2).map(|m| m.as_str()).unwrap_or("");
            if sign == "+" {
                added.push(body);
            } else {
                removed.push(body);
            }
        }
    }
    if removed.is_empty() && added.is_empty() {
        return None;
    }
    Some((removed.join("\n"), added.join("\n")))
}

fn arg_edit_pairs(args: &serde_json::Map<String, Value>) -> Vec<(String, String)> {
    let parsed;
    let edits_val = match args.get("edits") {
        Some(Value::String(s)) => {
            parsed = serde_json::from_str::<Value>(s).ok();
            parsed.as_ref()
        }
        other => other,
    };
    let mut out = Vec::new();
    match edits_val {
        Some(Value::Array(arr)) => {
            for e in arr {
                if let Some(m) = e.as_object() {
                    if let (Some(o), Some(n)) = (
                        m.get("oldText").and_then(|v| v.as_str()),
                        m.get("newText").and_then(|v| v.as_str()),
                    ) {
                        out.push((o.to_string(), n.to_string()));
                    }
                }
            }
        }
        Some(Value::Object(m)) => {
            if let (Some(o), Some(n)) = (
                m.get("oldText").and_then(|v| v.as_str()),
                m.get("newText").and_then(|v| v.as_str()),
            ) {
                out.push((o.to_string(), n.to_string()));
            }
        }
        _ => {}
    }
    if out.is_empty() {
        if let (Some(o), Some(n)) = (
            args.get("oldText").and_then(|v| v.as_str()),
            args.get("newText").and_then(|v| v.as_str()),
        ) {
            out.push((o.to_string(), n.to_string()));
        }
    }
    out
}

fn edit_changes(
    args: &serde_json::Map<String, Value>,
    details: &serde_json::Map<String, Value>,
) -> Vec<(String, String, String)> {
    let fp = first_str(&[
        details.get("path").and_then(|v| v.as_str()),
        details.get("resolvedPath").and_then(|v| v.as_str()),
        args.get("path").and_then(|v| v.as_str()),
    ]);
    let old_text = details.get("oldText").and_then(|v| v.as_str());
    let new_text = details.get("newText").and_then(|v| v.as_str());
    if old_text.is_some() || new_text.is_some() {
        return vec![(
            fp.unwrap_or("").to_string(),
            old_text.unwrap_or("").to_string(),
            new_text.unwrap_or("").to_string(),
        )];
    }
    let pairs = arg_edit_pairs(args);
    if !pairs.is_empty() {
        if let Some(p) = fp {
            return pairs
                .into_iter()
                .map(|(o, n)| (p.to_string(), o, n))
                .collect();
        }
    }
    if let Some(per_file) = details.get("perFileResults").and_then(|v| v.as_array()) {
        let mut out = Vec::new();
        for item in per_file {
            let Some(im) = item.as_object() else {
                continue;
            };
            if let (Some((o, n)), Some(ipath)) = (
                diff_to_texts(im.get("diff")),
                first_str(&[im.get("path").and_then(|v| v.as_str())]),
            ) {
                out.push((ipath.to_string(), o, n));
            }
        }
        if !out.is_empty() {
            return out;
        }
    }
    if let (Some((o, n)), Some(p)) = (diff_to_texts(details.get("diff")), fp) {
        return vec![(p.to_string(), o, n)];
    }
    Vec::new()
}

fn path_hint(arguments: Option<&Value>) -> String {
    let Some(map) = arguments.and_then(|v| v.as_object()) else {
        return String::new();
    };
    for key in ["file_path", "path", "workdir"] {
        if let Some(v) = map.get(key).and_then(|x| x.as_str()).filter(|s| !s.is_empty()) {
            return v.to_string();
        }
    }
    String::new()
}

fn count_image_blocks(content: Option<&Value>) -> i64 {
    let Some(arr) = content.and_then(|v| v.as_array()) else {
        return 0;
    };
    arr.iter()
        .filter(|b| {
            matches!(
                b.as_object()
                    .and_then(|m| m.get("type"))
                    .and_then(|v| v.as_str()),
                Some("image" | "image_url" | "input_image")
            )
        })
        .count() as i64
}

fn message_text(content: Option<&Value>) -> String {
    match content {
        Some(Value::String(s)) => s.clone(),
        Some(Value::Array(arr)) => {
            let mut parts = Vec::new();
            for it in arr {
                if let Some(m) = it.as_object() {
                    if let Some(t) = m
                        .get("text")
                        .and_then(|v| v.as_str())
                        .filter(|s| !s.is_empty())
                    {
                        parts.push(t.to_string());
                    }
                } else if let Some(s) = it.as_str().filter(|s| !s.is_empty()) {
                    parts.push(s.to_string());
                }
            }
            parts.join("\n")
        }
        _ => String::new(),
    }
}

fn toolresult_text(content: Option<&Value>) -> String {
    match content {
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

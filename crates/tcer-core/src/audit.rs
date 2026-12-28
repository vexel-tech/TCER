//! Closed-loop anti-braincheck audit engine (`audit_project`, `audit_ref`, `audit_many`, `summarize`).
//!
//! Ported from `tcer/core/audit.py` across all 7 active sources (6 Native Harnesses
//! + T3 Orchestration Flows; Devin removed). Independently re-reads raw session files
//! bypassing `cache`, recomputes `TokenUsage` and `SessionLoc`, verifies aggregate
//! sums, efficiency score recomputation, per-model cost conservation, tool canonicalization,
//! and real-data metric bounds (`chr`, `reasoning_output_ratio`, `peak_input_tokens`,
//! `cache_write_1h_tokens`, `turn_stats_match_total`, `abort_reasons_sum_matches_count`).

use crate::analyze::{self, AnalyzeError, AnalyzeOptions};
use crate::loc;
use crate::metric_defs;
use crate::metrics;
use crate::models::{ModelUsage, ProjectRef, SessionReport, TokenUsage};
use crate::paths::{list_project_refs, project_has_sessions, ref_root, resolve_project};
use crate::readers::{antigravity, claude, codex, omp, opencode, pi, t3};
use once_cell::sync::Lazy;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::time::{Instant, SystemTime};

static STARTED_AT: Lazy<SystemTime> = Lazy::new(SystemTime::now);

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Check {
    pub name: String,
    pub ok: bool,
    pub expected: Value,
    pub actual: Value,
    pub detail: String,
    /// `"error"` fails the run; `"info"` is diagnostic only.
    pub level: String,
}

impl Check {
    pub fn eq_val<E: Serialize, A: Serialize>(
        name: &str,
        expected: E,
        actual: A,
        detail: &str,
    ) -> Self {
        let ev = serde_json::to_value(expected).unwrap_or(Value::Null);
        let av = serde_json::to_value(actual).unwrap_or(Value::Null);
        let ok = ev == av;
        Self {
            name: name.to_string(),
            ok,
            expected: ev,
            actual: av,
            detail: detail.to_string(),
            level: "error".to_string(),
        }
    }

    pub fn eq_f64(name: &str, expected: f64, actual: f64, tol: f64, detail: &str) -> Self {
        let ok = (expected - actual).abs() <= tol;
        Self {
            name: name.to_string(),
            ok,
            expected: json!(expected),
            actual: json!(actual),
            detail: detail.to_string(),
            level: "error".to_string(),
        }
    }

    pub fn truth(name: &str, ok: bool, detail: &str, level: &str) -> Self {
        Self {
            name: name.to_string(),
            ok,
            expected: Value::Null,
            actual: Value::Null,
            detail: detail.to_string(),
            level: level.to_string(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SessionAudit {
    pub session_id: String,
    pub source: String,
    pub path: String,
    pub checks: Vec<Check>,
    pub info: BTreeMap<String, Value>,
}

impl SessionAudit {
    pub fn ok(&self) -> bool {
        self.checks
            .iter()
            .filter(|c| c.level == "error")
            .all(|c| c.ok)
    }

    pub fn to_json(&self) -> Value {
        json!({
            "session_id": self.session_id,
            "source": self.source,
            "path": self.path,
            "ok": self.ok(),
            "checks": self.checks,
            "info": self.info,
        })
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ProjectAudit {
    pub source: String,
    pub project_key: String,
    pub display_name: String,
    pub n_sessions: usize,
    pub n_subagents: usize,
    pub elapsed_ms: f64,
    pub checks: Vec<Check>,
    pub sessions: Vec<SessionAudit>,
    pub error: Option<String>,
}

impl ProjectAudit {
    pub fn ok(&self) -> bool {
        if self.error.is_some() {
            return false;
        }
        if !self
            .checks
            .iter()
            .filter(|c| c.level == "error")
            .all(|c| c.ok)
        {
            return false;
        }
        self.sessions.iter().all(SessionAudit::ok)
    }

    pub fn n_fail(&self) -> usize {
        let top = self
            .checks
            .iter()
            .filter(|c| c.level == "error" && !c.ok)
            .count();
        let sess: usize = self
            .sessions
            .iter()
            .map(|s| {
                s.checks
                    .iter()
                    .filter(|c| c.level == "error" && !c.ok)
                    .count()
            })
            .sum();
        top + sess
    }

    pub fn apply_strict_pricing(&mut self) {
        for sa in &mut self.sessions {
            for c in &mut sa.checks {
                if c.name == "all_models_priced" {
                    c.level = "error".to_string();
                }
            }
        }
    }

    pub fn to_json(&self) -> Value {
        json!({
            "source": self.source,
            "project_key": self.project_key,
            "display_name": self.display_name,
            "ok": self.ok(),
            "n_sessions": self.n_sessions,
            "n_subagents": self.n_subagents,
            "elapsed_ms": self.elapsed_ms,
            "error": self.error,
            "checks": self.checks,
            "sessions": self.sessions.iter().map(SessionAudit::to_json).collect::<Vec<_>>(),
            "n_fail": self.n_fail(),
        })
    }
}

#[derive(Debug, Clone)]
pub struct AuditManyOptions<'a> {
    pub source: &'a str,
    pub project: Option<&'a str>,
    pub top: Option<usize>,
    pub task_type: &'a str,
    pub no_loc: bool,
    pub limit_projects: Option<usize>,
    pub skip_empty: bool,
}

impl Default for AuditManyOptions<'_> {
    fn default() -> Self {
        Self {
            source: "all",
            project: None,
            top: Some(3),
            task_type: "auto",
            no_loc: false,
            limit_projects: None,
            skip_empty: false,
        }
    }
}

fn round_n(v: f64, decimals: i32) -> f64 {
    let f = 10_f64.powi(decimals);
    (v * f).round() / f
}

fn single_model_cost(mu: &ModelUsage, model_id: &str) -> f64 {
    let tmp = TokenUsage {
        input_tokens: mu.input_tokens,
        cache_creation_input_tokens: mu.cache_creation_input_tokens,
        cache_read_input_tokens: mu.cache_read_input_tokens,
        output_tokens: mu.output_tokens,
        cache_write_1h_tokens: mu.cache_write_1h_tokens,
        ..TokenUsage::default()
    };
    let m = if model_id.is_empty() {
        None
    } else {
        Some(model_id)
    };
    metrics::cost_usd(&tmp, m)
}

fn collect_jsonl_recursive_excl_journal(dir: &Path) -> Vec<PathBuf> {
    let mut out = Vec::new();
    let mut stack = vec![dir.to_path_buf()];
    while let Some(cur) = stack.pop() {
        let Ok(rd) = fs::read_dir(&cur) else {
            continue;
        };
        for e in rd.flatten() {
            let p = e.path();
            if p.is_dir() {
                stack.push(p);
            } else if p.extension().and_then(|x| x.to_str()) == Some("jsonl")
                && p.file_name().and_then(|n| n.to_str()) != Some("journal.jsonl")
            {
                out.push(p);
            }
        }
    }
    out.sort();
    out
}

fn claude_files_for_report(report_path: &Path) -> Vec<PathBuf> {
    let (_sid, main, session_dir) = claude::session_artifacts(report_path);
    let mut files = Vec::new();
    if main.is_file() {
        files.push(main);
    }
    let sub = session_dir.join("subagents");
    if sub.is_dir() {
        files.extend(collect_jsonl_recursive_excl_journal(&sub));
    }
    if files.is_empty() && report_path.is_file() {
        files.push(report_path.to_path_buf());
    }
    files
}

fn claude_raw_token_total_no_dedup(path: &Path) -> i64 {
    let mut total = 0i64;
    claude::iter_messages(path, false, |obj| {
        let Some(msg) = obj.get("message").and_then(|v| v.as_object()) else {
            return true;
        };
        if msg.get("role").and_then(|v| v.as_str()) != Some("assistant") {
            return true;
        }
        if let Some(usage) = msg.get("usage").and_then(|v| v.as_object()) {
            for k in [
                "input_tokens",
                "cache_creation_input_tokens",
                "cache_read_input_tokens",
                "output_tokens",
            ] {
                total += usage.get(k).and_then(|v| v.as_i64()).unwrap_or(0);
            }
        }
        true
    });
    total
}

fn append_cost_and_pricing_checks(sa: &mut SessionAudit, u: &TokenUsage, check_per_model_sum: bool) {
    let cost = metrics::cost_usd(u, None);
    sa.info.insert("cost_usd".to_string(), json!(cost));
    sa.checks.push(Check::truth(
        "cost_usd_ok",
        cost >= 0.0 && cost.is_finite(),
        &format!("${cost:.4}"),
        "error",
    ));
    if check_per_model_sum && !u.per_model.is_empty() {
        let parts: f64 = u
            .per_model
            .iter()
            .map(|(mid, mu)| single_model_cost(mu, mid))
            .sum();
        sa.checks.push(Check::eq_f64(
            "cost_sum_per_model",
            round_n(parts, 6),
            round_n(cost, 6),
            1e-6,
            "sum(per_model) vs cost_usd(usage)",
        ));
    }
    let unmatched = metrics::unmatched_pricing_models(u);
    sa.info
        .insert("unmatched_pricing".to_string(), json!(unmatched));
    sa.checks.push(Check::truth(
        "all_models_priced",
        unmatched.is_empty(),
        &format!(
            "default-fallback: {:?}",
            &unmatched[..unmatched.len().min(8)]
        ),
        "info",
    ));
}

fn append_metric_bound_checks(sa: &mut SessionAudit, report: &SessionReport) {
    if let Some(chr) = report.chr {
        sa.checks.push(Check::truth(
            "chr_in_unit_interval",
            (-1e-9..=1.0 + 1e-9).contains(&chr),
            &format!("chr={chr}"),
            "error",
        ));
    }
    if let Some(rr) = report.reasoning_output_ratio {
        sa.checks.push(Check::truth(
            "reasoning_ratio_in_unit_interval",
            (-1e-9..=1.0 + 1e-9).contains(&rr),
            &format!(
                "ratio={rr} rn={} out={}",
                report.usage.reasoning_output_tokens, report.usage.output_tokens
            ),
            "error",
        ));
    }
    let peak = report.usage.peak_input_tokens;
    let total_in = report.usage.total_input();
    if peak > 0 && total_in > 0 {
        sa.checks.push(Check::truth(
            "peak_input_le_session_input",
            peak <= total_in + 1,
            &format!("peak={peak} total_input={total_in}"),
            "error",
        ));
    }
    if let Some(cwr) = report.context_window_used_ratio {
        let folded = report.subagent_count > 0;
        sa.checks.push(Check::truth(
            "context_window_used_sane",
            folded || (0.0..=5.0).contains(&cwr),
            &format!(
                "ratio={cwr} peak={peak} window={:?}{}",
                report.usage.model_context_window,
                if folded { "（含折叠子代理峰值，豁免）" } else { "" }
            ),
            "error",
        ));
    }
    let u = &report.usage;
    sa.checks.push(Check::truth(
        "cache_write_1h_subset",
        u.cache_write_1h_tokens <= u.cache_creation_input_tokens,
        &format!(
            "1h={} cw={}",
            u.cache_write_1h_tokens, u.cache_creation_input_tokens
        ),
        "error",
    ));
    if !u.turn_stats.is_empty() {
        let ts_total: i64 = u
            .turn_stats
            .iter()
            .map(|t| t.input_tokens + t.cache_write + t.cache_read + t.output_tokens)
            .sum();
        let strict = matches!(sa.source.as_str(), "claude" | "codex" | "omp" | "pi");
        sa.checks.push(Check::truth(
            "turn_stats_match_total",
            if strict { ts_total == u.total() } else { true },
            &format!("turn_stats_sum={ts_total} total={}", u.total()),
            if strict { "error" } else { "info" },
        ));
    }
    if u.patch_diff_added > 0 {
        if let Some(ca) = report.code_added.filter(|&c| c > 0) {
            sa.info.insert(
                "patch_vs_replay_added_ratio".to_string(),
                json!(round_n((ca as f64) / (u.patch_diff_added as f64), 3)),
            );
        }
    }
    if let Some(rl) = u.rate_limit_peak_used {
        sa.checks.push(Check::truth(
            "rate_limit_peak_sane",
            (0.0..=2.0).contains(&rl),
            &format!("peak_used={rl}"),
            "error",
        ));
    }
    if u.aborted_task_count != 0 || !u.abort_reasons.is_empty() {
        let sum_reasons: i64 = u.abort_reasons.values().sum();
        sa.checks.push(Check::truth(
            "abort_reasons_sum_matches_count",
            sum_reasons == u.aborted_task_count,
            &format!("reasons_sum={sum_reasons} count={}", u.aborted_task_count),
            "error",
        ));
    }
}

fn is_raw_omp_tool(k: &str) -> bool {
    matches!(
        k,
        "read"
            | "write"
            | "edit"
            | "ast_edit"
            | "grep"
            | "search"
            | "glob"
            | "find"
            | "bash"
            | "eval"
            | "ssh"
            | "todo"
            | "task"
            | "web_search"
            | "ask"
    )
}

fn is_raw_agy_tool(k: &str) -> bool {
    antigravity::map_static_tool(k) != k
}

fn audit_claude_session(report: &SessionReport) -> SessionAudit {
    let sid = report
        .meta
        .session_id
        .clone()
        .unwrap_or_else(|| {
            report
                .meta
                .path
                .file_stem()
                .map(|s| s.to_string_lossy().into_owned())
                .unwrap_or_default()
        });
    let mut sa = SessionAudit {
        session_id: sid,
        source: "claude".to_string(),
        path: report.meta.path.to_string_lossy().into_owned(),
        checks: Vec::new(),
        info: BTreeMap::new(),
    };

    let started = *STARTED_AT;
    let files = claude_files_for_report(&report.meta.path);
    let live_count = files
        .iter()
        .filter(|f| {
            fs::metadata(f)
                .and_then(|m| m.modified())
                .is_ok_and(|mt| mt >= started)
        })
        .count();
    if live_count > 0 {
        sa.checks.push(Check::truth(
            "session_file_stable",
            false,
            &format!("{live_count} 个文件在审计期间仍被写入（进行中的会话，不计回归）"),
            "info",
        ));
    }

    let usages: Vec<TokenUsage> = files
        .iter()
        .map(|f| claude::aggregate_usage(f, false))
        .collect();
    let merged = TokenUsage::merge_many(&usages);
    sa.checks
        .push(Check::eq_val("tokens_total", merged.total(), report.usage.total(), ""));
    sa.checks.push(Check::eq_val(
        "input_tokens",
        merged.input_tokens,
        report.usage.input_tokens,
        "",
    ));
    sa.checks.push(Check::eq_val(
        "output_tokens",
        merged.output_tokens,
        report.usage.output_tokens,
        "",
    ));
    sa.checks.push(Check::eq_val(
        "cache_read",
        merged.cache_read_input_tokens,
        report.usage.cache_read_input_tokens,
        "",
    ));
    sa.checks.push(Check::eq_val(
        "assistant_msgs",
        merged.assistant_msgs,
        report.usage.assistant_msgs,
        "",
    ));
    sa.checks
        .push(Check::eq_val("user_msgs", merged.user_msgs, report.usage.user_msgs, ""));
    let merged_tc: i64 = merged.tool_calls.values().sum();
    let rep_tc: i64 = report.usage.tool_calls.values().sum();
    sa.checks
        .push(Check::eq_val("tool_calls_sum", merged_tc, rep_tc, ""));

    if let Some(rep_net) = report.net_loc {
        let slocs: Vec<_> = files.iter().map(|f| loc::session_loc_full(f)).collect();
        let merged_sloc = loc::merge_session_locs(&slocs);
        sa.checks.push(Check::eq_val(
            "net_loc",
            merged_sloc.added - merged_sloc.deleted,
            rep_net,
            "",
        ));
        sa.checks.push(Check::eq_val(
            "code_added",
            Some(merged_sloc.added),
            report.code_added,
            "",
        ));
        sa.checks.push(Check::eq_val(
            "unseen_writes",
            merged_sloc.unseen_writes,
            report.unseen_writes,
            "",
        ));
    }

    let n_sub_files = files.iter().filter(|f| claude::is_subagent(f)).count() as i64;
    sa.checks.push(Check::eq_val(
        "subagent_count",
        n_sub_files,
        report.subagent_count,
        "",
    ));

    if let Some(main) = files
        .iter()
        .find(|f| !claude::is_subagent(f))
        .or_else(|| files.first())
    {
        let raw = claude_raw_token_total_no_dedup(main);
        let deduped = claude::aggregate_usage(main, false).total();
        let ratio = if deduped != 0 {
            (raw as f64) / (deduped as f64)
        } else {
            0.0
        };
        sa.info
            .insert("dedup_inflate_ratio".to_string(), json!(round_n(ratio, 3)));
        sa.info.insert("main_tokens".to_string(), json!(deduped));
        sa.info
            .insert("main_raw_tokens_no_dedup".to_string(), json!(raw));
        sa.checks.push(Check::truth(
            "dedup_saves_tokens",
            raw >= deduped,
            &format!("raw={raw} deduped={deduped} ratio={ratio:.3}x"),
            "info",
        ));
    }

    append_cost_and_pricing_checks(&mut sa, &report.usage, true);
    append_metric_bound_checks(&mut sa, report);
    if let Some(st) = report.usage.started_at {
        sa.checks.push(Check::truth(
            "started_at_looks_like_ms",
            st >= 1_000_000_000_000,
            &format!("started_at={st}"),
            "info",
        ));
    }
    sa.info.insert("task_type".to_string(), json!(report.task_type));
    sa.info.insert("tcer".to_string(), json!(report.tcer));
    sa
}

fn audit_file_session(report: &SessionReport, source: &str, codex_subs: &[PathBuf]) -> SessionAudit {
    let sid = report
        .meta
        .session_id
        .clone()
        .unwrap_or_else(|| {
            report
                .meta
                .path
                .file_stem()
                .map(|s| s.to_string_lossy().into_owned())
                .unwrap_or_default()
        });
    let mut sa = SessionAudit {
        session_id: sid,
        source: source.to_string(),
        path: report.meta.path.to_string_lossy().into_owned(),
        checks: Vec::new(),
        info: BTreeMap::new(),
    };

    let u = match source {
        "codex" => codex::aggregate_with_children(&report.meta.path, codex_subs),
        "omp" => omp::aggregate_usage(&report.meta.path),
        "pi" => pi::aggregate_usage(&report.meta.path),
        "antigravity" => antigravity::aggregate_usage(&report.meta.path, None),
        _ => TokenUsage::default(),
    };

    sa.checks
        .push(Check::eq_val("tokens_total", u.total(), report.usage.total(), ""));
    sa.checks.push(Check::eq_val(
        "assistant_msgs",
        u.assistant_msgs,
        report.usage.assistant_msgs,
        "",
    ));
    let u_tc: i64 = u.tool_calls.values().sum();
    let rep_tc: i64 = report.usage.tool_calls.values().sum();
    sa.checks
        .push(Check::eq_val("tool_calls_sum", u_tc, rep_tc, ""));

    match source {
        "codex" => {
            sa.checks.push(Check::truth(
                "codex_apply_patch_is_edit",
                !report.usage.tool_calls.contains_key("apply_patch"),
                "apply_patch (incl. custom_tool_call) should classify to Edit",
                "error",
            ));
            sa.checks.push(Check::truth(
                "codex_task_started_not_tool",
                !report.usage.tool_calls.contains_key("Task"),
                "task_started/complete are lifecycle events, not Claude Task tool",
                "error",
            ));
            let edit_ops: Vec<_> = report
                .usage
                .tool_ops
                .iter()
                .filter(|op| op.tool == "Edit")
                .collect();
            if !edit_ops.is_empty() {
                let with_path = edit_ops.iter().filter(|op| !op.path.is_empty()).count();
                sa.checks.push(Check::truth(
                    "codex_edit_ops_have_path",
                    with_path == edit_ops.len(),
                    &format!(
                        "{with_path}/{} Edit ToolOps with path from patch",
                        edit_ops.len()
                    ),
                    "error",
                ));
            }
        }
        "omp" => {
            let bad: Vec<_> = report
                .usage
                .tool_calls
                .keys()
                .filter(|k| is_raw_omp_tool(k))
                .cloned()
                .collect();
            sa.checks.push(Check::truth(
                "omp_tools_canonical",
                bad.is_empty(),
                &format!("raw omp tool names leaked: {bad:?}"),
                "error",
            ));
        }
        "pi" => {
            let bad: Vec<_> = report
                .usage
                .tool_calls
                .keys()
                .filter(|k| is_raw_omp_tool(k))
                .cloned()
                .collect();
            sa.checks.push(Check::truth(
                "pi_tools_canonical",
                bad.is_empty(),
                &format!("raw pi tool names leaked: {bad:?}"),
                "error",
            ));
        }
        "antigravity" => {
            let bad: Vec<_> = report
                .usage
                .tool_calls
                .keys()
                .filter(|k| is_raw_agy_tool(k))
                .cloned()
                .collect();
            sa.checks.push(Check::truth(
                "antigravity_tools_canonical",
                bad.is_empty(),
                &format!("raw antigravity tool names leaked: {bad:?}"),
                "error",
            ));
        }
        _ => {}
    }

    if let Some(rep_net) = report.net_loc {
        let sloc = match source {
            "codex" => codex::loc_with_children(&report.meta.path, codex_subs).0,
            "omp" => omp::session_loc_full(&report.meta.path),
            "pi" => pi::session_loc_full(&report.meta.path),
            "antigravity" => antigravity::session_loc_full(&report.meta.path, None).0,
            _ => loc::SessionLoc::default(),
        };
        sa.checks.push(Check::eq_val(
            "net_loc",
            sloc.added - sloc.deleted,
            rep_net,
            "",
        ));
        sa.checks.push(Check::eq_val(
            "code_reworked",
            Some(sloc.rework_deleted),
            report.code_reworked,
            "",
        ));
        sa.checks.push(Check::eq_val(
            "unseen_writes",
            sloc.unseen_writes,
            report.unseen_writes,
            "",
        ));
    }

    append_cost_and_pricing_checks(&mut sa, &report.usage, true);
    append_metric_bound_checks(&mut sa, report);
    sa.info.insert("task_type".to_string(), json!(report.task_type));
    sa.info.insert("net_loc".to_string(), json!(report.net_loc));
    sa.info.insert("tcer".to_string(), json!(report.tcer));
    sa
}

fn audit_opencode_session(report: &SessionReport, no_loc: bool) -> SessionAudit {
    let sid = report
        .meta
        .session_id
        .clone()
        .unwrap_or_else(|| "?".to_string());
    let mut sa = SessionAudit {
        session_id: sid.clone(),
        source: "opencode".to_string(),
        path: report.meta.path.to_string_lossy().into_owned(),
        checks: Vec::new(),
        info: BTreeMap::new(),
    };
    let Some(real_sid) = report.meta.session_id.as_deref().filter(|s| !s.is_empty()) else {
        sa.checks
            .push(Check::truth("has_session_id", false, "", "error"));
        return sa;
    };
    let Some(u) = opencode::aggregate_usage(&report.meta.path, real_sid) else {
        sa.checks.push(Check::truth(
            "rescan_usage",
            false,
            "session not found in opencode.db",
            "error",
        ));
        return sa;
    };
    sa.checks
        .push(Check::eq_val("tokens_total", u.total(), report.usage.total(), ""));
    sa.checks.push(Check::eq_val(
        "assistant_msgs",
        u.assistant_msgs,
        report.usage.assistant_msgs,
        "",
    ));

    let edits = report.usage.tool_calls.get("Edit").copied().unwrap_or(0)
        + report.usage.tool_calls.get("Write").copied().unwrap_or(0)
        + report
            .usage
            .tool_calls
            .get("MultiEdit")
            .copied()
            .unwrap_or(0);
    if edits > 0 && !no_loc {
        sa.checks.push(Check::truth(
            "opencode_edit_implies_loc",
            report.net_loc.is_some(),
            &format!("edits={edits} net_loc={:?}", report.net_loc),
            "error",
        ));
        let empty_path = report
            .usage
            .tool_ops
            .iter()
            .filter(|op| {
                matches!(op.tool.as_str(), "Edit" | "Write" | "MultiEdit") && op.path.is_empty()
            })
            .count();
        sa.checks.push(Check::truth(
            "opencode_edit_ops_have_path",
            empty_path == 0,
            &format!("{empty_path} Edit/Write ToolOps missing path"),
            "error",
        ));
    }
    if let Some(rep_net) = report.net_loc.filter(|_| !no_loc) {
        let sloc = opencode::session_loc_full(&report.meta.path, real_sid);
        sa.checks.push(Check::eq_val(
            "net_loc",
            sloc.added - sloc.deleted,
            rep_net,
            "",
        ));
        sa.checks.push(Check::eq_val(
            "code_reworked",
            Some(sloc.rework_deleted),
            report.code_reworked,
            "",
        ));
    }
    if report.usage.assistant_msgs >= 5 && report.usage.peak_input_tokens > 0 {
        sa.checks.push(Check::truth(
            "opencode_peak_not_session_sum",
            report.usage.peak_input_tokens < report.usage.total_input()
                || report.usage.assistant_msgs <= 1,
            &format!(
                "peak={} sum_in={} turns={}",
                report.usage.peak_input_tokens,
                report.usage.total_input(),
                report.usage.assistant_msgs
            ),
            "error",
        ));
    }

    append_cost_and_pricing_checks(&mut sa, &report.usage, true);
    append_metric_bound_checks(&mut sa, report);
    sa.info.insert("task_type".to_string(), json!(report.task_type));
    sa.info.insert("net_loc".to_string(), json!(report.net_loc));
    sa
}

fn audit_t3_session(report: &SessionReport, no_loc: bool) -> SessionAudit {
    let sid = report
        .meta
        .session_id
        .clone()
        .unwrap_or_else(|| "?".to_string());
    let mut sa = SessionAudit {
        session_id: sid,
        source: "t3".to_string(),
        path: report.meta.path.to_string_lossy().into_owned(),
        checks: Vec::new(),
        info: BTreeMap::new(),
    };
    let Some(real_sid) = report.meta.session_id.as_deref().filter(|s| !s.is_empty()) else {
        sa.checks
            .push(Check::truth("has_session_id", false, "", "error"));
        return sa;
    };
    let Some(u) = t3::aggregate_usage(&report.meta.path, real_sid) else {
        sa.checks.push(Check::truth(
            "rescan_usage",
            false,
            "thread not found in statev2.sqlite",
            "error",
        ));
        return sa;
    };
    let reconciled: i64 = report.reconciliation.iter().map(|row| row.t3_tokens).sum();
    sa.checks.push(Check::truth(
        "reconciled_tokens_within_thread",
        reconciled <= u.total(),
        &format!("reconciled={reconciled} thread={}", u.total()),
        "error",
    ));
    sa.checks
        .push(Check::eq_val("tokens_total", u.total(), report.usage.total(), ""));
    sa.checks.push(Check::eq_val(
        "assistant_msgs",
        u.assistant_msgs,
        report.usage.assistant_msgs,
        "",
    ));
    sa.checks
        .push(Check::eq_val("user_msgs", u.user_msgs, report.usage.user_msgs, ""));
    if let Some(rep_net) = report.net_loc.filter(|_| !no_loc) {
        let sloc = t3::session_loc_full(&report.meta.path, real_sid);
        sa.checks.push(Check::eq_val(
            "net_loc",
            sloc.added - sloc.deleted,
            rep_net,
            "",
        ));
    }
    append_cost_and_pricing_checks(&mut sa, &report.usage, false);
    append_metric_bound_checks(&mut sa, report);
    sa.info.insert("net_loc".to_string(), json!(report.net_loc));
    sa
}

pub fn audit_ref(
    pref: &ProjectRef,
    top: Option<usize>,
    task_type: &str,
    no_loc: bool,
) -> ProjectAudit {
    let mut pa = ProjectAudit {
        source: pref.source.clone(),
        project_key: pref.key.clone(),
        display_name: pref.display_name.clone(),
        n_sessions: 0,
        n_subagents: 0,
        elapsed_ms: 0.0,
        checks: Vec::new(),
        sessions: Vec::new(),
        error: None,
    };
    let t0 = Instant::now();

    if pref.source == "claude" {
        let root = ref_root(pref).map(|r| vec![r]);
        if claude::discover_jsonl(Some(&pref.key), root.as_deref()).is_empty() {
            pa.elapsed_ms = t0.elapsed().as_secs_f64() * 1000.0;
            pa.checks.push(Check::truth(
                "empty_project_ok",
                true,
                "no session files",
                "info",
            ));
            return pa;
        }
    }

    let result = match analyze::analyze_project(
        &pref.key,
        &AnalyzeOptions {
            source: &pref.source,
            project_ref: Some(pref),
            task_type: Some(task_type),
            no_loc,
            ..AnalyzeOptions::default()
        },
    ) {
        Ok(res) => res,
        Err(AnalyzeError::NotFound(msg)) => {
            let low = msg.to_lowercase();
            pa.elapsed_ms = t0.elapsed().as_secs_f64() * 1000.0;
            if low.contains("no session")
                || low.contains("no codex session")
                || low.contains("no opencode session")
                || low.contains("no omp session")
                || low.contains("no pi session")
                || low.contains("no antigravity session")
                || low.contains("no t3 thread")
                || low.contains("not found")
            {
                pa.checks
                    .push(Check::truth("empty_or_missing_ok", true, &msg, "info"));
                return pa;
            }
            pa.error = Some(format!("NotFound: {msg}"));
            return pa;
        }
        Err(e) => {
            pa.elapsed_ms = t0.elapsed().as_secs_f64() * 1000.0;
            pa.error = Some(e.to_string());
            return pa;
        }
    };

    pa.elapsed_ms = t0.elapsed().as_secs_f64() * 1000.0;
    pa.n_sessions = result.n_sessions;
    pa.n_subagents = result.n_subagents;

    pa.checks.push(Check::eq_val(
        "n_sessions",
        result.reports.len(),
        result.n_sessions,
        "",
    ));
    let agg = &result.aggregate;
    if let Some(agg_score) = agg.score {
        let pb = metrics::resolve_baselines(None, Some(&pref.source));
        let recomputed = metrics::efficiency_score(
            agg.ntcer,
            agg.cpe,
            agg.churn_ratio,
            agg.tool_error_rate,
            agg.read_before_write,
            agg.net_loc,
            Some(pb.tcer),
            Some(pb.cpe),
        );
        pa.checks.push(Check::eq_val(
            "aggregate_score_recompute",
            recomputed.map(|s| round_n(s, 6)),
            Some(round_n(agg_score, 6)),
            "",
        ));
    }

    let sum_tok: i64 = result.reports.iter().map(|r| r.usage.total()).sum();
    pa.checks.push(Check::eq_val(
        "aggregate_tokens_sum",
        sum_tok,
        result.aggregate.usage.total(),
        "",
    ));

    if !result.reports.is_empty()
        && !no_loc
        && result.reports.iter().all(|r| r.net_loc.is_some())
    {
        let sum_net: i64 = result.reports.iter().filter_map(|r| r.net_loc).sum();
        pa.checks.push(Check::eq_val(
            "aggregate_net_loc_sum",
            Some(sum_net),
            result.aggregate.net_loc,
            "",
        ));
    }

    // SSOT report_values + JSON / CSV / Markdown / HTML export smoke check
    let rv = metric_defs::report_values(&result.aggregate);
    let proj_label = if pref.display_name.is_empty() {
        &pref.key
    } else {
        &pref.display_name
    };
    let json_out = crate::export::to_json(&result.reports, &result.aggregate, result.n_sessions);
    let csv_out = crate::export::to_csv(&result.reports);
    let md_out = crate::export::to_markdown(
        &result.reports,
        &result.aggregate,
        result.n_sessions,
        proj_label,
    );
    let html_out = crate::html_report::render_project_html(
        &result.reports,
        &result.aggregate,
        proj_label,
        &pref.source,
        Some(result.n_sessions),
        result.n_subagents,
        None,
    );
    let ser_ok = !rv.is_empty()
        && !json_out.is_empty()
        && (result.reports.is_empty() || !csv_out.is_empty())
        && !md_out.is_empty()
        && html_out.contains("<!DOCTYPE html>");
    pa.checks.push(Check::truth(
        "export_smoke_ok",
        ser_ok,
        "json/csv/md/html",
        "error",
    ));

    let mut sorted_reports: Vec<_> = result.reports.iter().collect();
    sorted_reports.sort_by_key(|b| std::cmp::Reverse(b.usage.total()));
    if let Some(limit) = top.filter(|&n| n > 0) {
        sorted_reports.truncate(limit);
    }

    // Independently rediscover the thread tree once. Each selected file is
    // still replayed uncached on the separate usage and LOC audit paths.
    let threads = (pref.source == "codex").then(codex::thread_index);
    for rep in sorted_reports {
        let sa = match pref.source.as_str() {
            "claude" => audit_claude_session(rep),
            "codex" | "omp" | "pi" | "antigravity" => {
                let children = threads.as_ref().map(|(by_parent, paths)| {
                    codex::children_in_index(&rep.meta.path, by_parent, paths)
                }).unwrap_or_default();
                audit_file_session(rep, &pref.source, &children)
            }
            "opencode" => audit_opencode_session(rep, no_loc),
            "t3" => audit_t3_session(rep, no_loc),
            other => SessionAudit {
                session_id: "?".to_string(),
                source: other.to_string(),
                path: String::new(),
                checks: vec![Check::truth("known_source", false, other, "error")],
                info: BTreeMap::new(),
            },
        };
        pa.sessions.push(sa);
    }
    pa
}

pub fn audit_project(
    project: &str,
    source: &str,
    top: Option<usize>,
    task_type: &str,
    no_loc: bool,
) -> ProjectAudit {
    let refs = list_project_refs(if source == "all" { "all" } else { source });
    let needle = project.to_lowercase();
    let mut matched: Option<ProjectRef> = None;
    for r in refs {
        if source != "all" && r.source != source {
            continue;
        }
        if r.key == project {
            matched = Some(r);
            break;
        }
        if r.key.to_lowercase().contains(&needle)
            || r.display_name.to_lowercase().contains(&needle)
        {
            matched = Some(r);
        }
    }
    if matched.is_none() && source == "claude" {
        if let Some(p) = resolve_project(project) {
            let name = p
                .file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_else(|| project.to_string());
            matched = Some(ProjectRef {
                source: "claude".to_string(),
                key: name.clone(),
                display_name: name,
                cwd: None,
                path: Some(p),
                session_paths: Vec::new(),
                config_root: None,
            });
        }
    }
    let Some(pref) = matched else {
        return ProjectAudit {
            source: source.to_string(),
            project_key: project.to_string(),
            display_name: project.to_string(),
            n_sessions: 0,
            n_subagents: 0,
            elapsed_ms: 0.0,
            checks: Vec::new(),
            sessions: Vec::new(),
            error: Some(format!("project not found: '{project}' (source={source})")),
        };
    };
    audit_ref(&pref, top, task_type, no_loc)
}

pub fn audit_many(opts: &AuditManyOptions<'_>) -> Vec<ProjectAudit> {
    if let Some(proj) = opts.project.filter(|s| !s.is_empty()) {
        if opts.source == "all" {
            let mut results = Vec::new();
            for s in [
                "claude",
                "codex",
                "opencode",
                "omp",
                "pi",
                "antigravity",
                "t3",
            ] {
                let pa = audit_project(proj, s, opts.top, opts.task_type, opts.no_loc);
                if pa
                    .error
                    .as_deref()
                    .is_some_and(|e| e.contains("not found"))
                {
                    continue;
                }
                results.push(pa);
            }
            if results.is_empty() {
                results.push(audit_project(
                    proj,
                    "claude",
                    opts.top,
                    opts.task_type,
                    opts.no_loc,
                ));
            }
            return results;
        }
        return vec![audit_project(
            proj,
            opts.source,
            opts.top,
            opts.task_type,
            opts.no_loc,
        )];
    }

    let mut refs = list_project_refs(opts.source);
    if opts.skip_empty {
        refs.retain(project_has_sessions);
    }
    refs.sort_by(|a, b| {
        let rank = |r: &ProjectRef| -> (u8, isize, String) {
            if r.source == "claude" {
                let root = ref_root(r).map(|rt| vec![rt]);
                let n = claude::discover_jsonl(Some(&r.key), root.as_deref()).len() as isize;
                (0, -n, r.display_name.to_lowercase())
            } else {
                let n = r.session_paths.len() as isize;
                (1, -n, r.display_name.to_lowercase())
            }
        };
        rank(a).cmp(&rank(b))
    });
    if let Some(lim) = opts.limit_projects {
        refs.truncate(lim);
    }
    refs.iter()
        .map(|r| audit_ref(r, opts.top, opts.task_type, opts.no_loc))
        .collect()
}

pub fn summarize(results: &[ProjectAudit]) -> Value {
    let mut failures = Vec::new();
    for r in results {
        if r.ok() {
            continue;
        }
        let mut failed_checks: Vec<Value> = Vec::new();
        for c in &r.checks {
            if !c.ok && c.level == "error" {
                failed_checks.push(serde_json::to_value(c).unwrap_or(Value::Null));
            }
        }
        for s in &r.sessions {
            for c in &s.checks {
                if !c.ok && c.level == "error" {
                    let mut row = serde_json::to_value(c).unwrap_or_else(|_| json!({}));
                    if let Some(obj) = row.as_object_mut() {
                        obj.insert("session_id".to_string(), json!(s.session_id));
                    }
                    failed_checks.push(row);
                }
            }
        }
        failed_checks.truncate(50);
        failures.push(json!({
            "source": r.source,
            "project_key": r.project_key,
            "display_name": r.display_name,
            "error": r.error,
            "n_fail": r.n_fail(),
            "failed_checks": failed_checks,
        }));
    }
    let n_ok = results.iter().filter(|r| r.ok()).count();
    let n_fail = results.len() - n_ok;
    let n_sessions_audited: usize = results.iter().map(|r| r.sessions.len()).sum();
    let n_check_failures: usize = results.iter().map(ProjectAudit::n_fail).sum();
    let elapsed_ms: f64 = results.iter().map(|r| r.elapsed_ms).sum();
    json!({
        "ok": n_fail == 0,
        "n_projects": results.len(),
        "n_ok": n_ok,
        "n_fail": n_fail,
        "n_sessions_audited": n_sessions_audited,
        "n_check_failures": n_check_failures,
        "elapsed_ms": round_n(elapsed_ms, 1),
        "failures": failures,
    })
}

pub fn format_report(results: &[ProjectAudit], verbose: bool, quiet: bool) -> String {
    let n_ok = results.iter().filter(|r| r.ok()).count();
    let n_fail = results.len() - n_ok;
    let header = format!(
        "TCER closed-loop audit — {n_ok} ok / {n_fail} fail / {} project(s)",
        results.len()
    );
    if quiet {
        if n_fail == 0 {
            return format!("{header} → PASS");
        }
        let keys: Vec<String> = results
            .iter()
            .filter(|r| !r.ok())
            .map(|r| format!("{}:{}", r.source, r.project_key))
            .collect();
        return format!("{header} → FAIL [{}]", keys.join(","));
    }

    let mut lines = vec![header, String::new()];
    for pa in results {
        let mark = if pa.ok() { "PASS" } else { "FAIL" };
        lines.push(format!(
            "[{mark}] {}:{}  sessions={} subagents={}  {:.0}ms  fails={}",
            pa.source,
            pa.display_name,
            pa.n_sessions,
            pa.n_subagents,
            pa.elapsed_ms,
            pa.n_fail()
        ));
        if let Some(err) = &pa.error {
            lines.push(format!("  ERROR: {err}"));
        }
        for c in &pa.checks {
            if c.level == "info" && !verbose {
                continue;
            }
            if c.ok && !verbose {
                continue;
            }
            let tag = if c.ok { "ok" } else { "FAIL" };
            let mut extra = String::new();
            if !c.ok {
                extra.push_str(&format!(" expected={} actual={}", c.expected, c.actual));
            }
            if !c.detail.is_empty() {
                extra.push_str(&format!(" ({})", c.detail));
            }
            lines.push(format!("  [{tag}] {}{extra}", c.name));
        }
        for sa in &pa.sessions {
            if sa.ok() && !verbose {
                continue;
            }
            let sm = if sa.ok() { "ok" } else { "FAIL" };
            let short_id: String = sa.session_id.chars().take(36).collect();
            lines.push(format!("  session {short_id} [{sm}]"));
            for c in &sa.checks {
                if (c.ok || c.level == "info") && !verbose {
                    continue;
                }
                let tag = if c.ok { "ok" } else { "FAIL" };
                let mut extra = String::new();
                if !c.ok {
                    extra.push_str(&format!(" expected={} actual={}", c.expected, c.actual));
                }
                if !c.detail.is_empty() {
                    extra.push_str(&format!(" ({})", c.detail));
                }
                lines.push(format!("    [{tag}] {}{extra}", c.name));
            }
        }
    }
    lines.push(String::new());
    lines.push(if n_fail == 0 {
        "PASS".to_string()
    } else {
        "FAIL".to_string()
    });
    lines.join("\n")
}

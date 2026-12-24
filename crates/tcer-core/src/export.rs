//! Report serialization: per-session row dict + JSON / CSV / Markdown export (`core/export.py` port).
//!
//! Preserves 100% column-by-column compatibility with `CSV_FIELDS` and `report_row_dict`
//! (including `score` / `tier` / `score_*_axis` retained for CSV, team server uploads, and legacy consumers).

use std::collections::BTreeMap;

use serde_json::{Map, Value, json};

use crate::format as fmt;
use crate::metrics;
use crate::models::SessionReport;

pub const CSV_FIELDS: &[&str] = &[
    "session_id",
    "source",
    "started_at",
    "ended_at",
    "is_subagent",
    "subagent_count",
    "killed_subagent_count",
    "assistant_turns",
    "input_tokens",
    "cache_write_tokens",
    "cache_read_tokens",
    "output_tokens",
    "partial_usage_turns",
    "unattributed_input_tokens",
    "unattributed_output_tokens",
    "total_tokens",
    "chr",
    "io_ratio",
    "cost_usd",
    "cost_per_mt",
    "tcer",
    "cpe",
    "net_loc",
    "caf",
    "task_type",
    "ta_tcer",
    "score",
    "tier",
    "score_output_axis",
    "score_cost_axis",
    "score_quality_axis",
    "code_added",
    "code_deleted",
    "churn_ratio",
    "unseen_writes",
    "avg_request_latency_ms",
    "session_duration_minutes",
    "active_duration_minutes",
    "read_write_ratio",
    "edit_ratio",
    "exploration_ratio",
    "cache_efficiency",
    "cache_write_ratio",
    "non_cached_input_ratio",
    "high_churn_file_count",
    "test_net_loc",
    "doc_net_loc",
    "test_loc_ratio",
    "doc_loc_ratio",
    "user_msgs",
    "entrypoint",
    "tool_error_count",
    "tool_error_rate",
    "cli_version",
    "model_provider",
    "thread_source",
    "git_branch",
    "git_commit",
    "approval_policy",
    "sandbox_policy",
    "collaboration_mode",
    "reasoning_effort",
    "thinking_count",
    "reasoning_output_tokens",
    "reasoning_output_ratio",
    "model_context_window",
    "peak_input_tokens",
    "context_window_used_ratio",
    "output_tps",
    "est_output_tps",
    "time_to_first_token_sec",
    "task_count",
    "completed_task_count",
    "aborted_task_count",
    "task_completion_rate",
    "compaction_count",
    "web_search_count",
    "image_count",
    "local_image_count",
    "patch_apply_count",
    "patch_apply_success_count",
    "patch_apply_success_rate",
    "rate_limit_snapshots",
    "rate_limit_reached_count",
    "rate_limit_peak_used",
    "files_touched",
    "search_edit_ratio",
    "read_before_write",
    "cache_write_1h_tokens",
    "first_pass_file_ratio",
    "ttft_p95_sec",
    "user_modified_count",
    "revert_events",
    "hook_run_count",
    "hook_error_count",
    "hook_duration_ms_total",
    "queued_input_count",
    "slash_command_count",
    "correction_msg_count",
    "first_prompt_chars",
    "plan_mode_count",
    "read_truncation_count",
    "reasoning_ms_total",
    "patch_diff_added",
    "patch_diff_deleted",
    "source_reported_cost_usd",
    "edit_verify_ratio",
    "first_edit_turn",
    "bash_ratio",
    "retry_loop_count",
    "retry_loop_max_len",
    "turn_cost_max_share",
    "turn_cost_spike_turn",
    "cache_invalidation_events",
    "ai_active_ratio",
    "user_gap_median_min",
    "models",
    "models_label",
];

pub const CSV_EXCLUDED: &[&str] = &[
    "title",
    "path",
    "cwd",
    "git_repository",
    "permission_profile",
    "rate_limit_names",
    "abort_reasons",
    "mcp_calls_by_attr",
    "cost_by_model",
    "tool_calls",
    "tool_variants",
    "subagent_names",
];

fn chart_label(r: &SessionReport) -> String {
    let raw = r
        .meta
        .session_id
        .as_deref()
        .or_else(|| r.meta.path.file_stem().and_then(|s| s.to_str()))
        .unwrap_or_default();
    if r.meta.is_subagent {
        let sub: String = raw.chars().take(11).collect();
        format!("↳{sub}")
    } else {
        raw.chars().take(12).collect()
    }
}

pub fn score_ranking(reports: &[SessionReport]) -> Vec<(String, f64, String)> {
    let mut scored: Vec<&SessionReport> = reports.iter().filter(|r| r.score.is_some()).collect();
    scored.sort_by(|a, b| {
        b.score
            .unwrap_or(0.0)
            .partial_cmp(&a.score.unwrap_or(0.0))
            .unwrap_or(std::cmp::Ordering::Equal)
    });
    scored
        .into_iter()
        .map(|r| {
            (
                chart_label(r),
                r.score.unwrap_or(0.0),
                r.tier.clone().unwrap_or_default(),
            )
        })
        .collect()
}

pub fn score_decompose(report: &SessionReport) -> Option<BTreeMap<String, f64>> {
    report.score?;
    let mut m = BTreeMap::new();
    m.insert(
        "output".to_string(),
        report.score_output_axis.unwrap_or(0.5),
    );
    m.insert("cost".to_string(), report.score_cost_axis.unwrap_or(0.5));
    m.insert(
        "quality".to_string(),
        report.score_quality_axis.unwrap_or(0.5),
    );
    Some(m)
}

pub fn score_decompose_avg(reports: &[SessionReport]) -> Option<BTreeMap<String, f64>> {
    let axes: Vec<BTreeMap<String, f64>> = reports.iter().filter_map(score_decompose).collect();
    if axes.is_empty() {
        return None;
    }
    let n = axes.len() as f64;
    let mut out = BTreeMap::new();
    for k in ["output", "cost", "quality"] {
        let sum: f64 = axes.iter().map(|d| d.get(k).copied().unwrap_or(0.5)).sum();
        out.insert(k.to_string(), sum / n);
    }
    Some(out)
}

fn score_tier_legend() -> String {
    let bands = metrics::score_tier_bands();
    let mut parts = Vec::new();
    for (i, (label, lo)) in bands.iter().enumerate() {
        if i == 0 {
            parts.push(format!("{label}>{lo}"));
        } else if i + 1 == bands.len() {
            parts.push(format!("{label}<{}", bands[i - 1].1));
        } else {
            parts.push(format!("{label}{lo}–{}", bands[i - 1].1));
        }
    }
    parts.join("  ")
}

pub fn text_score_chart(reports: &[SessionReport], width: usize) -> String {
    let ranking = score_ranking(reports);
    if ranking.is_empty() {
        return concat!(
            "综合效率分 chart: no per-session score available\n",
            "  (sessions produced no measurable net code, or LOC is disabled)"
        )
        .to_string();
    }
    let label_w = ranking
        .iter()
        .map(|(l, _, _)| l.chars().count())
        .max()
        .unwrap_or(1);
    let mut out = vec![
        format!("综合效率分 per session  ({})", score_tier_legend()),
        "-".repeat(label_w + width + 20),
    ];
    for (label, score, tier) in ranking {
        let n = ((score / 100.0 * width as f64).round() as usize).clamp(1, width);
        let bar = "█".repeat(n);
        let pad = " ".repeat(width - n);
        let lbl_pad = " ".repeat(label_w.saturating_sub(label.chars().count()));
        out.push(format!(
            "{label}{lbl_pad}  {bar}{pad}  {score:6.2}  {tier}"
        ));
    }
    out.join("\n")
}

fn round6(v: f64) -> f64 {
    (v * 1_000_000.0).round() / 1_000_000.0
}

pub fn report_row_dict(r: &SessionReport) -> Map<String, Value> {
    let u = &r.usage;
    let cost_by_model: BTreeMap<String, f64> = metrics::cost_by_model(u)
        .into_iter()
        .map(|(m, c)| (m, round6(c)))
        .collect();
    let models_sorted: Vec<String> = u.models.iter().cloned().collect();
    let rate_limit_names: Vec<String> = u.rate_limit_names.iter().cloned().collect();

    let val = json!({
        "session_id": r.meta.session_id,
        "source": r.meta.source,
        "title": r.meta.title,
        "path": r.meta.path.to_string_lossy(),
        "is_subagent": r.meta.is_subagent,
        "subagent_count": r.subagent_count,
        "killed_subagent_count": r.killed_subagent_count,
        "subagent_names": r.subagent_names,
        "cwd": r.meta.cwd,
        "assistant_turns": u.assistant_msgs,
        "input_tokens": u.input_tokens,
        "cache_write_tokens": u.cache_creation_input_tokens,
        "cache_write_1h_tokens": u.cache_write_1h_tokens,
        "cache_read_tokens": u.cache_read_input_tokens,
        "output_tokens": u.output_tokens,
        "partial_usage_turns": u.partial_usage_turns,
        "unattributed_input_tokens": u.unattributed_input_tokens,
        "unattributed_output_tokens": u.unattributed_output_tokens,
        "total_tokens": u.total(),
        "chr": r.chr,
        "io_ratio": r.io_ratio,
        "cost_usd": r.cost,
        "cost_per_mt": r.cost_per_mt,
        "tcer": r.tcer,
        "cpe": r.cpe,
        "net_loc": r.net_loc,
        "caf": r.caf,
        "task_type": r.task_type,
        "ta_tcer": r.ta_tcer,
        "score": r.score,
        "tier": r.tier,
        "score_output_axis": r.score_output_axis,
        "score_cost_axis": r.score_cost_axis,
        "score_quality_axis": r.score_quality_axis,
        "code_added": r.code_added,
        "code_deleted": r.code_deleted,
        "churn_ratio": r.churn_ratio,
        "unseen_writes": r.unseen_writes,
        "started_at": u.started_at,
        "ended_at": u.ended_at,
        "avg_request_latency_ms": r.avg_request_latency_ms,
        "session_duration_minutes": r.session_duration_minutes,
        "active_duration_minutes": r.active_duration_minutes,
        "read_write_ratio": r.read_write_ratio,
        "edit_ratio": r.edit_ratio,
        "exploration_ratio": r.exploration_ratio,
        "cache_efficiency": r.cache_efficiency,
        "cache_write_ratio": r.cache_write_ratio,
        "non_cached_input_ratio": r.non_cached_input_ratio,
        "high_churn_file_count": r.high_churn_file_count,
        "first_pass_file_ratio": r.first_pass_file_ratio,
        "test_net_loc": r.test_net_loc,
        "doc_net_loc": r.doc_net_loc,
        "test_loc_ratio": r.test_loc_ratio,
        "doc_loc_ratio": r.doc_loc_ratio,
        "user_msgs": u.user_msgs,
        "entrypoint": r.meta.entrypoint,
        "cli_version": r.meta.cli_version,
        "model_provider": r.meta.model_provider,
        "thread_source": r.meta.thread_source,
        "git_branch": r.meta.git_branch,
        "git_commit": r.meta.git_commit,
        "git_repository": r.meta.git_repository,
        "approval_policy": r.meta.approval_policy,
        "sandbox_policy": r.meta.sandbox_policy,
        "permission_profile": r.meta.permission_profile,
        "collaboration_mode": r.meta.collaboration_mode,
        "reasoning_effort": r.meta.reasoning_effort,
        "tool_error_count": u.tool_errors,
        "tool_error_rate": r.tool_error_rate,
        "thinking_count": u.thinking_count,
        "reasoning_output_tokens": u.reasoning_output_tokens,
        "reasoning_output_ratio": r.reasoning_output_ratio,
        "model_context_window": u.model_context_window,
        "peak_input_tokens": u.peak_input_tokens,
        "context_window_used_ratio": r.context_window_used_ratio,
        "output_tps": r.output_tps,
        "est_output_tps": r.est_output_tps,
        "time_to_first_token_sec": r.time_to_first_token_sec,
        "task_count": u.task_count,
        "completed_task_count": u.completed_task_count,
        "aborted_task_count": u.aborted_task_count,
        "task_completion_rate": r.task_completion_rate,
        "compaction_count": u.compaction_count,
        "web_search_count": u.web_search_count,
        "image_count": u.image_count,
        "local_image_count": u.local_image_count,
        "patch_apply_count": u.patch_apply_count,
        "patch_apply_success_count": u.patch_apply_success_count,
        "patch_apply_success_rate": r.patch_apply_success_rate,
        "rate_limit_snapshots": u.rate_limit_snapshots,
        "rate_limit_reached_count": u.rate_limit_reached_count,
        "rate_limit_names": rate_limit_names,
        "rate_limit_peak_used": u.rate_limit_peak_used,
        "ttft_p95_sec": r.ttft_p95_sec,
        "abort_reasons": u.abort_reasons,
        "user_modified_count": u.user_modified_count,
        "revert_events": u.revert_events,
        "mcp_calls_by_attr": u.mcp_calls_by_attr,
        "hook_run_count": u.hook_run_count,
        "hook_error_count": u.hook_error_count,
        "hook_duration_ms_total": u.hook_duration_ms_total,
        "queued_input_count": u.queued_input_count,
        "slash_command_count": u.slash_command_count,
        "correction_msg_count": u.correction_msg_count,
        "first_prompt_chars": u.first_prompt_chars,
        "plan_mode_count": u.plan_mode_count,
        "read_truncation_count": u.read_truncation_count,
        "reasoning_ms_total": u.reasoning_ms_total,
        "patch_diff_added": u.patch_diff_added,
        "patch_diff_deleted": u.patch_diff_deleted,
        "source_reported_cost_usd": u.reported_cost_usd,
        "files_touched": r.files_touched,
        "search_edit_ratio": r.search_edit_ratio,
        "read_before_write": r.read_before_write,
        "edit_verify_ratio": r.edit_verify_ratio,
        "first_edit_turn": r.first_edit_turn,
        "bash_ratio": r.bash_ratio,
        "retry_loop_count": r.retry_loop_count,
        "retry_loop_max_len": r.retry_loop_max_len,
        "turn_cost_max_share": r.turn_cost_max_share,
        "turn_cost_spike_turn": r.turn_cost_spike_turn,
        "cache_invalidation_events": r.cache_invalidation_events,
        "ai_active_ratio": r.ai_active_ratio,
        "user_gap_median_min": r.user_gap_median_min,
        "tool_calls": u.tool_calls,
        "tool_variants": u.tool_variants,
        "models": models_sorted,
        "models_label": fmt::models_label(u, 4),
        "cost_by_model": cost_by_model,
    });
    match val {
        Value::Object(map) => map,
        _ => Map::new(),
    }
}

pub fn session_to_json(r: &SessionReport) -> String {
    serde_json::to_string_pretty(&Value::Object(report_row_dict(r)))
        .unwrap_or_else(|_| "{}".to_string())
}

pub fn to_json(reports: &[SessionReport], agg: &SessionReport, n_sessions: usize) -> String {
    let mut agg_map = report_row_dict(agg);
    agg_map.insert("sessions_counted".into(), json!(n_sessions));
    let sessions: Vec<Value> = reports
        .iter()
        .map(|r| Value::Object(report_row_dict(r)))
        .collect();
    let payload = json!({
        "aggregate": Value::Object(agg_map),
        "sessions": sessions,
    });
    serde_json::to_string_pretty(&payload).unwrap_or_else(|_| "{}".to_string())
}

fn csv_escape_cell(s: &str) -> String {
    if s.contains([',', '"', '\r', '\n']) {
        format!("\"{}\"", s.replace('"', "\"\""))
    } else {
        s.to_string()
    }
}

fn csv_format_value(key: &str, v: Option<&Value>) -> String {
    let Some(val) = v else {
        return String::new();
    };
    if key == "models" {
        if let Some(arr) = val.as_array() {
            let joined: Vec<&str> = arr.iter().filter_map(|x| x.as_str()).collect();
            return csv_escape_cell(&joined.join(";"));
        }
    }
    match val {
        Value::Null => String::new(),
        Value::Bool(b) => {
            if *b {
                "True".to_string()
            } else {
                "False".to_string()
            }
        }
        Value::Number(n) => n.to_string(),
        Value::String(s) => csv_escape_cell(s),
        other => csv_escape_cell(&other.to_string()),
    }
}

pub fn to_csv(reports: &[SessionReport]) -> String {
    if reports.is_empty() {
        return String::new();
    }
    let mut out = String::new();
    out.push_str(&CSV_FIELDS.join(","));
    out.push_str("\r\n");
    for r in reports {
        let row = report_row_dict(r);
        let cells: Vec<String> = CSV_FIELDS
            .iter()
            .map(|&field| csv_format_value(field, row.get(field)))
            .collect();
        out.push_str(&cells.join(","));
        out.push_str("\r\n");
    }
    out
}

pub fn to_markdown(
    reports: &[SessionReport],
    agg: &SessionReport,
    n_sessions: usize,
    project_name: &str,
) -> String {
    let u = &agg.usage;
    let proj = if project_name.is_empty() {
        "Project"
    } else {
        project_name
    };
    let mut lines = vec![
        format!("# TCER Report: {proj}"),
        String::new(),
        format!(
            "**{n_sessions} sessions** · **{} tokens** ({} in / {} out) · **{}** @ list price",
            fmt::fmt_int(Some(u.total())),
            fmt::fmt_int(Some(u.total_input())),
            fmt::fmt_int(Some(u.output_tokens)),
            fmt::fmt_money(Some(agg.cost))
        ),
        String::new(),
        "## Summary".to_string(),
        String::new(),
        "| Metric | Value | Note |".to_string(),
        "|--------|-------|------|".to_string(),
        format!(
            "| **Net LOC** | {} | Tool-call derived (git-free) |",
            fmt::fmt_int(agg.net_loc)
        ),
        format!(
            "| **TCER** | {} LOC/Mt | Token → Code efficiency |",
            fmt::fmt_float(agg.tcer, "0.00")
        ),
        format!(
            "| **CPE** | {}/kLOC | Cost per 1000 lines |",
            fmt::fmt_money(agg.cpe)
        ),
        format!(
            "| **CHR** | {} | Cache hit ratio (lower cost) |",
            fmt::fmt_pct(agg.chr)
        ),
        format!(
            "| **Churn** | {} | Self-rework fraction (reworked/added) |",
            fmt::fmt_pct(agg.churn_ratio)
        ),
        format!(
            "| **综合效率分** | {} | Composite efficiency score (0–100) |",
            fmt::fmt_float(agg.score, "0.0")
        ),
        format!(
            "| **Tier** | {} | Efficiency-score rating |",
            agg.tier.as_deref().unwrap_or("-")
        ),
        String::new(),
    ];

    if agg.unseen_writes > 0 {
        lines.extend([
            format!(
                "⚠️ **{} unseen Writes** (F1 exposure)",
                agg.unseen_writes
            ),
            String::new(),
            "**LOC 统计假设**：Write 工具调用假设写入的是新文件（原大小 = 0）。".to_string(),
            "若 Write 覆盖已有文件，added 会高估、deleted 会遗漏。Edit 不受影响。".to_string(),
            "上述计数是残留高估的上界（会话数据带 originalFile 时已自动修正）。".to_string(),
            String::new(),
        ]);
    }

    lines.extend([
        "## Sessions".to_string(),
        String::new(),
        "| Session | Tokens | CHR | Net LOC | TCER | 效率分 | Tier |".to_string(),
        "|---------|--------|-----|---------|------|------|-------|".to_string(),
    ]);

    for r in reports {
        let raw_sid = r
            .meta
            .session_id
            .as_deref()
            .or_else(|| r.meta.path.file_stem().and_then(|s| s.to_str()))
            .unwrap_or_default();
        let sid: String = raw_sid.chars().take(12).collect();
        lines.push(format!(
            "| `{sid}` | {} | {} | {} | {} | {} | {} |",
            fmt::fmt_int(Some(r.usage.total())),
            fmt::fmt_pct(r.chr),
            fmt::fmt_int(r.net_loc),
            fmt::fmt_float(r.tcer, "0.0"),
            fmt::fmt_float(r.score, "0.0"),
            r.tier.as_deref().unwrap_or("-")
        ));
    }

    let chart_ascii = text_score_chart(reports, 40);
    if !chart_ascii.is_empty() {
        lines.extend([
            String::new(),
            "## 综合效率分 Distribution".to_string(),
            String::new(),
            "```".to_string(),
            chart_ascii.trim().to_string(),
            "```".to_string(),
        ]);
    }

    lines.extend([
        String::new(),
        "---".to_string(),
        format!(
            "*Generated by TCER v{} · Models: {} · Window: {} → {}*",
            env!("CARGO_PKG_VERSION"),
            fmt::models_label(u, 4),
            fmt::fmt_dt(u.started_at, fmt::FMT_MINUTE),
            fmt::fmt_dt(u.ended_at, fmt::FMT_MINUTE)
        ),
    ]);

    lines.join("\n")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::models::{SessionMeta, TokenUsage};
    use std::collections::HashSet;

    #[test]
    fn test_csv_fields_and_excluded_cover_report_row_dict_without_drift() {
        let rep = metrics::compute(
            SessionMeta::default(),
            TokenUsage::default(),
            Some(10),
            &metrics::ComputeOptions {
                code_added: Some(12),
                code_deleted: Some(2),
                code_reworked: Some(1),
                ..Default::default()
            },
        );
        let row = report_row_dict(&rep);
        let row_keys: HashSet<&str> = row.keys().map(String::as_str).collect();
        let csv_set: HashSet<&str> = CSV_FIELDS.iter().copied().collect();
        let excl_set: HashSet<&str> = CSV_EXCLUDED.iter().copied().collect();

        assert_eq!(csv_set.len(), CSV_FIELDS.len(), "duplicate CSV_FIELDS");
        assert!(
            csv_set.is_disjoint(&excl_set),
            "CSV_FIELDS and CSV_EXCLUDED overlap"
        );
        let union: HashSet<&str> = csv_set.union(&excl_set).copied().collect();
        assert_eq!(
            row_keys, union,
            "report_row_dict keys drifted from CSV_FIELDS ∪ CSV_EXCLUDED"
        );
    }
}

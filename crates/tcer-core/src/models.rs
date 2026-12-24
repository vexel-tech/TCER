//! Core data structures used across the TCER pipeline.
//!
//! Ported 1:1 from `tcer/core/models.py` with `i64` counters (project aggregates
//! routinely exceed `i32::MAX` 2.14B tokens) and deterministic `BTreeMap`/`BTreeSet`
//! containers.

use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};
use std::path::PathBuf;

pub const EST_SPEED_MIN_OUTPUT_TOKENS: i64 = 200;
pub const EST_SPEED_MIN_DURATION_MS: i64 = 1000;
pub const EST_LATENCY_MIN_MS: i64 = 100;
pub const EST_LATENCY_MAX_MS: i64 = 60 * 60 * 1000;

/// Architectural plane separating direct LLM execution harnesses from meta-orchestration flows.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SourcePlane {
    /// Direct LLM execution agents (Claude Code, Codex, OpenCode, Oh My Pi, Pi, Antigravity).
    NativeHarness,
    /// Meta-orchestration control-plane workflows driving multiple native agents (T3 Code).
    OrchestrationFlow,
}

pub const NATIVE_SOURCES: &[&str] = &[
    "claude",
    "codex",
    "opencode",
    "omp",
    "pi",
    "antigravity",
];

pub const ORCHESTRATION_SOURCES: &[&str] = &["t3"];

pub const ALL_SOURCES: &[&str] = &[
    "claude",
    "codex",
    "opencode",
    "omp",
    "pi",
    "antigravity",
    "t3",
];

pub fn source_plane(source: &str) -> SourcePlane {
    if ORCHESTRATION_SOURCES.contains(&source) {
        SourcePlane::OrchestrationFlow
    } else {
        SourcePlane::NativeHarness
    }
}

/// A source-aware project entry shown by the GUI.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProjectRef {
    pub source: String,
    pub key: String,
    pub display_name: String,
    pub cwd: Option<String>,
    pub path: Option<PathBuf>,
    pub session_paths: Vec<PathBuf>,
    pub config_root: Option<PathBuf>,
}

impl ProjectRef {
    pub fn name(&self) -> &str {
        &self.key
    }

    pub fn plane(&self) -> SourcePlane {
        source_plane(&self.source)
    }
}

/// The billing-relevant token counts for a single model within a session.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ModelUsage {
    pub input_tokens: i64,
    pub cache_creation_input_tokens: i64,
    pub cache_read_input_tokens: i64,
    pub output_tokens: i64,
    /// Subset of `cache_creation_input_tokens` billed at 1h TTL (2x input vs 1.25x for 5m).
    pub cache_write_1h_tokens: i64,
}

impl ModelUsage {
    pub fn add(&mut self, i: i64, cw: i64, cr: i64, o: i64, cw1h: i64) {
        self.input_tokens += i;
        self.cache_creation_input_tokens += cw;
        self.cache_read_input_tokens += cr;
        self.output_tokens += o;
        self.cache_write_1h_tokens += cw1h;
    }

    pub fn total_any(&self) -> i64 {
        self.input_tokens
            + self.output_tokens
            + self.cache_read_input_tokens
            + self.cache_creation_input_tokens
            + self.cache_write_1h_tokens
    }
}

/// One tool call recorded with its 0-based turn position for temporal analysis.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ToolOp {
    pub turn: i64,
    pub tool: String,
    pub path: String,
}

impl ToolOp {
    pub fn new(turn: i64, tool: impl Into<String>, path: impl Into<String>) -> Self {
        Self {
            turn,
            tool: tool.into(),
            path: path.into(),
        }
    }
}

/// Per-turn token/timing record for the session timeline view.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct TurnStat {
    pub turn: i64,
    pub ts: Option<i64>,
    pub input_tokens: i64,
    pub cache_write: i64,
    pub cache_read: i64,
    pub output_tokens: i64,
    pub duration_ms: Option<i64>,
    pub tool_calls: i64,
    pub errors: i64,
    pub model: String,
    pub user_turn: Option<i64>,
}

/// Accumulated token usage and behavioral signals for one session (or an aggregate).
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct TokenUsage {
    pub input_tokens: i64,
    pub cache_creation_input_tokens: i64,
    pub cache_read_input_tokens: i64,
    pub output_tokens: i64,
    pub cache_write_1h_tokens: i64,
    pub models: BTreeSet<String>,
    pub per_model: BTreeMap<String, ModelUsage>,
    pub assistant_msgs: i64,
    pub empty_usage_skipped: i64,
    pub partial_usage_turns: i64,
    pub unattributed_input_tokens: i64,
    pub unattributed_output_tokens: i64,
    pub started_at: Option<i64>,
    pub ended_at: Option<i64>,
    pub tool_calls: BTreeMap<String, i64>,
    pub tool_variants: BTreeMap<String, i64>,
    pub session_duration_ms: Option<i64>,
    pub user_msgs: i64,
    pub tool_errors: i64,
    pub tool_errors_by_tool: BTreeMap<String, i64>,
    pub thinking_count: i64,
    pub tool_ops: Vec<ToolOp>,
    pub turn_stats: Vec<TurnStat>,
    pub user_message_texts: Vec<String>,
    pub reasoning_output_tokens: i64,
    pub model_context_window: Option<i64>,
    pub peak_input_tokens: i64,
    pub time_to_first_token_ms: Option<i64>,
    pub task_count: i64,
    pub completed_task_count: i64,
    pub aborted_task_count: i64,
    pub compaction_count: i64,
    pub compaction_event_count: i64,
    pub compaction_discarded_tokens: i64,
    pub compaction_pre_tokens_max: i64,
    pub compaction_duration_ms_total: i64,
    pub compaction_triggers: BTreeMap<String, i64>,
    pub compaction_turns: Vec<i64>,
    pub turn_net_locs: Vec<(i64, i64, i64)>,
    pub web_search_count: i64,
    pub web_search_end_count: i64,
    pub image_count: i64,
    pub local_image_count: i64,
    pub patch_apply_count: i64,
    pub patch_apply_success_count: i64,
    pub rate_limit_snapshots: i64,
    pub rate_limit_reached_count: i64,
    pub rate_limit_names: BTreeSet<String>,
    pub rate_limit_peak_used: Option<f64>,
    pub ttft_ms_samples: Vec<i64>,
    pub abort_reasons: BTreeMap<String, i64>,
    pub slash_command_count: i64,
    pub correction_msg_count: i64,
    pub first_prompt_chars: i64,
    pub mcp_calls_by_attr: BTreeMap<String, i64>,
    pub hook_run_count: i64,
    pub hook_error_count: i64,
    pub hook_duration_ms_total: i64,
    pub queued_input_count: i64,
    pub plan_mode_count: i64,
    pub read_truncation_count: i64,
    pub reasoning_ms_total: i64,
    pub user_modified_count: i64,
    pub revert_events: i64,
    pub patch_diff_added: i64,
    pub patch_diff_deleted: i64,
    pub reported_cost_usd: Option<f64>,
    pub est_gen_output_tokens: i64,
    pub est_gen_duration_ms: i64,
}

impl TokenUsage {
    /// Book one per-response speed sample if it passes the estimate gates.
    pub fn add_est_gen_sample(&mut self, output_tokens: i64, duration_ms: Option<i64>) -> bool {
        let Some(dur) = duration_ms else {
            return false;
        };
        if !(EST_LATENCY_MIN_MS..=EST_LATENCY_MAX_MS).contains(&dur) {
            return false;
        }
        if output_tokens < EST_SPEED_MIN_OUTPUT_TOKENS || dur < EST_SPEED_MIN_DURATION_MS {
            return false;
        }
        self.est_gen_output_tokens += output_tokens;
        self.est_gen_duration_ms += dur;
        true
    }

    pub fn total_input(&self) -> i64 {
        self.input_tokens + self.cache_creation_input_tokens + self.cache_read_input_tokens
    }

    pub fn total(&self) -> i64 {
        self.total_input() + self.output_tokens
    }

    pub fn effective_turns(&self) -> i64 {
        self.assistant_msgs
    }

    /// Sum of authoritative non-zero AI generation durations across turns, if available.
    pub fn active_duration_ms(&self) -> Option<i64> {
        let mut sum = 0i64;
        let mut any = false;
        for t in &self.turn_stats {
            if let Some(d) = t.duration_ms {
                if d != 0 {
                    sum += d;
                    any = true;
                }
            }
        }
        if any { Some(sum) } else { None }
    }

    /// Return (creating if needed) the mutable per-model bucket for `model`.
    pub fn bucket(&mut self, model: &str) -> &mut ModelUsage {
        self.per_model.entry(model.to_string()).or_default()
    }

    /// Return a new `TokenUsage` that is the sum of `self` and `other` (with turn rebasing).
    pub fn merge(&self, other: &TokenUsage) -> TokenUsage {
        let merged_start = min_opt_i64(self.started_at, other.started_at);
        let merged_end = max_opt_i64(self.ended_at, other.ended_at);
        // Matches Python `if (merged_start and merged_end)` (non-None and non-zero)
        let merged_duration = match (merged_start, merged_end) {
            (Some(s), Some(e)) if s != 0 && e != 0 => Some(e - s),
            _ => None,
        };

        let self_max_turn = if !other.tool_ops.is_empty() {
            self.tool_ops.iter().map(|o| o.turn).max().unwrap_or(-1)
        } else {
            -1
        };
        let self_max_ts_turn = self.turn_stats.iter().map(|t| t.turn).max().unwrap_or(-1);
        let (ops, stats, compactions, locs) = rebase_usage_turns(
            other,
            self_max_turn + 1,
            self_max_ts_turn + 1,
            self.user_msgs,
        );

        let mut models = self.models.clone();
        models.extend(other.models.iter().cloned());

        let mut rate_limit_names = self.rate_limit_names.clone();
        rate_limit_names.extend(other.rate_limit_names.iter().cloned());

        let mut tool_ops = Vec::with_capacity(self.tool_ops.len() + ops.len());
        tool_ops.extend(self.tool_ops.iter().cloned());
        tool_ops.extend(ops);

        let mut turn_stats = Vec::with_capacity(self.turn_stats.len() + stats.len());
        turn_stats.extend(self.turn_stats.iter().cloned());
        turn_stats.extend(stats);

        let mut user_message_texts =
            Vec::with_capacity(self.user_message_texts.len() + other.user_message_texts.len());
        user_message_texts.extend(self.user_message_texts.iter().cloned());
        user_message_texts.extend(other.user_message_texts.iter().cloned());

        let mut compaction_turns =
            Vec::with_capacity(self.compaction_turns.len() + compactions.len());
        compaction_turns.extend_from_slice(&self.compaction_turns);
        compaction_turns.extend(compactions);

        let mut turn_net_locs = Vec::with_capacity(self.turn_net_locs.len() + locs.len());
        turn_net_locs.extend_from_slice(&self.turn_net_locs);
        turn_net_locs.extend(locs);

        let mut ttft_ms_samples =
            Vec::with_capacity(self.ttft_ms_samples.len() + other.ttft_ms_samples.len());
        ttft_ms_samples.extend_from_slice(&self.ttft_ms_samples);
        ttft_ms_samples.extend_from_slice(&other.ttft_ms_samples);

        TokenUsage {
            input_tokens: self.input_tokens + other.input_tokens,
            cache_creation_input_tokens: self.cache_creation_input_tokens
                + other.cache_creation_input_tokens,
            cache_read_input_tokens: self.cache_read_input_tokens + other.cache_read_input_tokens,
            output_tokens: self.output_tokens + other.output_tokens,
            cache_write_1h_tokens: self.cache_write_1h_tokens + other.cache_write_1h_tokens,
            models,
            per_model: merge_per_model(&self.per_model, &other.per_model),
            assistant_msgs: self.assistant_msgs + other.assistant_msgs,
            empty_usage_skipped: self.empty_usage_skipped + other.empty_usage_skipped,
            partial_usage_turns: self.partial_usage_turns + other.partial_usage_turns,
            unattributed_input_tokens: self.unattributed_input_tokens
                + other.unattributed_input_tokens,
            unattributed_output_tokens: self.unattributed_output_tokens
                + other.unattributed_output_tokens,
            started_at: merged_start,
            ended_at: merged_end,
            tool_calls: merge_maps(&self.tool_calls, &other.tool_calls),
            tool_variants: merge_maps(&self.tool_variants, &other.tool_variants),
            session_duration_ms: merged_duration,
            user_msgs: self.user_msgs + other.user_msgs,
            tool_errors: self.tool_errors + other.tool_errors,
            tool_errors_by_tool: merge_maps(&self.tool_errors_by_tool, &other.tool_errors_by_tool),
            thinking_count: self.thinking_count + other.thinking_count,
            tool_ops,
            turn_stats,
            user_message_texts,
            reasoning_output_tokens: self.reasoning_output_tokens + other.reasoning_output_tokens,
            model_context_window: max_opt_i64(
                self.model_context_window,
                other.model_context_window,
            ),
            peak_input_tokens: self.peak_input_tokens.max(other.peak_input_tokens),
            time_to_first_token_ms: min_opt_i64(
                self.time_to_first_token_ms,
                other.time_to_first_token_ms,
            ),
            task_count: self.task_count + other.task_count,
            completed_task_count: self.completed_task_count + other.completed_task_count,
            aborted_task_count: self.aborted_task_count + other.aborted_task_count,
            compaction_count: self.compaction_count + other.compaction_count,
            compaction_event_count: self.compaction_event_count + other.compaction_event_count,
            compaction_discarded_tokens: self.compaction_discarded_tokens
                + other.compaction_discarded_tokens,
            compaction_pre_tokens_max: self
                .compaction_pre_tokens_max
                .max(other.compaction_pre_tokens_max),
            compaction_duration_ms_total: self.compaction_duration_ms_total
                + other.compaction_duration_ms_total,
            compaction_triggers: merge_maps(&self.compaction_triggers, &other.compaction_triggers),
            compaction_turns,
            turn_net_locs,
            web_search_count: self.web_search_count + other.web_search_count,
            web_search_end_count: self.web_search_end_count + other.web_search_end_count,
            image_count: self.image_count + other.image_count,
            local_image_count: self.local_image_count + other.local_image_count,
            patch_apply_count: self.patch_apply_count + other.patch_apply_count,
            patch_apply_success_count: self.patch_apply_success_count
                + other.patch_apply_success_count,
            rate_limit_snapshots: self.rate_limit_snapshots + other.rate_limit_snapshots,
            rate_limit_reached_count: self.rate_limit_reached_count
                + other.rate_limit_reached_count,
            rate_limit_names,
            rate_limit_peak_used: max_opt_f64(
                self.rate_limit_peak_used,
                other.rate_limit_peak_used,
            ),
            ttft_ms_samples,
            abort_reasons: merge_maps(&self.abort_reasons, &other.abort_reasons),
            slash_command_count: self.slash_command_count + other.slash_command_count,
            correction_msg_count: self.correction_msg_count + other.correction_msg_count,
            first_prompt_chars: if self.first_prompt_chars != 0 {
                self.first_prompt_chars
            } else {
                other.first_prompt_chars
            },
            mcp_calls_by_attr: merge_maps(&self.mcp_calls_by_attr, &other.mcp_calls_by_attr),
            hook_run_count: self.hook_run_count + other.hook_run_count,
            hook_error_count: self.hook_error_count + other.hook_error_count,
            hook_duration_ms_total: self.hook_duration_ms_total + other.hook_duration_ms_total,
            queued_input_count: self.queued_input_count + other.queued_input_count,
            plan_mode_count: self.plan_mode_count + other.plan_mode_count,
            read_truncation_count: self.read_truncation_count + other.read_truncation_count,
            reasoning_ms_total: self.reasoning_ms_total + other.reasoning_ms_total,
            user_modified_count: self.user_modified_count + other.user_modified_count,
            revert_events: self.revert_events + other.revert_events,
            patch_diff_added: self.patch_diff_added + other.patch_diff_added,
            patch_diff_deleted: self.patch_diff_deleted + other.patch_diff_deleted,
            reported_cost_usd: sum_opt_f64(self.reported_cost_usd, other.reported_cost_usd),
            est_gen_output_tokens: self.est_gen_output_tokens + other.est_gen_output_tokens,
            est_gen_duration_ms: self.est_gen_duration_ms + other.est_gen_duration_ms,
        }
    }

    /// Merge an iterator of `TokenUsage` in linear time without quadratic Vec copying.
    pub fn merge_many<'a, I>(usages: I) -> TokenUsage
    where
        I: IntoIterator<Item = &'a TokenUsage>,
    {
        let mut total = TokenUsage::default();
        let mut tool_ops: Vec<ToolOp> = Vec::new();
        let mut turn_stats: Vec<TurnStat> = Vec::new();
        let mut compaction_turns: Vec<i64> = Vec::new();
        let mut turn_net_locs: Vec<(i64, i64, i64)> = Vec::new();
        let mut user_message_texts: Vec<String> = Vec::new();
        let mut ttft_ms_samples: Vec<i64> = Vec::new();
        let mut max_op_turn = -1i64;
        let mut max_stat_turn = -1i64;

        for usage in usages {
            let op_offset = max_op_turn + 1;
            let stat_offset = max_stat_turn + 1;
            let (ops, stats, compactions, locs) =
                rebase_usage_turns(usage, op_offset, stat_offset, total.user_msgs);
            if let Some(m) = ops.iter().map(|o| o.turn).max() {
                max_op_turn = max_op_turn.max(m);
            }
            if let Some(m) = stats.iter().map(|t| t.turn).max() {
                max_stat_turn = max_stat_turn.max(m);
            }
            tool_ops.extend(ops);
            turn_stats.extend(stats);
            compaction_turns.extend(compactions);
            turn_net_locs.extend(locs);
            user_message_texts.extend(usage.user_message_texts.iter().cloned());
            ttft_ms_samples.extend_from_slice(&usage.ttft_ms_samples);

            // Merge scalar and map fields without copying Vec fields
            total.input_tokens += usage.input_tokens;
            total.cache_creation_input_tokens += usage.cache_creation_input_tokens;
            total.cache_read_input_tokens += usage.cache_read_input_tokens;
            total.output_tokens += usage.output_tokens;
            total.cache_write_1h_tokens += usage.cache_write_1h_tokens;
            total.models.extend(usage.models.iter().cloned());
            for (model, mu) in &usage.per_model {
                total.per_model.entry(model.clone()).or_default().add(
                    mu.input_tokens,
                    mu.cache_creation_input_tokens,
                    mu.cache_read_input_tokens,
                    mu.output_tokens,
                    mu.cache_write_1h_tokens,
                );
            }
            total.assistant_msgs += usage.assistant_msgs;
            total.empty_usage_skipped += usage.empty_usage_skipped;
            total.partial_usage_turns += usage.partial_usage_turns;
            total.unattributed_input_tokens += usage.unattributed_input_tokens;
            total.unattributed_output_tokens += usage.unattributed_output_tokens;
            total.started_at = min_opt_i64(total.started_at, usage.started_at);
            total.ended_at = max_opt_i64(total.ended_at, usage.ended_at);
            total.session_duration_ms = match (total.started_at, total.ended_at) {
                (Some(s), Some(e)) if s != 0 && e != 0 => Some(e - s),
                _ => None,
            };
            add_into_map(&mut total.tool_calls, &usage.tool_calls);
            add_into_map(&mut total.tool_variants, &usage.tool_variants);
            total.user_msgs += usage.user_msgs;
            total.tool_errors += usage.tool_errors;
            add_into_map(&mut total.tool_errors_by_tool, &usage.tool_errors_by_tool);
            total.thinking_count += usage.thinking_count;
            total.reasoning_output_tokens += usage.reasoning_output_tokens;
            total.model_context_window =
                max_opt_i64(total.model_context_window, usage.model_context_window);
            total.peak_input_tokens = total.peak_input_tokens.max(usage.peak_input_tokens);
            total.time_to_first_token_ms =
                min_opt_i64(total.time_to_first_token_ms, usage.time_to_first_token_ms);
            total.task_count += usage.task_count;
            total.completed_task_count += usage.completed_task_count;
            total.aborted_task_count += usage.aborted_task_count;
            total.compaction_count += usage.compaction_count;
            total.compaction_event_count += usage.compaction_event_count;
            total.compaction_discarded_tokens += usage.compaction_discarded_tokens;
            total.compaction_pre_tokens_max = total
                .compaction_pre_tokens_max
                .max(usage.compaction_pre_tokens_max);
            total.compaction_duration_ms_total += usage.compaction_duration_ms_total;
            add_into_map(&mut total.compaction_triggers, &usage.compaction_triggers);
            total.web_search_count += usage.web_search_count;
            total.web_search_end_count += usage.web_search_end_count;
            total.image_count += usage.image_count;
            total.local_image_count += usage.local_image_count;
            total.patch_apply_count += usage.patch_apply_count;
            total.patch_apply_success_count += usage.patch_apply_success_count;
            total.rate_limit_snapshots += usage.rate_limit_snapshots;
            total.rate_limit_reached_count += usage.rate_limit_reached_count;
            total
                .rate_limit_names
                .extend(usage.rate_limit_names.iter().cloned());
            total.rate_limit_peak_used =
                max_opt_f64(total.rate_limit_peak_used, usage.rate_limit_peak_used);
            add_into_map(&mut total.abort_reasons, &usage.abort_reasons);
            total.slash_command_count += usage.slash_command_count;
            total.correction_msg_count += usage.correction_msg_count;
            if total.first_prompt_chars == 0 {
                total.first_prompt_chars = usage.first_prompt_chars;
            }
            add_into_map(&mut total.mcp_calls_by_attr, &usage.mcp_calls_by_attr);
            total.hook_run_count += usage.hook_run_count;
            total.hook_error_count += usage.hook_error_count;
            total.hook_duration_ms_total += usage.hook_duration_ms_total;
            total.queued_input_count += usage.queued_input_count;
            total.plan_mode_count += usage.plan_mode_count;
            total.read_truncation_count += usage.read_truncation_count;
            total.reasoning_ms_total += usage.reasoning_ms_total;
            total.user_modified_count += usage.user_modified_count;
            total.revert_events += usage.revert_events;
            total.patch_diff_added += usage.patch_diff_added;
            total.patch_diff_deleted += usage.patch_diff_deleted;
            total.reported_cost_usd =
                sum_opt_f64(total.reported_cost_usd, usage.reported_cost_usd);
            total.est_gen_output_tokens += usage.est_gen_output_tokens;
            total.est_gen_duration_ms += usage.est_gen_duration_ms;
        }

        total.tool_ops = tool_ops;
        total.turn_stats = turn_stats;
        total.compaction_turns = compaction_turns;
        total.turn_net_locs = turn_net_locs;
        total.user_message_texts = user_message_texts;
        total.ttft_ms_samples = ttft_ms_samples;
        total
    }
}

fn rebase_usage_turns(
    usage: &TokenUsage,
    op_offset: i64,
    stat_offset: i64,
    user_offset: i64,
) -> (Vec<ToolOp>, Vec<TurnStat>, Vec<i64>, Vec<(i64, i64, i64)>) {
    let ops = usage
        .tool_ops
        .iter()
        .map(|o| ToolOp {
            turn: o.turn + op_offset,
            tool: o.tool.clone(),
            path: o.path.clone(),
        })
        .collect();
    let stats = usage
        .turn_stats
        .iter()
        .map(|t| TurnStat {
            turn: t.turn + stat_offset,
            ts: t.ts,
            input_tokens: t.input_tokens,
            cache_write: t.cache_write,
            cache_read: t.cache_read,
            output_tokens: t.output_tokens,
            duration_ms: t.duration_ms,
            tool_calls: t.tool_calls,
            errors: t.errors,
            model: t.model.clone(),
            user_turn: t.user_turn.map(|u| u + user_offset),
        })
        .collect();
    let compactions = usage.compaction_turns.iter().map(|&t| t + stat_offset).collect();
    let locs = usage
        .turn_net_locs
        .iter()
        .map(|&(t, a, d)| (t + stat_offset, a, d))
        .collect();
    (ops, stats, compactions, locs)
}

fn merge_per_model(
    a: &BTreeMap<String, ModelUsage>,
    b: &BTreeMap<String, ModelUsage>,
) -> BTreeMap<String, ModelUsage> {
    let mut out = a.clone();
    for (model, mu) in b {
        out.entry(model.clone()).or_default().add(
            mu.input_tokens,
            mu.cache_creation_input_tokens,
            mu.cache_read_input_tokens,
            mu.output_tokens,
            mu.cache_write_1h_tokens,
        );
    }
    out
}

fn merge_maps(a: &BTreeMap<String, i64>, b: &BTreeMap<String, i64>) -> BTreeMap<String, i64> {
    let mut out = a.clone();
    add_into_map(&mut out, b);
    out
}

fn add_into_map(dst: &mut BTreeMap<String, i64>, src: &BTreeMap<String, i64>) {
    for (k, &v) in src {
        *dst.entry(k.clone()).or_insert(0) += v;
    }
}

fn min_opt_i64(a: Option<i64>, b: Option<i64>) -> Option<i64> {
    match (a, b) {
        (Some(x), Some(y)) => Some(x.min(y)),
        (Some(x), None) => Some(x),
        (None, Some(y)) => Some(y),
        (None, None) => None,
    }
}

fn max_opt_i64(a: Option<i64>, b: Option<i64>) -> Option<i64> {
    match (a, b) {
        (Some(x), Some(y)) => Some(x.max(y)),
        (Some(x), None) => Some(x),
        (None, Some(y)) => Some(y),
        (None, None) => None,
    }
}

fn max_opt_f64(a: Option<f64>, b: Option<f64>) -> Option<f64> {
    match (a, b) {
        (Some(x), Some(y)) => Some(x.max(y)),
        (Some(x), None) => Some(x),
        (None, Some(y)) => Some(y),
        (None, None) => None,
    }
}

fn sum_opt_f64(a: Option<f64>, b: Option<f64>) -> Option<f64> {
    match (a, b) {
        (None, None) => None,
        (x, y) => Some(x.unwrap_or(0.0) + y.unwrap_or(0.0)),
    }
}

/// Strong/weak upstream reference from a T3 execution unit to its native session.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct NativeExecutionRef {
    pub native_id: String,
    pub driver: String,
    pub strength: String,
    pub kind: String,
    pub provider_instance_id: String,
}

impl Default for NativeExecutionRef {
    fn default() -> Self {
        Self {
            native_id: String::new(),
            driver: String::new(),
            strength: String::new(),
            kind: "thread".to_string(),
            provider_instance_id: String::new(),
        }
    }
}

/// One delegated execution unit in an orchestration tree.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct OrchestrationUnit {
    pub unit_id: String,
    pub title: Option<String>,
    pub status: String,
    pub origin: String,
    pub provider_instance_id: String,
    pub provider_key: String,
    pub driver: String,
    pub model: String,
    pub depth: i64,
    pub started_at: Option<i64>,
    pub completed_at: Option<i64>,
    pub cost_usd: Option<f64>,
    pub input_tokens: i64,
    pub cache_creation_input_tokens: i64,
    pub cache_read_input_tokens: i64,
    pub output_tokens: i64,
    pub assistant_turns: i64,
    pub partial_usage_turns: i64,
    pub empty_usage_skipped: i64,
    pub unattributed_input_tokens: i64,
    pub unattributed_output_tokens: i64,
    pub native_ref: Option<NativeExecutionRef>,
}

/// Cross-source metering & LOC reconciliation entry linking an orchestration flow node
/// to its underlying local native harness session (`claude` / `antigravity` / `codex`).
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct ExecutionReconciliation {
    pub key: String,
    pub native_id: String,
    pub source: String,
    /// `consistent` / `native_detailed` / `native_covering` / `divergent` / `native_missing` / `native_authoritative`
    pub status: String,
    pub t3_usage: Option<TokenUsage>,
    pub native_usage: Option<TokenUsage>,
    pub note: String,
    pub t3_tokens: i64,
    pub native_tokens: i64,
    pub t3_cost_usd: Option<f64>,
    pub native_cost_usd: Option<f64>,
    pub t3_loc_added: i64,
    pub t3_loc_deleted: i64,
    pub native_loc_added: i64,
    pub native_loc_deleted: i64,
    /// `consistent` / `divergent` / `unknown`
    pub loc_status: String,
    pub loc_overlap_added: i64,
    pub loc_overlap_deleted: i64,
    pub loc_matched_events: i64,
    pub t3_user_msgs: i64,
    pub native_user_msgs: i64,
    pub user_msg_overlap: i64,
    pub native_path: Option<PathBuf>,
}

/// Orchestration metadata attached to a root orchestration flow report.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct OrchestrationInfo {
    pub provider_chain: Vec<String>,
    pub units: Vec<OrchestrationUnit>,
    pub native_refs: Vec<NativeExecutionRef>,
}

/// Lightweight metadata for a session or orchestration flow.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SessionMeta {
    pub session_id: Option<String>,
    pub cwd: Option<String>,
    pub title: Option<String>,
    pub path: PathBuf,
    pub is_subagent: bool,
    pub entrypoint: Option<String>,
    pub source: String,
    pub cli_version: Option<String>,
    pub model_provider: Option<String>,
    pub thread_source: Option<String>,
    pub git_branch: Option<String>,
    pub git_commit: Option<String>,
    pub git_repository: Option<String>,
    pub approval_policy: Option<String>,
    pub sandbox_policy: Option<String>,
    pub permission_profile: Option<String>,
    pub collaboration_mode: Option<String>,
    pub reasoning_effort: Option<String>,
}

impl SessionMeta {
    pub fn plane(&self) -> SourcePlane {
        source_plane(&self.source)
    }
}

impl Default for SessionMeta {
    fn default() -> Self {
        Self {
            session_id: None,
            cwd: None,
            title: None,
            path: PathBuf::new(),
            is_subagent: false,
            entrypoint: None,
            source: "claude".to_string(),
            cli_version: None,
            model_provider: None,
            thread_source: None,
            git_branch: None,
            git_commit: None,
            git_repository: None,
            approval_policy: None,
            sandbox_policy: None,
            permission_profile: None,
            collaboration_mode: None,
            reasoning_effort: None,
        }
    }
}

/// A fully computed per-session, per-flow, or project-aggregate report.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct SessionReport {
    pub meta: SessionMeta,
    pub usage: TokenUsage,
    pub chr: Option<f64>,
    pub io_ratio: Option<f64>,
    pub cost: f64,
    pub cost_per_mt: Option<f64>,
    pub net_loc: Option<i64>,
    pub tcer: Option<f64>,
    pub cpe: Option<f64>,
    // --- G6 & preserved core scoring ---
    pub caf: Option<f64>,
    pub task_type: Option<String>,
    pub task_category: Option<String>,
    pub ttaf: Option<f64>,
    pub ntcer: Option<f64>,
    pub ta_tcer: Option<f64>,
    pub score: Option<f64>,
    pub tier: Option<String>,
    pub score_output_axis: Option<f64>,
    pub score_cost_axis: Option<f64>,
    pub score_quality_axis: Option<f64>,
    // --- G4 code output & quality ---
    pub code_added: Option<i64>,
    pub code_deleted: Option<i64>,
    pub code_reworked: Option<i64>,
    pub subagent_count: i64,
    pub killed_subagent_count: i64,
    pub subagent_names: Vec<String>,
    pub orchestration: Option<OrchestrationInfo>,
    pub reconciliation: Vec<ExecutionReconciliation>,
    pub churn_ratio: Option<f64>,
    pub unseen_writes: i64,
    // --- timing metrics ---
    pub avg_request_latency_ms: Option<f64>,
    pub session_duration_minutes: Option<f64>,
    pub active_duration_minutes: Option<f64>,
    // --- tool usage pattern ---
    pub read_write_ratio: Option<f64>,
    pub edit_ratio: Option<f64>,
    pub exploration_ratio: Option<f64>,
    pub subagent_density: Option<f64>,
    // --- context efficiency ---
    pub cache_efficiency: Option<f64>,
    pub cache_write_ratio: Option<f64>,
    pub non_cached_input_ratio: Option<f64>,
    // --- file-level quality ---
    pub high_churn_file_count: i64,
    pub high_churn_details: Option<BTreeMap<String, i64>>,
    pub first_pass_file_ratio: Option<f64>,
    pub test_net_loc: Option<i64>,
    pub doc_net_loc: Option<i64>,
    pub test_loc_ratio: Option<f64>,
    pub doc_loc_ratio: Option<f64>,
    // --- new quality metrics ---
    pub tool_error_rate: Option<f64>,
    pub files_touched: i64,
    pub files_touched_details: Option<BTreeMap<String, i64>>,
    pub searched_paths_details: Option<BTreeMap<String, i64>>,
    pub thinking_count: i64,
    pub search_edit_ratio: Option<f64>,
    pub read_before_write: Option<f64>,
    pub edit_verify_ratio: Option<f64>,
    pub first_edit_turn: Option<i64>,
    pub bash_ratio: Option<f64>,
    // --- retry loops ---
    pub retry_loop_count: i64,
    pub retry_loop_max_len: i64,
    pub retry_loop_details: Option<BTreeMap<String, i64>>,
    // --- single-turn cost anomaly ---
    pub turn_cost_max_share: Option<f64>,
    pub turn_cost_spike_turn: Option<i64>,
    pub cache_invalidation_events: i64,
    // --- human-AI activity structure ---
    pub ai_active_ratio: Option<f64>,
    pub user_gap_median_min: Option<f64>,
    // --- segmented decay ---
    pub efficiency_decay_ratio: Option<f64>,
    pub memory_files: Option<Vec<String>>,
    pub memory_dir: Option<String>,
    // --- Codex / local-agent runtime metrics ---
    pub time_to_first_token_sec: Option<f64>,
    pub ttft_p95_sec: Option<f64>,
    pub task_completion_rate: Option<f64>,
    pub patch_apply_success_rate: Option<f64>,
    pub context_window_used_ratio: Option<f64>,
    pub reasoning_output_ratio: Option<f64>,
    pub est_output_tps: Option<f64>,
    pub output_tps: Option<f64>,
    pub cost_reported_ratio: Option<f64>,
    pub loc_patch_agreement: Option<f64>,
}

#[cfg(test)]
mod tests {
    use super::*;

    fn populated_usage() -> TokenUsage {
        let mut u = TokenUsage {
            input_tokens: 101,
            cache_creation_input_tokens: 102,
            cache_read_input_tokens: 103,
            output_tokens: 104,
            cache_write_1h_tokens: 105,
            models: BTreeSet::from(["model-a".into(), "model-b".into()]),
            per_model: BTreeMap::new(),
            assistant_msgs: 106,
            empty_usage_skipped: 107,
            partial_usage_turns: 108,
            unattributed_input_tokens: 109,
            unattributed_output_tokens: 110,
            started_at: Some(1_700_000_000_000),
            ended_at: Some(1_700_000_060_000),
            tool_calls: BTreeMap::from([("Read".into(), 3), ("Edit".into(), 2)]),
            tool_variants: BTreeMap::from([("Skill:dataviz".into(), 2), ("Agent:Explore".into(), 1)]),
            session_duration_ms: Some(60_000),
            user_msgs: 111,
            tool_errors: 112,
            tool_errors_by_tool: BTreeMap::from([("Edit".into(), 1)]),
            thinking_count: 113,
            tool_ops: vec![ToolOp::new(0, "Read", "a.py"), ToolOp::new(1, "Edit", "a.py")],
            turn_stats: vec![TurnStat {
                turn: 0,
                ts: Some(1_700_000_000_000),
                input_tokens: 5,
                output_tokens: 3,
                duration_ms: Some(100),
                user_turn: Some(1),
                ..Default::default()
            }],
            user_message_texts: vec!["你好".into()],
            reasoning_output_tokens: 114,
            model_context_window: Some(115),
            peak_input_tokens: 116,
            time_to_first_token_ms: Some(117),
            task_count: 118,
            completed_task_count: 119,
            aborted_task_count: 120,
            compaction_count: 121,
            compaction_event_count: 122,
            compaction_discarded_tokens: 123,
            compaction_pre_tokens_max: 124,
            compaction_duration_ms_total: 125,
            compaction_triggers: BTreeMap::from([("auto".into(), 2)]),
            compaction_turns: vec![3, 7],
            turn_net_locs: vec![(0, 5, 2), (1, 3, 0)],
            web_search_count: 126,
            web_search_end_count: 127,
            image_count: 128,
            local_image_count: 129,
            patch_apply_count: 130,
            patch_apply_success_count: 131,
            rate_limit_snapshots: 132,
            rate_limit_reached_count: 133,
            rate_limit_names: BTreeSet::from(["primary".into()]),
            rate_limit_peak_used: Some(0.85),
            ttft_ms_samples: vec![500, 900],
            abort_reasons: BTreeMap::from([("interrupted".into(), 2)]),
            slash_command_count: 134,
            correction_msg_count: 135,
            first_prompt_chars: 136,
            mcp_calls_by_attr: BTreeMap::from([("monolith/editor_query".into(), 3)]),
            hook_run_count: 137,
            hook_error_count: 138,
            hook_duration_ms_total: 139,
            queued_input_count: 140,
            plan_mode_count: 141,
            read_truncation_count: 142,
            reasoning_ms_total: 143,
            user_modified_count: 144,
            revert_events: 145,
            patch_diff_added: 146,
            patch_diff_deleted: 147,
            reported_cost_usd: Some(1.25),
            est_gen_output_tokens: 148,
            est_gen_duration_ms: 149,
        };
        u.bucket("model-a").add(10, 2, 3, 4, 1);
        u
    }

    #[test]
    fn test_merge_with_empty_preserves_every_field() {
        let a = populated_usage();
        assert_eq!(a.merge(&TokenUsage::default()), a);
        assert_eq!(TokenUsage::default().merge(&a), a);
    }

    #[test]
    fn test_merge_many_matches_pairwise_merge() {
        let a = populated_usage();
        let b = populated_usage();
        let pairwise = a.merge(&b);
        let batch = TokenUsage::merge_many([&a, &b]);
        assert_eq!(pairwise, batch);
        assert_eq!(batch.turn_stats[1].turn, 1);
        assert_eq!(batch.turn_stats[1].user_turn, Some(1 + 111));
        assert_eq!(batch.tool_ops[2].turn, 2);
        assert_eq!(batch.compaction_turns, vec![3, 7, 4, 8]);
        assert_eq!(batch.turn_net_locs, vec![(0, 5, 2), (1, 3, 0), (1, 5, 2), (2, 3, 0)]);
    }
}

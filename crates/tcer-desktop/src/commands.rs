//! Typed Tauri v2 IPC commands and headless-testable service layer for Workbench 3.0.
//!
//! Design invariants:
//! 1. **100% `metric_defs` SSOT**: Every `SessionReport` and `ModelComparison` returned over IPC
//!    is bundled with `display_values` (`metric_defs::report_values` / `model_display`) and
//!    `raw_values` (`metric_defs::raw_value` / `model_raw`) computed in Rust, guaranteeing
//!    byte-for-byte parity with `html_report.rs` and zero JS formatting drift.
//! 2. **Strict Offline Boundary**: Zero network requests are ever triggered automatically;
//!    every LLM / TypeSafe Jev request requires a two-step `prepare_llm_request_cmd` (purely
//!    offline prompt + token estimate preview) followed by `execute_confirmed_llm_cmd` with an
//!    enforced `confirmed == true` gate.
//! 3. **Cooperative Cancellation**: Switching projects or sessions atomically flips the active
//!    `AtomicBool` flag so background threads abort cleanly within milliseconds.

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::fs;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};
use sha2::{Digest, Sha256};
use tauri::{AppHandle, Emitter, State};

use tcer_core::analyze::{
    self, AnalyzeOptions, CrossSourceModelRow, FileHotspot, ModelSwitchStats, ModelTransitionRow,
    ProjectAnalysis, RealProjectSummaryRow, ToolProfile,
};
use tcer_core::artifacts::{self, Artifact};
use tcer_core::cross_source::{self, ReconciliationLedger, T3OriginLink};
use tcer_core::delete::{self, DeleteError, DeleteResult, SessionIdentity};
use tcer_core::export;
use tcer_core::hidden_store::{self, HiddenEntry};
use tcer_core::html_report::{self, OverviewRow};
use tcer_core::insights::{
    self, ActivityOverview, ClaudeMdSuggestion, Insight, Recommendation,
};
use tcer_core::llm_client;
use tcer_core::llm_prompts;
use tcer_core::metric_defs::{self, MetricSchemaBundle};
use tcer_core::metrics::{
    self, ModelComparison, SessionForensics, ToolReliabilityRow, WorkflowDisciplineCounts,
};
use tcer_core::models::{
    NATIVE_SOURCES, NativeExecutionRef, ORCHESTRATION_SOURCES, OrchestrationUnit, ProjectRef,
    SessionMeta, SessionReport, SourcePlane, source_plane,
};
use tcer_core::paths;
use tcer_core::prefs;
use tcer_core::pricing;
use tcer_core::tool_summary::ContentRef;
use tcer_core::transcript::{
    self, DiffLine, FileChangeEntry, SearchHits, Transcript, TranscriptRow, TurnIndexEntry,
    TurnTelemetry,
};
use tcer_core::typesafe_client::{self, TypesafeUsageStats};
use tcer_core::updater::{self, ReleaseInfo};
use tcer_core::upload_client;
use tcer_core::weekly::{self, WeeklyAggregate};

pub const WORKSPACE_CACHE_CAPACITY: usize = 32;
const IDLE_WORKSPACE_CAPACITY: usize = 12;

#[derive(Default)]
pub struct WorkspaceLruCache {
    next_seq: u64,
    entries: HashMap<String, (u64, Arc<ProjectAnalysis>)>,
}

impl WorkspaceLruCache {
    pub fn insert(&mut self, key: String, analysis: Arc<ProjectAnalysis>) {
        self.next_seq = self.next_seq.wrapping_add(1);
        let seq = self.next_seq;
        if let Some(slot) = self.entries.get_mut(&key) {
            *slot = (seq, analysis);
            return;
        }
        self.trim_to(WORKSPACE_CACHE_CAPACITY - 1);
        self.entries.insert(key, (seq, analysis));
    }

    fn trim_to(&mut self, capacity: usize) -> Vec<Arc<ProjectAnalysis>> {
        let mut retired = Vec::new();
        while self.entries.len() > capacity {
            let Some(oldest_key) = self.entries.iter()
                .min_by_key(|(_, (seq, _))| *seq)
                .map(|(key, _)| key.clone()) else { break };
            if let Some((_, analysis)) = self.entries.remove(&oldest_key) {
                retired.push(analysis);
            }
        }
        retired
    }

    pub fn get_and_touch(&mut self, key: &str) -> Option<Arc<ProjectAnalysis>> {
        let slot = self.entries.get_mut(key)?;
        self.next_seq = self.next_seq.wrapping_add(1);
        slot.0 = self.next_seq;
        Some(slot.1.clone())
    }

    #[cfg(test)]
    pub fn contains_key(&self, key: &str) -> bool {
        self.entries.contains_key(key)
    }

    #[cfg(test)]
    pub fn len(&self) -> usize {
        self.entries.len()
    }
}

pub struct DesktopState {
    pub analysis_cancel: Mutex<Arc<AtomicBool>>,
    pub transcript_cancel: Mutex<Arc<AtomicBool>>,
    pub last_analysis: Mutex<Option<Arc<ProjectAnalysis>>>,
    pub workspace_cache: Mutex<WorkspaceLruCache>,
    pub loaded_transcript: Mutex<Option<Arc<Transcript>>>,
    pub cached_release: Mutex<Option<ReleaseInfo>>,
    pub weekly_gen: AtomicU64,
    pub cached_weekly: Mutex<Option<WeeklyAggregate>>,
    pub cached_weekly_digests:
        Mutex<Option<(u64, Arc<HashMap<String, weekly::SessionTranscriptDigest>>)>>,
    pub weekly_digest_build_lock: Mutex<()>,
    pub cached_global_index: Mutex<Option<(u64, Instant, Arc<GlobalSearchIndex>)>>,
    pub global_index_build_lock: Mutex<()>,
}

impl Default for DesktopState {
    fn default() -> Self {
        Self {
            analysis_cancel: Mutex::new(Arc::new(AtomicBool::new(false))),
            transcript_cancel: Mutex::new(Arc::new(AtomicBool::new(false))),
            last_analysis: Mutex::new(None),
            workspace_cache: Mutex::new(WorkspaceLruCache::default()),
            loaded_transcript: Mutex::new(None),
            cached_release: Mutex::new(None),
            weekly_gen: AtomicU64::new(0),
            cached_weekly: Mutex::new(None),
            cached_weekly_digests: Mutex::new(None),
            weekly_digest_build_lock: Mutex::new(()),
            cached_global_index: Mutex::new(None),
            global_index_build_lock: Mutex::new(()),
        }
    }
}

// ---------------------------------------------------------------------------
// IPC DTOs
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SourceDescriptorDto {
    pub id: String,
    pub label: String,
    pub plane: SourcePlane,
    pub subtitle: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct BootstrapBundleDto {
    pub version: String,
    pub native_sources: Vec<SourceDescriptorDto>,
    pub orchestration_sources: Vec<SourceDescriptorDto>,
    pub schema: MetricSchemaBundle,
    pub ui_prefs: Map<String, Value>,
    pub upload_config: prefs::upload_config::StoredUploadConfig,
    pub upload_prefs: prefs::upload_prefs::UploadPrefs,
    pub llm_prefs: prefs::llm::LlmPrefs,
    pub typesafe_usage: TypesafeUsageStats,
    pub typesafe_cost_usd: f64,
    pub hidden_entries: Vec<HiddenEntry>,
    pub saved_reports_count: usize,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ProjectEntryDto {
    pub project_ref: ProjectRef,
    pub has_sessions: bool,
    pub latest_activity_ms: Option<i64>,
    pub plane: SourcePlane,
    pub source_label: String,
    pub icon_key: String,
    #[serde(default)]
    pub workspace_key: String,
    #[serde(default)]
    pub workspace_display: String,
    #[serde(default)]
    pub approx_sessions: usize,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MeteringBadgeDto {
    /// `"exact"` | `"lower_bound"` | `"unmetered"`
    pub kind: String,
    pub label: String,
    pub detail: String,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct EconomicsSummaryDto {
    pub uncached_cost_usd: f64,
    pub cache_net_savings_usd: f64,
    pub cache_savings_pct: Option<f64>,
    #[serde(default)]
    pub cache_1h_premium_usd: f64,
    #[serde(default)]
    pub subagent_or_untracked_cost_usd: f64,
    pub cost_per_prompt_usd: Option<f64>,
    pub tokens_per_net_loc: Option<f64>,
    pub turn_costs_usd: Vec<f64>,
    pub inferred_task_category: String,
    pub size_bucket: String,
    pub anomaly_flags: Vec<String>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct SubagentBreakdownDto {
    pub main_tokens: i64,
    pub subagent_tokens: i64,
    pub subagent_token_share_pct: f64,
    pub main_cost_usd: f64,
    pub subagent_cost_usd: f64,
    pub subagent_cost_share_pct: f64,
    pub subagent_chr: Option<f64>,
    pub subagent_count: i64,
    pub killed_subagent_count: i64,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct DriverShareDto {
    pub driver: String,
    pub unit_count: usize,
    pub tokens: i64,
    pub cost_usd: f64,
    pub token_share_pct: f64,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct OrchestrationAnalyticsDto {
    pub parent_by_unit: BTreeMap<String, String>,
    pub max_depth: i64,
    pub root_direct_tokens: i64,
    pub delegated_tokens: i64,
    pub delegated_token_share_pct: f64,
    pub root_direct_cost_usd: f64,
    pub delegated_cost_usd: f64,
    pub parallel_speedup_ratio: Option<f64>,
    pub driver_shares: Vec<DriverShareDto>,
    pub metered_tokens: i64,
    pub unattributed_tokens: i64,
    pub unattributed_share_pct: f64,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct DistributionStatsDto {
    pub count: usize,
    pub min: f64,
    pub p25: f64,
    pub p50: f64,
    pub p75: f64,
    pub p90: f64,
    pub max: f64,
    pub mean: f64,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct CohortRowDto {
    pub key: String,
    pub label: String,
    pub session_count: usize,
    pub total_cost: f64,
    pub cost_share_pct: f64,
    pub total_tokens: i64,
    pub net_loc: i64,
    pub loc_share_pct: f64,
    pub p50_cost: Option<f64>,
    pub p90_cost: Option<f64>,
    pub cache_net_savings_usd: f64,
    pub agg_tcer: Option<f64>,
    pub agg_cpe: Option<f64>,
    pub agg_chr: Option<f64>,
    pub agg_churn: Option<f64>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct ProjectAnalyticsDto {
    pub distributions: BTreeMap<String, DistributionStatsDto>,
    pub recent_vs_prior_cost_pct: Option<f64>,
    pub recent_vs_prior_tcer_pct: Option<f64>,
    pub recent_vs_prior_chr_pp: Option<f64>,
    pub task_cohorts: Vec<CohortRowDto>,
    pub scale_cohorts: Vec<CohortRowDto>,
    pub health_cohorts: Vec<CohortRowDto>,
    #[serde(default)]
    pub subagent_cohorts: Vec<CohortRowDto>,
    pub anomaly_session_count: usize,
    #[serde(default)]
    pub model_transitions: Vec<ModelTransitionRow>,
    #[serde(default)]
    pub tool_reliability: Vec<ToolReliabilityRow>,
    #[serde(default)]
    pub workflow_funnel: WorkflowDisciplineCounts,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ReportEnvelopeDto {
    pub report: SessionReport,
    pub display_values: BTreeMap<String, String>,
    pub raw_values: BTreeMap<String, Option<f64>>,
    pub insights: Vec<Insight>,
    pub metering_badge: MeteringBadgeDto,
    pub economics: EconomicsSummaryDto,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tool_profile: Option<ToolProfile>,
    #[serde(default)]
    pub forensics: SessionForensics,
    #[serde(default)]
    pub subagent_breakdown: Option<SubagentBreakdownDto>,
    #[serde(default)]
    pub t3_origin: Option<T3OriginLink>,
    #[serde(default)]
    pub orchestration_analytics: Option<OrchestrationAnalyticsDto>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ModelRowDto {
    pub comparison: ModelComparison,
    pub display_values: BTreeMap<String, String>,
    pub raw_values: BTreeMap<String, Option<f64>>,
    pub vendor: String,
    pub canonical_key: Option<String>,
    pub pricing_note: Option<String>,
    pub is_default_fallback: bool,
    pub rates: pricing::Rates,
    pub uncached_cost_usd: f64,
    pub cache_net_savings_usd: f64,
    pub cache_savings_pct: Option<f64>,
    pub effective_cost_per_mt: Option<f64>,
    pub cache_1h_share_pct: Option<f64>,
    pub turn_count: i64,
    pub mixed_session_count: i64,
    pub turn_tool_calls: i64,
    pub turn_tool_errors: i64,
    pub turn_tool_error_rate: Option<f64>,
    pub authoritative_output_tps: Option<f64>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AnalyzedProjectDto {
    pub project_hash: String,
    pub source: String,
    pub source_label: String,
    pub icon_key: String,
    pub plane: SourcePlane,
    pub project_ref: Option<ProjectRef>,
    pub code_dir: Option<String>,
    pub n_sessions: usize,
    pub n_subagents: usize,
    pub n_killed_subagents: i64,
    pub aggregate: ReportEnvelopeDto,
    pub sessions: Vec<ReportEnvelopeDto>,
    pub models: Vec<ModelRowDto>,
    pub cross_source_models: Vec<CrossSourceModelRow>,
    pub file_hotspots: Vec<FileHotspot>,
    pub model_switch_stats: ModelSwitchStats,
    pub tool_profile: ToolProfile,
    pub project_insights: Vec<Insight>,
    pub activity_overview: ActivityOverview,
    pub claude_md_suggestions: Vec<ClaudeMdSuggestion>,
    pub feature_suggestions: Vec<Recommendation>,
    pub horizon_suggestions: Vec<Recommendation>,
    pub reconciliation_ledger: Option<ReconciliationLedger>,
    pub analytics: ProjectAnalyticsDto,
    #[serde(default)]
    pub member_refs: Vec<ProjectRef>,
    #[serde(default)]
    pub active_sources: Vec<String>,
    #[serde(default)]
    pub insight_session_matches: BTreeMap<String, Vec<usize>>,
    #[serde(default)]
    pub period_comparison: Option<PeriodComparisonDto>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct PeriodComparisonDto {
    pub window_days: i64,
    pub prev_since: String,
    pub prev_until: String,
    pub prev_sessions: usize,
    pub prev_cost_usd: f64,
    pub prev_tokens: i64,
    pub prev_net_loc: i64,
    pub prev_tcer: Option<f64>,
    pub prev_chr_pct: Option<f64>,
    pub prev_rework_pct: Option<f64>,
    pub cost_delta_pct: Option<f64>,
    pub net_loc_delta_pct: Option<f64>,
    pub tcer_delta_pct: Option<f64>,
    pub chr_delta_pt: Option<f64>,
    pub sessions_delta: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SubagentEntryDto {
    pub id: String,
    pub label: String,
    pub agent_type: Option<String>,
    pub source: String,
    pub path: String,
    pub session_id: Option<String>,
    pub model: Option<String>,
    pub turns: i64,
    pub tool_calls: i64,
    pub tool_errors: i64,
    pub total_tokens: i64,
    pub cost_usd: f64,
    pub net_loc: i64,
    pub duration_ms: Option<i64>,
    pub started_at: Option<i64>,
    pub ended_at: Option<i64>,
    pub parent_turn_index: Option<usize>,
    pub parent_step_id: Option<String>,
    pub is_killed: bool,
    pub prompt_preview: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ContextCategoryShareDto {
    pub key: String,
    pub label: String,
    pub color: String,
    pub payload_chars: usize,
    pub est_tokens: i64,
    pub share_pct: f64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ContextCulpritDto {
    pub turn_index: usize,
    pub step_id: Option<String>,
    pub category: String,
    pub title: String,
    pub detail: String,
    pub payload_chars: usize,
    pub line_count: usize,
    pub impact_tokens: i64,
    pub share_pct: f64,
    pub turn_cost_usd: f64,
    pub advice: String,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct ContextBloatAnatomyDto {
    pub peak_context_tokens: i64,
    pub peak_turn: usize,
    pub total_fresh_input_tokens: i64,
    pub cache_read_tokens: i64,
    pub cache_write_tokens: i64,
    pub compaction_count: usize,
    pub compaction_rebuild_cost_usd: f64,
    pub categories: Vec<ContextCategoryShareDto>,
    pub culprits: Vec<ContextCulpritDto>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct GlobalWorkspaceHitDto {
    pub workspace_key: String,
    pub display_name: String,
    pub cwd: Option<String>,
    pub plane: SourcePlane,
    pub primary_ref: ProjectRef,
    pub member_refs: Vec<ProjectRef>,
    pub sources: Vec<String>,
    pub icon_keys: Vec<String>,
    pub session_count: usize,
    pub latest_activity_ms: Option<i64>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct GlobalSessionHitDto {
    pub source: String,
    pub icon_key: String,
    pub plane: SourcePlane,
    pub workspace_name: String,
    pub project_ref: Arc<ProjectRef>,
    pub session_id: Option<String>,
    pub path: String,
    pub title: String,
    pub model: Option<String>,
    pub cost_usd: f64,
    pub net_loc: i64,
    pub total_tokens: i64,
    pub display_values: BTreeMap<String, String>,
    pub metering_badge: MeteringBadgeDto,
    pub ended_at: Option<i64>,
    pub match_kind: String,
    pub match_snippet: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct GlobalFileHitDto {
    pub file_path: String,
    pub turn_index: usize,
    pub tool: String,
    pub source: String,
    pub icon_key: String,
    pub plane: SourcePlane,
    pub workspace_name: String,
    pub project_ref: Arc<ProjectRef>,
    pub session_id: Option<String>,
    pub session_path: String,
    pub session_title: String,
    pub cost_usd: f64,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct GlobalSearchResultsDto {
    pub workspaces: Vec<GlobalWorkspaceHitDto>,
    pub sessions: Vec<GlobalSessionHitDto>,
    pub files: Vec<GlobalFileHitDto>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct SpotlightPreviewDto {
    pub first_prompt: Option<String>,
    pub target_turn_prompt: Option<String>,
    pub turn_count: usize,
    pub tool_calls: usize,
    pub tool_errors: usize,
    pub subagent_calls: usize,
    pub added_lines: usize,
    pub removed_lines: usize,
    pub touched_files: Vec<String>,
    pub resume_cli: Option<String>,
    pub diff_file: Option<String>,
    pub diff_lines: Vec<transcript::DiffLine>,
}

#[derive(Debug, Clone, Default)]
pub struct GlobalSearchIndex {
    pub workspaces: Vec<GlobalWorkspaceHitDto>,
    pub sessions: Vec<IndexedSessionEntry>,
    pub files: Vec<GlobalFileHitDto>,
}

#[derive(Debug, Clone)]
pub struct IndexedSessionEntry {
    pub base: GlobalSessionHitDto,
    pub title_lower: String,
    pub id_lower: String,
    pub ws_lower: String,
    pub model_lower: String,
    pub prompts: Vec<String>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct LiveTelemetryTickDto {
    pub fingerprint: String,
    pub file_count: usize,
    pub total_bytes: u64,
    pub latest_mtime_ms: Option<i64>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ProjectRulePreviewDto {
    pub target_path: String,
    pub target_file: String,
    pub exists: bool,
    pub already_present: bool,
    pub added_sections: Vec<String>,
    pub diff_lines: Vec<DiffLine>,
    pub proposed_content: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ProjectRuleApplyDto {
    pub target_path: String,
    pub target_file: String,
    pub bytes_written: usize,
    pub created_new: bool,
    pub already_present: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TranscriptBundleDto {
    pub transcript: Transcript,
    pub turn_index: Vec<TurnIndexEntry>,
    pub telemetries: Vec<TurnTelemetry>,
    pub file_changes: Vec<FileChangeEntry>,
    pub rows: Vec<TranscriptRow>,
    pub search_hits: Option<SearchHits>,
    pub resume_cli: Option<String>,
    pub cd_resume_bash: Option<String>,
    pub cd_resume_powershell: Option<String>,
    #[serde(default)]
    pub auto_show_injected: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TranscriptSliceDto {
    pub rows: Vec<TranscriptRow>,
    pub search_hits: Option<SearchHits>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ToolDiffDto {
    pub raw_diff: String,
    pub lines: Vec<DiffLine>,
    pub new_code: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct NativeSessionTargetDto {
    pub found: bool,
    pub source: String,
    pub source_label: String,
    pub project_ref: Option<ProjectRef>,
    pub session_id: String,
    pub session_path: Option<String>,
    pub note: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct WeeklyBundleDto {
    pub aggregate: WeeklyAggregate,
    pub offline_markdown: String,
    pub session_details: Vec<String>,
    #[serde(default)]
    pub dedupe_tokens: i64,
    #[serde(default)]
    pub dedupe_cost: f64,
    #[serde(default)]
    pub dedupe_net_loc: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ExportResultDto {
    pub filename: String,
    pub mime_type: String,
    pub content: String,
    pub saved_path: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DeletePreviewItemDto {
    pub identity: SessionIdentity,
    pub effective_mode: String,
    pub official_command: String,
    pub unavailable_reason: String,
    pub unsupported_reason: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DeletePreviewDto {
    pub whole_project: bool,
    pub items: Vec<DeletePreviewItemDto>,
    pub project_commands: Vec<String>,
    pub mode_counts: BTreeMap<String, usize>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DeleteOutcomeDto {
    pub results: Vec<DeleteResult>,
    pub errors: Vec<DeleteError>,
    pub hidden_entries: Vec<HiddenEntry>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PreparedOutboundRequestDto {
    pub task: String,
    pub engine: String, // "llm" | "typesafe"
    pub endpoint_url: String,
    pub model: String,
    pub scopes: Vec<String>,
    pub scope_summary: String,
    pub dialog_detail: String,
    pub estimated_tokens: usize,
    pub system_prompt: String,
    pub user_payload: String,
    #[serde(default)]
    pub payload_sha256: String,
    pub warnings: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ExecutedOutboundResultDto {
    pub task: String,
    pub markdown: String,
    pub structured: Option<Value>,
    pub audit_warnings: Vec<String>,
    pub saved_report_id: Option<String>,
    pub typesafe_usage: TypesafeUsageStats,
    pub typesafe_cost_usd: f64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct UploadPreviewDto {
    pub server_url: String,
    pub has_auth_token: bool,
    pub detail: bool,
    pub semantic_consent: bool,
    pub user_label: String,
    pub project_name: String,
    pub session_count: usize,
    pub payload_bytes: usize,
    pub payload_preview: String,
    #[serde(default)]
    pub payload_sha256: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct UpdateCheckDto {
    pub current_version: String,
    pub has_update: bool,
    pub release: Option<ReleaseInfo>,
    pub rendered_notes: String,
    pub platform_asset_name: Option<String>,
    pub platform_asset_size: Option<u64>,
}

pub const SECRET_MASK: &str = "••••••••";

fn sha256_hex_bytes(bytes: &[u8]) -> String {
    let mut hasher = Sha256::new();
    hasher.update(bytes);
    let digest = hasher.finalize();
    let mut out = String::with_capacity(64);
    for b in digest {
        out.push_str(&format!("{b:02x}"));
    }
    out
}

fn upload_payload_sha256(payload: &Value) -> String {
    let mut cloned = payload.clone();
    if let Some(obj) = cloned.as_object_mut() {
        obj.remove("generated_at");
    }
    let canonical = serde_json::to_vec(&cloned).unwrap_or_default();
    sha256_hex_bytes(&canonical)
}

fn mask_llm_prefs(mut p: prefs::llm::LlmPrefs) -> prefs::llm::LlmPrefs {
    if !p.api_key.trim().is_empty() {
        p.api_key = SECRET_MASK.to_string();
    }
    if !p.typesafe_key.trim().is_empty() {
        p.typesafe_key = SECRET_MASK.to_string();
    }
    p
}

fn mask_upload_config(
    mut c: prefs::upload_config::StoredUploadConfig,
) -> prefs::upload_config::StoredUploadConfig {
    if !c.auth_token.trim().is_empty() {
        c.auth_token = SECRET_MASK.to_string();
    }
    c
}

fn mask_ui_prefs(mut m: Map<String, Value>) -> Map<String, Value> {
    if let Some(Value::Object(up)) = m.get_mut("upload") {
        if up
            .get("auth_token")
            .and_then(|v| v.as_str())
            .is_some_and(|s| !s.trim().is_empty())
        {
            up.insert("auth_token".to_string(), Value::String(SECRET_MASK.to_string()));
        }
    }
    m
}

fn transcript_for_display(tr: &Transcript, path: &Path, session_id: Option<&str>) -> Transcript {
    let mut wire = tr.for_display();
    tcer_core::transcript_sources::apply_usage_header(
        &mut wire, &tr.source, path, tr.session_id.as_deref().or(session_id),
    );
    wire
}

// ---------------------------------------------------------------------------
// Helpers
// ---------------------------------------------------------------------------

pub fn source_display_label(source: &str) -> &'static str {
    match source {
        "claude" => "Claude Code",
        "codex" => "Codex",
        "opencode" => "OpenCode",
        "omp" => "Oh My Pi",
        "pi" => "Pi",
        "antigravity" => "Antigravity",
        "t3" => "T3 Code",
        _ => "未知来源",
    }
}

fn source_subtitle(source: &str) -> &'static str {
    match source {
        "claude" => "~/.claude 本地会话目录",
        "codex" => "~/.codex 本地会话目录",
        "opencode" => "opencode.db 本地数据库",
        "omp" => "~/.omp 本地会话目录",
        "pi" => "~/.pi 本地会话目录",
        "antigravity" => "~/.gemini/antigravity 本地数据库",
        "t3" => "~/.t3/userdata/statev2.sqlite",
        _ => "",
    }
}

pub fn compute_metering_badge(report: &SessionReport) -> MeteringBadgeDto {
    let u = &report.usage;
    let total_tok = u.total();
    let unattr = u.unattributed_input_tokens + u.unattributed_output_tokens;
    // T3 counts only metered turns in assistant_msgs. A thread with no
    // available usage therefore has zero assistant messages, even with prompts.
    if total_tok == 0 && u.empty_usage_skipped > 0 {
        return MeteringBadgeDto {
            kind: "unmetered".to_string(),
            label: "无用量记录".to_string(),
            detail: format!(
                "有 {} 个回合缺少可计价用量，对应指标显示为「不适用」",
                u.empty_usage_skipped
            ),
        };
    }
    let missing_turns = report.meta.source == "t3" && u.empty_usage_skipped > 0;
    if u.partial_usage_turns > 0 || unattr > 0 || missing_turns {
        let mut reasons = Vec::new();
        if u.partial_usage_turns > 0 {
            reasons.push(format!("{} 个部分记录回合", u.partial_usage_turns));
        }
        if missing_turns {
            reasons.push(format!("{} 个未计量回合", u.empty_usage_skipped));
        }
        if unattr > 0 {
            reasons.push(format!("{} 未归因 Token", unattr));
        }
        return MeteringBadgeDto {
            kind: "lower_bound".to_string(),
            label: format!("≥{} 下限", metric_defs::display(report, "cost")),
            detail: format!(
                "成本与用量为已归因下限（含 {}），未归因部分不计入模型单价",
                reasons.join("，")
            ),
        };
    }
    MeteringBadgeDto {
        kind: "exact".to_string(),
        label: "完整计量".to_string(),
        detail: "所有计费回合均具备模型级 Token 明细".to_string(),
    }
}

fn sorted_quantile(sorted: &[f64], q: f64) -> f64 {
    if sorted.is_empty() {
        return 0.0;
    }
    if sorted.len() == 1 {
        return sorted[0];
    }
    let pos = q.clamp(0.0, 1.0) * ((sorted.len() - 1) as f64);
    let lo = pos.floor() as usize;
    let hi = pos.ceil() as usize;
    if lo == hi {
        sorted[lo]
    } else {
        let frac = pos - (lo as f64);
        sorted[lo] * (1.0 - frac) + sorted[hi] * frac
    }
}

pub fn compute_distribution_stats(values: &[f64]) -> Option<DistributionStatsDto> {
    let mut clean: Vec<f64> = values
        .iter()
        .copied()
        .filter(|v| v.is_finite())
        .collect();
    if clean.is_empty() {
        return None;
    }
    clean.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
    let n = clean.len();
    let mean = clean.iter().sum::<f64>() / (n as f64);
    Some(DistributionStatsDto {
        count: n,
        min: clean[0],
        p25: sorted_quantile(&clean, 0.25),
        p50: sorted_quantile(&clean, 0.50),
        p75: sorted_quantile(&clean, 0.75),
        p90: sorted_quantile(&clean, 0.90),
        max: clean[n - 1],
        mean,
    })
}

pub fn compute_economics_summary(
    report: &SessionReport,
    include_turn_costs: bool,
) -> EconomicsSummaryDto {
    let u = &report.usage;
    let total_tok = u.total();

    // Counterfactual uncached cost using exact per-model pricing table
    let uncached_cost_usd = if !u.per_model.is_empty() {
        u.per_model
            .iter()
            .filter(|(mid, _)| !mid.is_empty() && mid.as_str() != "<synthetic>")
            .map(|(mid, mu)| {
                let r = pricing::resolve(Some(mid));
                let prompt_all =
                    mu.input_tokens + mu.cache_creation_input_tokens + mu.cache_read_input_tokens;
                ((prompt_all as f64) * r.input + (mu.output_tokens as f64) * r.output)
                    / 1_000_000.0
            })
            .sum::<f64>()
    } else if total_tok > 0 {
        let r = if u.models.len() == 1 {
            pricing::resolve(u.models.iter().next().map(String::as_str))
        } else {
            pricing::default_pricing()
        };
        let prompt_all =
            u.input_tokens + u.cache_creation_input_tokens + u.cache_read_input_tokens;
        ((prompt_all as f64) * r.input + (u.output_tokens as f64) * r.output) / 1_000_000.0
    } else {
        0.0
    };

    let cache_net_savings_usd = if total_tok > 0 && uncached_cost_usd > 0.0 {
        uncached_cost_usd - report.cost
    } else {
        0.0
    };
    let cache_savings_pct = if uncached_cost_usd > 1e-9 {
        Some((cache_net_savings_usd / uncached_cost_usd) * 100.0)
    } else {
        None
    };

    let cost_per_prompt_usd = if u.user_msgs > 0 && report.cost > 0.0 {
        Some(report.cost / (u.user_msgs as f64))
    } else {
        None
    };

    let tokens_per_net_loc = match report.net_loc {
        Some(net) if net > 0 && total_tok > 0 => Some((total_tok as f64) / (net as f64)),
        _ => None,
    };

    let fallback_model = if u.models.len() == 1 {
        u.models.iter().next().map(String::as_str)
    } else {
        None
    };

    let cache_1h_premium_usd = if !u.per_model.is_empty() {
        u.per_model
            .iter()
            .filter(|(mid, _)| !mid.is_empty() && mid.as_str() != "<synthetic>")
            .map(|(mid, mu)| {
                let r = pricing::resolve(Some(mid));
                let cw1h = mu
                    .cache_write_1h_tokens
                    .min(mu.cache_creation_input_tokens)
                    .max(0);
                ((cw1h as f64) * r.cache_write * metrics::CACHE_1H_PREMIUM) / 1_000_000.0
            })
            .sum::<f64>()
    } else if u.cache_write_1h_tokens > 0 {
        let r = if let Some(fm) = fallback_model {
            pricing::resolve(Some(fm))
        } else {
            pricing::default_pricing()
        };
        let cw1h = u
            .cache_write_1h_tokens
            .min(u.cache_creation_input_tokens)
            .max(0);
        ((cw1h as f64) * r.cache_write * metrics::CACHE_1H_PREMIUM) / 1_000_000.0
    } else {
        0.0
    };

    let session_ratio_1h = if u.cache_creation_input_tokens > 0 && u.cache_write_1h_tokens > 0 {
        ((u.cache_write_1h_tokens as f64) / (u.cache_creation_input_tokens as f64)).clamp(0.0, 1.0)
    } else {
        0.0
    };

    let model_ratio_1h = |mid: &str| -> f64 {
        if mid.is_empty() || mid == "<synthetic>" {
            return session_ratio_1h;
        }
        let norm = pricing::normalize(mid);
        let mu_opt = u
            .per_model
            .get(mid)
            .or_else(|| u.per_model.get(&norm));
        if let Some(mu) = mu_opt {
            if mu.cache_creation_input_tokens > 0 && mu.cache_write_1h_tokens > 0 {
                return ((mu.cache_write_1h_tokens as f64)
                    / (mu.cache_creation_input_tokens as f64))
                    .clamp(0.0, 1.0);
            }
            return 0.0;
        }
        session_ratio_1h
    };

    let turn_costs_usd: Vec<f64> = if include_turn_costs {
        u.turn_stats
            .iter()
            .map(|t| {
                let eff_model = if !t.model.is_empty() && t.model != "<synthetic>" {
                    Some(t.model.as_str())
                } else {
                    fallback_model
                };
                let r = match eff_model {
                    Some(m) => pricing::resolve(Some(m)),
                    None => pricing::default_pricing(),
                };
                let base_cost = metrics::cost_from_model_usage(
                    &tcer_core::models::ModelUsage {
                        input_tokens: t.input_tokens,
                        cache_creation_input_tokens: t.cache_write,
                        cache_read_input_tokens: t.cache_read,
                        output_tokens: t.output_tokens,
                        cache_write_1h_tokens: 0,
                    },
                    r,
                );
                let ratio_1h = eff_model.map_or(session_ratio_1h, model_ratio_1h);
                let prem_1h = if t.cache_write > 0 && ratio_1h > 0.0 {
                    ((t.cache_write as f64) * ratio_1h * r.cache_write * metrics::CACHE_1H_PREMIUM)
                        / 1_000_000.0
                } else {
                    0.0
                };
                base_cost + prem_1h
            })
            .collect()
    } else {
        Vec::new()
    };

    let subagent_or_untracked_cost_usd = if include_turn_costs && !turn_costs_usd.is_empty() {
        let turn_sum: f64 = turn_costs_usd.iter().sum();
        let diff = report.cost - turn_sum;
        if diff > 1e-6 { diff } else { 0.0 }
    } else {
        0.0
    };

    let inferred_task_category = report
        .task_category
        .clone()
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| {
            metrics::infer_task_type(&metrics::TaskInferInput {
                net_loc: report.net_loc,
                total_tokens: total_tok,
                exploration_ratio: report.exploration_ratio,
                edit_ratio: report.edit_ratio,
                read_write_ratio: report.read_write_ratio,
                test_net_loc: report.test_net_loc,
                doc_net_loc: report.doc_net_loc,
                tool_error_rate: report.tool_error_rate,
                bash_ratio: report.bash_ratio,
                web_search_count: Some(u.web_search_count),
            })
        });

    let size_bucket = if u.assistant_msgs <= 4 {
        "S".to_string()
    } else if u.assistant_msgs <= 15 {
        "M".to_string()
    } else {
        "L".to_string()
    };

    let mut anomaly_flags = Vec::new();
    if u.tool_errors > 0 {
        anomaly_flags.push("tool_error".to_string());
    }
    if report.retry_loop_count > 0 {
        anomaly_flags.push("retry_loop".to_string());
    }
    if report.churn_ratio.unwrap_or(0.0) >= 0.25 || report.high_churn_file_count > 0 {
        anomaly_flags.push("high_churn".to_string());
    }
    if cache_net_savings_usd < -0.01 && u.cache_creation_input_tokens > 0 {
        anomaly_flags.push("cache_loss".to_string());
    }
    if report.turn_cost_max_share.unwrap_or(0.0) >= 0.45 && u.assistant_msgs >= 4 {
        anomaly_flags.push("cost_spike".to_string());
    }

    EconomicsSummaryDto {
        uncached_cost_usd,
        cache_net_savings_usd,
        cache_savings_pct,
        cache_1h_premium_usd,
        subagent_or_untracked_cost_usd,
        cost_per_prompt_usd,
        tokens_per_net_loc,
        turn_costs_usd,
        inferred_task_category,
        size_bucket,
        anomaly_flags,
    }
}

fn build_cohort_row(
    key: &str,
    label: &str,
    items: &[&ReportEnvelopeDto],
    project_total_cost: f64,
    project_pos_loc: i64,
) -> CohortRowDto {
    let session_count = items.len();
    let mut total_cost = 0.0;
    let mut total_tokens: i64 = 0;
    let mut net_loc: i64 = 0;
    let mut cache_net_savings_usd = 0.0;
    let mut sum_prompt: i64 = 0;
    let mut sum_cache_read: i64 = 0;
    let mut sum_code_added: i64 = 0;
    let mut sum_code_reworked: i64 = 0;
    let mut costs = Vec::with_capacity(session_count);

    for env in items {
        let r = &env.report;
        let u = &r.usage;
        total_cost += r.cost;
        if env.metering_badge.kind != "unmetered" {
            costs.push(r.cost);
        }
        total_tokens += u.total();
        net_loc += r.net_loc.unwrap_or(0);
        cache_net_savings_usd += env.economics.cache_net_savings_usd;
        sum_prompt += u.input_tokens + u.cache_creation_input_tokens + u.cache_read_input_tokens;
        sum_cache_read += u.cache_read_input_tokens;
        sum_code_added += r.code_added.unwrap_or(0).max(0);
        sum_code_reworked += r.code_reworked.unwrap_or(0).max(0);
    }

    let dist = compute_distribution_stats(&costs);
    let cost_share_pct = if project_total_cost > 1e-9 {
        (total_cost / project_total_cost) * 100.0
    } else {
        0.0
    };
    let loc_share_pct = if project_pos_loc > 0 && net_loc > 0 {
        ((net_loc as f64) / (project_pos_loc as f64)) * 100.0
    } else {
        0.0
    };
    let agg_tcer = if total_tokens > 0 {
        Some((net_loc as f64) / ((total_tokens as f64) / 1_000_000.0))
    } else {
        None
    };
    let agg_cpe = if net_loc > 0 && total_cost > 0.0 {
        Some(total_cost / ((net_loc as f64) / 1000.0))
    } else {
        None
    };
    let agg_chr = if sum_prompt > 0 {
        Some(((sum_cache_read as f64) / (sum_prompt as f64)) * 100.0)
    } else {
        None
    };
    let agg_churn = if sum_code_added > 0 {
        Some(((sum_code_reworked as f64) / (sum_code_added as f64)) * 100.0)
    } else {
        None
    };

    CohortRowDto {
        key: key.to_string(),
        label: label.to_string(),
        session_count,
        total_cost,
        cost_share_pct,
        total_tokens,
        net_loc,
        loc_share_pct,
        p50_cost: dist.as_ref().map(|d| d.p50),
        p90_cost: dist.as_ref().map(|d| d.p90),
        cache_net_savings_usd,
        agg_tcer,
        agg_cpe,
        agg_chr,
        agg_churn,
    }
}

pub fn compute_project_analytics(sessions: &[ReportEnvelopeDto]) -> ProjectAnalyticsDto {
    let mut distributions = BTreeMap::new();
    if sessions.is_empty() {
        return ProjectAnalyticsDto::default();
    }

    let metered = || sessions.iter().filter(|s| s.metering_badge.kind != "unmetered");
    let costs: Vec<f64> = metered().map(|s| s.report.cost).collect();
    if let Some(d) = compute_distribution_stats(&costs) {
        distributions.insert("cost".to_string(), d);
    }
    let tcers: Vec<f64> = sessions
        .iter()
        .filter_map(|s| s.report.tcer)
        .collect();
    if let Some(d) = compute_distribution_stats(&tcers) {
        distributions.insert("tcer".to_string(), d);
    }
    let locs: Vec<f64> = sessions
        .iter()
        .filter_map(|s| s.report.net_loc.map(|v| v as f64))
        .collect();
    if let Some(d) = compute_distribution_stats(&locs) {
        distributions.insert("net_loc".to_string(), d);
    }
    let chrs: Vec<f64> = sessions
        .iter()
        .filter_map(|s| s.report.chr.map(|v| v * 100.0))
        .collect();
    if let Some(d) = compute_distribution_stats(&chrs) {
        distributions.insert("chr".to_string(), d);
    }
    let churns: Vec<f64> = sessions
        .iter()
        .filter_map(|s| s.report.churn_ratio.map(|v| v * 100.0))
        .collect();
    if let Some(d) = compute_distribution_stats(&churns) {
        distributions.insert("churn".to_string(), d);
    }
    let durs: Vec<f64> = sessions
        .iter()
        .filter_map(|s| s.report.session_duration_minutes)
        .collect();
    if let Some(d) = compute_distribution_stats(&durs) {
        distributions.insert("duration_min".to_string(), d);
    }
    let toks: Vec<f64> = metered()
        .map(|s| s.report.usage.total() as f64)
        .collect();
    if let Some(d) = compute_distribution_stats(&toks) {
        distributions.insert("tokens".to_string(), d);
    }

    // Recent-half vs Prior-half chronological comparison (Simpson-safe ratios)
    let mut chrono: Vec<&ReportEnvelopeDto> = sessions.iter().collect();
    chrono.sort_by_key(|s| s.report.usage.started_at.or(s.report.usage.ended_at).unwrap_or(0));

    let (recent_vs_prior_cost_pct, recent_vs_prior_tcer_pct, recent_vs_prior_chr_pp) =
        if chrono.len() >= 4 {
            let mid = chrono.len() / 2;
            let prior = &chrono[..mid];
            let recent = &chrono[mid..];
            let prior_row = build_cohort_row("prior", "前期", prior, 1.0, 1);
            let recent_row = build_cohort_row("recent", "近期", recent, 1.0, 1);

            let sample_count = |rows: &[&ReportEnvelopeDto]| {
                rows.iter().filter(|s| s.metering_badge.kind != "unmetered").count()
            };
            let prior_n = sample_count(prior);
            let recent_n = sample_count(recent);
            let cost_delta = if prior_n > 0 && recent_n > 0 && prior_row.total_cost > 1e-6 {
                let p_mean_cost = prior_row.total_cost / prior_n as f64;
                let r_mean_cost = recent_row.total_cost / recent_n as f64;
                Some(((r_mean_cost - p_mean_cost) / p_mean_cost) * 100.0)
            } else {
                None
            };
            let tcer_delta = match (prior_row.agg_tcer, recent_row.agg_tcer) {
                (Some(pt), Some(rt)) if pt.abs() > 1e-6 => Some(((rt - pt) / pt.abs()) * 100.0),
                _ => None,
            };
            let chr_delta = match (prior_row.agg_chr, recent_row.agg_chr) {
                (Some(pc), Some(rc)) => Some(rc - pc),
                _ => None,
            };
            (cost_delta, tcer_delta, chr_delta)
        } else {
            (None, None, None)
        };

    let project_total_cost: f64 = sessions.iter().map(|s| s.report.cost).sum();
    let project_pos_loc_task: i64 = ["code_creation", "code_maintenance", "non_coding"]
        .iter()
        .map(|&k| {
            sessions
                .iter()
                .filter(|s| s.economics.inferred_task_category == k)
                .map(|s| s.report.net_loc.unwrap_or(0))
                .sum::<i64>()
                .max(0)
        })
        .sum();

    let task_defs = [
        ("code_creation", "功能创建"),
        ("code_maintenance", "维护调试"),
        ("non_coding", "探索问答"),
    ];
    let task_cohorts: Vec<CohortRowDto> = task_defs
        .iter()
        .filter_map(|&(k, lbl)| {
            let group: Vec<&ReportEnvelopeDto> = sessions
                .iter()
                .filter(|s| s.economics.inferred_task_category == k)
                .collect();
            if group.is_empty() {
                None
            } else {
                Some(build_cohort_row(
                    k,
                    lbl,
                    &group,
                    project_total_cost,
                    project_pos_loc_task,
                ))
            }
        })
        .collect();

    let project_pos_loc_scale: i64 = ["S", "M", "L"]
        .iter()
        .map(|&k| {
            sessions
                .iter()
                .filter(|s| s.economics.size_bucket == k)
                .map(|s| s.report.net_loc.unwrap_or(0))
                .sum::<i64>()
                .max(0)
        })
        .sum();
    let scale_defs = [
        ("S", "轻量 (1–4 轮)"),
        ("M", "常规 (5–15 轮)"),
        ("L", "长程 (16+ 轮)"),
    ];
    let scale_cohorts: Vec<CohortRowDto> = scale_defs
        .iter()
        .filter_map(|&(k, lbl)| {
            let group: Vec<&ReportEnvelopeDto> = sessions
                .iter()
                .filter(|s| s.economics.size_bucket == k)
                .collect();
            if group.is_empty() {
                None
            } else {
                Some(build_cohort_row(
                    k,
                    lbl,
                    &group,
                    project_total_cost,
                    project_pos_loc_scale,
                ))
            }
        })
        .collect();

    let healthy_group: Vec<&ReportEnvelopeDto> = sessions
        .iter()
        .filter(|s| s.economics.anomaly_flags.is_empty())
        .collect();
    let anomaly_group: Vec<&ReportEnvelopeDto> = sessions
        .iter()
        .filter(|s| !s.economics.anomaly_flags.is_empty())
        .collect();
    let anomaly_session_count = anomaly_group.len();
    let pos_loc_health = healthy_group
        .iter()
        .map(|s| s.report.net_loc.unwrap_or(0))
        .sum::<i64>()
        .max(0)
        + anomaly_group
            .iter()
            .map(|s| s.report.net_loc.unwrap_or(0))
            .sum::<i64>()
            .max(0);

    let mut health_cohorts = Vec::new();
    if !healthy_group.is_empty() {
        health_cohorts.push(build_cohort_row(
            "healthy",
            "平稳收敛",
            &healthy_group,
            project_total_cost,
            pos_loc_health,
        ));
    }
    if !anomaly_group.is_empty() {
        health_cohorts.push(build_cohort_row(
            "anomaly",
            "异常损耗",
            &anomaly_group,
            project_total_cost,
            pos_loc_health,
        ));
    }

    let solo_agent_group: Vec<&ReportEnvelopeDto> = sessions
        .iter()
        .filter(|s| s.report.subagent_count <= 0 && s.report.killed_subagent_count <= 0)
        .collect();
    let subagent_group: Vec<&ReportEnvelopeDto> = sessions
        .iter()
        .filter(|s| s.report.subagent_count > 0 || s.report.killed_subagent_count > 0)
        .collect();
    let pos_loc_sub = solo_agent_group
        .iter()
        .map(|s| s.report.net_loc.unwrap_or(0))
        .sum::<i64>()
        .max(0)
        + subagent_group
            .iter()
            .map(|s| s.report.net_loc.unwrap_or(0))
            .sum::<i64>()
            .max(0);
    let mut subagent_cohorts = Vec::new();
    if !solo_agent_group.is_empty() {
        subagent_cohorts.push(build_cohort_row(
            "solo_agent",
            "单代理执行",
            &solo_agent_group,
            project_total_cost,
            pos_loc_sub,
        ));
    }
    if !subagent_group.is_empty() {
        subagent_cohorts.push(build_cohort_row(
            "subagent_assisted",
            "多代理协同",
            &subagent_group,
            project_total_cost,
            pos_loc_sub,
        ));
    }

    let raw_reports: Vec<SessionReport> = sessions.iter().map(|s| s.report.clone()).collect();
    let model_transitions = analyze::model_transitions(&raw_reports);
    let tool_reliability = metrics::aggregate_tool_reliability(&raw_reports);
    let wf_refs: Vec<&WorkflowDisciplineCounts> = sessions
        .iter()
        .map(|s| &s.forensics.workflow_discipline)
        .collect();
    let workflow_funnel = metrics::aggregate_workflow_discipline(&wf_refs);

    ProjectAnalyticsDto {
        distributions,
        recent_vs_prior_cost_pct,
        recent_vs_prior_tcer_pct,
        recent_vs_prior_chr_pp,
        task_cohorts,
        scale_cohorts,
        health_cohorts,
        subagent_cohorts,
        anomaly_session_count,
        model_transitions,
        tool_reliability,
        workflow_funnel,
    }
}

fn compute_subagent_breakdown(report: &SessionReport) -> Option<SubagentBreakdownDto> {
    if report.subagent_count <= 0 && report.killed_subagent_count <= 0 {
        return None;
    }
    let total_tok = report.usage.total();
    let main_u_opt = if report.meta.path.exists() {
        match report.meta.source.as_str() {
            "claude" | "" => {
                Some(tcer_core::readers::claude::scan_session(&report.meta.path, true, false, true, None).0)
            }
            "codex" => tcer_core::readers::codex::scan_file(&report.meta.path, None)
                .map(|scan| scan.0),
            "omp" | "pi" => Some(tcer_core::cache::get_or_compute(
                &report.meta.path,
                "omp_main_only",
                || tcer_core::readers::omp::aggregate_single(&report.meta.path, false),
            )),
            "antigravity" => Some(tcer_core::cache::get_or_compute(
                &report.meta.path,
                &format!("agy_main_only:{:?}", tcer_core::cache::sqlite_wal_signature(&report.meta.path)),
                || tcer_core::readers::antigravity::aggregate_single(&report.meta.path),
            )),
            "opencode" => report.meta.session_id.as_deref().and_then(|sid| {
                tcer_core::readers::opencode::aggregate_single(&report.meta.path, sid, false)
            }),
            "t3" => report.meta.session_id.as_deref().and_then(|sid| {
                tcer_core::readers::t3::direct_usage_cached(&report.meta.path, sid, false)
            }),
            _ => None,
        }
    } else {
        None
    };

    if let Some(main_u) = main_u_opt {
        let main_tokens = main_u.total().min(total_tok).max(0);
        let subagent_tokens = (total_tok - main_tokens).max(0);
        let main_cost_usd = metrics::cost_usd(&main_u, None).min(report.cost).max(0.0);
        let subagent_cost_usd = (report.cost - main_cost_usd).max(0.0);
        let subagent_token_share_pct = if total_tok > 0 {
            ((subagent_tokens as f64) / (total_tok as f64)) * 100.0
        } else {
            0.0
        };
        let subagent_cost_share_pct = if report.cost > 1e-9 {
            (subagent_cost_usd / report.cost) * 100.0
        } else {
            0.0
        };
        let sub_in = (report.usage.total_input() - main_u.total_input()).max(0);
        let sub_cr =
            (report.usage.cache_read_input_tokens - main_u.cache_read_input_tokens).max(0);
        let subagent_chr = if sub_in > 0 {
            Some(((sub_cr as f64) / (sub_in as f64)) * 100.0)
        } else {
            None
        };
        return Some(SubagentBreakdownDto {
            main_tokens,
            subagent_tokens,
            subagent_token_share_pct,
            main_cost_usd,
            subagent_cost_usd,
            subagent_cost_share_pct,
            subagent_chr,
            subagent_count: report.subagent_count,
            killed_subagent_count: report.killed_subagent_count,
        });
    }

    if let Some(ref orch) = report.orchestration {
        let sub_tok: i64 = orch
            .units
            .iter()
            .map(|u| {
                u.input_tokens
                    + u.cache_creation_input_tokens
                    + u.cache_read_input_tokens
                    + u.output_tokens
            })
            .sum::<i64>()
            .min(total_tok);
        let main_tok = (total_tok - sub_tok).max(0);
        let sub_cost: f64 = orch
            .units
            .iter()
            .filter_map(|u| u.cost_usd)
            .sum::<f64>()
            .min(report.cost);
        let main_cost = (report.cost - sub_cost).max(0.0);
        return Some(SubagentBreakdownDto {
            main_tokens: main_tok,
            subagent_tokens: sub_tok,
            subagent_token_share_pct: if total_tok > 0 {
                ((sub_tok as f64) / (total_tok as f64)) * 100.0
            } else {
                0.0
            },
            main_cost_usd: main_cost,
            subagent_cost_usd: sub_cost,
            subagent_cost_share_pct: if report.cost > 1e-9 {
                (sub_cost / report.cost) * 100.0
            } else {
                0.0
            },
            subagent_chr: None,
            subagent_count: report.subagent_count,
            killed_subagent_count: report.killed_subagent_count,
        });
    }
    None
}

fn compute_orchestration_analytics(report: &SessionReport) -> Option<OrchestrationAnalyticsDto> {
    let orch = report.orchestration.as_ref()?;
    let root_id = report
        .meta
        .session_id
        .clone()
        .unwrap_or_else(|| "root".to_string());
    let mut parent_by_unit: BTreeMap<String, String> = BTreeMap::new();
    let mut depth_stack: HashMap<i64, String> = HashMap::new();
    let mut max_depth = 0i64;
    let mut delegated_tokens = 0i64;
    let mut delegated_cost_usd = 0.0f64;
    let mut sum_unit_dur_ms = 0i64;
    let mut min_start: Option<i64> = report.usage.started_at;
    let mut max_end: Option<i64> = report.usage.ended_at;
    let mut by_driver: BTreeMap<String, (usize, i64, f64)> = BTreeMap::new();

    for unit in &orch.units {
        let d = unit.depth.max(1);
        max_depth = max_depth.max(d);
        let parent = if d <= 1 {
            root_id.clone()
        } else {
            depth_stack
                .get(&(d - 1))
                .cloned()
                .unwrap_or_else(|| root_id.clone())
        };
        parent_by_unit.insert(unit.unit_id.clone(), parent);
        depth_stack.insert(d, unit.unit_id.clone());

        let utok = unit.input_tokens
            + unit.cache_creation_input_tokens
            + unit.cache_read_input_tokens
            + unit.output_tokens;
        let ucost = unit.cost_usd.unwrap_or(0.0);
        delegated_tokens += utok;
        delegated_cost_usd += ucost;

        if let (Some(s), Some(e)) = (unit.started_at, unit.completed_at) {
            if e >= s {
                sum_unit_dur_ms += e - s;
            }
            min_start = Some(min_start.map_or(s, |cur| cur.min(s)));
            max_end = Some(max_end.map_or(e, |cur| cur.max(e)));
        }

        let raw_drv = if !unit.provider_key.is_empty() {
            unit.provider_key.as_str()
        } else if !unit.provider_instance_id.is_empty() {
            unit.provider_instance_id.as_str()
        } else {
            unit.driver.as_str()
        };
        let norm_drv = {
            let k = tcer_core::readers::t3::provider_key(Some(raw_drv));
            if k.is_empty() {
                "unknown".to_string()
            } else {
                k
            }
        };
        let slot = by_driver.entry(norm_drv).or_insert((0, 0, 0.0));
        slot.0 += 1;
        slot.1 += utok;
        slot.2 += ucost;
    }

    let total_tok = report.usage.total();
    let clamped_del_tok = delegated_tokens.min(total_tok).max(0);
    let root_direct_tokens = (total_tok - clamped_del_tok).max(0);
    let delegated_token_share_pct = if total_tok > 0 {
        ((clamped_del_tok as f64) / (total_tok as f64)) * 100.0
    } else {
        0.0
    };
    let clamped_del_cost = delegated_cost_usd.min(report.cost).max(0.0);
    let root_direct_cost_usd = (report.cost - clamped_del_cost).max(0.0);

    let parallel_speedup_ratio = match (min_start, max_end) {
        (Some(s), Some(e)) if e > s && sum_unit_dur_ms > 0 => {
            Some((sum_unit_dur_ms as f64) / ((e - s) as f64))
        }
        _ => None,
    };

    let mut driver_shares: Vec<DriverShareDto> = by_driver
        .into_iter()
        .map(|(driver, (unit_count, tokens, cost_usd))| DriverShareDto {
            driver,
            unit_count,
            tokens,
            cost_usd,
            token_share_pct: if total_tok > 0 {
                ((tokens as f64) / (total_tok as f64)) * 100.0
            } else {
                0.0
            },
        })
        .collect();
    driver_shares.sort_by(|a, b| {
        b.tokens
            .cmp(&a.tokens)
            .then_with(|| a.driver.cmp(&b.driver))
    });

    let unattributed_tokens =
        report.usage.unattributed_input_tokens + report.usage.unattributed_output_tokens;
    let grand = total_tok + unattributed_tokens;
    let unattributed_share_pct = if grand > 0 {
        ((unattributed_tokens as f64) / (grand as f64)) * 100.0
    } else {
        0.0
    };

    Some(OrchestrationAnalyticsDto {
        parent_by_unit,
        max_depth,
        root_direct_tokens,
        delegated_tokens: clamped_del_tok,
        delegated_token_share_pct,
        root_direct_cost_usd,
        delegated_cost_usd: clamped_del_cost,
        parallel_speedup_ratio,
        driver_shares,
        metered_tokens: total_tok,
        unattributed_tokens,
        unattributed_share_pct,
    })
}

fn resolve_report_t3_origin(report: &SessionReport) -> Option<T3OriginLink> {
    if report.meta.source == "t3" {
        return None;
    }
    let src = if report.meta.source.is_empty() {
        "claude"
    } else {
        report.meta.source.as_str()
    };
    if let Some(sid) = report.meta.session_id.as_deref().filter(|s| !s.is_empty()) {
        if let Some(hit) = cross_source::resolve_t3_origin(src, sid) {
            return Some(hit);
        }
    }
    if let Some(stem) = report.meta.path.file_stem().and_then(|s| s.to_str()) {
        if !stem.is_empty() {
            return cross_source::resolve_t3_origin(src, stem);
        }
    }
    None
}

fn apply_cross_day_time_display(
    report: &SessionReport,
    display_values: &mut BTreeMap<String, String>,
) {
    if let (Some(s_ms), Some(e_ms)) = (report.usage.started_at, report.usage.ended_at) {
        if s_ms > 0 && e_ms > 0 {
            use chrono::{Datelike, Local, TimeZone};
            if let (Some(sdt), Some(edt)) = (
                Local.timestamp_millis_opt(s_ms).single(),
                Local.timestamp_millis_opt(e_ms).single(),
            ) {
                if sdt.date_naive() != edt.date_naive() {
                    let fmt_str = if sdt.year() != edt.year() {
                        "%Y-%m-%d %H:%M"
                    } else {
                        "%m-%d %H:%M"
                    };
                    display_values.insert("started".to_string(), sdt.format(fmt_str).to_string());
                    display_values.insert("last_time".to_string(), edt.format(fmt_str).to_string());
                }
            }
        }
    }
}

pub fn wrap_report_envelope(
    report: SessionReport,
    schema: &MetricSchemaBundle,
    include_session_insights: bool,
) -> ReportEnvelopeDto {
    let mut display_values = metric_defs::report_values(&report);
    apply_cross_day_time_display(&report, &mut display_values);

    let mut raw_values = BTreeMap::new();
    for g in &schema.groups {
        for m in &g.metrics {
            raw_values.insert(m.key.clone(), metric_defs::raw_value(&report, &m.key));
        }
        if let Some(ref sgs) = g.subgroups {
            for sg in sgs {
                for m in &sg.metrics {
                    raw_values.insert(m.key.clone(), metric_defs::raw_value(&report, &m.key));
                }
            }
        }
    }
    // Also expose core summary scalars convenient for charts & tables
    raw_values
        .entry("net_loc".to_string())
        .or_insert_with(|| report.net_loc.map(|v| v as f64));
    raw_values
        .entry("cost".to_string())
        .or_insert(Some(report.cost));
    raw_values
        .entry("total_tokens".to_string())
        .or_insert(Some(report.usage.total() as f64));

    let insights = if include_session_insights {
        insights::session_insights(&report)
    } else {
        Vec::new()
    };
    let metering_badge = compute_metering_badge(&report);
    let economics = compute_economics_summary(&report, include_session_insights);
    let forensics = metrics::compute_session_forensics(&report.usage);
    let subagent_breakdown = if include_session_insights {
        compute_subagent_breakdown(&report)
    } else {
        None
    };
    let t3_origin = if include_session_insights {
        resolve_report_t3_origin(&report)
    } else {
        None
    };
    let orchestration_analytics = compute_orchestration_analytics(&report);

    // The project profile also includes other sessions. Keep single-session
    // extension counts scoped to this report, using the same core aggregation.
    let tool_profile = (include_session_insights
        && (!report.usage.tool_variants.is_empty() || !report.usage.mcp_calls_by_attr.is_empty()))
        .then(|| analyze::tool_profile(std::slice::from_ref(&report)));
    let mut wire_report = report;
    wire_report.usage.tool_ops = Vec::new();
    wire_report.usage.user_message_texts = Vec::new();
    if let Some(ftd) = wire_report.files_touched_details.take() {
        let mut pairs: Vec<(String, i64)> = ftd.into_iter().collect();
        pairs.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
        pairs.truncate(24);
        if !pairs.is_empty() {
            wire_report.files_touched_details = Some(pairs.into_iter().collect());
        }
    }
    ReportEnvelopeDto {
        report: wire_report,
        display_values,
        raw_values,
        insights,
        metering_badge,
        economics,
        tool_profile,
        forensics,
        subagent_breakdown,
        t3_origin,
        orchestration_analytics,
    }
}

fn wrap_multi_source_aggregate_envelope(
    mut report: SessionReport,
    raw_sources: &[String],
    schema: &MetricSchemaBundle,
) -> ReportEnvelopeDto {
    let orig_source = report.meta.source.clone();
    let mut env = wrap_report_envelope(report.clone(), schema, false);
    if raw_sources.len() > 1 {
        let mut all_keys: Vec<String> = Vec::new();
        for g in &schema.groups {
            for m in &g.metrics {
                all_keys.push(m.key.clone());
            }
            if let Some(ref sgs) = g.subgroups {
                for sg in sgs {
                    for m in &sg.metrics {
                        all_keys.push(m.key.clone());
                    }
                }
            }
        }
        for key in all_keys {
            if metric_defs::is_supported(&report, &key) {
                continue;
            }
            for cand_src in raw_sources {
                report.meta.source = cand_src.clone();
                if metric_defs::is_supported(&report, &key) {
                    env.display_values
                        .insert(key.clone(), metric_defs::display(&report, &key));
                    env.raw_values
                        .insert(key.clone(), metric_defs::raw_value(&report, &key));
                    break;
                }
            }
            report.meta.source = orig_source.clone();
        }
        apply_cross_day_time_display(&report, &mut env.display_values);
    }
    env
}

pub fn wrap_model_row(mc: ModelComparison, schema: &MetricSchemaBundle) -> ModelRowDto {
    wrap_model_row_with_reports(mc, schema, &[])
}

pub fn wrap_model_row_with_reports(
    mc: ModelComparison,
    schema: &MetricSchemaBundle,
    reports: &[SessionReport],
) -> ModelRowDto {
    let mut display_values = BTreeMap::new();
    let mut raw_values = BTreeMap::new();
    for g in &schema.model_groups {
        for m in &g.metrics {
            display_values.insert(m.key.clone(), metric_defs::model_display(&mc, &m.key));
            raw_values.insert(m.key.clone(), metric_defs::model_raw(&mc, &m.key));
        }
        if let Some(ref sgs) = g.subgroups {
            for sg in sgs {
                for m in &sg.metrics {
                    display_values.insert(m.key.clone(), metric_defs::model_display(&mc, &m.key));
                    raw_values.insert(m.key.clone(), metric_defs::model_raw(&mc, &m.key));
                }
            }
        }
    }

    let mid = mc.model_id.as_str();
    let vendor = pricing::vendor(Some(mid)).to_string();
    let canonical_key = pricing::table_key(Some(mid)).map(str::to_string);
    let pricing_note = pricing::note_for(Some(mid)).map(str::to_string);
    let is_default_fallback = !pricing::is_table_priced(Some(mid));
    let rates = pricing::resolve(Some(mid));

    let prompt_all = mc.input_tokens + mc.cache_creation_tokens + mc.cache_read_tokens;
    let uncached_cost_usd =
        ((prompt_all as f64) * rates.input + (mc.output_tokens as f64) * rates.output)
            / 1_000_000.0;
    let total_tok = mc.total_tokens();
    let cache_net_savings_usd = if total_tok > 0 && uncached_cost_usd > 0.0 {
        uncached_cost_usd - mc.cost
    } else {
        0.0
    };
    let cache_savings_pct = if uncached_cost_usd > 1e-9 {
        Some((cache_net_savings_usd / uncached_cost_usd) * 100.0)
    } else {
        None
    };
    let effective_cost_per_mt = if total_tok > 0 {
        Some(mc.cost / ((total_tok as f64) / 1_000_000.0))
    } else {
        None
    };
    let cache_1h_share_pct = if mc.cache_creation_tokens > 0 {
        Some(((mc.cache_write_1h_tokens as f64) / (mc.cache_creation_tokens as f64)) * 100.0)
    } else {
        None
    };

    let target_norm = pricing::normalize(mid);
    let mut turn_count = 0i64;
    let mut turn_tool_calls = 0i64;
    let mut turn_tool_errors = 0i64;
    let mut tps_out_sum = 0i64;
    let mut tps_dur_ms_sum = 0i64;
    for r in reports {
        let single_match = r.usage.models.len() == 1
            && r.usage
                .models
                .iter()
                .next()
                .is_some_and(|m| pricing::normalize(m) == target_norm);
        let auth_tps_source = matches!(r.meta.source.as_str(), "omp" | "pi");
        for t in &r.usage.turn_stats {
            let matches_turn = if !t.model.is_empty() && t.model != "<synthetic>" {
                pricing::normalize(&t.model) == target_norm || t.model == mid
            } else {
                single_match
            };
            if !matches_turn {
                continue;
            }
            turn_count += 1;
            turn_tool_calls += t.tool_calls;
            turn_tool_errors += t.errors;
            if auth_tps_source {
                if let Some(d) = t.duration_ms.filter(|&d| d >= 1000 && t.output_tokens >= 200) {
                    tps_out_sum += t.output_tokens;
                    tps_dur_ms_sum += d;
                }
            }
        }
    }
    let mixed_session_count = (mc.session_count - mc.solo_session_count).max(0);
    let turn_tool_error_rate = if turn_tool_calls > 0 {
        Some((turn_tool_errors as f64) / (turn_tool_calls as f64))
    } else {
        None
    };
    let authoritative_output_tps = if tps_dur_ms_sum > 0 {
        Some((tps_out_sum as f64) / ((tps_dur_ms_sum as f64) / 1000.0))
    } else {
        None
    };

    ModelRowDto {
        comparison: mc,
        display_values,
        raw_values,
        vendor,
        canonical_key,
        pricing_note,
        is_default_fallback,
        rates,
        uncached_cost_usd,
        cache_net_savings_usd,
        cache_savings_pct,
        effective_cost_per_mt,
        cache_1h_share_pct,
        turn_count,
        mixed_session_count,
        turn_tool_calls,
        turn_tool_errors,
        turn_tool_error_rate,
        authoritative_output_tps,
    }
}

fn build_dialogue_lines_for_report(report: &SessionReport) -> Vec<String> {
    let src = if report.meta.source.is_empty() {
        "claude"
    } else {
        report.meta.source.as_str()
    };
    let Ok(tr) = transcript::load_shared_body(
        src,
        &report.meta.path,
        report.meta.session_id.as_deref(),
        true,
        None,
    ) else {
        return Vec::new();
    };
    let mut lines = Vec::new();
    for m in &tr.messages {
        let text = transcript::message_text(m);
        let trimmed = text.trim();
        if m.role == "user" && !m.injected && !trimmed.is_empty() {
            lines.push(format!("[用户] {trimmed}"));
        } else if m.role == "assistant" && !trimmed.is_empty() {
            lines.push(format!("[AI] {trimmed}"));
        }
        for b in &m.blocks {
            match b {
                transcript::Block::ToolCall(tc) => {
                    lines.push(format!(
                        "[工具] {} {}",
                        tc.raw_name,
                        tc.input_preview.replace('\n', " ")
                    ));
                }
                transcript::Block::ToolResult(tr_blk) => {
                    let tag = if tr_blk.status == "error" {
                        "[工具反馈:错误]"
                    } else {
                        "[工具反馈]"
                    };
                    let snippet = transcript::snippet(&tr_blk.preview, 240);
                    if !snippet.is_empty() {
                        lines.push(format!("{tag} {snippet}"));
                    }
                }
                _ => {}
            }
        }
    }
    lines
}

fn active_snapshot(state: &DesktopState) -> Option<Arc<ProjectAnalysis>> {
    state.last_analysis.lock().unwrap_or_else(|e| e.into_inner()).clone()
}

fn snapshot_name(analysis: &ProjectAnalysis) -> &str {
    analysis.project_ref.as_ref()
        .map(|r| r.display_name.as_str())
        .unwrap_or(&analysis.project_hash)
}

fn resolve_active_report(
    state: &DesktopState,
    session_index: Option<usize>,
) -> Result<(SessionReport, String), String> {
    let analysis = active_snapshot(state)
        .ok_or_else(|| "当前尚未加载项目分析数据，请先在左侧选择项目".to_string())?;
    let project_name = snapshot_name(&analysis).to_owned();
    match session_index {
        Some(idx) => {
            let rep = analysis
                .reports
                .get(idx)
                .cloned()
                .ok_or_else(|| format!("会话索引越界：{idx}"))?;
            Ok((rep, project_name))
        }
        None => Ok((analysis.aggregate.clone(), project_name)),
    }
}

fn is_substantive_for_project_insight(report: &SessionReport) -> bool {
    report.usage.total() > 0
        || report.usage.assistant_msgs > 0
        || report.net_loc.unwrap_or(0) != 0
        || !report.usage.tool_calls.is_empty()
}

fn compute_insight_session_matches(
    reports: &[SessionReport],
    project_insights: &[Insight],
) -> BTreeMap<String, Vec<usize>> {
    let per_session: Vec<Vec<Insight>> = reports
        .iter()
        .map(|r| {
            if is_substantive_for_project_insight(r) {
                insights::session_insights(r)
            } else {
                Vec::new()
            }
        })
        .collect();

    let mut out: BTreeMap<String, Vec<usize>> = BTreeMap::new();
    for ins in project_insights {
        let tool_focus = ins.title.strip_prefix("工具失败集中在 ").map(str::trim);
        let matched: Vec<usize> = reports
            .iter()
            .enumerate()
            .filter_map(|(idx, r)| {
                let hit = if let Some(tool_name) = tool_focus {
                    r.usage
                        .tool_errors_by_tool
                        .get(tool_name)
                        .copied()
                        .unwrap_or(0)
                        > 0
                } else {
                    per_session[idx]
                        .iter()
                        .any(|it| it.kind == ins.kind && it.metric == ins.metric)
                };
                if hit { Some(idx) } else { None }
            })
            .collect();
        if !matched.is_empty() {
            out.insert(format!("{}:{}", ins.kind, ins.metric), matched.clone());
            out.entry(ins.metric.clone()).or_insert(matched);
        }
    }
    out
}

fn ref_lookup_uid(r: &ProjectRef) -> String {
    let cfg = r
        .config_root
        .as_ref()
        .map(|p| p.to_string_lossy().into_owned())
        .unwrap_or_default();
    format!("{}:{}:{}", r.source, cfg, r.key)
}

// ---------------------------------------------------------------------------
// Inner Pure-Rust Command Implementations (Headless Testable)
// ---------------------------------------------------------------------------

pub fn bootstrap_bundle_inner() -> BootstrapBundleDto {
    let native_sources = NATIVE_SOURCES
        .iter()
        .map(|&id| SourceDescriptorDto {
            id: id.to_string(),
            label: source_display_label(id).to_string(),
            plane: SourcePlane::NativeHarness,
            subtitle: source_subtitle(id).to_string(),
        })
        .collect();
    let orchestration_sources = ORCHESTRATION_SOURCES
        .iter()
        .map(|&id| SourceDescriptorDto {
            id: id.to_string(),
            label: source_display_label(id).to_string(),
            plane: SourcePlane::OrchestrationFlow,
            subtitle: source_subtitle(id).to_string(),
        })
        .collect();
    let ts_usage = typesafe_client::usage_stats();
    let ts_cost = typesafe_client::usage_cost_usd(Some(&ts_usage));
    BootstrapBundleDto {
        version: tcer_core::VERSION.to_string(),
        native_sources,
        orchestration_sources,
        schema: metric_defs::schema_bundle(),
        ui_prefs: mask_ui_prefs(prefs::ui::load()),
        upload_config: mask_upload_config(prefs::upload_config::stored_config()),
        upload_prefs: prefs::upload_prefs::load(),
        llm_prefs: mask_llm_prefs(prefs::llm::load()),
        typesafe_usage: ts_usage,
        typesafe_cost_usd: ts_cost,
        hidden_entries: hidden_store::all_entries(),
        saved_reports_count: prefs::llm_reports::load().len(),
    }
}

pub fn project_icon_key(r: &ProjectRef) -> String {
    if r.source == "claude" && r.path.as_deref().is_some_and(paths::is_custom_claude_root) {
        "ccswitch".to_string()
    } else {
        r.source.clone()
    }
}

pub fn approx_project_session_count(r: &ProjectRef) -> usize {
    match r.source.as_str() {
        "claude" | "" => {
            let roots = paths::ref_root(r).map(|rt| vec![rt]);
            tcer_core::readers::claude::discover_jsonl(Some(&r.key), roots.as_deref())
                .into_iter()
                .filter(|f| {
                    !tcer_core::readers::claude::is_subagent(f)
                        && f.file_name().and_then(|n| n.to_str()) != Some("journal.jsonl")
                })
                .count()
        }
        "codex" | "omp" | "pi" => r.session_paths.len(),
        "antigravity" => {
            if !r.session_paths.is_empty() {
                r.session_paths.iter().filter(|p| p.is_file()).count()
            } else {
                tcer_core::readers::antigravity::discover_sessions_for_ref(r).len()
            }
        }
        "opencode" => tcer_core::readers::opencode::sessions_for_ref(r).len(),
        "t3" => tcer_core::readers::t3::sessions_for_ref(r).len(),
        _ => r.session_paths.len(),
    }
}

pub fn compute_period_comparison(
    refs: &[ProjectRef],
    cur_agg: &SessionReport,
    cur_sessions: usize,
    since: Option<&str>,
    until: Option<&str>,
) -> Option<PeriodComparisonDto> {
    let since_str = since.map(str::trim).filter(|s| !s.is_empty())?;
    let since_date = chrono::NaiveDate::parse_from_str(since_str, "%Y-%m-%d").ok()?;
    let until_date = match until.map(str::trim).filter(|s| !s.is_empty()) {
        Some(u) => chrono::NaiveDate::parse_from_str(u, "%Y-%m-%d").ok()?,
        None => chrono::Local::now().date_naive(),
    };
    if until_date < since_date {
        return None;
    }
    let window_days = (until_date - since_date).num_days() + 1;
    if !(1..=366).contains(&window_days) {
        return None;
    }

    let prev_until_date = since_date - chrono::Duration::days(1);
    let prev_since_date = prev_until_date - chrono::Duration::days(window_days - 1);
    let prev_since = prev_since_date.format("%Y-%m-%d").to_string();
    let prev_until = prev_until_date.format("%Y-%m-%d").to_string();

    let mut prev_reports: Vec<SessionReport> = Vec::new();
    for pref in refs {
        let src = if pref.source.is_empty() {
            "claude"
        } else {
            pref.source.as_str()
        };
        let hidden = hidden_store::hidden_keys(src);
        if let Ok(pa) = analyze::analyze_project(
            &pref.key,
            &AnalyzeOptions {
                source: src,
                project_ref: Some(pref),
                task_type: Some("auto"),
                since: Some(&prev_since),
                until: Some(&prev_until),
                exclude_keys: if hidden.is_empty() {
                    None
                } else {
                    Some(&hidden)
                },
                ..Default::default()
            },
        ) {
            prev_reports.extend(pa.reports);
        }
    }

    let prev_sessions = prev_reports.len();
    let prev_cost_usd: f64 = prev_reports.iter().map(|r| r.cost).sum();
    let prev_tokens: i64 = prev_reports.iter().map(|r| r.usage.total()).sum();
    let prev_has_loc = prev_reports.iter().any(|r| r.net_loc.is_some());
    let prev_net_loc: i64 = prev_reports.iter().filter_map(|r| r.net_loc).sum();
    let prev_tcer_tok: i64 = prev_reports
        .iter()
        .filter(|r| r.net_loc.is_some())
        .map(|r| r.usage.total())
        .sum();
    let prev_in_total: i64 = prev_reports.iter().map(|r| r.usage.total_input()).sum();
    let prev_cr_total: i64 = prev_reports
        .iter()
        .map(|r| r.usage.cache_read_input_tokens)
        .sum();
    let prev_added_total: i64 = prev_reports.iter().map(|r| r.code_added.unwrap_or(0)).sum();
    let prev_rework_total: i64 = prev_reports
        .iter()
        .map(|r| r.code_reworked.unwrap_or(0))
        .sum();

    let prev_tcer = if prev_has_loc && prev_tcer_tok > 0 {
        Some((prev_net_loc as f64) / ((prev_tcer_tok as f64) / 1_000_000.0))
    } else {
        None
    };
    let prev_chr_pct = if prev_in_total > 0 {
        Some(((prev_cr_total as f64) / (prev_in_total as f64)) * 100.0)
    } else {
        None
    };
    let prev_rework_pct = if prev_added_total > 0 {
        Some(((prev_rework_total as f64) / (prev_added_total as f64)) * 100.0)
    } else {
        None
    };

    let pct_delta = |cur: f64, prev: f64| -> Option<f64> {
        if prev.abs() > 1e-6 {
            Some(((cur - prev) / prev.abs()) * 100.0)
        } else {
            None
        }
    };

    let cur_chr_pct = cur_agg.chr.map(|c| c * 100.0);
    let cost_delta_pct = pct_delta(cur_agg.cost, prev_cost_usd);
    let net_loc_delta_pct = match (cur_agg.net_loc, prev_has_loc) {
        (Some(cur_nl), true) => pct_delta(cur_nl as f64, prev_net_loc as f64),
        _ => None,
    };
    let tcer_delta_pct = match (cur_agg.tcer, prev_tcer) {
        (Some(c), Some(p)) => pct_delta(c, p),
        _ => None,
    };
    let chr_delta_pt = match (cur_chr_pct, prev_chr_pct) {
        (Some(c), Some(p)) => Some(c - p),
        _ => None,
    };

    Some(PeriodComparisonDto {
        window_days,
        prev_since,
        prev_until,
        prev_sessions,
        prev_cost_usd,
        prev_tokens,
        prev_net_loc,
        prev_tcer,
        prev_chr_pct,
        prev_rework_pct,
        cost_delta_pct,
        net_loc_delta_pct,
        tcer_delta_pct,
        chr_delta_pt,
        sessions_delta: (cur_sessions as i64) - (prev_sessions as i64),
    })
}

pub fn list_projects_inner(source: &str) -> Vec<ProjectEntryDto> {
    let src = if source.trim().is_empty() {
        "native"
    } else {
        source.trim()
    };
    let refs = paths::list_project_refs(src);
    let real_groups = analyze::real_projects(&refs);
    let mut ws_by_ref: HashMap<String, (String, String)> = HashMap::with_capacity(refs.len());
    for g in real_groups {
        for r in &g.refs {
            ws_by_ref.insert(ref_lookup_uid(r), (g.key.clone(), g.display.clone()));
        }
    }

    let statuses = paths::scan_project_summaries(&refs);
    let mut entries: Vec<ProjectEntryDto> = refs
        .into_iter()
        .zip(statuses)
        .map(|(r, status)| {
            let plane = source_plane(&r.source);
            let lbl = source_display_label(&r.source).to_string();
            let icon_key = project_icon_key(&r);
            let (workspace_key, workspace_display) = ws_by_ref
                .remove(&ref_lookup_uid(&r))
                .unwrap_or_else(|| {
                    let disp = if r.display_name.is_empty() {
                        r.key.clone()
                    } else {
                        r.display_name.clone()
                    };
                    (format!("ref:{}:{}", r.source, r.key), disp)
                });
            ProjectEntryDto {
                project_ref: r,
                has_sessions: status.has_sessions,
                latest_activity_ms: status.latest_activity_ms,
                plane,
                source_label: lbl,
                icon_key,
                workspace_key,
                workspace_display,
                approx_sessions: status.approx_sessions,
            }
        })
        .collect();
    entries.sort_by(|a, b| {
        b.has_sessions
            .cmp(&a.has_sessions)
            .then_with(|| {
                b.latest_activity_ms
                    .unwrap_or(0)
                    .cmp(&a.latest_activity_ms.unwrap_or(0))
            })
            .then_with(|| {
                a.project_ref
                    .display_name
                    .to_lowercase()
                    .cmp(&b.project_ref.display_name.to_lowercase())
            })
            .then_with(|| a.project_ref.source.cmp(&b.project_ref.source))
    });
    entries
}

/// Only the fields used by the sidebar. Never activate a background project,
/// evict an open workspace, or ship the report and transcript over IPC.
#[derive(Serialize)]
pub struct SidebarSessionDto {
    meta: SessionMeta,
    models: BTreeSet<String>,
    units: Vec<OrchestrationUnit>,
}

fn sidebar_sessions_inner(
    project_ref: &ProjectRef,
    since: Option<&str>,
    until: Option<&str>,
) -> Result<Vec<SidebarSessionDto>, String> {
    let hidden = hidden_store::hidden_keys(&project_ref.source);
    let analysis = analyze::analyze_project(
        &project_ref.key,
        &AnalyzeOptions {
            source: &project_ref.source,
            project_ref: Some(project_ref),
            since,
            until,
            no_loc: true,
            exclude_keys: Some(&hidden),
            ..Default::default()
        },
    )
    .map_err(|e| e.to_string())?;
    Ok(analysis
        .reports
        .into_iter()
        .map(|report| {
            let mut models = report.usage.models;
            models.extend(report.usage.per_model.into_keys());
            SidebarSessionDto {
                meta: report.meta,
                models,
                units: report.orchestration.map(|o| o.units).unwrap_or_default(),
            }
        })
        .collect())
}

fn workspace_cache_key(
    project_refs: &[ProjectRef],
    since: Option<&str>,
    until: Option<&str>,
) -> String {
    let mut parts: Vec<String> = project_refs
        .iter()
        .map(|r| {
            format!(
                "{}:{}:{}",
                r.source,
                r.config_root
                    .as_ref()
                    .map(|p| p.to_string_lossy())
                    .unwrap_or_default(),
                r.key
            )
        })
        .collect();
    parts.sort();
    format!(
        "{}|{}|{}",
        parts.join(","),
        since.unwrap_or(""),
        until.unwrap_or("")
    )
}

fn store_workspace_cache(state: &DesktopState, key: String, analysis: Arc<ProjectAnalysis>) {
    let mut cache = state
        .workspace_cache
        .lock()
        .unwrap_or_else(|e| e.into_inner());
    cache.insert(key, analysis);
}

fn compute_project_analysis(
    project_ref: ProjectRef,
    since: Option<&str>,
    until: Option<&str>,
    cancel_flag: Option<&Arc<AtomicBool>>,
) -> Result<(AnalyzedProjectDto, ProjectAnalysis), String> {
    let src = if project_ref.source.is_empty() {
        "claude".to_string()
    } else {
        project_ref.source.clone()
    };
    let hidden = hidden_store::hidden_keys(&src);
    let since_clean = since.map(str::trim).filter(|s| !s.is_empty());
    let until_clean = until.map(str::trim).filter(|s| !s.is_empty());

    let analysis = analyze::analyze_project(
        &project_ref.key,
        &AnalyzeOptions {
            source: &src,
            project_ref: Some(&project_ref),
            task_type: Some("auto"),
            since: since_clean,
            until: until_clean,
            cancel_flag: cancel_flag.map(|v| v.as_ref()),
            exclude_keys: if hidden.is_empty() {
                None
            } else {
                Some(&hidden)
            },
            ..Default::default()
        },
    )
    .map_err(|e| e.to_string())?;

    if cancel_flag.is_some_and(|f| f.load(Ordering::Relaxed)) {
        return Err("cancelled".to_string());
    }

    let period_comparison = compute_period_comparison(
        std::slice::from_ref(&project_ref),
        &analysis.aggregate,
        analysis.n_sessions,
        since_clean,
        until_clean,
    );

    let schema = metric_defs::schema_bundle();
    let models = metrics::compare_models(&analysis.reports)
        .into_iter()
        .map(|mc| wrap_model_row_with_reports(mc, &schema, &analysis.reports))
        .collect();
    let cross_source_models = analyze::cross_source_models(&analysis.reports);
    let file_hotspots = analyze::file_hotspots(&analysis.reports, 30);
    let model_switch_stats = analyze::model_switch_stats(&analysis.reports);
    let tool_profile = analyze::tool_profile(&analysis.reports);
    let project_insights = insights::project_insights(&analysis.reports);
    let insight_session_matches =
        compute_insight_session_matches(&analysis.reports, &project_insights);
    let activity_overview = insights::activity_overview(&analysis.reports);
    let claude_md_suggestions = insights::claude_md_suggestions(&analysis.reports);
    let feature_suggestions = insights::feature_suggestions(&analysis.reports);
    let horizon_suggestions = insights::horizon_suggestions(&analysis.reports);

    let reconciliation_ledger = if analysis.plane == SourcePlane::OrchestrationFlow {
        let all_recons: Vec<_> = analysis
            .reports
            .iter()
            .flat_map(|r| r.reconciliation.iter().cloned())
            .collect();
        Some(cross_source::reconciliation_ledger(&all_recons))
    } else {
        None
    };

    let aggregate_env = wrap_report_envelope(analysis.aggregate.clone(), &schema, false);
    let session_envs: Vec<ReportEnvelopeDto> = analysis
        .reports
        .iter()
        .cloned()
        .map(|r| wrap_report_envelope(r, &schema, true))
        .collect();
    let project_analytics = compute_project_analytics(&session_envs);

    let icon_key = analysis
        .project_ref
        .as_ref()
        .map(project_icon_key)
        .unwrap_or_else(|| analysis.source.clone());

    let dto = AnalyzedProjectDto {
        project_hash: analysis.project_hash.clone(),
        source: analysis.source.clone(),
        source_label: source_display_label(&analysis.source).to_string(),
        icon_key: icon_key.clone(),
        plane: analysis.plane,
        project_ref: analysis.project_ref.clone(),
        code_dir: analysis
            .code_dir
            .as_ref()
            .map(|p| p.to_string_lossy().into_owned()),
        n_sessions: analysis.n_sessions,
        n_subagents: analysis.n_subagents,
        n_killed_subagents: analysis.n_killed_subagents,
        aggregate: aggregate_env,
        sessions: session_envs,
        models,
        cross_source_models,
        file_hotspots,
        model_switch_stats,
        tool_profile,
        project_insights,
        activity_overview,
        claude_md_suggestions,
        feature_suggestions,
        horizon_suggestions,
        reconciliation_ledger,
        analytics: project_analytics,
        member_refs: vec![project_ref],
        active_sources: vec![icon_key],
        insight_session_matches,
        period_comparison,
    };

    Ok((dto, analysis))
}

pub fn analyze_project_inner(
    state: &DesktopState,
    project_ref: ProjectRef,
    since: Option<String>,
    until: Option<String>,
) -> Result<AnalyzedProjectDto, String> {
    let cancel_flag = {
        let mut guard = state
            .analysis_cancel
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        guard.store(true, Ordering::Relaxed);
        let next = Arc::new(AtomicBool::new(false));
        *guard = next.clone();
        next
    };

    let since_clean = since.as_deref().map(str::trim).filter(|s| !s.is_empty());
    let until_clean = until.as_deref().map(str::trim).filter(|s| !s.is_empty());
    let cache_key = workspace_cache_key(std::slice::from_ref(&project_ref), since_clean, until_clean);

    let (dto, analysis) =
        compute_project_analysis(project_ref, since_clean, until_clean, Some(&cancel_flag))?;

    publish_analysis(state, &cancel_flag, cache_key, analysis)?;
    Ok(dto)
}

fn publish_analysis(
    state: &DesktopState,
    request: &Arc<AtomicBool>,
    cache_key: String,
    analysis: ProjectAnalysis,
) -> Result<(), String> {
    // Check the request and replace export state atomically with respect to
    // starting the next analysis. A refresh leaves the open reader intact.
    let current = state.analysis_cancel.lock().unwrap_or_else(|e| e.into_inner());
    if !Arc::ptr_eq(&current, request) || request.load(Ordering::Relaxed) {
        return Err("cancelled".to_string());
    }
    // Keep the active report and LRU on the same immutable snapshot. A cache
    // activation only clones this handle, even for very long sessions.
    let analysis = Arc::new(analysis);
    store_workspace_cache(state, cache_key, Arc::clone(&analysis));
    let old = state.last_analysis.lock().unwrap_or_else(|e| e.into_inner()).replace(analysis);
    drop(current);
    drop(old);
    Ok(())
}

fn compute_workspace_analysis(
    project_refs: Vec<ProjectRef>,
    since: Option<&str>,
    until: Option<&str>,
    cancel_flag: Option<&Arc<AtomicBool>>,
) -> Result<(AnalyzedProjectDto, ProjectAnalysis), String> {
    if project_refs.is_empty() {
        return Err("未指定要分析的工作区项目".to_string());
    }
    if project_refs.len() == 1 {
        return compute_project_analysis(
            project_refs.into_iter().next().unwrap(),
            since,
            until,
            cancel_flag,
        );
    }

    let since_clean = since.map(str::trim).filter(|s| !s.is_empty());
    let until_clean = until.map(str::trim).filter(|s| !s.is_empty());

    use rayon::prelude::*;
    let sub_results: Vec<(ProjectRef, Result<ProjectAnalysis, analyze::AnalyzeError>)> =
        project_refs
            .par_iter()
            .map(|pref| {
                let src = if pref.source.is_empty() {
                    "claude"
                } else {
                    pref.source.as_str()
                };
                let hidden = hidden_store::hidden_keys(src);
                let res = analyze::analyze_project(
                    &pref.key,
                    &AnalyzeOptions {
                        source: src,
                        project_ref: Some(pref),
                        task_type: Some("auto"),
                        since: since_clean,
                        until: until_clean,
                        cancel_flag: cancel_flag.map(|v| v.as_ref()),
                        exclude_keys: if hidden.is_empty() {
                            None
                        } else {
                            Some(&hidden)
                        },
                        ..Default::default()
                    },
                );
                (pref.clone(), res)
            })
            .collect();

    let mut analyses: Vec<(ProjectRef, ProjectAnalysis)> = Vec::new();
    let mut last_err: Option<String> = None;
    for (pref, res) in sub_results {
        match res {
            Ok(a) => analyses.push((pref, a)),
            Err(analyze::AnalyzeError::Cancelled) => return Err("cancelled".to_string()),
            Err(e) => last_err = Some(e.to_string()),
        }
    }
    if cancel_flag.is_some_and(|f| f.load(Ordering::Relaxed)) {
        return Err("cancelled".to_string());
    }

    if analyses.is_empty() {
        return Err(last_err.unwrap_or_else(|| "当前时间范围内该工作区暂无会话记录".to_string()));
    }
    if analyses.len() == 1 {
        let (only_ref, _) = analyses.into_iter().next().unwrap();
        return compute_project_analysis(only_ref, since_clean, until_clean, cancel_flag);
    }

    let mut merged_reports: Vec<SessionReport> = Vec::new();
    let mut n_subagents = 0usize;
    let mut n_killed_subagents = 0i64;
    let mut code_dir: Option<PathBuf> = None;
    let mut active_icons: Vec<String> = Vec::new();
    let mut raw_sources: Vec<String> = Vec::new();
    let mut member_refs: Vec<ProjectRef> = Vec::new();
    let mut merged_memory_files: BTreeMap<String, ()> = BTreeMap::new();
    let mut merged_churn_map: BTreeMap<String, i64> = BTreeMap::new();

    let mut has_loc = false;
    let mut sum_added = 0i64;
    let mut sum_deleted = 0i64;
    let mut sum_reworked = 0i64;
    let mut sum_net = 0i64;
    let mut sum_test_net = 0i64;
    let mut sum_doc_net = 0i64;
    let mut sum_unseen = 0i64;
    let mut subagent_names_acc: Vec<String> = Vec::new();

    for (pref, a) in analyses {
        let ik = project_icon_key(&pref);
        if !active_icons.contains(&ik) {
            active_icons.push(ik);
        }
        if !raw_sources.contains(&a.source) {
            raw_sources.push(a.source.clone());
        }
        if code_dir.is_none() {
            code_dir = a
                .code_dir
                .clone()
                .or_else(|| pref.cwd.as_ref().map(PathBuf::from));
        }
        n_subagents += a.n_subagents;
        n_killed_subagents += a.n_killed_subagents;
        if let Some(ref mf) = a.aggregate.memory_files {
            for f in mf {
                merged_memory_files.insert(f.clone(), ());
            }
        }
        for mut rep in a.reports {
            if rep.meta.source.is_empty() {
                rep.meta.source = a.source.clone();
            }
            if let Some(nl) = rep.net_loc {
                has_loc = true;
                sum_net += nl;
                sum_added += rep.code_added.unwrap_or(0);
                sum_deleted += rep.code_deleted.unwrap_or(0);
                sum_reworked += rep.code_reworked.unwrap_or(rep.code_deleted.unwrap_or(0));
                sum_test_net += rep.test_net_loc.unwrap_or(0);
                sum_doc_net += rep.doc_net_loc.unwrap_or(0);
            }
            sum_unseen += rep.unseen_writes;
            for sname in &rep.subagent_names {
                if subagent_names_acc.len() < 16 && !subagent_names_acc.contains(sname) {
                    subagent_names_acc.push(sname.clone());
                }
            }
            if let Some(ref hcd) = rep.high_churn_details {
                for (fp, &cnt) in hcd {
                    *merged_churn_map.entry(fp.clone()).or_insert(0) += cnt;
                }
            }
            merged_reports.push(rep);
        }
        member_refs.push(pref);
    }

    // Sort newest first across all harnesses so the unified session stream reads chronologically
    merged_reports.sort_by(|a, b| {
        let ta = a.usage.ended_at.or(a.usage.started_at).unwrap_or(0);
        let tb = b.usage.ended_at.or(b.usage.started_at).unwrap_or(0);
        tb.cmp(&ta)
    });

    // Respect Invariant #17: only treat aggregate `turn_duration` as active compute time if EVERY source is omp/pi
    let all_omp_or_pi = raw_sources
        .iter()
        .all(|s| matches!(s.as_str(), "omp" | "pi"));
    let agg_source = if all_omp_or_pi {
        raw_sources
            .first()
            .cloned()
            .unwrap_or_else(|| "omp".to_string())
    } else if raw_sources.iter().any(|s| s == "claude") {
        "claude".to_string()
    } else {
        raw_sources
            .iter()
            .find(|s| !matches!(s.as_str(), "omp" | "pi"))
            .cloned()
            .unwrap_or_else(|| "claude".to_string())
    };

    let agg_u = tcer_core::models::TokenUsage::merge_many(merged_reports.iter().map(|r| &r.usage));
    let agg_tt = if !merged_reports.is_empty() {
        Some(metrics::majority_task_type(
            merged_reports.iter().map(|r| r.task_type.as_deref()),
        ))
    } else {
        None
    };
    let pb = metrics::resolve_baselines(None, Some(&agg_source));
    let high_churn_files_cnt = merged_churn_map.values().filter(|&&c| c >= 3).count() as i64;
    let primary_ref = member_refs[0].clone();
    let ws_name = code_dir
        .as_ref()
        .and_then(|p| p.file_name())
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_else(|| primary_ref.display_name.clone());

    let mut agg_rep = metrics::compute(
        tcer_core::models::SessionMeta {
            session_id: Some("(workspace-aggregate)".to_string()),
            cwd: code_dir.as_ref().map(|p| p.to_string_lossy().into_owned()),
            title: Some(ws_name.clone()),
            path: code_dir
                .clone()
                .or_else(|| primary_ref.path.clone())
                .unwrap_or_default(),
            is_subagent: false,
            source: agg_source.clone(),
            ..Default::default()
        },
        agg_u,
        if has_loc { Some(sum_net) } else { None },
        &metrics::ComputeOptions {
            task_type: agg_tt,
            code_added: if has_loc { Some(sum_added) } else { None },
            code_deleted: if has_loc { Some(sum_deleted) } else { None },
            code_reworked: if has_loc { Some(sum_reworked) } else { None },
            high_churn_files: high_churn_files_cnt,
            test_net_loc: if has_loc { Some(sum_test_net) } else { None },
            doc_net_loc: if has_loc { Some(sum_doc_net) } else { None },
            tcer_baseline: Some(pb.tcer),
            cpe_baseline: Some(pb.cpe),
        },
    );
    agg_rep.unseen_writes = sum_unseen;
    agg_rep.subagent_count = n_subagents as i64;
    agg_rep.killed_subagent_count = n_killed_subagents;
    agg_rep.subagent_names = subagent_names_acc;
    if !merged_churn_map.is_empty() {
        agg_rep.high_churn_details = Some(merged_churn_map);
    }
    if !merged_memory_files.is_empty() {
        agg_rep.memory_files = Some(merged_memory_files.into_keys().collect());
    }

    let schema = metric_defs::schema_bundle();
    let models = metrics::compare_models(&merged_reports)
        .into_iter()
        .map(|mc| wrap_model_row_with_reports(mc, &schema, &merged_reports))
        .collect();
    let cross_source_models = analyze::cross_source_models(&merged_reports);
    let file_hotspots = analyze::file_hotspots(&merged_reports, 30);
    let model_switch_stats = analyze::model_switch_stats(&merged_reports);
    let tool_profile = analyze::tool_profile(&merged_reports);
    let project_insights = insights::project_insights(&merged_reports);
    let insight_session_matches =
        compute_insight_session_matches(&merged_reports, &project_insights);
    let activity_overview = insights::activity_overview(&merged_reports);
    let claude_md_suggestions = insights::claude_md_suggestions(&merged_reports);
    let feature_suggestions = insights::feature_suggestions(&merged_reports);
    let horizon_suggestions = insights::horizon_suggestions(&merged_reports);

    let aggregate_env =
        wrap_multi_source_aggregate_envelope(agg_rep.clone(), &raw_sources, &schema);
    let session_envs: Vec<ReportEnvelopeDto> = merged_reports
        .iter()
        .cloned()
        .map(|r| wrap_report_envelope(r, &schema, true))
        .collect();
    let project_analytics = compute_project_analytics(&session_envs);

    let mut synth_ref = primary_ref.clone();
    synth_ref.display_name = ws_name.clone();
    if let Some(ref cd) = code_dir {
        synth_ref.cwd = Some(cd.to_string_lossy().into_owned());
    }

    let n_sessions = merged_reports.len();
    let period_comparison = compute_period_comparison(
        &member_refs,
        &agg_rep,
        n_sessions,
        since_clean,
        until_clean,
    );
    let source_label = format!("跨 {} 个工具统一归并", active_icons.len());
    let primary_icon = active_icons
        .first()
        .cloned()
        .unwrap_or_else(|| agg_source.clone());

    let dto = AnalyzedProjectDto {
        project_hash: ws_name.clone(),
        source: agg_source.clone(),
        source_label,
        icon_key: primary_icon,
        plane: SourcePlane::NativeHarness,
        project_ref: Some(synth_ref.clone()),
        code_dir: code_dir.as_ref().map(|p| p.to_string_lossy().into_owned()),
        n_sessions,
        n_subagents,
        n_killed_subagents,
        aggregate: aggregate_env,
        sessions: session_envs,
        models,
        cross_source_models,
        file_hotspots,
        model_switch_stats,
        tool_profile,
        project_insights,
        activity_overview,
        claude_md_suggestions,
        feature_suggestions,
        horizon_suggestions,
        reconciliation_ledger: None,
        analytics: project_analytics,
        member_refs,
        active_sources: active_icons,
        insight_session_matches,
        period_comparison,
    };

    let merged_analysis = ProjectAnalysis {
        project_hash: ws_name,
        reports: merged_reports,
        aggregate: agg_rep,
        code_dir,
        n_sessions,
        n_subagents,
        n_killed_subagents,
        source: agg_source,
        plane: SourcePlane::NativeHarness,
        project_ref: Some(synth_ref),
    };

    Ok((dto, merged_analysis))
}

/// Analyze and merge multiple native harness `ProjectRef`s belonging to the same physical workspace
/// into one unified, chronologically interleaved `AnalyzedProjectDto` (`Σnumerator / Σdenominator`).
pub fn analyze_workspace_inner(
    state: &DesktopState,
    project_refs: Vec<ProjectRef>,
    since: Option<String>,
    until: Option<String>,
) -> Result<AnalyzedProjectDto, String> {
    if project_refs.is_empty() {
        return Err("未指定要分析的工作区项目".to_string());
    }
    let cancel_flag = {
        let mut guard = state
            .analysis_cancel
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        guard.store(true, Ordering::Relaxed);
        let next = Arc::new(AtomicBool::new(false));
        *guard = next.clone();
        next
    };

    let since_clean = since.as_deref().map(str::trim).filter(|s| !s.is_empty());
    let until_clean = until.as_deref().map(str::trim).filter(|s| !s.is_empty());
    let cache_key = workspace_cache_key(&project_refs, since_clean, until_clean);

    let (dto, analysis) =
        compute_workspace_analysis(project_refs, since_clean, until_clean, Some(&cancel_flag))?;

    publish_analysis(state, &cancel_flag, cache_key, analysis)?;
    Ok(dto)
}

/// Non-cancelling, non-mutating background analysis for multi-project sidebar expansion.
/// Populates `state.workspace_cache` so subsequent clicks switch in <1ms without re-parsing.
pub fn peek_workspace_inner(
    state: &DesktopState,
    project_refs: Vec<ProjectRef>,
    since: Option<String>,
    until: Option<String>,
) -> Result<AnalyzedProjectDto, String> {
    let since_clean = since.as_deref().map(str::trim).filter(|s| !s.is_empty());
    let until_clean = until.as_deref().map(str::trim).filter(|s| !s.is_empty());
    let cache_key = workspace_cache_key(&project_refs, since_clean, until_clean);

    let (dto, analysis) = compute_workspace_analysis(project_refs, since_clean, until_clean, None)?;
    store_workspace_cache(state, cache_key, Arc::new(analysis));
    Ok(dto)
}

/// Instantaneously promotes an already-cached workspace analysis to `state.last_analysis`
/// so Export / Upload / LLM stay in sync without re-parsing disk logs.
pub fn activate_cached_workspace_inner(
    state: &DesktopState,
    project_refs: Vec<ProjectRef>,
    since: Option<String>,
    until: Option<String>,
) -> bool {
    let since_clean = since.as_deref().map(str::trim).filter(|s| !s.is_empty());
    let until_clean = until.as_deref().map(str::trim).filter(|s| !s.is_empty());
    let cache_key = workspace_cache_key(&project_refs, since_clean, until_clean);

    let cached = {
        let mut cache = state
            .workspace_cache
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        cache.get_and_touch(&cache_key)
    };

    let Some(analysis) = cached else {
        return false;
    };

    let mut current = state
        .analysis_cancel
        .lock()
        .unwrap_or_else(|e| e.into_inner());
    current.store(true, Ordering::Relaxed);
    *current = Arc::new(AtomicBool::new(false));
    let old = state
        .last_analysis
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .replace(analysis);
    drop(current);
    drop(old);
    true
}

/// Keep the reader, active export, weekly preview and the front end's hot
/// workspaces alive. Cold indexes and replay objects are reconstructible.
fn release_idle_caches(state: &DesktopState) {
    let index = state.cached_global_index.lock().unwrap_or_else(|e| e.into_inner()).take();
    drop(index);
    let retired = state.workspace_cache.lock().unwrap_or_else(|e| e.into_inner())
        .trim_to(IDLE_WORKSPACE_CAPACITY);
    drop(retired);
    transcript::clear_cache();
    tcer_core::cache::release_memory();
}

/// Zero-read-IO stat fingerprint across watched `ProjectRef`s (`mtime` + `len` metadata only).
pub fn poll_live_telemetry_inner(watched_refs: &[ProjectRef]) -> LiveTelemetryTickDto {
    let mut hash: u64 = 0xcbf29ce484222325;
    let mut mix = |val: u64| {
        for b in val.to_le_bytes() {
            hash ^= b as u64;
            hash = hash.wrapping_mul(0x100000001b3);
        }
    };

    let mut file_count = 0usize;
    let mut total_bytes = 0u64;
    let mut latest_mtime_ms: Option<i64> = None;
    let mut visited: HashSet<PathBuf> = HashSet::new();

    let mut inspect_file = |p: &Path, known: Option<fs::Metadata>| {
        if !visited.insert(p.to_path_buf()) {
            return;
        }
        if let Some(meta) = known.or_else(|| fs::metadata(p).ok()) {
            let len = meta.len();
            let mtime_ms = meta
                .modified()
                .ok()
                .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
                .map(|d| d.as_millis() as i64)
                .unwrap_or(0);
            file_count += 1;
            total_bytes = total_bytes.saturating_add(len);
            if mtime_ms > 0 {
                latest_mtime_ms = Some(latest_mtime_ms.map_or(mtime_ms, |cur| cur.max(mtime_ms)));
            }
            mix(len);
            mix(mtime_ms as u64);
        }
    };

    for r in watched_refs {
        for sp in &r.session_paths {
            inspect_file(sp, None);
            if r.source == "antigravity" {
                let mut wal = sp.as_os_str().to_owned();
                wal.push("-wal");
                inspect_file(Path::new(&wal), None);
            }
        }
        // For these sources ProjectRef.path is the working directory, not a log directory.
        if r.source == "codex" {
            for child in tcer_core::readers::codex::known_children(&r.session_paths) {
                inspect_file(&child, None);
            }
            continue;
        }
        if matches!(r.source.as_str(), "omp" | "pi") {
            for child in r.session_paths.iter().flat_map(|p| tcer_core::readers::omp::subagent_files(p)) {
                inspect_file(&child, None);
            }
            continue;
        }
        // Antigravity shares a directory across workspaces. We have already
        // visited this workspace's databases and WALs above.
        if r.source == "antigravity" && !r.session_paths.is_empty() {
            continue;
        }
        let Some(p) = &r.path else { continue };
        let Ok(meta) = fs::metadata(p) else { continue };
        let is_dir = meta.is_dir();
        inspect_file(p, Some(meta));
        if !is_dir {
            let mut wal = p.as_os_str().to_owned();
            wal.push("-wal");
            inspect_file(Path::new(&wal), None);
            continue;
        }
        // Directory entries already carry metadata on Windows. Include nested
        // Claude subagents and avoid an arbitrary cutoff on long histories.
        let mut dirs = vec![(p.clone(), 0)];
        while let Some((dir, depth)) = dirs.pop() {
            let Ok(rd) = fs::read_dir(dir) else { continue };
            for entry in rd.flatten() {
                let path = entry.path();
                if entry.file_name().to_string_lossy().ends_with("-shm") {
                    continue;
                }
                let Ok(meta) = entry.metadata().and_then(|m| {
                    if m.is_symlink() { fs::metadata(&path) } else { Ok(m) }
                }) else { continue };
                if meta.is_file() {
                    inspect_file(&path, Some(meta));
                } else if meta.is_dir() && (depth == 0 ||
                    (depth == 1 && r.source == "claude" && entry.file_name() == "subagents"))
                {
                    inspect_file(&path, Some(meta));
                    dirs.push((path, depth + 1));
                }
            }
        }
    }

    mix(file_count as u64);
    LiveTelemetryTickDto {
        fingerprint: format!("{hash:016x}:{file_count}:{total_bytes}"),
        file_count,
        total_bytes,
        latest_mtime_ms,
    }
}

fn validate_rule_target_file(target_file: &str) -> Result<&'static str, String> {
    match target_file.trim() {
        "CLAUDE.md" => Ok("CLAUDE.md"),
        "AGENTS.md" => Ok("AGENTS.md"),
        other => Err(format!(
            "仅允许写入项目根目录下的 CLAUDE.md 或 AGENTS.md（拒绝目标：{other}）"
        )),
    }
}

pub fn preview_project_rule_inner(
    code_dir: &str,
    target_file: &str,
    rule_markdown: &str,
) -> Result<ProjectRulePreviewDto, String> {
    let safe_file = validate_rule_target_file(target_file)?;
    let dir = Path::new(code_dir.trim());
    if code_dir.trim().is_empty() || !dir.is_dir() {
        return Err(format!("本地项目目录不存在或不可访问：{code_dir}"));
    }
    let full_path = dir.join(safe_file);
    let exists = full_path.is_file();
    let existing = if exists {
        fs::read_to_string(&full_path).map_err(|e| format!("读取 {safe_file} 失败：{e}"))?
    } else {
        String::new()
    };

    // Split incoming rules into `## ...` blocks for idempotent deduplication
    let mut blocks: Vec<(String, String)> = Vec::new();
    let mut cur_heading = String::new();
    let mut cur_lines: Vec<&str> = Vec::new();
    for line in rule_markdown.trim().lines() {
        if line.trim_start().starts_with("## ") {
            if !cur_lines.is_empty() {
                blocks.push((cur_heading.clone(), cur_lines.join("\n").trim().to_string()));
                cur_lines.clear();
            }
            cur_heading = line.trim().to_string();
        }
        cur_lines.push(line);
    }
    if !cur_lines.is_empty() {
        blocks.push((cur_heading, cur_lines.join("\n").trim().to_string()));
    }

    let mut missing_blocks: Vec<String> = Vec::new();
    let mut added_sections: Vec<String> = Vec::new();
    for (heading, body) in blocks {
        if body.is_empty() {
            continue;
        }
        let dup = if !heading.is_empty() {
            existing.lines().any(|l| l.trim() == heading)
        } else {
            existing.contains(&body)
        };
        if !dup {
            if !heading.is_empty() {
                added_sections.push(heading.trim_start_matches('#').trim().to_string());
            }
            missing_blocks.push(body);
        }
    }

    let already_present = missing_blocks.is_empty();
    let proposed_content = if already_present {
        existing.clone()
    } else if existing.trim().is_empty() {
        format!(
            "# AI 编程协作工程约束\n\n{}\n",
            missing_blocks.join("\n\n")
        )
    } else {
        let mut base = existing.trim_end().to_string();
        if !base.contains("<!-- TCER 实测工程约束 -->") {
            base.push_str("\n\n<!-- TCER 实测工程约束 -->");
        }
        base.push_str("\n\n");
        base.push_str(&missing_blocks.join("\n\n"));
        base.push('\n');
        base
    };

    // Build compact unified diff preview lines
    let mut diff_lines: Vec<DiffLine> = Vec::new();
    if already_present {
        diff_lines.push(DiffLine {
            line_type: "context".to_string(),
            path: safe_file.to_string(),
            old_no: None,
            new_no: None,
            text: format!("{safe_file} 中已包含相同的规则章节，无需重复追加。"),
        });
    } else {
        let existing_lines: Vec<&str> = existing.lines().collect();
        let old_line_count = existing_lines.len();
        let tail_start = old_line_count.saturating_sub(3);
        for (idx, &l) in existing_lines.iter().enumerate().skip(tail_start) {
            diff_lines.push(DiffLine {
                line_type: "context".to_string(),
                path: safe_file.to_string(),
                old_no: Some((idx + 1) as i64),
                new_no: Some((idx + 1) as i64),
                text: l.to_string(),
            });
        }
        let added_part = if existing.trim().is_empty() {
            proposed_content.as_str()
        } else {
            &proposed_content[existing.trim_end().len()..]
        };
        let mut next_no = (old_line_count + 1) as i64;
        for l in added_part.lines() {
            if next_no == (old_line_count + 1) as i64 && l.is_empty() && old_line_count > 0 {
                continue;
            }
            diff_lines.push(DiffLine {
                line_type: "add".to_string(),
                path: safe_file.to_string(),
                old_no: None,
                new_no: Some(next_no),
                text: l.to_string(),
            });
            next_no += 1;
        }
    }

    Ok(ProjectRulePreviewDto {
        target_path: full_path.to_string_lossy().into_owned(),
        target_file: safe_file.to_string(),
        exists,
        already_present,
        added_sections,
        diff_lines,
        proposed_content,
    })
}

pub fn apply_project_rule_inner(
    code_dir: &str,
    target_file: &str,
    rule_markdown: &str,
    confirmed: bool,
) -> Result<ProjectRuleApplyDto, String> {
    if !confirmed {
        return Err("写入本地项目规则文件需要显式确认（confirmed=true）".to_string());
    }
    let preview = preview_project_rule_inner(code_dir, target_file, rule_markdown)?;
    if !preview.already_present {
        fs::write(&preview.target_path, preview.proposed_content.as_bytes())
            .map_err(|e| format!("写入 {} 失败：{e}", preview.target_path))?;
    }
    Ok(ProjectRuleApplyDto {
        target_path: preview.target_path,
        target_file: preview.target_file,
        bytes_written: preview.proposed_content.len(),
        created_new: !preview.exists && !preview.already_present,
        already_present: preview.already_present,
    })
}

pub fn scan_real_projects_inner(
    state: &DesktopState,
    since: Option<String>,
    until: Option<String>,
) -> Result<Vec<RealProjectSummaryRow>, String> {
    let cancel_flag = {
        let mut guard = state
            .analysis_cancel
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        guard.store(true, Ordering::Relaxed);
        let next = Arc::new(AtomicBool::new(false));
        *guard = next.clone();
        next
    };

    let refs = paths::list_project_refs("all");
    let mut hidden_by_source: HashMap<String, HashSet<String>> = HashMap::new();
    for src in hidden_store::sources_with_hidden() {
        let ks = hidden_store::hidden_keys(&src);
        if !ks.is_empty() {
            hidden_by_source.insert(src, ks);
        }
    }
    let since_clean = since.as_deref().map(str::trim).filter(|s| !s.is_empty());
    let until_clean = until.as_deref().map(str::trim).filter(|s| !s.is_empty());
    analyze::real_projects_scan(
        &refs,
        since_clean,
        until_clean,
        if hidden_by_source.is_empty() {
            None
        } else {
            Some(&hidden_by_source)
        },
        Some(&cancel_flag),
    )
    .map(|(rows, _)| rows)
    .map_err(|e| e.to_string())
}

fn project_contains_session_path(r: &ProjectRef, path: &Path) -> bool {
    // Antigravity, Codex and omp projects can share a storage directory.
    // Only Claude uses a project-specific directory as the membership test.
    r.session_paths.iter().any(|p| p == path)
        || r.path.as_ref().is_some_and(|p| {
            (r.source == "claude" && path.starts_with(p))
                || (matches!(r.source.as_str(), "opencode" | "t3") && p == path)
        })
}

pub fn resolve_native_session_inner(
    source: &str,
    native_id: &str,
    native_path: Option<String>,
) -> NativeSessionTargetDto {
    let raw_trimmed = source.trim();
    let src = {
        let mapped = tcer_core::readers::t3::provider_key(Some(raw_trimmed));
        if mapped.is_empty() {
            raw_trimmed.to_lowercase()
        } else {
            mapped
        }
    };
    let label = source_display_label(&src).to_string();
    let refs = paths::list_project_refs(&src);
    let trimmed_id = native_id.trim();

    let resolved_from_core: Option<String> = if native_path
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .is_none()
        && !trimmed_id.is_empty()
        && src != "t3"
    {
        let probe = NativeExecutionRef {
            native_id: trimmed_id.to_string(),
            driver: src.clone(),
            strength: "strong".to_string(),
            kind: "thread".to_string(),
            provider_instance_id: src.clone(),
        };
        cross_source::resolve_native_ref(Some(&probe))
            .and_then(|loc| loc.path)
            .map(|p| p.to_string_lossy().into_owned())
    } else {
        None
    };

    let effective_path = native_path
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .or(resolved_from_core.as_deref());

    for r in refs {
        // Match by explicit or cross_source-resolved path first if present
        if let Some(wp) = effective_path {
            if project_contains_session_path(&r, Path::new(wp)) {
                if src == "opencode" && !trimmed_id.is_empty() {
                    if !tcer_core::readers::opencode::sessions_for_ref(&r)
                        .iter()
                        .any(|s| s == trimmed_id)
                    {
                        continue;
                    }
                }
                if src == "t3" && !trimmed_id.is_empty() {
                    if !tcer_core::readers::t3::sessions_for_ref(&r)
                        .iter()
                        .any(|s| s == trimmed_id)
                    {
                        continue;
                    }
                }
                return NativeSessionTargetDto {
                    found: true,
                    source: src,
                    source_label: label,
                    project_ref: Some(r),
                    session_id: trimmed_id.to_string(),
                    session_path: Some(wp.to_string()),
                    note: "已匹配本地执行会话路径".to_string(),
                };
            }
        }
        // Match by session filename / stem / SQLite session row containing `native_id`
        if !trimmed_id.is_empty() {
            if src == "opencode"
                && tcer_core::readers::opencode::sessions_for_ref(&r)
                    .iter()
                    .any(|s| s == trimmed_id)
            {
                let db_p = r.path.as_ref().map(|p| p.to_string_lossy().into_owned());
                return NativeSessionTargetDto {
                    found: true,
                    source: src,
                    source_label: label,
                    project_ref: Some(r),
                    session_id: trimmed_id.to_string(),
                    session_path: db_p,
                    note: "已在 OpenCode 数据库定位会话".to_string(),
                };
            }
            if src == "t3"
                && tcer_core::readers::t3::sessions_for_ref(&r)
                    .iter()
                    .any(|s| s == trimmed_id)
            {
                let db_p = r.path.as_ref().map(|p| p.to_string_lossy().into_owned());
                return NativeSessionTargetDto {
                    found: true,
                    source: src,
                    source_label: label,
                    project_ref: Some(r),
                    session_id: trimmed_id.to_string(),
                    session_path: db_p,
                    note: "已在 T3 编排数据库定位工作流".to_string(),
                };
            }
            for sp in &r.session_paths {
                let s = sp.to_string_lossy();
                if s.contains(trimmed_id) {
                    return NativeSessionTargetDto {
                        found: true,
                        source: src,
                        source_label: label,
                        project_ref: Some(r.clone()),
                        session_id: trimmed_id.to_string(),
                        session_path: Some(s.into_owned()),
                        note: "已按原生线程 ID 定位会话文件".to_string(),
                    };
                }
            }
            if let Some(dir) = r.path.as_ref().filter(|_| src == "claude") {
                let cand_jsonl = dir.join(format!("{trimmed_id}.jsonl"));
                if cand_jsonl.is_file() {
                    return NativeSessionTargetDto {
                        found: true,
                        source: src,
                        source_label: label,
                        project_ref: Some(r.clone()),
                        session_id: trimmed_id.to_string(),
                        session_path: Some(cand_jsonl.to_string_lossy().into_owned()),
                        note: "已在项目目录定位原生会话文件".to_string(),
                    };
                }
            }
        }
    }

    NativeSessionTargetDto {
        found: false,
        source: src,
        source_label: label,
        project_ref: None,
        session_id: trimmed_id.to_string(),
        session_path: native_path.or(resolved_from_core),
        note: "本地未找到对应的原生执行器会话文件（可能已被清理或位于其他数据目录）".to_string(),
    }
}

pub fn load_session_transcript_inner(
    state: &DesktopState,
    source: &str,
    path: &str,
    session_id: Option<String>,
    view: Option<String>,
    expand_all: bool,
    show_injected: bool,
) -> Result<TranscriptBundleDto, String> {
    let cancel_flag = {
        let mut guard = state
            .transcript_cancel
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        guard.store(true, Ordering::Relaxed);
        let next = Arc::new(AtomicBool::new(false));
        *guard = next.clone();
        next
    };

    let p = PathBuf::from(path);
    let tr = transcript::load_shared_body(source, &p, session_id.as_deref(), true, Some(&cancel_flag))?;

    let auto_show_injected = !show_injected
        && !tr.turns.is_empty()
        && tr.turns.iter().all(|t| t.question.is_none())
        && tr.turns.iter().any(|t| !t.injected.is_empty());
    let eff_show_injected = show_injected || auto_show_injected;

    let view_mode = view.as_deref().unwrap_or(transcript::VIEW_ALL);
    let turn_index = transcript::build_turn_index(&tr.turns);
    let telemetries = transcript::compute_turn_telemetries(&tr);
    let file_changes = transcript::summarize_file_changes(&tr);
    let rows = transcript::flatten_rows(
        &tr.turns,
        view_mode,
        expand_all,
        None,
        None,
        None,
        eff_show_injected,
    );
    let resume_cli = transcript::resume_command(
        &tr.source,
        tr.session_id.as_deref(),
        Some(Path::new(&tr.path)),
    );
    let cd_resume_bash =
        transcript::cd_resume_command(tr.cwd.as_deref(), resume_cli.as_deref(), "bash");
    let cd_resume_powershell =
        transcript::cd_resume_command(tr.cwd.as_deref(), resume_cli.as_deref(), "powershell");

    if cancel_flag.load(Ordering::Relaxed) {
        return Err("cancelled".to_string());
    }
    let wire_tr = transcript_for_display(&tr, &p, session_id.as_deref());
    {
        // A newer request may have superseded this one during header replay.
        let current = state.transcript_cancel.lock().unwrap_or_else(|e| e.into_inner());
        if !Arc::ptr_eq(&current, &cancel_flag) || cancel_flag.load(Ordering::Relaxed) {
            return Err("cancelled".to_string());
        }
        let mut guard = state.loaded_transcript.lock().unwrap_or_else(|e| e.into_inner());
        *guard = Some(tr);
    }

    Ok(TranscriptBundleDto {
        transcript: wire_tr,
        turn_index,
        telemetries,
        file_changes,
        rows,
        search_hits: None,
        resume_cli,
        cd_resume_bash,
        cd_resume_powershell,
        auto_show_injected,
    })
}

/// Stateless, non-mutating transcript loader for the Master-Detail Docked Split Trace Inspector
/// (`DockedTurnInspector`) so inspecting turns inside `概览` never clobbers `DesktopState::loaded_transcript`.
pub fn peek_session_transcript_inner(
    source: &str,
    path: &str,
    session_id: Option<String>,
) -> Result<TranscriptBundleDto, String> {
    let p = PathBuf::from(path);
    let tr_arc = transcript::load_shared_body(source, &p, session_id.as_deref(), true, None)?;
    let tr = tr_arc.as_ref();
    let auto_show_injected = !tr.turns.is_empty()
        && tr.turns.iter().all(|t| t.question.is_none())
        && tr.turns.iter().any(|t| !t.injected.is_empty());
    let turn_index = transcript::build_turn_index(&tr.turns);
    let telemetries = transcript::compute_turn_telemetries(tr);
    let file_changes = transcript::summarize_file_changes(tr);
    let rows = transcript::flatten_rows(
        &tr.turns,
        transcript::VIEW_ALL,
        false,
        None,
        None,
        None,
        auto_show_injected,
    );
    let resume_cli = transcript::resume_command(
        &tr.source,
        tr.session_id.as_deref(),
        Some(Path::new(&tr.path)),
    );
    let cd_resume_bash =
        transcript::cd_resume_command(tr.cwd.as_deref(), resume_cli.as_deref(), "bash");
    let cd_resume_powershell =
        transcript::cd_resume_command(tr.cwd.as_deref(), resume_cli.as_deref(), "powershell");
    let wire_tr = transcript_for_display(tr, &p, session_id.as_deref());
    Ok(TranscriptBundleDto {
        transcript: wire_tr,
        turn_index,
        telemetries,
        file_changes,
        rows,
        search_hits: None,
        resume_cli,
        cd_resume_bash,
        cd_resume_powershell,
        auto_show_injected,
    })
}

fn resolve_user_question_turn_idx(turns: &[transcript::Turn], one_based_user_turn: usize) -> Option<usize> {
    if one_based_user_turn == 0 || turns.is_empty() {
        return None;
    }
    let question_turn_indices: Vec<usize> = turns
        .iter()
        .enumerate()
        .filter_map(|(idx, t)| if t.question.is_some() { Some(idx) } else { None })
        .collect();
    if !question_turn_indices.is_empty() {
        let clamped = (one_based_user_turn - 1).min(question_turn_indices.len() - 1);
        Some(question_turn_indices[clamped])
    } else {
        Some((one_based_user_turn - 1).min(turns.len() - 1))
    }
}

/// Fast, stateless preview extractor for the Raycast-style Dual-Pane `Ctrl+K` Spotlight right column.
pub fn spotlight_preview_inner(
    source: &str,
    path: &str,
    session_id: Option<String>,
    turn_index: Option<usize>,
    file_path: Option<String>,
) -> Result<SpotlightPreviewDto, String> {
    let p = PathBuf::from(path);
    let tr_arc = transcript::load_shared_body(source, &p, session_id.as_deref(), true, None)?;
    let tr = tr_arc.as_ref();
    let file_changes = transcript::summarize_file_changes(tr);
    let resume_cli = transcript::resume_command(
        &tr.source,
        tr.session_id.as_deref(),
        Some(Path::new(&tr.path)),
    );

    let first_prompt = tr
        .turns
        .iter()
        .find_map(|t| t.question.as_ref())
        .and_then(|q| tr.messages.get(q.message_index))
        .map(transcript::message_text)
        .map(|s| transcript::snippet(s.trim(), 220))
        .filter(|s| !s.is_empty());

    let target_zero = turn_index
        .filter(|&u| u > 0)
        .and_then(|u| resolve_user_question_turn_idx(&tr.turns, u));
    let target_turn_prompt = target_zero
        .and_then(|ti| tr.turns.get(ti))
        .and_then(|t| t.question.as_ref())
        .and_then(|q| tr.messages.get(q.message_index))
        .map(transcript::message_text)
        .map(|s| transcript::snippet(s.trim(), 220))
        .filter(|s| !s.is_empty());

    let mut tool_calls = 0usize;
    let mut tool_errors = 0usize;
    let mut subagent_calls = 0usize;
    let mut added_lines = 0usize;
    let mut removed_lines = 0usize;
    let mut diff_file: Option<String> = None;
    let mut diff_lines: Vec<transcript::DiffLine> = Vec::new();

    let wanted_file_norm = file_path
        .as_deref()
        .map(|f| f.replace('\\', "/"))
        .filter(|f| !f.is_empty());

    let matches_wanted_file = |cand: &str, wanted: &str| -> bool {
        let cn = cand.replace('\\', "/");
        cn == wanted || cn.ends_with(&format!("/{wanted}")) || wanted.ends_with(&format!("/{cn}"))
    };

    for (ti, t) in tr.turns.iter().enumerate() {
        for s in &t.steps {
            if let transcript::Step::Tool(ts_step) = s {
                tool_calls += 1;
                if ts_step.status == "error" || ts_step.status == "interrupted" {
                    tool_errors += 1;
                }
                if let Some(ref c) = ts_step.call {
                    if c.kind == "agent"
                        || matches!(
                            c.raw_name.as_str(),
                            "Agent" | "Task" | "invoke_subagent" | "delegate_task"
                        )
                    {
                        subagent_calls += 1;
                    }
                    if let Some(ref d) = c.diff {
                        added_lines += d.added;
                        removed_lines += d.removed;

                        let turn_matches = target_zero.map(|tz| tz == ti).unwrap_or(true);
                        let file_matches = match wanted_file_norm.as_deref() {
                            Some(wf) => d.files.iter().any(|fe| matches_wanted_file(&fe.path, wf)),
                            None => true,
                        };
                        let should_pick = if diff_lines.is_empty() {
                            file_matches && (turn_matches || wanted_file_norm.is_some())
                        } else {
                            // Upgrade to an exact turn+file match if we previously grabbed an earlier turn
                            wanted_file_norm.is_some() && file_matches && turn_matches
                        };
                        if should_pick {
                            let raw_opt = transcript::build_input_diff(c, true).or_else(|| {
                                transcript::read_content(d.full.as_ref(), 32 * 1024)
                            });
                            if let Some(raw_diff) = raw_opt {
                                let mut parsed = transcript::parse_diff(&raw_diff);
                                if parsed.len() > 22 {
                                    parsed.truncate(22);
                                }
                                if !parsed.is_empty() {
                                    diff_file = d.files.first().map(|f| f.path.clone());
                                    diff_lines = parsed;
                                }
                            }
                        }
                    }
                }
            }
        }
    }

    let question_turns_cnt = tr.turns.iter().filter(|t| t.question.is_some()).count();
    let effective_turn_count = if question_turns_cnt > 0 {
        question_turns_cnt
    } else {
        tr.turns.len()
    };

    let touched_files = file_changes
        .into_iter()
        .take(8)
        .map(|fc| fc.path)
        .collect();

    Ok(SpotlightPreviewDto {
        first_prompt,
        target_turn_prompt,
        turn_count: effective_turn_count,
        tool_calls,
        tool_errors,
        subagent_calls,
        added_lines,
        removed_lines,
        touched_files,
        resume_cli,
        diff_file,
        diff_lines,
    })
}

fn dominant_model_from_usage(u: &tcer_core::models::TokenUsage) -> Option<String> {
    u.per_model
        .iter()
        .max_by_key(|(_, mu)| mu.total_any())
        .map(|(m, _)| m.clone())
        .or_else(|| u.models.iter().next().cloned())
}

fn extract_transcript_first_prompt_and_role(
    source: &str,
    path: &Path,
    session_id: Option<&str>,
) -> (Option<String>, Option<String>) {
    let Ok(tr) = transcript::load_shared_body(source, path, session_id, true, None) else {
        return (None, None);
    };
    let mut first_prompt: Option<String> = None;
    for t in &tr.turns {
        if let Some(ref q) = t.question {
            let clean = q.text.trim();
            if !clean.is_empty() {
                let single_line = clean.lines().next().unwrap_or(clean).trim();
                let preview = transcript::snippet(single_line, 96);
                if !preview.is_empty() {
                    first_prompt = Some(preview);
                    break;
                }
            }
        }
    }
    if first_prompt.is_none() {
        for m in &tr.messages {
            if m.role == "user" {
                let txt = transcript::message_text(m);
                let stripped = tcer_core::user_input::strip_injections(&txt);
                let clean = stripped.trim();
                if !clean.is_empty() {
                    let single_line = clean.lines().next().unwrap_or(clean).trim();
                    let preview = transcript::snippet(single_line, 96);
                    if !preview.is_empty() {
                        first_prompt = Some(preview);
                        break;
                    }
                }
            }
        }
    }
    let title = tr.title.clone().filter(|t| !t.trim().is_empty());
    (title, first_prompt)
}

fn collect_claude_subagents_recursive(dir: &Path, out: &mut Vec<PathBuf>) {
    let Ok(rd) = fs::read_dir(dir) else {
        return;
    };
    for e in rd.flatten() {
        let p = e.path();
        if p.is_dir() {
            collect_claude_subagents_recursive(&p, out);
        } else if p.extension().and_then(|s| s.to_str()) == Some("jsonl")
            && p.file_name().and_then(|s| s.to_str()) != Some("journal.jsonl")
            && tcer_core::readers::claude::is_subagent(&p)
        {
            out.push(p);
        }
    }
}

fn is_likely_raw_model_id(s: &str) -> bool {
    let t = s.trim().to_ascii_lowercase();
    (t.starts_with("claude-")
        || t.starts_with("gpt-")
        || t.starts_with("gemini-")
        || t.starts_with("o1-")
        || t.starts_with("o3-")
        || t.starts_with("o4-")
        || t.starts_with("deepseek-"))
        && !t.contains(' ')
}

fn parse_agent_type_from_preview(preview: &str) -> Option<String> {
    for key in ["subagent_type", "agent_type", "TypeName", "role", "Role"] {
        if let Some(pos) = preview.find(key) {
            let after = preview[pos + key.len()..].trim_start();
            let rest = after
                .strip_prefix(':')
                .or_else(|| after.strip_prefix("\":"))
                .map(str::trim_start);
            if let Some(val_part) = rest {
                let unquoted = val_part.trim_start_matches('"');
                let token: String = unquoted
                    .chars()
                    .take_while(|&ch| ch != '"' && ch != ',' && ch != '\n' && ch != '}')
                    .collect();
                let clean = token.trim();
                if !clean.is_empty() && !is_likely_raw_model_id(clean) {
                    return Some(clean.to_string());
                }
            }
        }
    }
    None
}

fn extract_agent_role_title_and_prompt_from_json(
    v: &Value,
) -> (Option<String>, Option<String>, Option<String>) {
    if let Some(arr) = v.get("Subagents").and_then(|x| x.as_array()) {
        if let Some(first) = arr.first() {
            let (r, t, p) = extract_agent_role_title_and_prompt_from_json(first);
            if r.is_some() || t.is_some() || p.is_some() {
                return (r, t, p);
            }
        }
    }
    let pick = |keys: &[&str]| -> Option<String> {
        for k in keys {
            if let Some(s) = v.get(*k).and_then(|x| x.as_str()) {
                let clean = s.lines().next().unwrap_or("").trim();
                if !clean.is_empty() && !is_likely_raw_model_id(clean) {
                    return Some(clean.to_string());
                }
            }
        }
        None
    };
    let role = pick(&["subagent_type", "agent_type", "TypeName", "agent"]);
    let title = pick(&["description", "Role", "role", "title", "task", "prompt", "Prompt"]);
    let prompt = pick(&["prompt", "Prompt", "task", "brief", "message", "description"]);
    (role, title, prompt)
}

#[derive(Debug, Clone)]
struct ParentAgentCallHint {
    role: Option<String>,
    title: String,
    prompt: String,
    call_ts: Option<i64>,
    parent_turn_index: usize,
    parent_step_id: String,
}

fn extract_parent_agent_calls(
    source: &str,
    path: &Path,
    session_id: Option<&str>,
) -> Vec<ParentAgentCallHint> {
    let Ok(tr) = transcript::load_shared_body(source, path, session_id, true, None) else {
        return Vec::new();
    };
    let mut calls = Vec::new();
    for (ti, t) in tr.turns.iter().enumerate() {
        let one_based_turn = ti + 1;
        let turn_ts = tr.messages.get(t.first_message_index).and_then(|m| m.ts);
        for s in &t.steps {
            if let transcript::Step::Tool(ts_step) = s {
                if let Some(ref c) = ts_step.call {
                    if c.kind == "agent"
                        || matches!(
                            c.raw_name.as_str(),
                            "Agent" | "Task" | "invoke_subagent" | "delegate_task"
                        )
                    {
                        let call_ts = tr
                            .messages
                            .get(ts_step.message_index)
                            .and_then(|m| m.ts)
                            .or(turn_ts);
                        let raw_input = if c.input_preview.chars().count() >= c.input_total_len {
                            Some(c.input_preview.clone())
                        } else {
                            transcript::read_content(c.input_full.as_ref(), 64 * 1024)
                                .or_else(|| Some(c.input_preview.clone()))
                        };
                        let parsed_val = raw_input
                            .as_deref()
                            .and_then(|txt| serde_json::from_str::<Value>(txt).ok());

                        if let Some(arr) = parsed_val
                            .as_ref()
                            .and_then(|v| v.get("Subagents"))
                            .and_then(|x| x.as_array())
                            .filter(|a| !a.is_empty())
                        {
                            for item in arr {
                                let (r, ttl, prm) =
                                    extract_agent_role_title_and_prompt_from_json(item);
                                calls.push(ParentAgentCallHint {
                                    role: r,
                                    title: ttl.unwrap_or_default(),
                                    prompt: prm.unwrap_or_default(),
                                    call_ts,
                                    parent_turn_index: one_based_turn,
                                    parent_step_id: ts_step.id.clone(),
                                });
                            }
                            continue;
                        }

                        let (json_role, json_title, json_prompt) = parsed_val
                            .as_ref()
                            .map(extract_agent_role_title_and_prompt_from_json)
                            .unwrap_or((None, None, None));

                        let role = json_role
                            .or_else(|| {
                                c.detail
                                    .clone()
                                    .filter(|d| !d.trim().is_empty() && !is_likely_raw_model_id(d))
                            })
                            .or_else(|| {
                                raw_input
                                    .as_deref()
                                    .and_then(parse_agent_type_from_preview)
                            });
                        let title = json_title
                            .or_else(|| {
                                let ct = c.title.trim();
                                if !ct.is_empty() && !is_likely_raw_model_id(ct) {
                                    Some(ct.to_string())
                                } else {
                                    None
                                }
                            })
                            .unwrap_or_default();
                        let prompt = json_prompt.unwrap_or_else(|| title.clone());
                        calls.push(ParentAgentCallHint {
                            role,
                            title,
                            prompt,
                            call_ts,
                            parent_turn_index: one_based_turn,
                            parent_step_id: ts_step.id.clone(),
                        });
                    }
                }
            }
        }
    }
    calls
}

fn norm_prompt_key(s: &str) -> String {
    s.split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .to_lowercase()
}

fn match_subagents_to_parent_calls(
    entries: &mut [SubagentEntryDto],
    parent_calls: &[ParentAgentCallHint],
) {
    if entries.is_empty() || parent_calls.is_empty() {
        return;
    }
    let mut used = vec![false; parent_calls.len()];
    let mut matched_call: Vec<Option<usize>> = vec![None; entries.len()];

    // Pass 1: Match by prompt/title prefix similarity (+ optional timestamp plausibility)
    for (ei, entry) in entries.iter().enumerate() {
        let ep = entry
            .prompt_preview
            .as_deref()
            .map(norm_prompt_key)
            .unwrap_or_default();
        if ep.chars().count() < 6 {
            continue;
        }
        let ep_head: String = ep.chars().take(40).collect();
        let mut best: Option<(i32, usize)> = None;
        for (ci, call) in parent_calls.iter().enumerate() {
            if used[ci] {
                continue;
            }
            let cp = norm_prompt_key(&call.prompt);
            let ct = norm_prompt_key(&call.title);
            let cp_head: String = cp.chars().take(40).collect();
            let prompt_match = (!cp_head.is_empty()
                && (ep.starts_with(&cp_head) || cp.starts_with(&ep_head) || ep.contains(&cp_head)))
                || (!ct.is_empty() && ct.chars().count() >= 6 && ep.contains(&ct));
            if !prompt_match {
                continue;
            }
            let mut score = 100i32;
            if let (Some(st), Some(ct_ms)) = (entry.started_at, call.call_ts) {
                let delta = st - ct_ms;
                if (-5_000..=120_000).contains(&delta) {
                    score += 40;
                } else if delta < -30_000 {
                    score -= 30;
                }
            }
            if best.is_none_or(|(bs, _)| score > bs) {
                best = Some((score, ci));
            }
        }
        if let Some((_, ci)) = best {
            used[ci] = true;
            matched_call[ei] = Some(ci);
        }
    }

    // Pass 2: Pair remaining chronologically sorted subagents with remaining parent calls in time order
    for (ei, entry) in entries.iter().enumerate() {
        if matched_call[ei].is_some() {
            continue;
        }
        let pick = parent_calls
            .iter()
            .enumerate()
            .filter(|(ci, _)| !used[*ci])
            .find(|(_, call)| match (entry.started_at, call.call_ts) {
                (Some(st), Some(ct_ms)) => ct_ms <= st + 30_000,
                _ => true,
            })
            .or_else(|| {
                parent_calls
                    .iter()
                    .enumerate()
                    .find(|(ci, _)| !used[*ci])
            })
            .map(|(ci, _)| ci);
        if let Some(ci) = pick {
            used[ci] = true;
            matched_call[ei] = Some(ci);
        }
    }

    for (ei, entry) in entries.iter_mut().enumerate() {
        if let Some(ci) = matched_call[ei] {
            let hint = &parent_calls[ci];
            entry.parent_turn_index = Some(hint.parent_turn_index);
            entry.parent_step_id = Some(hint.parent_step_id.clone());
            if entry.agent_type.is_none() {
                entry.agent_type = hint.role.clone();
            }
            let h_title = hint.title.trim();
            if !h_title.is_empty()
                && h_title != "Agent"
                && h_title != "Task"
                && !is_likely_raw_model_id(h_title)
                && (entry.source == "claude"
                    || entry.label.starts_with("子代理 #")
                    || entry.label.starts_with("执行体 #")
                    || entry.label.starts_with("子会话 #"))
            {
                entry.label = transcript::snippet(h_title, 52);
            }
        }
    }
}

/// Discover and summarize all folded child subagent conversations belonging to a parent session
/// across all 6 Native Harnesses + T3 Orchestration Flow so `TranscriptReader` can inspect them 1-by-1.
pub fn list_session_subagents_inner(
    source: &str,
    path: &str,
    session_id: Option<String>,
) -> Vec<SubagentEntryDto> {
    let src = if source.trim().is_empty() {
        "claude"
    } else {
        source.trim()
    };
    let p = PathBuf::from(path);
    let parent_calls = extract_parent_agent_calls(src, &p, session_id.as_deref());
    let mut entries: Vec<SubagentEntryDto> = Vec::new();

    match src {
        "claude" => {
            if tcer_core::readers::claude::is_subagent(&p) {
                return Vec::new();
            }
            let (_sid, _main, session_dir) = tcer_core::readers::claude::session_artifacts(&p);
            if !session_dir.is_dir() {
                return Vec::new();
            }
            let mut sub_files = Vec::new();
            collect_claude_subagents_recursive(&session_dir, &mut sub_files);
            sub_files.sort();
            for sf in sub_files {
                let (u, loc_opt) =
                    tcer_core::readers::claude::scan_session(&sf, true, true, true, None);
                if u.total() == 0 && u.assistant_msgs == 0 {
                    continue;
                }
                let ord = entries.len() + 1;
                let meta = tcer_core::readers::claude::read_session_meta(&sf);
                let (tr_title, first_prompt) = extract_transcript_first_prompt_and_role(
                    "claude",
                    &sf,
                    meta.session_id.as_deref(),
                );
                let stem = sf
                    .file_stem()
                    .and_then(|s| s.to_str())
                    .unwrap_or("subagent")
                    .to_string();
                let label = meta
                    .title
                    .filter(|t| !is_likely_raw_model_id(t))
                    .or_else(|| tr_title.filter(|t| !is_likely_raw_model_id(t)))
                    .or_else(|| first_prompt.clone())
                    .unwrap_or_else(|| format!("子代理 #{ord} ({stem})"));
                let net_loc = loc_opt.map(|l| l.added - l.deleted).unwrap_or(0);
                let tc_sum: i64 = u.tool_calls.values().sum();
                entries.push(SubagentEntryDto {
                    id: stem.clone(),
                    label: transcript::snippet(&label, 52),
                    agent_type: None,
                    source: "claude".to_string(),
                    path: sf.to_string_lossy().into_owned(),
                    session_id: meta.session_id.or(Some(stem)),
                    model: dominant_model_from_usage(&u),
                    turns: u.assistant_msgs,
                    tool_calls: tc_sum,
                    tool_errors: u.tool_errors,
                    total_tokens: u.total(),
                    cost_usd: metrics::cost_usd(&u, None),
                    net_loc,
                    duration_ms: u.session_duration_ms,
                    started_at: u.started_at,
                    ended_at: u.ended_at,
                    parent_turn_index: None,
                    parent_step_id: None,
                    is_killed: false,
                    prompt_preview: first_prompt,
                });
            }
        }
        "codex" => {
            let subs = tcer_core::readers::codex::folded_children(&p);
            for sf in subs {
                let u = tcer_core::readers::codex::aggregate_single(&sf);
                if u.total() == 0 && u.assistant_msgs == 0 {
                    continue;
                }
                let ord = entries.len() + 1;
                let loc = tcer_core::readers::codex::session_loc_full(&sf);
                let meta = tcer_core::readers::codex::read_session_meta(&sf);
                let (tr_title, first_prompt) = extract_transcript_first_prompt_and_role(
                    "codex",
                    &sf,
                    meta.session_id.as_deref(),
                );
                let stem = meta
                    .session_id
                    .clone()
                    .unwrap_or_else(|| format!("codex-sub-{ord}"));
                let label = meta
                    .title
                    .or(tr_title)
                    .or_else(|| first_prompt.clone())
                    .unwrap_or_else(|| format!("协作子线程 #{ord}"));
                let tc_sum: i64 = u.tool_calls.values().sum();
                entries.push(SubagentEntryDto {
                    id: stem.clone(),
                    label: transcript::snippet(&label, 52),
                    agent_type: meta.collaboration_mode,
                    source: "codex".to_string(),
                    path: sf.to_string_lossy().into_owned(),
                    session_id: Some(stem),
                    model: dominant_model_from_usage(&u),
                    turns: u.assistant_msgs,
                    tool_calls: tc_sum,
                    tool_errors: u.tool_errors,
                    total_tokens: u.total(),
                    cost_usd: metrics::cost_usd(&u, None),
                    net_loc: loc.added - loc.deleted,
                    duration_ms: u.session_duration_ms,
                    started_at: u.started_at,
                    ended_at: u.ended_at,
                    parent_turn_index: None,
                    parent_step_id: None,
                    is_killed: false,
                    prompt_preview: first_prompt,
                });
            }
        }
        "omp" | "pi" => {
            let subs = tcer_core::readers::omp::subagent_files(&p);
            for sf in subs {
                let u = tcer_core::readers::omp::aggregate_single(&sf, true);
                if u.total() == 0 && u.assistant_msgs == 0 {
                    continue;
                }
                let ord = entries.len() + 1;
                let loc = tcer_core::readers::omp::session_loc_full(&sf);
                let meta = if src == "pi" {
                    tcer_core::readers::pi::read_session_meta(&sf)
                } else {
                    tcer_core::readers::omp::read_session_meta(&sf)
                };
                let (tr_title, first_prompt) =
                    extract_transcript_first_prompt_and_role(src, &sf, meta.session_id.as_deref());
                let stem = sf
                    .file_stem()
                    .and_then(|s| s.to_str())
                    .unwrap_or("sub")
                    .to_string();
                let label = meta
                    .title
                    .or(tr_title)
                    .or_else(|| first_prompt.clone())
                    .unwrap_or_else(|| format!("子代理 #{ord} ({stem})"));
                let tc_sum: i64 = u.tool_calls.values().sum();
                entries.push(SubagentEntryDto {
                    id: stem.clone(),
                    label: transcript::snippet(&label, 52),
                    agent_type: None,
                    source: src.to_string(),
                    path: sf.to_string_lossy().into_owned(),
                    session_id: meta.session_id.or(Some(stem)),
                    model: dominant_model_from_usage(&u),
                    turns: u.assistant_msgs,
                    tool_calls: tc_sum,
                    tool_errors: u.tool_errors,
                    total_tokens: u.total(),
                    cost_usd: metrics::cost_usd(&u, None),
                    net_loc: loc.added - loc.deleted,
                    duration_ms: u.session_duration_ms,
                    started_at: u.started_at,
                    ended_at: u.ended_at,
                    parent_turn_index: None,
                    parent_step_id: None,
                    is_killed: false,
                    prompt_preview: first_prompt,
                });
            }
        }
        "antigravity" => {
            let subs = tcer_core::readers::antigravity::subagent_dbs(&p);
            let killed = tcer_core::readers::antigravity::killed_subagent_cids();
            let role_names = tcer_core::readers::antigravity::subagent_names(&p);
            for (orig_idx, sf) in subs.into_iter().enumerate() {
                let u = tcer_core::readers::antigravity::aggregate_single(&sf);
                if u.total() == 0 && u.assistant_msgs == 0 {
                    continue;
                }
                let ord = entries.len() + 1;
                let (loc, _) = tcer_core::readers::antigravity::session_loc_full(&sf, None);
                let meta = tcer_core::readers::antigravity::read_session_meta(&sf);
                let stem = sf
                    .file_stem()
                    .and_then(|s| s.to_str())
                    .unwrap_or("agy-sub")
                    .to_string();
                let is_killed = killed.contains(&stem);
                let (_, first_prompt) =
                    extract_transcript_first_prompt_and_role("antigravity", &sf, Some(&stem));
                let agent_type = role_names.get(orig_idx).cloned();
                let short_stem: String = stem.chars().take(8).collect();
                let label = meta
                    .title
                    .or_else(|| agent_type.clone())
                    .or_else(|| first_prompt.clone())
                    .unwrap_or_else(|| format!("执行体 #{ord} ({short_stem})"));
                let tc_sum: i64 = u.tool_calls.values().sum();
                entries.push(SubagentEntryDto {
                    id: stem.clone(),
                    label: transcript::snippet(&label, 52),
                    agent_type,
                    source: "antigravity".to_string(),
                    path: sf.to_string_lossy().into_owned(),
                    session_id: Some(stem),
                    model: dominant_model_from_usage(&u),
                    turns: u.assistant_msgs,
                    tool_calls: tc_sum,
                    tool_errors: u.tool_errors,
                    total_tokens: u.total(),
                    cost_usd: metrics::cost_usd(&u, None),
                    net_loc: loc.added - loc.deleted,
                    duration_ms: u.session_duration_ms,
                    started_at: u.started_at,
                    ended_at: u.ended_at,
                    parent_turn_index: None,
                    parent_step_id: None,
                    is_killed,
                    prompt_preview: first_prompt,
                });
            }
        }
        "opencode" => {
            if let Some(ref sid) = session_id.filter(|s| !s.is_empty()) {
                let subs = tcer_core::readers::opencode::subagent_ids(&p, sid);
                for cid in subs {
                    let Some(u) = tcer_core::readers::opencode::aggregate_single(&p, &cid, true) else {
                        continue;
                    };
                    if u.total() == 0 && u.assistant_msgs == 0 {
                        continue;
                    }
                    let ord = entries.len() + 1;
                    let loc = tcer_core::readers::opencode::session_loc_full(&p, &cid);
                    let meta = tcer_core::readers::opencode::read_session_meta(&p, &cid);
                    let (_, first_prompt) =
                        extract_transcript_first_prompt_and_role("opencode", &p, Some(&cid));
                    let label = meta
                        .and_then(|m| m.title)
                        .or_else(|| first_prompt.clone())
                        .unwrap_or_else(|| format!("子会话 #{ord}"));
                    let tc_sum: i64 = u.tool_calls.values().sum();
                    entries.push(SubagentEntryDto {
                        id: cid.clone(),
                        label: transcript::snippet(&label, 52),
                        agent_type: None,
                        source: "opencode".to_string(),
                        path: p.to_string_lossy().into_owned(),
                        session_id: Some(cid),
                        model: dominant_model_from_usage(&u),
                        turns: u.assistant_msgs,
                        tool_calls: tc_sum,
                        tool_errors: u.tool_errors,
                        total_tokens: u.total(),
                        cost_usd: metrics::cost_usd(&u, None),
                        net_loc: loc.added - loc.deleted,
                        duration_ms: u.session_duration_ms,
                        started_at: u.started_at,
                        ended_at: u.ended_at,
                        parent_turn_index: None,
                        parent_step_id: None,
                        is_killed: false,
                        prompt_preview: first_prompt,
                    });
                }
            }
        }
        "t3" => {
            if let Some(ref tid) = session_id.filter(|s| !s.is_empty()) {
                let subs = tcer_core::readers::t3::subagent_ids(&p, tid);
                for cid in subs {
                    let Some(u) = tcer_core::readers::t3::direct_usage_cached(&p, &cid, true) else {
                        continue;
                    };
                    if u.total() == 0 && u.assistant_msgs == 0 {
                        continue;
                    }
                    let ord = entries.len() + 1;
                    let loc = tcer_core::readers::t3::session_loc_full(&p, &cid);
                    let meta = tcer_core::readers::t3::read_session_meta(&p, &cid);
                    let (_, first_prompt) =
                        extract_transcript_first_prompt_and_role("t3", &p, Some(&cid));
                    let label = meta
                        .and_then(|m| m.title)
                        .or_else(|| first_prompt.clone())
                        .unwrap_or_else(|| format!("委派子任务 #{ord}"));
                    let tc_sum: i64 = u.tool_calls.values().sum();
                    entries.push(SubagentEntryDto {
                        id: cid.clone(),
                        label: transcript::snippet(&label, 52),
                        agent_type: Some("委派线程".to_string()),
                        source: "t3".to_string(),
                        path: p.to_string_lossy().into_owned(),
                        session_id: Some(cid),
                        model: dominant_model_from_usage(&u),
                        turns: u.assistant_msgs,
                        tool_calls: tc_sum,
                        tool_errors: u.tool_errors,
                        total_tokens: u.total(),
                        cost_usd: metrics::cost_usd(&u, None),
                        net_loc: loc.added - loc.deleted,
                        duration_ms: u.session_duration_ms,
                        started_at: u.started_at,
                        ended_at: u.ended_at,
                        parent_turn_index: None,
                        parent_step_id: None,
                        is_killed: false,
                        prompt_preview: first_prompt,
                    });
                }
            }
        }
        _ => {}
    }

    entries.sort_by(|a, b| {
        a.started_at
            .unwrap_or(i64::MAX)
            .cmp(&b.started_at.unwrap_or(i64::MAX))
            .then_with(|| a.id.cmp(&b.id))
    });
    match_subagents_to_parent_calls(&mut entries, &parent_calls);
    entries
}

fn estimate_chars_tokens_cjk_aware(sample: &str, total_chars: usize) -> i64 {
    if total_chars == 0 {
        return 0;
    }
    let sample_chars = sample.chars().count();
    if sample_chars == 0 {
        return ((total_chars as f64) / 3.5).round() as i64;
    }
    let non_ascii = sample.chars().filter(|c| !c.is_ascii()).count();
    let cjk_ratio = (non_ascii as f64) / (sample_chars as f64);
    // ASCII code/logs average ~3.8 chars/tok; CJK natural prose averages ~1.5 chars/tok
    let chars_per_tok = 3.8 * (1.0 - cjk_ratio) + 1.5 * cjk_ratio;
    ((total_chars as f64) / chars_per_tok.max(1.2)).round() as i64
}

/// Deterministic single-session Context Bloat Anatomy: attributes fresh context expansion across
/// tool stdout/stderr payloads, full-file reads, code edit inputs, compactions, and prompts.
pub fn session_context_anatomy_inner(
    source: &str,
    path: &str,
    session_id: Option<String>,
) -> Result<ContextBloatAnatomyDto, String> {
    let p = PathBuf::from(path);
    let tr_arc = transcript::load_shared_body(source, &p, session_id.as_deref(), true, None)?;
    let tr = tr_arc.as_ref();
    let telems = transcript::compute_turn_telemetries(tr);
    let mut telem_by_turn: HashMap<usize, &TurnTelemetry> = HashMap::new();
    for tm in &telems {
        telem_by_turn.insert(tm.turn_index, tm);
    }

    let mut peak_context_tokens = 0i64;
    let mut peak_turn = 1usize;
    let mut total_fresh_input_tokens = 0i64;
    let mut cache_read_tokens = 0i64;
    let mut cache_write_tokens = 0i64;
    let mut compaction_count = 0usize;
    let mut compaction_rebuild_cost_usd = 0.0f64;

    for tm in &telems {
        let turn_ctx = tm.input_tokens + tm.cache_write_tokens + tm.cache_read_tokens;
        if turn_ctx > peak_context_tokens {
            peak_context_tokens = turn_ctx;
            peak_turn = tm.turn_index + 1;
        }
        total_fresh_input_tokens += tm.input_tokens + tm.cache_write_tokens;
        cache_read_tokens += tm.cache_read_tokens;
        cache_write_tokens += tm.cache_write_tokens;
        if tm.compaction_count > 0 {
            compaction_count += tm.compaction_count;
            compaction_rebuild_cost_usd += tm.cost_usd.unwrap_or(0.0);
        }
    }

    // 4 canonical payload buckets: tool_output, file_read, code_edit, prompt_chat
    let mut chars_tool_out = 0usize;
    let mut chars_file_read = 0usize;
    let mut chars_code_edit = 0usize;
    let mut chars_prompt = 0usize;

    struct RawCandidate {
        turn_index: usize,
        step_id: Option<String>,
        category: String,
        title: String,
        detail: String,
        payload_chars: usize,
        line_count: usize,
        est_tokens: i64,
        turn_cost_usd: f64,
        advice: String,
    }
    let mut candidates: Vec<RawCandidate> = Vec::new();

    fn inspect_tool_step(
        turn_idx: usize,
        ts_step: &transcript::ToolStep,
        turn_cost: f64,
        candidates: &mut Vec<RawCandidate>,
        chars_tool_out: &mut usize,
        chars_file_read: &mut usize,
        chars_code_edit: &mut usize,
    ) {
        let Some(ref call) = ts_step.call else {
            return;
        };
        let in_len = call.input_total_len.max(call.input_preview.chars().count());
        let (out_len, lines, out_preview) = ts_step
            .result
            .as_ref()
            .map(|r| {
                (
                    r.total_len.max(r.preview.chars().count()),
                    r.line_count,
                    r.preview.as_str(),
                )
            })
            .unwrap_or((0, 0, ""));
        let sample_str = if !out_preview.is_empty() {
            out_preview
        } else {
            call.input_preview.as_str()
        };
        let raw_lower = call.raw_name.to_ascii_lowercase();
        let is_read = call.kind == "read"
            || matches!(
                raw_lower.as_str(),
                "read" | "view_file" | "read_file" | "cat"
            );
        let is_edit = call.kind == "edit"
            || call.diff.is_some()
            || matches!(
                raw_lower.as_str(),
                "edit"
                    | "write"
                    | "multiedit"
                    | "apply_patch"
                    | "replace_file_content"
                    | "write_to_file"
            );
        let is_search = call.kind == "search"
            || matches!(
                raw_lower.as_str(),
                "grep" | "glob" | "find_by_name" | "grep_search" | "web_search"
            );

        if is_read {
            let tot = out_len + in_len;
            *chars_file_read += tot;
            let est = estimate_chars_tokens_cjk_aware(sample_str, tot);
            if est >= 180 {
                candidates.push(RawCandidate {
                    turn_index: turn_idx,
                    step_id: Some(ts_step.id.clone()),
                    category: "文件读取载荷".to_string(),
                    title: call.title.clone(),
                    detail: call.detail.clone().unwrap_or_else(|| call.raw_name.clone()),
                    payload_chars: tot,
                    line_count: lines,
                    est_tokens: est,
                    turn_cost_usd: turn_cost,
                    advice: "建议按行区间切片读取（StartLine/EndLine）或先用 Grep 定位目标符号，避免整文件塞入上下文。".to_string(),
                });
            }
        } else if is_edit {
            let tot = in_len + out_len;
            *chars_code_edit += tot;
            let est = estimate_chars_tokens_cjk_aware(sample_str, tot);
            if est >= 220 {
                candidates.push(RawCandidate {
                    turn_index: turn_idx,
                    step_id: Some(ts_step.id.clone()),
                    category: "代码编辑载荷".to_string(),
                    title: call.title.clone(),
                    detail: call.detail.clone().unwrap_or_else(|| call.raw_name.clone()),
                    payload_chars: tot,
                    line_count: lines,
                    est_tokens: est,
                    turn_cost_usd: turn_cost,
                    advice: "优先使用局部差异替换（Edit）而非整文件覆写（Write），降低单轮上下文与输出体积。".to_string(),
                });
            }
        } else {
            let tot = out_len + in_len;
            *chars_tool_out += tot;
            let est = estimate_chars_tokens_cjk_aware(sample_str, tot);
            if est >= 160 {
                let (cat, adv) = if is_search {
                    (
                        "搜索结果载荷".to_string(),
                        "搜索匹配面过宽会一次性涌入大量命中行，建议限定子目录或文件后缀。".to_string(),
                    )
                } else {
                    (
                        "命令输出载荷".to_string(),
                        "终端命令标准输出较长，建议加 --quiet / head / tail 或只筛选报错上下文。".to_string(),
                    )
                };
                candidates.push(RawCandidate {
                    turn_index: turn_idx,
                    step_id: Some(ts_step.id.clone()),
                    category: cat,
                    title: call.title.clone(),
                    detail: call.detail.clone().unwrap_or_else(|| call.raw_name.clone()),
                    payload_chars: tot,
                    line_count: lines,
                    est_tokens: est,
                    turn_cost_usd: turn_cost,
                    advice: adv,
                });
            }
        }
    }

    for turn in &tr.turns {
        let tm = telem_by_turn.get(&turn.index).copied();
        let turn_cost = tm.and_then(|t| t.cost_usd).unwrap_or(0.0);
        let disp_turn = turn.index + 1;

        if let Some(ref q) = turn.question {
            let q_chars = q.text.chars().count();
            chars_prompt += q_chars;
            let est = estimate_chars_tokens_cjk_aware(&q.text, q_chars);
            if est >= 350 {
                candidates.push(RawCandidate {
                    turn_index: disp_turn,
                    step_id: None,
                    category: "长提示词注入".to_string(),
                    title: format!("用户提问 U{disp_turn}"),
                    detail: transcript::snippet(q.text.trim(), 64),
                    payload_chars: q_chars,
                    line_count: q.text.lines().count(),
                    est_tokens: est,
                    turn_cost_usd: turn_cost,
                    advice: "单条提问夹带了大段日志或全文粘贴，建议改为给出文件路径让工具按需读取。".to_string(),
                });
            }
        }
        if let Some(ref f) = turn.final_reply {
            chars_prompt += f.text.chars().count();
        }
        for &mi in &turn.injected {
            if let Some(msg) = tr.messages.get(mi) {
                chars_prompt += transcript::message_text(msg).chars().count();
            }
        }

        if let Some(t_info) = tm {
            if t_info.compaction_count > 0 && t_info.cache_write_tokens > 1_000 {
                candidates.push(RawCandidate {
                    turn_index: disp_turn,
                    step_id: None,
                    category: "上下文压缩重建".to_string(),
                    title: format!("回合 U{disp_turn} 触发上下文压缩与缓存重铸"),
                    detail: format!("重铸缓存写 {} tok", t_info.cache_write_tokens),
                    payload_chars: (t_info.cache_write_tokens as usize).saturating_mul(3),
                    line_count: 0,
                    est_tokens: t_info.cache_write_tokens,
                    turn_cost_usd: turn_cost,
                    advice: "长会话触发自动压缩会导致前缀缓存失效重铸；阶段性目标完成后建议新开独立会话。".to_string(),
                });
            }
        }

        for step in &turn.steps {
            match step {
                transcript::Step::Tool(ts_step) => {
                    inspect_tool_step(
                        disp_turn,
                        ts_step,
                        turn_cost,
                        &mut candidates,
                        &mut chars_tool_out,
                        &mut chars_file_read,
                        &mut chars_code_edit,
                    );
                }
                transcript::Step::Merged(ms) => {
                    for ch in &ms.children {
                        inspect_tool_step(
                            disp_turn,
                            ch,
                            turn_cost,
                            &mut candidates,
                            &mut chars_tool_out,
                            &mut chars_file_read,
                            &mut chars_code_edit,
                        );
                    }
                }
                transcript::Step::Note(ns) => {
                    chars_prompt += ns.text.chars().count();
                }
                _ => {}
            }
        }
    }

    let total_chars = (chars_tool_out + chars_file_read + chars_code_edit + chars_prompt).max(1);
    let raw_buckets = [
        ("tool_output", "命令与搜索输出", "#f59e0b", chars_tool_out),
        ("file_read", "文件读取内容", "#3b82f6", chars_file_read),
        ("code_edit", "代码写入与参数", "#10b981", chars_code_edit),
        ("prompt_chat", "对话与指令文本", "#38bdf8", chars_prompt),
    ];
    let calib_pool = if total_fresh_input_tokens > 0 {
        total_fresh_input_tokens as f64
    } else {
        (total_chars as f64) / 3.2
    };
    let categories: Vec<ContextCategoryShareDto> = raw_buckets
        .iter()
        .map(|(k, lbl, col, ch)| {
            let share = (*ch as f64 / total_chars as f64) * 100.0;
            let est = ((share / 100.0) * calib_pool).round() as i64;
            ContextCategoryShareDto {
                key: (*k).to_string(),
                label: (*lbl).to_string(),
                color: (*col).to_string(),
                payload_chars: *ch,
                est_tokens: est,
                share_pct: share,
            }
        })
        .collect();

    candidates.sort_by(|a, b| b.est_tokens.cmp(&a.est_tokens));
    candidates.truncate(8);
    let denom_tok = candidates
        .iter()
        .map(|c| c.est_tokens)
        .sum::<i64>()
        .max(total_fresh_input_tokens)
        .max(1) as f64;

    let culprits: Vec<ContextCulpritDto> = candidates
        .into_iter()
        .map(|c| ContextCulpritDto {
            turn_index: c.turn_index,
            step_id: c.step_id,
            category: c.category,
            title: c.title,
            detail: c.detail,
            payload_chars: c.payload_chars,
            line_count: c.line_count,
            impact_tokens: c.est_tokens,
            share_pct: ((c.est_tokens as f64 / denom_tok) * 100.0).min(99.9),
            turn_cost_usd: c.turn_cost_usd,
            advice: c.advice,
        })
        .collect();

    Ok(ContextBloatAnatomyDto {
        peak_context_tokens,
        peak_turn,
        total_fresh_input_tokens,
        cache_read_tokens,
        cache_write_tokens,
        compaction_count,
        compaction_rebuild_cost_usd,
        categories,
        culprits,
    })
}

const GLOBAL_INDEX_TTL: Duration = Duration::from_secs(20);

fn build_or_get_global_search_index(state: &DesktopState) -> Arc<GlobalSearchIndex> {
    // Fast O(1) memory TTL check BEFORE scanning 7 sources on disk/SQLite on every keystroke
    if let Ok(guard) = state.cached_global_index.lock() {
        if let Some((_, built_at, ref idx_arc)) = *guard {
            if Instant::now().duration_since(built_at) < GLOBAL_INDEX_TTL {
                return idx_arc.clone();
            }
        }
    }

    // Singleflight lock so rapid keystrokes never spawn parallel full-machine scans
    let _singleflight = state
        .global_index_build_lock
        .lock()
        .unwrap_or_else(|e| e.into_inner());

    if let Ok(guard) = state.cached_global_index.lock() {
        if let Some((_, built_at, ref idx_arc)) = *guard {
            if Instant::now().duration_since(built_at) < GLOBAL_INDEX_TTL {
                return idx_arc.clone();
            }
        }
    }

    let all_entries: Vec<ProjectEntryDto> = list_projects_inner("all")
        .into_iter()
        .filter(|e| e.has_sessions)
        .collect();

    let mut fp: u64 = 0xcbf29ce484222325;
    for e in &all_entries {
        for b in e.project_ref.source.as_bytes() {
            fp = (fp ^ (*b as u64)).wrapping_mul(0x100000001b3);
        }
        for b in e.project_ref.key.as_bytes() {
            fp = (fp ^ (*b as u64)).wrapping_mul(0x100000001b3);
        }
        for b in e.latest_activity_ms.unwrap_or(0).to_le_bytes() {
            fp = (fp ^ (b as u64)).wrapping_mul(0x100000001b3);
        }
        for b in (e.approx_sessions as u64).to_le_bytes() {
            fp = (fp ^ (b as u64)).wrapping_mul(0x100000001b3);
        }
    }

    if let Ok(mut guard) = state.cached_global_index.lock() {
        if let Some((cached_fp, ref mut built_at, ref idx_arc)) = *guard {
            if cached_fp == fp {
                *built_at = Instant::now();
                return idx_arc.clone();
            }
        }
    }

    // Group entries into workspaces by (plane, workspace_key)
    let mut ws_groups: BTreeMap<(u8, String), Vec<ProjectEntryDto>> = BTreeMap::new();
    for e in &all_entries {
        let plane_ord = match e.plane {
            SourcePlane::NativeHarness => 0u8,
            SourcePlane::OrchestrationFlow => 1u8,
        };
        let wk = if e.workspace_key.is_empty() {
            format!("{}:{}", e.project_ref.source, e.project_ref.key)
        } else {
            e.workspace_key.clone()
        };
        ws_groups.entry((plane_ord, wk)).or_default().push(e.clone());
    }

    let mut workspaces: Vec<GlobalWorkspaceHitDto> = Vec::with_capacity(ws_groups.len());
    for ((_, wk), mut group) in ws_groups {
        group.sort_by_key(|e| std::cmp::Reverse(e.latest_activity_ms.unwrap_or(0)));
        let primary = group[0].clone();
        let mut sources = Vec::new();
        let mut icons = Vec::new();
        let mut member_refs = Vec::new();
        let mut session_sum = 0usize;
        let mut latest_ms: Option<i64> = None;
        let mut cwd: Option<String> = None;
        for g in group {
            if !sources.contains(&g.project_ref.source) {
                sources.push(g.project_ref.source.clone());
            }
            if !icons.contains(&g.icon_key) {
                icons.push(g.icon_key.clone());
            }
            if cwd.is_none() {
                cwd = g.project_ref.cwd.clone();
            }
            session_sum += g.approx_sessions;
            if let Some(ms) = g.latest_activity_ms {
                latest_ms = Some(latest_ms.map_or(ms, |cur| cur.max(ms)));
            }
            member_refs.push(g.project_ref);
        }
        let disp = if !primary.workspace_display.is_empty() {
            primary.workspace_display.clone()
        } else {
            primary.project_ref.display_name.clone()
        };
        workspaces.push(GlobalWorkspaceHitDto {
            workspace_key: wk,
            display_name: disp,
            cwd,
            plane: primary.plane,
            primary_ref: primary.project_ref,
            member_refs,
            sources,
            icon_keys: icons,
            session_count: session_sum,
            latest_activity_ms: latest_ms,
        });
    }
    workspaces.sort_by_key(|w| std::cmp::Reverse(w.latest_activity_ms.unwrap_or(0)));

    // Reduce each project to index entries on its worker. Do not keep the
    // full report trees for every project alive until the last scan finishes.
    use rayon::prelude::*;
    let batches: Vec<_> = all_entries.into_par_iter().filter_map(index_project).collect();
    let mut sessions = Vec::new();
    let mut files = Vec::new();
    for (mut session_rows, mut file_rows) in batches {
        sessions.append(&mut session_rows);
        files.append(&mut file_rows);
    }
    sessions.sort_by_key(|s| std::cmp::Reverse(s.base.ended_at.unwrap_or(0)));

    let built = Arc::new(GlobalSearchIndex {
        workspaces,
        sessions,
        files,
    });
    if let Ok(mut guard) = state.cached_global_index.lock() {
        *guard = Some((fp, Instant::now(), built.clone()));
    }
    built
}

fn index_project(entry: ProjectEntryDto) -> Option<(Vec<IndexedSessionEntry>, Vec<GlobalFileHitDto>)> {
    let hidden = hidden_store::hidden_keys(&entry.project_ref.source);
    let reports = analyze::reports_for_search(&entry.project_ref, &hidden).ok()?;
    let mut sessions = Vec::with_capacity(reports.len());
    let mut files: Vec<GlobalFileHitDto> = Vec::new();
    let ws_name = if !entry.workspace_display.is_empty() {
        entry
            .workspace_display
            .rsplit(['/', '\\'])
            .next()
            .unwrap_or(&entry.workspace_display)
            .to_string()
    } else {
        entry.project_ref.display_name.clone()
    };
    let project_ref = Arc::new(entry.project_ref);
    for rep in reports {
        let title = rep
            .meta
            .title
            .clone()
            .filter(|t| !t.trim().is_empty())
            .or_else(|| rep.meta.session_id.clone())
            .unwrap_or_else(|| "未命名会话".to_string());
        let model = dominant_model_from_usage(&rep.usage);
        let path_str = rep.meta.path.to_string_lossy().into_owned();
        let prompts: Vec<String> = rep
            .usage
            .user_message_texts
            .iter()
            .take(6)
            .map(|p| transcript::snippet(p.trim(), 140))
            .filter(|p| !p.is_empty())
            .collect();

        let base = GlobalSessionHitDto {
            source: project_ref.source.clone(),
            icon_key: entry.icon_key.clone(),
            plane: entry.plane,
            workspace_name: ws_name.clone(),
            project_ref: Arc::clone(&project_ref),
            session_id: rep.meta.session_id.clone(),
            path: path_str.clone(),
            title: title.clone(),
            model: model.clone(),
            cost_usd: rep.cost,
            net_loc: rep.net_loc.unwrap_or(0),
            total_tokens: rep.usage.total(),
            display_values: ["cost", "total_tokens", "net_loc"]
                .into_iter()
                .map(|key| (key.to_string(), metric_defs::display(&rep, key)))
                .collect(),
            metering_badge: compute_metering_badge(&rep),
            ended_at: rep.usage.ended_at.or(rep.usage.started_at),
            match_kind: "标题".to_string(),
            match_snippet: None,
        };

        sessions.push(IndexedSessionEntry {
            title_lower: title.to_lowercase(),
            id_lower: rep
                .meta
                .session_id
                .as_deref()
                .unwrap_or("")
                .to_lowercase(),
            ws_lower: ws_name.to_lowercase(),
            model_lower: model.as_deref().unwrap_or("").to_lowercase(),
            prompts,
            base,
        });

        // Collect unique file paths touched in this session (first turn wins).
        // Clamp folded subagent rebased user turns into parent session `1..=max_parent_user_turn`.
        let max_parent_user_turn = (rep.usage.user_msgs.max(1)) as usize;
        let expanded_user_turns: Option<Vec<usize>> = {
            let sum_calls: usize = rep
                .usage
                .turn_stats
                .iter()
                .map(|ts| ts.tool_calls.max(0) as usize)
                .sum();
            if sum_calls == rep.usage.tool_ops.len() && sum_calls > 0 {
                let mut v = Vec::with_capacity(sum_calls);
                for ts in &rep.usage.turn_stats {
                    let ut = (ts.user_turn.unwrap_or(1).max(1) as usize).min(max_parent_user_turn);
                    for _ in 0..(ts.tool_calls.max(0) as usize) {
                        v.push(ut);
                    }
                }
                Some(v)
            } else {
                None
            }
        };
        let is_edit_op = |tool_name: &str| -> bool {
            matches!(
                tool_name.to_ascii_lowercase().as_str(),
                "write"
                    | "edit"
                    | "multiedit"
                    | "notebookedit"
                    | "patch"
                    | "apply_patch"
                    | "write_to_file"
                    | "replace_file_content"
                    | "multi_replace_file_content"
            )
        };
        let mut file_slots: HashMap<String, (usize, bool)> = HashMap::new();
        for (op_idx, op) in rep.usage.tool_ops.iter().enumerate() {
            let fp = op.path.trim();
            if fp.is_empty() {
                continue;
            }
            let raw_ut = expanded_user_turns
                .as_ref()
                .and_then(|v| v.get(op_idx).copied())
                .or_else(|| {
                    rep.usage
                        .turn_stats
                        .iter()
                        .find(|ts| ts.turn == op.turn)
                        .or_else(|| rep.usage.turn_stats.get(op.turn.max(0) as usize))
                        .and_then(|ts| ts.user_turn)
                        .map(|u| u.max(1) as usize)
                })
                .unwrap_or(1);
            let is_parent_op = raw_ut <= max_parent_user_turn;
            let user_turn = raw_ut.clamp(1, max_parent_user_turn);
            let op_edits = is_edit_op(&op.tool);

            if let Some(&(slot_idx, prev_edited)) = file_slots.get(fp) {
                if !prev_edited && op_edits && is_parent_op {
                    if let Some(existing) = files.get_mut(slot_idx) {
                        existing.turn_index = user_turn;
                        existing.tool = op.tool.clone();
                    }
                    file_slots.insert(fp.to_string(), (slot_idx, true));
                }
                continue;
            }
            if file_slots.len() >= 24 {
                continue;
            }
            let slot_idx = files.len();
            file_slots.insert(fp.to_string(), (slot_idx, op_edits && is_parent_op));
            files.push(GlobalFileHitDto {
                file_path: fp.to_string(),
                turn_index: user_turn,
                tool: op.tool.clone(),
                source: project_ref.source.clone(),
                icon_key: entry.icon_key.clone(),
                plane: entry.plane,
                workspace_name: ws_name.clone(),
                project_ref: Arc::clone(&project_ref),
                session_id: rep.meta.session_id.clone(),
                session_path: path_str.clone(),
                session_title: title.clone(),
                cost_usd: rep.cost,
            });
        }
    }
    Some((sessions, files))
}

/// Raycast-grade cross-workspace instant search across all 7 sources (workspaces, sessions/prompts, touched files).
pub fn global_search_inner(
    state: &DesktopState,
    query: &str,
    limit: usize,
) -> GlobalSearchResultsDto {
    let q_trim = query.trim();
    let cap = limit.clamp(4, 40);
    let idx = build_or_get_global_search_index(state);

    if q_trim.is_empty() {
        return GlobalSearchResultsDto {
            workspaces: idx.workspaces.iter().take(6).cloned().collect(),
            sessions: idx
                .sessions
                .iter()
                .take(8)
                .map(|s| s.base.clone())
                .collect(),
            files: Vec::new(),
        };
    }

    let terms: Vec<String> = q_trim
        .split_whitespace()
        .map(|t| t.to_lowercase())
        .filter(|t| !t.is_empty())
        .collect();

    let mut ws_hits: Vec<(i32, GlobalWorkspaceHitDto)> = Vec::new();
    for ws in &idx.workspaces {
        let name_l = ws.display_name.to_lowercase();
        let cwd_l = ws.cwd.as_deref().unwrap_or("").to_lowercase();
        let src_l = ws.sources.join(" ").to_lowercase();
        if terms
            .iter()
            .all(|t| name_l.contains(t) || cwd_l.contains(t) || src_l.contains(t))
        {
            let score = if name_l == q_trim.to_lowercase() {
                100
            } else if name_l.starts_with(&terms[0]) {
                80
            } else if name_l.contains(&terms[0]) {
                60
            } else {
                30
            };
            ws_hits.push((score, ws.clone()));
        }
    }
    ws_hits.sort_by(|a, b| {
        b.0.cmp(&a.0).then_with(|| {
            b.1.latest_activity_ms
                .unwrap_or(0)
                .cmp(&a.1.latest_activity_ms.unwrap_or(0))
        })
    });

    let mut sess_hits = Vec::new();
    for s in &idx.sessions {
        let mut matched_prompt = None;
        let all_match = terms.iter().all(|t| {
            if s.title_lower.contains(t)
                || s.ws_lower.contains(t)
                || s.model_lower.contains(t)
                || s.id_lower.contains(t)
                || s.base.source.to_lowercase().contains(t)
            {
                return true;
            }
            if let Some(p) = s.prompts.iter().find(|p| p.to_lowercase().contains(t)) {
                if matched_prompt.is_none() {
                    matched_prompt = Some(p);
                }
                return true;
            }
            false
        });
        if !all_match {
            continue;
        }
        let (score, kind, snippet) = if terms.iter().all(|t| s.title_lower.contains(t)) {
            (90, "标题", None)
        } else if let Some(snip) = matched_prompt {
            (75, "提问", Some(snip))
        } else if terms.iter().any(|t| !s.id_lower.is_empty() && s.id_lower.contains(t)) {
            (70, "会话 ID", None)
        } else {
            (50, "模型 / 工作区", None)
        };
        sess_hits.push((score, &s.base, kind, snippet));
    }
    // Index order is already newest first. Stable sorting preserves ties.
    sess_hits.sort_by_key(|hit| std::cmp::Reverse(hit.0));
    let sessions = sess_hits.into_iter().take(cap).map(|(_, base, kind, snippet)| {
        let mut hit = base.clone();
        hit.match_kind = kind.into();
        hit.match_snippet = snippet.cloned();
        hit
    }).collect();

    let mut file_hits = Vec::new();
    for f in &idx.files {
        let fp_l = f.file_path.to_lowercase();
        let base_name = fp_l.rsplit(['/', '\\']).next().unwrap_or(&fp_l);
        let ws_l = f.workspace_name.to_lowercase();
        if terms.iter().all(|t| fp_l.contains(t) || ws_l.contains(t))
            && terms.iter().any(|t| fp_l.contains(t))
        {
            let score = if base_name == terms[0] {
                95
            } else if base_name.contains(&terms[0]) {
                80
            } else {
                55
            };
            file_hits.push((score, f));
        }
    }
    file_hits.sort_by(|a, b| b.0.cmp(&a.0));

    GlobalSearchResultsDto {
        workspaces: ws_hits.into_iter().take(6).map(|(_, w)| w).collect(),
        sessions,
        files: file_hits.into_iter().take(8).map(|(_, f)| f.clone()).collect(),
    }
}

pub fn update_transcript_view_inner(
    state: &DesktopState,
    view: &str,
    expand_all: bool,
    turn_overrides: HashMap<String, bool>,
    step_overrides: HashMap<String, bool>,
    query: Option<String>,
    show_injected: bool,
) -> Result<TranscriptSliceDto, String> {
    let tr = {
        let guard = state
            .loaded_transcript
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        guard
            .clone()
            .ok_or_else(|| "当前没有已加载的会话转录".to_string())?
    };
    let search_hits = query
        .as_deref()
        .map(str::trim)
        .filter(|q| !q.is_empty())
        .and_then(|q| transcript::find_search_hits(&tr.turns, q));
    let rows = transcript::flatten_rows(
        &tr.turns,
        view,
        expand_all,
        if turn_overrides.is_empty() {
            None
        } else {
            Some(&turn_overrides)
        },
        if step_overrides.is_empty() {
            None
        } else {
            Some(&step_overrides)
        },
        search_hits.as_ref(),
        show_injected,
    );
    Ok(TranscriptSliceDto { rows, search_hits })
}

pub fn export_report_inner(
    state: &DesktopState,
    kind: &str,   // "project" | "session" | "overview"
    format: &str, // "html" | "csv" | "json" | "md"
    session_index: Option<usize>,
    overview_rows: Option<Vec<OverviewRow>>,
    target_path: Option<String>,
) -> Result<ExportResultDto, String> {
    let (filename, mime_type, content) = if kind == "overview" {
        let rows = overview_rows.unwrap_or_default();
        let html = html_report::render_overview_html(&rows);
        (
            "tcer-projects-overview.html".to_string(),
            "text/html; charset=utf-8".to_string(),
            html,
        )
    } else {
        let snapshot = active_snapshot(state)
            .ok_or_else(|| "请先选择并分析一个项目后再导出".to_string())?;
        let raw_proj = snapshot_name(&snapshot);
        let analysis_source = &snapshot.source;
        let reports = &snapshot.reports;
        let aggregate = &snapshot.aggregate;
        let n_sessions = snapshot.n_sessions;
        let n_subagents = snapshot.n_subagents;
        let proj_base = Path::new(raw_proj)
            .file_name()
            .and_then(|n| n.to_str())
            .filter(|s| !s.is_empty())
            .unwrap_or(raw_proj);
        let mut distinct_srcs: Vec<&'static str> = Vec::new();
        for r in reports {
            let lbl = source_display_label(&r.meta.source);
            if !distinct_srcs.contains(&lbl) {
                distinct_srcs.push(lbl);
            }
        }
        let proj_src_lbl: String = if distinct_srcs.len() <= 1 {
            source_display_label(analysis_source).to_string()
        } else if distinct_srcs.len() <= 3 {
            distinct_srcs.join(" / ")
        } else {
            format!(
                "{} / {} 等 {} 源",
                distinct_srcs[0],
                distinct_srcs[1],
                distinct_srcs.len()
            )
        };

        match (kind, format) {
            ("session", "html") => {
                let idx = session_index.unwrap_or(0);
                let rep = reports
                    .get(idx)
                    .ok_or_else(|| format!("未找到会话 #{idx}"))?;
                let fname = transcript::export_filename(
                    rep.meta.title.as_deref(),
                    rep.meta.session_id.as_deref().unwrap_or("session"),
                    "html",
                );
                let sess_src = source_display_label(&rep.meta.source);
                (
                    fname,
                    "text/html; charset=utf-8".to_string(),
                    html_report::render_session_html(rep, proj_base, sess_src),
                )
            }
            ("session", "json") => {
                let idx = session_index.unwrap_or(0);
                let rep = reports
                    .get(idx)
                    .ok_or_else(|| format!("未找到会话 #{idx}"))?;
                let fname = transcript::export_filename(
                    rep.meta.title.as_deref(),
                    rep.meta.session_id.as_deref().unwrap_or("session"),
                    "json",
                );
                (
                    fname,
                    "application/json; charset=utf-8".to_string(),
                    export::session_to_json(rep),
                )
            }
            (_, "html") => (
                format!("tcer-{proj_base}.html"),
                "text/html; charset=utf-8".to_string(),
                html_report::render_project_html(
                    reports,
                    aggregate,
                    proj_base,
                    &proj_src_lbl,
                    Some(n_sessions),
                    n_subagents,
                    None,
                ),
            ),
            (_, "csv") => (
                format!("tcer-{proj_base}.csv"),
                "text/csv; charset=utf-8".to_string(),
                export::to_csv(reports),
            ),
            (_, "json") => (
                format!("tcer-{proj_base}.json"),
                "application/json; charset=utf-8".to_string(),
                export::to_json(reports, aggregate, n_sessions),
            ),
            (_, "md") => (
                format!("tcer-{proj_base}.md"),
                "text/markdown; charset=utf-8".to_string(),
                export::to_markdown(reports, aggregate, n_sessions, proj_base),
            ),
            _ => return Err(format!("不支持的导出格式：{kind}/{format}")),
        }
    };

    let mut saved_path = None;
    if let Some(tp) = target_path.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
        fs::write(tp, content.as_bytes()).map_err(|e| format!("写入文件失败：{e}"))?;
        saved_path = Some(tp.to_string());
    }

    Ok(ExportResultDto {
        filename,
        mime_type,
        content,
        saved_path,
    })
}

pub fn preview_delete_inner(
    project_ref: Option<ProjectRef>,
    identities: Vec<SessionIdentity>,
    whole_project: bool,
) -> DeletePreviewDto {
    let target_idents = if whole_project {
        if !identities.is_empty() {
            identities
        } else if let Some(ref r) = project_ref {
            delete::session_identities(r)
        } else {
            Vec::new()
        }
    } else {
        identities
    };

    let proj_opt = if whole_project {
        project_ref.as_ref()
    } else {
        None
    };
    let modes = delete::effective_modes(&target_idents, proj_opt);
    let project_commands = if whole_project {
        if let Some(ref r) = project_ref {
            delete::project_official_commands(r, &target_idents)
        } else {
            Vec::new()
        }
    } else {
        Vec::new()
    };

    let mut mode_counts: BTreeMap<String, usize> = BTreeMap::new();
    let mut items = Vec::with_capacity(target_idents.len());
    for (ident, eff_mode) in target_idents.into_iter().zip(modes.into_iter()) {
        *mode_counts.entry(eff_mode.clone()).or_insert(0) += 1;
        let official_command = delete::official_command(&ident);
        let unavailable_reason = delete::official_unavailable_reason(&ident);
        let unsupported_reason = if eff_mode == delete::UNSUPPORTED {
            delete::unsupported_reason(&ident)
        } else {
            String::new()
        };
        items.push(DeletePreviewItemDto {
            identity: ident,
            effective_mode: eff_mode,
            official_command,
            unavailable_reason,
            unsupported_reason,
        });
    }

    DeletePreviewDto {
        whole_project,
        items,
        project_commands,
        mode_counts,
    }
}

pub fn execute_delete_inner(
    project_ref: Option<ProjectRef>,
    identities: Vec<SessionIdentity>,
    whole_project: bool,
) -> Result<DeleteOutcomeDto, String> {
    let (results, errors) = if whole_project {
        let r = project_ref.ok_or_else(|| "项目级删除缺少 ProjectRef".to_string())?;
        let opt = if identities.is_empty() {
            None
        } else {
            Some(identities.as_slice())
        };
        delete::delete_project_sessions(&r, opt)
    } else {
        delete::delete_sessions(&identities)
    };
    Ok(DeleteOutcomeDto {
        results,
        errors,
        hidden_entries: hidden_store::all_entries(),
    })
}

fn outbound_prompt_sha256(system_prompt: &str, user_payload: &str) -> String {
    sha256_hex_bytes(format!("{system_prompt}\n---\n{user_payload}").as_bytes())
}

pub fn prepare_llm_request_inner(
    state: &DesktopState,
    task: &str,
    session_index: Option<usize>,
    scopes_override: Option<Vec<String>>,
    dialog_detail_override: Option<String>,
    _input_text: Option<String>,
) -> Result<PreparedOutboundRequestDto, String> {
    let cfg = prefs::llm::load();
    let scopes = scopes_override.unwrap_or_else(|| cfg.scopes.clone());
    let scope_summary = prefs::llm::scopes_summary(&scopes);
    let detail = prefs::llm::normalize_dialog_detail(
        dialog_detail_override
            .as_deref()
            .or(Some(&cfg.dialog_detail)),
    );
    let mut warnings = Vec::new();

    match task {
        "convergence" | "dynamics" => {
            let (report, _) = resolve_active_report(state, session_index)?;
            let derived = llm_prompts::build_llm_derived(&report);
            let dialogue = if prefs::llm::has_scope("dialog", Some(&scopes))
                || prefs::llm::has_scope("tools", Some(&scopes))
            {
                build_dialogue_lines_for_report(&report)
            } else {
                Vec::new()
            };
            let dlg_ref = if dialogue.is_empty() {
                None
            } else {
                Some(dialogue.as_slice())
            };
            let (system_prompt, user_payload) = if task == "dynamics" {
                llm_prompts::dynamics_prompt(
                    &report,
                    &derived,
                    Some(&scopes),
                    dlg_ref,
                    Some(&report.usage.user_message_texts),
                    &detail,
                )
            } else {
                llm_prompts::convergence_prompt(
                    &report,
                    &derived,
                    Some(&scopes),
                    dlg_ref,
                    Some(&report.usage.user_message_texts),
                    &detail,
                )
            };
            let endpoint_url = llm_client::chat_url(&cfg.base_url)
                .unwrap_or_else(|_| "（未配置 LLM base_url）".to_string());
            if cfg.base_url.trim().is_empty() || cfg.model.trim().is_empty() {
                warnings.push("尚未完成 LLM 服务地址或模型名称配置，请先在「设置 → 模型接口」中保存。".to_string());
            }
            let estimated_tokens =
                llm_prompts::estimate_tokens(&system_prompt) + llm_prompts::estimate_tokens(&user_payload);
            let payload_sha256 = outbound_prompt_sha256(&system_prompt, &user_payload);
            Ok(PreparedOutboundRequestDto {
                task: task.to_string(),
                engine: "llm".to_string(),
                endpoint_url,
                model: cfg.model.clone(),
                scopes,
                scope_summary,
                dialog_detail: detail,
                estimated_tokens,
                system_prompt,
                user_payload,
                payload_sha256,
                warnings,
            })
        }
        "jev_cascade" => {
            let (report, _) = resolve_active_report(state, session_index)?;
            let derived = llm_prompts::build_llm_derived(&report);
            let dialogue = if prefs::llm::has_scope("dialog", Some(&scopes)) {
                build_dialogue_lines_for_report(&report)
            } else {
                Vec::new()
            };
            let dlg_ref = if dialogue.is_empty() {
                None
            } else {
                Some(dialogue.as_slice())
            };
            let singularities = llm_prompts::detect_phase_singularities(&report, &derived, 16);
            let (s1_state, s1_questions) = llm_prompts::build_jev_pass1_topology_payload(
                &report,
                &derived,
                dlg_ref,
                Some(&singularities),
            );
            let (s2_state, s2_questions) = llm_prompts::build_jev_pass2_autopsy_payload(
                &report,
                &derived,
                &json!({}),
                dlg_ref,
                Some(&singularities),
            );
            let endpoint_url = typesafe_client::evaluate_url(&cfg.typesafe_base_url);
            if cfg.typesafe_key.trim().is_empty() {
                warnings.push("尚未配置 TypeSafe API Key，无法执行 Jev 双阶段校验。".to_string());
            }
            let system_prompt =
                "TypeSafe System One (/v1/systemone) 两阶段概率评估（阶段一状态评估 + 阶段二奇点窗口复核）"
                    .to_string();
            let payload_json = serde_json::to_string_pretty(&json!({
                "pass1_state": s1_state,
                "pass1_questions": s1_questions,
                "pass2_candidate_state": s2_state,
                "pass2_candidate_questions": s2_questions,
                "DetectedSingularities": singularities.len(),
            }))
            .unwrap_or_default();
            let estimated_tokens = llm_prompts::estimate_tokens(&payload_json);
            let payload_sha256 = outbound_prompt_sha256(&system_prompt, &payload_json);
            Ok(PreparedOutboundRequestDto {
                task: task.to_string(),
                engine: "typesafe".to_string(),
                endpoint_url,
                model: cfg.typesafe_model.clone(),
                scopes,
                scope_summary,
                dialog_detail: detail,
                estimated_tokens,
                system_prompt,
                user_payload: payload_json,
                payload_sha256,
                warnings,
            })
        }
        "weekly" => {
            let (snap_gen, agg) = {
                let guard = state
                    .cached_weekly
                    .lock()
                    .unwrap_or_else(|e| e.into_inner());
                let g = state.weekly_gen.load(Ordering::SeqCst);
                let a = guard
                    .as_ref()
                    .cloned()
                    .ok_or_else(|| "请先生成离线周报数据，再发起 AI 周报总结".to_string())?;
                (g, a)
            };
            let need_transcript = scopes
                .iter()
                .any(|s| s == "dialog" || s == "tools" || s == "full");
            let digests = if need_transcript {
                let fast = {
                    let guard = state
                        .cached_weekly_digests
                        .lock()
                        .unwrap_or_else(|e| e.into_inner());
                    guard
                        .as_ref()
                        .filter(|(g, _)| *g == snap_gen)
                        .map(|(_, d)| Arc::clone(d))
                };
                match fast {
                    Some(d) => Some(d),
                    None => {
                        let _build_guard = state
                            .weekly_digest_build_lock
                            .lock()
                            .unwrap_or_else(|e| e.into_inner());
                        let recheck = {
                            let guard = state
                                .cached_weekly_digests
                                .lock()
                                .unwrap_or_else(|e| e.into_inner());
                            guard
                                .as_ref()
                                .filter(|(g, _)| *g == snap_gen)
                                .map(|(_, d)| Arc::clone(d))
                        };
                        match recheck {
                            Some(d) => Some(d),
                            None => {
                                let extracted =
                                    Arc::new(weekly::extract_weekly_transcript_digests(&agg));
                                if state.weekly_gen.load(Ordering::SeqCst) == snap_gen {
                                    let mut guard = state
                                        .cached_weekly_digests
                                        .lock()
                                        .unwrap_or_else(|e| e.into_inner());
                                    *guard = Some((snap_gen, Arc::clone(&extracted)));
                                }
                                Some(extracted)
                            }
                        }
                    }
                }
            } else {
                None
            };
            let (system_prompt, user_payload) = weekly::build_weekly_prompt_payload_with_options(
                &agg,
                &scopes,
                &detail,
                digests.as_deref(),
            );
            let endpoint_url = llm_client::chat_url(&cfg.base_url)
                .unwrap_or_else(|_| "（未配置 LLM base_url）".to_string());
            if cfg.base_url.trim().is_empty() || cfg.model.trim().is_empty() {
                warnings.push("尚未配置 LLM 服务地址或模型名称，请先在「设置 → 模型接口」中保存。".to_string());
            }
            let estimated_tokens =
                llm_prompts::estimate_tokens(&system_prompt) + llm_prompts::estimate_tokens(&user_payload);
            let payload_sha256 = outbound_prompt_sha256(&system_prompt, &user_payload);
            let mut summary_parts = Vec::new();
            if scopes.iter().any(|s| s == "metrics" || s == "full") {
                summary_parts.push("概览与变更文件");
            }
            if scopes.iter().any(|s| s == "dialog" || s == "full") {
                summary_parts.push("用户提问与AI进展回复");
            }
            if scopes.iter().any(|s| s == "tools" || s == "full") {
                summary_parts.push("关键命令与工具结果");
            }
            let scope_summary = if summary_parts.is_empty() {
                "基础概览".to_string()
            } else {
                summary_parts.join(" + ")
            };
            Ok(PreparedOutboundRequestDto {
                task: task.to_string(),
                engine: "llm".to_string(),
                endpoint_url,
                model: cfg.model.clone(),
                scopes,
                scope_summary,
                dialog_detail: detail,
                estimated_tokens,
                system_prompt,
                user_payload,
                payload_sha256,
                warnings,
            })
        }
        _ => Err(format!("未知的外发语义任务类型：{task}")),
    }
}

#[derive(Debug, Clone, Serialize)]
pub struct LlmStreamProgressDto {
    pub task: String,
    pub stage: String,
    pub delta: String,
    pub chars: usize,
    pub reasoning_chars: usize,
    pub chunks: usize,
}

fn stream_chat_with_progress(
    task: &str,
    base_url: &str,
    api_key: Option<&str>,
    model: &str,
    system_prompt: &str,
    user_payload: &str,
    timeout_secs: u64,
    max_tokens: u32,
    on_progress: &mut Option<&mut dyn FnMut(LlmStreamProgressDto)>,
) -> Result<String, String> {
    if let Some(cb) = on_progress.as_deref_mut() {
        cb(LlmStreamProgressDto {
            task: task.to_string(),
            stage: "connecting".to_string(),
            delta: String::new(),
            chars: 0,
            reasoning_chars: 0,
            chunks: 0,
        });
    }
    let mut chars: usize = 0;
    let mut reasoning_chars: usize = 0;
    let mut chunks: usize = 0;
    let mut pending_delta = String::new();
    let mut last_think_emit = Instant::now() - Duration::from_secs(1);
    let mut last_content_emit = Instant::now() - Duration::from_secs(1);

    let reply = llm_client::chat_stream_events(
        base_url,
        api_key,
        model,
        system_prompt,
        user_payload,
        timeout_secs,
        max_tokens,
        |ev| match ev {
            llm_client::StreamEvent::Connected => {
                if let Some(cb) = on_progress.as_deref_mut() {
                    cb(LlmStreamProgressDto {
                        task: task.to_string(),
                        stage: "connected".to_string(),
                        delta: String::new(),
                        chars,
                        reasoning_chars,
                        chunks,
                    });
                }
            }
            llm_client::StreamEvent::Reasoning(r) => {
                chunks += 1;
                reasoning_chars += r.chars().count();
                if last_think_emit.elapsed() >= Duration::from_millis(250) {
                    last_think_emit = Instant::now();
                    if let Some(cb) = on_progress.as_deref_mut() {
                        cb(LlmStreamProgressDto {
                            task: task.to_string(),
                            stage: "thinking".to_string(),
                            delta: String::new(),
                            chars,
                            reasoning_chars,
                            chunks,
                        });
                    }
                }
            }
            llm_client::StreamEvent::Content(c) => {
                chunks += 1;
                let was_zero = chars == 0;
                chars += c.chars().count();
                pending_delta.push_str(c);
                if was_zero || last_content_emit.elapsed() >= Duration::from_millis(80) {
                    last_content_emit = Instant::now();
                    let delta = std::mem::take(&mut pending_delta);
                    if let Some(cb) = on_progress.as_deref_mut() {
                        cb(LlmStreamProgressDto {
                            task: task.to_string(),
                            stage: "streaming".to_string(),
                            delta,
                            chars,
                            reasoning_chars,
                            chunks,
                        });
                    }
                }
            }
        },
    )
    .map_err(|e| e.to_string())?;

    if !pending_delta.is_empty() {
        if let Some(cb) = on_progress.as_deref_mut() {
            cb(LlmStreamProgressDto {
                task: task.to_string(),
                stage: "streaming".to_string(),
                delta: std::mem::take(&mut pending_delta),
                chars,
                reasoning_chars,
                chunks,
            });
        }
    }
    if let Some(cb) = on_progress.as_deref_mut() {
        cb(LlmStreamProgressDto {
            task: task.to_string(),
            stage: "saving".to_string(),
            delta: String::new(),
            chars,
            reasoning_chars,
            chunks,
        });
    }
    Ok(reply)
}

pub fn execute_confirmed_llm_inner(
    state: &DesktopState,
    confirmed: bool,
    expected_sha256: Option<String>,
    task: &str,
    session_index: Option<usize>,
    scopes_override: Option<Vec<String>>,
    dialog_detail_override: Option<String>,
    input_text: Option<String>,
) -> Result<ExecutedOutboundResultDto, String> {
    execute_confirmed_llm_inner_with_progress(
        state,
        confirmed,
        expected_sha256,
        task,
        session_index,
        scopes_override,
        dialog_detail_override,
        input_text,
        None,
    )
}

pub fn execute_confirmed_llm_inner_with_progress(
    state: &DesktopState,
    confirmed: bool,
    expected_sha256: Option<String>,
    task: &str,
    session_index: Option<usize>,
    scopes_override: Option<Vec<String>>,
    dialog_detail_override: Option<String>,
    input_text: Option<String>,
    mut on_progress: Option<&mut dyn FnMut(LlmStreamProgressDto)>,
) -> Result<ExecutedOutboundResultDto, String> {
    if !confirmed {
        return Err(
            "安全门禁拦截：未经用户显式外发确认 (confirmed=true)，禁止发起任何外部 LLM / Jev 网络请求"
                .to_string(),
        );
    }

    let exp = expected_sha256
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .ok_or_else(|| "安全门禁拦截：缺少外发预览摘要，请重新预览确认".to_string())?;
    let prepared = prepare_llm_request_inner(
        state,
        task,
        session_index,
        scopes_override.clone(),
        dialog_detail_override,
        input_text.clone(),
    )?;
    if exp != prepared.payload_sha256 {
        return Err(
            "安全门禁拦截：外发载荷摘要与预览不一致（会话数据已变动），请重新预览确认后再发送"
                .to_string(),
        );
    }
    let cfg = prefs::llm::load();

    let now_ms = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0);

    match task {
        "convergence" => {
            let (report, project_name) = resolve_active_report(state, session_index)?;
            let reply = stream_chat_with_progress(
                task,
                &cfg.base_url,
                if cfg.api_key.is_empty() {
                    None
                } else {
                    Some(cfg.api_key.as_str())
                },
                &cfg.model,
                &prepared.system_prompt,
                &prepared.user_payload,
                240,
                0,
                &mut on_progress,
            )?;
            let warns = llm_prompts::audit_warnings(&reply, false, "llm");
            let report_id = format!("conv-{now_ms}");
            let _ = prefs::llm_reports::append(json!({
                "id": report_id,
                "kind": "convergence",
                "engine": "llm",
                "model": cfg.model,
                "project": project_name,
                "source": report.meta.source,
                "session_id": report.meta.session_id,
                "title": report.meta.title.clone().unwrap_or_else(|| format!("收敛诊断 · {project_name}")),
                "scope": project_name,
                "cost_display": tcer_core::format::fmt_money(Some(report.cost)),
                "net_loc": report.net_loc,
                "created_at": now_ms,
                "markdown": reply,
                "warnings": warns,
            }));
            let ts_usage = typesafe_client::usage_stats();
            Ok(ExecutedOutboundResultDto {
                task: task.to_string(),
                markdown: reply,
                structured: None,
                audit_warnings: warns,
                saved_report_id: Some(report_id),
                typesafe_cost_usd: typesafe_client::usage_cost_usd(Some(&ts_usage)),
                typesafe_usage: ts_usage,
            })
        }
        "dynamics" => {
            let (report, project_name) = resolve_active_report(state, session_index)?;
            let derived = llm_prompts::build_llm_derived(&report);
            let reply = stream_chat_with_progress(
                task,
                &cfg.base_url,
                if cfg.api_key.is_empty() {
                    None
                } else {
                    Some(cfg.api_key.as_str())
                },
                &cfg.model,
                &prepared.system_prompt,
                &prepared.user_payload,
                240,
                0,
                &mut on_progress,
            )?;
            let (clean_md, dyn_json) =
                llm_prompts::parse_dynamics_payload(&reply, Some(&derived));
            let warns = llm_prompts::audit_warnings(&clean_md, true, "llm");
            let report_id = format!("dyn-{now_ms}");
            let _ = prefs::llm_reports::append(json!({
                "id": report_id,
                "kind": "dynamics",
                "engine": "llm",
                "model": cfg.model,
                "project": project_name,
                "source": report.meta.source,
                "session_id": report.meta.session_id,
                "title": report.meta.title.clone().unwrap_or_else(|| format!("收敛轨迹 · {project_name}")),
                "scope": project_name,
                "cost_display": tcer_core::format::fmt_money(Some(report.cost)),
                "net_loc": report.net_loc,
                "created_at": now_ms,
                "markdown": clean_md,
                "dynamics": dyn_json,
                "warnings": warns,
            }));
            let ts_usage = typesafe_client::usage_stats();
            Ok(ExecutedOutboundResultDto {
                task: task.to_string(),
                markdown: clean_md,
                structured: dyn_json,
                audit_warnings: warns,
                saved_report_id: Some(report_id),
                typesafe_cost_usd: typesafe_client::usage_cost_usd(Some(&ts_usage)),
                typesafe_usage: ts_usage,
            })
        }
        "jev_cascade" => {
            let (report, project_name) = resolve_active_report(state, session_index)?;
            let derived = llm_prompts::build_llm_derived(&report);
            let scopes = scopes_override.unwrap_or_else(|| cfg.scopes.clone());
            let dialogue = if prefs::llm::has_scope("dialog", Some(&scopes)) {
                build_dialogue_lines_for_report(&report)
            } else {
                Vec::new()
            };
            let dlg_ref = if dialogue.is_empty() {
                None
            } else {
                Some(dialogue.as_slice())
            };
            let (md, dyn_val) = typesafe_client::evaluate_dynamics_cascade::<fn(&str)>(
                &report,
                &derived,
                &cfg.typesafe_key,
                &cfg.typesafe_base_url,
                &cfg.typesafe_model,
                dlg_ref,
                150,
                None,
            )
            .map_err(|e| e.to_string())?;
            let report_id = format!("jev-{now_ms}");
            let _ = prefs::llm_reports::append(json!({
                "id": report_id,
                "kind": "jev_cascade",
                "engine": "typesafe",
                "model": cfg.typesafe_model,
                "project": project_name,
                "source": report.meta.source,
                "session_id": report.meta.session_id,
                "title": report.meta.title.clone().unwrap_or_else(|| format!("Jev 复核 · {project_name}")),
                "scope": project_name,
                "cost_display": tcer_core::format::fmt_money(Some(report.cost)),
                "net_loc": report.net_loc,
                "created_at": now_ms,
                "markdown": md,
                "dynamics": dyn_val,
                "warnings": [],
            }));
            let ts_usage = typesafe_client::usage_stats();
            Ok(ExecutedOutboundResultDto {
                task: task.to_string(),
                markdown: md,
                structured: Some(dyn_val),
                audit_warnings: Vec::new(),
                saved_report_id: Some(report_id),
                typesafe_cost_usd: typesafe_client::usage_cost_usd(Some(&ts_usage)),
                typesafe_usage: ts_usage,
            })
        }
        "weekly" => {
            let (snap_gen, agg_opt) = {
                let guard = state
                    .cached_weekly
                    .lock()
                    .unwrap_or_else(|e| e.into_inner());
                let g = state.weekly_gen.load(Ordering::SeqCst);
                (g, guard.clone())
            };
            let reply = stream_chat_with_progress(
                task,
                &cfg.base_url,
                if cfg.api_key.is_empty() {
                    None
                } else {
                    Some(cfg.api_key.as_str())
                },
                &cfg.model,
                &prepared.system_prompt,
                &prepared.user_payload,
                300,
                0,
                &mut on_progress,
            )?;
            let cached_digests = {
                let guard = state
                    .cached_weekly_digests
                    .lock()
                    .unwrap_or_else(|e| e.into_inner());
                guard
                    .as_ref()
                    .filter(|(g, _)| *g == snap_gen)
                    .map(|(_, d)| Arc::clone(d))
            };
            let full_markdown = match agg_opt.as_ref() {
                Some(agg) => weekly::append_offline_appendix_with_digests(
                    &reply,
                    agg,
                    cached_digests.as_deref(),
                ),
                None => reply,
            };
            let (title, scope, cost_display, net_loc, source) = match agg_opt.as_ref() {
                Some(agg) => {
                    let src = if agg.source_counts.len() == 1 {
                        agg.source_counts
                            .keys()
                            .next()
                            .cloned()
                            .unwrap_or_else(|| "all".to_string())
                    } else {
                        "all".to_string()
                    };
                    (
                        format!("研发周报 ({} ~ {})", agg.since, agg.until),
                        format!(
                            "{} 会话 · {} 项目",
                            agg.total_sessions,
                            agg.project_summaries.len()
                        ),
                        format!("${:.2}", agg.total_cost),
                        Some(agg.total_net_loc),
                        src,
                    )
                }
                None => (
                    format!(
                        "研发周报 · {}",
                        chrono::Local::now().format("%Y-%m-%d %H:%M")
                    ),
                    String::new(),
                    String::new(),
                    None,
                    "all".to_string(),
                ),
            };
            let report_id = format!("weekly-{now_ms}");
            let saved = prefs::llm_reports::append(json!({
                "id": report_id,
                "kind": "weekly",
                "engine": "llm",
                "model": cfg.model,
                "source": source,
                "title": title,
                "scope": scope,
                "cost_display": cost_display,
                "net_loc": net_loc,
                "created_at": now_ms,
                "markdown": full_markdown,
            }));
            let ts_usage = typesafe_client::usage_stats();
            Ok(ExecutedOutboundResultDto {
                task: task.to_string(),
                markdown: full_markdown,
                structured: None,
                audit_warnings: saved
                    .as_ref()
                    .err()
                    .map(|e| format!("周报保存失败：{e}"))
                    .into_iter()
                    .collect(),
                saved_report_id: saved.ok().map(|_| report_id),
                typesafe_cost_usd: typesafe_client::usage_cost_usd(Some(&ts_usage)),
                typesafe_usage: ts_usage,
            })
        }
        _ => Err(format!("不支持的任务：{task}")),
    }
}

// ---------------------------------------------------------------------------
// Tauri v2 `#[tauri::command]` Wrappers
// ---------------------------------------------------------------------------

#[tauri::command]
pub async fn get_bootstrap_bundle() -> Result<BootstrapBundleDto, String> {
    tokio::task::spawn_blocking(bootstrap_bundle_inner)
        .await
        .map_err(|e| e.to_string())
}

#[tauri::command]
pub async fn list_projects_cmd(source: String) -> Result<Vec<ProjectEntryDto>, String> {
    tokio::task::spawn_blocking(move || list_projects_inner(&source))
        .await
        .map_err(|e| e.to_string())
}

#[tauri::command]
pub async fn analyze_project_cmd(
    state: State<'_, Arc<DesktopState>>,
    project_ref: ProjectRef,
    since: Option<String>,
    until: Option<String>,
) -> Result<AnalyzedProjectDto, String> {
    let st = state.inner().clone();
    tokio::task::spawn_blocking(move || analyze_project_inner(&st, project_ref, since, until))
        .await
        .map_err(|e| e.to_string())?
}

#[tauri::command]
pub fn cancel_analysis_cmd(state: State<'_, Arc<DesktopState>>) -> Result<bool, String> {
    let guard = state
        .analysis_cancel
        .lock()
        .unwrap_or_else(|e| e.into_inner());
    guard.store(true, Ordering::Relaxed);
    Ok(true)
}

#[tauri::command]
pub async fn scan_real_projects_cmd(
    state: State<'_, Arc<DesktopState>>,
    since: Option<String>,
    until: Option<String>,
) -> Result<Vec<RealProjectSummaryRow>, String> {
    let st = state.inner().clone();
    tokio::task::spawn_blocking(move || scan_real_projects_inner(&st, since, until))
        .await
        .map_err(|e| e.to_string())?
}

#[tauri::command]
pub async fn resolve_native_session_cmd(
    source: String,
    native_id: String,
    native_path: Option<String>,
) -> Result<NativeSessionTargetDto, String> {
    tokio::task::spawn_blocking(move || resolve_native_session_inner(&source, &native_id, native_path))
        .await
        .map_err(|e| e.to_string())
}

#[tauri::command]
pub async fn load_session_transcript_cmd(
    state: State<'_, Arc<DesktopState>>,
    source: String,
    path: String,
    session_id: Option<String>,
    view: Option<String>,
    expand_all: bool,
    show_injected: bool,
) -> Result<TranscriptBundleDto, String> {
    let st = state.inner().clone();
    tokio::task::spawn_blocking(move || {
        load_session_transcript_inner(
            &st,
            &source,
            &path,
            session_id,
            view,
            expand_all,
            show_injected,
        )
    })
    .await
    .map_err(|e| e.to_string())?
}

#[tauri::command]
pub async fn update_transcript_view_cmd(
    state: State<'_, Arc<DesktopState>>,
    view: String,
    expand_all: bool,
    turn_overrides: HashMap<String, bool>,
    step_overrides: HashMap<String, bool>,
    query: Option<String>,
    show_injected: bool,
) -> Result<TranscriptSliceDto, String> {
    let st = state.inner().clone();
    tokio::task::spawn_blocking(move || {
        update_transcript_view_inner(
            &st,
            &view,
            expand_all,
            turn_overrides,
            step_overrides,
            query,
            show_injected,
        )
    })
    .await
    .map_err(|e| e.to_string())?
}

#[tauri::command]
pub async fn read_transcript_content_cmd(
    content_ref: ContentRef,
    limit: Option<usize>,
) -> Result<String, String> {
    tokio::task::spawn_blocking(move || {
        let cap = limit.unwrap_or(transcript::FULL_TEXT_CAP);
        transcript::read_content(Some(&content_ref), cap)
            .ok_or_else(|| "无法读取原始会话内容片段".to_string())
    })
    .await
    .map_err(|e| e.to_string())?
}

#[tauri::command]
pub async fn parse_tool_diff_cmd(
    call: transcript::ToolCallBlock,
    load_full: bool,
) -> Result<Option<ToolDiffDto>, String> {
    tokio::task::spawn_blocking(move || {
        let raw_opt = transcript::build_input_diff(&call, load_full).or_else(|| {
            call.diff
                .as_ref()
                .and_then(|d| transcript::read_content(d.full.as_ref(), transcript::FULL_TEXT_CAP))
        });
        let Some(raw_diff) = raw_opt else {
            return Ok(None);
        };
        let lines = transcript::parse_diff(&raw_diff);
        let new_code = transcript::extract_diff_new_code(&lines);
        Ok(Some(ToolDiffDto {
            raw_diff,
            lines,
            new_code,
        }))
    })
    .await
    .map_err(|e| e.to_string())?
}

#[tauri::command]
pub async fn export_transcript_markdown_cmd(
    state: State<'_, Arc<DesktopState>>,
    turn_index: Option<usize>,
    include_tools: bool,
    target_path: Option<String>,
) -> Result<ExportResultDto, String> {
    let st = state.inner().clone();
    tokio::task::spawn_blocking(move || {
        let tr = {
            let guard = st
                .loaded_transcript
                .lock()
                .unwrap_or_else(|e| e.into_inner());
            guard
                .clone()
                .ok_or_else(|| "当前没有已加载的会话转录".to_string())?
        };
        let (filename, content) = match turn_index {
            Some(idx) => {
                let turn = tr
                    .turns
                    .iter()
                    .find(|t| t.index == idx)
                    .or_else(|| tr.turns.get(idx))
                    .ok_or_else(|| format!("未找到回合 #{idx}"))?;
                let style = tr.agent_style();
                let md = transcript::turn_to_markdown(
                    turn,
                    &style,
                    source_display_label(&tr.source),
                    "用户",
                    tr.cwd.as_deref(),
                    include_tools,
                );
                let fname = transcript::export_filename(
                    tr.title.as_deref(),
                    &format!("turn-{}", turn.index),
                    "md",
                );
                (fname, md)
            }
            None => {
                let md = transcript::transcript_to_markdown(&tr, include_tools, "用户", None, None);
                let fname = transcript::export_filename(
                    tr.title.as_deref(),
                    tr.session_id.as_deref().unwrap_or("transcript"),
                    "md",
                );
                (fname, md)
            }
        };
        let mut saved_path = None;
        if let Some(tp) = target_path.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
            fs::write(tp, content.as_bytes()).map_err(|e| format!("写入失败：{e}"))?;
            saved_path = Some(tp.to_string());
        }
        Ok(ExportResultDto {
            filename,
            mime_type: "text/markdown; charset=utf-8".to_string(),
            content,
            saved_path,
        })
    })
    .await
    .map_err(|e| e.to_string())?
}

#[tauri::command]
pub async fn collect_artifacts_cmd() -> Result<Vec<Artifact>, String> {
    tokio::task::spawn_blocking(|| artifacts::collect(None))
        .await
        .map_err(|e| e.to_string())
}

pub fn read_artifact_preview_inner(
    path: &str,
    max_bytes: Option<usize>,
) -> Result<String, String> {
    let canon = fs::canonicalize(Path::new(path))
        .map_err(|_| format!("产物文件不存在：{path}"))?;
    if !canon.is_file() {
        return Err(format!("产物文件不存在：{path}"));
    }

    let mut allowed_roots: Vec<PathBuf> = Vec::new();
    for root in tcer_core::paths::antigravity_roots() {
        allowed_roots.push(root.join("brain"));
        allowed_roots.push(root.join("scratch").join("teamwork"));
    }
    for root in tcer_core::paths::claude_config_dirs() {
        allowed_roots.push(root.join("plans"));
        allowed_roots.push(root.join("file-history"));
    }

    let in_allowed_root = allowed_roots
        .iter()
        .filter_map(|r| fs::canonicalize(r).ok())
        .any(|cr| canon.starts_with(&cr))
        || artifacts::collect(None)
            .into_iter()
            .filter_map(|a| fs::canonicalize(&a.path).ok())
            .any(|ap| canon == ap || canon.starts_with(&ap));

    if !in_allowed_root {
        return Err("安全拦截：禁止读取已知会话产物根目录以外的文件".to_string());
    }

    let cap = max_bytes.unwrap_or(256 * 1024).clamp(1024, 1024 * 1024);
    let total_len = fs::metadata(&canon).map(|m| m.len()).unwrap_or(0);
    let f = fs::File::open(&canon).map_err(|e| format!("读取产物失败：{e}"))?;
    let mut buf = Vec::with_capacity((total_len as usize).min(cap).min(65536));
    f.take((cap as u64) + 1)
        .read_to_end(&mut buf)
        .map_err(|e| format!("读取产物失败：{e}"))?;
    let truncated = buf.len() > cap || total_len > (cap as u64);
    let slice = if buf.len() > cap { &buf[..cap] } else { &buf[..] };
    let mut text = String::from_utf8_lossy(slice).into_owned();
    if truncated {
        text.push_str(&format!(
            "\n\n…（已截断，完整文件共 {} 字节）",
            total_len.max(buf.len() as u64)
        ));
    }
    Ok(text)
}

#[tauri::command]
pub async fn read_artifact_preview_cmd(
    path: String,
    max_bytes: Option<usize>,
) -> Result<String, String> {
    tokio::task::spawn_blocking(move || read_artifact_preview_inner(&path, max_bytes))
        .await
        .map_err(|e| e.to_string())?
}

#[tauri::command]
pub async fn collect_weekly_cmd(
    state: State<'_, Arc<DesktopState>>,
    preset: String,
    workday_only: bool,
    custom_since: Option<String>,
    custom_until: Option<String>,
    source: String,
) -> Result<WeeklyBundleDto, String> {
    let st = state.inner().clone();
    tokio::task::spawn_blocking(move || {
        let (since, until) = if preset == "custom" {
            let s = custom_since
                .as_deref()
                .map(str::trim)
                .filter(|x| !x.is_empty())
                .ok_or_else(|| "自定义区间缺少起始日期".to_string())?
                .to_string();
            let u = custom_until
                .as_deref()
                .map(str::trim)
                .filter(|x| !x.is_empty())
                .ok_or_else(|| "自定义区间缺少结束日期".to_string())?
                .to_string();
            (s, u)
        } else {
            let (s, u, _) = weekly::resolve_week_range(&preset, None, workday_only);
            (s, u)
        };
        let scope_src = if source.trim().is_empty() {
            "all"
        } else {
            source.trim()
        };
        let agg = weekly::collect_weekly_data(&since, &until, None, scope_src, None);
        let offline_markdown = weekly::generate_offline_markdown(&agg);
        let session_details = weekly::render_session_details(&agg);
        let warm_gen = {
            let mut guard = st.cached_weekly.lock().unwrap_or_else(|e| e.into_inner());
            let g = st.weekly_gen.fetch_add(1, Ordering::SeqCst) + 1;
            *guard = Some(agg.clone());
            let mut dguard = st
                .cached_weekly_digests
                .lock()
                .unwrap_or_else(|e| e.into_inner());
            *dguard = None;
            g
        };
        if agg.total_sessions > 0 {
            let st_bg = Arc::clone(&st);
            let agg_bg = agg.clone();
            std::thread::spawn(move || {
                let _build_guard = st_bg
                    .weekly_digest_build_lock
                    .lock()
                    .unwrap_or_else(|e| e.into_inner());
                if st_bg.weekly_gen.load(Ordering::SeqCst) != warm_gen {
                    return;
                }
                {
                    let dguard = st_bg
                        .cached_weekly_digests
                        .lock()
                        .unwrap_or_else(|e| e.into_inner());
                    if dguard.as_ref().is_some_and(|(g, _)| *g == warm_gen) {
                        return;
                    }
                }
                let extracted = Arc::new(weekly::extract_weekly_transcript_digests(&agg_bg));
                if st_bg.weekly_gen.load(Ordering::SeqCst) == warm_gen {
                    let mut dguard = st_bg
                        .cached_weekly_digests
                        .lock()
                        .unwrap_or_else(|e| e.into_inner());
                    *dguard = Some((warm_gen, extracted));
                }
            });
        }
        let dedupe_tokens = agg.dedupe_tokens;
        let dedupe_cost = agg.dedupe_cost;
        let dedupe_net_loc = agg.dedupe_net_loc;
        Ok(WeeklyBundleDto {
            aggregate: agg,
            offline_markdown,
            session_details,
            dedupe_tokens,
            dedupe_cost,
            dedupe_net_loc,
        })
    })
    .await
    .map_err(|e| e.to_string())?
}

#[tauri::command]
pub async fn export_report_cmd(
    state: State<'_, Arc<DesktopState>>,
    kind: String,
    format: String,
    session_index: Option<usize>,
    overview_rows: Option<Vec<OverviewRow>>,
    target_path: Option<String>,
) -> Result<ExportResultDto, String> {
    let st = state.inner().clone();
    tokio::task::spawn_blocking(move || {
        export_report_inner(&st, &kind, &format, session_index, overview_rows, target_path)
    })
    .await
    .map_err(|e| e.to_string())?
}

#[tauri::command]
pub async fn preview_delete_cmd(
    project_ref: Option<ProjectRef>,
    identities: Vec<SessionIdentity>,
    whole_project: bool,
) -> Result<DeletePreviewDto, String> {
    tokio::task::spawn_blocking(move || {
        preview_delete_inner(project_ref, identities, whole_project)
    })
    .await
    .map_err(|e| e.to_string())
}

#[tauri::command]
pub async fn execute_delete_cmd(
    project_ref: Option<ProjectRef>,
    identities: Vec<SessionIdentity>,
    whole_project: bool,
) -> Result<DeleteOutcomeDto, String> {
    tokio::task::spawn_blocking(move || {
        execute_delete_inner(project_ref, identities, whole_project)
    })
    .await
    .map_err(|e| e.to_string())?
}

#[tauri::command]
pub async fn unhide_session_cmd(source: String, key: String) -> Result<Vec<HiddenEntry>, String> {
    tokio::task::spawn_blocking(move || {
        hidden_store::unhide_session(&source, &key);
        hidden_store::all_entries()
    })
    .await
    .map_err(|e| e.to_string())
}

pub fn save_llm_config_inner(mut cfg: prefs::llm::LlmPrefs) -> Result<prefs::llm::LlmPrefs, String> {
    let cur = prefs::llm::load();
    if cfg.api_key.trim() == SECRET_MASK {
        cfg.api_key = cur.api_key;
    }
    if cfg.typesafe_key.trim() == SECRET_MASK {
        cfg.typesafe_key = cur.typesafe_key;
    }
    prefs::llm::save(&cfg).map_err(|e| format!("保存 LLM 配置失败：{e}"))?;
    Ok(mask_llm_prefs(prefs::llm::load()))
}

#[tauri::command]
pub async fn save_llm_config_cmd(cfg: prefs::llm::LlmPrefs) -> Result<prefs::llm::LlmPrefs, String> {
    tokio::task::spawn_blocking(move || save_llm_config_inner(cfg))
        .await
        .map_err(|e| e.to_string())?
}

pub fn test_llm_connection_inner(
    base_url: &str,
    api_key: &str,
    model: &str,
) -> Result<String, String> {
    let saved = prefs::llm::load();
    let effective_key = if api_key.trim() == SECRET_MASK {
        saved.api_key.trim()
    } else {
        api_key.trim()
    };
    let key_opt = if effective_key.is_empty() {
        None
    } else {
        Some(effective_key)
    };
    llm_client::test_connection(base_url, key_opt, model, 20).map_err(|e| e.to_string())
}

#[tauri::command]
pub async fn test_llm_connection_cmd(
    base_url: String,
    api_key: String,
    model: String,
) -> Result<String, String> {
    tokio::task::spawn_blocking(move || test_llm_connection_inner(&base_url, &api_key, &model))
        .await
        .map_err(|e| e.to_string())?
}

#[tauri::command]
pub async fn prepare_llm_request_cmd(
    state: State<'_, Arc<DesktopState>>,
    task: String,
    session_index: Option<usize>,
    scopes_override: Option<Vec<String>>,
    dialog_detail_override: Option<String>,
    input_text: Option<String>,
) -> Result<PreparedOutboundRequestDto, String> {
    let st = state.inner().clone();
    tokio::task::spawn_blocking(move || {
        prepare_llm_request_inner(
            &st,
            &task,
            session_index,
            scopes_override,
            dialog_detail_override,
            input_text,
        )
    })
    .await
    .map_err(|e| e.to_string())?
}

#[tauri::command]
pub async fn execute_confirmed_llm_cmd(
    app: AppHandle,
    state: State<'_, Arc<DesktopState>>,
    confirmed: bool,
    expected_sha256: Option<String>,
    task: String,
    session_index: Option<usize>,
    scopes_override: Option<Vec<String>>,
    dialog_detail_override: Option<String>,
    input_text: Option<String>,
) -> Result<ExecutedOutboundResultDto, String> {
    let st = state.inner().clone();
    tokio::task::spawn_blocking(move || {
        let mut emit_progress = |ev: LlmStreamProgressDto| {
            let _ = app.emit("tcer://llm-progress", &ev);
        };
        execute_confirmed_llm_inner_with_progress(
            &st,
            confirmed,
            expected_sha256,
            &task,
            session_index,
            scopes_override,
            dialog_detail_override,
            input_text,
            Some(&mut emit_progress),
        )
    })
    .await
    .map_err(|e| e.to_string())?
}

#[tauri::command]
pub async fn list_saved_llm_reports_cmd() -> Result<Vec<Value>, String> {
    tokio::task::spawn_blocking(prefs::llm_reports::load)
        .await
        .map_err(|e| e.to_string())
}

#[tauri::command]
pub async fn delete_saved_llm_report_cmd(report_id: String) -> Result<Vec<Value>, String> {
    tokio::task::spawn_blocking(move || {
        prefs::llm_reports::delete(&report_id).map_err(|e| e.to_string())?;
        Ok(prefs::llm_reports::load())
    })
    .await
    .map_err(|e| e.to_string())?
}

#[tauri::command]
pub async fn clear_typesafe_cache_cmd() -> Result<bool, String> {
    tokio::task::spawn_blocking(|| {
        typesafe_client::cache_clear();
        true
    })
    .await
    .map_err(|e| e.to_string())
}

pub fn save_upload_config_inner(
    url: &str,
    auth_token: &str,
    detail: bool,
    auto_upload: bool,
    semantic_consent: bool,
) -> prefs::upload_config::StoredUploadConfig {
    let cur = prefs::upload_config::stored_config();
    let effective_tok = if auth_token.trim() == SECRET_MASK {
        cur.auth_token.as_str()
    } else {
        auth_token
    };
    prefs::upload_config::save(
        url,
        effective_tok,
        detail,
        auto_upload,
        None,
        Some(semantic_consent),
    );
    mask_upload_config(prefs::upload_config::stored_config())
}

#[tauri::command]
pub async fn save_upload_config_cmd(
    url: String,
    auth_token: String,
    detail: bool,
    auto_upload: bool,
    semantic_consent: bool,
) -> Result<prefs::upload_config::StoredUploadConfig, String> {
    tokio::task::spawn_blocking(move || {
        save_upload_config_inner(&url, &auth_token, detail, auto_upload, semantic_consent)
    })
    .await
    .map_err(|e| e.to_string())
}

#[tauri::command]
pub async fn save_upload_prefs_cmd(
    upload_prefs: prefs::upload_prefs::UploadPrefs,
) -> Result<prefs::upload_prefs::UploadPrefs, String> {
    tokio::task::spawn_blocking(move || {
        prefs::upload_prefs::save(&upload_prefs).map_err(|e| e.to_string())?;
        Ok(prefs::upload_prefs::load())
    })
    .await
    .map_err(|e| e.to_string())?
}

#[tauri::command]
pub async fn login_upload_server_cmd(
    server_url: String,
    username: String,
    password: String,
) -> Result<String, String> {
    tokio::task::spawn_blocking(move || {
        upload_client::login(&server_url, &username, &password, 20).map_err(|e| e.to_string())
    })
    .await
    .map_err(|e| e.to_string())?
}

fn resolve_effective_upload_token(
    token_override: Option<String>,
    stored: &prefs::upload_config::StoredUploadConfig,
) -> Option<String> {
    token_override
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty() && s != SECRET_MASK)
        .or_else(|| {
            let st = stored.auth_token.trim();
            if st.is_empty() || st == SECRET_MASK {
                None
            } else {
                Some(st.to_string())
            }
        })
}

pub fn preview_upload_payload_inner(
    state: &DesktopState,
    token: Option<String>,
    detail: Option<bool>,
    semantic_consent: Option<bool>,
) -> Result<UploadPreviewDto, String> {
    let cfg = prefs::upload_config::stored_config();
    let snapshot = active_snapshot(state)
        .ok_or_else(|| "请先选择并分析要上传的项目".to_string())?;
    let project_name = snapshot_name(&snapshot).to_owned();
    let n_sessions = snapshot.n_sessions;
    let eff_tok = resolve_effective_upload_token(token, &cfg);
    let is_anon = eff_tok.is_none();
    let use_detail = detail.unwrap_or(cfg.detail);
    let use_sem = semantic_consent.unwrap_or(cfg.semantic_consent) && !is_anon;
    let seed = upload_client::anon_seed();
    let user_arg = if is_anon { Some(seed.as_str()) } else { None };
    let user_label = if is_anon {
        upload_client::anon_label(Some(&seed))
    } else {
        "已登录团队成员（服务端绑定）".to_string()
    };
    let payload = upload_client::build_payload(
        &snapshot.aggregate,
        &snapshot.reports,
        n_sessions,
        &project_name,
        user_arg,
        is_anon,
        use_detail,
        use_sem,
    );
    let payload_sha256 = upload_payload_sha256(&payload);
    // The viewer folds long JSON locally. Confirmation and copying require the entire payload.
    let preview = serde_json::to_string_pretty(&payload).map_err(|err| err.to_string())?;
    let bytes = preview.len();
    Ok(UploadPreviewDto {
        server_url: cfg.url.clone(),
        has_auth_token: !is_anon,
        detail: use_detail,
        semantic_consent: use_sem,
        user_label,
        project_name,
        session_count: n_sessions,
        payload_bytes: bytes,
        payload_preview: preview,
        payload_sha256,
    })
}

#[tauri::command]
pub async fn preview_upload_payload_cmd(
    state: State<'_, Arc<DesktopState>>,
    token: Option<String>,
    detail: Option<bool>,
    semantic_consent: Option<bool>,
) -> Result<UploadPreviewDto, String> {
    let st = state.inner().clone();
    tokio::task::spawn_blocking(move || {
        preview_upload_payload_inner(&st, token, detail, semantic_consent)
    })
    .await
    .map_err(|e| e.to_string())?
}

pub fn execute_upload_inner(
    state: &DesktopState,
    confirmed: bool,
    expected_sha256: Option<String>,
    server_url: Option<String>,
    token: Option<String>,
    detail: Option<bool>,
    semantic_consent: Option<bool>,
) -> Result<i64, String> {
    if !confirmed {
        return Err(
            "安全门禁拦截：未经用户显式外发确认 (confirmed=true)，禁止上传任何团队遥测数据"
                .to_string(),
        );
    }
    let exp = expected_sha256
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .ok_or_else(|| "安全门禁拦截：缺少上传预览摘要，请重新预览确认".to_string())?;
    let cfg = prefs::upload_config::stored_config();
    let url = server_url
        .filter(|s| !s.trim().is_empty())
        .unwrap_or_else(|| cfg.url.clone());
    if url.trim().is_empty() {
        return Err("未配置团队服务端地址".to_string());
    }
    let tok = resolve_effective_upload_token(token, &cfg);
    let is_anon = tok.is_none();
    let use_detail = detail.unwrap_or(cfg.detail);
    let use_sem = semantic_consent.unwrap_or(cfg.semantic_consent) && !is_anon;

    let snapshot = active_snapshot(state)
        .ok_or_else(|| "当前尚未加载项目分析数据".to_string())?;
    let project_name = snapshot_name(&snapshot).to_owned();
    let n_sessions = snapshot.n_sessions;

    let seed = upload_client::anon_seed();
    let user_arg = if is_anon { Some(seed.as_str()) } else { None };
    let payload = upload_client::build_payload(
        &snapshot.aggregate,
        &snapshot.reports,
        n_sessions,
        &project_name,
        user_arg,
        is_anon,
        use_detail,
        use_sem,
    );
    let actual_sha = upload_payload_sha256(&payload);
    if exp != actual_sha {
        return Err(
            "安全门禁拦截：上传载荷摘要与预览不一致（配置或项目数据已变动），请重新预览确认后再上传"
                .to_string(),
        );
    }
    let inserted =
        upload_client::upload(&url, tok.as_deref(), &payload, 60).map_err(|e| e.to_string())?;
    let now_s = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0);
    prefs::upload_config::set_last_upload_ts(now_s);
    Ok(inserted)
}

#[tauri::command]
pub async fn execute_upload_cmd(
    state: State<'_, Arc<DesktopState>>,
    confirmed: bool,
    expected_sha256: Option<String>,
    server_url: Option<String>,
    token: Option<String>,
    detail: Option<bool>,
    semantic_consent: Option<bool>,
) -> Result<i64, String> {
    let st = state.inner().clone();
    tokio::task::spawn_blocking(move || {
        execute_upload_inner(
            &st,
            confirmed,
            expected_sha256,
            server_url,
            token,
            detail,
            semantic_consent,
        )
    })
    .await
    .map_err(|e| e.to_string())?
}

#[derive(Debug, Clone, Serialize)]
pub struct UpdateProgressDto {
    pub stage: String,
    pub downloaded: u64,
    pub total: Option<u64>,
}

#[tauri::command]
pub async fn check_update_cmd(state: State<'_, Arc<DesktopState>>) -> Result<UpdateCheckDto, String> {
    let st = state.inner().clone();
    tokio::task::spawn_blocking(move || {
        let rel = updater::latest_release();
        let mut has_update = false;
        let mut rendered_notes = String::new();
        let mut asset_name = None;
        let mut asset_size = None;
        if let Some(ref r) = rel {
            has_update = updater::is_newer(&r.tag, Some(tcer_core::VERSION));
            rendered_notes = updater::render_notes(&r.notes);
            if let Some(a) = updater::asset_for_current_platform(r) {
                asset_name = Some(a.name);
                asset_size = a.size;
            }
        }
        {
            let mut guard = st.cached_release.lock().unwrap_or_else(|e| e.into_inner());
            *guard = rel.clone();
        }
        UpdateCheckDto {
            current_version: tcer_core::VERSION.to_string(),
            has_update,
            release: rel,
            rendered_notes,
            platform_asset_name: asset_name,
            platform_asset_size: asset_size,
        }
    })
    .await
    .map_err(|e| e.to_string())
}

#[tauri::command]
pub async fn apply_update_cmd(
    app: AppHandle,
    state: State<'_, Arc<DesktopState>>,
) -> Result<String, String> {
    let st = state.inner().clone();
    let app_for_emit = app.clone();
    let tag = tokio::task::spawn_blocking(move || -> Result<String, String> {
        let rel = {
            let guard = st.cached_release.lock().unwrap_or_else(|e| e.into_inner());
            guard.clone()
        }
        .or_else(updater::latest_release)
        .ok_or_else(|| "无法获取远端发布版本信息".to_string())?;
        let asset = updater::asset_for_current_platform(&rel)
            .ok_or_else(|| "当前操作系统/架构暂无预编译更新包，请前往 GitHub Releases 下载".to_string())?;
        let dest = updater::download_target()?;
        let _ = app_for_emit.emit(
            "tcer://update-progress",
            &UpdateProgressDto {
                stage: "downloading".to_string(),
                downloaded: 0,
                total: asset.size,
            },
        );
        let mut last_emit = std::time::Instant::now()
            .checked_sub(std::time::Duration::from_secs(1))
            .unwrap_or_else(std::time::Instant::now);
        let mut last_done = 0u64;
        let mut final_total = asset.size;
        updater::download(
            &asset.download_url,
            &dest,
            Some(|done: u64, total: Option<u64>| {
                last_done = done;
                if total.is_some() {
                    final_total = total;
                }
                let finished = total.map(|t| done >= t).unwrap_or(false);
                if finished || last_emit.elapsed() >= std::time::Duration::from_millis(80) {
                    last_emit = std::time::Instant::now();
                    let _ = app_for_emit.emit(
                        "tcer://update-progress",
                        &UpdateProgressDto {
                            stage: "downloading".to_string(),
                            downloaded: done,
                            total: final_total,
                        },
                    );
                }
            }),
        )?;
        let _ = app_for_emit.emit(
            "tcer://update-progress",
            &UpdateProgressDto {
                stage: "applying".to_string(),
                downloaded: last_done,
                total: final_total.or(Some(last_done)),
            },
        );
        updater::apply_and_restart(&dest)?;
        let _ = app_for_emit.emit(
            "tcer://update-progress",
            &UpdateProgressDto {
                stage: "restarting".to_string(),
                downloaded: last_done,
                total: final_total.or(Some(last_done)),
            },
        );
        Ok(rel.tag)
    })
    .await
    .map_err(|e| e.to_string())??;

    // Exit the running app shortly after returning the IPC response so the platform updater
    // (especially Windows `_tcer_updater.bat`) can immediately move the new binary over the
    // unlocked executable and relaunch TCER.
    let app_for_exit = app.clone();
    std::thread::spawn(move || {
        std::thread::sleep(std::time::Duration::from_millis(250));
        app_for_exit.exit(0);
        // Hard fallback in case WebView2 / event loop lingers and keeps the .exe handle locked.
        std::thread::sleep(std::time::Duration::from_millis(1200));
        std::process::exit(0);
    });

    Ok(format!("已下载 {tag}，正在退出并重启 TCER…"))
}

static UI_PREFS_LOCK: OnceLock<Mutex<()>> = OnceLock::new();
static EXPORT_FILE_LOCK: OnceLock<Mutex<()>> = OnceLock::new();
static EXPORT_TMP_SEQ: AtomicU64 = AtomicU64::new(1);

pub fn save_ui_prefs_inner(patch: Map<String, Value>) -> Map<String, Value> {
    let _guard = UI_PREFS_LOCK
        .get_or_init(|| Mutex::new(()))
        .lock()
        .unwrap_or_else(|e| e.into_inner());
    let mut cur = prefs::ui::load();
    let existing_tok = cur
        .get("upload")
        .and_then(|v| v.as_object())
        .and_then(|o| o.get("auth_token"))
        .and_then(|v| v.as_str())
        .map(ToString::to_string);
    for (k, mut v) in patch {
        if k == "upload" {
            if let Value::Object(ref mut up) = v {
                if up
                    .get("auth_token")
                    .and_then(|x| x.as_str())
                    .is_some_and(|s| s.trim() == SECRET_MASK)
                {
                    if let Some(ref prev) = existing_tok {
                        up.insert("auth_token".to_string(), Value::String(prev.clone()));
                    } else {
                        up.remove("auth_token");
                    }
                }
            }
        }
        cur.insert(k, v);
    }
    prefs::ui::save(&cur);
    mask_ui_prefs(cur)
}

#[tauri::command]
pub async fn save_ui_prefs_cmd(patch: Map<String, Value>) -> Result<Map<String, Value>, String> {
    tokio::task::spawn_blocking(move || save_ui_prefs_inner(patch))
        .await
        .map_err(|e| e.to_string())
}

fn split_export_stem_ext(safe_name: &str) -> (String, String) {
    let p = Path::new(safe_name);
    match (
        p.file_stem().and_then(|s| s.to_str()),
        p.extension().and_then(|s| s.to_str()),
    ) {
        (Some(stem), Some(ext)) if !stem.is_empty() => (stem.to_string(), format!(".{ext}")),
        _ => (safe_name.to_string(), String::new()),
    }
}

fn save_exported_file_to_dir(
    export_dir: &Path,
    filename: &str,
    content: &str,
) -> Result<PathBuf, String> {
    let raw_base = Path::new(filename)
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or("tcer-export.txt");
    let sanitized: String = raw_base
        .chars()
        .map(|c| match c {
            '<' | '>' | ':' | '"' | '/' | '\\' | '|' | '?' | '*' => '_',
            c if c.is_control() => '_',
            c => c,
        })
        .collect();
    let safe_name = if sanitized.trim().is_empty() {
        "tcer-export.txt".to_string()
    } else {
        sanitized
    };

    fs::create_dir_all(export_dir)
        .map_err(|e| format!("无法创建导出目录 {}: {e}", export_dir.display()))?;

    let _guard = EXPORT_FILE_LOCK
        .get_or_init(|| Mutex::new(()))
        .lock()
        .unwrap_or_else(|e| e.into_inner());

    let (stem, ext_suffix) = split_export_stem_ext(&safe_name);
    let mut dest = export_dir.join(&safe_name);
    if dest.exists() {
        let mut found = None;
        for idx in 1..=9999usize {
            let candidate = export_dir.join(format!("{stem} ({idx}){ext_suffix}"));
            if !candidate.exists() {
                found = Some(candidate);
                break;
            }
        }
        dest = found.ok_or_else(|| {
            format!("导出目录中同名文件过多，无法生成新文件名 ({safe_name})")
        })?;
    }

    let seq = EXPORT_TMP_SEQ.fetch_add(1, Ordering::Relaxed);
    let tmp_path = export_dir.join(format!(
        ".tcer-export.{}.{}.tmp",
        std::process::id(),
        seq
    ));
    if let Err(e) = fs::write(&tmp_path, content.as_bytes()) {
        let _ = fs::remove_file(&tmp_path);
        return Err(format!("导出临时文件写入失败 ({}): {e}", tmp_path.display()));
    }
    if let Err(e) = fs::rename(&tmp_path, &dest) {
        let _ = fs::remove_file(&tmp_path);
        return Err(format!("导出文件落盘失败 ({}): {e}", dest.display()));
    }
    Ok(dest)
}

fn save_exported_file_inner(filename: &str, content: &str) -> Result<String, String> {
    let home_downloads = std::env::var_os("USERPROFILE")
        .or_else(|| std::env::var_os("HOME"))
        .map(|h| PathBuf::from(h).join("Downloads"))
        .filter(|d| d.is_dir());

    let export_dir = match home_downloads {
        Some(d) => d,
        None => tcer_core::app_dirs::prefs_dir().join("exports"),
    };

    save_exported_file_to_dir(&export_dir, filename, content)
        .map(|p| p.to_string_lossy().into_owned())
}

#[tauri::command]
pub async fn save_exported_file_cmd(filename: String, content: String) -> Result<String, String> {
    tokio::task::spawn_blocking(move || save_exported_file_inner(&filename, &content))
        .await
        .map_err(|e| e.to_string())?
}

#[tauri::command]
pub async fn analyze_workspace_cmd(
    state: State<'_, Arc<DesktopState>>,
    project_refs: Vec<ProjectRef>,
    since: Option<String>,
    until: Option<String>,
) -> Result<AnalyzedProjectDto, String> {
    let st = state.inner().clone();
    tokio::task::spawn_blocking(move || analyze_workspace_inner(&st, project_refs, since, until))
        .await
        .map_err(|e| e.to_string())?
}

#[tauri::command]
pub async fn sidebar_sessions_cmd(
    project_ref: ProjectRef,
    since: Option<String>,
    until: Option<String>,
) -> Result<Vec<SidebarSessionDto>, String> {
    tokio::task::spawn_blocking(move || {
        sidebar_sessions_inner(&project_ref, since.as_deref(), until.as_deref())
    })
    .await
    .map_err(|e| e.to_string())?
}

#[tauri::command]
pub async fn peek_workspace_cmd(
    state: State<'_, Arc<DesktopState>>,
    project_refs: Vec<ProjectRef>,
    since: Option<String>,
    until: Option<String>,
) -> Result<AnalyzedProjectDto, String> {
    let st = state.inner().clone();
    tokio::task::spawn_blocking(move || peek_workspace_inner(&st, project_refs, since, until))
        .await
        .map_err(|e| e.to_string())?
}

#[tauri::command]
pub fn activate_cached_workspace_cmd(
    state: State<'_, Arc<DesktopState>>,
    project_refs: Vec<ProjectRef>,
    since: Option<String>,
    until: Option<String>,
) -> bool {
    activate_cached_workspace_inner(&state, project_refs, since, until)
}

#[tauri::command]
pub async fn release_idle_caches_cmd(state: State<'_, Arc<DesktopState>>) -> Result<(), String> {
    let state = state.inner().clone();
    tokio::task::spawn_blocking(move || release_idle_caches(&state))
        .await
        .map_err(|e| e.to_string())
}

#[tauri::command]
pub async fn poll_live_telemetry_cmd(
    watched_refs: Vec<ProjectRef>,
) -> Result<LiveTelemetryTickDto, String> {
    tokio::task::spawn_blocking(move || poll_live_telemetry_inner(&watched_refs))
        .await
        .map_err(|e| e.to_string())
}

#[tauri::command]
pub async fn preview_project_rule_cmd(
    code_dir: String,
    target_file: String,
    rule_markdown: String,
) -> Result<ProjectRulePreviewDto, String> {
    tokio::task::spawn_blocking(move || {
        preview_project_rule_inner(&code_dir, &target_file, &rule_markdown)
    })
    .await
    .map_err(|e| e.to_string())?
}

#[tauri::command]
pub async fn apply_project_rule_cmd(
    code_dir: String,
    target_file: String,
    rule_markdown: String,
    confirmed: bool,
) -> Result<ProjectRuleApplyDto, String> {
    tokio::task::spawn_blocking(move || {
        apply_project_rule_inner(&code_dir, &target_file, &rule_markdown, confirmed)
    })
    .await
    .map_err(|e| e.to_string())?
}

#[tauri::command]
pub async fn list_session_subagents_cmd(
    source: String,
    path: String,
    session_id: Option<String>,
) -> Result<Vec<SubagentEntryDto>, String> {
    tokio::task::spawn_blocking(move || list_session_subagents_inner(&source, &path, session_id))
        .await
        .map_err(|e| e.to_string())
}

#[tauri::command]
pub async fn session_context_anatomy_cmd(
    source: String,
    path: String,
    session_id: Option<String>,
) -> Result<ContextBloatAnatomyDto, String> {
    tokio::task::spawn_blocking(move || session_context_anatomy_inner(&source, &path, session_id))
        .await
        .map_err(|e| e.to_string())?
}

#[tauri::command]
pub async fn global_search_cmd(
    state: State<'_, Arc<DesktopState>>,
    query: String,
    limit: Option<usize>,
) -> Result<GlobalSearchResultsDto, String> {
    let st = state.inner().clone();
    tokio::task::spawn_blocking(move || global_search_inner(&st, &query, limit.unwrap_or(16)))
        .await
        .map_err(|e| e.to_string())
}

#[tauri::command]
pub async fn peek_session_transcript_cmd(
    source: String,
    path: String,
    session_id: Option<String>,
) -> Result<TranscriptBundleDto, String> {
    tokio::task::spawn_blocking(move || peek_session_transcript_inner(&source, &path, session_id))
        .await
        .map_err(|e| e.to_string())?
}

#[tauri::command]
pub async fn spotlight_preview_cmd(
    source: String,
    path: String,
    session_id: Option<String>,
    turn_index: Option<usize>,
    file_path: Option<String>,
) -> Result<SpotlightPreviewDto, String> {
    tokio::task::spawn_blocking(move || {
        spotlight_preview_inner(&source, &path, session_id, turn_index, file_path)
    })
    .await
    .map_err(|e| e.to_string())?
}

// ---------------------------------------------------------------------------
// Optional Loopback Dev/Preview Bridge (`--web-bridge 127.0.0.1:1421`)
// ---------------------------------------------------------------------------

fn arg_val<'a>(args: &'a Value, camel: &str, snake: &str) -> Option<&'a Value> {
    args.get(camel)
        .or_else(|| args.get(snake))
        .filter(|v| !v.is_null())
}

fn arg_opt<T: serde::de::DeserializeOwned>(
    args: &Value,
    camel: &str,
    snake: &str,
) -> Result<Option<T>, String> {
    match arg_val(args, camel, snake) {
        None => Ok(None),
        Some(v) => serde_json::from_value(v.clone())
            .map(Some)
            .map_err(|e| format!("参数 {camel} 解析失败：{e}")),
    }
}

fn arg_req<T: serde::de::DeserializeOwned>(
    args: &Value,
    camel: &str,
    snake: &str,
) -> Result<T, String> {
    let v = arg_val(args, camel, snake)
        .ok_or_else(|| format!("缺少必填参数：{camel}"))?;
    serde_json::from_value(v.clone()).map_err(|e| format!("参数 {camel} 解析失败：{e}"))
}

fn to_val<T: Serialize>(v: T) -> Result<Value, String> {
    serde_json::to_value(v).map_err(|e| e.to_string())
}

pub fn dispatch_web_bridge_rpc(
    state: &Arc<DesktopState>,
    cmd: &str,
    args: &Value,
) -> Result<Value, String> {
    match cmd {
        "get_bootstrap_bundle" => to_val(bootstrap_bundle_inner()),
        "list_projects_cmd" => {
            let source: String = arg_req(args, "source", "source")?;
            to_val(list_projects_inner(&source))
        }
        "analyze_project_cmd" => {
            let project_ref: ProjectRef = arg_req(args, "projectRef", "project_ref")?;
            let since: Option<String> = arg_opt(args, "since", "since")?;
            let until: Option<String> = arg_opt(args, "until", "until")?;
            to_val(analyze_project_inner(state, project_ref, since, until)?)
        }
        "analyze_workspace_cmd" => {
            let project_refs: Vec<ProjectRef> = arg_req(args, "projectRefs", "project_refs")?;
            let since: Option<String> = arg_opt(args, "since", "since")?;
            let until: Option<String> = arg_opt(args, "until", "until")?;
            to_val(analyze_workspace_inner(state, project_refs, since, until)?)
        }
        "sidebar_sessions_cmd" => {
            let project_ref: ProjectRef = arg_req(args, "projectRef", "project_ref")?;
            let since: Option<String> = arg_opt(args, "since", "since")?;
            let until: Option<String> = arg_opt(args, "until", "until")?;
            to_val(sidebar_sessions_inner(&project_ref, since.as_deref(), until.as_deref())?)
        }
        "peek_workspace_cmd" => {
            let project_refs: Vec<ProjectRef> = arg_req(args, "projectRefs", "project_refs")?;
            let since: Option<String> = arg_opt(args, "since", "since")?;
            let until: Option<String> = arg_opt(args, "until", "until")?;
            to_val(peek_workspace_inner(state, project_refs, since, until)?)
        }
        "activate_cached_workspace_cmd" => {
            let project_refs: Vec<ProjectRef> = arg_req(args, "projectRefs", "project_refs")?;
            let since: Option<String> = arg_opt(args, "since", "since")?;
            let until: Option<String> = arg_opt(args, "until", "until")?;
            to_val(activate_cached_workspace_inner(
                state,
                project_refs,
                since,
                until,
            ))
        }
        "release_idle_caches_cmd" => {
            release_idle_caches(state);
            Ok(Value::Null)
        }
        "poll_live_telemetry_cmd" => {
            let watched_refs: Vec<ProjectRef> =
                arg_opt(args, "watchedRefs", "watched_refs")?.unwrap_or_default();
            to_val(poll_live_telemetry_inner(&watched_refs))
        }
        "preview_project_rule_cmd" => {
            let code_dir: String = arg_req(args, "codeDir", "code_dir")?;
            let target_file: String = arg_req(args, "targetFile", "target_file")?;
            let rule_markdown: String = arg_req(args, "ruleMarkdown", "rule_markdown")?;
            to_val(preview_project_rule_inner(
                &code_dir,
                &target_file,
                &rule_markdown,
            )?)
        }
        "apply_project_rule_cmd" => {
            let code_dir: String = arg_req(args, "codeDir", "code_dir")?;
            let target_file: String = arg_req(args, "targetFile", "target_file")?;
            let rule_markdown: String = arg_req(args, "ruleMarkdown", "rule_markdown")?;
            let confirmed: bool = arg_opt(args, "confirmed", "confirmed")?.unwrap_or(false);
            to_val(apply_project_rule_inner(
                &code_dir,
                &target_file,
                &rule_markdown,
                confirmed,
            )?)
        }
        "list_session_subagents_cmd" => {
            let source: String = arg_req(args, "source", "source")?;
            let path: String = arg_req(args, "path", "path")?;
            let session_id: Option<String> = arg_opt(args, "sessionId", "session_id")?;
            to_val(list_session_subagents_inner(&source, &path, session_id))
        }
        "session_context_anatomy_cmd" => {
            let source: String = arg_req(args, "source", "source")?;
            let path: String = arg_req(args, "path", "path")?;
            let session_id: Option<String> = arg_opt(args, "sessionId", "session_id")?;
            to_val(session_context_anatomy_inner(&source, &path, session_id)?)
        }
        "global_search_cmd" => {
            let query: String = arg_opt(args, "query", "query")?.unwrap_or_default();
            let limit: usize = arg_opt(args, "limit", "limit")?.unwrap_or(16);
            to_val(global_search_inner(state, &query, limit))
        }
        "peek_session_transcript_cmd" => {
            let source: String = arg_req(args, "source", "source")?;
            let path: String = arg_req(args, "path", "path")?;
            let session_id: Option<String> = arg_opt(args, "sessionId", "session_id")?;
            to_val(peek_session_transcript_inner(&source, &path, session_id)?)
        }
        "spotlight_preview_cmd" => {
            let source: String = arg_req(args, "source", "source")?;
            let path: String = arg_req(args, "path", "path")?;
            let session_id: Option<String> = arg_opt(args, "sessionId", "session_id")?;
            let turn_index: Option<usize> = arg_opt(args, "turnIndex", "turn_index")?;
            let file_path: Option<String> = arg_opt(args, "filePath", "file_path")?;
            to_val(spotlight_preview_inner(
                &source, &path, session_id, turn_index, file_path,
            )?)
        }
        "cancel_analysis_cmd" => {
            let guard = state
                .analysis_cancel
                .lock()
                .unwrap_or_else(|e| e.into_inner());
            guard.store(true, Ordering::Relaxed);
            to_val(true)
        }
        "scan_real_projects_cmd" => {
            let since: Option<String> = arg_opt(args, "since", "since")?;
            let until: Option<String> = arg_opt(args, "until", "until")?;
            to_val(scan_real_projects_inner(state, since, until)?)
        }
        "resolve_native_session_cmd" => {
            let source: String = arg_req(args, "source", "source")?;
            let native_id: String = arg_req(args, "nativeId", "native_id")?;
            let native_path: Option<String> = arg_opt(args, "nativePath", "native_path")?;
            to_val(resolve_native_session_inner(&source, &native_id, native_path))
        }
        "load_session_transcript_cmd" => {
            let source: String = arg_req(args, "source", "source")?;
            let path: String = arg_req(args, "path", "path")?;
            let session_id: Option<String> = arg_opt(args, "sessionId", "session_id")?;
            let view: Option<String> = arg_opt(args, "view", "view")?;
            let expand_all: bool = arg_opt(args, "expandAll", "expand_all")?.unwrap_or(false);
            let show_injected: bool =
                arg_opt(args, "showInjected", "show_injected")?.unwrap_or(false);
            to_val(load_session_transcript_inner(
                state,
                &source,
                &path,
                session_id,
                view,
                expand_all,
                show_injected,
            )?)
        }
        "update_transcript_view_cmd" => {
            let view: String = arg_req(args, "view", "view")?;
            let expand_all: bool = arg_opt(args, "expandAll", "expand_all")?.unwrap_or(false);
            let turn_overrides: HashMap<String, bool> =
                arg_opt(args, "turnOverrides", "turn_overrides")?.unwrap_or_default();
            let step_overrides: HashMap<String, bool> =
                arg_opt(args, "stepOverrides", "step_overrides")?.unwrap_or_default();
            let query: Option<String> = arg_opt(args, "query", "query")?;
            let show_injected: bool =
                arg_opt(args, "showInjected", "show_injected")?.unwrap_or(false);
            to_val(update_transcript_view_inner(
                state,
                &view,
                expand_all,
                turn_overrides,
                step_overrides,
                query,
                show_injected,
            )?)
        }
        "read_transcript_content_cmd" => {
            let content_ref: ContentRef = arg_req(args, "contentRef", "content_ref")?;
            let limit: Option<usize> = arg_opt(args, "limit", "limit")?;
            let cap = limit.unwrap_or(transcript::FULL_TEXT_CAP);
            let text = transcript::read_content(Some(&content_ref), cap)
                .ok_or_else(|| "无法读取原始会话内容片段".to_string())?;
            to_val(text)
        }
        "parse_tool_diff_cmd" => {
            let call: transcript::ToolCallBlock = arg_req(args, "call", "call")?;
            let load_full: bool = arg_opt(args, "loadFull", "load_full")?.unwrap_or(true);
            let raw_opt = transcript::build_input_diff(&call, load_full).or_else(|| {
                call.diff.as_ref().and_then(|d| {
                    transcript::read_content(d.full.as_ref(), transcript::FULL_TEXT_CAP)
                })
            });
            let res = raw_opt.map(|raw_diff| {
                let lines = transcript::parse_diff(&raw_diff);
                let new_code = transcript::extract_diff_new_code(&lines);
                ToolDiffDto {
                    raw_diff,
                    lines,
                    new_code,
                }
            });
            to_val(res)
        }
        "export_transcript_markdown_cmd" => {
            let turn_index: Option<usize> = arg_opt(args, "turnIndex", "turn_index")?;
            let include_tools: bool =
                arg_opt(args, "includeTools", "include_tools")?.unwrap_or(true);
            let target_path: Option<String> = arg_opt(args, "targetPath", "target_path")?;
            let tr = {
                let guard = state
                    .loaded_transcript
                    .lock()
                    .unwrap_or_else(|e| e.into_inner());
                guard
                    .clone()
                    .ok_or_else(|| "当前没有已加载的会话转录".to_string())?
            };
            let (filename, content) = match turn_index {
                Some(idx) => {
                    let turn = tr
                        .turns
                        .iter()
                        .find(|t| t.index == idx)
                        .or_else(|| tr.turns.get(idx))
                        .ok_or_else(|| format!("未找到回合 #{idx}"))?;
                    let style = tr.agent_style();
                    let md = transcript::turn_to_markdown(
                        turn,
                        &style,
                        source_display_label(&tr.source),
                        "用户",
                        tr.cwd.as_deref(),
                        include_tools,
                    );
                    let fname = transcript::export_filename(
                        tr.title.as_deref(),
                        &format!("turn-{}", turn.index),
                        "md",
                    );
                    (fname, md)
                }
                None => {
                    let md = transcript::transcript_to_markdown(
                        &tr,
                        include_tools,
                        "用户",
                        None,
                        None,
                    );
                    let fname = transcript::export_filename(
                        tr.title.as_deref(),
                        tr.session_id.as_deref().unwrap_or("transcript"),
                        "md",
                    );
                    (fname, md)
                }
            };
            let mut saved_path = None;
            if let Some(tp) = target_path.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
                fs::write(tp, content.as_bytes()).map_err(|e| format!("写入失败：{e}"))?;
                saved_path = Some(tp.to_string());
            }
            to_val(ExportResultDto {
                filename,
                mime_type: "text/markdown; charset=utf-8".to_string(),
                content,
                saved_path,
            })
        }
        "collect_artifacts_cmd" => to_val(artifacts::collect(None)),
        "read_artifact_preview_cmd" => {
            let path: String = arg_req(args, "path", "path")?;
            let max_bytes: Option<usize> = arg_opt(args, "maxBytes", "max_bytes")?;
            to_val(read_artifact_preview_inner(&path, max_bytes)?)
        }
        "collect_weekly_cmd" => {
            let preset: String = arg_req(args, "preset", "preset")?;
            let workday_only: bool =
                arg_opt(args, "workdayOnly", "workday_only")?.unwrap_or(false);
            let custom_since: Option<String> = arg_opt(args, "customSince", "custom_since")?;
            let custom_until: Option<String> = arg_opt(args, "customUntil", "custom_until")?;
            let source: String =
                arg_opt::<String>(args, "source", "source")?.unwrap_or_else(|| "all".into());
            let (since, until) = if preset == "custom" {
                let s = custom_since
                    .as_deref()
                    .map(str::trim)
                    .filter(|x| !x.is_empty())
                    .ok_or_else(|| "自定义区间缺少起始日期".to_string())?
                    .to_string();
                let u = custom_until
                    .as_deref()
                    .map(str::trim)
                    .filter(|x| !x.is_empty())
                    .ok_or_else(|| "自定义区间缺少结束日期".to_string())?
                    .to_string();
                (s, u)
            } else {
                let (s, u, _) = weekly::resolve_week_range(&preset, None, workday_only);
                (s, u)
            };
            let scope_src = if source.trim().is_empty() {
                "all"
            } else {
                source.trim()
            };
            let agg = weekly::collect_weekly_data(&since, &until, None, scope_src, None);
            let offline_markdown = weekly::generate_offline_markdown(&agg);
            let session_details = weekly::render_session_details(&agg);
            {
                let mut guard = state
                    .cached_weekly
                    .lock()
                    .unwrap_or_else(|e| e.into_inner());
                state.weekly_gen.fetch_add(1, Ordering::SeqCst);
                *guard = Some(agg.clone());
                let mut dguard = state
                    .cached_weekly_digests
                    .lock()
                    .unwrap_or_else(|e| e.into_inner());
                *dguard = None;
            }
            let dedupe_tokens = agg.dedupe_tokens;
            let dedupe_cost = agg.dedupe_cost;
            let dedupe_net_loc = agg.dedupe_net_loc;
            to_val(WeeklyBundleDto {
                aggregate: agg,
                offline_markdown,
                session_details,
                dedupe_tokens,
                dedupe_cost,
                dedupe_net_loc,
            })
        }
        "export_report_cmd" => {
            let kind: String = arg_req(args, "kind", "kind")?;
            let format: String = arg_req(args, "format", "format")?;
            let session_index: Option<usize> = arg_opt(args, "sessionIndex", "session_index")?;
            let overview_rows: Option<Vec<OverviewRow>> =
                arg_opt(args, "overviewRows", "overview_rows")?;
            let target_path: Option<String> = arg_opt(args, "targetPath", "target_path")?;
            to_val(export_report_inner(
                state,
                &kind,
                &format,
                session_index,
                overview_rows,
                target_path,
            )?)
        }
        "preview_delete_cmd" => {
            let project_ref: Option<ProjectRef> = arg_opt(args, "projectRef", "project_ref")?;
            let identities: Vec<SessionIdentity> =
                arg_opt(args, "identities", "identities")?.unwrap_or_default();
            let whole_project: bool =
                arg_opt(args, "wholeProject", "whole_project")?.unwrap_or(false);
            to_val(preview_delete_inner(project_ref, identities, whole_project))
        }
        "execute_delete_cmd" => {
            let project_ref: Option<ProjectRef> = arg_opt(args, "projectRef", "project_ref")?;
            let identities: Vec<SessionIdentity> =
                arg_opt(args, "identities", "identities")?.unwrap_or_default();
            let whole_project: bool =
                arg_opt(args, "wholeProject", "whole_project")?.unwrap_or(false);
            to_val(execute_delete_inner(project_ref, identities, whole_project)?)
        }
        "unhide_session_cmd" => {
            let source: String = arg_req(args, "source", "source")?;
            let key: String = arg_req(args, "key", "key")?;
            hidden_store::unhide_session(&source, &key);
            to_val(hidden_store::all_entries())
        }
        "save_llm_config_cmd" => {
            let cfg: prefs::llm::LlmPrefs = arg_req(args, "cfg", "cfg")?;
            to_val(save_llm_config_inner(cfg)?)
        }
        "test_llm_connection_cmd" => {
            let base_url: String = arg_req(args, "baseUrl", "base_url")?;
            let api_key: String = arg_opt(args, "apiKey", "api_key")?.unwrap_or_default();
            let model: String = arg_req(args, "model", "model")?;
            to_val(test_llm_connection_inner(&base_url, &api_key, &model)?)
        }
        "prepare_llm_request_cmd" => {
            let task: String = arg_req(args, "task", "task")?;
            let session_index: Option<usize> = arg_opt(args, "sessionIndex", "session_index")?;
            let scopes_override: Option<Vec<String>> =
                arg_opt(args, "scopesOverride", "scopes_override")?;
            let dialog_detail_override: Option<String> =
                arg_opt(args, "dialogDetailOverride", "dialog_detail_override")?;
            let input_text: Option<String> = arg_opt(args, "inputText", "input_text")?;
            to_val(prepare_llm_request_inner(
                state,
                &task,
                session_index,
                scopes_override,
                dialog_detail_override,
                input_text,
            )?)
        }
        "execute_confirmed_llm_cmd" => {
            let confirmed: bool = arg_opt(args, "confirmed", "confirmed")?.unwrap_or(false);
            let expected_sha256: Option<String> =
                arg_opt(args, "expectedSha256", "expected_sha256")?;
            let task: String = arg_req(args, "task", "task")?;
            let session_index: Option<usize> = arg_opt(args, "sessionIndex", "session_index")?;
            let scopes_override: Option<Vec<String>> =
                arg_opt(args, "scopesOverride", "scopes_override")?;
            let dialog_detail_override: Option<String> =
                arg_opt(args, "dialogDetailOverride", "dialog_detail_override")?;
            let input_text: Option<String> = arg_opt(args, "inputText", "input_text")?;
            to_val(execute_confirmed_llm_inner(
                state,
                confirmed,
                expected_sha256,
                &task,
                session_index,
                scopes_override,
                dialog_detail_override,
                input_text,
            )?)
        }
        "list_saved_llm_reports_cmd" => to_val(prefs::llm_reports::load()),
        "delete_saved_llm_report_cmd" => {
            let report_id: String = arg_req(args, "reportId", "report_id")?;
            prefs::llm_reports::delete(&report_id).map_err(|e| e.to_string())?;
            to_val(prefs::llm_reports::load())
        }
        "clear_typesafe_cache_cmd" => {
            typesafe_client::cache_clear();
            to_val(true)
        }
        "save_upload_config_cmd" => {
            let url: String = arg_opt(args, "url", "url")?.unwrap_or_default();
            let auth_token: String = arg_opt(args, "authToken", "auth_token")?.unwrap_or_default();
            let detail: bool = arg_opt(args, "detail", "detail")?.unwrap_or(false);
            let auto_upload: bool =
                arg_opt(args, "autoUpload", "auto_upload")?.unwrap_or(false);
            let semantic_consent: bool =
                arg_opt(args, "semanticConsent", "semantic_consent")?.unwrap_or(false);
            to_val(save_upload_config_inner(
                &url,
                &auth_token,
                detail,
                auto_upload,
                semantic_consent,
            ))
        }
        "save_upload_prefs_cmd" => {
            let upload_prefs: prefs::upload_prefs::UploadPrefs =
                arg_req(args, "uploadPrefs", "upload_prefs")?;
            prefs::upload_prefs::save(&upload_prefs).map_err(|e| e.to_string())?;
            to_val(prefs::upload_prefs::load())
        }
        "login_upload_server_cmd" => {
            let server_url: String = arg_req(args, "serverUrl", "server_url")?;
            let username: String = arg_req(args, "username", "username")?;
            let password: String = arg_req(args, "password", "password")?;
            let tok = upload_client::login(&server_url, &username, &password, 20)
                .map_err(|e| e.to_string())?;
            to_val(tok)
        }
        "preview_upload_payload_cmd" => {
            let token: Option<String> = arg_opt(args, "token", "token")?;
            let detail: Option<bool> = arg_opt(args, "detail", "detail")?;
            let semantic_consent: Option<bool> =
                arg_opt(args, "semanticConsent", "semantic_consent")?;
            to_val(preview_upload_payload_inner(
                state,
                token,
                detail,
                semantic_consent,
            )?)
        }
        "execute_upload_cmd" => {
            let confirmed: bool = arg_opt(args, "confirmed", "confirmed")?.unwrap_or(false);
            let expected_sha256: Option<String> =
                arg_opt(args, "expectedSha256", "expected_sha256")?;
            let server_url: Option<String> = arg_opt(args, "serverUrl", "server_url")?;
            let token: Option<String> = arg_opt(args, "token", "token")?;
            let detail: Option<bool> = arg_opt(args, "detail", "detail")?;
            let semantic_consent: Option<bool> =
                arg_opt(args, "semanticConsent", "semantic_consent")?;
            to_val(execute_upload_inner(
                state,
                confirmed,
                expected_sha256,
                server_url,
                token,
                detail,
                semantic_consent,
            )?)
        }
        "check_update_cmd" => {
            let rel = updater::latest_release();
            let mut has_update = false;
            let mut rendered_notes = String::new();
            let mut asset_name = None;
            let mut asset_size = None;
            if let Some(ref r) = rel {
                has_update = updater::is_newer(&r.tag, Some(tcer_core::VERSION));
                rendered_notes = updater::render_notes(&r.notes);
                if let Some(a) = updater::asset_for_current_platform(r) {
                    asset_name = Some(a.name);
                    asset_size = a.size;
                }
            }
            {
                let mut guard = state
                    .cached_release
                    .lock()
                    .unwrap_or_else(|e| e.into_inner());
                *guard = rel.clone();
            }
            to_val(UpdateCheckDto {
                current_version: tcer_core::VERSION.to_string(),
                has_update,
                release: rel,
                rendered_notes,
                platform_asset_name: asset_name,
                platform_asset_size: asset_size,
            })
        }
        "apply_update_cmd" => {
            let rel = {
                let guard = state
                    .cached_release
                    .lock()
                    .unwrap_or_else(|e| e.into_inner());
                guard.clone()
            }
            .or_else(updater::latest_release)
            .ok_or_else(|| "无法获取远端发布版本信息".to_string())?;
            let asset = updater::asset_for_current_platform(&rel)
                .ok_or_else(|| "当前操作系统/架构暂无预编译更新包，请前往 GitHub Releases 下载".to_string())?;
            let dest = updater::download_target()?;
            updater::download::<fn(u64, Option<u64>)>(&asset.download_url, &dest, None)?;
            updater::apply_and_restart(&dest)?;
            std::thread::spawn(|| {
                std::thread::sleep(std::time::Duration::from_millis(250));
                std::process::exit(0);
            });
            to_val(format!("已下载 {}，正在退出并重启 TCER…", rel.tag))
        }
        "save_ui_prefs_cmd" => {
            let patch: Map<String, Value> = arg_req(args, "patch", "patch")?;
            to_val(save_ui_prefs_inner(patch))
        }
        "save_exported_file_cmd" => {
            let filename: String = arg_req(args, "filename", "filename")?;
            let content: String = arg_req(args, "content", "content")?;
            to_val(save_exported_file_inner(&filename, &content)?)
        }
        other => Err(format!("未知的桌面 IPC 命令：{other}")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tcer_core::models::{SessionMeta, TokenUsage};

    #[test]
    fn refresh_keeps_open_reader_and_rejects_superseded_results() {
        let state = DesktopState::default();
        let active = Arc::new(Transcript::default());
        *state.loaded_transcript.lock().unwrap() = Some(active.clone());
        let analysis = ProjectAnalysis {
            project_hash: "current".into(),
            reports: vec![],
            aggregate: SessionReport::default(),
            code_dir: None,
            n_sessions: 0,
            n_subagents: 0,
            n_killed_subagents: 0,
            source: "codex".into(),
            plane: SourcePlane::NativeHarness,
            project_ref: None,
        };
        let request = state.analysis_cancel.lock().unwrap().clone();
        publish_analysis(&state, &request, "current".into(), analysis.clone()).unwrap();
        let cached = state.workspace_cache.lock().unwrap().get_and_touch("current").unwrap();
        assert!(Arc::ptr_eq(state.last_analysis.lock().unwrap().as_ref().unwrap(), &cached));
        let mut stale = analysis;
        stale.project_hash = "stale".into();
        assert!(publish_analysis(&state, &Arc::new(AtomicBool::new(false)), "current".into(), stale).is_err());
        assert_eq!(state.last_analysis.lock().unwrap().as_ref().unwrap().project_hash, "current");
        assert!(Arc::ptr_eq(state.loaded_transcript.lock().unwrap().as_ref().unwrap(), &active));
        update_transcript_view_inner(&state, "all", false, HashMap::new(), HashMap::new(), None, false)
            .expect("refresh should not discard the open reader");
    }

    #[test]
    fn sidebar_sessions_match_opening_the_project_in_the_same_window() {
        let root = std::env::temp_dir().join(format!("tcer-sidebar-{}", std::process::id()));
        let dir = root.join("projects").join("demo");
        fs::create_dir_all(&dir).unwrap();
        for (sid, day) in [("older", "01"), ("target", "10")] {
            let prompt = json!({
                "type": "user", "sessionId": sid,
                "timestamp": format!("2026-01-{day}T12:00:00Z"),
                "message": { "role": "user", "content": "检查侧栏" },
            });
            let reply = json!({
                "type": "assistant", "sessionId": sid,
                "timestamp": format!("2026-01-{day}T12:01:00Z"),
                "message": { "role": "assistant", "id": sid, "model": "claude-sonnet-4-6",
                    "content": [{"type":"text", "text":"done"}],
                    "usage": { "input_tokens": 20, "output_tokens": 4 } },
            });
            fs::write(dir.join(format!("{sid}.jsonl")), format!("{prompt}\n{reply}\n")).unwrap();
        }
        let project = ProjectRef {
            source: "claude".into(),
            key: "demo".into(),
            display_name: "demo".into(),
            path: Some(dir.clone()),
            cwd: None,
            session_paths: Vec::new(),
            config_root: Some(root.clone()),
        };
        let since = Some("2026-01-06");
        let rows = sidebar_sessions_inner(&project, since, None).unwrap();
        let opened = analyze::analyze_project(&project.key, &AnalyzeOptions {
            source: &project.source, project_ref: Some(&project), since, ..Default::default()
        }).unwrap();
        for sid in ["older", "target"] {
            fs::remove_file(dir.join(format!("{sid}.jsonl"))).unwrap();
        }
        fs::remove_dir(&dir).unwrap();
        fs::remove_dir(root.join("projects")).unwrap();
        fs::remove_dir(root).unwrap();

        assert_eq!(rows.len(), 1);
        assert_eq!(rows.len(), opened.reports.len());
        assert_eq!(rows[0].meta.session_id.as_deref(), Some("target"));
        assert_eq!(rows[0].meta, opened.reports[0].meta);
        assert_eq!(rows[0].models, opened.reports[0].usage.models);
        assert!(rows[0].models.contains("claude-sonnet-4-6"));
    }

    #[test]
    fn live_poll_tracks_log_changes_but_ignores_workspace_writes() {
        let dir = std::env::temp_dir().join(format!("tcer-poll-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        let log = dir.join("run.jsonl");
        let unrelated = dir.join("code.rs");
        fs::write(&log, "{}").unwrap();
        let refs = [ProjectRef {
            source: "codex".into(), key: "test".into(), display_name: "test".into(),
            path: Some(dir.clone()), cwd: None, session_paths: vec![log.clone()], config_root: None,
        }];
        let before = poll_live_telemetry_inner(&refs);
        fs::write(&unrelated, "fn main() {}").unwrap();
        assert_eq!(before.fingerprint, poll_live_telemetry_inner(&refs).fingerprint);
        fs::write(&log, "{}\n{}").unwrap();
        assert_ne!(before.fingerprint, poll_live_telemetry_inner(&refs).fingerprint);
        fs::remove_file(log).unwrap();
        fs::remove_file(unrelated).unwrap();
        fs::remove_dir(dir).unwrap();
    }

    #[test]
    fn live_poll_checks_claude_subagents_and_only_own_antigravity_databases() {
        let dir = std::env::temp_dir().join(format!("tcer-poll-nested-{}", std::process::id()));
        let child = dir.join("main").join("subagents");
        fs::create_dir_all(&child).unwrap();
        let agent = child.join("agent.jsonl");
        let db = dir.join("a.db");
        fs::write(&db, "data").unwrap();
        fs::write(&agent, "{}").unwrap();
        let mut project = ProjectRef {
            source: "claude".into(), key: "test".into(), display_name: "test".into(),
            path: Some(dir.clone()), cwd: None, session_paths: vec![], config_root: None,
        };
        let tick = |p: &ProjectRef| poll_live_telemetry_inner(std::slice::from_ref(p)).fingerprint;
        let first = tick(&project);
        fs::write(&agent, "{}\n{}").unwrap();
        assert_ne!(first, tick(&project));
        project.source = "antigravity".into();
        project.session_paths.push(db);
        let second = tick(&project);
        fs::write(dir.join("b.db"), "other").unwrap();
        assert_eq!(second, tick(&project));
        fs::write(dir.join("a.db-wal"), "frame").unwrap();
        assert_ne!(second, tick(&project));
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn shared_storage_directory_does_not_identify_a_project() {
        let r = ProjectRef {
            source: "antigravity".into(),
            key: "a".into(),
            display_name: "a".into(),
            cwd: None,
            path: Some("conversations".into()),
            session_paths: vec!["conversations/a.db".into()],
            config_root: None,
        };
        assert!(project_contains_session_path(&r, Path::new("conversations/a.db")));
        assert!(!project_contains_session_path(&r, Path::new("conversations/b.db")));
    }

    #[test]
    fn test_bootstrap_bundle_excludes_devin_and_separates_two_planes() {
        let bundle = bootstrap_bundle_inner();
        assert_eq!(bundle.native_sources.len(), 6);
        assert!(
            bundle
                .native_sources
                .iter()
                .all(|s| s.id != "devin" && s.plane == SourcePlane::NativeHarness)
        );
        assert_eq!(bundle.orchestration_sources.len(), 1);
        assert_eq!(bundle.orchestration_sources[0].id, "t3");
        assert_eq!(
            bundle.orchestration_sources[0].plane,
            SourcePlane::OrchestrationFlow
        );
        assert_eq!(bundle.schema.groups.len(), 6);
        assert!(!bundle.schema.model_groups.is_empty());
    }

    #[test]
    fn test_outbound_llm_and_upload_hard_confirmation_sha256_and_artifact_gates() {
        let state = DesktopState::default();
        let err = execute_confirmed_llm_inner(
            &state,
            false,
            None,
            "convergence",
            None,
            None,
            None,
            None,
        )
        .expect_err("unconfirmed outbound LLM call must be rejected");
        assert!(err.contains("confirmed=true"));

        let up_err = execute_upload_inner(
            &state,
            false,
            None,
            Some("http://127.0.0.1:9".into()),
            None,
            Some(true),
            Some(false),
        )
        .expect_err("unconfirmed upload call must be rejected");
        assert!(up_err.contains("confirmed=true"));

        // Artifact root containment must reject arbitrary system files outside brain/plans roots
        if Path::new("/etc/hosts").is_file() {
            let art_err = read_artifact_preview_inner("/etc/hosts", Some(4096))
                .expect_err("/etc/hosts must be rejected by artifact root containment");
            assert!(art_err.contains("安全拦截"));
        }
    }

    #[test]
    fn missing_preview_digests_are_rejected_before_resolving_payloads() {
        let state = DesktopState::default();
        for digest in [None, Some(" ".to_owned())] {
            let err = execute_confirmed_llm_inner(
                &state, true, digest.clone(), "weekly", None, None, None, None,
            )
            .unwrap_err();
            assert!(err.contains("缺少外发预览摘要"));
            let err = execute_upload_inner(&state, true, digest, None, None, None, None)
                .unwrap_err();
            assert!(err.contains("缺少上传预览摘要"));
        }
    }

    #[test]
    fn session_extension_profiles_do_not_leak_between_sessions() {
        let mut first = SessionReport::default();
        first.usage.tool_variants.insert("Skill:review".into(), 2);
        first.usage.mcp_calls_by_attr.insert("docs".into(), 3);
        let mut second = SessionReport::default();
        second.usage.tool_variants.insert("Agent:research".into(), 1);
        let schema = metric_defs::schema_bundle();
        let first = wrap_report_envelope(first, &schema, true).tool_profile.unwrap();
        let second = wrap_report_envelope(second, &schema, true).tool_profile.unwrap();
        assert_eq!(first.skills, vec![("review".into(), 2)]);
        assert_eq!(first.mcp, vec![("docs".into(), 3)]);
        assert!(first.agents.is_empty());
        assert_eq!(second.agents, vec![("research".into(), 1)]);
        assert!(second.skills.is_empty() && second.mcp.is_empty());
    }

    #[test]
    fn test_metering_badge_exact_vs_lower_bound_vs_unmetered() {
        let mut rep = SessionReport::default();
        rep.usage.assistant_msgs = 3;
        rep.usage.empty_usage_skipped = 3;
        let b1 = compute_metering_badge(&rep);
        assert_eq!(b1.kind, "unmetered");

        rep.usage.input_tokens = 1200;
        rep.usage.output_tokens = 400;
        rep.usage.partial_usage_turns = 1;
        rep.cost = 0.42;
        let b2 = compute_metering_badge(&rep);
        assert_eq!(b2.kind, "lower_bound");
        assert!(b2.label.contains("0.42"));

        rep.usage.partial_usage_turns = 0;
        let b3 = compute_metering_badge(&rep);
        assert_eq!(b3.kind, "exact");

        rep.meta.source = "t3".into();
        assert_eq!(compute_metering_badge(&rep).kind, "lower_bound");
        rep.usage = TokenUsage { empty_usage_skipped: 2, ..Default::default() };
        rep.cost = 0.0;
        let env = wrap_report_envelope(rep, &metric_defs::schema_bundle(), false);
        assert_eq!(env.metering_badge.kind, "unmetered");
        assert_eq!(env.display_values["cost"], "不适用");
        assert_eq!(env.raw_values["total_tokens"], None);
        let stats = compute_project_analytics(&[env]);
        assert!(!stats.distributions.contains_key("cost"));
        assert!(!stats.distributions.contains_key("tokens"));
    }

    #[test]
    fn test_report_envelope_export_jev_pass2_and_upload_sha256_parity() {
        let mut u = TokenUsage {
            input_tokens: 5000,
            output_tokens: 1000,
            assistant_msgs: 2,
            user_msgs: 1,
            ..Default::default()
        };
        u.models.insert("claude-sonnet-4-6".into());
        u.bucket("claude-sonnet-4-6").add(5000, 0, 0, 1000, 0);
        let rep = metrics::compute(
            SessionMeta {
                source: "claude".into(),
                session_id: Some("sess-1".into()),
                title: Some("测试会话".into()),
                ..Default::default()
            },
            u,
            Some(50),
            &metrics::ComputeOptions {
                code_added: Some(60),
                code_deleted: Some(10),
                ..Default::default()
            },
        );

        let schema = metric_defs::schema_bundle();
        let env = wrap_report_envelope(rep.clone(), &schema, true);
        assert_eq!(
            env.display_values.get("net_loc").map(String::as_str),
            Some("50")
        );

        let state = DesktopState::default();
        {
            let mut g = state.last_analysis.lock().unwrap();
            *g = Some(Arc::new(ProjectAnalysis {
                project_hash: "demo".into(),
                reports: vec![rep.clone()],
                aggregate: rep,
                code_dir: None,
                n_sessions: 1,
                n_subagents: 0,
                n_killed_subagents: 0,
                source: "claude".into(),
                plane: SourcePlane::NativeHarness,
                project_ref: None,
            }));
        }

        let html_export =
            export_report_inner(&state, "project", "html", None, None, None).expect("html export");
        assert!(html_export.content.contains("<!DOCTYPE html>") || html_export.content.contains("<html"));
        let prep = prepare_llm_request_inner(&state, "convergence", Some(0), None, None, None)
            .expect("offline prepare");
        assert!(prep.estimated_tokens > 0);
        assert_eq!(prep.payload_sha256.len(), 64);
        assert!(prep.user_payload.contains("[会话指标]"));

        // Mismatched expected_sha256 must be blocked before touching any network client
        let sha_err = execute_confirmed_llm_inner(
            &state,
            true,
            Some("0000000000000000000000000000000000000000000000000000000000000000".into()),
            "convergence",
            Some(0),
            None,
            None,
            None,
        )
        .expect_err("mismatched LLM payload sha256 must be rejected");
        assert!(sha_err.contains("摘要与预览不一致"));

        let prep_jev = prepare_llm_request_inner(&state, "jev_cascade", Some(0), None, None, None)
            .expect("jev prepare");
        assert!(prep_jev.user_payload.contains("pass2_candidate_state"));
        assert!(prep_jev.user_payload.contains("pass2_candidate_questions"));

        // A large detailed upload must remain inspectable, including the final session.
        {
            let mut guard = state.last_analysis.lock().unwrap();
            let analysis = Arc::make_mut(guard.as_mut().unwrap());
            analysis.reports = vec![analysis.reports[0].clone(); 12];
            analysis.n_sessions = analysis.reports.len();
        }
        let up_prev = preview_upload_payload_inner(&state, None, Some(true), Some(false))
            .expect("upload preview");
        assert_eq!(up_prev.payload_sha256.len(), 64);
        assert_eq!(up_prev.payload_preview.len(), up_prev.payload_bytes);
        assert!(up_prev.payload_bytes > 4000);
        let preview: Value = serde_json::from_str(&up_prev.payload_preview).expect("complete JSON");
        assert_eq!(preview["sessions"].as_array().unwrap().len(), 12);
        let up_sha_err = execute_upload_inner(
            &state,
            true,
            Some("ffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffff".into()),
            Some("http://127.0.0.1:9".into()),
            None,
            Some(true),
            Some(false),
        )
        .expect_err("mismatched upload payload sha256 must be rejected");
        assert!(up_sha_err.contains("摘要与预览不一致"));
    }

    #[test]
    fn test_out_of_order_hex_subagents_match_chronological_parent_calls() {
        let tmp_dir = std::env::temp_dir().join(format!(
            "tcer_sub_hex_order_test_{}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&tmp_dir);
        let sub_dir = tmp_dir.join("sess-order").join("subagents");
        fs::create_dir_all(&sub_dir).expect("create subagent dir");

        let parent_path = tmp_dir.join("sess-order.jsonl");
        // Alphabetically: agent-00 (empty) < agent-aa (2nd call, Plan) < agent-zz (1st call, Explore)
        let sub_empty = sub_dir.join("agent-00.jsonl");
        let sub_second = sub_dir.join("agent-aa.jsonl");
        let sub_first = sub_dir.join("agent-zz.jsonl");

        let parent_lines = [
            json!({
                "type": "user",
                "uuid": "u1",
                "sessionId": "sess-order",
                "timestamp": "2026-12-25T10:00:00Z",
                "message": {"role": "user", "content": "第一轮先派探索子代理"}
            }),
            json!({
                "type": "assistant",
                "uuid": "a1",
                "timestamp": "2026-12-25T10:00:02Z",
                "message": {
                    "id": "m1",
                    "role": "assistant",
                    "model": "claude-opus-4-6",
                    "usage": {"input_tokens": 1000, "output_tokens": 100},
                    "content": [
                        {"type": "tool_use", "id": "tu_1", "name": "Agent", "input": {"subagent_type": "Explore", "description": "第一轮探索核心模块", "prompt": "扫描 crates/tcer-core"}}
                    ]
                }
            }),
            json!({
                "type": "user",
                "uuid": "u2",
                "sessionId": "sess-order",
                "timestamp": "2026-12-25T10:00:20Z",
                "message": {"role": "user", "content": "第二轮派规划子代理"}
            }),
            json!({
                "type": "assistant",
                "uuid": "a2",
                "timestamp": "2026-12-25T10:00:22Z",
                "message": {
                    "id": "m2",
                    "role": "assistant",
                    "model": "claude-opus-4-6",
                    "usage": {"input_tokens": 1200, "output_tokens": 120},
                    "content": [
                        {"type": "tool_use", "id": "tu_2", "name": "Agent", "input": {"subagent_type": "Plan", "description": "第二轮设计修复方案", "prompt": "制定全栈修复蓝图"}}
                    ]
                }
            }),
        ];
        fs::write(
            &parent_path,
            parent_lines
                .iter()
                .map(|v| serde_json::to_string(v).unwrap())
                .collect::<Vec<_>>()
                .join("\n")
                + "\n",
        )
        .unwrap();
        fs::write(&sub_empty, "").unwrap();
        fs::write(
            &sub_first,
            [
                json!({"type": "user", "timestamp": "2026-12-25T10:00:03Z", "message": {"role": "user", "content": "扫描 crates/tcer-core"}}),
                json!({"type": "assistant", "timestamp": "2026-12-25T10:00:09Z", "message": {"id": "sf1", "role": "assistant", "model": "claude-haiku-4-5", "usage": {"input_tokens": 500, "output_tokens": 80}, "content": [{"type": "text", "text": "扫描完毕"}]}}),
            ]
            .iter()
            .map(|v| serde_json::to_string(v).unwrap())
            .collect::<Vec<_>>()
            .join("\n")
                + "\n",
        )
        .unwrap();
        fs::write(
            &sub_second,
            [
                json!({"type": "user", "timestamp": "2026-12-25T10:00:24Z", "message": {"role": "user", "content": "制定全栈修复蓝图"}}),
                json!({"type": "assistant", "timestamp": "2026-12-25T10:00:35Z", "message": {"id": "ss1", "role": "assistant", "model": "claude-sonnet-4-6", "usage": {"input_tokens": 800, "output_tokens": 160}, "content": [{"type": "text", "text": "蓝图完成"}]}}),
            ]
            .iter()
            .map(|v| serde_json::to_string(v).unwrap())
            .collect::<Vec<_>>()
            .join("\n")
                + "\n",
        )
        .unwrap();

        let subs = list_session_subagents_inner(
            "claude",
            &parent_path.to_string_lossy(),
            Some("sess-order".into()),
        );
        assert_eq!(subs.len(), 2, "empty agent-00.jsonl must be filtered before pairing");
        assert!(subs[0].path.ends_with("agent-zz.jsonl"));
        assert_eq!(subs[0].agent_type.as_deref(), Some("Explore"));
        assert_eq!(subs[0].parent_turn_index, Some(1));
        assert!(subs[1].path.ends_with("agent-aa.jsonl"));
        assert_eq!(subs[1].agent_type.as_deref(), Some("Plan"));
        assert_eq!(subs[1].parent_turn_index, Some(2));

        let _ = fs::remove_dir_all(&tmp_dir);
    }

    #[test]
    fn test_economics_percentiles_and_simpson_safe_cohorts() {
        use tcer_core::models::TurnStat;
        let schema = metric_defs::schema_bundle();
        let make_env = |sid: &str, ts: i64, cache_read: i64, net_loc: i64, errs: i64| {
            let mut u = TokenUsage {
                input_tokens: 10_000,
                cache_creation_input_tokens: 5_000,
                cache_read_input_tokens: cache_read,
                output_tokens: 2_000,
                assistant_msgs: 3,
                user_msgs: 2,
                started_at: Some(ts),
                ended_at: Some(ts + 60_000),
                tool_errors: errs,
                turn_stats: vec![TurnStat {
                    turn: 0,
                    ts: Some(ts),
                    input_tokens: 10_000,
                    cache_write: 5_000,
                    cache_read,
                    output_tokens: 2_000,
                    duration_ms: Some(1500),
                    tool_calls: 2,
                    errors: errs,
                    model: "claude-sonnet-4-6".into(),
                    user_turn: Some(1),
                }],
                ..Default::default()
            };
            u.models.insert("claude-sonnet-4-6".into());
            u.bucket("claude-sonnet-4-6")
                .add(10_000, 5_000, cache_read, 2_000, 0);
            let rep = metrics::compute(
                SessionMeta {
                    source: "claude".into(),
                    session_id: Some(sid.into()),
                    ..Default::default()
                },
                u,
                Some(net_loc),
                &metrics::ComputeOptions {
                    code_added: Some(net_loc.max(0)),
                    code_deleted: Some(0),
                    ..Default::default()
                },
            );
            wrap_report_envelope(rep, &schema, true)
        };

        let s1 = make_env("s1", 1_000_000, 100_000, 120, 0);
        let s2 = make_env("s2", 2_000_000, 200_000, 240, 0);
        let s3 = make_env("s3", 3_000_000, 300_000, 0, 1);
        let s4 = make_env("s4", 4_000_000, 400_000, 400, 0);

        // High cache_read produces positive cache net savings and exact turn cost conservation
        assert!(s1.economics.cache_net_savings_usd > 0.2);
        assert_eq!(s1.economics.turn_costs_usd.len(), 1);
        assert!((s1.economics.turn_costs_usd[0] - s1.report.cost).abs() < 1e-9);
        assert!(s3.economics.anomaly_flags.contains(&"tool_error".to_string()));
        assert_eq!(s1.economics.inferred_task_category, "code_creation");
        assert_eq!(s3.economics.inferred_task_category, "non_coding");

        let analytics = compute_project_analytics(&[s1.clone(), s2.clone(), s3.clone(), s4.clone()]);
        assert_eq!(analytics.anomaly_session_count, 1);
        assert_eq!(analytics.task_cohorts.len(), 2);
        let cost_dist = analytics.distributions.get("cost").expect("cost dist");
        assert_eq!(cost_dist.count, 4);
        assert!(cost_dist.p25 <= cost_dist.p50 && cost_dist.p50 <= cost_dist.p90);
        assert!(analytics.recent_vs_prior_cost_pct.is_some());

        // Verify Simpson-safe Σnet_loc / ΣMT across all cohorts sums identically
        let sum_cohort_cost: f64 = analytics.task_cohorts.iter().map(|c| c.total_cost).sum();
        let total_cost = s1.report.cost + s2.report.cost + s3.report.cost + s4.report.cost;
        assert!((sum_cohort_cost - total_cost).abs() < 1e-9);
    }

    #[test]
    fn test_1h_cache_turn_cost_conservation_forensics_and_model_roi() {
        use tcer_core::models::{ToolOp, TurnStat};
        let schema = metric_defs::schema_bundle();
        let mut u = TokenUsage {
            input_tokens: 4_000,
            cache_creation_input_tokens: 100_000,
            cache_write_1h_tokens: 100_000,
            cache_read_input_tokens: 200_000,
            output_tokens: 6_000,
            assistant_msgs: 2,
            user_msgs: 1,
            compaction_count: 1,
            compaction_turns: vec![1],
            tool_ops: vec![
                ToolOp::new(0, "Read", "src/lib.rs"),
                ToolOp::new(0, "Edit", "src/lib.rs"),
                ToolOp::new(1, "Edit", "src/blind.rs"),
                ToolOp::new(1, "Bash", ""),
            ],
            turn_stats: vec![
                TurnStat {
                    turn: 0,
                    ts: Some(1_000_000),
                    input_tokens: 2_000,
                    cache_write: 20_000,
                    cache_read: 160_000,
                    output_tokens: 3_000,
                    duration_ms: Some(1200),
                    tool_calls: 2,
                    errors: 0,
                    model: "claude-opus-4-6".into(),
                    user_turn: Some(1),
                },
                TurnStat {
                    turn: 1,
                    ts: Some(1_050_000),
                    input_tokens: 2_000,
                    cache_write: 80_000,
                    cache_read: 40_000,
                    output_tokens: 3_000,
                    duration_ms: Some(1400),
                    tool_calls: 2,
                    errors: 1,
                    model: "claude-opus-4-6".into(),
                    user_turn: Some(1),
                },
            ],
            ..Default::default()
        };
        u.models.insert("claude-opus-4-6".into());
        u.bucket("claude-opus-4-6")
            .add(4_000, 100_000, 200_000, 6_000, 100_000);
        u.tool_calls.insert("Read".into(), 1);
        u.tool_calls.insert("Edit".into(), 2);
        u.tool_calls.insert("Bash".into(), 1);
        u.tool_errors_by_tool.insert("Bash".into(), 1);

        let rep = metrics::compute(
            SessionMeta {
                source: "claude".into(),
                session_id: Some("opus-1h".into()),
                ..Default::default()
            },
            u,
            Some(80),
            &metrics::ComputeOptions {
                code_added: Some(90),
                code_deleted: Some(10),
                ..Default::default()
            },
        );
        let env = wrap_report_envelope(rep.clone(), &schema, true);
        let sum_turn_costs: f64 = env.economics.turn_costs_usd.iter().sum();
        assert!(
            env.economics.cache_1h_premium_usd > 0.30,
            "1h cache premium must be tracked"
        );
        assert!(
            (sum_turn_costs - env.report.cost).abs() < 1e-9,
            "turn_costs_usd must conserve 100% of report.cost including 1h premium: {sum_turn_costs} vs {}",
            env.report.cost
        );
        assert_eq!(env.forensics.cache_invalidations.len(), 1);
        assert_eq!(env.forensics.cache_invalidations[0].cause, "compaction");
        assert_eq!(env.forensics.workflow_discipline.read_first_files, 1);
        assert_eq!(env.forensics.workflow_discipline.write_edit_files, 2);
        assert_eq!(
            env.forensics.workflow_discipline.blind_touched_files,
            vec!["src/blind.rs".to_string()]
        );

        let mcs = metrics::compare_models(&[rep.clone()]);
        assert_eq!(mcs.len(), 1);
        let mrow = wrap_model_row_with_reports(mcs.into_iter().next().unwrap(), &schema, &[rep]);
        assert_eq!(mrow.vendor, "Anthropic");
        assert_eq!(mrow.turn_count, 2);
        assert_eq!(mrow.turn_tool_calls, 4);
        assert_eq!(mrow.turn_tool_errors, 1);
        assert!((mrow.cache_1h_share_pct.unwrap_or(0.0) - 100.0).abs() < 1e-9);

        let nav = resolve_native_session_inner("claudeAgent_default", "nonexistent-uuid-xyz", None);
        assert_eq!(nav.source, "claude");
        assert_eq!(nav.source_label, "Claude Code");
    }

    #[test]
    fn test_cross_day_time_rule_writer_and_live_fingerprint() {
        let schema = metric_defs::schema_bundle();
        // 1. Cross-day span includes MM-DD date prefix, while same-day stays HH:MM
        let base_ms: i64 = 1_766_230_000_000; // fixed epoch
        let mut u_same = TokenUsage {
            input_tokens: 1000,
            output_tokens: 500,
            assistant_msgs: 2,
            started_at: Some(base_ms),
            ended_at: Some(base_ms + 60_000),
            ..Default::default()
        };
        u_same.models.insert("claude-sonnet-4-6".into());
        let rep_same = metrics::compute(
            SessionMeta {
                source: "claude".into(),
                ..Default::default()
            },
            u_same,
            Some(10),
            &metrics::ComputeOptions::default(),
        );
        let env_same = wrap_report_envelope(rep_same, &schema, true);
        assert_eq!(env_same.display_values.get("started").unwrap().len(), 5);

        let mut u_cross = TokenUsage {
            input_tokens: 1000,
            output_tokens: 500,
            assistant_msgs: 2,
            started_at: Some(base_ms),
            ended_at: Some(base_ms + 4 * 86_400_000), // +4 days
            ..Default::default()
        };
        u_cross.models.insert("claude-sonnet-4-6".into());
        let rep_cross = metrics::compute(
            SessionMeta {
                source: "claude".into(),
                ..Default::default()
            },
            u_cross,
            Some(10),
            &metrics::ComputeOptions::default(),
        );
        let env_cross = wrap_report_envelope(rep_cross, &schema, false);
        assert!(
            env_cross.display_values.get("started").unwrap().contains('-'),
            "multi-day aggregate must include date prefix in started"
        );
        assert!(
            env_cross.display_values.get("last_time").unwrap().contains('-'),
            "multi-day aggregate must include date prefix in last_time"
        );

        // 2. Local rule preview, traversal rejection, confirmed gate, idempotent dedup, & live fingerprint
        let tmp_dir = std::env::temp_dir().join(format!(
            "tcer_rule_test_{}_{}",
            std::process::id(),
            base_ms
        ));
        let _ = fs::remove_dir_all(&tmp_dir);
        fs::create_dir_all(&tmp_dir).expect("create temp rule dir");
        let dir_str = tmp_dir.to_string_lossy().into_owned();

        assert!(preview_project_rule_inner(&dir_str, "../evil.md", "## 先读后改\n- rule").is_err());
        assert!(
            apply_project_rule_inner(&dir_str, "CLAUDE.md", "## 先读后改\n- 先读", false).is_err()
        );

        let prev1 =
            preview_project_rule_inner(&dir_str, "CLAUDE.md", "## 先读后改\n- 修改前先 Read")
                .expect("preview new CLAUDE.md");
        assert!(!prev1.exists);
        assert!(!prev1.already_present);
        assert_eq!(prev1.added_sections, vec!["先读后改".to_string()]);

        let pref_watch = ProjectRef {
            source: "claude".into(),
            key: "rule-test".into(),
            display_name: "rule-test".into(),
            path: Some(tmp_dir.clone()),
            cwd: Some(dir_str.clone()),
            config_root: None,
            session_paths: Vec::new(),
        };
        let tick_before = poll_live_telemetry_inner(std::slice::from_ref(&pref_watch));

        let app1 =
            apply_project_rule_inner(&dir_str, "CLAUDE.md", "## 先读后改\n- 修改前先 Read", true)
                .expect("apply new CLAUDE.md");
        assert!(app1.created_new);
        assert!(!app1.already_present);

        let tick_after = poll_live_telemetry_inner(std::slice::from_ref(&pref_watch));
        assert_ne!(
            tick_before.fingerprint, tick_after.fingerprint,
            "stat fingerprint must detect new/modified file without content read"
        );

        // Second preview of identical section heading must detect `already_present`
        let prev2 =
            preview_project_rule_inner(&dir_str, "CLAUDE.md", "## 先读后改\n- 修改前先 Read")
                .expect("preview duplicate rule");
        assert!(prev2.exists);
        assert!(prev2.already_present);

        let _ = fs::remove_dir_all(&tmp_dir);
    }

    #[test]
    fn test_subagent_forensics_context_anatomy_and_period_comparison() {
        use serde_json::json;
        let tmp_dir = std::env::temp_dir().join(format!(
            "tcer_sub_anatomy_test_{}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&tmp_dir);
        let sub_dir = tmp_dir.join("sess-parent-1").join("subagents");
        fs::create_dir_all(&sub_dir).expect("create subagent dir");

        let parent_path = tmp_dir.join("sess-parent-1.jsonl");
        let sub_path = sub_dir.join("agent-explore-1.jsonl");

        let big_stdout = "warning: noisy test log line 1234567890\n".repeat(45);
        let parent_lines = [
            json!({
                "type": "user",
                "uuid": "u1",
                "sessionId": "sess-parent-1",
                "cwd": "/workspace/TCER",
                "timestamp": "2026-12-25T10:00:00Z",
                "message": {"role": "user", "content": "请派子代理检查架构并跑一次全量测试"}
            }),
            json!({
                "type": "assistant",
                "uuid": "a1",
                "timestamp": "2026-12-25T10:00:03Z",
                "message": {
                    "id": "mp1",
                    "role": "assistant",
                    "model": "claude-opus-4-6",
                    "usage": {"input_tokens": 2500, "cache_read_input_tokens": 8000, "output_tokens": 220},
                    "content": [
                        {"type": "tool_use", "id": "tu_agent", "name": "Agent", "input": {"subagent_type": "Explore", "description": "架构依赖普查", "prompt": "扫描 crates/tcer-core 模块"}},
                        {"type": "tool_use", "id": "tu_bash", "name": "Bash", "input": {"command": "cargo test --workspace"}}
                    ]
                }
            }),
            json!({
                "type": "user",
                "timestamp": "2026-12-25T10:00:12Z",
                "message": {
                    "role": "user",
                    "content": [
                        {"type": "tool_result", "tool_use_id": "tu_agent", "content": "子代理已完成扫描"},
                        {"type": "tool_result", "tool_use_id": "tu_bash", "content": big_stdout}
                    ]
                }
            }),
            json!({
                "type": "assistant",
                "uuid": "a2",
                "timestamp": "2026-12-25T10:00:16Z",
                "message": {
                    "id": "mp2",
                    "role": "assistant",
                    "model": "claude-opus-4-6",
                    "usage": {"input_tokens": 4200, "cache_read_input_tokens": 10000, "output_tokens": 180},
                    "content": [{"type": "text", "text": "已完成架构检查与测试验证。"}]
                }
            }),
        ];

        let sub_lines = [
            json!({
                "type": "user",
                "uuid": "su1",
                "sessionId": "agent-explore-1",
                "cwd": "/workspace/TCER",
                "timestamp": "2026-12-25T10:00:04Z",
                "message": {"role": "user", "content": "<system-reminder>subagent</system-reminder>扫描 crates/tcer-core 模块"}
            }),
            json!({
                "type": "assistant",
                "uuid": "sa1",
                "timestamp": "2026-12-25T10:00:08Z",
                "message": {
                    "id": "ms1",
                    "role": "assistant",
                    "model": "claude-haiku-4-5",
                    "usage": {"input_tokens": 900, "cache_read_input_tokens": 3100, "output_tokens": 150},
                    "content": [{"type": "text", "text": "已核查 tcer-core 共 24 个核心模块。"}]
                }
            }),
        ];

        fs::write(
            &parent_path,
            parent_lines
                .iter()
                .map(|v| serde_json::to_string(v).unwrap())
                .collect::<Vec<_>>()
                .join("\n")
                + "\n",
        )
        .unwrap();
        fs::write(
            &sub_path,
            sub_lines
                .iter()
                .map(|v| serde_json::to_string(v).unwrap())
                .collect::<Vec<_>>()
                .join("\n")
                + "\n",
        )
        .unwrap();

        let parent_str = parent_path.to_string_lossy().into_owned();
        let subs = list_session_subagents_inner("claude", &parent_str, Some("sess-parent-1".into()));
        assert_eq!(subs.len(), 1);
        assert_eq!(subs[0].total_tokens, 4150);
        assert_eq!(subs[0].agent_type.as_deref(), Some("Explore"));
        assert_eq!(subs[0].parent_turn_index, Some(1));
        assert!(subs[0].parent_step_id.is_some());

        // Verify loading subagent transcript directly shows ONLY subagent's own 4150 tokens (not folded parent!)
        let st = DesktopState::default();
        let sub_bundle = load_session_transcript_inner(
            &st,
            "claude",
            &subs[0].path,
            subs[0].session_id.clone(),
            None,
            true,
            false,
        )
        .expect("load subagent transcript");
        assert_eq!(sub_bundle.transcript.total_tokens, Some(4150));
        assert!(!sub_bundle.rows.is_empty());

        // Verify stateless `peek_session_transcript_inner` loads parent without clobbering `st.loaded_transcript`
        let peeked =
            peek_session_transcript_inner("claude", &parent_str, Some("sess-parent-1".into()))
                .expect("peek parent transcript");
        assert_eq!(peeked.transcript.turns.len(), 1);
        let active_tr = st.loaded_transcript.lock().unwrap().clone().unwrap();
        assert_eq!(active_tr.session_id.as_deref(), Some("agent-explore-1"));

        // Verify stateless `spotlight_preview_inner` extracts prompt, turn count, and subagent call count
        let spot = spotlight_preview_inner(
            "claude",
            &parent_str,
            Some("sess-parent-1".into()),
            Some(1),
            None,
        )
        .expect("spotlight preview");
        assert_eq!(spot.turn_count, 1);
        assert_eq!(spot.subagent_calls, 1);
        assert!(spot
            .first_prompt
            .as_deref()
            .unwrap_or("")
            .contains("派子代理"));

        // Verify Context Bloat Anatomy finds the noisy Bash command output culprit
        let anatomy =
            session_context_anatomy_inner("claude", &parent_str, Some("sess-parent-1".into()))
                .expect("compute context bloat anatomy");
        assert!(anatomy.peak_context_tokens >= 14_200);
        assert_eq!(anatomy.categories.len(), 4);
        assert!(!anatomy.culprits.is_empty());
        assert_eq!(anatomy.culprits[0].category, "命令输出载荷");
        assert_eq!(anatomy.culprits[0].turn_index, 1);

        // Verify PeriodComparison window math (7-day window -> previous 7-day window)
        let mut agg = SessionReport::default();
        agg.cost = 2.50;
        agg.net_loc = Some(180);
        let pc = compute_period_comparison(&[], &agg, 5, Some("2026-12-19"), Some("2026-12-25"))
            .expect("compute 7-day period comparison");
        assert_eq!(pc.window_days, 7);
        assert_eq!(pc.prev_since, "2026-12-12");
        assert_eq!(pc.prev_until, "2026-12-18");
        assert_eq!(pc.sessions_delta, 5);

        let _ = fs::remove_dir_all(&tmp_dir);
    }

    #[test]
    fn test_save_ui_prefs_inner_8_threads_concurrent_preserves_all_keys() {
        let tmp_dir = std::env::temp_dir().join(format!(
            "tcer_ui_prefs_conc_test_{}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&tmp_dir);
        fs::create_dir_all(&tmp_dir).expect("create temp prefs dir");

        struct PrefsEnvGuard {
            prev: Option<std::ffi::OsString>,
            tmp: PathBuf,
        }
        impl Drop for PrefsEnvGuard {
            fn drop(&mut self) {
                unsafe {
                    if let Some(ref v) = self.prev {
                        std::env::set_var("TCER_PREFS_DIR", v);
                    } else {
                        std::env::remove_var("TCER_PREFS_DIR");
                    }
                }
                tcer_core::app_dirs::reset_cache();
                let _ = fs::remove_dir_all(&self.tmp);
            }
        }

        let prev = std::env::var_os("TCER_PREFS_DIR");
        unsafe {
            std::env::set_var("TCER_PREFS_DIR", &tmp_dir);
        }
        tcer_core::app_dirs::reset_cache();
        let _env_guard = PrefsEnvGuard {
            prev,
            tmp: tmp_dir.clone(),
        };

        // Seed an existing key before concurrent writes
        let mut seed = Map::new();
        seed.insert("sidebar_width".into(), json!(284));
        save_ui_prefs_inner(seed);

        let barrier = Arc::new(std::sync::Barrier::new(8));
        let mut handles = Vec::new();
        for idx in 0..8usize {
            let b = Arc::clone(&barrier);
            handles.push(std::thread::spawn(move || {
                b.wait();
                for round in 0..4usize {
                    let mut patch = Map::new();
                    patch.insert(format!("worker_key_{idx}_{round}"), json!(idx * 100 + round));
                    save_ui_prefs_inner(patch);
                }
            }));
        }
        for h in handles {
            h.join().expect("worker thread must not panic");
        }

        let final_prefs = prefs::ui::load();
        assert_eq!(
            final_prefs.get("sidebar_width").and_then(Value::as_i64),
            Some(284)
        );
        for idx in 0..8usize {
            for round in 0..4usize {
                let k = format!("worker_key_{idx}_{round}");
                assert_eq!(
                    final_prefs.get(&k).and_then(Value::as_u64),
                    Some((idx * 100 + round) as u64),
                    "concurrent save_ui_prefs_inner lost key {k}"
                );
            }
        }
    }

    #[test]
    fn test_workspace_cache_true_lru_evicts_oldest_accessed_and_keeps_activated() {
        let state = DesktopState::default();
        let make_ref = |idx: usize| ProjectRef {
            source: "claude".into(),
            key: format!("proj-{idx}"),
            display_name: format!("proj-{idx}"),
            path: None,
            cwd: None,
            config_root: None,
            session_paths: Vec::new(),
        };
        let make_analysis = |idx: usize| ProjectAnalysis {
            project_hash: format!("proj-{idx}"),
            reports: Vec::new(),
            aggregate: SessionReport::default(),
            code_dir: None,
            n_sessions: idx,
            n_subagents: 0,
            n_killed_subagents: 0,
            source: "claude".into(),
            plane: SourcePlane::NativeHarness,
            project_ref: Some(make_ref(idx)),
        };

        // Fill cache to exact capacity (0..32)
        for idx in 0..WORKSPACE_CACHE_CAPACITY {
            let pref = make_ref(idx);
            let key = workspace_cache_key(std::slice::from_ref(&pref), None, None);
            store_workspace_cache(&state, key, Arc::new(make_analysis(idx)));
        }

        // Touch proj-0 via activate_cached_workspace_inner so it becomes most recently used
        assert!(activate_cached_workspace_inner(
            &state,
            vec![make_ref(0)],
            None,
            None
        ));
        assert_eq!(
            state
                .last_analysis
                .lock()
                .unwrap()
                .as_ref()
                .map(|a| a.project_hash.as_str()),
            Some("proj-0")
        );

        // Insert proj-32 -> must evict proj-1 (oldest untouched), NOT proj-0
        let pref_32 = make_ref(32);
        let key_32 = workspace_cache_key(std::slice::from_ref(&pref_32), None, None);
        store_workspace_cache(&state, key_32, Arc::new(make_analysis(32)));

        let key_0 = workspace_cache_key(&[make_ref(0)], None, None);
        let key_1 = workspace_cache_key(&[make_ref(1)], None, None);
        let key_2 = workspace_cache_key(&[make_ref(2)], None, None);
        {
            let cache = state.workspace_cache.lock().unwrap();
            assert_eq!(cache.len(), WORKSPACE_CACHE_CAPACITY);
            assert!(cache.contains_key(&key_0), "recently activated proj-0 must be retained");
            assert!(!cache.contains_key(&key_1), "least recently used proj-1 must be evicted");
            assert!(cache.contains_key(&key_2), "proj-2 must still be cached");
        }

        // Insert proj-33 -> must evict proj-2 next while keeping proj-0
        let pref_33 = make_ref(33);
        let key_33 = workspace_cache_key(std::slice::from_ref(&pref_33), None, None);
        store_workspace_cache(&state, key_33, Arc::new(make_analysis(33)));
        {
            let cache = state.workspace_cache.lock().unwrap();
            assert!(cache.contains_key(&key_0), "proj-0 must remain cached");
            assert!(!cache.contains_key(&key_2), "proj-2 must be evicted second");
        }
        let snapshot = active_snapshot(&state).unwrap();
        let reader = Arc::new(Transcript::default());
        *state.loaded_transcript.lock().unwrap() = Some(Arc::clone(&reader));
        release_idle_caches(&state);
        assert_eq!(state.workspace_cache.lock().unwrap().len(), IDLE_WORKSPACE_CAPACITY);
        assert!(Arc::ptr_eq(&snapshot, &active_snapshot(&state).unwrap()));
        assert!(Arc::ptr_eq(&reader, state.loaded_transcript.lock().unwrap().as_ref().unwrap()));
    }

    #[test]
    fn test_save_exported_file_non_overwriting_numbered_copies() {
        let tmp_dir = std::env::temp_dir().join(format!(
            "tcer_export_non_overwrite_test_{}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&tmp_dir);
        fs::create_dir_all(&tmp_dir).expect("create temp export dir");

        let p0 = save_exported_file_to_dir(&tmp_dir, "report.html", "v0").expect("first export");
        let p1 = save_exported_file_to_dir(&tmp_dir, "report.html", "v1").expect("second export");
        let p2 = save_exported_file_to_dir(&tmp_dir, "report.html", "v2").expect("third export");

        assert_eq!(p0.file_name().and_then(|n| n.to_str()), Some("report.html"));
        assert_eq!(
            p1.file_name().and_then(|n| n.to_str()),
            Some("report (1).html")
        );
        assert_eq!(
            p2.file_name().and_then(|n| n.to_str()),
            Some("report (2).html")
        );
        assert_eq!(fs::read_to_string(&p0).unwrap(), "v0");
        assert_eq!(fs::read_to_string(&p1).unwrap(), "v1");
        assert_eq!(fs::read_to_string(&p2).unwrap(), "v2");

        // Extensionless file should also append (1) cleanly
        let e0 = save_exported_file_to_dir(&tmp_dir, "SUMMARY", "s0").expect("no-ext 0");
        let e1 = save_exported_file_to_dir(&tmp_dir, "SUMMARY", "s1").expect("no-ext 1");
        assert_eq!(e0.file_name().and_then(|n| n.to_str()), Some("SUMMARY"));
        assert_eq!(e1.file_name().and_then(|n| n.to_str()), Some("SUMMARY (1)"));
        assert_eq!(fs::read_to_string(&e0).unwrap(), "s0");
        assert_eq!(fs::read_to_string(&e1).unwrap(), "s1");

        // No stray temporary files should remain
        let leftover_tmps: Vec<_> = fs::read_dir(&tmp_dir)
            .unwrap()
            .filter_map(Result::ok)
            .filter(|e| e.file_name().to_string_lossy().ends_with(".tmp"))
            .collect();
        assert!(leftover_tmps.is_empty(), "atomic export must leave no .tmp files");

        let _ = fs::remove_dir_all(&tmp_dir);
    }
}

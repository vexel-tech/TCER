/**
 * Strongly-typed data contracts mirrored 1:1 with Rust `tcer-core` & `tcer-desktop`.
 *
 * Two-Plane Architecture:
 * - `NativeSource` (6 direct execution harnesses: Claude Code, Codex, OpenCode, Oh My Pi, Pi, Antigravity)
 * - `OrchestrationSource` (Meta-orchestration control-plane workflows: T3 Code)
 * Devin has been removed from local data sources.
 */

export type NativeSource =
  | "claude"
  | "codex"
  | "opencode"
  | "omp"
  | "pi"
  | "antigravity";

export type OrchestrationSource = "t3";

export type DataSource = NativeSource | OrchestrationSource | string;

export type SourcePlane = "native_harness" | "orchestration_flow";

export interface SourceDescriptorDto {
  id: string;
  label: string;
  plane: SourcePlane;
  subtitle: string;
}

export interface MetricDef {
  key: string;
  name: string;
  unit: string;
  tip: string;
  level: "basic" | "compound" | string;
  sentiment: "" | "up" | "down" | string;
  fmt: string;
  additive: boolean;
}

export interface MetricSubgroup {
  name: string;
  metrics: MetricDef[];
}

export interface MetricGroup {
  id: string;
  name: string;
  metrics: MetricDef[];
  subgroups: MetricSubgroup[] | null;
}

export interface ConceptNote {
  name: string;
  explanation: string;
  level: "basic" | "compound" | string;
}

export interface MetricSchemaBundle {
  groups: MetricGroup[];
  model_groups: MetricGroup[];
  concept_notes: ConceptNote[];
  featured_keys: string[];
  approx_keys: string[];
  source_labels: Record<string, string>;
  native_sources: string[];
  orchestration_sources: string[];
  unsupported_label: string;
}

export interface ProjectRef {
  source: string;
  key: string;
  display_name: string;
  cwd: string | null;
  path: string | null;
  session_paths: string[];
  config_root: string | null;
}

export interface ProjectEntryDto {
  project_ref: ProjectRef;
  has_sessions: boolean;
  latest_activity_ms: number | null;
  plane: SourcePlane;
  source_label: string;
  icon_key?: string;
  workspace_key?: string;
  workspace_display?: string;
  approx_sessions?: number;
}

export interface ModelUsage {
  input_tokens: number;
  cache_creation_input_tokens: number;
  cache_read_input_tokens: number;
  output_tokens: number;
  cache_write_1h_tokens: number;
}

export interface ToolOp {
  turn: number;
  tool: string;
  path: string;
}

export interface TurnStat {
  turn: number;
  ts: number | null;
  input_tokens: number;
  cache_write: number;
  cache_read: number;
  output_tokens: number;
  duration_ms: number | null;
  tool_calls: number;
  errors: number;
  model: string;
  user_turn: number | null;
}

export interface TokenUsage {
  input_tokens: number;
  cache_creation_input_tokens: number;
  cache_read_input_tokens: number;
  output_tokens: number;
  cache_write_1h_tokens: number;
  models: string[];
  per_model: Record<string, ModelUsage>;
  assistant_msgs: number;
  empty_usage_skipped: number;
  partial_usage_turns: number;
  unattributed_input_tokens: number;
  unattributed_output_tokens: number;
  started_at: number | null;
  ended_at: number | null;
  tool_calls: Record<string, number>;
  tool_variants: Record<string, number>;
  session_duration_ms: number | null;
  user_msgs: number;
  tool_errors: number;
  tool_errors_by_tool: Record<string, number>;
  thinking_count: number;
  tool_ops: ToolOp[];
  turn_stats: TurnStat[];
  user_message_texts: string[];
  reasoning_output_tokens: number;
  model_context_window: number | null;
  peak_input_tokens: number;
  time_to_first_token_ms: number | null;
  task_count: number;
  completed_task_count: number;
  aborted_task_count: number;
  compaction_count: number;
  compaction_event_count: number;
  compaction_discarded_tokens: number;
  compaction_pre_tokens_max: number;
  compaction_duration_ms_total: number;
  compaction_triggers: Record<string, number>;
  compaction_turns: number[];
  turn_net_locs: [number, number, number][];
  slash_command_count: number;
  correction_msg_count: number;
  first_prompt_chars: number;
  mcp_calls_by_attr: Record<string, number>;
  reported_cost_usd: number | null;
  est_gen_output_tokens: number;
  est_gen_duration_ms: number;
}

export interface NativeExecutionRef {
  native_id: string;
  driver: string;
  strength: string;
  kind: "thread" | "task" | string;
  provider_instance_id: string;
}

export interface OrchestrationUnit {
  unit_id: string;
  title: string | null;
  status: string;
  origin: string;
  provider_instance_id: string;
  provider_key: string;
  driver: string;
  model: string;
  depth: number;
  started_at: number | null;
  completed_at: number | null;
  cost_usd: number | null;
  input_tokens: number;
  cache_creation_input_tokens: number;
  cache_read_input_tokens: number;
  output_tokens: number;
  assistant_turns: number;
  partial_usage_turns: number;
  empty_usage_skipped: number;
  unattributed_input_tokens: number;
  unattributed_output_tokens: number;
  native_ref: NativeExecutionRef | null;
}

export interface OrchestrationInfo {
  provider_chain: string[];
  units: OrchestrationUnit[];
  native_refs: NativeExecutionRef[];
}

export interface ExecutionReconciliation {
  key: string;
  native_id: string;
  source: string;
  status:
    | "consistent"
    | "native_detailed"
    | "native_covering"
    | "divergent"
    | "native_missing"
    | "native_authoritative"
    | string;
  note: string;
  t3_tokens: number;
  native_tokens: number;
  t3_cost_usd: number | null;
  native_cost_usd: number | null;
  t3_loc_added: number;
  t3_loc_deleted: number;
  native_loc_added: number;
  native_loc_deleted: number;
  loc_status: "consistent" | "divergent" | "unknown" | string;
  loc_overlap_added: number;
  loc_overlap_deleted: number;
  loc_matched_events: number;
  t3_user_msgs: number;
  native_user_msgs: number;
  user_msg_overlap: number;
  native_path: string | null;
}

export interface ReconciliationLedger {
  t3_only: number;
  native_only: number;
  duplicate_t3: number;
  conflict: number;
}

export interface SessionMeta {
  session_id: string | null;
  cwd: string | null;
  title: string | null;
  path: string;
  is_subagent: boolean;
  entrypoint: string | null;
  source: DataSource;
  cli_version: string | null;
  model_provider: string | null;
  thread_source: string | null;
  git_branch: string | null;
  git_commit: string | null;
  git_repository: string | null;
  approval_policy: string | null;
  sandbox_policy: string | null;
  permission_profile: string | null;
  collaboration_mode: string | null;
  reasoning_effort: string | null;
}

export interface SessionReport {
  meta: SessionMeta;
  usage: TokenUsage;
  chr: number | null;
  io_ratio: number | null;
  cost: number;
  cost_per_mt: number | null;
  net_loc: number | null;
  tcer: number | null;
  cpe: number | null;
  code_added: number | null;
  code_deleted: number | null;
  code_reworked: number | null;
  subagent_count: number;
  killed_subagent_count: number;
  subagent_names: string[];
  orchestration: OrchestrationInfo | null;
  reconciliation: ExecutionReconciliation[];
  churn_ratio: number | null;
  unseen_writes: number;
  session_duration_minutes: number | null;
  active_duration_minutes: number | null;
  read_write_ratio: number | null;
  edit_ratio: number | null;
  exploration_ratio: number | null;
  subagent_density: number | null;
  cache_efficiency: number | null;
  high_churn_file_count: number;
  high_churn_details: Record<string, number> | null;
  first_pass_file_ratio: number | null;
  test_loc_ratio: number | null;
  doc_loc_ratio: number | null;
  tool_error_rate: number | null;
  files_touched: number;
  files_touched_details: Record<string, number> | null;
  thinking_count: number;
  search_edit_ratio: number | null;
  read_before_write: number | null;
  edit_verify_ratio: number | null;
  first_edit_turn: number | null;
  bash_ratio: number | null;
  retry_loop_count: number;
  retry_loop_max_len: number;
  turn_cost_max_share: number | null;
  turn_cost_spike_turn: number | null;
  cache_invalidation_events: number;
  ai_active_ratio: number | null;
  user_gap_median_min: number | null;
  efficiency_decay_ratio: number | null;
  time_to_first_token_sec: number | null;
  context_window_used_ratio: number | null;
  est_output_tps: number | null;
  output_tps: number | null;
}

export interface ModelComparison {
  model_id: string;
  display_name: string;
  input_tokens: number;
  output_tokens: number;
  cache_creation_tokens: number;
  cache_read_tokens: number;
  cache_write_1h_tokens: number;
  cost: number;
  session_count: number;
  cache_hit_ratio: number | null;
  tokens_per_dollar: number | null;
  code_per_dollar: number | null;
  token_share: number;
  cost_share: number;
  net_loc_per_session: number | null;
  tool_error_rate: number | null;
  exploration_ratio: number | null;
  edit_ratio: number | null;
  read_write_ratio: number | null;
  churn_ratio: number | null;
  read_before_write: number | null;
  files_per_session: number | null;
  solo_session_count: number;
  mixed_only: boolean;
}

export interface Insight {
  kind: "good" | "drag" | "cost" | "tip" | string;
  title: string;
  evidence: string;
  action: string;
  metric: string;
}

export interface ClaudeMdSuggestion {
  rule: string;
  evidence: string;
  metric: string;
}

export interface Recommendation {
  title: string;
  why: string;
  prompt: string;
}

export interface ActivityOverview {
  n_sessions: number;
  task_type_dist: [string, number][];
  top_tools: [string, number][];
  peak_hours?: [number, number][];
  time_of_day?: [string, number][];
  size_dist?: [string, number][];
  total_net_loc?: number;
  total_tool_calls?: number;
}

export interface FileHotspot {
  path: string;
  sessions: number;
  ops: number;
  churn_sessions: number;
  last_touched: number | null;
}

export interface ModelSwitchStats {
  single_model_sessions: number;
  switch_sessions: number;
  switch_count: number;
  delegations: number;
  escalations: number;
}

export interface CrossSourceModelCell {
  source: string;
  n: number;
  tcer: number | null;
  cpe: number | null;
  pbar: number | null;
  chr: number | null;
  score?: number | null;
  net_loc: number | null;
  tools_per_100loc: number | null;
}

export interface CrossSourceModelRow {
  model: string;
  label: string;
  tokens: number;
  sources: CrossSourceModelCell[];
}

export interface ToolProfile {
  skills: [string, number][];
  agents: [string, number][];
  mcp: [string, number][];
  skills_sessions: number;
  mcp_sessions: number;
}

export interface MeteringBadgeDto {
  kind: "exact" | "lower_bound" | "unmetered" | string;
  label: string;
  detail: string;
}

export interface EconomicsSummaryDto {
  uncached_cost_usd: number;
  cache_net_savings_usd: number;
  cache_savings_pct: number | null;
  cost_per_prompt_usd: number | null;
  tokens_per_net_loc: number | null;
  turn_costs_usd: number[];
  inferred_task_category: string;
  size_bucket: string;
  anomaly_flags: string[];
}

export interface CacheInvalidationEventDto {
  turn: number;
  cause?: "compaction" | "model_switch" | "ttl_idle_expiry" | "prefix_mutation" | string;
  root_cause?: string;
  cache_write_tokens?: number;
  prev_cache_read_tokens?: number;
  penalty_usd?: number;
  idle_gap_ms?: number | null;
  model?: string;
}

export interface SegmentStatDto {
  index?: number;
  label?: string;
  start_turn?: number;
  end_turn?: number;
  tokens: number;
  added: number;
  deleted: number;
  compactions?: number;
  tcer?: number | null;
}

export interface CompactionImpactDto {
  turn: number;
  pre_prompt_tokens?: number;
  post_prompt_tokens?: number;
  shrink_pct?: number | null;
  rebuild_cost_usd?: number;
  pre_tcer?: number | null;
  post_tcer?: number | null;
}

export interface RetrySpanDto {
  start_turn: number;
  end_turn: number;
  tool: string;
  path?: string;
  run_len: number;
}

export interface ToolReliabilityRowDto {
  tool: string;
  calls: number;
  errors: number;
  error_rate?: number | null;
}

export interface WorkflowDisciplineDto {
  retry_spans?: RetrySpanDto[];
  read_first_files?: number;
  write_edit_files?: number;
  blind_touched_files?: string[];
  searches_with_edit?: number;
  total_searches?: number;
  edits_with_verify?: number;
  total_edits?: number;
  edit_calls?: number;
  write_calls?: number;
  tool_reliability?: ToolReliabilityRowDto[];
}

export interface SessionForensicsDto {
  cache_invalidations?: CacheInvalidationEventDto[];
  segments?: SegmentStatDto[];
  compaction_impacts?: CompactionImpactDto[];
  workflow?: WorkflowDisciplineDto;
  retry_spans?: RetrySpanDto[];
}

export interface SubagentBreakdownDto {
  main_tokens: number;
  subagent_tokens: number;
  subagent_token_share_pct?: number;
  main_cost_usd: number;
  subagent_cost_usd: number;
  subagent_cost_share_pct?: number;
  subagent_count?: number;
  killed_subagent_count?: number;
}

export interface T3OriginLinkDto {
  t3_project_key: string;
  t3_thread_id: string;
  t3_title?: string | null;
  unit_id?: string | null;
}

export interface OrchestrationDriverShareDto {
  driver: string;
  tokens: number;
  cost_usd?: number | null;
  unit_count?: number;
  share_pct?: number;
}

export interface OrchestrationAnalyticsDto {
  parent_unit_ids?: Record<string, string | null>;
  root_direct_tokens?: number;
  delegated_tokens?: number;
  parallel_speedup_ratio?: number | null;
  wall_span_ms?: number | null;
  sum_unit_duration_ms?: number | null;
  driver_shares?: OrchestrationDriverShareDto[];
  exact_tokens?: number;
  unattributed_tokens?: number;
  exact_share_pct?: number | null;
}

export interface ModelRatesDto {
  input: number;
  output: number;
  cache_read: number;
  cache_write: number;
}

export interface ModelTransitionDto {
  from_model: string;
  from_label?: string;
  to_model: string;
  to_label?: string;
  count: number;
  kind?: "delegation" | "escalation" | "lateral" | string;
}

export interface DistributionStatsDto {
  count: number;
  min: number;
  p25: number;
  p50: number;
  p75: number;
  p90: number;
  max: number;
  mean: number;
}

export interface CohortRowDto {
  key: string;
  label: string;
  session_count: number;
  total_cost: number;
  cost_share_pct: number;
  total_tokens: number;
  net_loc: number;
  loc_share_pct: number;
  p50_cost: number | null;
  p90_cost: number | null;
  cache_net_savings_usd: number;
  agg_tcer: number | null;
  agg_cpe: number | null;
  agg_chr: number | null;
  agg_churn: number | null;
}

export interface ProjectAnalyticsDto {
  distributions: Record<string, DistributionStatsDto>;
  recent_vs_prior_cost_pct: number | null;
  recent_vs_prior_tcer_pct: number | null;
  recent_vs_prior_chr_pp: number | null;
  task_cohorts: CohortRowDto[];
  scale_cohorts: CohortRowDto[];
  health_cohorts: CohortRowDto[];
  anomaly_session_count: number;
  model_transitions?: ModelTransitionDto[];
  tool_reliability?: ToolReliabilityRowDto[];
  subagent_cohorts?: CohortRowDto[];
  workflow_funnel?: WorkflowDisciplineDto;
}

export interface ReportEnvelopeDto {
  report: SessionReport;
  display_values: Record<string, string>;
  raw_values: Record<string, number | null>;
  insights: Insight[];
  metering_badge: MeteringBadgeDto;
  economics?: EconomicsSummaryDto;
  tool_profile?: ToolProfile;
  forensics?: SessionForensicsDto | null;
  subagent_breakdown?: SubagentBreakdownDto | null;
  t3_origin?: T3OriginLinkDto | null;
  orchestration_analytics?: OrchestrationAnalyticsDto | null;
}

export interface ModelRowDto {
  comparison: ModelComparison;
  display_values: Record<string, string>;
  raw_values: Record<string, number | null>;
  vendor?: string;
  canonical_key?: string | null;
  pricing_note?: string | null;
  is_default_fallback?: boolean;
  rates?: ModelRatesDto;
  uncached_cost_usd?: number;
  cache_net_savings_usd?: number;
  cache_savings_pct?: number | null;
  effective_cost_per_mt?: number | null;
  cache_1h_share_pct?: number | null;
  turn_count?: number;
  mixed_session_count?: number;
  turn_tool_calls?: number;
  turn_tool_errors?: number;
  turn_tool_error_rate?: number | null;
  authoritative_output_tps?: number | null;
}

export interface AnalyzedProjectDto {
  project_hash: string;
  source: string;
  source_label: string;
  icon_key?: string;
  plane: SourcePlane;
  project_ref: ProjectRef | null;
  code_dir: string | null;
  n_sessions: number;
  n_subagents: number;
  n_killed_subagents: number;
  aggregate: ReportEnvelopeDto;
  sessions: ReportEnvelopeDto[];
  models: ModelRowDto[];
  cross_source_models: CrossSourceModelRow[];
  file_hotspots: FileHotspot[];
  model_switch_stats: ModelSwitchStats;
  tool_profile: ToolProfile;
  project_insights: Insight[];
  activity_overview: ActivityOverview;
  claude_md_suggestions: ClaudeMdSuggestion[];
  feature_suggestions: Recommendation[];
  horizon_suggestions: Recommendation[];
  reconciliation_ledger: ReconciliationLedger | null;
  analytics?: ProjectAnalyticsDto;
  member_refs?: ProjectRef[];
  active_sources?: string[];
  insight_session_matches?: Record<string, number[]>;
  period_comparison?: PeriodComparisonDto | null;
}

export interface PeriodComparisonDto {
  window_days: number;
  prev_since: string;
  prev_until: string;
  prev_sessions: number;
  prev_cost_usd: number;
  prev_tokens: number;
  prev_net_loc: number;
  prev_tcer: number | null;
  prev_chr_pct: number | null;
  prev_rework_pct: number | null;
  cost_delta_pct: number | null;
  net_loc_delta_pct: number | null;
  tcer_delta_pct: number | null;
  chr_delta_pt: number | null;
  sessions_delta: number;
}

export interface SubagentEntryDto {
  id: string;
  label: string;
  agent_type: string | null;
  source: string;
  path: string;
  session_id: string | null;
  model: string | null;
  turns: number;
  tool_calls: number;
  tool_errors: number;
  total_tokens: number;
  cost_usd: number;
  net_loc: number;
  duration_ms: number | null;
  started_at: number | null;
  ended_at?: number | null;
  parent_turn_index?: number | null;
  parent_step_id?: string | null;
  is_killed: boolean;
  prompt_preview: string | null;
}

export interface ContextCategoryShareDto {
  key: string;
  label: string;
  color: string;
  payload_chars: number;
  est_tokens: number;
  share_pct: number;
}

export interface ContextCulpritDto {
  turn_index: number;
  step_id: string | null;
  category: string;
  title: string;
  detail: string;
  payload_chars: number;
  line_count: number;
  impact_tokens: number;
  share_pct: number;
  turn_cost_usd: number;
  advice: string;
}

export interface ContextBloatAnatomyDto {
  peak_context_tokens: number;
  peak_turn: number;
  total_fresh_input_tokens: number;
  cache_read_tokens: number;
  cache_write_tokens: number;
  compaction_count: number;
  compaction_rebuild_cost_usd: number;
  categories: ContextCategoryShareDto[];
  culprits: ContextCulpritDto[];
}

export interface GlobalWorkspaceHitDto {
  workspace_key: string;
  display_name: string;
  cwd: string | null;
  plane: SourcePlane;
  primary_ref: ProjectRef;
  member_refs: ProjectRef[];
  sources: string[];
  icon_keys: string[];
  session_count: number;
  latest_activity_ms: number | null;
}

export interface GlobalSessionHitDto {
  source: string;
  icon_key: string;
  plane: SourcePlane;
  workspace_name: string;
  project_ref: ProjectRef;
  session_id: string | null;
  path: string;
  title: string;
  model: string | null;
  cost_usd: number;
  net_loc: number;
  total_tokens: number;
  display_values: Record<string, string>;
  metering_badge: MeteringBadgeDto;
  ended_at: number | null;
  match_kind: string;
  match_snippet: string | null;
}

export interface GlobalFileHitDto {
  file_path: string;
  turn_index: number;
  tool: string;
  source: string;
  icon_key: string;
  plane: SourcePlane;
  workspace_name: string;
  project_ref: ProjectRef;
  session_id: string | null;
  session_path: string;
  session_title: string;
  cost_usd: number;
}

export interface GlobalSearchResultsDto {
  workspaces: GlobalWorkspaceHitDto[];
  sessions: GlobalSessionHitDto[];
  files: GlobalFileHitDto[];
}

export interface SpotlightPreviewDto {
  first_prompt: string | null;
  target_turn_prompt: string | null;
  turn_count: number;
  tool_calls: number;
  tool_errors: number;
  subagent_calls: number;
  added_lines: number;
  removed_lines: number;
  touched_files: string[];
  resume_cli: string | null;
  diff_file: string | null;
  diff_lines: DiffLine[];
}

/* Two-Plane RealProjects Rollup */
export interface PlaneAggregateMetrics {
  n: number;
  requests: number;
  user_msgs: number;
  tokens: number;
  cost: number;
  net: number;
  tcer: number | null;
  cpe: number | null;
  chr: number | null;
  cache_read_tokens?: number;
  total_input_tokens?: number;
}

export interface OrchestrationPlaneSummary {
  t3_tasks: number;
  raw_tokens: number;
  raw_cost: number;
  raw_net: number;
  residual_tokens: number;
  residual_cost: number;
  residual_net: number;
  dedupe_tokens: number;
  dedupe_cost: number;
  dedupe_loc: number;
  dedupe_user_msgs: number;
  linked_visible_executions: number;
  t3_only_executions: number;
  conflict_tokens: number;
}

export interface RealProjectTotals {
  n: number;
  tasks: number;
  executions: number;
  t3_tasks: number;
  native_tasks: number;
  visible_executions: number;
  linked_visible_executions: number;
  t3_only_executions: number;
  tokens: number;
  cost: number;
  net: number;
  requests: number;
  user_msgs: number;
  tcer: number | null;
  cpe: number | null;
  chr: number | null;
  dedupe_tokens: number;
  dedupe_cost: number;
  dedupe_linked: number;
  dedupe_loc: number;
  dedupe_loc_linked: number;
  dedupe_user_msgs: number;
  cache_read_tokens?: number;
  total_input_tokens?: number;
}

export interface RealProjectRefRow {
  source: string;
  plane: SourcePlane;
  label: string;
  sub: string;
  n: number;
  requests: number;
  user_msgs: number;
  tokens: number;
  cost: number;
  net: number;
  tcer: number | null;
  cpe: number | null;
  chr: number | null;
}

export interface RealProjectSummaryRow {
  key: string;
  display: string;
  refs: RealProjectRefRow[];
  native_totals: PlaneAggregateMetrics;
  orchestration: OrchestrationPlaneSummary;
  totals: RealProjectTotals;
}

/* Transcript & Diff Types */
export type ContentRef = Record<string, unknown>;

export interface DiffLine {
  type?: "file" | "gap" | "hunk" | "add" | "del" | "context" | "meta" | string;
  line_type?: "hunk" | "add" | "del" | "context" | "meta" | string;
  kind?: "hunk" | "add" | "del" | "ctx" | "context" | "meta" | string;
  path?: string;
  old_no?: number | null;
  new_no?: number | null;
  old_lineno?: number | null;
  new_lineno?: number | null;
  text: string;
}

export interface ToolCallBlock {
  id: string;
  raw_name: string;
  kind: string;
  title: string;
  detail: string | null;
  server: string | null;
  input_preview: string;
  input_total_len: number;
  input_full: ContentRef | null;
  diff: {
    files: { path: string; op: string; added: number; removed: number }[];
    added: number;
    removed: number;
    full: ContentRef | null;
  } | null;
  by_user: boolean;
}

export interface ToolResultBlock {
  call_id: string;
  status: string;
  preview: string;
  total_len: number;
  line_count: number;
  truncated: boolean;
  full: ContentRef | null;
  exit_code: number | null;
  duration_ms: number | null;
  saved_path: string | null;
}

export interface ToolStep {
  id: string;
  message_index: number;
  call: ToolCallBlock | null;
  result: ToolResultBlock | null;
  status: string;
  cost: { tokens: number | null; cost_usd: number | null } | null;
}

export interface ThinkingBlockDto {
  text: string;
  summary: string | null;
  redacted: boolean;
  duration_ms: number | null;
  full: ContentRef | null;
}

export type TranscriptStep =
  | ({ kind: "tool" } & ToolStep)
  | {
      kind: "thinking";
      id: string;
      block?: ThinkingBlockDto;
      summary?: string | null;
      text?: string;
      redacted?: boolean;
      duration_ms?: number | null;
      full?: ContentRef | null;
    }
  | { kind: "note"; id: string; text: string }
  | {
      kind: "merged";
      id: string;
      merge_kind: string;
      children: ToolStep[];
      server: string | null;
      status: string;
    }
  | {
      kind: "event";
      id: string;
      block: { kind: string; text: string | null; url: string | null; full: ContentRef | null };
      body: string | null;
    }
  | {
      kind: "image";
      id: string;
      image?: { media_type: string; path: string | null; alt: string | null };
      media_type?: string;
      path?: string | null;
    };

export interface TurnSummary {
  tool_count: number;
  failure_count: number;
  added_lines: number;
  removed_lines: number;
  duration_ms: number | null;
  tokens: number | null;
  cost_usd: number | null;
  headline?: string;
}

export interface Turn {
  key: string;
  index: number;
  question: { message_index: number; text: string; ts: number | null } | null;
  steps: TranscriptStep[];
  final_reply: {
    message_index: number;
    text: string;
    ts: number | null;
    model: string | null;
  } | null;
  aborted: boolean;
  ts: number | null;
  end_ts: number | null;
  summary: TurnSummary | null;
}

export type TranscriptRow =
  | { kind: "question"; key: string; turn: number; message_index: number; force_expanded: boolean }
  | {
      kind: "timeline";
      key: string;
      turn: number;
      summary: TurnSummary;
      expanded: boolean;
      hidden_failures: number;
      no_final: boolean;
      aborted: boolean;
      text: string;
    }
  | {
      kind: "step";
      key: string;
      turn: number;
      step: TranscriptStep;
      depth: number;
      expanded: boolean;
      preview_lines: number;
      pinned: boolean;
    }
  | { kind: "final"; key: string; turn: number; message_index: number; force_expanded: boolean }
  | {
      kind: "event";
      key: string;
      turn: number;
      event_id: string;
      block: { kind: string; text: string | null; url: string | null };
      body: string | null;
    }
  | { kind: "injected"; key: string; turn: number; message_index: number }
  | { kind: "turn_divider"; key: string; turn: number };

export interface TurnIndexEntry {
  turn_id?: string;
  turn_index?: number;
  question_preview?: string;
  step_count?: number;
  error_count?: number;
  has_error?: boolean;
  has_final_reply?: boolean;
  index?: number;
  key?: string;
  preview?: string;
  ts: number | null;
  has_failure?: boolean;
  has_change?: boolean;
  aborted: boolean;
}

export interface TurnTelemetry {
  turn_index: number;
  input_tokens?: number;
  output_tokens?: number;
  cache_read_tokens?: number;
  cache_write_tokens?: number;
  total_tokens?: number;
  tokens?: number;
  cost_usd: number | null;
  cost_share?: number;
  token_share?: number;
  added?: number;
  removed?: number;
  added_lines?: number;
  removed_lines?: number;
  files_changed?: number;
  atomic_steps?: number;
  has_code_change?: boolean;
  is_hotspot?: boolean;
  has_context_shift?: boolean;
  compaction_count?: number;
  is_deep_turn?: boolean;
  is_severe_abort?: boolean;
  duration_ms?: number | null;
  failures?: number;
  model: string | null;
}

export interface FileChangeEntry {
  path: string;
  display_path?: string;
  ops: string[];
  added: number;
  removed: number;
  edit_count?: number;
  first_turn?: number;
  first_step_id?: string;
  turn_indices?: number[];
  turns?: number[];
}

export interface Transcript {
  source: string;
  session_id: string | null;
  title: string | null;
  cwd: string | null;
  path: string;
  messages: {
    role: string;
    ts: number | null;
    injected: boolean;
    blocks: Record<string, unknown>[];
  }[];
  turns: Turn[];
}

/* Artifacts, Termbase & Weekly */
export interface Artifact {
  source: string;
  session_id: string;
  session_title: string;
  project: string;
  path: string;
  kind: string;
  zone: string;
  size: number;
  mtime_ns: number;
  count: number;
}

export interface Misconception {
  role: string;
  wrong: string;
  actual: string;
}

export interface TermEntry {
  slug: string;
  pref_label: string;
  term_en: string;
  alt_labels: string[];
  mda_layer: "mechanics" | "dynamics" | "aesthetics" | "" | string;
  status: "active" | "draft" | "deprecated" | string;
  owner: string;
  definition: string;
  renderings: Record<string, string>;
  misconceptions: Misconception[];
  notes: string;
}

export interface Termbase {
  version: number;
  terms: TermEntry[];
  errors?: string[];
}

export interface TermHit {
  term: TermEntry;
  matched_label: string;
  start: number;
  end: number;
  byte_start: number;
  byte_end: number;
}

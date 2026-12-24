/**
 * Strongly-typed data contracts mirrored 1:1 with Rust `tcer-core` (`models.rs`, `metrics.rs`, `metric_defs.rs`).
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

export type DataSource = NativeSource | OrchestrationSource;

export type SourcePlane = "native_harness" | "orchestration_flow";

export interface MetricDef {
  key: string;
  name: string;
  unit: string;
  tip: string;
  level: "basic" | "compound";
  sentiment: "" | "up" | "down";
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
  level: "basic" | "compound";
}

export interface MetricSchemaBundle {
  groups: MetricGroup[];
  model_groups: MetricGroup[];
  concept_notes: ConceptNote[];
  featured_keys: string[];
  approx_keys: string[];
  source_labels: Record<string, string>;
  native_sources: NativeSource[];
  orchestration_sources: OrchestrationSource[];
  unsupported_label: string;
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
    | "unavailable"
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
  loc_status: "consistent" | "divergent" | "unknown";
  loc_overlap_added: number;
  loc_overlap_deleted: number;
  loc_matched_events: number;
  t3_user_msgs: number;
  native_user_msgs: number;
  user_msg_overlap: number;
  native_path: string | null;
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

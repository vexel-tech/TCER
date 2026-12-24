/**
 * Strongly-typed data contracts mirrored 1:1 with Rust `tcer-core` (`models.rs`, `metrics.rs`, `metric_defs.rs`).
 * All metric formulas and formatted display strings originate from `tcer-core::metric_defs` SSOT.
 */

export type DataSource =
  | "claude"
  | "codex"
  | "opencode"
  | "omp"
  | "pi"
  | "antigravity"
  | "devin"
  | "t3";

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

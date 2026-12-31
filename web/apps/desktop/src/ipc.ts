import { invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
import type { SidebarSession } from "./sidebarSearch";
import {
  notifyToast,
  type AnalyzedProjectDto,
  type Artifact,
  type ContentRef,
  type DiffLine,
  type FileChangeEntry,
  type MetricSchemaBundle,
  type ProjectEntryDto,
  type ProjectRef,
  type RealProjectSummaryRow,
  type SourceDescriptorDto,
  type ToolCallBlock,
  type Transcript,
  type TranscriptRow,
  type TurnIndexEntry,
  type TurnTelemetry,
} from "@tcer/ui";

export interface StoredUploadConfig {
  url: string;
  auth_token: string;
  detail: boolean;
  auto_upload: boolean;
  semantic_consent: boolean;
  last_upload_ts: number | null;
  default_url: string;
}

export interface UploadPrefs {
  last_projects: string[];
  hidden_dirs: string[];
}

export interface LlmPrefs {
  base_url: string;
  api_key: string;
  model: string;
  scopes: string[];
  scope: string;
  dialog_detail: string;
  typesafe_key: string;
  typesafe_base_url: string;
  typesafe_model: string;
}

export interface TypesafeUsageStats {
  requests: number;
  input_tokens: number;
  output_tokens: number;
}

export interface HiddenEntry {
  source: string;
  key: string;
  project: string;
  title: string;
  hidden_at: number;
}

export interface BootstrapBundleDto {
  version: string;
  native_sources: SourceDescriptorDto[];
  orchestration_sources: SourceDescriptorDto[];
  schema: MetricSchemaBundle;
  ui_prefs: Record<string, unknown>;
  upload_config: StoredUploadConfig;
  upload_prefs: UploadPrefs;
  llm_prefs: LlmPrefs;
  typesafe_usage: TypesafeUsageStats;
  typesafe_cost_usd: number;
  hidden_entries: HiddenEntry[];
  saved_reports_count: number;
}

export interface TranscriptBundleDto {
  transcript: Transcript;
  turn_index: TurnIndexEntry[];
  telemetries: TurnTelemetry[];
  file_changes: FileChangeEntry[];
  rows: TranscriptRow[];
  search_hits: {
    total?: number;
    total_matches?: number;
    matches: { turn: number; target?: string; kind?: string; target_id?: string | null; step_id?: string | null }[];
  } | null;
  resume_cli: string | null;
  cd_resume_bash: string | null;
  cd_resume_powershell: string | null;
  auto_show_injected?: boolean;
}

export interface TranscriptSliceDto {
  rows: TranscriptRow[];
  search_hits: {
    total?: number;
    total_matches?: number;
    matches: { turn: number; target?: string; kind?: string; target_id?: string | null; step_id?: string | null }[];
  } | null;
}

export interface ToolDiffDto {
  raw_diff: string;
  lines: DiffLine[];
  new_code: string;
}

export interface NativeSessionTargetDto {
  found: boolean;
  source: string;
  source_label: string;
  project_ref: ProjectRef | null;
  session_id: string;
  session_path: string | null;
  note: string;
}

export interface WeeklySessionItemDto {
  session_id: string;
  source: string;
  project: string;
  datetime_str: string;
  date_str: string;
  net_loc: number;
  added?: number;
  deleted?: number;
  rework?: number;
  cost: number;
  tokens: number;
  models?: string[];
  duration_min?: number;
  prompts?: string[];
  prompt_times?: (number | null)[];
  trivial_prompts?: number;
  prompts_outside?: number;
  edited_files?: string[];
  active_dates?: string[];
  end_str?: string;
  outside_range?: boolean;
  cwd?: string | null;
  tool_errors?: number;
  corrections?: number;
}

export interface WeeklyProjectSummaryDto {
  name: string;
  source?: string;
  cwd: string | null;
  sources: string[];
  sessions?: WeeklySessionItemDto[];
  session_count?: number;
  prompt_count?: number;
  total_prompts?: number;
  tokens?: number;
  total_tokens?: number;
  cost?: number;
  total_cost?: number;
  net_loc?: number;
  total_net_loc?: number;
  total_added?: number;
  total_deleted?: number;
  total_rework?: number;
  total_duration_hours?: number;
  models?: string[];
  edited_files?: string[];
  active_dates?: string[];
}

export interface WeeklyAggregate {
  since: string;
  until: string;
  title_label: string;
  total_sessions: number;
  skipped_sessions?: number;
  skipped_examples?: string[];
  total_prompts: number;
  total_trivial_prompts?: number;
  total_prompts_outside?: number;
  undated_prompts?: number;
  active_days: number;
  total_tokens: number;
  total_cost: number;
  total_net_loc: number;
  total_added?: number;
  total_deleted?: number;
  total_rework?: number;
  total_tool_errors?: number;
  total_corrections?: number;
  cross_range_sessions?: number;
  source_counts?: Record<string, number>;
  model_counts?: Record<string, number>;
  day_index?: Record<string, string[]>;
  dedupe_tokens?: number;
  dedupe_cost?: number;
  dedupe_net_loc?: number;
  project_summaries: WeeklyProjectSummaryDto[];
}

export interface WeeklyBundleDto {
  aggregate: WeeklyAggregate;
  offline_markdown: string;
  session_details: string[];
  dedupe_tokens?: number;
  dedupe_cost?: number;
  dedupe_net_loc?: number;
}

export interface ExportResultDto {
  filename: string;
  mime_type: string;
  content: string;
  saved_path: string | null;
}

export interface SessionIdentity {
  source: string;
  key: string;
  path: string | null;
  title: string;
  project: string;
  config_root: string | null;
}

export interface DeletePreviewItemDto {
  identity: SessionIdentity;
  effective_mode: "official" | "physical" | "hidden" | "unsupported" | string;
  official_command: string;
  unavailable_reason: string;
  unsupported_reason: string;
}

export interface DeletePreviewDto {
  whole_project: boolean;
  items: DeletePreviewItemDto[];
  project_commands: string[];
  mode_counts: Record<string, number>;
}

export interface DeleteOutcomeDto {
  results: {
    source: string;
    mode: string;
    key: string;
    command: string;
    reason: string;
    warnings: string[];
  }[];
  errors: { key: string; message: string }[];
  hidden_entries: HiddenEntry[];
}

export interface PreparedOutboundRequestDto {
  task: string;
  engine: "llm" | "typesafe" | string;
  endpoint_url: string;
  model: string;
  scopes: string[];
  scope_summary: string;
  dialog_detail: string;
  estimated_tokens: number;
  system_prompt: string;
  user_payload: string;
  payload_sha256: string;
  warnings: string[];
}

export interface ExecutedOutboundResultDto {
  task: string;
  markdown: string;
  structured: Record<string, unknown> | null;
  audit_warnings: string[];
  saved_report_id: string | null;
  typesafe_usage: TypesafeUsageStats;
  typesafe_cost_usd: number;
}

export interface UploadPreviewDto {
  server_url: string;
  has_auth_token: boolean;
  detail: boolean;
  semantic_consent: boolean;
  user_label: string;
  project_name: string;
  session_count: number;
  payload_bytes: number;
  payload_preview: string;
  payload_sha256: string;
}

export interface UpdateCheckDto {
  current_version: string;
  has_update: boolean;
  release: {
    tag: string;
    url: string;
    notes: string;
    assets: { name: string; download_url: string }[];
  } | null;
  rendered_notes: string;
  platform_asset_name: string | null;
  platform_asset_size: number | null;
}

export function isTauriRuntime(): boolean {
  return (
    typeof window !== "undefined" &&
    ("__TAURI_INTERNALS__" in window || "__TAURI__" in window)
  );
}

async function call<T>(cmd: string, args?: Record<string, unknown>): Promise<T> {
  if (isTauriRuntime()) {
    return invoke<T>(cmd, args);
  }
  const res = await fetch("/__tcer_ipc", {
    method: "POST",
    headers: { "Content-Type": "application/json" },
    body: JSON.stringify({ cmd, args: args ?? {} }),
  });
  let body: { ok?: boolean; data?: T; error?: string } | null = null;
  try {
    body = await res.json();
  } catch {
    throw new Error(`桌面本地桥接不可用（命令 ${cmd}，HTTP ${res.status}）`);
  }
  if (!res.ok || !body?.ok) {
    throw new Error(body?.error || `命令 ${cmd} 执行失败（HTTP ${res.status}）`);
  }
  return body.data as T;
}

export interface LiveTelemetryTickDto {
  fingerprint: string;
  file_count: number;
  total_bytes: number;
  latest_mtime_ms: number | null;
}

export interface ProjectRulePreviewDto {
  target_path: string;
  target_file: string;
  exists: boolean;
  already_present: boolean;
  added_sections: string[];
  diff_lines: DiffLine[];
  proposed_content: string;
}

export interface ProjectRuleApplyDto {
  target_path: string;
  target_file: string;
  bytes_written: number;
  created_new: boolean;
  already_present: boolean;
}

export const desktopApi = {
  getBootstrap: () => call<BootstrapBundleDto>("get_bootstrap_bundle"),
  listProjects: (source: string) =>
    call<ProjectEntryDto[]>("list_projects_cmd", { source }),
  analyzeProject: (
    projectRef: ProjectRef,
    since?: string,
    until?: string,
  ) =>
    call<AnalyzedProjectDto>("analyze_project_cmd", {
      projectRef,
      since: since || null,
      until: until || null,
    }),
  analyzeWorkspace: (
    projectRefs: ProjectRef[],
    since?: string,
    until?: string,
  ) =>
    call<AnalyzedProjectDto>("analyze_workspace_cmd", {
      projectRefs,
      since: since || null,
      until: until || null,
    }),
  sidebarSessions: (projectRef: ProjectRef, since: string, until: string) =>
    call<SidebarSession[]>("sidebar_sessions_cmd", {
      projectRef,
      since: since || null,
      until: until || null,
    }),
  peekWorkspace: (
    projectRefs: ProjectRef[],
    since?: string,
    until?: string,
  ) =>
    call<AnalyzedProjectDto>("peek_workspace_cmd", {
      projectRefs,
      since: since || null,
      until: until || null,
    }),
  activateCachedWorkspace: (
    projectRefs: ProjectRef[],
    since?: string,
    until?: string,
  ) =>
    call<boolean>("activate_cached_workspace_cmd", {
      projectRefs,
      since: since || null,
      until: until || null,
    }),
  releaseIdleCaches: () => call<void>("release_idle_caches_cmd"),
  pollLiveTelemetry: (watchedRefs: ProjectRef[]) =>
    call<LiveTelemetryTickDto>("poll_live_telemetry_cmd", { watchedRefs }),
  previewProjectRule: (
    codeDir: string,
    targetFile: "CLAUDE.md" | "AGENTS.md",
    ruleMarkdown: string,
  ) =>
    call<ProjectRulePreviewDto>("preview_project_rule_cmd", {
      codeDir,
      targetFile,
      ruleMarkdown,
    }),
  applyProjectRule: (
    codeDir: string,
    targetFile: "CLAUDE.md" | "AGENTS.md",
    ruleMarkdown: string,
    confirmed: boolean,
  ) =>
    call<ProjectRuleApplyDto>("apply_project_rule_cmd", {
      codeDir,
      targetFile,
      ruleMarkdown,
      confirmed,
    }),
  listSessionSubagents: (
    source: string,
    path: string,
    sessionId?: string | null,
  ) =>
    call<import("@tcer/ui").SubagentEntryDto[]>("list_session_subagents_cmd", {
      source,
      path,
      sessionId: sessionId || null,
    }),
  sessionContextAnatomy: (
    source: string,
    path: string,
    sessionId?: string | null,
  ) =>
    call<import("@tcer/ui").ContextBloatAnatomyDto>(
      "session_context_anatomy_cmd",
      {
        source,
        path,
        sessionId: sessionId || null,
      },
    ),
  globalSearch: (query: string, limit = 16) =>
    call<import("@tcer/ui").GlobalSearchResultsDto>("global_search_cmd", {
      query,
      limit,
    }),
  peekTranscript: (
    source: string,
    path: string,
    sessionId?: string | null,
  ) =>
    call<TranscriptBundleDto>("peek_session_transcript_cmd", {
      source,
      path,
      sessionId: sessionId || null,
    }),
  spotlightPreview: (params: {
    source: string;
    path: string;
    sessionId?: string | null;
    turnIndex?: number | null;
    filePath?: string | null;
  }) =>
    call<import("@tcer/ui").SpotlightPreviewDto>("spotlight_preview_cmd", {
      source: params.source,
      path: params.path,
      sessionId: params.sessionId || null,
      turnIndex: params.turnIndex ?? null,
      filePath: params.filePath || null,
    }),
  cancelAnalysis: () => call<boolean>("cancel_analysis_cmd"),
  scanRealProjects: (since?: string, until?: string) =>
    call<RealProjectSummaryRow[]>("scan_real_projects_cmd", {
      since: since || null,
      until: until || null,
    }),
  resolveNativeSession: (
    source: string,
    nativeId: string,
    nativePath?: string | null,
  ) =>
    call<NativeSessionTargetDto>("resolve_native_session_cmd", {
      source,
      nativeId,
      nativePath: nativePath || null,
    }),
  loadTranscript: (params: {
    source: string;
    path: string;
    sessionId?: string | null;
    view?: string;
    expandAll?: boolean;
    showInjected?: boolean;
  }) =>
    call<TranscriptBundleDto>("load_session_transcript_cmd", {
      source: params.source,
      path: params.path,
      sessionId: params.sessionId || null,
      view: params.view || "all",
      expandAll: Boolean(params.expandAll),
      showInjected: Boolean(params.showInjected),
    }),
  updateTranscriptView: (params: {
    view: string;
    expandAll: boolean;
    turnOverrides: Record<string, boolean>;
    stepOverrides: Record<string, boolean>;
    query?: string;
    showInjected: boolean;
  }) =>
    call<TranscriptSliceDto>("update_transcript_view_cmd", {
      view: params.view,
      expandAll: params.expandAll,
      turnOverrides: params.turnOverrides,
      stepOverrides: params.stepOverrides,
      query: params.query || null,
      showInjected: params.showInjected,
    }),
  readTranscriptContent: (contentRef: ContentRef, limit?: number) =>
    call<string>("read_transcript_content_cmd", {
      contentRef,
      limit: limit ?? null,
    }),
  parseToolDiff: (callBlock: ToolCallBlock, loadFull = true) =>
    call<ToolDiffDto | null>("parse_tool_diff_cmd", {
      call: callBlock,
      loadFull,
    }),
  exportTranscriptMarkdown: (
    turnIndex?: number | null,
    includeTools = true,
    targetPath?: string | null,
  ) =>
    call<ExportResultDto>("export_transcript_markdown_cmd", {
      turnIndex: turnIndex ?? null,
      includeTools,
      targetPath: targetPath ?? null,
    }),
  collectArtifacts: () => call<Artifact[]>("collect_artifacts_cmd"),
  readArtifactPreview: (path: string, maxBytes?: number) =>
    call<string>("read_artifact_preview_cmd", {
      path,
      maxBytes: maxBytes ?? null,
    }),
  collectWeekly: (params: {
    preset: string;
    workdayOnly: boolean;
    customSince?: string;
    customUntil?: string;
    source: string;
  }) =>
    call<WeeklyBundleDto>("collect_weekly_cmd", {
      preset: params.preset,
      workdayOnly: params.workdayOnly,
      customSince: params.customSince || null,
      customUntil: params.customUntil || null,
      source: params.source,
    }),
  exportReport: (params: {
    kind: "project" | "session" | "overview";
    format: "html" | "csv" | "json" | "md";
    sessionIndex?: number | null;
    overviewRows?: Record<string, unknown>[] | null;
    targetPath?: string | null;
  }) =>
    call<ExportResultDto>("export_report_cmd", {
      kind: params.kind,
      format: params.format,
      sessionIndex: params.sessionIndex ?? null,
      overviewRows: params.overviewRows ?? null,
      targetPath: params.targetPath ?? null,
    }),
  previewDelete: (
    projectRef: ProjectRef | null,
    identities: SessionIdentity[],
    wholeProject: boolean,
  ) =>
    call<DeletePreviewDto>("preview_delete_cmd", {
      projectRef,
      identities,
      wholeProject,
    }),
  executeDelete: (
    projectRef: ProjectRef | null,
    identities: SessionIdentity[],
    wholeProject: boolean,
  ) =>
    call<DeleteOutcomeDto>("execute_delete_cmd", {
      projectRef,
      identities,
      wholeProject,
    }),
  unhideSession: (source: string, key: string) =>
    call<HiddenEntry[]>("unhide_session_cmd", { source, key }),
  saveLlmConfig: (cfg: LlmPrefs) =>
    call<LlmPrefs>("save_llm_config_cmd", { cfg }),
  testLlmConnection: (baseUrl: string, apiKey: string, model: string) =>
    call<string>("test_llm_connection_cmd", { baseUrl, apiKey, model }),
  prepareLlmRequest: (params: {
    task: string;
    sessionIndex?: number | null;
    scopesOverride?: string[] | null;
    dialogDetailOverride?: string | null;
    inputText?: string | null;
  }) =>
    call<PreparedOutboundRequestDto>("prepare_llm_request_cmd", {
      task: params.task,
      sessionIndex: params.sessionIndex ?? null,
      scopesOverride: params.scopesOverride ?? null,
      dialogDetailOverride: params.dialogDetailOverride ?? null,
      inputText: params.inputText ?? null,
    }),
  executeConfirmedLlm: (params: {
    confirmed: boolean;
    expectedSha256: string;
    task: string;
    sessionIndex?: number | null;
    scopesOverride?: string[] | null;
    dialogDetailOverride?: string | null;
    inputText?: string | null;
  }) =>
    call<ExecutedOutboundResultDto>("execute_confirmed_llm_cmd", {
      confirmed: params.confirmed,
      expectedSha256: params.expectedSha256,
      task: params.task,
      sessionIndex: params.sessionIndex ?? null,
      scopesOverride: params.scopesOverride ?? null,
      dialogDetailOverride: params.dialogDetailOverride ?? null,
      inputText: params.inputText ?? null,
    }),
  listSavedLlmReports: () =>
    call<Record<string, unknown>[]>("list_saved_llm_reports_cmd"),
  deleteSavedLlmReport: (reportId: string) =>
    call<Record<string, unknown>[]>("delete_saved_llm_report_cmd", { reportId }),
  clearTypesafeCache: () => call<boolean>("clear_typesafe_cache_cmd"),
  saveUploadConfig: (params: {
    url: string;
    authToken: string;
    detail: boolean;
    autoUpload: boolean;
    semanticConsent: boolean;
  }) =>
    call<StoredUploadConfig>("save_upload_config_cmd", {
      url: params.url,
      authToken: params.authToken,
      detail: params.detail,
      autoUpload: params.autoUpload,
      semanticConsent: params.semanticConsent,
    }),
  loginUploadServer: (serverUrl: string, username: string, password: string) =>
    call<string>("login_upload_server_cmd", { serverUrl, username, password }),
  previewUploadPayload: (params?: {
    token?: string | null;
    detail?: boolean;
    semanticConsent?: boolean;
  }) =>
    call<UploadPreviewDto>("preview_upload_payload_cmd", {
      token: params?.token ?? null,
      detail: params?.detail ?? null,
      semanticConsent: params?.semanticConsent ?? null,
    }),
  executeUpload: (params: {
    confirmed: boolean;
    expectedSha256: string;
    serverUrl?: string;
    token?: string;
    detail?: boolean;
    semanticConsent?: boolean;
  }) =>
    call<number>("execute_upload_cmd", {
      confirmed: params.confirmed,
      expectedSha256: params.expectedSha256,
      serverUrl: params.serverUrl ?? null,
      token: params.token ?? null,
      detail: params.detail ?? null,
      semanticConsent: params.semanticConsent ?? null,
    }),
  checkUpdate: () => call<UpdateCheckDto>("check_update_cmd"),
  applyUpdate: () => call<string>("apply_update_cmd"),
  saveUiPrefs: (patch: Record<string, unknown>) =>
    call<Record<string, unknown>>("save_ui_prefs_cmd", { patch }),
};

export interface LlmStreamProgressDto {
  task: string;
  stage: "connecting" | "connected" | "thinking" | "streaming" | "saving" | string;
  delta: string;
  chars: number;
  reasoning_chars: number;
  chunks: number;
}

export function listenLlmProgress(
  onEvent: (ev: LlmStreamProgressDto) => void,
): () => void {
  if (!isTauriRuntime()) {
    return () => {};
  }
  let disposed = false;
  let unlistenFn: (() => void) | null = null;
  listen<LlmStreamProgressDto>("tcer://llm-progress", (evt) => {
    if (!disposed && evt.payload) {
      onEvent(evt.payload);
    }
  })
    .then((fn) => {
      if (disposed) {
        fn();
      } else {
        unlistenFn = fn;
      }
    })
    .catch(() => {});
  return () => {
    disposed = true;
    if (unlistenFn) {
      unlistenFn();
      unlistenFn = null;
    }
  };
}

export interface UpdateProgressDto {
  stage: "downloading" | "applying" | "restarting" | string;
  downloaded: number;
  total: number | null;
}

export function listenUpdateProgress(
  onEvent: (ev: UpdateProgressDto) => void,
): () => void {
  if (!isTauriRuntime()) {
    return () => {};
  }
  let disposed = false;
  let unlistenFn: (() => void) | null = null;
  listen<UpdateProgressDto>("tcer://update-progress", (evt) => {
    if (!disposed && evt.payload) {
      onEvent(evt.payload);
    }
  })
    .then((fn) => {
      if (disposed) {
        fn();
      } else {
        unlistenFn = fn;
      }
    })
    .catch(() => {});
  return () => {
    disposed = true;
    if (unlistenFn) {
      unlistenFn();
      unlistenFn = null;
    }
  };
}

export function triggerBrowserDownload(
  filename: string,
  mimeType: string,
  content: string,
): void {
  if (isTauriRuntime()) {
    invoke<string>("save_exported_file_cmd", { filename, content })
      .then((savedPath) => {
        notifyToast(`已导出至 ${savedPath}`, "success");
      })
      .catch((err) => {
        notifyToast(`导出失败：${String(err)}`, "danger");
      });
    return;
  }
  const blob = new Blob([content], { type: mimeType });
  const url = URL.createObjectURL(blob);
  const a = document.createElement("a");
  a.href = url;
  a.download = filename;
  document.body.appendChild(a);
  a.click();
  document.body.removeChild(a);
  setTimeout(() => URL.revokeObjectURL(url), 1000);
  notifyToast(`已导出 ${filename}`, "success");
}

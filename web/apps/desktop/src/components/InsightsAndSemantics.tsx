import React, { useEffect, useMemo, useState } from "react";
import {
  Activity,
  AlertTriangle,
  ArrowUpRight,
  CheckCircle2,
  ChevronDown,
  ChevronUp,
  FilePlus2,
  Filter,
  GitCommit,
  Sliders,
  Sparkles,
} from "lucide-react";
import {
  Badge,
  CodeBlock,
  CopyButton,
  DiffViewer,
  Drawer,
  EmptyState,
  MarkdownBlock,
  Modal,
  SourceIcon,
  VendorIcon,
  WaddingtonPhasePortrait,
  dominantModelId,
  notifyToast,
  prettifyHomePath,
  shortenModelId,
  type AnalyzedProjectDto,
  type Insight,
  type MetricSchemaBundle,
  type ReportEnvelopeDto,
} from "@tcer/ui";
import {
  desktopApi,
  type ExecutedOutboundResultDto,
  type LlmPrefs,
  type PreparedOutboundRequestDto,
  type ProjectRulePreviewDto,
  type TypesafeUsageStats,
} from "../ipc";

type InsightFilterKind = "all" | "drag" | "cost" | "tip" | "good";

const METRIC_CHINESE_NAMES: Record<string, string> = {
  // G1 会话概况
  turns: "请求数",
  started: "开始时间",
  last_time: "结束时间",
  duration: "持续时长",
  active_duration: "计算耗时",
  models: "模型配置",
  tools: "工具调用",
  latency: "平均延迟",
  user_gap_median: "用户响应间隔",
  entrypoint: "启动方式",
  memory_files: "项目记忆文件",
  cli_version: "客户端版本",
  thread_source: "线程来源",
  approval_policy: "审批策略",
  sandbox_policy: "沙箱策略",
  reasoning_effort: "推理强度",
  plan_modes: "计划模式",
  slash_commands: "斜杠命令",
  hook_overhead: "钩子开销",
  subagent: "子代理协同",
  subagent_count: "子代理协同",
  killed_subagents: "被移除子代理",
  killed_subagent_count: "被移除子代理",
  // G2 Token 用量
  total_tokens: "总 Token",
  input: "输入 Token",
  output: "输出 Token",
  cache_write: "缓存创建",
  cache_read: "缓存命中",
  reasoning_tokens: "推理输出",
  partial_usage_turns: "部分计量回合",
  unattributed_input: "未归因输入",
  unattributed_output: "未归因输出",
  unattributed_input_tokens: "未归因输入",
  unattributed_output_tokens: "未归因输出",
  unattributed_tokens: "未归因用量",
  context_window: "上下文窗口",
  context_window_used: "窗口使用率",
  context_window_used_ratio: "窗口使用率",
  est_output_tps: "估算输出速度",
  output_tps: "输出吞吐",
  // G3 缓存效率
  chr: "缓存命中率",
  io_ratio: "输入输出比",
  caf: "缓存复用因子",
  cache_efficiency: "缓存读写比",
  cache_write_ratio: "缓存写入占比",
  non_cached_input_ratio: "非缓存输入占比",
  cache_invalidation_events: "缓存失效重建",
  cache_invalidation: "缓存失效重建",
  // G4 代码产出与质量
  net_loc: "净增行",
  added: "写入行",
  deleted: "删除行",
  files_touched: "涉及文件",
  code_loc: "代码行",
  test_loc: "测试行",
  test_loc_ratio: "测试代码占比",
  doc_loc: "文档行",
  doc_loc_ratio: "文档占比",
  read_write_ratio: "读写比",
  edit_ratio: "编辑占比",
  exploration_ratio: "探索占比",
  bash_ratio: "命令行占比",
  first_edit_turn: "首次编辑回合",
  edit_verify_ratio: "改后验证率",
  search_edit_ratio: "搜索后编辑比",
  read_truncations: "读取截断",
  read_truncation_count: "读取截断",
  reasoning_time: "思考耗时",
  thinking_count: "思考次数",
  reasoning_ratio: "推理输出占比",
  compactions: "上下文压缩",
  compaction_count: "上下文压缩",
  compaction_cost: "压缩代价",
  loc_confidence: "行数可信度",
  web_searches: "网页搜索",
  image_inputs: "图片输入",
  churn: "返工率",
  churn_ratio: "返工率",
  read_before_write: "先读后写率",
  tool_error_rate: "工具错误率",
  retry_loops: "重试循环",
  retry_loop_count: "重试循环",
  retry_loop_max: "最长重试",
  retry_loop_max_len: "最长重试",
  first_pass_ratio: "一次写对率",
  first_pass_file_ratio: "一次写对率",
  high_churn_files: "高返工文件",
  high_churn_file_count: "高返工文件",
  unseen_writes: "盲写文件",
  task_completion: "任务完成率",
  ttft: "首字延迟",
  ttft_p95: "首字延迟峰值",
  rate_limit_peak: "配额峰值",
  patch_success: "补丁成功率",
  aborted_tasks: "中断任务",
  rate_limit_hits: "限流命中",
  rate_limit_reached_count: "限流命中",
  user_modified: "人工修正",
  user_modified_count: "人工修正",
  revert_events: "回退事件",
  correction_msg_count: "纠正消息数",
  hook_error_count: "钩子失败次数",
  hook_duration_ms_total: "钩子累计耗时",
  // G5 成本分析
  cost: "总成本",
  cost_per_mt: "每百万 Token 成本",
  cpe: "千行代码成本",
  turn_cost_share: "最贵回合占比",
  turn_cost_max_share: "最贵回合占比",
  cost_vs_reported: "自报成本偏差",
  cost_churn: "返工损耗成本",
  // G6 效率基准 & 内部评分轴
  tcer: "TCER",
  efficiency_decay: "效率衰减比",
  efficiency_decay_ratio: "效率衰减比",
  bl_tcer: "TCER 基准",
  bl_cpe: "成本基准",
  score: "综合诊断",
  score_output_axis: "产出效率",
  score_cost_axis: "单位成本",
  score_quality_axis: "过程质量",
  empty: "会话状态",
  empty_session: "会话状态",
  metering: "计量完整度",
};

function localizeMetricKey(
  key: string | undefined | null,
  schema?: MetricSchemaBundle,
): string {
  const raw = (key || "").trim();
  if (!raw) return "综合指标";
  if (/[\u4e00-\u9fff]/.test(raw)) return raw;
  const lower = raw.toLowerCase();
  if (lower === "tcer") return "TCER";

  if (schema) {
    for (const g of schema.groups || []) {
      const hit = g.metrics.find((m) => m.key === raw || m.key === lower);
      if (hit?.name) return hit.name;
    }
    for (const g of schema.model_groups || []) {
      const hit = g.metrics.find((m) => m.key === raw || m.key === lower);
      if (hit?.name) return hit.name;
    }
  }

  if (METRIC_CHINESE_NAMES[raw]) return METRIC_CHINESE_NAMES[raw];
  if (METRIC_CHINESE_NAMES[lower]) return METRIC_CHINESE_NAMES[lower];

  // Never leak raw English snake_case keys onto UI cards
  return "专项诊断指标";
}

function insightTone(kind: string): {
  label: string;
  shortLabel: string;
  tone: "success" | "danger" | "warn" | "native";
  railColor: string;
} {
  switch (kind) {
    case "good":
      return {
        label: "效率亮点",
        shortLabel: "亮点",
        tone: "success",
        railColor: "#22c55e",
      };
    case "drag":
      return {
        label: "效能拖累",
        shortLabel: "拖累",
        tone: "warn",
        railColor: "#f59e0b",
      };
    case "cost":
      return {
        label: "成本预警",
        shortLabel: "成本",
        tone: "danger",
        railColor: "#ef4444",
      };
    default:
      return {
        label: "优化建议",
        shortLabel: "提示",
        tone: "native",
        railColor: "#3b82f6",
      };
  }
}

function reportKindLabel(k: string): string {
  switch (k) {
    case "dynamics":
      return "收敛轨迹分析";
    case "convergence":
      return "会话收敛诊断";
    case "jev_cascade":
      return "Jev 双阶段复核";
    case "weekly":
      return "周报润色";
    case "ambiguity":
      return "术语歧义检测";
    case "lookup":
      return "反向查词";
    default:
      return /[\u4e00-\u9fff]/.test(k) ? k : "语义收敛报告";
  }
}

function singularityKindLabel(raw: string): string {
  switch ((raw || "").toLowerCase()) {
    case "error_burst":
    case "error_spike":
    case "errors":
      return "报错激增";
    case "heavy_rewrite":
    case "churn_spike":
    case "rework":
      return "密集重写";
    case "cost_spike":
      return "成本尖峰";
    case "compaction":
      return "上下文压缩";
    case "pivot":
    case "user_correction":
    case "correction":
      return "意图转向";
    case "verification":
    case "closure":
      return "验证收口";
    case "anchor":
    case "opening":
      return "初始锚定";
    default:
      return /[\u4e00-\u9fff]/.test(raw) ? raw : "关键转折";
  }
}

function fmtSavedTime(raw: unknown): string {
  if (!raw) return "-";
  if (typeof raw === "string") {
    const parsed = Date.parse(raw);
    if (!Number.isNaN(parsed)) {
      return new Date(parsed).toLocaleString("zh-CN");
    }
    return raw;
  }
  const n = Number(raw);
  if (Number.isNaN(n) || n <= 0) return "-";
  const ms = n > 1e11 ? n : n * 1000;
  return new Date(ms).toLocaleString("zh-CN");
}

function splitFilePath(fullPath: string): { file: string; dir: string | null } {
  const norm = (fullPath || "").replace(/\\/g, "/");
  const idx = norm.lastIndexOf("/");
  if (idx < 0) return { file: norm || "-", dir: null };
  return {
    file: norm.slice(idx + 1) || norm,
    dir: norm.slice(0, idx) || null,
  };
}

function formatSessionEvidenceMetric(
  sEnv: ReportEnvelopeDto,
  metricKey: string,
): string | null {
  const dv = sEnv.display_values || {};
  const rep = sEnv.report;
  const direct = dv[metricKey];
  if (direct && direct !== "-" && direct !== "不适用") {
    return direct;
  }
  switch (metricKey) {
    case "churn":
    case "churn_ratio":
    case "cost_churn":
      return rep.churn_ratio !== null
        ? `${(rep.churn_ratio * 100).toFixed(1)}%`
        : null;
    case "read_before_write":
      return rep.read_before_write !== null
        ? `${(rep.read_before_write * 100).toFixed(0)}%`
        : null;
    case "chr":
      return rep.chr !== null ? `${(rep.chr * 100).toFixed(1)}%` : null;
    case "edit_verify_ratio":
      return rep.edit_verify_ratio !== null
        ? `${(rep.edit_verify_ratio * 100).toFixed(0)}%`
        : null;
    case "tool_error_rate":
      return rep.usage.tool_errors > 0
        ? `错 ${rep.usage.tool_errors} 次`
        : null;
    case "turn_cost_max_share":
    case "turn_cost_share":
      return rep.turn_cost_max_share !== null
        ? `峰值 ${(rep.turn_cost_max_share * 100).toFixed(0)}%`
        : null;
    case "tcer":
      return rep.tcer !== null ? `${Math.round(rep.tcer)}` : null;
    case "cpe":
      return rep.cpe !== null ? `$${rep.cpe.toFixed(2)}` : null;
    default:
      return null;
  }
}

export function InsightsPanel({
  project,
  activeEnvelope,
  isAggregate,
  schema,
  onSelectSession,
  onDrillDownSessions,
}: {
  project: AnalyzedProjectDto;
  activeEnvelope: ReportEnvelopeDto;
  isAggregate: boolean;
  schema?: MetricSchemaBundle;
  onSelectSession?: (sessionIdx: number, openTranscript?: boolean) => void;
  onDrillDownSessions?: (sessionIndices: number[], label: string) => void;
}) {
  const [filterKind, setFilterKind] = useState<InsightFilterKind>("all");
  const [expandedEvidenceKey, setExpandedEvidenceKey] = useState<string | null>(
    null,
  );

  // Local Project Rule Writer Modal State (`CLAUDE.md` / `AGENTS.md`)
  const [ruleModalOpen, setRuleModalOpen] = useState<boolean>(false);
  const [ruleTargetFile, setRuleTargetFile] = useState<
    "CLAUDE.md" | "AGENTS.md"
  >("CLAUDE.md");
  const [ruleDraftMarkdown, setRuleDraftMarkdown] = useState<string>("");
  const [rulePreview, setRulePreview] =
    useState<ProjectRulePreviewDto | null>(null);
  const [ruleLoading, setRuleLoading] = useState<boolean>(false);
  const [ruleError, setRuleError] = useState<string | null>(null);
  const [ruleSavedBanner, setRuleSavedBanner] = useState<string | null>(null);

  const codeDir = (project.code_dir || "").trim();

  useEffect(() => {
    setExpandedEvidenceKey(null);
    setRuleSavedBanner(null);
  }, [project.project_hash, project.source, isAggregate]);

  useEffect(() => {
    if (!ruleModalOpen || !codeDir || !ruleDraftMarkdown.trim()) return;
    let cancelled = false;
    setRuleLoading(true);
    setRuleError(null);
    desktopApi
      .previewProjectRule(codeDir, ruleTargetFile, ruleDraftMarkdown)
      .then((res) => {
        if (!cancelled) setRulePreview(res);
      })
      .catch((err) => {
        if (!cancelled) setRuleError(String(err));
      })
      .finally(() => {
        if (!cancelled) setRuleLoading(false);
      });
    return () => {
      cancelled = true;
    };
  }, [ruleModalOpen, codeDir, ruleTargetFile, ruleDraftMarkdown]);

  const openRuleWriter = (markdown: string) => {
    if (!codeDir || !markdown.trim()) return;
    setRuleDraftMarkdown(markdown);
    setRulePreview(null);
    setRuleError(null);
    setRuleModalOpen(true);
  };

  const handleConfirmRuleWrite = () => {
    if (!codeDir || !ruleDraftMarkdown.trim()) return;
    setRuleLoading(true);
    setRuleError(null);
    desktopApi
      .applyProjectRule(codeDir, ruleTargetFile, ruleDraftMarkdown, true)
      .then((res) => {
        setRuleModalOpen(false);
        const msg = res.already_present
          ? `${res.target_file} 已包含相同规则章节，无需重复写入`
          : `已成功写入 ${prettifyHomePath(res.target_path)}`;
        setRuleSavedBanner(msg);
        notifyToast(
          res.already_present
            ? `${res.target_file} 已存在相同规则`
            : `已写入 ${res.target_file}`,
          "success",
        );
      })
      .catch((err) => setRuleError(String(err)))
      .finally(() => setRuleLoading(false));
  };

  const insights: Insight[] = isAggregate
    ? project.project_insights
    : activeEnvelope.insights;

  const counts = useMemo(() => {
    const c = { all: insights.length, drag: 0, cost: 0, tip: 0, good: 0 };
    for (const ins of insights) {
      if (ins.kind === "good") c.good += 1;
      else if (ins.kind === "drag") c.drag += 1;
      else if (ins.kind === "cost") c.cost += 1;
      else c.tip += 1;
    }
    return c;
  }, [insights]);

  useEffect(() => {
    if (filterKind !== "all" && counts[filterKind] === 0) {
      setFilterKind("all");
    }
  }, [counts, filterKind]);

  const visibleInsights = useMemo(() => {
    if (filterKind === "all") return insights;
    return insights.filter((ins) => {
      if (filterKind === "tip") {
        return (
          ins.kind !== "good" && ins.kind !== "drag" && ins.kind !== "cost"
        );
      }
      return ins.kind === filterKind;
    });
  }, [insights, filterKind]);

  const toolRows = useMemo(() => {
    const calls = activeEnvelope.report.usage.tool_calls || {};
    const errs = activeEnvelope.report.usage.tool_errors_by_tool || {};
    return Object.entries(calls)
      .map(([name, cnt]) => ({
        name,
        count: Number(cnt || 0),
        errors: Number(errs[name] || 0),
      }))
      .sort((a, b) => b.count - a.count || a.name.localeCompare(b.name));
  }, [activeEnvelope]);

  const totalToolCalls = useMemo(
    () => toolRows.reduce((acc, r) => acc + r.count, 0),
    [toolRows],
  );
  const maxToolCalls = toolRows[0]?.count || 1;

  const topHotspots = useMemo(
    () => (project.file_hotspots || []).slice(0, 15),
    [project.file_hotspots],
  );
  const maxHotspotOps = useMemo(
    () => Math.max(1, ...topHotspots.map((fh) => fh.ops || 0)),
    [topHotspots],
  );

  const allClaudeRulesText = useMemo(
    () =>
      (project.claude_md_suggestions || [])
        .map((s) => s.rule.trim())
        .filter(Boolean)
        .join("\n\n"),
    [project.claude_md_suggestions],
  );

  const cleanFeatureSuggestions = useMemo(
    () => project.feature_suggestions || [],
    [project.feature_suggestions],
  );

  const cleanHorizonSuggestions = useMemo(() => {
    const featPrompts = new Set(
      cleanFeatureSuggestions.map((f) => f.prompt.trim()),
    );
    return (project.horizon_suggestions || []).filter(
      (r) =>
        !r.why.includes("你有 0 个") && !featPrompts.has(r.prompt.trim()),
    );
  }, [project.horizon_suggestions, cleanFeatureSuggestions]);

  const tp = project.tool_profile;
  const hasExtensions =
    (tp?.skills?.length ?? 0) > 0 ||
    (tp?.agents?.length ?? 0) > 0 ||
    (tp?.mcp?.length ?? 0) > 0;

  return (
    <div style={{ display: "flex", flexDirection: "column", gap: 16 }}>
      {/* Offline Rule-Based Insights with 3px Semantic Rails & Interactive Session Drill-Down */}
      <div className="card">
        <div
          className="card-header"
          style={{ flexWrap: "wrap", gap: 10, marginBottom: 12 }}
        >
          <div style={{ display: "flex", alignItems: "center", gap: 8 }}>
            <h3 className="card-title">
              {isAggregate ? "项目诊断建议" : "会话诊断建议"}
            </h3>
            <Badge tone="neutral">本地确定性规则</Badge>
          </div>

          {insights.length > 0 && (
            <div className="pill-strip">
              {(
                [
                  ["all", "全部", counts.all, undefined],
                  ["drag", "拖累", counts.drag, "#f59e0b"],
                  ["cost", "成本", counts.cost, "#ef4444"],
                  ["tip", "提示", counts.tip, "#3b82f6"],
                  ["good", "亮点", counts.good, "#22c55e"],
                ] as [InsightFilterKind, string, number, string | undefined][]
              )
                .filter(([id, , cnt]) => id === "all" || cnt > 0)
                .map(([id, lbl, cnt, dotColor]) => {
                  const active = filterKind === id;
                  return (
                    <button
                      key={id}
                      type="button"
                      className={`pill-btn ${active ? "pill-btn-active" : ""}`}
                      onClick={() => setFilterKind(id)}
                    >
                      {dotColor && (
                        <span
                          style={{
                            width: 7,
                            height: 7,
                            borderRadius: 999,
                            background: dotColor,
                            display: "inline-block",
                          }}
                        />
                      )}
                      <span>{lbl}</span>
                      <span className="pill-count tcer-num">{cnt}</span>
                    </button>
                  );
                })}
            </div>
          )}
        </div>

        {visibleInsights.length === 0 ? (
          <div style={{ color: "var(--fg-secondary)", fontSize: 12.5 }}>
            当前各项核心效率与返工指标均处于良性基准区间，未触发异常拖累或成本告警。
          </div>
        ) : (
          <div
            style={{
              display: "grid",
              gridTemplateColumns: "repeat(auto-fit, minmax(330px, 1fr))",
              gap: 10,
            }}
          >
            {visibleInsights.map((ins, i) => {
              const t = insightTone(ins.kind);
              const actionText = (ins.action || "").trim();
              const metricLabel = localizeMetricKey(ins.metric, schema);
              const cardKey = `${ins.kind}:${ins.metric}:${i}`;
              const matchMap = project.insight_session_matches || {};
              const matchedIndices = isAggregate
                ? matchMap[`${ins.kind}:${ins.metric}`] ??
                  matchMap[ins.metric] ??
                  []
                : [];
              const isExpanded = expandedEvidenceKey === cardKey;
              const multiSourceWorkspace =
                (project.active_sources?.length ?? 0) > 1;

              return (
                <div
                  key={cardKey}
                  style={{
                    padding: "12px 14px",
                    borderRadius: 8,
                    background: "rgba(255, 255, 255, 0.024)",
                    borderLeft: `3px solid ${t.railColor}`,
                    display: "flex",
                    flexDirection: "column",
                    gap: 6,
                  }}
                >
                  <div
                    style={{
                      display: "flex",
                      alignItems: "center",
                      justifyContent: "space-between",
                      gap: 8,
                    }}
                  >
                    <Badge tone={t.tone}>{t.label}</Badge>
                    <span
                      style={{
                        fontSize: 11.5,
                        padding: "1px 7px",
                        borderRadius: 999,
                        background: "rgba(255, 255, 255, 0.045)",
                        color: "var(--fg-secondary)",
                      }}
                    >
                      {metricLabel}
                    </span>
                  </div>
                  <div style={{ fontWeight: 600, fontSize: 13.5 }}>
                    {ins.title}
                  </div>
                  {ins.evidence && ins.evidence.trim() && (
                    <div style={{ fontSize: 12, color: "#93c5fd" }}>
                      实测依据：{ins.evidence}
                    </div>
                  )}
                  {actionText.length > 0 && (
                    <div style={{ fontSize: 12, color: "var(--fg-secondary)" }}>
                      改进动作：{actionText}
                    </div>
                  )}

                  {/* Interactive Closed-Loop Drill-Down Footer */}
                  {isAggregate && matchedIndices.length > 0 && (
                    <div
                      style={{
                        marginTop: 4,
                        paddingTop: 7,
                        borderTop: "1px solid rgba(255, 255, 255, 0.05)",
                        display: "flex",
                        flexDirection: "column",
                        gap: 6,
                      }}
                    >
                      <div
                        style={{
                          display: "flex",
                          alignItems: "center",
                          justifyContent: "space-between",
                          gap: 8,
                          flexWrap: "wrap",
                        }}
                      >
                        <button
                          type="button"
                          className="btn-link tcer-num"
                          style={{
                            display: "inline-flex",
                            alignItems: "center",
                            gap: 4,
                            padding: "2px 6px",
                            color: isExpanded
                              ? "var(--fg-white)"
                              : "var(--fg-secondary)",
                          }}
                          onClick={() =>
                            setExpandedEvidenceKey((prev) =>
                              prev === cardKey ? null : cardKey,
                            )
                          }
                        >
                          {isExpanded ? (
                            <ChevronUp size={12} />
                          ) : (
                            <ChevronDown size={12} />
                          )}
                          <span>
                            {isExpanded ? "收起证据会话" : "展开证据会话"} (
                            {matchedIndices.length})
                          </span>
                        </button>

                        {onDrillDownSessions && (
                          <button
                            type="button"
                            className="btn-link tcer-num"
                            style={{
                              display: "inline-flex",
                              alignItems: "center",
                              gap: 4,
                              color: "#93c5fd",
                            }}
                            title="跳转至概览工作台并仅筛选出触发该诊断的会话集合"
                            onClick={() =>
                              onDrillDownSessions(
                                matchedIndices,
                                `${metricLabel}（${t.shortLabel}）`,
                              )
                            }
                          >
                            <Filter size={11} />
                            <span>在概览中筛选</span>
                          </button>
                        )}
                      </div>

                      {isExpanded && (
                        <div
                          style={{
                            display: "flex",
                            flexDirection: "column",
                            gap: 3,
                            paddingTop: 2,
                          }}
                        >
                          {matchedIndices.slice(0, 6).map((sIdx) => {
                            const sEnv = project.sessions[sIdx];
                            if (!sEnv) return null;
                            const sRep = sEnv.report;
                            const domMdl = dominantModelId(
                              sRep.usage.models,
                              sRep.usage.per_model,
                            );
                            const evVal = formatSessionEvidenceMetric(
                              sEnv,
                              ins.metric,
                            );
                            const sTitle =
                              sRep.meta.title ||
                              sRep.meta.session_id?.slice(0, 12) ||
                              `会话 #${sIdx + 1}`;
                            return (
                              <div
                                key={`${cardKey}-s-${sIdx}`}
                                style={{
                                  display: "flex",
                                  alignItems: "center",
                                  justifyContent: "space-between",
                                  gap: 8,
                                  padding: "4px 7px",
                                  borderRadius: 5,
                                  background: "rgba(10, 12, 16, 0.55)",
                                  fontSize: 11.5,
                                }}
                              >
                                <button
                                  type="button"
                                  className="btn-link"
                                  style={{
                                    display: "inline-flex",
                                    alignItems: "center",
                                    gap: 6,
                                    minWidth: 0,
                                    flex: 1,
                                    textAlign: "left",
                                    padding: 0,
                                    color: "var(--fg-primary)",
                                  }}
                                  title="点击查看该会话概览"
                                  onClick={() =>
                                    onSelectSession?.(sIdx, false)
                                  }
                                >
                                  {multiSourceWorkspace && (
                                    <SourceIcon
                                      source={sRep.meta.source || "claude"}
                                      size={12}
                                    />
                                  )}
                                  {domMdl && (
                                    <VendorIcon model={domMdl} size={12} />
                                  )}
                                  <span
                                    style={{
                                      overflow: "hidden",
                                      textOverflow: "ellipsis",
                                      whiteSpace: "nowrap",
                                    }}
                                  >
                                    {sTitle}
                                  </span>
                                </button>

                                <div
                                  className="tcer-num"
                                  style={{
                                    display: "inline-flex",
                                    alignItems: "center",
                                    gap: 8,
                                    flexShrink: 0,
                                  }}
                                >
                                  {evVal && (
                                    <span style={{ color: t.railColor }}>
                                      {evVal}
                                    </span>
                                  )}
                                  <span className="metric-val-cost">
                                    ${sRep.cost.toFixed(2)}
                                  </span>
                                  {domMdl && (
                                    <span
                                      style={{
                                        color: "var(--fg-muted)",
                                        fontSize: 10.5,
                                      }}
                                    >
                                      {shortenModelId(domMdl)}
                                    </span>
                                  )}
                                  {onSelectSession && (
                                    <button
                                      type="button"
                                      className="btn-link"
                                      style={{
                                        padding: "1px 4px",
                                        color: "#93c5fd",
                                        display: "inline-flex",
                                        alignItems: "center",
                                      }}
                                      title="直接打开该会话对话取证流"
                                      onClick={() =>
                                        onSelectSession(sIdx, true)
                                      }
                                    >
                                      <ArrowUpRight size={12} />
                                    </button>
                                  )}
                                </div>
                              </div>
                            );
                          })}
                        </div>
                      )}
                    </div>
                  )}
                </div>
              );
            })}
          </div>
        )}
      </div>

      {/* Actionable CLAUDE.md / AGENTS.md Rule Suggestions with 1-Click Local Diff Preview & Write */}
      {project.claude_md_suggestions.length > 0 && (
        <div className="card">
          <div
            className="card-header"
            style={{ flexWrap: "wrap", gap: 10, marginBottom: 10 }}
          >
            <div style={{ display: "flex", alignItems: "center", gap: 8, flexWrap: "wrap" }}>
              <h3 className="card-title">
                项目工程约束建议（CLAUDE.md / AGENTS.md）
              </h3>
              {ruleSavedBanner && (
                <Badge tone="success">{ruleSavedBanner}</Badge>
              )}
            </div>
            <div style={{ display: "flex", alignItems: "center", gap: 8, flexWrap: "wrap" }}>
              {codeDir && (
                <button
                  type="button"
                  className="btn btn-sm btn-primary"
                  style={{
                    display: "inline-flex",
                    alignItems: "center",
                    gap: 5,
                  }}
                  title={`预览并幂等追加至 ${codeDir} 下的 CLAUDE.md 或 AGENTS.md`}
                  onClick={() => openRuleWriter(allClaudeRulesText)}
                >
                  <FilePlus2 size={13} />
                  <span>写入项目规则文件…</span>
                </button>
              )}
              <CopyButton
                text={allClaudeRulesText}
                label="复制全部规则"
                className={codeDir ? "btn btn-sm" : "btn btn-sm btn-primary"}
              />
            </div>
          </div>
          <div style={{ display: "flex", flexDirection: "column", gap: 10 }}>
            {project.claude_md_suggestions.map((s, idx) => (
              <div
                key={idx}
                style={{
                  padding: "11px 14px",
                  borderRadius: 8,
                  background: "rgba(255, 255, 255, 0.024)",
                  borderLeft: "3px solid var(--accent-native)",
                }}
              >
                <div
                  style={{
                    display: "flex",
                    alignItems: "center",
                    justifyContent: "space-between",
                    gap: 8,
                    flexWrap: "wrap",
                    marginBottom: 6,
                  }}
                >
                  <div
                    style={{
                      display: "flex",
                      alignItems: "center",
                      gap: 8,
                      flexWrap: "wrap",
                    }}
                  >
                    <Badge tone="native">
                      {localizeMetricKey(s.metric, schema)}
                    </Badge>
                    <span style={{ fontSize: 12, color: "var(--fg-secondary)" }}>
                      触发依据：{s.evidence}
                    </span>
                  </div>
                  <div style={{ display: "flex", alignItems: "center", gap: 6 }}>
                    {codeDir && (
                      <button
                        type="button"
                        className="btn btn-sm"
                        style={{
                          display: "inline-flex",
                          alignItems: "center",
                          gap: 4,
                        }}
                        onClick={() => openRuleWriter(s.rule)}
                      >
                        <FilePlus2 size={12} />
                        <span>写入本地…</span>
                      </button>
                    )}
                    <CopyButton text={s.rule} label="复制条目" />
                  </div>
                </div>
                <pre
                  className="tcer-mono"
                  style={{
                    margin: 0,
                    whiteSpace: "pre-wrap",
                    fontSize: 12,
                    color: "#e2e8f0",
                  }}
                >
                  {s.rule}
                </pre>
              </div>
            ))}
          </div>
        </div>
      )}

      {/* Local Project Rule Diff Preview & Write Confirmation Modal */}
      <Modal
        open={ruleModalOpen}
        title="写入本地项目工程约束预览"
        onClose={() => setRuleModalOpen(false)}
        large
        footer={
          <>
            <button
              type="button"
              className="btn"
              onClick={() => setRuleModalOpen(false)}
            >
              取消
            </button>
            <button
              type="button"
              className="btn btn-primary"
              disabled={ruleLoading || Boolean(ruleError)}
              onClick={
                rulePreview?.already_present
                  ? () => setRuleModalOpen(false)
                  : handleConfirmRuleWrite
              }
            >
              {rulePreview?.already_present
                ? "规则已存在（完成）"
                : `确认写入 ${ruleTargetFile}`}
            </button>
          </>
        }
      >
        <div style={{ display: "flex", flexDirection: "column", gap: 12 }}>
          <div
            style={{
              display: "flex",
              alignItems: "center",
              justifyContent: "space-between",
              gap: 10,
              flexWrap: "wrap",
            }}
          >
            <div style={{ display: "flex", alignItems: "center", gap: 8 }}>
              <span style={{ fontSize: 12, color: "var(--fg-secondary)" }}>
                目标文件：
              </span>
              <div className="seg-tabs">
                {(["CLAUDE.md", "AGENTS.md"] as const).map((tf) => (
                  <button
                    key={tf}
                    type="button"
                    className={`seg-tab ${ruleTargetFile === tf ? "active" : ""}`}
                    onClick={() => setRuleTargetFile(tf)}
                  >
                    {tf}
                  </button>
                ))}
              </div>
            </div>

            {rulePreview && (
              <div style={{ display: "flex", alignItems: "center", gap: 6 }}>
                <Badge
                  tone={
                    rulePreview.already_present
                      ? "neutral"
                      : rulePreview.exists
                        ? "native"
                        : "success"
                  }
                >
                  {rulePreview.already_present
                    ? "幂等检测：章节已存在"
                    : rulePreview.exists
                      ? `向现有文件追加 ${rulePreview.added_sections.length || 1} 节`
                      : "新建规则文件"}
                </Badge>
              </div>
            )}
          </div>

          {rulePreview && (
            <div
              className="tcer-mono"
              style={{
                fontSize: 11.5,
                color: "var(--fg-secondary)",
                padding: "6px 10px",
                borderRadius: 6,
                background: "var(--bg-1)",
              }}
            >
              {rulePreview.target_path}
            </div>
          )}

          {ruleError ? (
            <div style={{ color: "#fca5a5", fontSize: 12.5 }}>{ruleError}</div>
          ) : ruleLoading && !rulePreview ? (
            <div style={{ color: "var(--fg-muted)", fontSize: 12.5 }}>
              正在生成本地文件变更预览…
            </div>
          ) : rulePreview ? (
            <DiffViewer
              lines={rulePreview.diff_lines}
              title={`${rulePreview.target_file} 变更预览（纯本地磁盘写入，零联网）`}
            />
          ) : null}
        </div>
      </Modal>

      {/* Workflow & Horizon Recommendations */}
      {(cleanFeatureSuggestions.length > 0 ||
        cleanHorizonSuggestions.length > 0) && (
        <div
          style={{
            display: "grid",
            gridTemplateColumns: "repeat(auto-fit, minmax(340px, 1fr))",
            gap: 14,
          }}
        >
          {cleanFeatureSuggestions.length > 0 && (
            <div className="card">
              <div className="card-header">
                <h3 className="card-title">协作习惯处方（可直接复制发给 AI）</h3>
              </div>
              <div style={{ display: "flex", flexDirection: "column", gap: 10 }}>
                {cleanFeatureSuggestions.map((r, idx) => (
                  <div
                    key={idx}
                    style={{
                      padding: "10px 12px",
                      borderRadius: 7,
                      background: "rgba(255, 255, 255, 0.024)",
                    }}
                  >
                    <div
                      style={{
                        display: "flex",
                        justifyContent: "space-between",
                        alignItems: "center",
                        gap: 8,
                      }}
                    >
                      <strong>{r.title}</strong>
                      <CopyButton text={r.prompt} label="复制提示词" />
                    </div>
                    <div
                      style={{
                        fontSize: 11.5,
                        color: "var(--fg-secondary)",
                        margin: "4px 0 6px",
                      }}
                    >
                      {r.why}
                    </div>
                    <div
                      style={{
                        fontSize: 12,
                        padding: "6px 9px",
                        borderRadius: 5,
                        background: "rgba(59, 130, 246, 0.08)",
                      }}
                    >
                      {r.prompt}
                    </div>
                  </div>
                ))}
              </div>
            </div>
          )}

          {cleanHorizonSuggestions.length > 0 && (
            <div className="card">
              <div className="card-header">
                <h3 className="card-title">高阶自治工作流跃迁</h3>
              </div>
              <div style={{ display: "flex", flexDirection: "column", gap: 10 }}>
                {cleanHorizonSuggestions.map((r, idx) => (
                  <div
                    key={idx}
                    style={{
                      padding: "10px 12px",
                      borderRadius: 7,
                      background: "rgba(255, 255, 255, 0.024)",
                    }}
                  >
                    <div
                      style={{
                        display: "flex",
                        justifyContent: "space-between",
                        alignItems: "center",
                        gap: 8,
                      }}
                    >
                      <strong>{r.title}</strong>
                      <CopyButton text={r.prompt} label="复制提示词" />
                    </div>
                    <div
                      style={{
                        fontSize: 11.5,
                        color: "var(--fg-secondary)",
                        margin: "4px 0 6px",
                      }}
                    >
                      {r.why}
                    </div>
                    <div
                      style={{
                        fontSize: 12,
                        padding: "6px 9px",
                        borderRadius: 5,
                        background: "rgba(6, 182, 212, 0.09)",
                      }}
                    >
                      {r.prompt}
                    </div>
                  </div>
                ))}
              </div>
            </div>
          )}
        </div>
      )}

      {/* Skills / Subagents / MCP Extension Profile */}
      {hasExtensions && (
        <div className="card">
          <div className="card-header">
            <h3 className="card-title">技能、子代理与外部工具扩展画像</h3>
          </div>
          <div style={{ display: "flex", gap: 8, flexWrap: "wrap" }}>
            {tp.skills.map(([name, cnt]) => (
              <Badge key={`skill-${name}`} tone="native">
                技能 {name} × {cnt}
              </Badge>
            ))}
            {tp.agents.map(([name, cnt]) => (
              <Badge key={`agent-${name}`} tone="orch">
                子代理 {name} × {cnt}
              </Badge>
            ))}
            {tp.mcp.map(([name, cnt]) => (
              <Badge key={`mcp-${name}`} tone="neutral">
                外部扩展 {name} × {cnt}
              </Badge>
            ))}
          </div>
        </div>
      )}

      {/* Project Hotspots & Tool Profile with Fixed Table Layout & Proportional Bars */}
      <div
        style={{
          display: "grid",
          gridTemplateColumns: "repeat(auto-fit, minmax(360px, 1fr))",
          gap: 14,
        }}
      >
        <div className="data-table-wrap">
          <div
            style={{
              padding: "10px 14px",
              fontWeight: 600,
              borderBottom: "1px solid var(--border-subtle)",
              display: "flex",
              alignItems: "center",
              justifyContent: "space-between",
              gap: 8,
            }}
          >
            <span>热点编辑文件与返工频次前 15 项</span>
            <span
              className="tcer-num"
              style={{ fontSize: 11.5, color: "var(--fg-muted)", fontWeight: 500 }}
            >
              共 {project.file_hotspots.length} 项
            </span>
          </div>
          {topHotspots.length === 0 ? (
            <div style={{ padding: 16, color: "var(--fg-secondary)" }}>
              暂无热点文件编辑记录。
            </div>
          ) : (
            <table
              className="data-table"
              style={{ width: "100%", tableLayout: "fixed" }}
            >
              <thead>
                <tr>
                  <th style={{ whiteSpace: "nowrap" }}>文件</th>
                  <th
                    className="num"
                    style={{ width: 68, whiteSpace: "nowrap" }}
                  >
                    会话数
                  </th>
                  <th
                    className="num"
                    style={{ width: 116, whiteSpace: "nowrap" }}
                  >
                    编辑频次
                  </th>
                  <th
                    className="num"
                    style={{ width: 72, whiteSpace: "nowrap" }}
                    title="单会话内反复修改 ≥3 次的高返工会话数"
                  >
                    高返工
                  </th>
                </tr>
              </thead>
              <tbody>
                {topHotspots.map((fh) => {
                  const parts = splitFilePath(fh.path);
                  const pct = Math.min(
                    100,
                    Math.max(4, (fh.ops / maxHotspotOps) * 100),
                  );
                  const hasChurn = fh.churn_sessions > 0;
                  return (
                    <tr key={fh.path} title={fh.path}>
                      <td
                        style={{
                          overflow: "hidden",
                          textOverflow: "ellipsis",
                          whiteSpace: "nowrap",
                        }}
                      >
                        <div
                          className="tcer-mono"
                          style={{
                            fontSize: 12,
                            fontWeight: 600,
                            overflow: "hidden",
                            textOverflow: "ellipsis",
                            whiteSpace: "nowrap",
                          }}
                        >
                          {parts.file}
                        </div>
                        {parts.dir && (
                          <div
                            className="tcer-mono"
                            style={{
                              fontSize: 10.5,
                              color: "var(--fg-muted)",
                              overflow: "hidden",
                              textOverflow: "ellipsis",
                              whiteSpace: "nowrap",
                            }}
                          >
                            {parts.dir}
                          </div>
                        )}
                      </td>
                      <td
                        className="num tcer-num"
                        style={{ whiteSpace: "nowrap" }}
                      >
                        {fh.sessions}
                      </td>
                      <td
                        className="num tcer-num"
                        style={{ whiteSpace: "nowrap" }}
                      >
                        <div
                          style={{
                            display: "flex",
                            alignItems: "center",
                            justifyContent: "flex-end",
                            gap: 7,
                          }}
                        >
                          <div
                            style={{
                              width: 52,
                              height: 6,
                              borderRadius: 999,
                              background: "var(--bg-0)",
                              overflow: "hidden",
                              flexShrink: 0,
                            }}
                          >
                            <div
                              style={{
                                width: `${pct}%`,
                                height: "100%",
                                borderRadius: 999,
                                background: hasChurn ? "#f59e0b" : "#3b82f6",
                              }}
                            />
                          </div>
                          <span style={{ minWidth: 26, textAlign: "right" }}>
                            {fh.ops}
                          </span>
                        </div>
                      </td>
                      <td
                        className="num tcer-num"
                        style={{
                          whiteSpace: "nowrap",
                          color: hasChurn ? "#fca5a5" : "var(--fg-secondary)",
                          fontWeight: hasChurn ? 650 : undefined,
                        }}
                      >
                        {fh.churn_sessions}
                      </td>
                    </tr>
                  );
                })}
              </tbody>
            </table>
          )}
        </div>

        <div className="data-table-wrap">
          <div
            style={{
              padding: "10px 14px",
              fontWeight: 600,
              borderBottom: "1px solid var(--border-subtle)",
              display: "flex",
              alignItems: "center",
              justifyContent: "space-between",
              gap: 8,
            }}
          >
            <span>工具调用画像与失败分布</span>
            <span
              className="tcer-num"
              style={{ fontSize: 11.5, color: "var(--fg-muted)", fontWeight: 500 }}
            >
              共 {totalToolCalls.toLocaleString()} 次
            </span>
          </div>
          {toolRows.length === 0 ? (
            <div style={{ padding: 16, color: "var(--fg-secondary)" }}>
              暂无工具调用统计。
            </div>
          ) : (
            <table
              className="data-table"
              style={{ width: "100%", tableLayout: "fixed" }}
            >
              <thead>
                <tr>
                  <th style={{ whiteSpace: "nowrap" }}>工具名称</th>
                  <th
                    className="num"
                    style={{ width: 152, whiteSpace: "nowrap" }}
                  >
                    调用次数与占比
                  </th>
                  <th
                    className="num"
                    style={{ width: 92, whiteSpace: "nowrap" }}
                  >
                    失败次数
                  </th>
                </tr>
              </thead>
              <tbody>
                {toolRows.slice(0, 15).map((row) => {
                  const pct = Math.min(
                    100,
                    Math.max(3, (row.count / maxToolCalls) * 100),
                  );
                  const errShareWithinBar =
                    row.count > 0
                      ? Math.min(100, (row.errors / row.count) * 100)
                      : 0;
                  const shareOfAll =
                    totalToolCalls > 0
                      ? ((row.count / totalToolCalls) * 100).toFixed(1)
                      : "0.0";
                  return (
                    <tr
                      key={row.name}
                      title={`${row.name}：调用 ${row.count} 次（占 ${shareOfAll}%），失败 ${row.errors} 次`}
                    >
                      <td
                        className="tcer-mono"
                        style={{
                          overflow: "hidden",
                          textOverflow: "ellipsis",
                          whiteSpace: "nowrap",
                        }}
                      >
                        {row.name}
                      </td>
                      <td
                        className="num tcer-num"
                        style={{ whiteSpace: "nowrap" }}
                      >
                        <div
                          style={{
                            display: "flex",
                            alignItems: "center",
                            justifyContent: "flex-end",
                            gap: 8,
                          }}
                        >
                          <div
                            style={{
                              width: 64,
                              height: 6,
                              borderRadius: 999,
                              background: "var(--bg-0)",
                              overflow: "hidden",
                              flexShrink: 0,
                            }}
                          >
                            <div
                              style={{
                                width: `${pct}%`,
                                height: "100%",
                                display: "flex",
                                borderRadius: 999,
                                overflow: "hidden",
                              }}
                            >
                              <div
                                style={{
                                  width: `${100 - errShareWithinBar}%`,
                                  background: "#06b6d4",
                                }}
                              />
                              {errShareWithinBar > 0 && (
                                <div
                                  style={{
                                    width: `${errShareWithinBar}%`,
                                    background: "#ef4444",
                                  }}
                                />
                              )}
                            </div>
                          </div>
                          <span style={{ minWidth: 42, textAlign: "right" }}>
                            {row.count.toLocaleString()}
                          </span>
                        </div>
                      </td>
                      <td
                        className="num tcer-num"
                        style={{
                          whiteSpace: "nowrap",
                          color:
                            row.errors > 0 ? "#fca5a5" : "var(--fg-secondary)",
                          fontWeight: row.errors > 0 ? 650 : undefined,
                        }}
                      >
                        {row.errors > 0 && row.count > 0
                          ? `${row.errors} (${Math.round((row.errors / row.count) * 100)}%)`
                          : "0"}
                      </td>
                    </tr>
                  );
                })}
              </tbody>
            </table>
          )}
        </div>
      </div>
    </div>
  );
}

/**
 * Unskippable Outbound Confirmation Modal — enforces TCER's strict offline & privacy boundary.
 */
export function OutboundConfirmModal({
  open,
  task,
  sessionIndex,
  inputText,
  onClose,
  onCompleted,
}: {
  open: boolean;
  task: string;
  sessionIndex: number | null;
  inputText?: string | null;
  onClose: () => void;
  onCompleted: (result: ExecutedOutboundResultDto) => void;
}) {
  const [scopes, setScopes] = useState<string[]>(["metrics", "dialog", "tools"]);
  const [detail, setDetail] = useState<string>("full");
  const [prepared, setPrepared] = useState<PreparedOutboundRequestDto | null>(
    null,
  );
  const [loadingPrep, setLoadingPrep] = useState(false);
  const [sending, setSending] = useState(false);
  const [error, setError] = useState<string | null>(null);

  useEffect(() => {
    if (!open || !task) return;
    let cancelled = false;
    setLoadingPrep(true);
    setError(null);
    desktopApi
      .prepareLlmRequest({
        task,
        sessionIndex,
        scopesOverride: scopes,
        dialogDetailOverride: detail,
        inputText: inputText ?? null,
      })
      .then((res) => {
        if (!cancelled) setPrepared(res);
      })
      .catch((err) => {
        if (!cancelled) setError(String(err));
      })
      .finally(() => {
        if (!cancelled) setLoadingPrep(false);
      });
    return () => {
      cancelled = true;
    };
  }, [open, task, sessionIndex, scopes.join(","), detail, inputText]);

  const toggleScope = (k: string) => {
    setScopes((prev) =>
      prev.includes(k) ? prev.filter((x) => x !== k) : [...prev, k],
    );
  };

  const handleConfirmSend = async () => {
    setSending(true);
    setError(null);
    try {
      const res = await desktopApi.executeConfirmedLlm({
        confirmed: true,
        expectedSha256: prepared?.payload_sha256 ?? null,
        task,
        sessionIndex,
        scopesOverride: scopes,
        dialogDetailOverride: detail,
        inputText: inputText ?? null,
      });
      onCompleted(res);
      onClose();
    } catch (err) {
      setError(String(err));
    } finally {
      setSending(false);
    }
  };

  return (
    <Modal
      open={open}
      large
      title="外发网络请求审查与确认（离线隐私门禁）"
      onClose={onClose}
      footer={
        <>
          <button type="button" className="btn" onClick={onClose}>
            取消（保持零联网）
          </button>
          <button
            type="button"
            className="btn btn-primary"
            disabled={
              sending ||
              loadingPrep ||
              !prepared ||
              prepared.warnings.length > 0
            }
            onClick={handleConfirmSend}
          >
            {sending
              ? "正在请求远端模型…"
              : "我已核验外发载荷，确认发送"}
          </button>
        </>
      }
    >
      <div style={{ display: "flex", flexDirection: "column", gap: 12 }}>
        <div
          className="card"
          style={{
            background: "rgba(59, 130, 246, 0.08)",
            borderColor: "rgba(59, 130, 246, 0.3)",
            fontSize: 12,
          }}
        >
          TCER 默认纯离线运行。本次操作将向您自行配置的外部模型接口发送以下明文数据，请逐项核对目标地址、出境字段范围与完整载荷后再确认。
        </div>

        {(task === "convergence" ||
          task === "dynamics" ||
          task === "jev_cascade") && (
          <div
            style={{
              display: "flex",
              alignItems: "center",
              justifyContent: "space-between",
              gap: 12,
              flexWrap: "wrap",
            }}
          >
            <div style={{ display: "flex", alignItems: "center", gap: 12 }}>
              <span style={{ fontSize: 12, color: "var(--fg-secondary)" }}>
                允许出境范围：
              </span>
              {[
                ["metrics", "指标与时序摘要"],
                ["dialog", "用户与 AI 对话"],
                ["tools", "工具调用与反馈"],
              ].map(([k, lbl]) => (
                <label
                  key={k}
                  style={{
                    display: "inline-flex",
                    alignItems: "center",
                    gap: 5,
                    fontSize: 12.5,
                    cursor: "pointer",
                  }}
                >
                  <input
                    type="checkbox"
                    checked={scopes.includes(k)}
                    onChange={() => toggleScope(k)}
                  />
                  {lbl}
                </label>
              ))}
            </div>

            <select
              className="select"
              value={detail}
              onChange={(e) => setDetail(e.target.value)}
            >
              <option value="standard">采样密度：标准采样</option>
              <option value="rich">采样密度：详尽采样</option>
              <option value="full">采样密度：全量采样</option>
            </select>
          </div>
        )}

        {error && (
          <div
            className="card"
            style={{ borderColor: "rgba(239,68,68,0.45)", color: "#fca5a5" }}
          >
            {error}
          </div>
        )}

        {loadingPrep ? (
          <div style={{ padding: 20, textAlign: "center" }}>
            正在本地组装外发提示词并估算 Token…
          </div>
        ) : (
          prepared && (
            <>
              {prepared.warnings.map((w, idx) => (
                <div
                  key={idx}
                  className="card"
                  style={{
                    borderColor: "rgba(245, 158, 11, 0.45)",
                    color: "#fde68a",
                    fontSize: 12.5,
                    display: "flex",
                    alignItems: "flex-start",
                    gap: 8,
                  }}
                >
                  <AlertTriangle
                    size={15}
                    style={{ flexShrink: 0, color: "#f59e0b", marginTop: 2 }}
                  />
                  <span>{w}</span>
                </div>
              ))}

              <div className="data-table-wrap">
                <table className="data-table">
                  <tbody>
                    <tr>
                      <th style={{ width: 140 }}>推理引擎</th>
                      <td>
                        <Badge
                          tone={
                            prepared.engine === "typesafe" ? "orch" : "native"
                          }
                        >
                          {prepared.engine === "typesafe"
                            ? "TypeSafe Jev 概率引擎"
                            : "OpenAI 兼容模型接口"}
                        </Badge>
                      </td>
                      <th style={{ width: 140 }}>模型名称</th>
                      <td className="tcer-mono">{prepared.model || "-"}</td>
                    </tr>
                    <tr>
                      <th>外发目标地址</th>
                      <td className="tcer-mono" colSpan={3}>
                        {prepared.endpoint_url}
                      </td>
                    </tr>
                    <tr>
                      <th>出境范围摘要</th>
                      <td>{prepared.scope_summary}</td>
                      <th>预估输入规模</th>
                      <td className="tcer-num">
                        ≈ {prepared.estimated_tokens.toLocaleString()} Token
                      </td>
                    </tr>
                  </tbody>
                </table>
              </div>

              <CodeBlock
                title="系统指令明文"
                code={prepared.system_prompt}
                maxHeight={150}
              />
              <CodeBlock
                title="实际外发载荷明文"
                code={prepared.user_payload}
                maxHeight={260}
              />
            </>
          )
        )}
      </div>
    </Modal>
  );
}

interface OfflineSingularity {
  turn: number;
  userTurn: number | null;
  kind: string;
  toolCalls: number;
  toolErrors: number;
  locAdded: number;
  locDeleted: number;
}

interface OfflineConvergenceSummary {
  initialPrompt: string;
  totalUserMessages: number;
  totalTurns: number;
  finalNetLoc: number;
  verificationPerformed: boolean;
  exitClean: boolean;
  totalTokens: number;
  toolErrors: number;
  reworkDeletedLoc: number;
  churnRate: number;
  singularities: OfflineSingularity[];
  verdictLabel: string;
  verdictTone: "success" | "orch" | "warn" | "danger";
}

function parseOfflineTopologyPayload(
  rawJson: string,
): OfflineConvergenceSummary | null {
  try {
    const parsed = JSON.parse(rawJson) as Record<string, unknown>;
    const st = parsed?.pass1_state as Record<string, unknown> | undefined;
    if (!st || typeof st !== "object") return null;

    const intent = (st.intent_specification || {}) as Record<string, unknown>;
    const term = (st.terminal_deliverable || {}) as Record<string, unknown>;
    const diss = (st.thermodynamic_dissipation || {}) as Record<
      string,
      unknown
    >;
    const seq = Array.isArray(st.control_sequence) ? st.control_sequence : [];

    const initialPrompt = String(intent.initial_prompt ?? "").trim();
    const totalUserMessages = Number(intent.total_user_messages ?? 0);
    const totalTurns = Number(term.total_turns ?? 0);
    const finalNetLoc = Number(term.final_net_loc ?? 0);
    const verificationPerformed = Boolean(term.verification_performed);
    const exitClean = Boolean(term.exit_clean);
    const totalTokens = Number(diss.total_tokens ?? 0);
    const toolErrors = Number(diss.tool_errors ?? 0);
    const reworkDeletedLoc = Number(diss.rework_deleted_loc ?? 0);
    const churnRate = Number(diss.churn_rate ?? 0);

    const singularities: OfflineSingularity[] = seq
      .map((item): OfflineSingularity | null => {
        if (!item || typeof item !== "object") return null;
        const o = item as Record<string, unknown>;
        return {
          turn: Number(o.turn ?? 1),
          userTurn:
            o.user_turn !== undefined && o.user_turn !== null
              ? Number(o.user_turn)
              : null,
          kind: String(o.phase_kind ?? ""),
          toolCalls: Number(o.tool_calls ?? 0),
          toolErrors: Number(o.tool_errors ?? 0),
          locAdded: Number(o.loc_added ?? 0),
          locDeleted: Number(o.loc_deleted ?? 0),
        };
      })
      .filter((x): x is OfflineSingularity => x !== null);

    let verdictLabel = "平稳闭环收敛";
    let verdictTone: "success" | "orch" | "warn" | "danger" = "success";
    if (!exitClean && toolErrors >= 3) {
      verdictLabel = "末轮受阻待排查";
      verdictTone = "danger";
    } else if (churnRate >= 0.35) {
      verdictLabel = "高耗散返工收敛";
      verdictTone = "warn";
    } else if (singularities.length >= 3 || toolErrors >= 2) {
      verdictLabel = "曲折破局收敛";
      verdictTone = "orch";
    } else if (!verificationPerformed && finalNetLoc > 0) {
      verdictLabel = "已交付待补验证";
      verdictTone = "warn";
    }

    return {
      initialPrompt,
      totalUserMessages,
      totalTurns,
      finalNetLoc,
      verificationPerformed,
      exitClean,
      totalTokens,
      toolErrors,
      reworkDeletedLoc,
      churnRate,
      singularities,
      verdictLabel,
      verdictTone,
    };
  } catch {
    return null;
  }
}

export function SemanticsAndDynamicsPanel({
  sessionIndex,
  initialLlmPrefs,
  initialTypesafeUsage,
  initialTypesafeCost,
  onSelectTurn,
  project,
  activeEnvelope,
}: {
  sessionIndex: number | null;
  initialLlmPrefs: LlmPrefs;
  initialTypesafeUsage: TypesafeUsageStats;
  initialTypesafeCost: number;
  onSelectTurn?: (turn: number) => void;
  project?: AnalyzedProjectDto;
  activeEnvelope?: ReportEnvelopeDto;
}) {
  const [cfg, setCfg] = useState<LlmPrefs>(initialLlmPrefs);
  const [configOpen, setConfigOpen] = useState(false);
  const [testingConn, setTestingConn] = useState(false);
  const [connMsg, setConnMsg] = useState<string | null>(null);

  const [pendingTask, setPendingTask] = useState<string | null>(null);
  const [latestResult, setLatestResult] =
    useState<ExecutedOutboundResultDto | null>(null);
  const [savedReports, setSavedReports] = useState<Record<string, unknown>[]>(
    [],
  );
  const [activeSaved, setActiveSaved] = useState<Record<
    string,
    unknown
  > | null>(null);
  const [onlySessionMatched, setOnlySessionMatched] = useState(false);
  const [offlineSummary, setOfflineSummary] =
    useState<OfflineConvergenceSummary | null>(null);
  const [tsUsage, setTsUsage] =
    useState<TypesafeUsageStats>(initialTypesafeUsage);
  const [tsCost, setTsCost] = useState<number>(initialTypesafeCost);

  // Pure offline local topology derivation (zero network)
  useEffect(() => {
    let cancelled = false;
    desktopApi
      .prepareLlmRequest({
        task: "jev_cascade",
        sessionIndex,
        scopesOverride: ["metrics"],
      })
      .then((res) => {
        if (cancelled) return;
        const parsed = parseOfflineTopologyPayload(res.user_payload);
        setOfflineSummary(parsed);
      })
      .catch(() => {
        if (!cancelled) setOfflineSummary(null);
      });
    return () => {
      cancelled = true;
    };
  }, [sessionIndex, activeEnvelope?.report.meta.session_id]);

  const activeSessionId = activeEnvelope?.report.meta.session_id || null;
  const activeSessionTitle = (
    activeEnvelope?.report.meta.title ||
    offlineSummary?.initialPrompt ||
    ""
  ).trim();
  const activeProjectName = (
    project?.project_ref?.display_name ||
    project?.project_hash ||
    ""
  ).trim();

  const isReportMatchingSession = (r: Record<string, unknown>): boolean => {
    const rSid = String(r.session_id ?? "").trim();
    if (activeSessionId && rSid && rSid === activeSessionId) {
      return true;
    }
    const rTitle = String(r.session_title ?? r.title ?? "").trim();
    if (
      sessionIndex !== null &&
      activeSessionTitle &&
      rTitle &&
      (rTitle === activeSessionTitle ||
        activeSessionTitle.startsWith(rTitle.slice(0, 24)) ||
        rTitle.startsWith(activeSessionTitle.slice(0, 24)))
    ) {
      return true;
    }
    if (sessionIndex === null && activeProjectName) {
      const rProj = String(r.project ?? "").trim();
      if (rProj && rProj === activeProjectName) return true;
    }
    return false;
  };

  const refreshSaved = (autoSelectFirst = false) => {
    desktopApi
      .listSavedLlmReports()
      .then((list) => {
        setSavedReports(list);
        if (autoSelectFirst && list.length > 0) {
          const matched = list.find((r) => isReportMatchingSession(r));
          setActiveSaved((prev) => prev ?? matched ?? list[0]);
        }
      })
      .catch(() => {});
  };

  useEffect(() => {
    refreshSaved(true);
  }, []);

  // Auto-link saved report when user switches active session in sidebar
  useEffect(() => {
    if (savedReports.length === 0) return;
    const matched = savedReports.find((r) => isReportMatchingSession(r));
    if (matched) {
      setActiveSaved(matched);
    }
  }, [sessionIndex, activeSessionId]);

  const matchedCount = useMemo(
    () => savedReports.filter((r) => isReportMatchingSession(r)).length,
    [savedReports, activeSessionId, activeSessionTitle, activeProjectName, sessionIndex],
  );

  const visibleSavedReports = useMemo(() => {
    if (!onlySessionMatched || matchedCount === 0) return savedReports;
    return savedReports.filter((r) => isReportMatchingSession(r));
  }, [savedReports, onlySessionMatched, matchedCount, activeSessionId, activeSessionTitle]);

  const handleSaveCfg = async () => {
    try {
      const saved = await desktopApi.saveLlmConfig(cfg);
      setCfg(saved);
      setConnMsg("配置已保存至本地配置文件");
    } catch (err) {
      setConnMsg(`保存失败：${String(err)}`);
    }
  };

  const handleTestConn = async () => {
    setTestingConn(true);
    setConnMsg(null);
    try {
      const reply = await desktopApi.testLlmConnection(
        cfg.base_url,
        cfg.api_key,
        cfg.model,
      );
      setConnMsg(`连接成功：${reply}`);
    } catch (err) {
      setConnMsg(`连接失败：${String(err)}`);
    } finally {
      setTestingConn(false);
    }
  };

  const activeMarkdown = activeSaved
    ? String(activeSaved.markdown ?? "")
    : latestResult?.markdown ?? "";
  const activeDynamics = activeSaved
    ? (activeSaved.dynamics as Record<string, unknown> | null)
    : latestResult?.structured ?? null;

  const tsReq = Number(tsUsage?.requests ?? 0);
  const tsIn = Number(tsUsage?.input_tokens ?? 0);
  const tsOut = Number(tsUsage?.output_tokens ?? 0);

  return (
    <div style={{ display: "flex", flexDirection: "column", gap: 16 }}>
      {/* Action Header */}
      <div
        className="card"
        style={{
          display: "flex",
          alignItems: "center",
          justifyContent: "space-between",
          gap: 12,
          flexWrap: "wrap",
        }}
      >
        <div>
          <h3 className="card-title">语义与收敛分析</h3>
          <div style={{ fontSize: 12, color: "var(--fg-secondary)", marginTop: 3 }}>
            支持自配大模型接口与 TypeSafe Jev 引擎；每次请求前均展示明文数据供确认，不影响本地实测指标。
          </div>
        </div>

        <div
          style={{
            display: "flex",
            alignItems: "center",
            gap: 8,
            flexWrap: "wrap",
          }}
        >
          <button
            type="button"
            className="btn"
            onClick={() => setConfigOpen(true)}
            style={{ display: "inline-flex", alignItems: "center", gap: 5 }}
          >
            <Sliders size={13} />
            <span>接口设置</span>
          </button>
          <button
            type="button"
            className="btn btn-primary"
            onClick={() => setPendingTask("convergence")}
          >
            收敛诊断
          </button>
          <button
            type="button"
            className="btn btn-primary"
            onClick={() => setPendingTask("dynamics")}
          >
            收敛轨迹分析
          </button>
          <button
            type="button"
            className="btn btn-orch"
            onClick={() => setPendingTask("jev_cascade")}
            style={{ display: "inline-flex", alignItems: "center", gap: 5 }}
          >
            <Sparkles size={13} />
            <span>Jev 双阶段复核</span>
          </button>
        </div>
      </div>

      {/* TypeSafe Usage Meter */}
      <div
        className="card"
        style={{
          display: "flex",
          alignItems: "center",
          justifyContent: "space-between",
          fontSize: 12,
          color: "var(--fg-secondary)",
          flexWrap: "wrap",
          gap: 8,
        }}
      >
        <div
          className="tcer-num"
          style={{ display: "flex", gap: 14, flexWrap: "wrap" }}
        >
          <span>TypeSafe Jev 本地累计：{tsReq.toLocaleString()} 次请求</span>
          <span>
            输入 {tsIn.toLocaleString()} / 输出 {tsOut.toLocaleString()} Token
          </span>
          <span>
            估算费用{" "}
            <span style={{ color: "var(--metric-cost)" }}>
              ${Number(tsCost || 0).toFixed(4)}
            </span>
          </span>
        </div>
        <button
          type="button"
          className="btn btn-sm"
          onClick={async () => {
            await desktopApi.clearTypesafeCache();
            setConnMsg("已清空本地 TypeSafe 缓存");
          }}
        >
          清空本地 Jev 缓存
        </button>
      </div>

      {/* Offline Deterministic Session Convergence Summary Strip (Zero Network) */}
      {offlineSummary && (
        <div
          className="card"
          style={{
            display: "flex",
            flexDirection: "column",
            gap: 10,
            padding: "12px 16px",
            borderLeft: "3px solid var(--accent-orch)",
          }}
        >
          <div
            style={{
              display: "flex",
              alignItems: "center",
              justifyContent: "space-between",
              gap: 10,
              flexWrap: "wrap",
            }}
          >
            <div style={{ display: "flex", alignItems: "center", gap: 8 }}>
              <Activity size={14} style={{ color: "var(--accent-orch-bright)" }} />
              <span style={{ fontWeight: 650, fontSize: 13 }}>
                离线确定性收敛基线（零联网本地推演）
              </span>
              <Badge tone={offlineSummary.verdictTone}>
                {offlineSummary.verdictLabel}
              </Badge>
            </div>
            <span style={{ fontSize: 11.5, color: "var(--fg-muted)" }}>
              {sessionIndex === null
                ? "当前视角：项目全量聚合"
                : `当前视角：会话 #${sessionIndex + 1}`}
            </span>
          </div>

          <div
            style={{
              display: "grid",
              gridTemplateColumns: "repeat(auto-fit, minmax(175px, 1fr))",
              gap: 8,
            }}
          >
            <div
              style={{
                padding: "8px 10px",
                borderRadius: 7,
                background: "var(--bg-1)",
                border: "1px solid var(--border-subtle)",
              }}
            >
              <div style={{ fontSize: 11, color: "var(--fg-muted)" }}>
                交互轮次与提问
              </div>
              <div
                className="tcer-num"
                style={{ fontWeight: 650, fontSize: 13, marginTop: 2 }}
              >
                {offlineSummary.totalTurns} 回合 /{" "}
                {offlineSummary.totalUserMessages} 条指令
              </div>
            </div>

            <div
              style={{
                padding: "8px 10px",
                borderRadius: 7,
                background: "var(--bg-1)",
                border: "1px solid var(--border-subtle)",
              }}
            >
              <div style={{ fontSize: 11, color: "var(--fg-muted)" }}>
                终态交付与验证闭环
              </div>
              <div
                className="tcer-num"
                style={{
                  fontWeight: 650,
                  fontSize: 13,
                  marginTop: 2,
                  display: "flex",
                  alignItems: "center",
                  gap: 6,
                }}
              >
                <CheckCircle2
                  size={13}
                  style={{
                    color: offlineSummary.exitClean ? "#22c55e" : "#f59e0b",
                  }}
                />
                <span>
                  {offlineSummary.verificationPerformed
                    ? "已验证收口"
                    : "未检出末尾测试"}{" "}
                  ({offlineSummary.finalNetLoc >= 0 ? "+" : ""}
                  {offlineSummary.finalNetLoc.toLocaleString()} 行)
                </span>
              </div>
            </div>

            <div
              style={{
                padding: "8px 10px",
                borderRadius: 7,
                background: "var(--bg-1)",
                border: "1px solid var(--border-subtle)",
              }}
            >
              <div style={{ fontSize: 11, color: "var(--fg-muted)" }}>
                热力学返工与报错耗散
              </div>
              <div
                className="tcer-num"
                style={{ fontWeight: 650, fontSize: 13, marginTop: 2 }}
              >
                返工 {(offlineSummary.churnRate * 100).toFixed(1)}% / 报错{" "}
                {offlineSummary.toolErrors} 次
              </div>
            </div>

            <div
              style={{
                padding: "8px 10px",
                borderRadius: 7,
                background: "var(--bg-1)",
                border: "1px solid var(--border-subtle)",
              }}
            >
              <div style={{ fontSize: 11, color: "var(--fg-muted)" }}>
                相空间转折奇点
              </div>
              <div
                className="tcer-num"
                style={{ fontWeight: 650, fontSize: 13, marginTop: 2 }}
              >
                检出 {offlineSummary.singularities.length} 处关键节点
              </div>
            </div>
          </div>

          {offlineSummary.singularities.length > 0 && (
            <div
              style={{
                display: "flex",
                alignItems: "center",
                gap: 6,
                flexWrap: "wrap",
                fontSize: 11.5,
              }}
            >
              <span
                style={{
                  color: "var(--fg-muted)",
                  display: "inline-flex",
                  alignItems: "center",
                  gap: 4,
                }}
              >
                <GitCommit size={12} />
                关键转折回合：
              </span>
              {offlineSummary.singularities.slice(0, 10).map((s, idx) => (
                <button
                  key={`${s.turn}-${idx}`}
                  type="button"
                  className="btn btn-sm"
                  style={{ padding: "2px 8px", fontSize: 11 }}
                  title={`回合 T${s.turn}：工具调用 ${s.toolCalls} 次，报错 ${s.toolErrors} 次，代码 +${s.locAdded}/-${s.locDeleted}`}
                  onClick={() => onSelectTurn?.(s.turn)}
                >
                  <span className="tcer-num">T{s.turn}</span>{" "}
                  <span>{singularityKindLabel(s.kind)}</span>
                </button>
              ))}
            </div>
          )}
        </div>
      )}

      {/* Waddington Phase Portrait + Report Reader */}
      {activeDynamics && (
        <WaddingtonPhasePortrait
          dynamics={activeDynamics}
          onSelectTurn={onSelectTurn}
        />
      )}

      {activeMarkdown ? (
        <div className="card">
          <div className="card-header">
            <div style={{ display: "flex", alignItems: "center", gap: 8 }}>
              <h3 className="card-title">分析报告</h3>
              {activeSaved && (
                <Badge tone="orch">
                  {reportKindLabel(String(activeSaved.kind ?? ""))}
                </Badge>
              )}
              {activeSaved && isReportMatchingSession(activeSaved) && (
                <Badge tone="success">匹配当前会话</Badge>
              )}
            </div>
            <CopyButton text={activeMarkdown} label="复制报告全文" />
          </div>
          {latestResult &&
            !activeSaved &&
            latestResult.audit_warnings.length > 0 && (
              <div
                style={{
                  marginBottom: 10,
                  padding: "8px 12px",
                  borderRadius: 6,
                  background: "rgba(245, 158, 11, 0.12)",
                  color: "#fde68a",
                  fontSize: 12,
                  display: "flex",
                  alignItems: "center",
                  gap: 7,
                }}
              >
                <AlertTriangle size={14} style={{ flexShrink: 0 }} />
                <span>
                  质量自检提示：{latestResult.audit_warnings.join("；")}
                </span>
              </div>
            )}
          <MarkdownBlock text={activeMarkdown} />
        </div>
      ) : (
        <EmptyState
          title="尚未运行远端语义或收敛分析"
          description="上方已就绪纯离线确定性收敛基线；如需生成 Waddington 相图与深度自然语言复盘，可点击上方按钮发起分析（发送前将先展示明文确认框），或在下方加载历史报告。"
        />
      )}

      {/* Saved Reports Archive with Active Session Auto-Highlight */}
      {savedReports.length > 0 && (
        <div className="data-table-wrap">
          <div
            style={{
              padding: "10px 14px",
              fontWeight: 600,
              borderBottom: "1px solid var(--border-subtle)",
              display: "flex",
              alignItems: "center",
              justifyContent: "space-between",
              gap: 10,
              flexWrap: "wrap",
            }}
          >
            <span>本地历史报告 ({savedReports.length})</span>
            {matchedCount > 0 && (
              <div className="pill-strip">
                <button
                  type="button"
                  className={`pill-btn ${!onlySessionMatched ? "pill-btn-active" : ""}`}
                  onClick={() => setOnlySessionMatched(false)}
                >
                  <span>全部报告</span>
                  <span className="pill-count tcer-num">
                    {savedReports.length}
                  </span>
                </button>
                <button
                  type="button"
                  className={`pill-btn ${onlySessionMatched ? "pill-btn-active" : ""}`}
                  onClick={() => setOnlySessionMatched(true)}
                >
                  <span>当前匹配</span>
                  <span className="pill-count tcer-num">{matchedCount}</span>
                </button>
              </div>
            )}
          </div>
          <table className="data-table">
            <thead>
              <tr>
                <th>生成时间</th>
                <th>分析类型</th>
                <th>项目 / 会话</th>
                <th>推理模型</th>
                <th>操作</th>
              </tr>
            </thead>
            <tbody>
              {visibleSavedReports.map((r) => {
                const id = String(r.id ?? "");
                const isSelected = Boolean(
                  activeSaved && activeSaved.id === id,
                );
                const isMatched = isReportMatchingSession(r);
                return (
                  <tr
                    key={id}
                    style={{
                      background: isSelected
                        ? "var(--bg-active)"
                        : isMatched
                          ? "rgba(6, 182, 212, 0.07)"
                          : undefined,
                      boxShadow: isMatched
                        ? "inset 3px 0 0 var(--accent-orch)"
                        : undefined,
                    }}
                  >
                    <td className="tcer-num">{fmtSavedTime(r.created_at)}</td>
                    <td>
                      <div
                        style={{
                          display: "inline-flex",
                          alignItems: "center",
                          gap: 6,
                          flexWrap: "wrap",
                        }}
                      >
                        <Badge
                          tone={
                            r.engine === "typesafe" || r.kind === "dynamics"
                              ? "orch"
                              : "native"
                          }
                        >
                          {reportKindLabel(String(r.kind ?? "report"))}
                        </Badge>
                        {isMatched && <Badge tone="success">当前会话</Badge>}
                      </div>
                    </td>
                    <td>
                      <span style={{ fontWeight: isMatched ? 600 : undefined }}>
                        {String(r.project ?? "")}
                        {r.session_title || r.title
                          ? ` / ${String(r.session_title ?? r.title)}`
                          : ""}
                      </span>
                    </td>
                    <td className="tcer-mono">{String(r.model ?? "-")}</td>
                    <td>
                      <div style={{ display: "flex", gap: 6 }}>
                        <button
                          type="button"
                          className={`btn btn-sm ${isSelected ? "btn-subtle-accent" : ""}`}
                          onClick={() => setActiveSaved(r)}
                        >
                          {isSelected ? "当前展示中" : "加载报告"}
                        </button>
                        <button
                          type="button"
                          className="btn btn-sm btn-danger"
                          onClick={async () => {
                            const next =
                              await desktopApi.deleteSavedLlmReport(id);
                            setSavedReports(next);
                            if (activeSaved && activeSaved.id === id) {
                              setActiveSaved(next[0] ?? null);
                            }
                          }}
                        >
                          删除
                        </button>
                      </div>
                    </td>
                  </tr>
                );
              })}
            </tbody>
          </table>
        </div>
      )}

      {/* Outbound Confirmation Gate Modal */}
      <OutboundConfirmModal
        open={pendingTask !== null}
        task={pendingTask ?? ""}
        sessionIndex={sessionIndex}
        onClose={() => setPendingTask(null)}
        onCompleted={(res) => {
          setActiveSaved(null);
          setLatestResult(res);
          setTsUsage(res.typesafe_usage);
          setTsCost(res.typesafe_cost_usd);
          refreshSaved(false);
        }}
      />

      {/* LLM & TypeSafe Config Drawer */}
      <Drawer
        open={configOpen}
        title="外部模型与 TypeSafe Jev 接口配置"
        onClose={() => setConfigOpen(false)}
      >
        <div style={{ display: "flex", flexDirection: "column", gap: 12 }}>
          <label style={{ display: "flex", flexDirection: "column", gap: 4 }}>
            <span>OpenAI 兼容服务地址</span>
            <input
              type="text"
              className="input"
              placeholder="例如 https://api.openai.com/v1"
              value={cfg.base_url}
              onChange={(e) => setCfg({ ...cfg, base_url: e.target.value })}
            />
          </label>
          <label style={{ display: "flex", flexDirection: "column", gap: 4 }}>
            <span>接口密钥</span>
            <input
              type="password"
              className="input"
              placeholder="sk-..."
              value={cfg.api_key}
              onChange={(e) => setCfg({ ...cfg, api_key: e.target.value })}
            />
          </label>
          <label style={{ display: "flex", flexDirection: "column", gap: 4 }}>
            <span>推理模型名称</span>
            <input
              type="text"
              className="input"
              placeholder="例如 gpt-5.4 / claude-sonnet-4-6 / deepseek-reasoner"
              value={cfg.model}
              onChange={(e) => setCfg({ ...cfg, model: e.target.value })}
            />
          </label>

          <hr
            style={{
              border: "none",
              borderTop: "1px solid var(--border-subtle)",
              width: "100%",
            }}
          />

          <label style={{ display: "flex", flexDirection: "column", gap: 4 }}>
            <span>TypeSafe Jev 服务地址</span>
            <input
              type="text"
              className="input"
              value={cfg.typesafe_base_url}
              onChange={(e) =>
                setCfg({ ...cfg, typesafe_base_url: e.target.value })
              }
            />
          </label>
          <label style={{ display: "flex", flexDirection: "column", gap: 4 }}>
            <span>TypeSafe 接口密钥</span>
            <input
              type="password"
              className="input"
              value={cfg.typesafe_key}
              onChange={(e) => setCfg({ ...cfg, typesafe_key: e.target.value })}
            />
          </label>
          <label style={{ display: "flex", flexDirection: "column", gap: 4 }}>
            <span>TypeSafe Jev 模型</span>
            <input
              type="text"
              className="input"
              value={cfg.typesafe_model}
              onChange={(e) =>
                setCfg({ ...cfg, typesafe_model: e.target.value })
              }
            />
          </label>

          {connMsg && (
            <div
              className="card"
              style={{ fontSize: 12, color: "var(--fg-secondary)" }}
            >
              {connMsg}
            </div>
          )}

          <div style={{ display: "flex", gap: 8 }}>
            <button
              type="button"
              className="btn"
              disabled={testingConn}
              onClick={handleTestConn}
            >
              {testingConn ? "测试中…" : "测试接口连通性"}
            </button>
            <button
              type="button"
              className="btn btn-primary"
              onClick={handleSaveCfg}
            >
              保存本地配置
            </button>
          </div>
        </div>
      </Drawer>
    </div>
  );
}

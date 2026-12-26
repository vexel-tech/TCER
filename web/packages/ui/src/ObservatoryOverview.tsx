import React, { useEffect, useMemo, useState } from "react";
import { ArrowUpRight, GitBranch, GitFork } from "lucide-react";
import {
  SourceIcon,
  VendorIcon,
  dominantModelId,
  formatProviderLabel,
  shortenModelId,
} from "./BrandIcons";
import { MetricGrid, buildMetricLookup } from "./MetricGrid";
import {
  MiniSparkline,
  MultiSeriesLineChart,
  PulseOutlierStrip,
  compactTelemetryNum,
  type LineSeriesPoint,
  type PercentileOverlay,
  type PulseBucketItem,
  type SegmentLegendItem,
} from "./TelemetryCharts";
import { Badge } from "./primitives";
import type {
  AnalyzedProjectDto,
  CohortRowDto,
  Insight,
  MetricSchemaBundle,
  ReportEnvelopeDto,
  T3OriginLinkDto,
} from "./types";

function cleanText(s: string | undefined | null): string {
  if (!s) return "";
  return s.replace(/\s*\u00b7\s*/g, " / ");
}

function invalidationCauseLabel(cause?: string): string {
  switch (cause) {
    case "compaction":
      return "上下文压缩";
    case "model_switch":
      return "模型切换";
    case "ttl_idle_expiry":
      return "闲置缓存过期";
    case "prefix_mutation":
      return "系统前缀变更";
    default:
      return cause || "前缀重建";
  }
}

type ProjectMeasure =
  | "cost"
  | "net_loc"
  | "tcer"
  | "chr"
  | "savings"
  | "churn";
type ProjectSlice = "sessions" | "daily" | "burnup";
type ProjectSegment = "none" | "task" | "scale" | "health";
type BucketAgg = "agg" | "p50" | "p90";
type CohortDimension = "task" | "model" | "scale" | "health";

type SessionMeasure = "turn_cost" | "context" | "converge" | "dur";
type SessionPulseMode = "cost" | "tokens" | "anomaly" | "dur";
type ProjectPulseMode = "cost" | "tokens" | "anomaly" | "loc";
type SessionTableTab = "waterfall" | "files_tools";
type SessionListSort = "recent" | "cost" | "savings" | "loc" | "tcer" | "churn";

const TASK_META: Record<string, { label: string; short: string; color: string }> =
  {
    code_creation: { label: "功能创建", short: "创建", color: "#22c55e" },
    code_maintenance: { label: "维护调试", short: "维护", color: "#3b82f6" },
    non_coding: { label: "探索问答", short: "探索", color: "#a855f7" },
  };

const SCALE_META: Record<string, { label: string; color: string }> = {
  S: { label: "轻量 S (1–4轮)", color: "#38bdf8" },
  M: { label: "常规 M (5–15轮)", color: "#3b82f6" },
  L: { label: "长程 L (16+轮)", color: "#f59e0b" },
};

const ANOMALY_LABELS: Record<string, string> = {
  tool_error: "工具报错",
  retry_loop: "重试循环",
  high_churn: "高频返工",
  cache_loss: "缓存写溢价未收回",
  cost_spike: "单轮成本尖峰",
};

function shortFileName(p: string): string {
  const parts = p.split(/[/\\]/).filter(Boolean);
  if (parts.length <= 2) return parts.join("/");
  return `${parts[parts.length - 2]}/${parts[parts.length - 1]}`;
}

function fmtDayKey(ms: number | null | undefined): string {
  if (!ms || ms <= 0) return "未知";
  const d = new Date(ms);
  if (Number.isNaN(d.getTime())) return "未知";
  const yyyy = d.getFullYear();
  const mm = String(d.getMonth() + 1).padStart(2, "0");
  const dd = String(d.getDate()).padStart(2, "0");
  return `${yyyy}-${mm}-${dd}`;
}

function fmtShortDate(ms: number | null | undefined): string {
  if (!ms || ms <= 0) return "";
  const d = new Date(ms);
  if (Number.isNaN(d.getTime())) return "";
  const mm = String(d.getMonth() + 1).padStart(2, "0");
  const dd = String(d.getDate()).padStart(2, "0");
  return `${mm}/${dd}`;
}

function fmtShortDateTime(ms: number | null | undefined): string {
  if (!ms || ms <= 0) return "-";
  const d = new Date(ms);
  if (Number.isNaN(d.getTime())) return "-";
  const mm = String(d.getMonth() + 1).padStart(2, "0");
  const dd = String(d.getDate()).padStart(2, "0");
  const hh = String(d.getHours()).padStart(2, "0");
  const mi = String(d.getMinutes()).padStart(2, "0");
  return `${mm}-${dd} ${hh}:${mi}`;
}

function calcQuantiles(vals: number[]): PercentileOverlay | null {
  const clean = vals.filter((v) => Number.isFinite(v)).sort((a, b) => a - b);
  if (clean.length < 2) return null;
  const q = (p: number) => {
    const pos = p * (clean.length - 1);
    const lo = Math.floor(pos);
    const hi = Math.ceil(pos);
    return lo === hi
      ? clean[lo]
      : clean[lo] * (1 - (pos - lo)) + clean[hi] * (pos - lo);
  };
  return { p25: q(0.25), p50: q(0.5), p75: q(0.75), p90: q(0.9) };
}

function fmtUsd(v: number): string {
  const abs = Math.abs(v);
  if (abs === 0) return "$0.00";
  if (abs < 0.01) return `${v < 0 ? "-" : ""}$${abs.toFixed(4)}`;
  if (abs < 1) return `${v < 0 ? "-" : ""}$${abs.toFixed(3)}`;
  return `${v < 0 ? "-" : ""}$${abs.toFixed(2)}`;
}

function insightChipTone(
  kind: string,
): "success" | "danger" | "warn" | "native" {
  if (kind === "good") return "success";
  if (kind === "drag") return "danger";
  if (kind === "cost") return "warn";
  return "native";
}

export function ObservatoryOverview({
  project,
  activeEnvelope,
  schema,
  isAggregate,
  onSelectSession,
  onOpenTranscript,
  onJumpTurn,
  onOpenModels,
  onOpenInsights,
  onJumpT3Origin,
  drillDownFilter,
  onClearDrillDown,
}: {
  project: AnalyzedProjectDto;
  activeEnvelope: ReportEnvelopeDto;
  schema: MetricSchemaBundle;
  isAggregate: boolean;
  onSelectSession: (idx: number) => void;
  onOpenTranscript: (idx: number) => void;
  onJumpTurn?: (turnIndex: number) => void;
  onOpenModels?: () => void;
  onOpenInsights?: () => void;
  onJumpT3Origin?: (origin: T3OriginLinkDto) => void;
  drillDownFilter?: { indices: number[]; label: string } | null;
  onClearDrillDown?: () => void;
}) {
  // Linear Insights + Langfuse Unified Analytical Controls
  const [projMeasure, setProjMeasure] = useState<ProjectMeasure>("cost");
  const [projSlice, setProjSlice] = useState<ProjectSlice>("burnup");
  const [projSegment, setProjSegment] = useState<ProjectSegment>("task");
  const [bucketAgg, setBucketAgg] = useState<BucketAgg>("agg");
  const [cohortDim, setCohortDim] = useState<CohortDimension>("task");
  const [projPulseMode, setProjPulseMode] = useState<ProjectPulseMode>("cost");
  const [projPulseRange, setProjPulseRange] = useState<[number, number] | null>(
    null,
  );

  // Interactive Slice Facet Filters (Linear Insights click-to-filter)
  const [sourceFilter, setSourceFilter] = useState<string | null>(null);
  const [taskFilter, setTaskFilter] = useState<string | null>(null);
  const [scaleFilter, setScaleFilter] = useState<string | null>(null);
  const [healthFilter, setHealthFilter] = useState<"healthy" | "anomaly" | null>(
    null,
  );
  const [modelFilter, setModelFilter] = useState<string | null>(null);
  const [tailOnly, setTailOnly] = useState<boolean>(false);

  // Single-Session Controls
  const [sessMeasure, setSessMeasure] = useState<SessionMeasure>("turn_cost");
  const [sessPulseMode, setSessPulseMode] = useState<SessionPulseMode>("cost");
  const [sessPulseRange, setSessPulseRange] = useState<[number, number] | null>(
    null,
  );
  const [sessTableTab, setSessTableTab] = useState<SessionTableTab>("waterfall");

  // Bidirectional Chart <-> Table Hover Linking
  const [linkedSessionOrigIdx, setLinkedSessionOrigIdx] = useState<
    number | null
  >(null);
  const [linkedTurnIdx, setLinkedTurnIdx] = useState<number | null>(null);

  const [listSort, setListSort] = useState<SessionListSort>("recent");
  const [showAllRows, setShowAllRows] = useState(false);

  const sourceCounts = useMemo(() => {
    const map = new Map<string, number>();
    for (const s of project.sessions) {
      const src = s.report.meta.source;
      map.set(src, (map.get(src) ?? 0) + 1);
    }
    const order = ["claude", "codex", "opencode", "omp", "pi", "antigravity", "t3"];
    return Array.from(map.entries())
      .map(([source, count]) => ({ source, count }))
      .sort((a, b) => {
        const ia = order.indexOf(a.source);
        const ib = order.indexOf(b.source);
        return (ia < 0 ? 99 : ia) - (ib < 0 ? 99 : ib) || b.count - a.count;
      });
  }, [project.sessions]);

  const isMultiSourceWorkspace = sourceCounts.length > 1;

  useEffect(() => {
    if (
      sourceFilter &&
      !sourceCounts.some((entry) => entry.source === sourceFilter)
    ) {
      setSourceFilter(null);
    }
  }, [sourceFilter, sourceCounts]);

  const drillDownSet = useMemo(
    () =>
      drillDownFilter && drillDownFilter.indices.length > 0
        ? new Set(drillDownFilter.indices)
        : null,
    [drillDownFilter],
  );

  const lookup = useMemo(
    () => buildMetricLookup(schema.groups),
    [schema.groups],
  );
  const dv = activeEnvelope.display_values;
  const rep = activeEnvelope.report;
  const u = rep.usage;
  const econ = activeEnvelope.economics;
  const analytics = project.analytics;

  // Chronological sessions (oldest -> newest)
  const chronoSessions = useMemo(() => {
    return project.sessions
      .map((env, origIdx) => ({
        env,
        origIdx,
        ts:
          env.report.usage.started_at ??
          env.report.usage.ended_at ??
          origIdx * 1000,
      }))
      .sort((a, b) => a.ts - b.ts || a.origIdx - b.origIdx);
  }, [project.sessions]);

  // Project Pulse buckets (chronological sessions)
  const projectPulseBuckets: PulseBucketItem[] = useMemo(() => {
    return chronoSessions.map(({ env }, i) => {
      const r = env.report;
      const ec = env.economics;
      const tok =
        r.usage.input_tokens +
        r.usage.cache_creation_input_tokens +
        r.usage.cache_read_input_tokens +
        r.usage.output_tokens;
      const anomScore =
        (r.usage.tool_errors || 0) * 2 +
        (r.retry_loop_count || 0) * 3 +
        ((ec?.anomaly_flags.length ?? 0) > 0 ? 1 : 0);
      const val =
        projPulseMode === "cost"
          ? r.cost
          : projPulseMode === "tokens"
            ? tok
            : projPulseMode === "anomaly"
              ? anomScore
              : Math.max(0, r.net_loc ?? 0);
      return {
        label: fmtShortDate(r.usage.ended_at ?? r.usage.started_at) || `#${i + 1}`,
        value: val,
        count: 1,
        hasAnomaly: (ec?.anomaly_flags.length ?? 0) > 0,
        detail: r.meta.title?.slice(0, 14) || `#${i + 1}`,
      };
    });
  }, [chronoSessions, projPulseMode]);

  const p90CostThreshold = analytics?.distributions?.cost?.p90 ?? Infinity;

  // Apply Unified Facet Filters + Pulse Brush + Diagnostic Drill-Down to Chronological Sessions
  const filteredChronoSessions = useMemo(() => {
    return chronoSessions.filter((item, chronoIdx) => {
      if (drillDownSet && !drillDownSet.has(item.origIdx)) {
        return false;
      }
      if (
        projPulseRange &&
        (chronoIdx < projPulseRange[0] || chronoIdx > projPulseRange[1])
      ) {
        return false;
      }
      const ec = item.env.economics;
      const r = item.env.report;
      if (sourceFilter && r.meta.source !== sourceFilter) return false;
      if (taskFilter && ec?.inferred_task_category !== taskFilter) return false;
      if (scaleFilter && ec?.size_bucket !== scaleFilter) return false;
      if (healthFilter === "anomaly" && !(ec && ec.anomaly_flags.length > 0))
        return false;
      if (healthFilter === "healthy" && ec && ec.anomaly_flags.length > 0)
        return false;
      if (modelFilter) {
        const hasMod =
          r.usage.models.includes(modelFilter) ||
          Object.prototype.hasOwnProperty.call(
            r.usage.per_model || {},
            modelFilter,
          );
        if (!hasMod) return false;
      }
      if (tailOnly && r.cost < p90CostThreshold) return false;
      return true;
    });
  }, [
    chronoSessions,
    drillDownSet,
    projPulseRange,
    sourceFilter,
    taskFilter,
    scaleFilter,
    healthFilter,
    modelFilter,
    tailOnly,
    p90CostThreshold,
  ]);

  const hasActiveProjFilter = Boolean(
    drillDownSet ||
      sourceFilter ||
      projPulseRange ||
      taskFilter ||
      scaleFilter ||
      healthFilter ||
      modelFilter ||
      tailOnly,
  );

  // Simpson-Safe Recomputed Aggregate over Filtered Slice (`Σ分子 ÷ Σ分母`)
  const sliceSummary = useMemo(() => {
    let cost = 0;
    let uncached = 0;
    let savings = 0;
    let tok = 0;
    let net = 0;
    let add = 0;
    let del = 0;
    let rew = 0;
    let prompt = 0;
    let cr = 0;
    let cw = 0;
    let inp = 0;
    let out = 0;
    let prompts = 0;
    let anomalies = 0;
    let activeMinutes = 0;
    let minStart: number | null = null;
    let maxEnd: number | null = null;
    const costVals: number[] = [];
    const tcerVals: number[] = [];
    const chrVals: number[] = [];

    for (const { env } of filteredChronoSessions) {
      const r = env.report;
      const u2 = r.usage;
      cost += r.cost;
      costVals.push(r.cost);
      if (r.tcer !== null && Number.isFinite(r.tcer)) tcerVals.push(r.tcer);
      if (r.chr !== null && Number.isFinite(r.chr)) chrVals.push(r.chr * 100);
      uncached += env.economics?.uncached_cost_usd ?? r.cost;
      savings += env.economics?.cache_net_savings_usd ?? 0;
      tok +=
        u2.input_tokens +
        u2.cache_creation_input_tokens +
        u2.cache_read_input_tokens +
        u2.output_tokens;
      net += r.net_loc ?? 0;
      add += Math.max(0, r.code_added ?? 0);
      del += Math.max(0, r.code_deleted ?? 0);
      rew += Math.max(0, r.code_reworked ?? 0);
      prompt +=
        u2.input_tokens +
        u2.cache_creation_input_tokens +
        u2.cache_read_input_tokens;
      cr += Math.max(0, u2.cache_read_input_tokens || 0);
      cw += Math.max(0, u2.cache_creation_input_tokens || 0);
      inp += Math.max(0, u2.input_tokens || 0);
      out += Math.max(0, u2.output_tokens || 0);
      prompts += u2.user_msgs;
      if (r.active_duration_minutes && r.active_duration_minutes > 0) {
        activeMinutes += r.active_duration_minutes;
      }
      const st = u2.started_at ?? u2.ended_at ?? null;
      const en = u2.ended_at ?? u2.started_at ?? null;
      if (st && st > 0 && (minStart === null || st < minStart)) minStart = st;
      if (en && en > 0 && (maxEnd === null || en > maxEnd)) maxEnd = en;
      if ((env.economics?.anomaly_flags.length ?? 0) > 0) anomalies += 1;
    }
    const tcer = tok > 0 ? net / (tok / 1_000_000) : null;
    const cpe = net > 0 && cost > 0 ? cost / (net / 1000) : null;
    const chr = prompt > 0 ? (cr / prompt) * 100 : null;
    const churn = add > 0 ? (rew / add) * 100 : null;
    const savPct = uncached > 1e-9 ? (savings / uncached) * 100 : null;
    const costPerPrompt = prompts > 0 && cost > 0 ? cost / prompts : null;
    const costPerMt = tok > 0 && cost > 0 ? cost / (tok / 1_000_000) : null;
    const spanHours =
      minStart !== null && maxEnd !== null && maxEnd >= minStart
        ? (maxEnd - minStart) / 3_600_000
        : null;
    return {
      count: filteredChronoSessions.length,
      cost,
      uncached,
      savings,
      savPct,
      tok,
      cr,
      cw,
      inp,
      out,
      prompts,
      net,
      add,
      del,
      tcer,
      cpe,
      chr,
      churn,
      costPerPrompt,
      costPerMt,
      activeMinutes,
      spanHours,
      costDist: calcQuantiles(costVals),
      tcerDist: calcQuantiles(tcerVals),
      chrDist: calcQuantiles(chrVals),
      anomalies,
    };
  }, [filteredChronoSessions]);

  // Single-Session Turn Costs & Pulse Buckets
  const turnCosts = useMemo(() => {
    const raw = econ?.turn_costs_usd || [];
    if (raw.length === u.turn_stats.length) return raw;
    const tot = Math.max(
      1,
      u.input_tokens +
        u.cache_creation_input_tokens +
        u.cache_read_input_tokens +
        u.output_tokens,
    );
    return u.turn_stats.map(
      (t) =>
        rep.cost *
        ((t.input_tokens + t.cache_write + t.cache_read + t.output_tokens) /
          tot),
    );
  }, [econ?.turn_costs_usd, u, rep.cost]);

  const sessionPulseBuckets: PulseBucketItem[] = useMemo(() => {
    const compSet = new Set(u.compaction_turns || []);
    return u.turn_stats.map((t, i) => {
      const tok =
        t.input_tokens + t.cache_write + t.cache_read + t.output_tokens;
      const c = turnCosts[i] ?? 0;
      const durS = t.duration_ms ? t.duration_ms / 1000 : 0;
      const anom = (t.errors || 0) * 2 + (compSet.has(t.turn) ? 1 : 0);
      const val =
        sessPulseMode === "cost"
          ? c
          : sessPulseMode === "tokens"
            ? tok
            : sessPulseMode === "anomaly"
              ? anom
              : durS;
      return {
        label: `#${t.turn + 1}`,
        value: val,
        count: 1,
        hasAnomaly: t.errors > 0,
        detail: t.model ? shortenModelId(t.model) : undefined,
      };
    });
  }, [u.turn_stats, u.compaction_turns, turnCosts, sessPulseMode]);

  const visibleTurnIndices = useMemo(() => {
    return u.turn_stats
      .map((_, i) => i)
      .filter(
        (i) =>
          !sessPulseRange ||
          (i >= sessPulseRange[0] && i <= sessPulseRange[1]),
      );
  }, [u.turn_stats, sessPulseRange]);

  // Sparkline data
  const sparkData = useMemo(() => {
    if (isAggregate) {
      return {
        cost: filteredChronoSessions.map((x) => x.env.report.cost),
        tokens: filteredChronoSessions.map(
          (x) =>
            x.env.report.usage.input_tokens +
            x.env.report.usage.cache_creation_input_tokens +
            x.env.report.usage.cache_read_input_tokens +
            x.env.report.usage.output_tokens,
        ),
        tcer: filteredChronoSessions
          .map((x) => x.env.report.tcer)
          .filter((v): v is number => v !== null && Number.isFinite(v)),
      };
    }
    return {
      cost: visibleTurnIndices.map((i) => turnCosts[i] ?? 0),
      tokens: visibleTurnIndices.map((i) => {
        const t = u.turn_stats[i];
        return t.input_tokens + t.cache_write + t.cache_read + t.output_tokens;
      }),
      tcer: visibleTurnIndices.map((i) => u.turn_stats[i].output_tokens),
    };
  }, [
    isAggregate,
    filteredChronoSessions,
    visibleTurnIndices,
    turnCosts,
    u.turn_stats,
  ]);

  // Unified Analytical Chart Builder (Linear Insights Measure x Slice x Segment + Percentiles)
  const explorerChart = useMemo(() => {
    const measureMeta: Record<
      ProjectMeasure,
      {
        label: string;
        color: string;
        unit?: string;
        fmt: (v: number) => string;
        extract: (env: ReportEnvelopeDto) => number | null;
      }
    > = {
      cost: {
        label: "计费成本",
        color: "#f59e0b",
        fmt: fmtUsd,
        extract: (e) => e.report.cost,
      },
      net_loc: {
        label: "代码净增",
        color: "#3b82f6",
        unit: "行",
        fmt: (v) => compactTelemetryNum(Math.round(v)),
        extract: (e) => e.report.net_loc,
      },
      tcer: {
        label: "TCER",
        color: "#eab308",
        unit: "行/MT",
        fmt: (v) => compactTelemetryNum(Math.round(v)),
        extract: (e) => e.report.tcer,
      },
      chr: {
        label: "缓存命中率",
        color: "#10b981",
        fmt: (v) => `${v.toFixed(1)}%`,
        extract: (e) => (e.report.chr !== null ? e.report.chr * 100 : null),
      },
      savings: {
        label: "缓存净省",
        color: "#22c55e",
        fmt: fmtUsd,
        extract: (e) => e.economics?.cache_net_savings_usd ?? 0,
      },
      churn: {
        label: "自返工率",
        color: "#f97316",
        fmt: (v) => `${v.toFixed(1)}%`,
        extract: (e) =>
          e.report.churn_ratio !== null ? e.report.churn_ratio * 100 : null,
      },
    };

    if (isAggregate) {
      const mm = measureMeta[projMeasure];

      const resolveSegment = (
        env: ReportEnvelopeDto,
      ): { color?: string; label?: string } => {
        if (projSegment === "none") return {};
        const ec = env.economics;
        if (projSegment === "task") {
          const cat = ec?.inferred_task_category || "code_maintenance";
          const tm = TASK_META[cat] ?? TASK_META.code_maintenance;
          return { color: tm.color, label: tm.label };
        }
        if (projSegment === "scale") {
          const sb = ec?.size_bucket || "M";
          const sm = SCALE_META[sb] ?? SCALE_META.M;
          return { color: sm.color, label: sm.label };
        }
        const isAnom = (ec?.anomaly_flags.length ?? 0) > 0;
        return {
          color: isAnom ? "#ef4444" : "#22c55e",
          label: isAnom ? "异常损耗" : "平稳收敛",
        };
      };

      const segmentLegend: SegmentLegendItem[] =
        projSlice === "burnup" || projSlice === "daily" || projSegment === "none"
          ? []
          : projSegment === "task"
            ? Object.entries(TASK_META).map(([key, v]) => ({
                key,
                label: v.label,
                color: v.color,
              }))
            : projSegment === "scale"
              ? Object.entries(SCALE_META).map(([key, v]) => ({
                  key,
                  label: v.label,
                  color: v.color,
                }))
              : [
                  { key: "healthy", label: "平稳收敛", color: "#22c55e" },
                  { key: "anomaly", label: "异常损耗", color: "#ef4444" },
                ];

      if (projSlice === "burnup") {
        let cumCost = 0;
        let cumLoc = 0;
        const pts: LineSeriesPoint[] = filteredChronoSessions.map(
          (item, idx) => {
            const r = item.env.report;
            cumCost += r.cost;
            cumLoc += r.net_loc ?? 0;
            const seg = resolveSegment(item.env);
            return {
              xLabel:
                fmtShortDate(r.usage.ended_at ?? r.usage.started_at) ||
                `#${idx + 1}`,
              title:
                r.meta.title ||
                r.meta.session_id?.slice(0, 10) ||
                `会话 #${idx + 1}`,
              subtitle: fmtShortDateTime(
                r.usage.ended_at ?? r.usage.started_at,
              ),
              y1: Number(cumCost.toFixed(4)),
              y2: cumLoc,
              segmentLabel: seg.label,
              marker:
                (item.env.economics?.anomaly_flags.length ?? 0) > 0
                  ? "error"
                  : null,
              extraLines: [
                `单次 ${fmtUsd(r.cost)}  净增 ${(r.net_loc ?? 0) >= 0 ? "+" : ""}${r.net_loc ?? 0} 行`,
              ],
            };
          },
        );
        const extIdx =
          linkedSessionOrigIdx !== null
            ? filteredChronoSessions.findIndex(
                (x) => x.origIdx === linkedSessionOrigIdx,
              )
            : null;
        return {
          points: pts,
          primary: {
            label: "累计成本",
            color: "#f59e0b",
            format: fmtUsd,
          },
          secondary: {
            label: "累计净增行",
            color: "#3b82f6",
            unit: "行",
            format: (v: number) => compactTelemetryNum(Math.round(v)),
          },
          dualAxis: true,
          percentiles: null,
          segmentLegend: [],
          externalHoverIdx: extIdx !== null && extIdx >= 0 ? extIdx : null,
          onHoverIdx: (idx: number | null) => {
            setLinkedSessionOrigIdx(
              idx !== null && filteredChronoSessions[idx]
                ? filteredChronoSessions[idx].origIdx
                : null,
            );
          },
          onPick: (idx: number) => {
            const hit = filteredChronoSessions[idx];
            if (hit) onSelectSession(hit.origIdx);
          },
        };
      }

      if (projSlice === "daily") {
        const byDay = new Map<string, typeof filteredChronoSessions>();
        for (const item of filteredChronoSessions) {
          const dk = fmtDayKey(
            item.env.report.usage.ended_at ?? item.env.report.usage.started_at,
          );
          const list = byDay.get(dk) ?? [];
          list.push(item);
          byDay.set(dk, list);
        }
        const dayEntries = Array.from(byDay.entries()).sort((a, b) =>
          a[0].localeCompare(b[0]),
        );
        const pts: LineSeriesPoint[] = dayEntries.map(([day, items]) => {
          const rawVals = items
            .map((x) => mm.extract(x.env))
            .filter((v): v is number => v !== null && Number.isFinite(v));
          let yVal = 0;
          if (bucketAgg === "p50" || bucketAgg === "p90") {
            const qs = calcQuantiles(rawVals);
            if (qs) yVal = bucketAgg === "p50" ? qs.p50 : qs.p90;
            else if (rawVals.length === 1) yVal = rawVals[0];
          } else {
            // Simpson-safe aggregate for ratios, Sum for additive measures
            if (projMeasure === "cost" || projMeasure === "net_loc" || projMeasure === "savings") {
              yVal = rawVals.reduce((a, b) => a + b, 0);
            } else if (projMeasure === "tcer") {
              const sLoc = items.reduce(
                (a, x) => a + (x.env.report.net_loc ?? 0),
                0,
              );
              const sTok = items.reduce(
                (a, x) =>
                  a +
                  x.env.report.usage.input_tokens +
                  x.env.report.usage.cache_creation_input_tokens +
                  x.env.report.usage.cache_read_input_tokens +
                  x.env.report.usage.output_tokens,
                0,
              );
              yVal = sTok > 0 ? sLoc / (sTok / 1_000_000) : 0;
            } else if (projMeasure === "chr") {
              const sPr = items.reduce(
                (a, x) =>
                  a +
                  x.env.report.usage.input_tokens +
                  x.env.report.usage.cache_creation_input_tokens +
                  x.env.report.usage.cache_read_input_tokens,
                0,
              );
              const sCr = items.reduce(
                (a, x) => a + x.env.report.usage.cache_read_input_tokens,
                0,
              );
              yVal = sPr > 0 ? (sCr / sPr) * 100 : 0;
            } else {
              const sAdd = items.reduce(
                (a, x) => a + Math.max(0, x.env.report.code_added ?? 0),
                0,
              );
              const sRew = items.reduce(
                (a, x) => a + Math.max(0, x.env.report.code_reworked ?? 0),
                0,
              );
              yVal = sAdd > 0 ? (sRew / sAdd) * 100 : 0;
            }
          }
          const dayCost = items.reduce((a, x) => a + x.env.report.cost, 0);
          return {
            xLabel: day.slice(5),
            title: day,
            subtitle: `${items.length} 个会话  总成本 ${fmtUsd(dayCost)}`,
            y1: yVal,
          };
        });
        return {
          points: pts,
          primary: {
            label: `${mm.label} (${bucketAgg === "agg" ? "聚合" : bucketAgg.toUpperCase()})`,
            color: mm.color,
            unit: mm.unit,
            format: mm.fmt,
          },
          secondary: undefined,
          dualAxis: false,
          percentiles: calcQuantiles(pts.map((p) => p.y1)),
          segmentLegend: [],
          externalHoverIdx: null,
          onHoverIdx: undefined,
          onPick: undefined,
        };
      }

      // projSlice === "sessions" (Per-session distribution with P25-P75 band & P50/P90 lines!)
      const valid = filteredChronoSessions.filter((x) => {
        const v = mm.extract(x.env);
        return v !== null && Number.isFinite(v);
      });
      const pts: LineSeriesPoint[] = valid.map((item, idx) => {
        const r = item.env.report;
        const v = mm.extract(item.env) ?? 0;
        const seg = resolveSegment(item.env);
        return {
          xLabel:
            fmtShortDate(r.usage.ended_at ?? r.usage.started_at) ||
            `#${idx + 1}`,
          title:
            r.meta.title ||
            r.meta.session_id?.slice(0, 10) ||
            `会话 #${idx + 1}`,
          subtitle: fmtShortDateTime(r.usage.ended_at ?? r.usage.started_at),
          y1: v,
          pointColor: seg.color,
          segmentLabel: seg.label,
          extraLines: [
            `成本 ${fmtUsd(r.cost)}  净增 ${r.net_loc ?? 0} 行`,
          ],
        };
      });
      const extIdx =
        linkedSessionOrigIdx !== null
          ? valid.findIndex((x) => x.origIdx === linkedSessionOrigIdx)
          : null;
      return {
        points: pts,
        primary: {
          label: mm.label,
          color: mm.color,
          unit: mm.unit,
          format: mm.fmt,
        },
        secondary: undefined,
        dualAxis: false,
        percentiles: calcQuantiles(pts.map((p) => p.y1)),
        segmentLegend,
        externalHoverIdx: extIdx !== null && extIdx >= 0 ? extIdx : null,
        onHoverIdx: (idx: number | null) => {
          setLinkedSessionOrigIdx(
            idx !== null && valid[idx] ? valid[idx].origIdx : null,
          );
        },
        onPick: (idx: number) => {
          const hit = valid[idx];
          if (hit) onSelectSession(hit.origIdx);
        },
      };
    }

    // Single-Session View: Turn-level Analytical Chart
    const compSet = new Set(u.compaction_turns || []);
    const locByTurn = new Map<number, [number, number]>();
    for (const [tIdx, add, del] of u.turn_net_locs || []) {
      const prev = locByTurn.get(tIdx) ?? [0, 0];
      locByTurn.set(tIdx, [prev[0] + add, prev[1] + del]);
    }

    const extTurnPos =
      linkedTurnIdx !== null
        ? visibleTurnIndices.indexOf(linkedTurnIdx)
        : -1;

    if (sessMeasure === "turn_cost") {
      const pts: LineSeriesPoint[] = visibleTurnIndices.map((i) => {
        const t = u.turn_stats[i];
        const c = turnCosts[i] ?? 0;
        const share = rep.cost > 1e-9 ? (c / rep.cost) * 100 : 0;
        return {
          xLabel: `#${t.turn + 1}`,
          title: `回合 #${t.turn + 1}`,
          subtitle: t.model ? shortenModelId(t.model) : undefined,
          y1: c,
          marker: compSet.has(t.turn)
            ? "compaction"
            : t.errors > 0
              ? "error"
              : null,
          extraLines: [
            `占全会话 ${share.toFixed(1)}%${t.tool_calls > 0 ? `  工具 ${t.tool_calls}` : ""}${t.errors > 0 ? `  报错 ${t.errors}` : ""}`,
          ],
        };
      });
      return {
        points: pts,
        primary: {
          label: "单轮成本",
          color: "#f59e0b",
          format: fmtUsd,
        },
        secondary: undefined,
        dualAxis: false,
        percentiles: calcQuantiles(pts.map((p) => p.y1)),
        segmentLegend: [],
        externalHoverIdx: extTurnPos >= 0 ? extTurnPos : null,
        onHoverIdx: (pos: number | null) =>
          setLinkedTurnIdx(pos !== null ? visibleTurnIndices[pos] ?? null : null),
        onPick: (pos: number) => {
          const origI = visibleTurnIndices[pos];
          const t = origI !== undefined ? u.turn_stats[origI] : undefined;
          if (t && onJumpTurn) onJumpTurn(t.turn);
        },
      };
    }

    if (sessMeasure === "converge") {
      let cumCost = 0;
      let cumLoc = 0;
      const pts: LineSeriesPoint[] = visibleTurnIndices.map((i) => {
        const t = u.turn_stats[i];
        cumCost += turnCosts[i] ?? 0;
        const ld = locByTurn.get(t.turn);
        cumLoc += ld ? ld[0] - ld[1] : 0;
        return {
          xLabel: `#${t.turn + 1}`,
          title: `回合 #${t.turn + 1}`,
          subtitle: t.model ? shortenModelId(t.model) : undefined,
          y1: cumCost,
          y2: cumLoc,
          marker: compSet.has(t.turn)
            ? "compaction"
            : t.errors > 0
              ? "error"
              : null,
        };
      });
      return {
        points: pts,
        primary: {
          label: "累计成本",
          color: "#f59e0b",
          format: fmtUsd,
        },
        secondary: {
          label: "累计净增行",
          color: "#3b82f6",
          unit: "行",
          format: (v: number) => compactTelemetryNum(Math.round(v)),
        },
        dualAxis: true,
        percentiles: null,
        segmentLegend: [],
        externalHoverIdx: extTurnPos >= 0 ? extTurnPos : null,
        onHoverIdx: (pos: number | null) =>
          setLinkedTurnIdx(pos !== null ? visibleTurnIndices[pos] ?? null : null),
        onPick: (pos: number) => {
          const origI = visibleTurnIndices[pos];
          const t = origI !== undefined ? u.turn_stats[origI] : undefined;
          if (t && onJumpTurn) onJumpTurn(t.turn);
        },
      };
    }

    if (sessMeasure === "dur") {
      const pts: LineSeriesPoint[] = visibleTurnIndices.map((i) => {
        const t = u.turn_stats[i];
        return {
          xLabel: `#${t.turn + 1}`,
          title: `回合 #${t.turn + 1}`,
          subtitle: t.model ? shortenModelId(t.model) : undefined,
          y1: t.duration_ms ? Number((t.duration_ms / 1000).toFixed(1)) : 0,
          marker: t.errors > 0 ? "error" : null,
        };
      });
      return {
        points: pts,
        primary: {
          label: "响应耗时",
          color: "#38bdf8",
          format: (v: number) => `${v.toFixed(1)}s`,
        },
        secondary: undefined,
        dualAxis: false,
        percentiles: calcQuantiles(pts.map((p) => p.y1)),
        segmentLegend: [],
        externalHoverIdx: extTurnPos >= 0 ? extTurnPos : null,
        onHoverIdx: (pos: number | null) =>
          setLinkedTurnIdx(pos !== null ? visibleTurnIndices[pos] ?? null : null),
        onPick: (pos: number) => {
          const origI = visibleTurnIndices[pos];
          const t = origI !== undefined ? u.turn_stats[origI] : undefined;
          if (t && onJumpTurn) onJumpTurn(t.turn);
        },
      };
    }

    // sessMeasure === "context"
    const pts: LineSeriesPoint[] = visibleTurnIndices.map((i) => {
      const t = u.turn_stats[i];
      const totalIn = t.input_tokens + t.cache_write + t.cache_read;
      return {
        xLabel: `#${t.turn + 1}`,
        title: `回合 #${t.turn + 1}`,
        subtitle: t.model ? shortenModelId(t.model) : undefined,
        y1: totalIn,
        y2: t.output_tokens,
        marker: compSet.has(t.turn)
          ? "compaction"
          : t.errors > 0
            ? "error"
            : null,
        extraLines: [
          `单轮 ${fmtUsd(turnCosts[i] ?? 0)}${compSet.has(t.turn) ? "  上下文压缩" : ""}`,
        ],
      };
    });
    return {
      points: pts,
      primary: {
        label: "输入上下文",
        color: "#3b82f6",
        format: compactTelemetryNum,
      },
      secondary: {
        label: "输出 Token",
        color: "#22d3ee",
        format: compactTelemetryNum,
      },
      dualAxis: true,
      percentiles: null,
      segmentLegend: [],
      externalHoverIdx: extTurnPos >= 0 ? extTurnPos : null,
      onHoverIdx: (pos: number | null) =>
        setLinkedTurnIdx(pos !== null ? visibleTurnIndices[pos] ?? null : null),
      onPick: (pos: number) => {
        const origI = visibleTurnIndices[pos];
        const t = origI !== undefined ? u.turn_stats[origI] : undefined;
        if (t && onJumpTurn) onJumpTurn(t.turn);
      },
    };
  }, [
    isAggregate,
    projMeasure,
    projSlice,
    projSegment,
    bucketAgg,
    filteredChronoSessions,
    linkedSessionOrigIdx,
    sessMeasure,
    visibleTurnIndices,
    u.turn_stats,
    u.compaction_turns,
    u.turn_net_locs,
    turnCosts,
    rep.cost,
    linkedTurnIdx,
  ]);

  // Token Composition Stacked Segments (Slice-Aware when Filtering)
  const tokenSegments = useMemo(() => {
    const useSlice = isAggregate && hasActiveProjFilter;
    const cr = useSlice
      ? sliceSummary.cr
      : Math.max(0, u.cache_read_input_tokens || 0);
    const cw = useSlice
      ? sliceSummary.cw
      : Math.max(0, u.cache_creation_input_tokens || 0);
    const inp = useSlice ? sliceSummary.inp : Math.max(0, u.input_tokens || 0);
    const out = useSlice ? sliceSummary.out : Math.max(0, u.output_tokens || 0);
    const sum = cr + cw + inp + out;
    if (sum <= 0) return [];
    return [
      {
        key: "cr",
        label: "缓存读",
        val: cr,
        pct: (cr / sum) * 100,
        color: "#10b981",
      },
      {
        key: "cw",
        label: "缓存写",
        val: cw,
        pct: (cw / sum) * 100,
        color: "#f59e0b",
      },
      {
        key: "in",
        label: "输入",
        val: inp,
        pct: (inp / sum) * 100,
        color: "#3b82f6",
      },
      {
        key: "out",
        label: "输出",
        val: out,
        pct: (out / sum) * 100,
        color: "#38bdf8",
      },
    ];
  }, [u, isAggregate, hasActiveProjFilter, sliceSummary]);

  // Single-session / Project Model Ranked List
  const modelList = useMemo(() => {
    if (isAggregate && project.models.length > 0) {
      return project.models.slice(0, 6).map((m) => ({
        id: m.comparison.model_id,
        name:
          m.comparison.display_name || shortenModelId(m.comparison.model_id),
        costShare: m.comparison.cost_share,
        tokShare: m.comparison.token_share,
        cost: m.comparison.cost,
        tok:
          m.comparison.input_tokens +
          m.comparison.output_tokens +
          m.comparison.cache_creation_tokens +
          m.comparison.cache_read_tokens,
        sessions: m.comparison.session_count,
        cpd: m.comparison.code_per_dollar,
      }));
    }
    const entries = Object.entries(u.per_model || {});
    let totalTok = 0;
    const rows = entries.map(([id, mu]) => {
      const tok =
        (mu.input_tokens || 0) +
        (mu.cache_creation_input_tokens || 0) +
        (mu.cache_read_input_tokens || 0) +
        (mu.output_tokens || 0);
      totalTok += tok;
      return { id, tok };
    });
    rows.sort((a, b) => b.tok - a.tok);
    return rows.slice(0, 6).map((r) => {
      const pct = totalTok > 0 ? (r.tok / totalTok) * 100 : 0;
      return {
        id: r.id,
        name: shortenModelId(r.id),
        costShare: pct,
        tokShare: pct,
        cost: -1,
        tok: r.tok,
        sessions: 1,
        cpd: null,
      };
    });
  }, [isAggregate, project.models, u.per_model]);

  // Project Session Workbench Table Rows (sorted over filteredChronoSessions)
  const tableSessions = useMemo(() => {
    const items = [...filteredChronoSessions];
    const maxTok = Math.max(
      1,
      ...items.map(
        (x) =>
          x.env.report.usage.input_tokens +
          x.env.report.usage.cache_creation_input_tokens +
          x.env.report.usage.cache_read_input_tokens +
          x.env.report.usage.output_tokens,
      ),
    );
    const maxCost = Math.max(
      1e-6,
      ...items.map((x) => Math.max(0, x.env.report.cost)),
    );

    items.sort((a, b) => {
      if (listSort === "cost") return b.env.report.cost - a.env.report.cost;
      if (listSort === "savings")
        return (
          (b.env.economics?.cache_net_savings_usd ?? 0) -
          (a.env.economics?.cache_net_savings_usd ?? 0)
        );
      if (listSort === "loc")
        return (b.env.report.net_loc ?? -1e9) - (a.env.report.net_loc ?? -1e9);
      if (listSort === "tcer")
        return (b.env.report.tcer ?? -1e9) - (a.env.report.tcer ?? -1e9);
      if (listSort === "churn")
        return (
          (b.env.report.churn_ratio ?? -1) - (a.env.report.churn_ratio ?? -1)
        );
      return b.ts - a.ts || a.origIdx - b.origIdx;
    });

    return items.map((x) => {
      const u2 = x.env.report.usage;
      const tot =
        u2.input_tokens +
        u2.cache_creation_input_tokens +
        u2.cache_read_input_tokens +
        u2.output_tokens;
      return {
        ...x,
        totalTok: tot,
        tokWidthPct: (tot / maxTok) * 100,
        costWidthPct: (Math.max(0, x.env.report.cost) / maxCost) * 100,
      };
    });
  }, [filteredChronoSessions, listSort]);

  // Single-Session Turn Waterfall Data
  const turnWaterfallRows = useMemo(() => {
    const compSet = new Set(u.compaction_turns || []);
    const locMap = new Map<number, [number, number]>();
    for (const [tIdx, add, del] of u.turn_net_locs || []) {
      const prev = locMap.get(tIdx) ?? [0, 0];
      locMap.set(tIdx, [prev[0] + add, prev[1] + del]);
    }
    const maxTurnTok = Math.max(
      1,
      ...u.turn_stats.map(
        (t) => t.input_tokens + t.cache_write + t.cache_read + t.output_tokens,
      ),
    );
    const durQs = calcQuantiles(
      u.turn_stats
        .map((t) => (t.duration_ms ? t.duration_ms / 1000 : 0))
        .filter((v) => v > 0),
    );
    const maxDurS = Math.max(
      1,
      ...u.turn_stats.map((t) => (t.duration_ms ? t.duration_ms / 1000 : 0)),
    );

    return visibleTurnIndices.map((idx) => {
      const t = u.turn_stats[idx];
      const tot =
        t.input_tokens + t.cache_write + t.cache_read + t.output_tokens;
      const c = turnCosts[idx] ?? 0;
      const costShare = rep.cost > 1e-9 ? (c / rep.cost) * 100 : 0;
      const ld = locMap.get(t.turn);
      const durS = t.duration_ms ? t.duration_ms / 1000 : null;
      return {
        idx,
        turn: t,
        tot,
        barScalePct: (tot / maxTurnTok) * 100,
        crPct: tot > 0 ? (t.cache_read / tot) * 100 : 0,
        cwPct: tot > 0 ? (t.cache_write / tot) * 100 : 0,
        inPct: tot > 0 ? (t.input_tokens / tot) * 100 : 0,
        outPct: tot > 0 ? (t.output_tokens / tot) * 100 : 0,
        cost: c,
        costShare,
        locAdd: ld ? ld[0] : 0,
        locDel: ld ? ld[1] : 0,
        isCompaction: compSet.has(t.turn),
        isSpike:
          rep.turn_cost_spike_turn !== null &&
          rep.turn_cost_spike_turn === t.turn,
        durS,
        durBarPct: durS !== null ? (durS / maxDurS) * 100 : 0,
        isSlowTail: durS !== null && durQs !== null && durS >= durQs.p90,
      };
    });
  }, [
    visibleTurnIndices,
    u.turn_stats,
    u.compaction_turns,
    u.turn_net_locs,
    turnCosts,
    rep.cost,
    rep.turn_cost_spike_turn,
  ]);

  // Tool Calls & Session Files for secondary tab / panel
  const toolRows = useMemo(() => {
    const calls = u.tool_calls || {};
    const errs = u.tool_errors_by_tool || {};
    const arr = Object.entries(calls)
      .map(([name, cnt]) => ({
        name,
        count: Number(cnt || 0),
        errors: Number(errs[name] || 0),
      }))
      .filter((x) => x.count > 0)
      .sort((a, b) => b.count - a.count || a.name.localeCompare(b.name));
    const total = arr.reduce((acc, x) => acc + x.count, 0);
    const maxCnt = arr[0]?.count || 1;
    return arr.slice(0, 7).map((r) => ({
      ...r,
      pct: total > 0 ? (r.count / total) * 100 : 0,
      barPct: (r.count / maxCnt) * 100,
    }));
  }, [u.tool_calls, u.tool_errors_by_tool]);

  const sessionFileRows = useMemo(() => {
    const ftd = rep.files_touched_details || {};
    const churn = rep.high_churn_details || {};
    const entries = Object.entries(ftd)
      .map(([path, ops]) => ({
        path,
        ops: Number(ops || 0),
        churnCount: Number(churn[path] || 0),
      }))
      .sort((a, b) => b.ops - a.ops || a.path.localeCompare(b.path));
    const maxOps = entries[0]?.ops || 1;
    return entries.slice(0, 8).map((e) => ({
      ...e,
      barPct: (e.ops / maxOps) * 100,
    }));
  }, [rep.files_touched_details, rep.high_churn_details]);

  const activeInsights: Insight[] = isAggregate
    ? project.project_insights
    : activeEnvelope.insights;

  // Context numbers for Layer 1 Hero KPI Strip
  const kpiCostVal =
    isAggregate && hasActiveProjFilter
      ? fmtUsd(sliceSummary.cost)
      : (dv.cost ?? "-");
  const kpiTokVal =
    isAggregate && hasActiveProjFilter
      ? compactTelemetryNum(sliceSummary.tok)
      : compactTelemetryNum(
          (u.input_tokens || 0) +
            (u.cache_creation_input_tokens || 0) +
            (u.cache_read_input_tokens || 0) +
            (u.output_tokens || 0),
        );
  const kpiNetVal =
    isAggregate && hasActiveProjFilter
      ? sliceSummary.net.toLocaleString()
      : (dv.net_loc ?? "-");
  const kpiTcerVal =
    isAggregate && hasActiveProjFilter
      ? sliceSummary.tcer !== null
        ? sliceSummary.tcer.toFixed(1)
        : "-"
      : (dv.tcer ?? "-");

  const effSavings =
    isAggregate && hasActiveProjFilter
      ? sliceSummary.savings
      : (econ?.cache_net_savings_usd ?? 0);
  const effSavingsPct =
    isAggregate && hasActiveProjFilter
      ? sliceSummary.savPct
      : (econ?.cache_savings_pct ?? null);
  const effUncached =
    isAggregate && hasActiveProjFilter
      ? sliceSummary.uncached
      : (econ?.uncached_cost_usd ?? rep.cost);

  const addedLines =
    isAggregate && hasActiveProjFilter
      ? sliceSummary.add
      : Math.max(0, rep.code_added ?? 0);
  const deletedLines =
    isAggregate && hasActiveProjFilter
      ? sliceSummary.del
      : Math.max(0, rep.code_deleted ?? 0);
  const locSum = addedLines + deletedLines;
  const addBarPct = locSum > 0 ? (addedLines / locSum) * 100 : 100;

  const costDist =
    isAggregate && hasActiveProjFilter
      ? sliceSummary.costDist
      : analytics?.distributions?.cost;
  const tcerDist =
    isAggregate && hasActiveProjFilter
      ? sliceSummary.tcerDist
      : analytics?.distributions?.tcer;
  const chrDist =
    isAggregate && hasActiveProjFilter
      ? sliceSummary.chrDist
      : analytics?.distributions?.chr;
  const costTrendPct = analytics?.recent_vs_prior_cost_pct ?? null;
  const tcerTrendPct = analytics?.recent_vs_prior_tcer_pct ?? null;

  const renderCohortRows = (
    rows: CohortRowDto[],
    activeKey: string | null,
    onToggle: (k: string) => void,
  ) => {
    if (!rows || rows.length === 0) {
      return (
        <div style={{ fontSize: 12, color: "var(--fg-muted)" }}>暂无分层样本</div>
      );
    }
    return (
      <div className="cohort-list">
        <div className="cohort-head">
          <span>分层 (会话)</span>
          <span title="上条琥珀色=成本占比，下条绿色=净增代码产出占比">
            成本 vs 产出占比
          </span>
          <span style={{ textAlign: "right" }}>P50 成本</span>
          <span style={{ textAlign: "right" }} title="分层聚合 TCER = Σ净增 ÷ Σ百万Token">
            TCER
          </span>
        </div>
        {rows.map((c) => {
          const isSelected = activeKey === c.key;
          return (
            <button
              key={c.key}
              type="button"
              className={`cohort-row ${isSelected ? "active" : ""}`}
              title={`点击按「${c.label}」筛选工作台\n成本 ${fmtUsd(c.total_cost)} (${c.cost_share_pct.toFixed(1)}%) | 净增 ${c.net_loc} 行 (${c.loc_share_pct.toFixed(1)}%)\n缓存净省 ${fmtUsd(c.cache_net_savings_usd)}${c.agg_cpe !== null ? ` | 千行成本 ${fmtUsd(c.agg_cpe)}` : ""}`}
              onClick={() => onToggle(c.key)}
            >
              <div className="cohort-name">
                <span>{c.label}</span>
                <small className="tcer-num">{c.session_count}</small>
              </div>

              <div className="cohort-dual-bars">
                <div className="share-bar-track" style={{ height: 5 }}>
                  <div
                    className="share-bar-fill"
                    style={{
                      width: `${Math.max(2, Math.min(100, c.cost_share_pct))}%`,
                      background:
                        c.key === "anomaly" ? "#ef4444" : "#f59e0b",
                    }}
                  />
                </div>
                <div className="share-bar-track" style={{ height: 5 }}>
                  <div
                    className="share-bar-fill"
                    style={{
                      width: `${Math.max(c.net_loc > 0 ? 2 : 0, Math.min(100, c.loc_share_pct))}%`,
                      background: "#22c55e",
                    }}
                  />
                </div>
              </div>

              <span className="tcer-num cohort-stat metric-val-cost">
                {fmtUsd(c.p50_cost)}
              </span>

              <span className="tcer-num cohort-stat metric-val-compound">
                {c.agg_tcer !== null
                  ? compactTelemetryNum(Math.round(c.agg_tcer))
                  : "-"}
              </span>
            </button>
          );
        })}
      </div>
    );
  };

  const clearAllProjFilters = () => {
    setProjPulseRange(null);
    setSourceFilter(null);
    setTaskFilter(null);
    setScaleFilter(null);
    setHealthFilter(null);
    setModelFilter(null);
    setTailOnly(false);
    onClearDrillDown?.();
  };

  return (
    <div className="obs-overview-stack">
      {/* Multi-Harness Unified Workspace Filter Bar (`[全部]` Mode) */}
      {isAggregate && isMultiSourceWorkspace && (
        <div className="ws-harness-strip">
          <span className="ws-harness-label">聚合工具源</span>
          <div className="ws-harness-pills">
            <button
              type="button"
              className={`ws-harness-pill ${sourceFilter === null ? "active" : ""}`}
              onClick={() => setSourceFilter(null)}
            >
              <span>全部</span>
              <small className="tcer-num">{project.sessions.length}</small>
            </button>
            {sourceCounts.map(({ source, count }) => (
              <button
                key={source}
                type="button"
                className={`ws-harness-pill ${sourceFilter === source ? "active" : ""}`}
                title={`点击只看 ${formatProviderLabel(source)} 在本工作区的会话`}
                onClick={() =>
                  setSourceFilter((prev) => (prev === source ? null : source))
                }
              >
                <SourceIcon source={source} size={13} />
                <span>{formatProviderLabel(source)}</span>
                <small className="tcer-num">{count}</small>
              </button>
            ))}
          </div>
        </div>
      )}

      {/* Active Facet Filter Strip (Linear Insights / Langfuse Unified Query Bar) */}
      {isAggregate && hasActiveProjFilter && (
        <div className="active-slice-bar">
          <div className="active-slice-chips">
            <span className="active-slice-label">切片筛选</span>
            {drillDownFilter && drillDownSet && (
              <button
                type="button"
                className="filter-chip"
                onClick={() => onClearDrillDown?.()}
              >
                诊断证据：{drillDownFilter.label} ×
              </button>
            )}
            {sourceFilter && (
              <button
                type="button"
                className="filter-chip"
                onClick={() => setSourceFilter(null)}
              >
                来源：{formatProviderLabel(sourceFilter)} ×
              </button>
            )}
            {taskFilter && (
              <button
                type="button"
                className="filter-chip"
                onClick={() => setTaskFilter(null)}
              >
                形态：{TASK_META[taskFilter]?.label ?? taskFilter} ×
              </button>
            )}
            {scaleFilter && (
              <button
                type="button"
                className="filter-chip"
                onClick={() => setScaleFilter(null)}
              >
                规模：{SCALE_META[scaleFilter]?.label ?? scaleFilter} ×
              </button>
            )}
            {healthFilter && (
              <button
                type="button"
                className="filter-chip"
                onClick={() => setHealthFilter(null)}
              >
                状态：{healthFilter === "anomaly" ? "异常损耗" : "平稳收敛"} ×
              </button>
            )}
            {modelFilter && (
              <button
                type="button"
                className="filter-chip"
                onClick={() => setModelFilter(null)}
              >
                模型：{shortenModelId(modelFilter)} ×
              </button>
            )}
            {tailOnly && (
              <button
                type="button"
                className="filter-chip"
                onClick={() => setTailOnly(false)}
              >
                P90 高成本长尾 ×
              </button>
            )}
            {projPulseRange && (
              <button
                type="button"
                className="filter-chip"
                onClick={() => setProjPulseRange(null)}
              >
                脉冲区间 #{projPulseRange[0] + 1}–#{projPulseRange[1] + 1} ×
              </button>
            )}
          </div>
          <div className="active-slice-summary tcer-num">
            <span>
              匹配 {sliceSummary.count}/{project.n_sessions} 会话
            </span>
            <button
              type="button"
              className="btn-link"
              onClick={clearAllProjFilters}
            >
              清除全部
            </button>
          </div>
        </div>
      )}

      {/* Single-Session T3 Origin Reverse Link & Forensic Telemetry Strip */}
      {!isAggregate &&
        Boolean(
          activeEnvelope.t3_origin ||
            activeEnvelope.subagent_breakdown ||
            rep.subagent_count > 0 ||
            rep.cache_invalidation_events > 0 ||
            (u.compaction_turns && u.compaction_turns.length > 0) ||
            rep.retry_loop_count > 0 ||
            (activeEnvelope.forensics?.cache_invalidations?.length ?? 0) > 0 ||
            (activeEnvelope.forensics?.compaction_impacts?.length ?? 0) > 0,
        ) && (
          <div className="obs-forensics-strip">
            {activeEnvelope.t3_origin && (
              <div className="obs-t3-origin-pill">
                <SourceIcon source="t3" size={13} title="T3 Code" />
                <span>
                  T3 编排源：
                  <strong>
                    {activeEnvelope.t3_origin.t3_title ||
                      activeEnvelope.t3_origin.t3_thread_id.slice(0, 12)}
                  </strong>
                </span>
                {onJumpT3Origin && (
                  <button
                    type="button"
                    className="btn btn-xs btn-orch"
                    onClick={() => onJumpT3Origin(activeEnvelope.t3_origin!)}
                  >
                    <GitBranch size={11} />
                    <span>查看编排树</span>
                    <ArrowUpRight size={11} />
                  </button>
                )}
              </div>
            )}

            {(activeEnvelope.subagent_breakdown || rep.subagent_count > 0) && (
              <span
                className="hotspot-chip tcer-num"
                title={
                  activeEnvelope.subagent_breakdown
                    ? `主线程 ${fmtUsd(activeEnvelope.subagent_breakdown.main_cost_usd)} (${compactTelemetryNum(activeEnvelope.subagent_breakdown.main_tokens)} tok) / 子代理 ${fmtUsd(activeEnvelope.subagent_breakdown.subagent_cost_usd)} (${compactTelemetryNum(activeEnvelope.subagent_breakdown.subagent_tokens)} tok)`
                    : `已将 ${rep.subagent_count} 个子代理真实消耗折叠并入本会话`
                }
              >
                <GitFork size={12} style={{ color: "var(--accent-orch-bright)" }} />
                <span>
                  子代理 {rep.subagent_count}
                  {rep.killed_subagent_count > 0
                    ? ` (含废弃 ${rep.killed_subagent_count})`
                    : ""}
                </span>
                {activeEnvelope.subagent_breakdown &&
                  activeEnvelope.subagent_breakdown.subagent_cost_usd > 0.0005 && (
                    <strong className="metric-val-cost">
                      {fmtUsd(activeEnvelope.subagent_breakdown.subagent_cost_usd)}
                      {activeEnvelope.subagent_breakdown.subagent_cost_share_pct !==
                      undefined
                        ? ` (${activeEnvelope.subagent_breakdown.subagent_cost_share_pct.toFixed(0)}%)`
                        : ""}
                    </strong>
                  )}
              </span>
            )}

            {activeEnvelope.forensics?.cache_invalidations &&
            activeEnvelope.forensics.cache_invalidations.length > 0 ? (
              activeEnvelope.forensics.cache_invalidations
                .slice(0, 3)
                .map((ev, idx) => (
                  <span
                    key={`inv-${ev.turn}-${idx}`}
                    className="hotspot-chip churn tcer-num"
                    title={`回合 #${ev.turn + 1} 触发前缀缓存重建${ev.cache_write_tokens ? `（缓存写 ${compactTelemetryNum(ev.cache_write_tokens)}）` : ""}`}
                  >
                    <span>
                      缓存重建 #{ev.turn + 1} (
                      {invalidationCauseLabel(ev.cause || ev.root_cause)})
                    </span>
                    {ev.penalty_usd !== undefined && ev.penalty_usd > 0.001 && (
                      <strong>+{fmtUsd(ev.penalty_usd)}</strong>
                    )}
                  </span>
                ))
            ) : (
              rep.cache_invalidation_events > 0 && (
                <span
                  className="hotspot-chip churn tcer-num"
                  title="会话中途出现系统提示词或上下文前缀失效导致的缓存重新写入"
                >
                  <span>缓存失效重建</span>
                  <strong>{rep.cache_invalidation_events} 次</strong>
                </span>
              )
            )}

            {activeEnvelope.forensics?.compaction_impacts &&
            activeEnvelope.forensics.compaction_impacts.length > 0 ? (
              activeEnvelope.forensics.compaction_impacts
                .slice(0, 2)
                .map((ci, idx) => (
                  <span
                    key={`cmp-${ci.turn}-${idx}`}
                    className="hotspot-chip tcer-num"
                    style={{ borderColor: "rgba(6, 182, 212, 0.35)", color: "#a5f3fc" }}
                    title={
                      ci.pre_prompt_tokens && ci.post_prompt_tokens
                        ? `压缩前 ${compactTelemetryNum(ci.pre_prompt_tokens)} → 压缩后 ${compactTelemetryNum(ci.post_prompt_tokens)}${ci.rebuild_cost_usd ? `（重建成本 ${fmtUsd(ci.rebuild_cost_usd)}）` : ""}`
                        : `回合 #${ci.turn + 1} 触发上下文压缩`
                    }
                  >
                    <span>压缩 #{ci.turn + 1}</span>
                    {ci.shrink_pct !== null && ci.shrink_pct !== undefined && (
                      <strong>-{Math.abs(ci.shrink_pct).toFixed(0)}%</strong>
                    )}
                  </span>
                ))
            ) : (
              u.compaction_turns &&
              u.compaction_turns.length > 0 && (
                <span
                  className="hotspot-chip tcer-num"
                  style={{ borderColor: "rgba(6, 182, 212, 0.35)", color: "#a5f3fc" }}
                >
                  <span>上下文压缩</span>
                  <strong>
                    {u.compaction_turns.map((t) => `#${t + 1}`).join(", ")}
                  </strong>
                </span>
              )
            )}

            {rep.retry_loop_count > 0 && (
              <span
                className="hotspot-chip churn tcer-num"
                title={`检测到对同一文件或工具的连续失败/重试循环（最长连续 ${rep.retry_loop_max_len} 步）`}
              >
                <span>重试循环</span>
                <strong>
                  {rep.retry_loop_count} 处 (最长 {rep.retry_loop_max_len} 步)
                </strong>
              </span>
            )}
          </div>
        )}

      {/* Layer 1: Context-Rich Hero KPI Strip (Distributions, Deltas & Cache ROI) */}
      <div className="obs-kpi-strip">
        {/* Card 1: Spend & Percentile / Trend Context */}
        <div
          className="obs-kpi-tile"
          title={cleanText(
            lookup.cost?.tip ||
              "按逐消息模型计价累加的真实成本（P50 为中位会话成本，P90 为前 10% 长尾成本阈值）",
          )}
        >
          <div className="obs-kpi-head">
            <span>计费成本</span>
            {isAggregate && costTrendPct !== null && !hasActiveProjFilter ? (
              <span
                className={`obs-kpi-pill tcer-num ${
                  costTrendPct > 10
                    ? "obs-kpi-pill-amber"
                    : costTrendPct < -10
                      ? "obs-kpi-pill-emerald"
                      : ""
                }`}
                title="近期半程单会话均摊成本相比前期半程的变化幅度"
              >
                {costTrendPct >= 0 ? "▲" : "▼"} {Math.abs(costTrendPct).toFixed(0)}%
              </span>
            ) : (
              dv.cost_per_mt &&
              dv.cost_per_mt !== "-" &&
              dv.cost_per_mt !== "不适用" && (
                <span className="obs-kpi-pill tcer-num" title="百万 Token 综合单价">
                  {cleanText(dv.cost_per_mt)}/MT
                </span>
              )
            )}
          </div>
          <div className="obs-kpi-main">
            <span className="obs-kpi-val metric-val-cost tcer-num">
              {cleanText(kpiCostVal)}
            </span>
            <MiniSparkline values={sparkData.cost} color="#f59e0b" />
          </div>
          <div className="obs-kpi-foot tcer-num">
            {isAggregate && costDist ? (
              <>
                <span>P50 {fmtUsd(costDist.p50)}</span>
                <span
                  className="obs-kpi-foot-link"
                  title="点击筛选前 10% 高成本长尾会话"
                  onClick={() => setTailOnly((v) => !v)}
                >
                  P90 {fmtUsd(costDist.p90)}
                </span>
              </>
            ) : (
              <>
                {econ?.cost_per_prompt_usd ? (
                  <span>单问 {fmtUsd(econ.cost_per_prompt_usd)}</span>
                ) : (
                  <span>{u.user_msgs} 次提问</span>
                )}
                {rep.turn_cost_max_share !== null && (
                  <span title="最高单回合占全会话总成本比例">
                    峰值 {(rep.turn_cost_max_share * 100).toFixed(0)}%
                    {rep.turn_cost_spike_turn !== null
                      ? ` (#${rep.turn_cost_spike_turn + 1})`
                      : ""}
                  </span>
                )}
              </>
            )}
          </div>
        </div>

        {/* Card 2: Helicone Cache Net Savings & Token Volume */}
        <div
          className="obs-kpi-tile"
          title={`无缓存按标准输入价计费需 ${fmtUsd(effUncached)}，实际含缓存读写溢价后计费 ${cleanText(kpiCostVal)}，缓存净${effSavings >= 0 ? "省" : "增"} ${fmtUsd(Math.abs(effSavings))}`}
        >
          <div className="obs-kpi-head">
            <span>缓存经济</span>
            {Math.abs(effSavings) >= 0.001 ? (
              <span
                className={`obs-kpi-pill tcer-num ${
                  effSavings >= 0
                    ? "obs-kpi-pill-emerald"
                    : "obs-kpi-pill-danger"
                }`}
              >
                {effSavings >= 0 ? `省 ${fmtUsd(effSavings)}` : `溢价 +${fmtUsd(Math.abs(effSavings))}`}
              </span>
            ) : (
              dv.chr &&
              dv.chr !== "-" &&
              dv.chr !== "不适用" && (
                <span className="obs-kpi-pill obs-kpi-pill-emerald tcer-num">
                  {cleanText(dv.chr)}
                </span>
              )
            )}
          </div>
          <div className="obs-kpi-main">
            <span className="obs-kpi-val metric-val-basic tcer-num">
              {kpiTokVal}
            </span>
            <MiniSparkline values={sparkData.tokens} color="#10b981" />
          </div>
          <div className="obs-kpi-foot tcer-num">
            <span>
              命中{" "}
              {isAggregate && hasActiveProjFilter
                ? sliceSummary.chr !== null
                  ? `${sliceSummary.chr.toFixed(1)}%`
                  : "-"
                : cleanText(dv.chr ?? "-")}
            </span>
            {effSavingsPct !== null && Math.abs(effSavingsPct) >= 0.5 ? (
              <span>
                {effSavingsPct >= 0
                  ? `降本 ${effSavingsPct.toFixed(0)}%`
                  : `增支 ${Math.abs(effSavingsPct).toFixed(0)}%`}
              </span>
            ) : (
              chrDist && <span>P50 {chrDist.p50.toFixed(0)}%</span>
            )}
          </div>
        </div>

        {/* Card 3: Code Output & Unit Economics (CPE & Rework) */}
        <div
          className="obs-kpi-tile"
          title={cleanText(
            lookup.net_loc?.tip || "会话编辑工具回放所得净增代码与文档行数",
          )}
        >
          <div className="obs-kpi-head">
            <span>代码产出</span>
            {locSum > 0 && (
              <span className="tcer-num" style={{ fontSize: 11 }}>
                <span style={{ color: "#4ade80" }}>
                  +{compactTelemetryNum(addedLines)}
                </span>
                {" / "}
                <span style={{ color: "#f87171" }}>
                  -{compactTelemetryNum(deletedLines)}
                </span>
              </span>
            )}
          </div>
          <div className="obs-kpi-main">
            <span className="obs-kpi-val metric-val-basic tcer-num">
              {cleanText(kpiNetVal)}
            </span>
            {locSum > 0 && (
              <div
                className="loc-mini-bar"
                title={`新增 ${addedLines} 行 / 删除 ${deletedLines} 行`}
              >
                <div
                  style={{
                    width: `${addBarPct}%`,
                    background: "#22c55e",
                    height: "100%",
                  }}
                />
                <div
                  style={{
                    width: `${100 - addBarPct}%`,
                    background: "#ef4444",
                    height: "100%",
                  }}
                />
              </div>
            )}
          </div>
          <div className="obs-kpi-foot tcer-num">
            <span>
              千行{" "}
              {isAggregate && hasActiveProjFilter
                ? sliceSummary.cpe !== null
                  ? fmtUsd(sliceSummary.cpe)
                  : "-"
                : dv.cpe && dv.cpe !== "不适用"
                  ? cleanText(dv.cpe)
                  : "-"}
            </span>
            <span>
              返工{" "}
              {isAggregate && hasActiveProjFilter
                ? sliceSummary.churn !== null
                  ? `${sliceSummary.churn.toFixed(1)}%`
                  : "-"
                : dv.churn && dv.churn !== "不适用"
                  ? cleanText(dv.churn)
                  : "-"}
            </span>
          </div>
        </div>

        {/* Card 4: TCER Distribution & Decay */}
        <div
          className="obs-kpi-tile"
          title={cleanText(
            lookup.tcer?.tip || "每百万计费 Token 产出的净增代码行数（含参考基准）",
          )}
        >
          <div className="obs-kpi-head">
            <span>TCER</span>
            {isAggregate && tcerTrendPct !== null && !hasActiveProjFilter ? (
              <span
                className={`obs-kpi-pill tcer-num ${
                  tcerTrendPct >= 5
                    ? "obs-kpi-pill-emerald"
                    : tcerTrendPct <= -10
                      ? "obs-kpi-pill-amber"
                      : ""
                }`}
                title="近期半程聚合 TCER 相比前期半程的变化幅度"
              >
                {tcerTrendPct >= 0 ? "▲" : "▼"} {Math.abs(tcerTrendPct).toFixed(0)}%
              </span>
            ) : (
              <span className="obs-kpi-pill obs-kpi-pill-amber">行/MT</span>
            )}
          </div>
          <div className="obs-kpi-main">
            <span className="obs-kpi-val metric-val-compound tcer-num">
              {kpiTcerVal === "不适用" ? (
                <span className="metric-val-na">不适用</span>
              ) : (
                cleanText(kpiTcerVal)
              )}
            </span>
            <MiniSparkline values={sparkData.tcer} color="#eab308" />
          </div>
          <div className="obs-kpi-foot tcer-num">
            {isAggregate && tcerDist ? (
              <>
                <span>P50 {compactTelemetryNum(Math.round(tcerDist.p50))}</span>
                <span>P90 {compactTelemetryNum(Math.round(tcerDist.p90))}</span>
              </>
            ) : (
              <>
                {rep.efficiency_decay_ratio !== null ? (
                  <span title="后半程效率与前半程效率之比（< 0.6 表示长上下文效率衰减明显）">
                    衰减比 {rep.efficiency_decay_ratio.toFixed(2)}
                  </span>
                ) : (
                  <span>先读后写 {cleanText(dv.read_before_write ?? "-")}</span>
                )}
                {econ?.tokens_per_net_loc && (
                  <span>
                    {compactTelemetryNum(Math.round(econ.tokens_per_net_loc))} tok/行
                  </span>
                )}
              </>
            )}
          </div>
        </div>

        {/* Card 5: Throughput & Outlier Triage */}
        <div
          className="obs-kpi-tile"
          title={
            isAggregate
              ? "会话吞吐、累计活跃工作时长与异常损耗会话分诊"
              : "响应轮次、工具调用与异常状态分诊"
          }
        >
          <div className="obs-kpi-head">
            <span>{isAggregate ? "吞吐与分诊" : "轮次与状态"}</span>
            {isAggregate && hasActiveProjFilter ? (
              sliceSummary.activeMinutes > 0 ? (
                <span
                  className="obs-kpi-pill tcer-num"
                  title="当前切片各会话累计活跃时长"
                >
                  活跃{" "}
                  {sliceSummary.activeMinutes >= 60
                    ? `${(sliceSummary.activeMinutes / 60).toFixed(1)}h`
                    : sliceSummary.activeMinutes >= 1
                      ? `${Math.round(sliceSummary.activeMinutes)}m`
                      : `${Math.max(1, Math.round(sliceSummary.activeMinutes * 60))}s`}
                </span>
              ) : sliceSummary.spanHours !== null ? (
                <span
                  className="obs-kpi-pill tcer-num"
                  title="当前切片首末会话起止时间跨度"
                >
                  跨度{" "}
                  {sliceSummary.spanHours < 0.1
                    ? "<0.1"
                    : sliceSummary.spanHours.toFixed(1)}{" "}
                  小时
                </span>
              ) : null
            ) : isAggregate &&
              rep.active_duration_minutes !== null &&
              rep.active_duration_minutes > 0 ? (
              <span
                className="obs-kpi-pill tcer-num"
                title={`各会话累计活跃时长${
                  dv.duration && dv.duration !== "-" && dv.duration !== "不适用"
                    ? `（首末会话日历跨度 ${cleanText(dv.duration)} ${cleanText(lookup.duration?.unit)}）`
                    : ""
                }`}
              >
                活跃{" "}
                {rep.active_duration_minutes >= 60
                  ? `${(rep.active_duration_minutes / 60).toFixed(1)}h`
                  : rep.active_duration_minutes >= 1
                    ? `${Math.round(rep.active_duration_minutes)}m`
                    : `${Math.max(1, Math.round(rep.active_duration_minutes * 60))}s`}
              </span>
            ) : (
              dv.duration &&
              dv.duration !== "-" &&
              dv.duration !== "不适用" && (
                <span
                  className="obs-kpi-pill tcer-num"
                  title={
                    isAggregate
                      ? "首末会话起止日历时间跨度"
                      : "本会话起止持续时长"
                  }
                >
                  {isAggregate ? "跨度 " : ""}
                  {cleanText(dv.duration)}
                  {lookup.duration?.unit ? ` ${cleanText(lookup.duration.unit)}` : ""}
                </span>
              )
            )}
          </div>
          <div className="obs-kpi-main">
            <span className="obs-kpi-val metric-val-basic tcer-num">
              {isAggregate
                ? `${sliceSummary.count} 会话`
                : `${visibleTurnIndices.length} 轮`}
            </span>
            {isAggregate ? (
              sliceSummary.anomalies > 0 ? (
                <button
                  type="button"
                  className={`triage-pill tcer-num ${
                    healthFilter === "anomaly" ? "active" : ""
                  }`}
                  title="点击只看触发工具报错、重试循环或高频返工的异常损耗会话"
                  onClick={() =>
                    setHealthFilter((prev) =>
                      prev === "anomaly" ? null : "anomaly",
                    )
                  }
                >
                  异常 {sliceSummary.anomalies}
                </button>
              ) : (
                <span className="obs-kpi-pill obs-kpi-pill-emerald">零异常</span>
              )
            ) : u.tool_errors > 0 || rep.retry_loop_count > 0 ? (
              <span className="triage-pill tcer-num">
                报错 {u.tool_errors}
              </span>
            ) : (
              <span className="obs-kpi-pill obs-kpi-pill-emerald">平稳</span>
            )}
          </div>
          <div className="obs-kpi-foot tcer-num">
            {isAggregate ? (
              <>
                <span>
                  单问{" "}
                  {sliceSummary.costPerPrompt !== null
                    ? fmtUsd(sliceSummary.costPerPrompt)
                    : econ?.cost_per_prompt_usd
                      ? fmtUsd(econ.cost_per_prompt_usd)
                      : "-"}
                </span>
                <span>
                  提问{" "}
                  {hasActiveProjFilter ? sliceSummary.prompts : u.user_msgs}
                </span>
              </>
            ) : (
              <>
                <span>
                  工具{" "}
                  {Object.values(u.tool_calls || {}).reduce(
                    (a, b) => a + Number(b || 0),
                    0,
                  )}{" "}
                  次
                </span>
                <span>
                  {TASK_META[econ?.inferred_task_category || ""]?.label ||
                    "开发会话"}
                </span>
              </>
            )}
          </div>
        </div>
      </div>

      {/* Layer 2: Langfuse `Pulse` Square-Root Outlier Strip */}
      {isAggregate && projectPulseBuckets.length >= 2 && (
        <PulseOutlierStrip
          buckets={projectPulseBuckets}
          modes={[
            { id: "cost", label: "成本" },
            { id: "tokens", label: "Token" },
            { id: "anomaly", label: "异常" },
            { id: "loc", label: "净增" },
          ]}
          activeMode={projPulseMode}
          onModeChange={(id) => setProjPulseMode(id as ProjectPulseMode)}
          selectedRange={projPulseRange}
          onSelectRange={setProjPulseRange}
          highlightedIndex={
            linkedSessionOrigIdx !== null
              ? chronoSessions.findIndex(
                  (x) => x.origIdx === linkedSessionOrigIdx,
                )
              : null
          }
          onHoverIndex={(chronoIdx) =>
            setLinkedSessionOrigIdx(
              chronoIdx !== null && chronoSessions[chronoIdx]
                ? chronoSessions[chronoIdx].origIdx
                : null,
            )
          }
          formatValue={
            projPulseMode === "cost" ? fmtUsd : compactTelemetryNum
          }
        />
      )}

      {!isAggregate && sessionPulseBuckets.length >= 2 && (
        <PulseOutlierStrip
          buckets={sessionPulseBuckets}
          modes={[
            { id: "cost", label: "单轮成本" },
            { id: "tokens", label: "上下文" },
            { id: "anomaly", label: "异常" },
            { id: "dur", label: "耗时" },
          ]}
          activeMode={sessPulseMode}
          onModeChange={(id) => setSessPulseMode(id as SessionPulseMode)}
          selectedRange={sessPulseRange}
          onSelectRange={setSessPulseRange}
          highlightedIndex={linkedTurnIdx}
          onHoverIndex={setLinkedTurnIdx}
          formatValue={
            sessPulseMode === "cost"
              ? fmtUsd
              : sessPulseMode === "dur"
                ? (v) => `${v.toFixed(1)}s`
                : compactTelemetryNum
          }
        />
      )}

      {/* Layer 3: Unified Analytical Explorer (Measure x Slice x Segment) + Unit Economics & Cohort Matrix */}
      <div className="obs-bento-row obs-bento-primary">
        <MultiSeriesLineChart
          title={
            isAggregate ? (
              <div className="explorer-grammar-bar">
                <div className="pill-strip">
                  {(
                    [
                      ["burnup", "累计收敛"],
                      ["sessions", "会话分布"],
                      ["daily", "按日聚合"],
                    ] as [ProjectSlice, string][]
                  ).map(([id, lbl]) => (
                    <button
                      key={id}
                      type="button"
                      className={`pill-btn ${projSlice === id ? "active" : ""}`}
                      onClick={() => setProjSlice(id)}
                    >
                      {lbl}
                    </button>
                  ))}
                </div>

                {projSlice !== "burnup" && (
                  <select
                    className="explorer-select"
                    title="选择纵轴度量指标 (Measure)"
                    value={projMeasure}
                    onChange={(e) =>
                      setProjMeasure(e.target.value as ProjectMeasure)
                    }
                  >
                    <option value="cost">度量：计费成本 ($)</option>
                    <option value="net_loc">度量：代码净增 (行)</option>
                    <option value="tcer">度量：TCER (行/MT)</option>
                    <option value="chr">度量：缓存命中率 (%)</option>
                    <option value="savings">度量：缓存净省 ($)</option>
                    <option value="churn">度量：自返工率 (%)</option>
                  </select>
                )}
              </div>
            ) : (
              "单会话轨迹演进"
            )
          }
          headerRight={
            isAggregate ? (
              projSlice === "sessions" ? (
                <select
                  className="explorer-select"
                  title="按维度对散点/节点着色分组 (Segment)"
                  value={projSegment}
                  onChange={(e) =>
                    setProjSegment(e.target.value as ProjectSegment)
                  }
                >
                  <option value="task">分组：任务形态</option>
                  <option value="scale">分组：会话规模</option>
                  <option value="health">分组：健康状态</option>
                  <option value="none">分组：不分组</option>
                </select>
              ) : projSlice === "daily" ? (
                <div className="pill-strip" title="日桶统计聚合口径">
                  {(
                    [
                      ["agg", "聚合"],
                      ["p50", "P50"],
                      ["p90", "P90"],
                    ] as [BucketAgg, string][]
                  ).map(([id, lbl]) => (
                    <button
                      key={id}
                      type="button"
                      className={`pill-btn ${bucketAgg === id ? "active" : ""}`}
                      onClick={() => setBucketAgg(id)}
                    >
                      {lbl}
                    </button>
                  ))}
                </div>
              ) : undefined
            ) : (
              <div className="pill-strip">
                {(
                  [
                    ["turn_cost", "单轮成本"],
                    ["context", "上下文"],
                    ["converge", "累计收敛"],
                    ["dur", "耗时"],
                  ] as [SessionMeasure, string][]
                ).map(([id, lbl]) => (
                  <button
                    key={id}
                    type="button"
                    className={`pill-btn ${sessMeasure === id ? "active" : ""}`}
                    onClick={() => setSessMeasure(id)}
                  >
                    {lbl}
                  </button>
                ))}
              </div>
            )
          }
          points={explorerChart.points}
          primary={explorerChart.primary}
          secondary={explorerChart.secondary}
          dualAxis={explorerChart.dualAxis}
          percentiles={explorerChart.percentiles}
          segmentLegend={explorerChart.segmentLegend}
          externalHoverIdx={explorerChart.externalHoverIdx}
          onHoverIndexChange={explorerChart.onHoverIdx}
          height={226}
          onSelectIndex={explorerChart.onPick}
        />

        {/* Right Column: Token/Cache Counterfactual Economics + Interactive Cohort Slice Matrix */}
        <div className="card obs-side-card">
          <div>
            <div className="card-header" style={{ marginBottom: 7 }}>
              <h3 className="card-title">Token 与缓存经济</h3>
              {effUncached > 0 && (
                <span
                  className="tcer-num"
                  style={{ fontSize: 11, color: "var(--fg-muted)" }}
                  title="无缓存标准输入计价 vs 实际计费"
                >
                  原价 {fmtUsd(effUncached)} → 实付 {kpiCostVal}
                </span>
              )}
            </div>

            {tokenSegments.length > 0 ? (
              <>
                <div className="token-comp-bar">
                  {tokenSegments.map((seg) =>
                    seg.pct > 0 ? (
                      <div
                        key={seg.key}
                        style={{
                          width: `${Math.max(1.2, seg.pct)}%`,
                          background: seg.color,
                        }}
                        title={`${seg.label}：${seg.val.toLocaleString()} (${seg.pct.toFixed(1)}%)`}
                      />
                    ) : null,
                  )}
                </div>
                <div className="token-comp-legend">
                  {tokenSegments.map((seg) => (
                    <span
                      key={seg.key}
                      className="token-comp-item tcer-num"
                      title={`${seg.label}：${seg.val.toLocaleString()}`}
                    >
                      <i style={{ background: seg.color }} />
                      <span>{seg.label}</span>
                      <strong>{seg.pct.toFixed(0)}%</strong>
                    </span>
                  ))}
                </div>
              </>
            ) : (
              <div style={{ fontSize: 12, color: "var(--fg-muted)" }}>
                无 Token 明细
              </div>
            )}
          </div>

          <div className="obs-divider" />

          {isAggregate ? (
            <div
              style={{
                flex: 1,
                minHeight: 0,
                display: "flex",
                flexDirection: "column",
                justifyContent: "space-between",
                gap: 10,
              }}
            >
              <div>
                <div className="card-header" style={{ marginBottom: 8 }}>
                  <div className="pill-strip">
                    {(
                      [
                        ["task", "任务形态"],
                        ["model", "模型"],
                        ["scale", "规模"],
                        ["health", "健康度"],
                      ] as [CohortDimension, string][]
                    ).map(([id, lbl]) => (
                      <button
                        key={id}
                        type="button"
                        className={`pill-btn ${cohortDim === id ? "active" : ""}`}
                        onClick={() => setCohortDim(id)}
                      >
                        {lbl}
                      </button>
                    ))}
                  </div>
                  {cohortDim === "model" &&
                    onOpenModels &&
                    project.models.length > 0 && (
                      <button
                        type="button"
                        className="btn-link"
                        onClick={onOpenModels}
                      >
                        矩阵 →
                      </button>
                    )}
                </div>

                {cohortDim === "task" &&
                  renderCohortRows(
                    analytics?.task_cohorts ?? [],
                    taskFilter,
                    (k) => setTaskFilter((prev) => (prev === k ? null : k)),
                  )}

                {cohortDim === "scale" &&
                  renderCohortRows(
                    analytics?.scale_cohorts ?? [],
                    scaleFilter,
                    (k) => setScaleFilter((prev) => (prev === k ? null : k)),
                  )}

                {cohortDim === "health" &&
                  renderCohortRows(
                    analytics?.health_cohorts ?? [],
                    healthFilter,
                    (k) =>
                      setHealthFilter((prev) =>
                        prev === k ? null : (k as "healthy" | "anomaly"),
                      ),
                  )}

                {cohortDim === "model" && (
                  <div className="ranked-list">
                    {modelList.map((m) => {
                      const isSel = modelFilter === m.id;
                      return (
                        <button
                          key={m.id}
                          type="button"
                          className={`cohort-model-row ${isSel ? "active" : ""}`}
                          title={`点击按模型「${m.id}」筛选会话\n参与 ${m.sessions} 会话${m.cpd ? ` | 每美元产出 ${Math.round(m.cpd)} 行` : ""}`}
                          onClick={() =>
                            setModelFilter((prev) =>
                              prev === m.id ? null : m.id,
                            )
                          }
                        >
                          <div className="ranked-row-label">
                            <VendorIcon model={m.id} size={14} />
                            <span>{m.name}</span>
                          </div>
                          <div className="share-bar-track">
                            <div
                              className="share-bar-fill"
                              style={{
                                width: `${Math.max(2, Math.min(100, m.costShare))}%`,
                                background: "var(--accent-native)",
                              }}
                            />
                          </div>
                          <div className="ranked-row-val tcer-num">
                            <span className="metric-val-cost">
                              {m.cost >= 0
                                ? fmtUsd(m.cost)
                                : compactTelemetryNum(m.tok)}
                            </span>
                            <small>{m.costShare.toFixed(0)}%</small>
                          </div>
                        </button>
                      );
                    })}
                  </div>
                )}
              </div>

              {/* Compact Scale / Subagent / Workflow Discipline Strip (eliminates dead void when primary cohort has <= 2 rows) */}
              {((cohortDim === "task" && (analytics?.task_cohorts?.length ?? 0) <= 2) ||
                (cohortDim === "scale" && (analytics?.scale_cohorts?.length ?? 0) <= 2) ||
                (cohortDim === "health" && (analytics?.health_cohorts?.length ?? 0) <= 2) ||
                (cohortDim === "model" && modelList.length <= 2)) && (
                <div className="cohort-aux-strip tcer-num">
                  {cohortDim !== "scale" &&
                    (analytics?.scale_cohorts?.length ?? 0) > 0 && (
                      <div className="cohort-aux-row">
                        <span className="cohort-aux-lbl">规模分层</span>
                        <div style={{ display: "flex", gap: 5, flexWrap: "wrap" }}>
                          {(analytics?.scale_cohorts ?? []).map((sc) => (
                            <button
                              key={sc.key}
                              type="button"
                              className={`cohort-mini-pill ${scaleFilter === sc.key ? "active" : ""}`}
                              title={`点击按「${sc.label}」筛选 (${fmtUsd(sc.total_cost)})`}
                              onClick={() =>
                                setScaleFilter((prev) =>
                                  prev === sc.key ? null : sc.key,
                                )
                              }
                            >
                              <span>{sc.key}</span>
                              <strong>{sc.session_count}</strong>
                            </button>
                          ))}
                        </div>
                      </div>
                    )}
                  <div className="cohort-aux-row">
                    <span className="cohort-aux-lbl">工程纪律</span>
                    <div style={{ display: "flex", gap: 10, flexWrap: "wrap", fontSize: 11.5 }}>
                      {dv.read_before_write &&
                        dv.read_before_write !== "-" &&
                        dv.read_before_write !== "不适用" && (
                          <span title="编辑文件前先读取上下文的比例">
                            先读后写{" "}
                            <strong style={{ color: "var(--fg-primary)" }}>
                              {cleanText(dv.read_before_write)}
                            </strong>
                          </span>
                        )}
                      {dv.edit_verify_ratio &&
                        dv.edit_verify_ratio !== "-" &&
                        dv.edit_verify_ratio !== "不适用" && (
                          <span title="修改代码后紧跟命令验证的比例">
                            改后即验{" "}
                            <strong style={{ color: "var(--fg-primary)" }}>
                              {cleanText(dv.edit_verify_ratio)}
                            </strong>
                          </span>
                        )}
                      {project.n_subagents > 0 && (
                        <span title={`已自动折叠并入 ${project.n_subagents} 个子代理真实消耗`}>
                          子代理{" "}
                          <strong style={{ color: "var(--accent-orch-bright)" }}>
                            {project.n_subagents}
                          </strong>
                        </span>
                      )}
                    </div>
                  </div>
                </div>
              )}
            </div>
          ) : (
            <div style={{ flex: 1, minHeight: 0, display: "flex", flexDirection: "column", gap: 10 }}>
              <div>
                <div className="card-header" style={{ marginBottom: 6 }}>
                  <h3 className="card-title">本会话模型份额</h3>
                </div>
                <div className="ranked-list">
                  {modelList.map((m) => (
                    <div key={m.id} className="ranked-row" title={m.id}>
                      <div className="ranked-row-label">
                        <VendorIcon model={m.id} size={14} />
                        <span>{m.name}</span>
                      </div>
                      <div className="share-bar-track">
                        <div
                          className="share-bar-fill"
                          style={{
                            width: `${Math.max(2, Math.min(100, m.tokShare))}%`,
                            background: "var(--accent-native)",
                          }}
                        />
                      </div>
                      <div className="ranked-row-val tcer-num">
                        <span>
                          {m.cost >= 0 ? fmtUsd(m.cost) : compactTelemetryNum(m.tok)}
                        </span>
                        <small>{m.tokShare.toFixed(0)}%</small>
                      </div>
                    </div>
                  ))}
                </div>
              </div>

              {activeInsights.length > 0 && (
                <>
                  <div className="obs-divider" />
                  <div className="insight-compact-strip">
                    {activeInsights.slice(0, 2).map((ins, i) => (
                      <button
                        key={`${ins.metric}-${i}`}
                        type="button"
                        className="insight-compact-chip"
                        title={`${ins.title}\n依据：${ins.evidence}\n建议：${ins.action}`}
                        onClick={onOpenInsights}
                      >
                        <Badge tone={insightChipTone(ins.kind)}>
                          {ins.kind === "good"
                            ? "亮点"
                            : ins.kind === "drag"
                              ? "拖累"
                              : ins.kind === "cost"
                                ? "成本"
                                : "建议"}
                        </Badge>
                        <span className="insight-compact-text">{ins.title}</span>
                      </button>
                    ))}
                  </div>
                </>
              )}
            </div>
          )}
        </div>
      </div>

      {/* Layer 4: Bidirectional Linked Telemetry Workbench Table (Project Sessions OR Single-Session Turn Waterfall) */}
      {isAggregate ? (
        <div className="card" style={{ padding: 0, overflow: "hidden" }}>
          <div
            className="card-header"
            style={{
              padding: "11px 16px",
              marginBottom: 0,
              borderBottom: "1px solid var(--border-subtle)",
            }}
          >
            <div style={{ display: "flex", alignItems: "center", gap: 10 }}>
              <h3 className="card-title">会话遥测工作台</h3>
              <span className="wb-pane-count tcer-num">
                {tableSessions.length}
              </span>
              {activeInsights.length > 0 && (
                <div className="inline-insight-pills">
                  {activeInsights.slice(0, 2).map((ins, i) => (
                    <button
                      key={i}
                      type="button"
                      className="inline-insight-btn"
                      title={`${ins.title}\n${ins.evidence}\n建议：${ins.action}`}
                      onClick={onOpenInsights}
                    >
                      <Badge tone={insightChipTone(ins.kind)}>
                        {ins.kind === "good"
                          ? "亮点"
                          : ins.kind === "drag"
                            ? "拖累"
                            : "预警"}
                      </Badge>
                      <span>{ins.title}</span>
                    </button>
                  ))}
                </div>
              )}
            </div>

            <div style={{ display: "flex", alignItems: "center", gap: 8 }}>
              <div className="pill-strip">
                {(
                  [
                    ["recent", "最新"],
                    ["cost", "成本"],
                    ["savings", "净省"],
                    ["loc", "净增"],
                    ["tcer", "TCER"],
                    ["churn", "返工"],
                  ] as [SessionListSort, string][]
                ).map(([id, lbl]) => (
                  <button
                    key={id}
                    type="button"
                    className={`pill-btn ${listSort === id ? "active" : ""}`}
                    onClick={() => setListSort(id)}
                  >
                    {lbl}
                  </button>
                ))}
              </div>
              {tableSessions.length > 10 && (
                <button
                  type="button"
                  className="btn-link tcer-num"
                  onClick={() => setShowAllRows((v) => !v)}
                >
                  {showAllRows ? "收起" : `全部 (${tableSessions.length})`}
                </button>
              )}
            </div>
          </div>

          <div style={{ overflowX: "auto" }}>
            <table className="data-table linked-telemetry-table">
              <thead>
                <tr>
                  <th>会话 / 形态</th>
                  <th style={{ width: 126 }} title="缓存读(绿) / 缓存写(橙) / 输入(蓝) / 输出(青)">
                    Token 构成
                  </th>
                  <th className="num">代码变更</th>
                  <th className="num" title="缓存命中率与相对无缓存原价的净节省金额">
                    缓存净省
                  </th>
                  <th className="num">TCER</th>
                  <th className="num" style={{ width: 138 }}>
                    计费成本
                  </th>
                  <th style={{ width: 38 }} />
                </tr>
              </thead>
              <tbody>
                {(showAllRows
                  ? tableSessions
                  : tableSessions.slice(0, 10)
                ).map(({ env, origIdx, totalTok, tokWidthPct, costWidthPct }) => {
                  const r = env.report;
                  const u2 = r.usage;
                  const ec = env.economics;
                  const domModel = dominantModelId(u2.models, u2.per_model);
                  const title =
                    r.meta.title ||
                    r.meta.session_id?.slice(0, 12) ||
                    `会话 #${origIdx + 1}`;
                  const taskCat =
                    TASK_META[ec?.inferred_task_category || ""] ??
                    TASK_META.code_maintenance;
                  const anomFlags = ec?.anomaly_flags || [];
                  const isLinked = linkedSessionOrigIdx === origIdx;
                  const isP90 =
                    tableSessions.length >= 4 && r.cost >= p90CostThreshold;
                  const net = r.net_loc ?? 0;
                  const sav = ec?.cache_net_savings_usd ?? 0;
                  const crPct =
                    totalTok > 0
                      ? (u2.cache_read_input_tokens / totalTok) * 100
                      : 0;
                  const cwPct =
                    totalTok > 0
                      ? (u2.cache_creation_input_tokens / totalTok) * 100
                      : 0;
                  const inPct =
                    totalTok > 0 ? (u2.input_tokens / totalTok) * 100 : 0;
                  const outPct =
                    totalTok > 0 ? (u2.output_tokens / totalTok) * 100 : 0;

                  return (
                    <tr
                      key={`${r.meta.path}-${r.meta.session_id ?? origIdx}`}
                      className={isLinked ? "is-linked-hover" : ""}
                      style={{ cursor: "pointer" }}
                      onMouseEnter={() => setLinkedSessionOrigIdx(origIdx)}
                      onMouseLeave={() => setLinkedSessionOrigIdx(null)}
                      onClick={() => onSelectSession(origIdx)}
                    >
                      <td>
                        <div className="wb-table-session-cell">
                          {isMultiSourceWorkspace && (
                            <SourceIcon
                              source={r.meta.source}
                              size={13}
                              title={formatProviderLabel(r.meta.source)}
                            />
                          )}
                          <VendorIcon model={domModel} size={14} />
                          <span
                            className="wb-table-session-title"
                            title={`${title}\n${fmtShortDateTime(u2.ended_at ?? u2.started_at)}  ${u2.assistant_msgs} 轮`}
                          >
                            {title}
                          </span>
                          <span
                            className="archetype-tag"
                            style={{
                              color: taskCat.color,
                              borderColor: `${taskCat.color}44`,
                            }}
                          >
                            {taskCat.short}
                          </span>
                          {anomFlags.length > 0 && (
                            <span
                              className="anomaly-dot"
                              title={`异常信号：${anomFlags
                                .map((f) => ANOMALY_LABELS[f] || f)
                                .join("、")}`}
                            />
                          )}
                        </div>
                      </td>

                      <td>
                        <div
                          className="mini-waterfall-cell"
                          title={`总计 ${compactTelemetryNum(totalTok)} (缓存读 ${crPct.toFixed(0)}% / 缓存写 ${cwPct.toFixed(0)}% / 输入 ${inPct.toFixed(0)}% / 输出 ${outPct.toFixed(0)}%)`}
                        >
                          <div
                            className="mini-waterfall-bar"
                            style={{
                              width: `${Math.max(10, tokWidthPct)}%`,
                            }}
                          >
                            {crPct > 0 && (
                              <i
                                style={{
                                  width: `${crPct}%`,
                                  background: "#10b981",
                                }}
                              />
                            )}
                            {cwPct > 0 && (
                              <i
                                style={{
                                  width: `${cwPct}%`,
                                  background: "#f59e0b",
                                }}
                              />
                            )}
                            {inPct > 0 && (
                              <i
                                style={{
                                  width: `${inPct}%`,
                                  background: "#3b82f6",
                                }}
                              />
                            )}
                            {outPct > 0 && (
                              <i
                                style={{
                                  width: `${outPct}%`,
                                  background: "#38bdf8",
                                }}
                              />
                            )}
                          </div>
                        </div>
                      </td>

                      <td className="num">
                        <span
                          style={{
                            color:
                              net > 0
                                ? "#86efac"
                                : net < 0
                                  ? "#fca5a5"
                                  : "var(--fg-muted)",
                          }}
                        >
                          {net > 0
                            ? `+${compactTelemetryNum(net)}`
                            : net === 0
                              ? "0"
                              : compactTelemetryNum(net)}
                        </span>
                        {r.churn_ratio !== null && r.churn_ratio >= 0.25 && (
                          <span
                            className="table-micro-warn"
                            title={`自返工率 ${(r.churn_ratio * 100).toFixed(1)}%`}
                          >
                            返 {(r.churn_ratio * 100).toFixed(0)}%
                          </span>
                        )}
                      </td>

                      <td className="num">
                        {Math.abs(sav) >= 0.001 ? (
                          <span
                            style={{
                              color: sav >= 0 ? "#6ee7b7" : "#fca5a5",
                            }}
                          >
                            {sav >= 0
                              ? `+${fmtUsd(sav)}`
                              : `-${fmtUsd(Math.abs(sav))}`}
                          </span>
                        ) : (
                          <span style={{ color: "var(--fg-muted)" }}>
                            {r.chr !== null
                              ? `${(r.chr * 100).toFixed(0)}%`
                              : "-"}
                          </span>
                        )}
                      </td>

                      <td className="num metric-val-compound">
                        {r.tcer !== null
                          ? compactTelemetryNum(Math.round(r.tcer))
                          : "-"}
                      </td>

                      <td className="num">
                        <div className="cost-bar-cell">
                          {isP90 && (
                            <span
                              className="p90-tail-tag"
                              title="处于前 10% (P90) 高成本长尾区间"
                            >
                              P90
                            </span>
                          )}
                          <div
                            className="share-bar-track"
                            style={{ width: 42, flexShrink: 0 }}
                          >
                            <div
                              className="share-bar-fill"
                              style={{
                                width: `${Math.max(4, costWidthPct)}%`,
                                background: isP90 ? "#ef4444" : "#f59e0b",
                              }}
                            />
                          </div>
                          <span
                            className="metric-val-cost"
                            style={{ fontWeight: 600, minWidth: 48 }}
                          >
                            {fmtUsd(r.cost)}
                          </span>
                        </div>
                      </td>

                      <td>
                        <button
                          type="button"
                          className="session-leader-jump"
                          style={{ opacity: 0.75 }}
                          title="打开对话记录"
                          onClick={(e) => {
                            e.stopPropagation();
                            onOpenTranscript(origIdx);
                          }}
                        >
                          <ArrowUpRight size={13} />
                        </button>
                      </td>
                    </tr>
                  );
                })}
              </tbody>
            </table>
          </div>
        </div>
      ) : (
        /* Single-Session View: Langfuse-style Turn Waterfall + Files/Tools Switcher */
        <div className="card" style={{ padding: 0, overflow: "hidden" }}>
          <div
            className="card-header"
            style={{
              padding: "10px 16px",
              marginBottom: 0,
              borderBottom: "1px solid var(--border-subtle)",
            }}
          >
            <div className="pill-strip">
              <button
                type="button"
                className={`pill-btn ${
                  sessTableTab === "waterfall" ? "active" : ""
                }`}
                onClick={() => setSessTableTab("waterfall")}
              >
                逐轮调用瀑布 ({turnWaterfallRows.length})
              </button>
              <button
                type="button"
                className={`pill-btn ${
                  sessTableTab === "files_tools" ? "active" : ""
                }`}
                onClick={() => setSessTableTab("files_tools")}
              >
                文件与工具 ({rep.files_touched})
              </button>
            </div>

            <div style={{ display: "flex", alignItems: "center", gap: 12 }}>
              {sessTableTab === "waterfall" && rep.cost > 0 && (
                <span
                  className="tcer-num"
                  style={{ fontSize: 11.5, color: "var(--fg-muted)" }}
                  title="主线程逐轮成本与折叠子代理/1h缓存分档合计对齐会话总计费"
                >
                  {sessPulseRange
                    ? `区间小计 ${fmtUsd(
                        turnWaterfallRows.reduce((a, r) => a + r.cost, 0),
                      )}`
                    : `会话总计 ${fmtUsd(rep.cost)} (100%)`}
                </span>
              )}
              {sessTableTab === "waterfall" && turnWaterfallRows.length > 14 && (
                <button
                  type="button"
                  className="btn-link tcer-num"
                  onClick={() => setShowAllRows((v) => !v)}
                >
                  {showAllRows ? "收起" : `展开全部 (${turnWaterfallRows.length})`}
                </button>
              )}
            </div>
          </div>

          {sessTableTab === "waterfall" ? (
            <div style={{ overflowX: "auto" }}>
              <table className="data-table linked-telemetry-table">
                <thead>
                  <tr>
                    <th style={{ width: 96 }}>回合</th>
                    <th style={{ width: 146 }}>模型</th>
                    <th title="条长代表该轮上下文总规模；绿=缓存读，橙=缓存写，蓝=非缓存输入，青=输出">
                      上下文增长瀑布
                    </th>
                    <th className="num">代码变更</th>
                    <th className="num">工具</th>
                    <th className="num">耗时</th>
                    <th className="num">单轮成本 / 占比</th>
                  </tr>
                </thead>
                <tbody>
                  {(showAllRows
                    ? turnWaterfallRows
                    : turnWaterfallRows.slice(0, 14)
                  ).map((row) => {
                    const t = row.turn;
                    const isLinked = linkedTurnIdx === row.idx;
                    return (
                      <tr
                        key={`${t.turn}-${row.idx}`}
                        className={isLinked ? "is-linked-hover" : ""}
                        style={{
                          cursor: onJumpTurn ? "pointer" : "default",
                        }}
                        title="点击跳转至对应对话回合"
                        onMouseEnter={() => setLinkedTurnIdx(row.idx)}
                        onMouseLeave={() => setLinkedTurnIdx(null)}
                        onClick={() => onJumpTurn?.(t.turn)}
                      >
                        <td className="tcer-num">
                          <span style={{ fontWeight: 600 }}>#{t.turn + 1}</span>
                          {t.user_turn !== null && (
                            <span
                              style={{
                                marginLeft: 5,
                                fontSize: 10.5,
                                color: "var(--fg-muted)",
                              }}
                            >
                              U{t.user_turn}
                            </span>
                          )}
                          {row.isCompaction && (
                            <span className="p90-tail-tag" style={{ marginLeft: 5, color: "#67e8f9", background: "rgba(6,182,212,0.16)" }}>
                              压缩
                            </span>
                          )}
                          {row.isSpike && (
                            <span className="p90-tail-tag" style={{ marginLeft: 5 }}>
                              峰值
                            </span>
                          )}
                        </td>

                        <td>
                          <div
                            style={{
                              display: "inline-flex",
                              alignItems: "center",
                              gap: 6,
                            }}
                          >
                            {t.model && <VendorIcon model={t.model} size={13} />}
                            <span style={{ fontSize: 12 }}>
                              {shortenModelId(t.model) || "-"}
                            </span>
                          </div>
                        </td>

                        <td>
                          <div
                            style={{
                              display: "flex",
                              alignItems: "center",
                              gap: 8,
                            }}
                            title={`总计 ${row.tot.toLocaleString()} (缓存读 ${compactTelemetryNum(t.cache_read)} / 缓存写 ${compactTelemetryNum(t.cache_write)} / 输入 ${compactTelemetryNum(t.input_tokens)} / 输出 ${compactTelemetryNum(t.output_tokens)})`}
                          >
                            <div
                              className="mini-waterfall-bar"
                              style={{
                                width: `${Math.max(8, row.barScalePct * 0.78)}%`,
                                minWidth: 16,
                                maxWidth: 220,
                              }}
                            >
                              {row.crPct > 0 && (
                                <i
                                  style={{
                                    width: `${row.crPct}%`,
                                    background: "#10b981",
                                  }}
                                />
                              )}
                              {row.cwPct > 0 && (
                                <i
                                  style={{
                                    width: `${row.cwPct}%`,
                                    background: "#f59e0b",
                                  }}
                                />
                              )}
                              {row.inPct > 0 && (
                                <i
                                  style={{
                                    width: `${row.inPct}%`,
                                    background: "#3b82f6",
                                  }}
                                />
                              )}
                              {row.outPct > 0 && (
                                <i
                                  style={{
                                    width: `${row.outPct}%`,
                                    background: "#38bdf8",
                                  }}
                                />
                              )}
                            </div>
                            <span
                              className="tcer-num"
                              style={{
                                fontSize: 11,
                                color: "var(--fg-secondary)",
                              }}
                            >
                              {compactTelemetryNum(row.tot)}
                            </span>
                          </div>
                        </td>

                        <td className="num">
                          {row.locAdd > 0 || row.locDel > 0 ? (
                            <span>
                              <span style={{ color: "#86efac" }}>
                                +{row.locAdd}
                              </span>
                              {row.locDel > 0 && (
                                <span style={{ color: "#fca5a5" }}>
                                  {" "}
                                  -{row.locDel}
                                </span>
                              )}
                            </span>
                          ) : (
                            <span style={{ color: "var(--fg-muted)" }}>-</span>
                          )}
                        </td>

                        <td className="num">
                          {t.tool_calls > 0 ? (
                            <span>
                              {t.tool_calls}
                              {t.errors > 0 && (
                                <span
                                  className="tool-err-dot"
                                  style={{ marginLeft: 5 }}
                                >
                                  错 {t.errors}
                                </span>
                              )}
                            </span>
                          ) : (
                            <span style={{ color: "var(--fg-muted)" }}>-</span>
                          )}
                        </td>

                        <td className="num">
                          {row.durS !== null ? (
                            <span
                              style={{
                                color: row.isSlowTail
                                  ? "#fcd34d"
                                  : "var(--fg-secondary)",
                              }}
                            >
                              {row.durS.toFixed(1)}s
                            </span>
                          ) : (
                            <span style={{ color: "var(--fg-muted)" }}>-</span>
                          )}
                        </td>

                        <td className="num">
                          <span
                            className="metric-val-cost"
                            style={{ fontWeight: 600 }}
                          >
                            {fmtUsd(row.cost)}
                          </span>
                          <span
                            style={{
                              marginLeft: 6,
                              fontSize: 11,
                              color: "var(--fg-muted)",
                            }}
                          >
                            {row.costShare.toFixed(0)}%
                          </span>
                        </td>
                      </tr>
                    );
                  })}

                  {/* Accounting Reconciliation Row: Folded Subagents / 1h Cache TTL Premium */}
                  {(() => {
                    if (sessPulseRange) return null;
                    const sumTurnCost = turnCosts.reduce((a, b) => a + b, 0);
                    const residual = rep.cost - sumTurnCost;
                    if (residual <= 0.001) return null;
                    const resShare =
                      rep.cost > 1e-9 ? (residual / rep.cost) * 100 : 0;
                    const subBd = activeEnvelope.subagent_breakdown;
                    const hasSub = rep.subagent_count > 0 || (subBd?.subagent_tokens ?? 0) > 0;
                    const has1h = (u.cache_write_1h_tokens ?? 0) > 0;
                    const label =
                      hasSub && has1h
                        ? `子代理并入 (${rep.subagent_count}) 与 1h 缓存溢价`
                        : hasSub
                          ? `子代理折叠消耗 (${rep.subagent_count} 个子代理)`
                          : has1h
                            ? "1h 长期缓存写分档溢价"
                            : "会话级附加计费差额";
                    return (
                      <tr
                        className="waterfall-reconcile-row"
                        title="子代理独立轨迹与 1 小时 TTL 缓存写溢价计入会话真实总成本，在此单列以确保逐轮账本 100% 守恒"
                      >
                        <td className="tcer-num" style={{ color: "var(--accent-orch-bright)" }}>
                          <span style={{ display: "inline-flex", alignItems: "center", gap: 4 }}>
                            <GitFork size={12} />
                            <span>并入</span>
                          </span>
                        </td>
                        <td colSpan={2} style={{ color: "var(--fg-secondary)", fontSize: 12 }}>
                          <span>{label}</span>
                          {subBd && subBd.subagent_tokens > 0 && (
                            <span
                              className="tcer-num"
                              style={{ marginLeft: 8, fontSize: 11, color: "var(--fg-muted)" }}
                            >
                              ({compactTelemetryNum(subBd.subagent_tokens)} tok)
                            </span>
                          )}
                        </td>
                        <td className="num" style={{ color: "var(--fg-muted)" }}>
                          -
                        </td>
                        <td className="num" style={{ color: "var(--fg-muted)" }}>
                          -
                        </td>
                        <td className="num" style={{ color: "var(--fg-muted)" }}>
                          -
                        </td>
                        <td className="num">
                          <span
                            className="metric-val-cost"
                            style={{ fontWeight: 600 }}
                          >
                            {fmtUsd(residual)}
                          </span>
                          <span
                            style={{
                              marginLeft: 6,
                              fontSize: 11,
                              color: "var(--fg-muted)",
                            }}
                          >
                            {resShare.toFixed(0)}%
                          </span>
                        </td>
                      </tr>
                    );
                  })()}
                </tbody>
              </table>
            </div>
          ) : (
            <div
              className="obs-bento-row obs-bento-secondary"
              style={{ padding: 16 }}
            >
              <div>
                <div
                  style={{
                    fontSize: 12.5,
                    fontWeight: 600,
                    marginBottom: 8,
                    color: "var(--fg-secondary)",
                  }}
                >
                  涉及文件 ({sessionFileRows.length})
                </div>
                {sessionFileRows.length === 0 ? (
                  <div style={{ fontSize: 12, color: "var(--fg-muted)" }}>
                    无文件编辑记录
                  </div>
                ) : (
                  <div className="ranked-list">
                    {sessionFileRows.map((f) => (
                      <div
                        key={f.path}
                        className="ranked-row"
                        title={`${f.path}\n编辑 ${f.ops} 次${f.churnCount > 0 ? `（自返工 ${f.churnCount} 次）` : ""}`}
                      >
                        <div className="ranked-row-label">
                          <span className="tcer-mono" style={{ fontSize: 11.5 }}>
                            {shortFileName(f.path)}
                          </span>
                          {f.churnCount > 0 && (
                            <Badge tone="warn">返工</Badge>
                          )}
                        </div>
                        <div className="share-bar-track">
                          <div
                            className="share-bar-fill"
                            style={{
                              width: `${Math.max(4, f.barPct)}%`,
                              background:
                                f.churnCount > 0
                                  ? "#f59e0b"
                                  : "var(--accent-orch)",
                            }}
                          />
                        </div>
                        <div className="ranked-row-val tcer-num">
                          <span>{f.ops} 次</span>
                        </div>
                      </div>
                    ))}
                  </div>
                )}
              </div>

              <div>
                <div
                  style={{
                    fontSize: 12.5,
                    fontWeight: 600,
                    marginBottom: 8,
                    color: "var(--fg-secondary)",
                  }}
                >
                  工具调用分布
                </div>
                {toolRows.length === 0 ? (
                  <div style={{ fontSize: 12, color: "var(--fg-muted)" }}>
                    无工具调用记录
                  </div>
                ) : (
                  <div className="ranked-list">
                    {toolRows.map((t) => (
                      <div key={t.name} className="ranked-row">
                        <div className="ranked-row-label">
                          <span className="tcer-mono" style={{ fontSize: 11.5 }}>
                            {t.name}
                          </span>
                          {t.errors > 0 && (
                            <span className="tool-err-dot tcer-num">
                              {t.errors}
                            </span>
                          )}
                        </div>
                        <div className="share-bar-track">
                          <div
                            className="share-bar-fill"
                            style={{
                              width: `${Math.max(3, t.barPct)}%`,
                              background:
                                t.errors > 0
                                  ? "#ef4444"
                                  : "rgba(148, 163, 184, 0.55)",
                            }}
                          />
                        </div>
                        <div className="ranked-row-val tcer-num">
                          <span>{t.count}</span>
                          <small>{t.pct.toFixed(0)}%</small>
                        </div>
                      </div>
                    ))}
                  </div>
                )}
              </div>
            </div>
          )}
        </div>
      )}

      {/* Layer 5: On-Demand Collapsible SSOT 89-Metric Forensic Ledger */}
      <MetricGrid
        schema={schema}
        displayValues={dv}
        defaultBrief
        collapsibleLedger
        defaultLedgerOpen={false}
      />
    </div>
  );
}

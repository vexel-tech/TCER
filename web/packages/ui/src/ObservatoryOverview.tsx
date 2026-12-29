import React, { useEffect, useMemo, useRef, useState } from "react";
import { useVirtualizer } from "@tanstack/react-virtual";
import {
  Activity,
  ChevronRight,
  GitCompareArrows,
  GitFork,
  Layers,
  MessageSquare,
  PanelRightOpen,
  Wrench,
} from "lucide-react";
import {
  SourceIcon,
  VendorIcon,
  dominantModelId,
  formatProviderLabel,
  shortenModelId,
} from "./BrandIcons";
import { MetricGrid, buildMetricLookup } from "./MetricGrid";
import { meteredText, netLinesText } from "./summaryValues";
import {
  MiniSparkline,
  MultiSeriesLineChart,
  PulseOutlierStrip,
  TurnTimelineChart,
  compactTelemetryNum,
  type LineSeriesPoint,
  type PercentileOverlay,
  type PulseBucketItem,
  type SegmentLegendItem,
} from "./TelemetryCharts";
import {
  Badge,
  Drawer,
  Modal,
  copyToClipboardToast,
  openContextMenu,
} from "./primitives";
import type {
  AnalyzedProjectDto,
  CohortRowDto,
  ContextBloatAnatomyDto,
  MetricSchemaBundle,
  ReportEnvelopeDto,
  T3OriginLinkDto,
} from "./types";

/**
 * Convert a 0-based API request turn index (`TurnStat.turn`) into a 0-based
 * user prompt turn index (`U1..Un` -> `0..n-1`) using `TurnStat.user_turn`,
 * clamped to valid user turns when `user_msgs > 0`.
 */
export function apiTurnToUserTurnZero(
  usage: ReportEnvelopeDto["report"]["usage"] | null | undefined,
  apiTurnZero: number | null | undefined,
): number {
  const stats = usage?.turn_stats || [];
  const rawIdx =
    apiTurnZero !== null && apiTurnZero !== undefined && Number.isFinite(apiTurnZero)
      ? Math.max(0, Math.floor(apiTurnZero))
      : 0;
  const ts = stats.find((t) => t.turn === rawIdx) ?? stats[rawIdx];
  const maxUserZero =
    usage?.user_msgs && usage.user_msgs > 0
      ? usage.user_msgs - 1
      : Number.MAX_SAFE_INTEGER;
  if (ts && ts.user_turn !== null && ts.user_turn !== undefined && ts.user_turn > 0) {
    return Math.max(0, Math.min(maxUserZero, ts.user_turn - 1));
  }
  return Math.max(0, Math.min(maxUserZero, rawIdx));
}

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
type SessionListSort = "recent" | "cost" | "savings" | "loc" | "tcer" | "churn";

function computeSessionTurnCosts(env: ReportEnvelopeDto): number[] {
  const rep = env.report;
  const u = rep.usage;
  const raw = env.economics?.turn_costs_usd || [];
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
}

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
  const sign = v < 0 ? "-" : "";
  if (abs === 0) return "$0.00";
  if (abs < 0.01) return `${sign}$${abs.toFixed(4)}`;
  if (abs < 1) return `${sign}$${abs.toFixed(3)}`;
  if (abs >= 1000) {
    return `${sign}$${abs.toLocaleString("en-US", {
      minimumFractionDigits: 2,
      maximumFractionDigits: 2,
    })}`;
  }
  return `${sign}$${abs.toFixed(2)}`;
}

function compactMeteredCost(env: ReportEnvelopeDto): string {
  if (env.metering_badge.kind === "unmetered") return "不适用";
  const prefix = env.metering_badge.kind === "lower_bound" ? "≥ " : "";
  return `${prefix}${fmtUsd(env.report.cost)}`;
}

function fmtChineseTokens(n: number): string {
  const abs = Math.abs(n);
  const sign = n < 0 ? "-" : "";
  if (abs >= 1e8) {
    return `${sign}${(abs / 1e8).toFixed(2)} 亿`;
  }
  if (abs >= 1e4) {
    const wan = abs / 1e4;
    return `${sign}${wan >= 100 ? Math.round(wan).toLocaleString("en-US") : wan.toFixed(1)} 万`;
  }
  return `${sign}${Math.round(abs).toLocaleString("en-US")}`;
}

function compactMeteredTokens(env: ReportEnvelopeDto): string {
  if (env.metering_badge.kind === "unmetered") return "不适用";
  const u = env.report.usage;
  const total =
    u.input_tokens +
    u.cache_creation_input_tokens +
    u.cache_read_input_tokens +
    u.output_tokens;
  const prefix = env.metering_badge.kind === "lower_bound" ? "≥ " : "";
  return `${prefix}${fmtChineseTokens(total)}`;
}

function fmtSmartDeltaPct(pct: number, pillMode = false): string {
  if (pct >= 200) {
    const mult = (1 + pct / 100).toFixed(1);
    return `+${mult}×`;
  }
  if (pillMode) {
    return `${pct >= 0 ? "+" : "-"}${Math.abs(pct).toFixed(0)}%`;
  }
  return `${pct >= 0 ? "+" : ""}${pct.toFixed(1)}%`;
}

export function ObservatoryOverview({
  project,
  activeEnvelope,
  schema,
  isAggregate,
  activeSessionOrigIdx,
  showTelemetryInspector = true,
  onSelectSession,
  onOpenTranscript,
  onOpenModels,
  onOpenInsights,
  onOpenTimeline,
  onJumpT3Origin,
  drillDownFilter,
  onClearDrillDown,
  externalModelFilter,
  onConsumeExternalModelFilter,
  inspectedTarget,
  onInspectTarget,
  dockedInspectorSlot,
}: {
  project: AnalyzedProjectDto;
  activeEnvelope: ReportEnvelopeDto;
  schema: MetricSchemaBundle;
  isAggregate: boolean;
  activeSessionOrigIdx?: number | null;
  showTelemetryInspector?: boolean;
  onSelectSession: (idx: number) => void;
  onOpenTranscript: (idx: number) => void;
  onJumpTurn?: (turnIndex: number) => void;
  onJumpUserTurn?: (oneBasedTurn: number) => void;
  onOpenModels?: () => void;
  onOpenInsights?: () => void;
  onOpenTimeline?: () => void;
  onJumpT3Origin?: (origin: T3OriginLinkDto) => void;
  drillDownFilter?: { indices: number[]; label: string } | null;
  onClearDrillDown?: () => void;
  contextAnatomy?: ContextBloatAnatomyDto | null;
  externalModelFilter?: string | null;
  onConsumeExternalModelFilter?: () => void;
  inspectedTarget?: { sessionOrigIdx: number; turnZeroIdx: number } | null;
  onInspectTarget?: (
    target: { sessionOrigIdx: number; turnZeroIdx: number } | null,
  ) => void;
  dockedInspectorSlot?: React.ReactNode;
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
  const [chartBrushedOrigIndices, setChartBrushedOrigIndices] = useState<
    number[] | null
  >(null);

  // Interactive Slice Facet Filters (Linear Insights click-to-filter)
  const [sourceFilter, setSourceFilter] = useState<string | null>(null);
  const [taskFilter, setTaskFilter] = useState<string | null>(null);
  const [scaleFilter, setScaleFilter] = useState<string | null>(null);
  const [healthFilter, setHealthFilter] = useState<"healthy" | "anomaly" | null>(
    null,
  );
  const [modelFilter, setModelFilter] = useState<string | null>(null);
  const [tailOnly, setTailOnly] = useState<boolean>(false);

  // Bidirectional Chart <-> Table Hover Linking (Project Aggregate)
  const [linkedSessionOrigIdx, setLinkedSessionOrigIdx] = useState<
    number | null
  >(null);

  const [listSort, setListSort] = useState<SessionListSort>("recent");
  const [showAllRows, setShowAllRows] = useState(false);
  const [ledgerDrawerOpen, setLedgerDrawerOpen] = useState(false);

  // Side-by-Side Session A/B Comparison State
  const [compareIdxA, setCompareIdxA] = useState<number | null>(null);
  const [compareIdxB, setCompareIdxB] = useState<number | null>(null);
  const [compareOpen, setCompareOpen] = useState(false);
  const [compareCurveMode, setCompareCurveMode] = useState<"cost" | "context">(
    "cost",
  );
  const tableScrollRef = useRef<HTMLDivElement | null>(null);

  useEffect(() => {
    setCompareIdxA(null);
    setCompareIdxB(null);
    setCompareOpen(false);
    setChartBrushedOrigIndices(null);
  }, [project.project_hash, project.n_sessions]);

  useEffect(() => {
    if (externalModelFilter) {
      setModelFilter(externalModelFilter);
      setCohortDim("model");
      onConsumeExternalModelFilter?.();
    }
  }, [externalModelFilter, onConsumeExternalModelFilter]);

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

  // Chronological sessions (oldest -> newest, aligned with chart X-axis timestamps)
  const chronoSessions = useMemo(() => {
    return project.sessions
      .map((env, origIdx) => ({
        env,
        origIdx,
        ts:
          env.report.usage.ended_at ??
          env.report.usage.started_at ??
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
  const chartBrushSet = useMemo(
    () =>
      chartBrushedOrigIndices && chartBrushedOrigIndices.length > 0
        ? new Set(chartBrushedOrigIndices)
        : null,
    [chartBrushedOrigIndices],
  );

  // Apply Unified Facet Filters + Pulse Brush + 2D Chart Marquee + Diagnostic Drill-Down to Chronological Sessions
  const filteredChronoSessions = useMemo(() => {
    return chronoSessions.filter((item, chronoIdx) => {
      if (drillDownSet && !drillDownSet.has(item.origIdx)) {
        return false;
      }
      if (chartBrushSet && !chartBrushSet.has(item.origIdx)) {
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
      if (tailOnly && (item.env.metering_badge.kind === "unmetered" || r.cost < p90CostThreshold)) return false;
      return true;
    });
  }, [
    chronoSessions,
    drillDownSet,
    chartBrushSet,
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
      chartBrushSet ||
      sourceFilter ||
      projPulseRange ||
      taskFilter ||
      scaleFilter ||
      healthFilter ||
      modelFilter ||
      tailOnly,
  );

  // Paradigm 5: Grafana Explore / Hex `Brush-to-Diff` Simpson-Safe Root-Cause Attribution
  const brushDiffAttribution = useMemo(() => {
    if (
      !isAggregate ||
      !hasActiveProjFilter ||
      filteredChronoSessions.length === 0 ||
      filteredChronoSessions.length >= chronoSessions.length
    ) {
      return null;
    }

    const pickedSet = new Set(filteredChronoSessions.map((x) => x.origIdx));
    const rest = chronoSessions.filter((x) => !pickedSet.has(x.origIdx));
    if (rest.length === 0) return null;

    const aggGroup = (list: typeof chronoSessions) => {
      let cost = 0;
      let tok = 0;
      let locTok = 0;
      let locCost = 0;
      let hasLoc = false;
      let net = 0;
      let prompt = 0;
      let cr = 0;
      let hasCodeAdded = false;
      let add = 0;
      let rew = 0;
      let turns = 0;
      let toolCalls = 0;
      let toolErrs = 0;
      const modelTok = new Map<string, number>();

      for (const { env } of list) {
        const r = env.report;
        const u2 = r.usage;
        cost += r.cost;
        const stTok =
          u2.input_tokens +
          u2.cache_creation_input_tokens +
          u2.cache_read_input_tokens +
          u2.output_tokens;
        tok += stTok;
        if (r.net_loc !== null && r.net_loc !== undefined) {
          hasLoc = true;
          net += r.net_loc;
          locTok += stTok;
          locCost += r.cost;
        }
        prompt +=
          u2.input_tokens +
          u2.cache_creation_input_tokens +
          u2.cache_read_input_tokens;
        cr += Math.max(0, u2.cache_read_input_tokens || 0);
        if (r.code_added !== null && r.code_added !== undefined) {
          hasCodeAdded = true;
          add += Math.max(0, r.code_added);
          rew += Math.max(0, r.code_reworked ?? 0);
        }
        turns += Math.max(1, u2.assistant_msgs || u2.turn_stats.length || 1);
        const calls = Object.values(u2.tool_calls || {}).reduce(
          (a, b) => a + Number(b || 0),
          0,
        );
        toolCalls += calls;
        toolErrs += Math.max(0, u2.tool_errors || 0);
        const pmEntries = Object.entries(u2.per_model || {});
        if (pmEntries.length > 0) {
          for (const [mKey, mu] of pmEntries) {
            if (!mKey) continue;
            const mTok =
              (mu.input_tokens || 0) +
              (mu.cache_creation_input_tokens || 0) +
              (mu.cache_read_input_tokens || 0) +
              (mu.output_tokens || 0);
            if (mTok > 0) {
              modelTok.set(mKey, (modelTok.get(mKey) ?? 0) + mTok);
            }
          }
        } else {
          const dm = dominantModelId(u2.models, u2.per_model);
          if (dm) {
            modelTok.set(dm, (modelTok.get(dm) ?? 0) + Math.max(1, stTok));
          }
        }
      }

      let topModel = "";
      let topModelTok = 0;
      for (const [m, mt] of modelTok.entries()) {
        if (mt > topModelTok) {
          topModel = m;
          topModelTok = mt;
        }
      }
      const totalModelTok = Array.from(modelTok.values()).reduce(
        (a, b) => a + b,
        0,
      );

      return {
        n: list.length,
        totalCost: cost,
        meanCost: cost / list.length,
        meanTurns: turns / list.length,
        meanTok: tok / list.length,
        locCost,
        tcer: hasLoc && locTok > 0 ? net / (locTok / 1_000_000) : null,
        chr: prompt > 0 ? (cr / prompt) * 100 : null,
        churn: hasCodeAdded && add > 0 ? (rew / add) * 100 : null,
        errRate: toolCalls > 0 ? (toolErrs / toolCalls) * 100 : 0,
        topModel,
        topModelShare:
          totalModelTok > 0 ? (topModelTok / totalModelTok) * 100 : 0,
      };
    };

    const sub = aggGroup(filteredChronoSessions);
    const base = aggGroup(rest);

    const costRatio =
      base.meanCost > 1e-6 ? sub.meanCost / base.meanCost : null;
    const tcerDeltaPct =
      sub.tcer !== null && base.tcer !== null && Math.abs(base.tcer) > 1e-6
        ? ((sub.tcer - base.tcer) / Math.abs(base.tcer)) * 100
        : null;

    const drivers: {
      id: string;
      score: number;
      label: string;
      value: string;
      tone: "warn" | "good" | "neutral";
    }[] = [];

    if (sub.chr !== null && base.chr !== null) {
      const diffPt = sub.chr - base.chr;
      if (Math.abs(diffPt) >= 1.2) {
        drivers.push({
          id: "chr",
          score: Math.abs(diffPt) * 1.4,
          label: "缓存命中率",
          value: `${diffPt >= 0 ? "+" : ""}${diffPt.toFixed(1)}pt (${sub.chr.toFixed(0)}% vs ${base.chr.toFixed(0)}%)`,
          tone: diffPt < -3 ? "warn" : diffPt > 3 ? "good" : "neutral",
        });
      }
    }

    if (base.meanTurns > 0) {
      const turnRatio = sub.meanTurns / base.meanTurns;
      if (Math.abs(turnRatio - 1) >= 0.18) {
        drivers.push({
          id: "turns",
          score: Math.abs(turnRatio - 1) * 28,
          label: "会话轮次深度",
          value: `${turnRatio.toFixed(1)}× (${sub.meanTurns.toFixed(1)} vs ${base.meanTurns.toFixed(1)}轮)`,
          tone: turnRatio > 1.4 ? "warn" : "neutral",
        });
      }
    }

    if (sub.churn !== null && base.churn !== null) {
      const churnPt = sub.churn - base.churn;
      if (Math.abs(churnPt) >= 1.5) {
        drivers.push({
          id: "churn",
          score: Math.abs(churnPt) * 1.3,
          label: "自返工率",
          value: `${churnPt >= 0 ? "+" : ""}${churnPt.toFixed(1)}pt (${sub.churn.toFixed(0)}% vs ${base.churn.toFixed(0)}%)`,
          tone: churnPt > 4 ? "warn" : churnPt < -4 ? "good" : "neutral",
        });
      }
    }

    const errPt = sub.errRate - base.errRate;
    if (Math.abs(errPt) >= 1.0) {
      drivers.push({
        id: "err",
        score: Math.abs(errPt) * 1.8,
        label: "工具报错率",
        value: `${errPt >= 0 ? "+" : ""}${errPt.toFixed(1)}pt`,
        tone: errPt > 2 ? "warn" : errPt < -2 ? "good" : "neutral",
      });
    }

    if (sub.topModel && sub.topModel !== base.topModel) {
      drivers.push({
        id: "model",
        score: 16,
        label: "主力模型偏移",
        value: `${shortenModelId(sub.topModel)} (${sub.topModelShare.toFixed(0)}%) vs ${shortenModelId(base.topModel)}`,
        tone: "neutral",
      });
    }

    drivers.sort((a, b) => b.score - a.score);

    // Representative sample A (highest cost in brushed subset) & sample B (median cost in baseline)
    const sortedSub = [...filteredChronoSessions].sort(
      (a, b) => b.env.report.cost - a.env.report.cost,
    );
    const sortedBase = [...rest].sort(
      (a, b) => a.env.report.cost - b.env.report.cost,
    );
    const sampleOrigA = sortedSub[0]?.origIdx ?? 0;
    const sampleOrigB =
      sortedBase[Math.floor(sortedBase.length / 2)]?.origIdx ?? 0;

    return {
      sub,
      base,
      costRatio,
      tcerDeltaPct,
      drivers: drivers.slice(0, 4),
      sampleOrigA,
      sampleOrigB,
    };
  }, [
    isAggregate,
    hasActiveProjFilter,
    filteredChronoSessions,
    chronoSessions,
  ]);

  // Simpson-Safe Recomputed Aggregate over Filtered Slice (`Σ分子 ÷ Σ分母` on valid subsets)
  const sliceSummary = useMemo(() => {
    let cost = 0;
    let uncached = 0;
    let savings = 0;
    let tok = 0;
    let hasLoc = false;
    let locTok = 0;
    let locCost = 0;
    let net = 0;
    let hasAdded = false;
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
      if (env.metering_badge.kind !== "unmetered") costVals.push(r.cost);
      if (r.tcer !== null && Number.isFinite(r.tcer)) tcerVals.push(r.tcer);
      if (r.chr !== null && Number.isFinite(r.chr)) chrVals.push(r.chr * 100);
      uncached += env.economics?.uncached_cost_usd ?? r.cost;
      savings += env.economics?.cache_net_savings_usd ?? 0;
      const sTok =
        u2.input_tokens +
        u2.cache_creation_input_tokens +
        u2.cache_read_input_tokens +
        u2.output_tokens;
      tok += sTok;
      if (r.net_loc !== null && r.net_loc !== undefined) {
        hasLoc = true;
        net += r.net_loc;
        locTok += sTok;
        locCost += r.cost;
      }
      if (r.code_added !== null && r.code_added !== undefined) {
        hasAdded = true;
        add += Math.max(0, r.code_added);
        rew += Math.max(0, r.code_reworked ?? 0);
      }
      del += Math.max(0, r.code_deleted ?? 0);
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
    const tcer = hasLoc && locTok > 0 ? net / (locTok / 1_000_000) : null;
    const cpe = hasLoc && net > 0 && locCost > 0 ? locCost / (net / 1000) : null;
    const chr = prompt > 0 ? (cr / prompt) * 100 : null;
    const churn = hasAdded && add > 0 ? (rew / add) * 100 : null;
    const savPct = uncached > 1e-9 ? (savings / uncached) * 100 : null;
    const costPerPrompt = prompts > 0 && cost > 0 ? cost / prompts : null;
    const costPerMt = tok > 0 && cost > 0 ? cost / (tok / 1_000_000) : null;
    const spanHours =
      minStart !== null && maxEnd !== null && maxEnd >= minStart
        ? (maxEnd - minStart) / 3_600_000
        : null;
    return {
      count: filteredChronoSessions.length,
      meteredCount: costVals.length,
      lowerBound: filteredChronoSessions.some(({ env }) => env.metering_badge.kind !== "exact"),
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
      hasLoc,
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

  // Single-Session Turn Costs (for compact KPI sparklines)
  const turnCosts = useMemo(
    () => computeSessionTurnCosts(activeEnvelope),
    [activeEnvelope],
  );

  // Sparkline data
  const sparkData = useMemo(() => {
    if (isAggregate) {
      const metered = filteredChronoSessions.filter(({ env }) => env.metering_badge.kind !== "unmetered");
      return {
        cost: metered.map((x) => x.env.report.cost),
        tokens: metered.map((x) => x.env.raw_values.total_tokens).filter((v): v is number => v != null),
        tcer: filteredChronoSessions
          .map((x) => x.env.report.tcer)
          .filter((v): v is number => v !== null && Number.isFinite(v)),
      };
    }
    return {
      cost: u.turn_stats.map((_, i) => turnCosts[i] ?? 0),
      tokens: u.turn_stats.map(
        (t) => t.input_tokens + t.cache_write + t.cache_read + t.output_tokens,
      ),
      // Output tokens are not an efficiency measurement.
      tcer: [],
    };
  }, [
    isAggregate,
    filteredChronoSessions,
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
        extract: (e) => e.metering_badge.kind === "unmetered" ? null : e.raw_values.cost,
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
        extract: (e) => e.metering_badge.kind === "unmetered"
          ? null : e.economics?.cache_net_savings_usd ?? null,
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
                `单次 ${meteredText(item.env, "cost")}  净增 ${netLinesText(item.env)}`,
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
          onBrush: (indices: number[]) => {
            const origs = indices
              .map((i) => filteredChronoSessions[i]?.origIdx)
              .filter((v): v is number => v !== undefined);
            if (origs.length > 0) setChartBrushedOrigIndices(origs);
          },
        };
      }

      if (projSlice === "daily") {
        const byDay = new Map<string, typeof filteredChronoSessions>();
        for (const item of filteredChronoSessions) {
          if (!Number.isFinite(mm.extract(item.env))) continue;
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
              const locItems = items.filter(
                (x) =>
                  x.env.report.net_loc !== null &&
                  x.env.report.net_loc !== undefined,
              );
              const sLoc = locItems.reduce(
                (a, x) => a + (x.env.report.net_loc ?? 0),
                0,
              );
              const sTok = locItems.reduce(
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
            subtitle: `${items.length} 个会话  总成本 ${
              items.every(({ env }) => env.metering_badge.kind === "unmetered")
                ? "不适用"
                : (items.some(({ env }) => env.metering_badge.kind !== "exact") ? "≥ " : "") + fmtUsd(dayCost)
            }`,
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
          onBrush: (indices: number[]) => {
            const origs: number[] = [];
            for (const di of indices) {
              const items = dayEntries[di]?.[1] ?? [];
              for (const it of items) origs.push(it.origIdx);
            }
            if (origs.length > 0) setChartBrushedOrigIndices(origs);
          },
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
            `成本 ${meteredText(item.env, "cost")}  净增 ${netLinesText(item.env)}`,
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
        onBrush: (indices: number[]) => {
          const origs = indices
            .map((i) => valid[i]?.origIdx)
            .filter((v): v is number => v !== undefined);
          if (origs.length > 0) setChartBrushedOrigIndices(origs);
        },
      };
    }

    // Single-session trajectory charts now live in SessionTimelineDeepDive (「趋势」tab)
    return null;
  }, [
    isAggregate,
    projMeasure,
    projSlice,
    projSegment,
    bucketAgg,
    filteredChronoSessions,
    linkedSessionOrigIdx,
    onSelectSession,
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
    const maxTok = items.reduce((max, { env }) => {
      const usage = env.report.usage;
      return Math.max(max, usage.input_tokens + usage.cache_creation_input_tokens +
        usage.cache_read_input_tokens + usage.output_tokens);
    }, 1);
    const maxCost = items.reduce((max, x) => Math.max(max, x.env.report.cost), 1e-6);

    items.sort((a, b) => {
      if (listSort === "cost") return b.env.report.cost - a.env.report.cost;
      if (listSort === "savings") {
        const tokA =
          a.env.report.usage.input_tokens +
          a.env.report.usage.cache_creation_input_tokens +
          a.env.report.usage.cache_read_input_tokens +
          a.env.report.usage.output_tokens;
        const tokB =
          b.env.report.usage.input_tokens +
          b.env.report.usage.cache_creation_input_tokens +
          b.env.report.usage.cache_read_input_tokens +
          b.env.report.usage.output_tokens;
        return tokB - tokA;
      }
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

  const displayedTableRows = useMemo(
    () => (showAllRows ? tableSessions : tableSessions.slice(0, 10)),
    [showAllRows, tableSessions],
  );

  const useTableVirtual = showAllRows && displayedTableRows.length > 40;
  const tableVirtualizer = useVirtualizer({
    count: useTableVirtual ? displayedTableRows.length : 0,
    getScrollElement: () => tableScrollRef.current,
    estimateSize: () => 41,
    overscan: 14,
  });

  const openSmartABCompare = () => {
    if (tableSessions.length < 2) return;
    if (
      compareIdxA !== null &&
      compareIdxB !== null &&
      compareIdxA !== compareIdxB
    ) {
      setCompareOpen(true);
      return;
    }
    const byCost = [...tableSessions].sort(
      (a, b) => b.env.report.cost - a.env.report.cost,
    );
    const high = byCost[0];
    const median =
      byCost[Math.min(byCost.length - 1, Math.max(1, Math.floor(byCost.length / 2)))];
    setCompareIdxA(compareIdxA ?? median.origIdx);
    setCompareIdxB(
      compareIdxA !== null && compareIdxA !== high.origIdx
        ? high.origIdx
        : high.origIdx === (compareIdxA ?? median.origIdx)
          ? byCost[1].origIdx
          : high.origIdx,
    );
    setCompareOpen(true);
  };

  const handleRowComparePick = (origIdx: number, e: React.MouseEvent) => {
    e.stopPropagation();
    if (compareIdxA === null || (compareIdxA !== null && compareIdxB !== null)) {
      setCompareIdxA(origIdx);
      setCompareIdxB(null);
      return;
    }
    if (compareIdxA === origIdx) {
      setCompareIdxA(null);
      setCompareIdxB(null);
      return;
    }
    setCompareIdxB(origIdx);
    setCompareOpen(true);
  };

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
    return entries.slice(0, 5).map((e) => ({
      ...e,
      barPct: (e.ops / maxOps) * 100,
    }));
  }, [rep.files_touched_details, rep.high_churn_details]);

  const metricCollectionCounts = useMemo(() => {
    let total = 0;
    let collected = 0;
    for (const grp of schema.groups) {
      for (const m of grp.metrics) {
        total += 1;
        const v = dv[m.key];
        if (v && v !== "-" && v !== "不适用") {
          collected += 1;
        }
      }
    }
    return { collected, total };
  }, [schema.groups, dv]);

  // Context numbers for Layer 1 Hero KPI Strip
  const filtered = isAggregate && hasActiveProjFilter;
  const unmetered = filtered
    ? sliceSummary.meteredCount === 0
    : activeEnvelope.metering_badge.kind === "unmetered";
  const slicePrefix = sliceSummary.lowerBound ? "≥ " : "";
  const kpiCostVal = filtered
    ? unmetered ? "不适用" : slicePrefix + fmtUsd(sliceSummary.cost)
    : compactMeteredCost(activeEnvelope);
  const kpiCostExact = filtered
    ? unmetered ? "不适用" : slicePrefix + fmtUsd(sliceSummary.cost)
    : meteredText(activeEnvelope, "cost");
  const kpiTokVal = filtered
    ? unmetered ? "不适用" : slicePrefix + fmtChineseTokens(sliceSummary.tok)
    : compactMeteredTokens(activeEnvelope);
  const kpiTokExact = filtered
    ? unmetered ? "不适用" : slicePrefix + sliceSummary.tok.toLocaleString()
    : meteredText(activeEnvelope, "total_tokens");
  const kpiNetVal =
    isAggregate && hasActiveProjFilter
      ? sliceSummary.hasLoc
        ? sliceSummary.net.toLocaleString()
        : dv.net_loc === "不适用"
          ? "不适用"
          : "-"
      : (dv.net_loc ?? "-");
  const kpiTcerVal =
    isAggregate && hasActiveProjFilter
      ? sliceSummary.tcer !== null
        ? sliceSummary.tcer.toFixed(1)
        : dv.tcer === "不适用"
          ? "不适用"
          : "-"
      : (dv.tcer ?? "-");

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
    if (rows.length === 1) {
      const c = rows[0];
      return (
        <div className="t3-kv-list tcer-num">
          <div
            className="t3-kv-row"
            title={`成本 ${fmtUsd(c.total_cost)} | 净增 ${c.net_loc} 行 | 缓存净省 ${fmtUsd(c.cache_net_savings_usd)}`}
          >
            <span
              className="t3-kv-label"
              style={{ display: "inline-flex", alignItems: "center", gap: 6 }}
            >
              <span>{c.label}</span>
              <span style={{ color: "var(--fg-muted)" }}>{c.session_count} 会话</span>
            </span>
            <span className="t3-kv-val">
              {c.p50_cost === null ? "不适用" : `P50 ${fmtUsd(c.p50_cost)}`}
            </span>
          </div>
        </div>
      );
    }
    return (
      <div className="cohort-list">
        <div className="cohort-head">
          <span>分层</span>
          <span title="上条暖琥珀=成本占比，下条淡绿=净增代码产出占比">
            占比
          </span>
          <span style={{ textAlign: "right" }}>P50</span>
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
                <div className="share-bar-track" style={{ height: 3 }}>
                  <div
                    className="share-bar-fill"
                    style={{
                      width: `${Math.max(2, Math.min(100, c.cost_share_pct))}%`,
                      background:
                        c.key === "anomaly" ? "#dc2626" : "#ca8a04",
                    }}
                  />
                </div>
                <div className="share-bar-track" style={{ height: 3 }}>
                  <div
                    className="share-bar-fill"
                    style={{
                      width: `${Math.max(c.net_loc > 0 ? 2 : 0, Math.min(100, c.loc_share_pct))}%`,
                      background: "#16a34a",
                    }}
                  />
                </div>
              </div>

              <span className="tcer-num cohort-stat metric-val-cost">
                {c.p50_cost === null ? "不适用" : fmtUsd(c.p50_cost)}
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
    setChartBrushedOrigIndices(null);
    setSourceFilter(null);
    setTaskFilter(null);
    setScaleFilter(null);
    setHealthFilter(null);
    setModelFilter(null);
    setTailOnly(false);
    onClearDrillDown?.();
  };

  return (
    <div className="overview-master-detail">
      <div className="overview-master-col">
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
            {chartBrushedOrigIndices && chartBrushedOrigIndices.length > 0 && (
              <button
                type="button"
                className="filter-chip"
                onClick={() => setChartBrushedOrigIndices(null)}
              >
                图表框选 ({chartBrushedOrigIndices.length} 会话) ×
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

      {/* Single-Session Forensic Anomalies Strip (only shown when real forensic events exist; T3 origin already lives in topbar & right inspector) */}
      {!isAggregate &&
        Boolean(
          (activeEnvelope.subagent_breakdown &&
            activeEnvelope.subagent_breakdown.subagent_tokens > 0) ||
            rep.subagent_count > 0 ||
            rep.cache_invalidation_events > 0 ||
            (u.compaction_turns && u.compaction_turns.length > 0) ||
            rep.retry_loop_count > 0 ||
            (activeEnvelope.forensics?.cache_invalidations?.length ?? 0) > 0 ||
            (activeEnvelope.forensics?.compaction_impacts?.length ?? 0) > 0,
        ) && (
          <div className="obs-forensics-strip">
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
                        ? `压缩前 ${compactTelemetryNum(ci.pre_prompt_tokens)}，压缩后 ${compactTelemetryNum(ci.post_prompt_tokens)}${ci.rebuild_cost_usd ? `\n重建成本 ${fmtUsd(ci.rebuild_cost_usd)}` : ""}`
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

      {/* Quiet Period Reference Note (replaces noisy 4-color banner; KPI tiles already carry the deltas) */}
      {isAggregate &&
        !hasActiveProjFilter &&
        project.period_comparison && (
          <div
            className="obs-period-note tcer-num"
            title={`自动对比上一等长周期 (${project.period_comparison.prev_since} ~ ${project.period_comparison.prev_until}，共 ${project.period_comparison.window_days} 天)`}
          >
            <span
              style={{
                display: "inline-flex",
                alignItems: "center",
                gap: 12,
                flexWrap: "wrap",
              }}
            >
              <span>
                对比上期{" "}
                {project.period_comparison.prev_since ===
                project.period_comparison.prev_until
                  ? project.period_comparison.prev_since.slice(5)
                  : `${project.period_comparison.prev_since.slice(5)} ~ ${project.period_comparison.prev_until.slice(5)}`}
              </span>
              <span>{project.period_comparison.prev_sessions} 会话</span>
              <span>{fmtUsd(project.period_comparison.prev_cost_usd)}</span>
              <span>
                净增 {project.period_comparison.prev_net_loc.toLocaleString()} 行
              </span>
            </span>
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
            {isAggregate &&
            !hasActiveProjFilter &&
            project.period_comparison?.cost_delta_pct !== null &&
            project.period_comparison?.cost_delta_pct !== undefined ? (
              <span
                className={`obs-kpi-pill tcer-num ${
                  project.period_comparison.cost_delta_pct > 10
                    ? "obs-kpi-pill-amber"
                    : project.period_comparison.cost_delta_pct < -5
                      ? "obs-kpi-pill-emerald"
                      : ""
                }`}
                title={`环比上一等长周期 (${project.period_comparison.prev_since} ~ ${project.period_comparison.prev_until}: ${fmtUsd(project.period_comparison.prev_cost_usd)}，变化 ${project.period_comparison.cost_delta_pct >= 0 ? "+" : ""}${project.period_comparison.cost_delta_pct.toFixed(1)}%)`}
              >
                {fmtSmartDeltaPct(
                  project.period_comparison.cost_delta_pct,
                  true,
                )}
              </span>
            ) : isAggregate && costTrendPct !== null && !hasActiveProjFilter ? (
              <span
                className={`obs-kpi-pill tcer-num ${
                  costTrendPct > 10
                    ? "obs-kpi-pill-amber"
                    : costTrendPct < -10
                      ? "obs-kpi-pill-emerald"
                      : ""
                }`}
                title={`近期半程单会话均摊成本相比前期半程的变化幅度 (${costTrendPct >= 0 ? "+" : ""}${costTrendPct.toFixed(1)}%)`}
              >
                {fmtSmartDeltaPct(costTrendPct, true)}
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
          <div className="obs-kpi-main" title={`精确计费：${kpiCostExact}`}>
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
                {u.turn_stats.length > 1 &&
                  rep.turn_cost_max_share !== null && (
                    <span title="最高单回合占全会话总成本比例">
                      峰值 {(rep.turn_cost_max_share * 100).toFixed(0)}%
                      {rep.turn_cost_spike_turn !== null
                        ? ` #${rep.turn_cost_spike_turn + 1}`
                        : ""}
                    </span>
                  )}
              </>
            )}
          </div>
        </div>

        {/* Card 2: Total Token Volume & Cache Hit Rate */}
        <div
          className="obs-kpi-tile"
          title={
            unmetered
              ? "当前范围内缺少可计量 Token 用量"
              : `精确总计 ${kpiTokExact}\n缓存读 ${fmtChineseTokens(filtered ? sliceSummary.cr : u.cache_read_input_tokens)} / 缓存写 ${fmtChineseTokens(filtered ? sliceSummary.cw : u.cache_creation_input_tokens)}\n非缓存输入 ${fmtChineseTokens(filtered ? sliceSummary.inp : u.input_tokens)} / 输出 ${fmtChineseTokens(filtered ? sliceSummary.out : u.output_tokens)}`
          }
        >
          <div className="obs-kpi-head">
            <span>总 Token</span>
            {!unmetered && (
              <span className="obs-kpi-pill tcer-num" title="输出 Token 总量">
                输出 {fmtChineseTokens(filtered ? sliceSummary.out : u.output_tokens)}
              </span>
            )}
          </div>
          <div className="obs-kpi-main" title={`精确总 Token：${kpiTokExact}`}>
            <span className="obs-kpi-val metric-val-basic tcer-num">
              {kpiTokVal}
            </span>
            <MiniSparkline values={sparkData.tokens} color="#10b981" />
          </div>
          <div className="obs-kpi-foot tcer-num">
            <span>
              缓存命中{" "}
              {isAggregate && hasActiveProjFilter
                ? sliceSummary.chr !== null
                  ? `${sliceSummary.chr.toFixed(1)}%`
                  : "-"
                : cleanText(dv.chr ?? "-")}
            </span>
            {!unmetered && (
              <span title="缓存写入 Token 总量">
                缓存写 {fmtChineseTokens(filtered ? sliceSummary.cw : u.cache_creation_input_tokens)}
              </span>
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
                : typeof activeEnvelope.raw_values.cpe === "number" &&
                    Number.isFinite(activeEnvelope.raw_values.cpe)
                  ? fmtUsd(activeEnvelope.raw_values.cpe)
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
            {isAggregate &&
            !hasActiveProjFilter &&
            project.period_comparison?.tcer_delta_pct !== null &&
            project.period_comparison?.tcer_delta_pct !== undefined ? (
              <span
                className={`obs-kpi-pill tcer-num ${
                  project.period_comparison.tcer_delta_pct >= 5
                    ? "obs-kpi-pill-emerald"
                    : project.period_comparison.tcer_delta_pct <= -10
                      ? "obs-kpi-pill-amber"
                      : ""
                }`}
                title={`环比上一等长周期 (${project.period_comparison.prev_since} ~ ${project.period_comparison.prev_until}: TCER ${project.period_comparison.prev_tcer?.toFixed(1) ?? "-"}，变化 ${project.period_comparison.tcer_delta_pct >= 0 ? "+" : ""}${project.period_comparison.tcer_delta_pct.toFixed(1)}%)`}
              >
                {fmtSmartDeltaPct(
                  project.period_comparison.tcer_delta_pct,
                  true,
                )}
              </span>
            ) : isAggregate && tcerTrendPct !== null && !hasActiveProjFilter ? (
              <span
                className={`obs-kpi-pill tcer-num ${
                  tcerTrendPct >= 5
                    ? "obs-kpi-pill-emerald"
                    : tcerTrendPct <= -10
                      ? "obs-kpi-pill-amber"
                      : ""
                }`}
                title={`近期半程聚合 TCER 相比前期半程的变化幅度 (${tcerTrendPct >= 0 ? "+" : ""}${tcerTrendPct.toFixed(1)}%)`}
              >
                {fmtSmartDeltaPct(tcerTrendPct, true)}
              </span>
            ) : (
              <span className="obs-kpi-pill">行/MT</span>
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
            {isAggregate && <MiniSparkline values={sparkData.tcer} color="#eab308" />}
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
                : `${u.turn_stats.length} 轮`}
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
            ) : null}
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

      {/* Layer 2: Project Aggregate `Pulse` Outlier Strip (single-session pulse moved to 「趋势」tab) */}
      {isAggregate && projectPulseBuckets.length >= 6 && (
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

      {/* Paradigm 5A: Grafana Explore / Hex `Brush-to-Diff` Project Subset vs Baseline Attribution */}
      {isAggregate && brushDiffAttribution && (
        <div
          className="brush-diff-strip tcer-num"
          data-testid="brush-diff-attribution"
        >
          <div className="brush-diff-head">
            <div
              style={{
                display: "flex",
                alignItems: "center",
                gap: 10,
                flexWrap: "wrap",
              }}
            >
              <Badge tone="native">
                框选归因对比 ({brushDiffAttribution.sub.n} 选中 vs{" "}
                {brushDiffAttribution.base.n} 基线会话)
              </Badge>
              <span style={{ fontSize: 12 }}>
                单次均摊成本{" "}
                <strong style={{ color: "var(--metric-cost)" }}>
                  {fmtUsd(brushDiffAttribution.sub.meanCost)}
                </strong>{" "}
                vs 基线 {fmtUsd(brushDiffAttribution.base.meanCost)}
                {brushDiffAttribution.costRatio !== null && (
                  <strong
                    style={{
                      marginLeft: 6,
                      color:
                        brushDiffAttribution.costRatio > 1.2
                          ? "#fcd34d"
                          : "#6ee7b7",
                    }}
                  >
                    ({brushDiffAttribution.costRatio.toFixed(2)}×)
                  </strong>
                )}
              </span>
              {brushDiffAttribution.sub.tcer !== null &&
                brushDiffAttribution.base.tcer !== null && (
                  <span style={{ fontSize: 12 }}>
                    聚合 TCER{" "}
                    <strong style={{ color: "#eab308" }}>
                      {Math.round(brushDiffAttribution.sub.tcer)}
                    </strong>{" "}
                    vs {Math.round(brushDiffAttribution.base.tcer)}
                    {brushDiffAttribution.tcerDeltaPct !== null && (
                      <span
                        style={{
                          marginLeft: 5,
                          color:
                            brushDiffAttribution.tcerDeltaPct >= 0
                              ? "#6ee7b7"
                              : "#fca5a5",
                        }}
                      >
                        ({fmtSmartDeltaPct(brushDiffAttribution.tcerDeltaPct)})
                      </span>
                    )}
                  </span>
                )}
            </div>

            <div style={{ display: "inline-flex", alignItems: "center", gap: 6 }}>
              {onInspectTarget && (
                <button
                  type="button"
                  className="btn btn-xs btn-subtle-accent"
                  onClick={() =>
                    onInspectTarget({
                      sessionOrigIdx: brushDiffAttribution.sampleOrigA,
                      turnZeroIdx: 0,
                    })
                  }
                  title="在右侧同屏检视窗打开选中子集最高成本会话"
                >
                  <PanelRightOpen size={11} />
                  <span>同屏检视代表会话</span>
                </button>
              )}
              <button
                type="button"
                className="btn btn-xs"
                onClick={() => {
                  setCompareIdxA(brushDiffAttribution.sampleOrigA);
                  setCompareIdxB(brushDiffAttribution.sampleOrigB);
                  setCompareOpen(true);
                }}
                title="自动将框选子集峰值会话 A 与基线中位会话 B 并排对照"
              >
                <GitCompareArrows size={11} />
                <span>抽样 A/B 对比</span>
              </button>
              <button
                type="button"
                className="btn btn-xs"
                onClick={clearAllProjFilters}
              >
                清除框选
              </button>
            </div>
          </div>

          {brushDiffAttribution.drivers.length > 0 && (
            <div className="brush-driver-row">
              <span style={{ fontSize: 11, color: "var(--fg-muted)" }}>
                差异主因排序：
              </span>
              {brushDiffAttribution.drivers.map((drv, idx) => (
                <span key={drv.id} className="brush-driver-chip">
                  <span style={{ color: "var(--fg-muted)" }}>#{idx + 1}</span>
                  <span>{drv.label}</span>
                  <strong
                    style={{
                      color:
                        drv.tone === "warn"
                          ? "#fcd34d"
                          : drv.tone === "good"
                            ? "#6ee7b7"
                            : "var(--fg-white)",
                    }}
                  >
                    {drv.value}
                  </strong>
                </span>
              ))}
            </div>
          )}
        </div>
      )}

      {/* Layer 3: Project Aggregate Flush Trajectory Chart (single-session trajectory lives in 「趋势」tab) */}
      {isAggregate && explorerChart && explorerChart.points.length >= 3 && (
        <div className="obs-chart-flush">
        <MultiSeriesLineChart
          title={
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
                  title="选择纵轴度量指标"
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
          }
          headerRight={
            projSlice === "sessions" ? (
              <select
                className="explorer-select"
                title="按维度对散点或节点着色分组"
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
          }
          points={explorerChart.points}
          primary={explorerChart.primary}
          secondary={explorerChart.secondary}
          dualAxis={explorerChart.dualAxis}
          percentiles={explorerChart.percentiles}
          segmentLegend={explorerChart.segmentLegend}
          externalHoverIdx={explorerChart.externalHoverIdx}
          onHoverIndexChange={explorerChart.onHoverIdx}
          height={210}
          onSelectIndex={explorerChart.onPick}
          onBrushIndices={explorerChart.onBrush}
        />
        </div>
      )}

      {/* Layer 4: Quiet Borderless Telemetry Table (Project Sessions OR Single-Session Turn Waterfall) */}
      {isAggregate ? (
        <div className="obs-quiet-table-shell obs-quiet-table">
          <div className="obs-quiet-table-head">
            <div style={{ display: "flex", alignItems: "center", gap: 8 }}>
              <h3 className="card-title" style={{ fontSize: 13 }}>
                会话记录
              </h3>
              <span className="tcer-num" style={{ fontSize: 12, color: "var(--fg-muted)" }}>
                {tableSessions.length}
              </span>
            </div>

            <div style={{ display: "flex", alignItems: "center", gap: 8 }}>
              {tableSessions.length >= 2 && (
                <button
                  type="button"
                  className="btn btn-sm"
                  title="打开双会话并排 A/B 效能对照台（支持任意两条会话的 10 维指标与逐轮轨迹叠加对比）"
                  onClick={openSmartABCompare}
                  style={{
                    height: 25,
                    padding: "0 9px",
                    fontSize: 11.5,
                    gap: 5,
                    borderColor:
                      compareIdxA !== null
                        ? "rgba(56, 189, 248, 0.48)"
                        : undefined,
                    color: compareIdxA !== null ? "#7dd3fc" : undefined,
                  }}
                >
                  <GitCompareArrows size={12} />
                  <span>A/B 对比</span>
                </button>
              )}
              <div className="pill-strip">
                {(
                  [
                    ["recent", "最新"],
                    ["cost", "成本"],
                    ["savings", "Token"],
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

          {compareIdxA !== null && compareIdxB === null && (
            <div
              className="ab-compare-banner"
              style={{ margin: "10px 16px 0" }}
            >
              <span>
                已选定基准会话 A：
                <strong style={{ color: "var(--fg-white)", marginLeft: 4 }}>
                  {project.sessions[compareIdxA]?.report.meta.title ||
                    project.sessions[compareIdxA]?.report.meta.session_id?.slice(0, 12) ||
                    `会话 #${compareIdxA + 1}`}
                </strong>
                <span style={{ color: "var(--fg-secondary)", marginLeft: 8 }}>
                  请点击下方任意另一条会话右侧的「对比」图标选为对照会话 B
                </span>
              </span>
              <div style={{ display: "inline-flex", gap: 6 }}>
                <button
                  type="button"
                  className="btn btn-sm btn-primary"
                  onClick={openSmartABCompare}
                >
                  自动配对并打开对照台
                </button>
                <button
                  type="button"
                  className="btn btn-sm"
                  onClick={() => {
                    setCompareIdxA(null);
                    setCompareIdxB(null);
                  }}
                >
                  取消
                </button>
              </div>
            </div>
          )}

          <div
            ref={tableScrollRef}
            style={{
              overflowX: "auto",
              maxHeight: useTableVirtual ? 560 : undefined,
              overflowY: useTableVirtual ? "auto" : undefined,
            }}
          >
            <table className="data-table linked-telemetry-table">
              <thead>
                <tr>
                  <th>会话 / 形态</th>
                  <th style={{ width: 84 }} title="缓存读(绿) / 缓存写(橙) / 输入(蓝) / 输出(青)">
                    Token 构成
                  </th>
                  <th className="num" style={{ width: 70 }}>
                    代码变更
                  </th>
                  <th
                    className="num"
                    style={{ width: 84 }}
                    title="会话总 Token 用量"
                  >
                    总 Token
                  </th>
                  <th className="num" style={{ width: 54 }}>
                    TCER
                  </th>
                  <th className="num" style={{ width: 108 }}>
                    计费成本
                  </th>
                  <th style={{ width: 80 }} />
                </tr>
              </thead>
              <tbody>
                {(() => {
                  const vItems = useTableVirtual
                    ? tableVirtualizer.getVirtualItems()
                    : null;
                  const padTop =
                    vItems && vItems.length > 0 ? vItems[0].start : 0;
                  const padBottom =
                    vItems && vItems.length > 0
                      ? Math.max(
                          0,
                          tableVirtualizer.getTotalSize() -
                            vItems[vItems.length - 1].end,
                        )
                      : 0;
                  const rowsToRender = vItems
                    ? vItems.map((vi) => ({
                        row: displayedTableRows[vi.index],
                        vIndex: vi.index,
                      }))
                    : displayedTableRows.map((row, idx) => ({
                        row,
                        vIndex: idx,
                      }));

                  return (
                    <>
                      {padTop > 0 && (
                        <tr aria-hidden="true">
                          <td
                            colSpan={7}
                            style={{ height: padTop, padding: 0, border: "none" }}
                          />
                        </tr>
                      )}
                      {rowsToRender.map(({ row }) => {
                        if (!row) return null;
                        const {
                          env,
                          origIdx,
                          totalTok,
                          tokWidthPct,
                          costWidthPct,
                        } = row;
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
                        const isPickA = compareIdxA === origIdx;
                        const isPickB = compareIdxB === origIdx;
                        const isP90 =
                          env.metering_badge.kind !== "unmetered" &&
                          tableSessions.length >= 4 &&
                          r.cost >= p90CostThreshold;
                        const net = r.net_loc ?? 0;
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
                          totalTok > 0
                            ? (u2.output_tokens / totalTok) * 100
                            : 0;

                        const isInspectedRow =
                          inspectedTarget?.sessionOrigIdx === origIdx;

                        return (
                          <tr
                            key={`${r.meta.path}-${r.meta.session_id ?? origIdx}`}
                            className={
                              isLinked || isInspectedRow ? "is-linked-hover" : ""
                            }
                            style={{
                              cursor: "pointer",
                              background: isInspectedRow
                                ? "rgba(59, 130, 246, 0.12)"
                                : isPickA
                                  ? "rgba(34, 211, 238, 0.08)"
                                  : isPickB
                                    ? "rgba(245, 158, 11, 0.08)"
                                    : undefined,
                            }}
                            onMouseEnter={() => setLinkedSessionOrigIdx(origIdx)}
                            onMouseLeave={() => setLinkedSessionOrigIdx(null)}
                            onClick={() => onSelectSession(origIdx)}
                            onContextMenu={(e) => {
                              e.preventDefault();
                              e.stopPropagation();
                              const spikeUserTurn = apiTurnToUserTurnZero(
                                u2,
                                r.turn_cost_spike_turn,
                              );
                              openContextMenu(
                                e.clientX,
                                e.clientY,
                                [
                                  ...(onInspectTarget
                                    ? [
                                        {
                                          id: "split-inspect",
                                          label: "右侧同屏速览对话与变更",
                                          tone: "accent" as const,
                                          onSelect: () =>
                                            onInspectTarget({
                                              sessionOrigIdx: origIdx,
                                              turnZeroIdx: spikeUserTurn,
                                            }),
                                        },
                                      ]
                                    : []),
                                  {
                                    id: "open-single",
                                    label: "进入单会话概览与瀑布流",
                                    onSelect: () => onSelectSession(origIdx),
                                  },
                                  {
                                    id: "open-tr",
                                    label: "打开全屏对话与多轨泳道图",
                                    onSelect: () => onOpenTranscript(origIdx),
                                  },
                                  { kind: "divider", id: "div-row-1" },
                                  ...(tableSessions.length >= 2
                                    ? [
                                        {
                                          id: "ab-pick",
                                          label:
                                            compareIdxA === null
                                              ? "选为 A/B 对比基准会话 A"
                                              : compareIdxA === origIdx
                                                ? "取消基准会话 A"
                                                : "选为对照会话 B 并打开对照台",
                                          onSelect: () =>
                                            handleRowComparePick(
                                              origIdx,
                                              e as unknown as React.MouseEvent,
                                            ),
                                        },
                                      ]
                                    : []),
                                  {
                                    id: "copy-row-md",
                                    label: "复制会话指标摘要",
                                    onSelect: () =>
                                      copyToClipboardToast(
                                        `${title} — 成本 ${meteredText(env, "cost")} / 净增 ${netLinesText(env)} / TCER ${env.display_values.tcer}`,
                                        "已复制会话指标摘要",
                                      ),
                                  },
                                ],
                                `${title} (${fmtUsd(r.cost)})`,
                              );
                            }}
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
                                title={totalTok ? `总计 ${meteredText(env, "total_tokens")} (缓存读 ${crPct.toFixed(0)}% / 缓存写 ${cwPct.toFixed(0)}% / 输入 ${inPct.toFixed(0)}% / 输出 ${outPct.toFixed(0)}%)` : meteredText(env, "total_tokens")}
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
                                {netLinesText(env, false)}
                              </span>
                              {r.churn_ratio !== null &&
                                r.churn_ratio >= 0.25 && (
                                  <span
                                    className="table-micro-warn"
                                    title={`自返工率 ${(r.churn_ratio * 100).toFixed(1)}%`}
                                  >
                                    返 {(r.churn_ratio * 100).toFixed(0)}%
                                  </span>
                                )}
                            </td>

                            <td
                              className="num"
                              title={meteredText(env, "total_tokens")}
                            >
                              <span style={{ color: "var(--fg-secondary)" }}>
                                {env.metering_badge.kind === "unmetered"
                                  ? "不适用"
                                  : fmtChineseTokens(totalTok)}
                              </span>
                            </td>

                            <td className="num metric-val-compound">
                              {env.display_values.tcer ?? "-"}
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
                                  style={{ width: 30, flexShrink: 0, height: 3.5 }}
                                >
                                  <div
                                    className="share-bar-fill"
                                    style={{
                                      width: `${costWidthPct > 0 ? Math.max(4, costWidthPct) : 0}%`,
                                      background: isP90 ? "#ef4444" : "#ca8a04",
                                    }}
                                  />
                                </div>
                                <span
                                  className="metric-val-cost"
                                  title={`精确计费：${meteredText(env, "cost")}`}
                                  style={{ fontWeight: 550, minWidth: 50 }}
                                >
                                  {compactMeteredCost(env)}
                                </span>
                              </div>
                            </td>

                            <td>
                              <div
                                style={{
                                  display: "inline-flex",
                                  alignItems: "center",
                                  gap: 4,
                                }}
                              >
                                {onInspectTarget && (
                                  <button
                                    type="button"
                                    data-testid={`split-inspect-row-${origIdx}`}
                                    className="session-leader-jump"
                                    style={{
                                      opacity: isInspectedRow ? 1 : 0.78,
                                      color: isInspectedRow
                                        ? "#60a5fa"
                                        : undefined,
                                    }}
                                    title="右侧同屏速览对话与代码变更（不离开概览）"
                                    onClick={(e) => {
                                      e.stopPropagation();
                                      if (isInspectedRow) {
                                        onInspectTarget(null);
                                      } else {
                                        onInspectTarget({
                                          sessionOrigIdx: origIdx,
                                          turnZeroIdx: apiTurnToUserTurnZero(
                                            u2,
                                            r.turn_cost_spike_turn,
                                          ),
                                        });
                                      }
                                    }}
                                  >
                                    <PanelRightOpen size={12} />
                                  </button>
                                )}
                                {tableSessions.length >= 2 && (
                                  <button
                                    type="button"
                                    className="session-leader-jump"
                                    style={{
                                      opacity: isPickA || isPickB ? 1 : 0.72,
                                      color: isPickA
                                        ? "#22d3ee"
                                        : isPickB
                                          ? "#f59e0b"
                                          : undefined,
                                    }}
                                    title={
                                      isPickA
                                        ? "当前为基准会话 A（点击取消）"
                                        : compareIdxA !== null &&
                                            compareIdxB === null
                                          ? "选为对照会话 B 并打开 A/B 对照台"
                                          : "选为 A/B 对比基准会话 A"
                                    }
                                    onClick={(e) =>
                                      handleRowComparePick(origIdx, e)
                                    }
                                  >
                                    <GitCompareArrows size={12} />
                                  </button>
                                )}
                                <button
                                  type="button"
                                  className="session-leader-jump"
                                  style={{ opacity: 0.75 }}
                                  title="打开全屏对话记录"
                                  onClick={(e) => {
                                    e.stopPropagation();
                                    onOpenTranscript(origIdx);
                                  }}
                                >
                                  <ChevronRight size={13} strokeWidth={1.6} />
                                </button>
                              </div>
                            </td>
                          </tr>
                        );
                      })}
                      {padBottom > 0 && (
                        <tr aria-hidden="true">
                          <td
                            colSpan={7}
                            style={{
                              height: padBottom,
                              padding: 0,
                              border: "none",
                            }}
                          />
                        </tr>
                      )}
                    </>
                  );
                })()}
              </tbody>
            </table>
          </div>
        </div>
      ) : (
        /* Single-Session View: Calm, Scannable Summary + Direct Links to Dedicated Deep-Dive Tabs */
        <div style={{ display: "flex", flexDirection: "column", gap: 18 }}>
          {/* Quiet Empirical Quality & Efficiency Highlights */}
          <div
            style={{
              display: "grid",
              gridTemplateColumns: "repeat(auto-fit, minmax(150px, 1fr))",
              gap: 12,
              padding: "14px 0",
              borderTop: "1px solid var(--border-subtle)",
              borderBottom: "1px solid var(--border-subtle)",
            }}
          >
            <div>
              <div style={{ fontSize: 11.5, color: "var(--fg-muted)" }}>
                缓存命中率
              </div>
              <div
                className="tcer-num metric-val-basic"
                style={{ fontSize: 16, fontWeight: 600, marginTop: 4 }}
              >
                {cleanText(dv.chr ?? "-")}
              </div>
            </div>
            <div>
              <div style={{ fontSize: 11.5, color: "var(--fg-muted)" }}>
                先读后写率
              </div>
              <div
                className="tcer-num metric-val-basic"
                style={{ fontSize: 16, fontWeight: 600, marginTop: 4 }}
              >
                {cleanText(dv.read_before_write ?? "-")}
              </div>
            </div>
            <div>
              <div style={{ fontSize: 11.5, color: "var(--fg-muted)" }}>
                自返工率
              </div>
              <div
                className="tcer-num metric-val-basic"
                style={{ fontSize: 16, fontWeight: 600, marginTop: 4 }}
              >
                {cleanText(dv.churn_ratio ?? "-")}
              </div>
            </div>
            <div>
              <div style={{ fontSize: 11.5, color: "var(--fg-muted)" }}>
                单次提问均耗
              </div>
              <div
                className="tcer-num metric-val-cost"
                style={{ fontSize: 16, fontWeight: 600, marginTop: 4 }}
              >
                {unmetered
                  ? "不适用"
                  : econ?.cost_per_prompt_usd !== undefined &&
                      econ?.cost_per_prompt_usd !== null
                    ? fmtUsd(econ.cost_per_prompt_usd)
                    : u.user_msgs > 0 && rep.cost > 0
                      ? fmtUsd(rep.cost / u.user_msgs)
                      : "-"}
              </div>
            </div>
          </div>

          {/* Concise Multi-Model Share (only when session used >= 2 models) */}
          {modelList.length >= 2 && (
            <div style={{ display: "flex", flexDirection: "column", gap: 8 }}>
              <div
                style={{
                  display: "flex",
                  alignItems: "center",
                  justifyContent: "space-between",
                  gap: 8,
                }}
              >
                <div style={{ display: "inline-flex", alignItems: "center", gap: 6 }}>
                  <span style={{ fontSize: 13, fontWeight: 600, color: "var(--fg-primary)" }}>
                    本会话模型分布
                  </span>
                  <Badge tone="neutral">{modelList.length}</Badge>
                </div>
                {onOpenModels && (
                  <button
                    type="button"
                    className="obs-inline-link"
                    onClick={onOpenModels}
                  >
                    <span>模型对比</span>
                    <ChevronRight size={12} strokeWidth={1.6} />
                  </button>
                )}
              </div>
              <div style={{ display: "flex", flexDirection: "column", gap: 6 }}>
                {modelList.map((m) => (
                  <div
                    key={m.id}
                    className="ranked-row tcer-num"
                    title={`${m.id} — ${compactTelemetryNum(m.tok)} tok`}
                  >
                    <div className="ranked-row-label">
                      <VendorIcon model={m.id} size={13} />
                      <span style={{ fontSize: 12 }}>{m.name}</span>
                    </div>
                    <div className="share-bar-track" style={{ height: 3 }}>
                      <div
                        className="share-bar-fill"
                        style={{
                          width: `${Math.max(3, Math.min(100, m.tokShare))}%`,
                          background: "rgba(244, 244, 245, 0.65)",
                        }}
                      />
                    </div>
                    <div className="ranked-row-val">
                      <span>{m.tokShare.toFixed(0)}%</span>
                      <small>{compactTelemetryNum(m.tok)}</small>
                    </div>
                  </div>
                ))}
              </div>
            </div>
          )}

          {/* Compact Edited Files Snapshot (top 5, full list lives in 「工具」tab) */}
          {sessionFileRows.length > 0 && (
            <div style={{ display: "flex", flexDirection: "column", gap: 8 }}>
              <div
                style={{
                  display: "flex",
                  alignItems: "center",
                  justifyContent: "space-between",
                  gap: 8,
                }}
              >
                <div style={{ display: "inline-flex", alignItems: "center", gap: 6 }}>
                  <span style={{ fontSize: 13, fontWeight: 600, color: "var(--fg-primary)" }}>
                    主要编辑文件
                  </span>
                  <Badge tone="neutral">{rep.files_touched}</Badge>
                </div>
                {onOpenInsights && (
                  <button
                    type="button"
                    className="obs-inline-link"
                    onClick={onOpenInsights}
                  >
                    <span>查看全部工具与文件</span>
                    <ChevronRight size={12} strokeWidth={1.6} />
                  </button>
                )}
              </div>
              <div style={{ display: "flex", flexDirection: "column", gap: 6 }}>
                {sessionFileRows.map((f) => (
                  <div
                    key={f.path}
                    className="ranked-row tcer-num"
                    title={`${f.path}\n编辑 ${f.ops} 次${f.churnCount > 0 ? `，自返工 ${f.churnCount} 次` : ""}`}
                  >
                    <div className="ranked-row-label">
                      <span className="tcer-mono" style={{ fontSize: 12 }}>
                        {shortFileName(f.path)}
                      </span>
                      {f.churnCount > 0 && <Badge tone="warn">返工</Badge>}
                    </div>
                    <div className="share-bar-track" style={{ height: 3 }}>
                      <div
                        className="share-bar-fill"
                        style={{
                          width: `${Math.max(4, f.barPct)}%`,
                          background:
                            f.churnCount > 0
                              ? "#eab308"
                              : "rgba(244, 244, 245, 0.55)",
                        }}
                      />
                    </div>
                    <div className="ranked-row-val">
                      <span>{f.ops} 次</span>
                    </div>
                  </div>
                ))}
              </div>
            </div>
          )}

          {/* Quiet Direct Navigation Links to Specialized Single-Session Tabs */}
          <div
            style={{
              display: "flex",
              alignItems: "center",
              gap: 10,
              flexWrap: "wrap",
              paddingTop: 6,
            }}
          >
            {onOpenTimeline && (
              <button
                type="button"
                className="btn btn-sm"
                onClick={onOpenTimeline}
                style={{ display: "inline-flex", alignItems: "center", gap: 6 }}
              >
                <Activity size={13} />
                <span>查看逐轮趋势</span>
                <ChevronRight size={12} strokeWidth={1.6} />
              </button>
            )}
            {activeSessionOrigIdx !== null &&
              activeSessionOrigIdx !== undefined && (
                <button
                  type="button"
                  className="btn btn-sm"
                  onClick={() => onOpenTranscript(activeSessionOrigIdx)}
                  style={{ display: "inline-flex", alignItems: "center", gap: 6 }}
                >
                  <MessageSquare size={13} />
                  <span>阅读完整对话</span>
                  <ChevronRight size={12} strokeWidth={1.6} />
                </button>
              )}
            {onOpenInsights && (
              <button
                type="button"
                className="btn btn-sm"
                onClick={onOpenInsights}
                style={{ display: "inline-flex", alignItems: "center", gap: 6 }}
              >
                <Wrench size={13} />
                <span>查看工具明细</span>
                <ChevronRight size={12} strokeWidth={1.6} />
              </button>
            )}
          </div>
        </div>
      )}

      {/* On-Demand SSOT 89-Metric Drawer (also reachable directly when Right Inspector is collapsed) */}
      {!showTelemetryInspector && !dockedInspectorSlot && (
        <div className="obs-quiet-note">
          <span style={{ color: "var(--fg-muted)" }}>
            完整 SSOT 指标字典（已采集 {metricCollectionCounts.collected} /{" "}
            {metricCollectionCounts.total} 项）
          </span>
          <button
            type="button"
            className="obs-inline-link"
            onClick={() => setLedgerDrawerOpen(true)}
          >
            <span>展开字典</span>
            <ChevronRight size={12} strokeWidth={1.6} />
          </button>
        </div>
      )}

      <Drawer
        open={ledgerDrawerOpen}
        title={`底层 ${metricCollectionCounts.total} 项完整计量字典 (SSOT)`}
        onClose={() => setLedgerDrawerOpen(false)}
      >
        <MetricGrid
          schema={schema}
          displayValues={dv}
          defaultBrief={false}
        />
      </Drawer>

      {/* Side-by-Side Session A/B Comparison Workbench Modal */}
      {compareOpen &&
        compareIdxA !== null &&
        compareIdxB !== null &&
        project.sessions[compareIdxA] &&
        project.sessions[compareIdxB] &&
        (() => {
          const envA = project.sessions[compareIdxA];
          const envB = project.sessions[compareIdxB];
          const rA = envA.report;
          const rB = envB.report;
          const uA = rA.usage;
          const uB = rB.usage;
          const dvA = envA.display_values;
          const dvB = envB.display_values;
          const mA = dominantModelId(uA.models, uA.per_model);
          const mB = dominantModelId(uB.models, uB.per_model);

          // Build overlaid per-turn curves (Cumulative Cost $ OR Per-Turn Input Context tok)
          const buildCurve = (env: ReportEnvelopeDto): number[] => {
            const stats = env.report.usage.turn_stats || [];
            if (compareCurveMode === "cost") {
              const tCosts = env.economics?.turn_costs_usd || [];
              if (tCosts.length > 0) {
                let acc = 0;
                return tCosts.map((c) => {
                  acc += c;
                  return acc;
                });
              }
              return [];
            }
            if (stats.length > 0) {
              return stats.map(
                (t) => t.input_tokens + t.cache_write + t.cache_read,
              );
            }
            return [];
          };

          const curveA = buildCurve(envA);
          const curveB = buildCurve(envB);
          const maxTurns = Math.max(2, curveA.length, curveB.length);
          const maxY = curveB.reduce((max, v) => Math.max(max, v), curveA.reduce((max, v) => Math.max(max, v), 1e-6));
          const svgW = 620;
          const svgH = 148;
          const padX = 16;
          const padY = 16;
          const ptCoords = (v: number, idx: number, len: number) => ({
            x:
              len <= 1
                ? padX
                : padX + (idx / Math.max(1, maxTurns - 1)) * (svgW - padX * 2),
            y:
              svgH -
              padY -
              Math.min(1, Math.max(0, v / maxY)) * (svgH - padY * 2),
          });
          const toPoly = (vals: number[]) =>
            vals
              .map((v, idx) => {
                const { x, y } = ptCoords(v, idx, vals.length);
                return `${x.toFixed(1)},${y.toFixed(1)}`;
              })
              .join(" ");

          const rows: {
            label: string;
            valA: string;
            valB: string;
            numA: number | null;
            numB: number | null;
            prefer: "low" | "high" | "neutral";
          }[] = [
            {
              label: "计费总成本",
              valA: fmtUsd(rA.cost),
              valB: fmtUsd(rB.cost),
              numA: rA.cost,
              numB: rB.cost,
              prefer: "low",
            },
            {
              label: "代码净增行",
              valA: cleanText(dvA.net_loc ?? String(rA.net_loc ?? 0)),
              valB: cleanText(dvB.net_loc ?? String(rB.net_loc ?? 0)),
              numA: rA.net_loc,
              numB: rB.net_loc,
              prefer: "high",
            },
            {
              label: "TCER 效率 (行/MT)",
              valA: cleanText(dvA.tcer ?? "-"),
              valB: cleanText(dvB.tcer ?? "-"),
              numA: rA.tcer,
              numB: rB.tcer,
              prefer: "high",
            },
            {
              label: "千行代码成本",
              valA: cleanText(dvA.cpe ?? "-"),
              valB: cleanText(dvB.cpe ?? "-"),
              numA: envA.raw_values.cpe ?? null,
              numB: envB.raw_values.cpe ?? null,
              prefer: "low",
            },
            {
              label: "缓存命中率",
              valA: cleanText(dvA.chr ?? "-"),
              valB: cleanText(dvB.chr ?? "-"),
              numA: rA.chr !== null ? rA.chr * 100 : null,
              numB: rB.chr !== null ? rB.chr * 100 : null,
              prefer: "high",
            },
            {
              label: "缓存净节省",
              valA: fmtUsd(envA.economics?.cache_net_savings_usd ?? 0),
              valB: fmtUsd(envB.economics?.cache_net_savings_usd ?? 0),
              numA: envA.economics?.cache_net_savings_usd ?? 0,
              numB: envB.economics?.cache_net_savings_usd ?? 0,
              prefer: "high",
            },
            {
              label: "峰值输入上下文",
              valA: `${compactTelemetryNum(uA.peak_input_tokens)} tok`,
              valB: `${compactTelemetryNum(uB.peak_input_tokens)} tok`,
              numA: uA.peak_input_tokens,
              numB: uB.peak_input_tokens,
              prefer: "low",
            },
            {
              label: "自返工率",
              valA: cleanText(dvA.churn ?? "-"),
              valB: cleanText(dvB.churn ?? "-"),
              numA: rA.churn_ratio !== null ? rA.churn_ratio * 100 : null,
              numB: rB.churn_ratio !== null ? rB.churn_ratio * 100 : null,
              prefer: "low",
            },
            {
              label: "先读后写率",
              valA: cleanText(dvA.read_before_write ?? "-"),
              valB: cleanText(dvB.read_before_write ?? "-"),
              numA: envA.raw_values.read_before_write ?? null,
              numB: envB.raw_values.read_before_write ?? null,
              prefer: "high",
            },
            {
              label: "工具报错次数",
              valA: `${uA.tool_errors} 次 (${uA.assistant_msgs} 轮)`,
              valB: `${uB.tool_errors} 次 (${uB.assistant_msgs} 轮)`,
              numA: uA.tool_errors,
              numB: uB.tool_errors,
              prefer: "low",
            },
          ];

          return (
            <Modal
              open={compareOpen}
              large
              title="双会话并排 A/B 效能对照台"
              onClose={() => setCompareOpen(false)}
              footer={
                <>
                  <button
                    type="button"
                    className="btn"
                    onClick={() => {
                      const tmp = compareIdxA;
                      setCompareIdxA(compareIdxB);
                      setCompareIdxB(tmp);
                    }}
                  >
                    交换 A / B
                  </button>
                  <button
                    type="button"
                    className="btn btn-primary"
                    onClick={() => setCompareOpen(false)}
                  >
                    完成
                  </button>
                </>
              }
            >
              <div style={{ display: "flex", flexDirection: "column", gap: 14 }}>
                <div className="ab-header-grid">
                  {[
                    {
                      tag: "基准会话 A",
                      color: "#22d3ee",
                      idx: compareIdxA,
                      setIdx: setCompareIdxA,
                      env: envA,
                      model: mA,
                    },
                    {
                      tag: "对照会话 B",
                      color: "#f59e0b",
                      idx: compareIdxB,
                      setIdx: setCompareIdxB,
                      env: envB,
                      model: mB,
                    },
                  ].map((slot) => (
                    <div
                      key={slot.tag}
                      className="ab-session-box"
                      style={{ borderColor: `${slot.color}44` }}
                    >
                      <div
                        style={{
                          display: "flex",
                          alignItems: "center",
                          justifyContent: "space-between",
                          gap: 8,
                        }}
                      >
                        <span
                          style={{
                            fontSize: 11,
                            fontWeight: 650,
                            color: slot.color,
                            display: "inline-flex",
                            alignItems: "center",
                            gap: 6,
                          }}
                        >
                          <SourceIcon
                            source={slot.env.report.meta.source}
                            size={13}
                          />
                          <span>{slot.tag}</span>
                        </span>
                        <button
                          type="button"
                          className="btn btn-sm"
                          style={{ height: 22, padding: "0 8px", fontSize: 11 }}
                          onClick={() => {
                            setCompareOpen(false);
                            onOpenTranscript(slot.idx);
                          }}
                        >
                          <span>打开对话</span>
                          <ChevronRight size={11} strokeWidth={1.6} />
                        </button>
                      </div>

                      <select
                        className="input"
                        style={{ fontSize: 12, padding: "5px 8px" }}
                        value={slot.idx}
                        onChange={(e) => slot.setIdx(Number(e.target.value))}
                      >
                        {project.sessions.map((s, sIdx) => (
                          <option key={sIdx} value={sIdx}>
                            #{sIdx + 1}{" "}
                            {(
                              s.report.meta.title ||
                              s.report.meta.session_id ||
                              `会话 #${sIdx + 1}`
                            ).slice(0, 40)}{" "}
                            ({fmtUsd(s.report.cost)})
                          </option>
                        ))}
                      </select>

                      <div
                        className="tcer-num"
                        style={{
                          display: "flex",
                          alignItems: "center",
                          gap: 10,
                          fontSize: 11.5,
                          color: "var(--fg-secondary)",
                        }}
                      >
                        <VendorIcon model={slot.model} size={13} />
                        <span>{shortenModelId(slot.model || "-")}</span>
                        <span>
                          {fmtShortDateTime(
                            slot.env.report.usage.ended_at ??
                              slot.env.report.usage.started_at,
                          )}
                        </span>
                      </div>
                    </div>
                  ))}
                </div>

                {/* Overlaid Dual-Session SVG Trajectory */}
                <div
                  className="card"
                  style={{ padding: "12px 14px", background: "var(--bg-1)" }}
                >
                  <div
                    style={{
                      display: "flex",
                      alignItems: "center",
                      justifyContent: "space-between",
                      gap: 10,
                      marginBottom: 8,
                    }}
                  >
                    <div
                      style={{
                        display: "flex",
                        alignItems: "center",
                        gap: 14,
                        fontSize: 12,
                      }}
                    >
                      <strong>逐轮演进叠加轨迹</strong>
                      <span style={{ color: "#22d3ee", fontSize: 11.5 }}>
                        ● 会话 A ({curveA.length} 轮)
                      </span>
                      <span style={{ color: "#f59e0b", fontSize: 11.5 }}>
                        ● 会话 B ({curveB.length} 轮)
                      </span>
                    </div>
                    <div className="pill-strip">
                      <button
                        type="button"
                        className={`pill-btn ${
                          compareCurveMode === "cost" ? "active" : ""
                        }`}
                        onClick={() => setCompareCurveMode("cost")}
                      >
                        累计成本 ($)
                      </button>
                      <button
                        type="button"
                        className={`pill-btn ${
                          compareCurveMode === "context" ? "active" : ""
                        }`}
                        onClick={() => setCompareCurveMode("context")}
                      >
                        输入上下文 (tok)
                      </button>
                    </div>
                  </div>
                  {curveA.length < 2 && curveB.length < 2 ? (
                    <div
                      style={{
                        padding: "24px 12px",
                        textAlign: "center",
                        fontSize: 12,
                        color: "var(--fg-muted)",
                      }}
                    >
                      当前对比会话均为单轮或缺少逐轮计费明细，无需绘制演进折线（总计对比如见下方矩阵）
                    </div>
                  ) : (
                    <svg
                      viewBox={`0 0 ${svgW} ${svgH}`}
                      width="100%"
                      height={svgH}
                      style={{ display: "block", overflow: "visible" }}
                    >
                      <line
                        x1={padX}
                        y1={svgH - padY}
                        x2={svgW - padX}
                        y2={svgH - padY}
                        stroke="rgba(255,255,255,0.08)"
                        strokeWidth="1"
                      />
                      <line
                        x1={padX}
                        y1={padY}
                        x2={svgW - padX}
                        y2={padY}
                        stroke="rgba(255,255,255,0.05)"
                        strokeDasharray="3 3"
                        strokeWidth="1"
                      />
                      {curveA.length >= 2 ? (
                        <polyline
                          fill="none"
                          stroke="#22d3ee"
                          strokeWidth="2.2"
                          points={toPoly(curveA)}
                        />
                      ) : curveA.length === 1 ? (
                        <circle
                          cx={ptCoords(curveA[0], 0, 1).x}
                          cy={ptCoords(curveA[0], 0, 1).y}
                          r={3.5}
                          fill="#22d3ee"
                        />
                      ) : null}
                      {curveB.length >= 2 ? (
                        <polyline
                          fill="none"
                          stroke="#f59e0b"
                          strokeWidth="2.2"
                          points={toPoly(curveB)}
                        />
                      ) : curveB.length === 1 ? (
                        <circle
                          cx={ptCoords(curveB[0], 0, 1).x}
                          cy={ptCoords(curveB[0], 0, 1).y}
                          r={3.5}
                          fill="#f59e0b"
                        />
                      ) : null}
                      <text
                        x={svgW - padX}
                        y={padY - 4}
                        textAnchor="end"
                        fill="rgba(156,163,175,0.75)"
                        fontSize="10.5"
                      >
                        峰值{" "}
                        {compareCurveMode === "cost"
                          ? fmtUsd(maxY)
                          : `${compactTelemetryNum(maxY)} tok`}
                      </text>
                    </svg>
                  )}
                </div>

                {/* 10-Dimension Head-to-Head Matrix */}
                <div className="data-table-wrap">
                  <table className="data-table ab-matrix-table tcer-num">
                    <thead>
                      <tr>
                        <th>对比维度</th>
                        <th className="num" style={{ color: "#22d3ee" }}>
                          基准会话 A
                        </th>
                        <th className="num" style={{ color: "#f59e0b" }}>
                          对照会话 B
                        </th>
                        <th className="num">相对差异 (B vs A)</th>
                      </tr>
                    </thead>
                    <tbody>
                      {rows.map((row) => {
                        const bothValid =
                          row.numA !== null &&
                          row.numB !== null &&
                          Number.isFinite(row.numA) &&
                          Number.isFinite(row.numB);
                        let deltaText = "-";
                        let bIsBetter: boolean | null = null;
                        if (bothValid && row.numA !== null && row.numB !== null) {
                          const diff = row.numB - row.numA;
                          if (Math.abs(diff) < 1e-6) {
                            deltaText = "持平";
                          } else if (Math.abs(row.numA) > 1e-6) {
                            const pct = (diff / Math.abs(row.numA)) * 100;
                            deltaText = `${pct >= 0 ? "+" : ""}${pct.toFixed(1)}%`;
                          } else {
                            deltaText = `${diff >= 0 ? "+" : ""}${diff.toFixed(1)}`;
                          }
                          if (Math.abs(diff) >= 1e-6 && row.prefer !== "neutral") {
                            bIsBetter =
                              row.prefer === "high" ? diff > 0 : diff < 0;
                          }
                        }

                        return (
                          <tr key={row.label}>
                            <td style={{ color: "var(--fg-secondary)" }}>
                              {row.label}
                            </td>
                            <td
                              className="num"
                              style={{
                                fontWeight: bIsBetter === false ? 650 : 450,
                                color:
                                  bIsBetter === false
                                    ? "#6ee7b7"
                                    : "var(--fg-primary)",
                              }}
                            >
                              {row.valA}
                            </td>
                            <td
                              className="num"
                              style={{
                                fontWeight: bIsBetter === true ? 650 : 450,
                                color:
                                  bIsBetter === true
                                    ? "#6ee7b7"
                                    : "var(--fg-primary)",
                              }}
                            >
                              {row.valB}
                            </td>
                            <td
                              className="num"
                              style={{
                                color:
                                  bIsBetter === true
                                    ? "#6ee7b7"
                                    : bIsBetter === false
                                      ? "#fcd34d"
                                      : "var(--fg-muted)",
                              }}
                            >
                              {deltaText}
                            </td>
                          </tr>
                        );
                      })}
                    </tbody>
                  </table>
                </div>
              </div>
            </Modal>
          );
        })()}
        </div>
      </div>

      {/* Right Column: Turn Forensic Inspector OR T3-Style Floating Telemetry Inspector */}
      {dockedInspectorSlot ? (
        dockedInspectorSlot
      ) : showTelemetryInspector ? (
        <aside className="t3-right-inspector" aria-label="右侧遥测检视面板">
          <div className="t3-inspector-card">
            {/* Section 1: Session / Project Context */}
            <div className="t3-inspector-section">
              <div className="t3-inspector-head">
                <span>{isAggregate ? "工作区概况" : "会话概况"}</span>
                {!isAggregate && activeEnvelope.t3_origin && onJumpT3Origin && (
                  <button
                    type="button"
                    className="obs-inline-link"
                    style={{ color: "#67e8f9", fontSize: 11, padding: "1px 4px" }}
                    onClick={() => onJumpT3Origin(activeEnvelope.t3_origin!)}
                  >
                    <span>编排树</span>
                    <ChevronRight size={12} strokeWidth={1.6} />
                  </button>
                )}
              </div>
              <div className="t3-kv-list tcer-num">
                <div className="t3-kv-row">
                  <span className="t3-kv-label">来源</span>
                  <span
                    className="t3-kv-val"
                    title={
                      isAggregate && (project.active_sources?.length ?? 0) > 1
                        ? project.active_sources!
                            .map((s) => formatProviderLabel(s))
                            .join(" / ")
                        : undefined
                    }
                  >
                    {isAggregate && (project.active_sources?.length ?? 0) > 1 ? (
                      <span
                        style={{
                          display: "inline-flex",
                          alignItems: "center",
                          justifyContent: "flex-end",
                          gap: 6,
                        }}
                      >
                        <span>多源聚合</span>
                        <span
                          style={{
                            color: "var(--fg-muted)",
                            fontSize: "var(--text-2xs)",
                            fontWeight: 500,
                          }}
                        >
                          {project.active_sources!.length} 个来源
                        </span>
                      </span>
                    ) : (
                      formatProviderLabel(
                        isAggregate
                          ? project.source
                          : String(activeEnvelope.report.meta.source),
                      )
                    )}
                  </span>
                </div>
                {dv.duration && dv.duration !== "-" && dv.duration !== "不适用" && (
                  <div className="t3-kv-row">
                    <span className="t3-kv-label">
                      {isAggregate ? "跨度" : "时长"}
                    </span>
                    <span className="t3-kv-val">
                      {cleanText(dv.duration)}
                      {lookup.duration?.unit ? ` ${cleanText(lookup.duration.unit)}` : ""}
                    </span>
                  </div>
                )}
                {u.peak_input_tokens > 0 && (
                  <div className="t3-kv-row">
                    <span className="t3-kv-label">峰值上下文</span>
                    <span className="t3-kv-val">
                      {compactTelemetryNum(u.peak_input_tokens)}
                    </span>
                  </div>
                )}
                {!isAggregate && (
                  <div className="t3-kv-row">
                    <span className="t3-kv-label">形态</span>
                    <span className="t3-kv-val">
                      {TASK_META[econ?.inferred_task_category || ""]?.label ||
                        "开发会话"}
                    </span>
                  </div>
                )}
                {rep.subagent_count > 0 && (
                  <div className="t3-kv-row">
                    <span className="t3-kv-label">并入子代理</span>
                    <span className="t3-kv-val">{rep.subagent_count}</span>
                  </div>
                )}
              </div>
            </div>

            {/* Section 2: Token & Cache Breakdown (T3-style micro bars) */}
            <div className="t3-inspector-section">
              <div className="t3-inspector-head">
                <span>Token 与缓存</span>
                {!unmetered && (
                  <span
                    className="tcer-num"
                    style={{ fontSize: 12, color: "var(--fg-secondary)", fontWeight: 450 }}
                    title={`精确总计 ${kpiTokExact}`}
                  >
                    {kpiTokVal}
                  </span>
                )}
              </div>
              {tokenSegments.length > 0 ? (
                <div className="t3-kv-list tcer-num">
                  {tokenSegments
                    .filter((seg) => seg.val > 0 || seg.pct > 0)
                    .map((seg) => (
                      <div
                        key={seg.key}
                        className="t3-meter-row"
                        title={`${seg.label}：${seg.val.toLocaleString()} (${seg.pct.toFixed(1)}%)`}
                      >
                        <span className="t3-kv-label">{seg.label}</span>
                        <div className="t3-micro-track">
                          <div
                            className="t3-micro-fill"
                            style={{
                              width: `${Math.max(2, Math.min(100, seg.pct))}%`,
                            }}
                          />
                        </div>
                        <span className="t3-kv-val">
                          {seg.pct > 0 && seg.pct < 0.5
                            ? "<1%"
                            : `${seg.pct.toFixed(0)}%`}
                        </span>
                      </div>
                    ))}
                </div>
              ) : (
                <div style={{ fontSize: 12, color: "var(--fg-muted)" }}>
                  无 Token 明细
                </div>
              )}
            </div>

            {/* Section 3: Model Share (Single Session) OR Interactive Cohort Slice (Project) */}
            <div className="t3-inspector-section">
              {isAggregate ? (
                <>
                  <div className="t3-inspector-head">
                    <div className="pill-strip">
                      {(
                        [
                          ["task", "形态"],
                          ["model", "模型"],
                          ["scale", "规模"],
                          ["health", "健康"],
                        ] as [CohortDimension, string][]
                      ).map(([id, lbl]) => (
                        <button
                          key={id}
                          type="button"
                          className={`pill-btn ${cohortDim === id ? "active" : ""}`}
                          style={{ padding: "2.5px 6px", fontSize: 11 }}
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
                          className="obs-inline-link"
                          style={{ fontSize: 11, padding: "1px 4px" }}
                          onClick={onOpenModels}
                        >
                          <span>明细</span>
                          <ChevronRight size={11} strokeWidth={1.6} />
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
                    <div className="t3-kv-list tcer-num">
                      {modelList.map((m) => {
                        const isSel = modelFilter === m.id;
                        return (
                          <button
                            key={m.id}
                            type="button"
                            className={`cohort-model-row ${isSel ? "active" : ""}`}
                            style={{
                              padding: "5px 6px",
                              margin: "0 -6px",
                              width: "calc(100% + 12px)",
                              borderRadius: 6,
                            }}
                            title={`点击按模型「${m.id}」筛选会话`}
                            onClick={() =>
                              setModelFilter((prev) =>
                                prev === m.id ? null : m.id,
                              )
                            }
                          >
                            <div className="ranked-row-label">
                              <VendorIcon model={m.id} size={13} />
                              <span style={{ fontSize: 12 }}>{m.name}</span>
                            </div>
                            <div className="t3-micro-track">
                              <div
                                className="t3-micro-fill"
                                style={{
                                  width: `${Math.max(3, Math.min(100, m.costShare))}%`,
                                }}
                              />
                            </div>
                            <span className="t3-kv-val" style={{ fontSize: 11.5 }}>
                              {m.cost >= 0
                                ? fmtUsd(m.cost)
                                : compactTelemetryNum(m.tok)}
                            </span>
                          </button>
                        );
                      })}
                    </div>
                  )}
                </>
              ) : (
                <>
                  <div className="t3-inspector-head">
                    <span>模型份额</span>
                  </div>
                  <div className="t3-kv-list tcer-num">
                    {modelList.map((m) => (
                      <div
                        key={m.id}
                        className="t3-meter-row-wide"
                        title={m.id}
                      >
                        <div className="ranked-row-label">
                          <VendorIcon model={m.id} size={13} />
                          <span style={{ fontSize: 12, color: "var(--fg-primary)" }}>
                            {m.name}
                          </span>
                        </div>
                        <div className="t3-micro-track">
                          <div
                            className="t3-micro-fill"
                            style={{
                              width: `${Math.max(3, Math.min(100, m.tokShare))}%`,
                            }}
                          />
                        </div>
                        <span className="t3-kv-val" style={{ fontSize: 11.5 }}>
                          {m.tokShare.toFixed(0)}%
                        </span>
                      </div>
                    ))}
                  </div>
                </>
              )}
            </div>

            {/* Section 4: On-Demand 89-Metric SSOT Ledger Drawer Trigger */}
            <div className="t3-inspector-section">
              <button
                type="button"
                className="t3-inspector-action"
                onClick={() => setLedgerDrawerOpen(true)}
              >
                <span>完整指标字典</span>
                <span
                  className="tcer-num"
                  style={{
                    display: "inline-flex",
                    alignItems: "center",
                    gap: 4,
                    color: "var(--fg-muted)",
                    fontSize: 11.5,
                  }}
                >
                  <span>
                    {metricCollectionCounts.collected}/{metricCollectionCounts.total}
                  </span>
                  <ChevronRight size={13} strokeWidth={1.6} />
                </span>
              </button>
            </div>
          </div>
        </aside>
      ) : null}
    </div>
  );
}

export interface SessionTimelineDeepDiveProps {
  project?: AnalyzedProjectDto;
  activeEnvelope: ReportEnvelopeDto;
  activeSessionOrigIdx?: number | null;
  contextAnatomy?: ContextBloatAnatomyDto | null;
  onJumpTurn?: (turnIndex: number) => void;
  onJumpUserTurn?: (oneBasedTurn: number) => void;
  inspectedTarget?: { sessionOrigIdx: number; turnZeroIdx: number } | null;
  onInspectTarget?: (
    target: { sessionOrigIdx: number; turnZeroIdx: number } | null,
  ) => void;
  dockedInspectorSlot?: React.ReactNode;
}

/**
 * Single-Session Timeline & Forensic Deep-Dive (dedicated to the 「趋势」tab):
 * - Pulse outlier strip (`PulseOutlierStrip`)
 * - Per-turn stacked Token composition (`TurnTimelineChart`)
 * - Single-session trajectory explorer (`MultiSeriesLineChart`) with drag-brush attribution
 * - Factual Context Composition & Top Payload Drivers (no repetitive hardcoded advice)
 * - Turn-by-turn call waterfall table (`逐轮调用`) linked to pulse brushing & docked inspector
 */
export function SessionTimelineDeepDive({
  project,
  activeEnvelope,
  activeSessionOrigIdx,
  contextAnatomy,
  onJumpTurn,
  onJumpUserTurn,
  inspectedTarget,
  onInspectTarget,
  dockedInspectorSlot,
}: SessionTimelineDeepDiveProps) {
  const [sessMeasure, setSessMeasure] = useState<SessionMeasure>("turn_cost");
  const [sessPulseMode, setSessPulseMode] = useState<SessionPulseMode>("cost");
  const [sessPulseRange, setSessPulseRange] = useState<[number, number] | null>(
    null,
  );
  const [linkedTurnIdx, setLinkedTurnIdx] = useState<number | null>(null);
  const [showAllRows, setShowAllRows] = useState(false);
  const waterfallScrollRef = useRef<HTMLDivElement | null>(null);

  const rep = activeEnvelope.report;
  const u = rep.usage;

  const resolvedSessionOrigIdx = useMemo(() => {
    if (activeSessionOrigIdx !== null && activeSessionOrigIdx !== undefined) {
      return activeSessionOrigIdx;
    }
    if (!project?.sessions?.length) return null;
    const hit = project.sessions.findIndex((s) => s === activeEnvelope);
    if (hit >= 0) return hit;
    const sid = rep.meta.session_id;
    if (sid) {
      const byId = project.sessions.findIndex(
        (s) => s.report.meta.session_id === sid,
      );
      if (byId >= 0) return byId;
    }
    return null;
  }, [activeSessionOrigIdx, project?.sessions, activeEnvelope, rep.meta.session_id]);

  useEffect(() => {
    setSessPulseRange(null);
    setLinkedTurnIdx(null);
    setShowAllRows(false);
  }, [rep.meta.session_id, resolvedSessionOrigIdx]);

  const turnCosts = useMemo(
    () => computeSessionTurnCosts(activeEnvelope),
    [activeEnvelope],
  );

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

  const turnBrushAttribution = useMemo(() => {
    if (
      !sessPulseRange ||
      visibleTurnIndices.length === 0 ||
      visibleTurnIndices.length >= u.turn_stats.length
    ) {
      return null;
    }
    const selSet = new Set(visibleTurnIndices);
    const restIndices = u.turn_stats
      .map((_, i) => i)
      .filter((i) => !selSet.has(i));
    if (restIndices.length === 0) return null;

    const sumTurns = (idxs: number[]) => {
      let cost = 0;
      let ctx = 0;
      let cr = 0;
      let errs = 0;
      let peakIdx = idxs[0];
      let peakCost = -1;
      for (const i of idxs) {
        const t = u.turn_stats[i];
        const c = turnCosts[i] ?? 0;
        cost += c;
        if (c > peakCost) {
          peakCost = c;
          peakIdx = i;
        }
        ctx += t.input_tokens + t.cache_write + t.cache_read;
        cr += t.cache_read;
        errs += t.errors || 0;
      }
      const peakApiTurnZero = u.turn_stats[peakIdx]?.turn ?? peakIdx;
      return {
        n: idxs.length,
        totalCost: cost,
        meanCost: cost / idxs.length,
        meanCtx: ctx / idxs.length,
        chr: ctx > 0 ? (cr / ctx) * 100 : null,
        errs,
        peakTurnZero: peakApiTurnZero,
        peakUserTurnZero: apiTurnToUserTurnZero(u, peakApiTurnZero),
      };
    };

    const sub = sumTurns(visibleTurnIndices);
    const base = sumTurns(restIndices);
    const costMult = base.meanCost > 1e-6 ? sub.meanCost / base.meanCost : null;
    const ctxMult = base.meanCtx > 1 ? sub.meanCtx / base.meanCtx : null;
    const chrDiff =
      sub.chr !== null && base.chr !== null ? sub.chr - base.chr : null;

    return {
      sub,
      base,
      costMult,
      ctxMult,
      chrDiff,
      rangeLabel: `#${sessPulseRange[0] + 1} ~ #${sessPulseRange[1] + 1}`,
    };
  }, [sessPulseRange, visibleTurnIndices, u, turnCosts]);

  const trajectoryChart = useMemo(() => {
    const compSet = new Set(u.compaction_turns || []);
    const locByTurn = new Map<number, [number, number]>();
    for (const [tIdx, add, del] of u.turn_net_locs || []) {
      const prev = locByTurn.get(tIdx) ?? [0, 0];
      locByTurn.set(tIdx, [prev[0] + add, prev[1] + del]);
    }

    const activeTurnLink =
      linkedTurnIdx ??
      (inspectedTarget &&
      (resolvedSessionOrigIdx === null ||
        inspectedTarget.sessionOrigIdx === resolvedSessionOrigIdx)
        ? (() => {
            const hitI = u.turn_stats.findIndex(
              (st) =>
                (st.user_turn !== null &&
                st.user_turn !== undefined &&
                st.user_turn > 0
                  ? st.user_turn - 1
                  : st.turn) === inspectedTarget.turnZeroIdx,
            );
            return hitI >= 0 ? hitI : inspectedTarget.turnZeroIdx;
          })()
        : null);

    const extTurnPos =
      activeTurnLink !== null ? visibleTurnIndices.indexOf(activeTurnLink) : -1;

    const handlePick = (pos: number) => {
      const origI = visibleTurnIndices[pos];
      const t = origI !== undefined ? u.turn_stats[origI] : undefined;
      if (!t) return;
      const userTurnZero = apiTurnToUserTurnZero(u, t.turn);
      if (onInspectTarget && resolvedSessionOrigIdx !== null) {
        onInspectTarget({
          sessionOrigIdx: resolvedSessionOrigIdx,
          turnZeroIdx: userTurnZero,
        });
      } else if (onJumpTurn) {
        onJumpTurn(t.turn);
      }
    };

    const handleBrush = (indices: number[]) => {
      const mapped = indices
        .map((pos) => visibleTurnIndices[pos])
        .filter((v): v is number => v !== undefined);
      if (mapped.length > 0) {
        setSessPulseRange([
          mapped.reduce((lo, v) => Math.min(lo, v)),
          mapped.reduce((hi, v) => Math.max(hi, v)),
        ]);
      }
    };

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
        primary: { label: "单轮成本", color: "#f59e0b", format: fmtUsd },
        secondary: undefined,
        dualAxis: false,
        percentiles: calcQuantiles(pts.map((p) => p.y1)),
        externalHoverIdx: extTurnPos >= 0 ? extTurnPos : null,
        onHoverIdx: (pos: number | null) =>
          setLinkedTurnIdx(pos !== null ? visibleTurnIndices[pos] ?? null : null),
        onPick: handlePick,
        onBrush: handleBrush,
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
        primary: { label: "累计成本", color: "#f59e0b", format: fmtUsd },
        secondary: {
          label: "累计净增行",
          color: "#3b82f6",
          unit: "行",
          format: (v: number) => compactTelemetryNum(Math.round(v)),
        },
        dualAxis: true,
        percentiles: null,
        externalHoverIdx: extTurnPos >= 0 ? extTurnPos : null,
        onHoverIdx: (pos: number | null) =>
          setLinkedTurnIdx(pos !== null ? visibleTurnIndices[pos] ?? null : null),
        onPick: handlePick,
        onBrush: handleBrush,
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
        externalHoverIdx: extTurnPos >= 0 ? extTurnPos : null,
        onHoverIdx: (pos: number | null) =>
          setLinkedTurnIdx(pos !== null ? visibleTurnIndices[pos] ?? null : null),
        onPick: handlePick,
        onBrush: handleBrush,
      };
    }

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
      externalHoverIdx: extTurnPos >= 0 ? extTurnPos : null,
      onHoverIdx: (pos: number | null) =>
        setLinkedTurnIdx(pos !== null ? visibleTurnIndices[pos] ?? null : null),
      onPick: handlePick,
      onBrush: handleBrush,
    };
  }, [
    sessMeasure,
    visibleTurnIndices,
    u,
    turnCosts,
    rep.cost,
    linkedTurnIdx,
    inspectedTarget,
    resolvedSessionOrigIdx,
    onInspectTarget,
    onJumpTurn,
  ]);

  const turnWaterfallRows = useMemo(() => {
    const compSet = new Set(u.compaction_turns || []);
    const locMap = new Map<number, [number, number]>();
    for (const [tIdx, add, del] of u.turn_net_locs || []) {
      const prev = locMap.get(tIdx) ?? [0, 0];
      locMap.set(tIdx, [prev[0] + add, prev[1] + del]);
    }
    const maxTurnTok = u.turn_stats.reduce(
      (max, t) =>
        Math.max(
          max,
          t.input_tokens + t.cache_write + t.cache_read + t.output_tokens,
        ),
      1,
    );
    const durQs = calcQuantiles(
      u.turn_stats
        .map((t) => (t.duration_ms ? t.duration_ms / 1000 : 0))
        .filter((v) => v > 0),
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

  const displayedWaterfallRows = useMemo(
    () => (showAllRows ? turnWaterfallRows : turnWaterfallRows.slice(0, 14)),
    [showAllRows, turnWaterfallRows],
  );
  const useWaterfallVirtual = showAllRows && displayedWaterfallRows.length > 50;
  const waterfallVirtualizer = useVirtualizer({
    count: useWaterfallVirtual ? displayedWaterfallRows.length : 0,
    getScrollElement: () => waterfallScrollRef.current,
    estimateSize: () => 40,
    overscan: 14,
  });

  const showContextAnatomyBlock = useMemo(() => {
    if (!contextAnatomy) return false;
    if (contextAnatomy.culprits.length > 0) return true;
    return contextAnatomy.categories.filter((c) => c.share_pct > 0.5).length >= 2;
  }, [contextAnatomy]);

  const visibleTurnStats = useMemo(
    () => visibleTurnIndices.map((i) => u.turn_stats[i]),
    [visibleTurnIndices, u.turn_stats],
  );

  return (
    <div className="overview-master-detail">
      <div className="overview-master-col">
        <div className="obs-overview-stack">
          {/* 1. Pulse Square-Root Outlier Strip */}
          {sessionPulseBuckets.length >= 6 && (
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
              highlightedIndex={
                linkedTurnIdx ??
                (inspectedTarget &&
                (resolvedSessionOrigIdx === null ||
                  inspectedTarget.sessionOrigIdx === resolvedSessionOrigIdx)
                  ? (() => {
                      const hitI = u.turn_stats.findIndex(
                        (st) =>
                          (st.user_turn !== null &&
                          st.user_turn !== undefined &&
                          st.user_turn > 0
                            ? st.user_turn - 1
                            : st.turn) === inspectedTarget.turnZeroIdx,
                      );
                      return hitI >= 0 ? hitI : inspectedTarget.turnZeroIdx;
                    })()
                  : null)
              }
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

          {/* Turn Brush Attribution */}
          {turnBrushAttribution && (
            <div
              className="brush-diff-strip tcer-num"
              data-testid="turn-brush-diff-attribution"
            >
              <div className="brush-diff-head">
                <div
                  style={{
                    display: "flex",
                    alignItems: "center",
                    gap: 10,
                    flexWrap: "wrap",
                  }}
                >
                  <Badge tone="native">
                    框选回合 {turnBrushAttribution.rangeLabel}
                  </Badge>
                  <span style={{ fontSize: 12, color: "var(--fg-muted)" }}>
                    {turnBrushAttribution.sub.n} 轮对比其余{" "}
                    {turnBrushAttribution.base.n} 轮
                  </span>
                  <span style={{ fontSize: 12 }}>
                    单轮均摊{" "}
                    <strong style={{ color: "var(--metric-cost)" }}>
                      {fmtUsd(turnBrushAttribution.sub.meanCost)}
                    </strong>{" "}
                    对比其余 {fmtUsd(turnBrushAttribution.base.meanCost)}
                    {turnBrushAttribution.costMult !== null && (
                      <strong
                        style={{
                          marginLeft: 6,
                          color:
                            turnBrushAttribution.costMult > 1.25
                              ? "#fcd34d"
                              : "#6ee7b7",
                        }}
                      >
                        {turnBrushAttribution.costMult.toFixed(2)}×
                      </strong>
                    )}
                  </span>
                  {turnBrushAttribution.ctxMult !== null && (
                    <span className="brush-driver-chip">
                      <span>上下文水位</span>
                      <strong>{turnBrushAttribution.ctxMult.toFixed(2)}×</strong>
                    </span>
                  )}
                  {turnBrushAttribution.chrDiff !== null && (
                    <span className="brush-driver-chip">
                      <span>缓存命中差</span>
                      <strong
                        style={{
                          color:
                            turnBrushAttribution.chrDiff < -2
                              ? "#fcd34d"
                              : "#6ee7b7",
                        }}
                      >
                        {turnBrushAttribution.chrDiff >= 0 ? "+" : ""}
                        {turnBrushAttribution.chrDiff.toFixed(1)}pt
                      </strong>
                    </span>
                  )}
                  {turnBrushAttribution.sub.errs > 0 && (
                    <span
                      className="brush-driver-chip"
                      style={{ color: "#fca5a5" }}
                    >
                      工具报错 {turnBrushAttribution.sub.errs} 次
                    </span>
                  )}
                </div>

                <div
                  style={{ display: "inline-flex", alignItems: "center", gap: 6 }}
                >
                  {onInspectTarget && resolvedSessionOrigIdx !== null && (
                    <button
                      type="button"
                      className="btn btn-xs btn-subtle-accent"
                      onClick={() =>
                        onInspectTarget({
                          sessionOrigIdx: resolvedSessionOrigIdx,
                          turnZeroIdx: turnBrushAttribution.sub.peakUserTurnZero,
                        })
                      }
                    >
                      <PanelRightOpen size={11} />
                      <span>
                        同屏检视峰值轮 #
                        {turnBrushAttribution.sub.peakTurnZero + 1}
                      </span>
                    </button>
                  )}
                  <button
                    type="button"
                    className="btn btn-xs"
                    onClick={() => setSessPulseRange(null)}
                  >
                    清除框选
                  </button>
                </div>
              </div>
            </div>
          )}

          {/* 2. Per-Turn Stacked Token Composition Chart */}
          <TurnTimelineChart
            turns={visibleTurnStats}
            compactionTurns={u.compaction_turns}
            onSelectTurn={(t) => {
              if (onInspectTarget && resolvedSessionOrigIdx !== null) {
                onInspectTarget({
                  sessionOrigIdx: resolvedSessionOrigIdx,
                  turnZeroIdx: apiTurnToUserTurnZero(u, t),
                });
              } else {
                onJumpTurn?.(t);
              }
            }}
          />

          {/* 3. Single-Session Trajectory Explorer */}
          {trajectoryChart.points.length >= 3 && (
            <div className="obs-chart-flush">
              <MultiSeriesLineChart
                title="单会话轨迹演进"
                headerRight={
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
                }
                points={trajectoryChart.points}
                primary={trajectoryChart.primary}
                secondary={trajectoryChart.secondary}
                dualAxis={trajectoryChart.dualAxis}
                percentiles={trajectoryChart.percentiles}
                externalHoverIdx={trajectoryChart.externalHoverIdx}
                onHoverIndexChange={trajectoryChart.onHoverIdx}
                height={210}
                onSelectIndex={trajectoryChart.onPick}
                onBrushIndices={trajectoryChart.onBrush}
              />
            </div>
          )}

          {/* 4. Clean Factual Context Composition & Top Payload Items (zero repetitive hardcoded advice) */}
          {showContextAnatomyBlock && contextAnatomy && (
            <div className="bloat-anatomy-shell">
              <div
                style={{
                  display: "flex",
                  alignItems: "center",
                  justifyContent: "space-between",
                  gap: 12,
                  flexWrap: "wrap",
                }}
              >
                <div
                  style={{ display: "inline-flex", alignItems: "center", gap: 7 }}
                >
                  <Layers size={13} style={{ color: "var(--fg-secondary)" }} />
                  <strong style={{ fontSize: 13, fontWeight: 550 }}>
                    上下文构成
                  </strong>
                </div>
                <div
                  className="tcer-num"
                  style={{
                    display: "inline-flex",
                    alignItems: "center",
                    gap: 14,
                    fontSize: 11.5,
                    color: "var(--fg-muted)",
                    flexWrap: "wrap",
                  }}
                >
                  <span>
                    峰值{" "}
                    <strong style={{ color: "var(--fg-primary)" }}>
                      {compactTelemetryNum(contextAnatomy.peak_context_tokens)}{" "}
                      tok
                    </strong>{" "}
                    U{contextAnatomy.peak_turn}
                  </span>
                  <span>
                    新增输入{" "}
                    <strong style={{ color: "var(--fg-primary)" }}>
                      {compactTelemetryNum(
                        contextAnatomy.total_fresh_input_tokens,
                      )}{" "}
                      tok
                    </strong>
                  </span>
                  {contextAnatomy.compaction_count > 0 && (
                    <span style={{ color: "#eab308" }}>
                      压缩 {contextAnatomy.compaction_count} 次{" "}
                      {fmtUsd(contextAnatomy.compaction_rebuild_cost_usd)}
                    </span>
                  )}
                </div>
              </div>

              <div>
                <div className="bloat-cat-strip">
                  {contextAnatomy.categories
                    .filter((cat) => cat.share_pct > 0.2)
                    .map((cat) => (
                      <div
                        key={cat.key}
                        title={`${cat.label}：${cat.share_pct.toFixed(1)}%，约 ${compactTelemetryNum(cat.est_tokens)} tok`}
                        style={{
                          width: `${cat.share_pct}%`,
                          background: cat.color,
                        }}
                      />
                    ))}
                </div>
                <div
                  className="tcer-num"
                  style={{
                    display: "flex",
                    flexWrap: "wrap",
                    gap: "6px 16px",
                    marginTop: 7,
                    fontSize: 11.5,
                    color: "var(--fg-secondary)",
                  }}
                >
                  {contextAnatomy.categories
                    .filter((cat) => cat.share_pct > 0.1)
                    .map((cat) => (
                      <span
                        key={cat.key}
                        style={{
                          display: "inline-flex",
                          alignItems: "center",
                          gap: 5,
                        }}
                      >
                        <i
                          style={{
                            width: 7,
                            height: 7,
                            borderRadius: 2,
                            background: cat.color,
                            display: "inline-block",
                          }}
                        />
                        <span>{cat.label}</span>
                        <strong style={{ color: "var(--fg-primary)" }}>
                          {cat.share_pct.toFixed(0)}%
                        </strong>
                        <span style={{ color: "var(--fg-muted)" }}>
                          {compactTelemetryNum(cat.est_tokens)}
                        </span>
                      </span>
                    ))}
                </div>
              </div>

              {contextAnatomy.culprits.length > 0 && (
                <div className="bloat-culprit-list">
                  {contextAnatomy.culprits.slice(0, 6).map((c, idx) => (
                    <div
                      key={`${c.turn_index}-${c.step_id ?? idx}`}
                      className="bloat-culprit-row"
                      title={`${c.category} — ${c.title}\n载荷体积：${(c.payload_chars / 1024).toFixed(1)} KB${c.line_count > 0 ? ` / ${c.line_count} 行` : ""}`}
                    >
                      <span
                        className="tcer-mono tcer-num"
                        style={{
                          fontSize: 11,
                          padding: "2px 6px",
                          borderRadius: 5,
                          background: "rgba(56, 189, 248, 0.12)",
                          color: "#7dd3fc",
                          textAlign: "center",
                        }}
                      >
                        U{c.turn_index}
                      </span>

                      <div style={{ minWidth: 0, overflow: "hidden" }}>
                        <div
                          style={{
                            display: "flex",
                            alignItems: "center",
                            gap: 6,
                            minWidth: 0,
                          }}
                        >
                          <Badge
                            tone={
                              c.category.includes("压缩")
                                ? "warn"
                                : c.category.includes("命令") ||
                                    c.category.includes("搜索")
                                  ? "orch"
                                  : "neutral"
                            }
                          >
                            {c.category}
                          </Badge>
                          <span
                            className="tcer-mono"
                            style={{
                              fontWeight: 550,
                              overflow: "hidden",
                              textOverflow: "ellipsis",
                              whiteSpace: "nowrap",
                              color: "var(--fg-primary)",
                            }}
                          >
                            {c.title}
                          </span>
                          <span
                            className="tcer-num"
                            style={{
                              fontSize: 11,
                              color: "var(--fg-muted)",
                              whiteSpace: "nowrap",
                              flexShrink: 0,
                            }}
                          >
                            {(c.payload_chars / 1024).toFixed(1)} KB
                            {c.line_count > 0 ? ` / ${c.line_count} 行` : ""}
                          </span>
                        </div>
                      </div>

                      <div className="bloat-culprit-bar-col">
                        <div className="share-bar-track">
                          <div
                            className="share-bar-fill"
                            style={{
                              width: `${Math.max(5, Math.min(100, c.share_pct * 1.6))}%`,
                              background: c.category.includes("压缩")
                                ? "#ef4444"
                                : c.category.includes("命令")
                                  ? "#f59e0b"
                                  : "#3b82f6",
                            }}
                          />
                        </div>
                      </div>

                      <div
                        className="tcer-num"
                        style={{ textAlign: "right", whiteSpace: "nowrap" }}
                      >
                        <strong style={{ color: "var(--fg-white)" }}>
                          +{compactTelemetryNum(c.impact_tokens)}
                        </strong>
                        <span
                          style={{
                            marginLeft: 4,
                            fontSize: 10.5,
                            color: "var(--fg-muted)",
                          }}
                        >
                          {c.share_pct.toFixed(0)}%
                        </span>
                      </div>

                      <div
                        style={{
                          textAlign: "right",
                          display: "inline-flex",
                          alignItems: "center",
                          justifyContent: "flex-end",
                          gap: 4,
                        }}
                      >
                        {onInspectTarget && resolvedSessionOrigIdx !== null && (
                          <button
                            type="button"
                            className="btn btn-sm"
                            title="在右侧同屏检视窗查看该轮完整提示词与工具输出"
                            style={{
                              height: 22,
                              padding: "0 7px",
                              fontSize: 11,
                              gap: 3,
                            }}
                            onClick={() =>
                              onInspectTarget({
                                sessionOrigIdx: resolvedSessionOrigIdx,
                                turnZeroIdx: Math.max(0, c.turn_index - 1),
                              })
                            }
                          >
                            <PanelRightOpen size={11} />
                            <span>同屏</span>
                          </button>
                        )}
                        {onJumpUserTurn && (
                          <button
                            type="button"
                            className="btn btn-sm"
                            style={{
                              height: 22,
                              padding: "0 7px",
                              fontSize: 11,
                              gap: 3,
                            }}
                            onClick={() => onJumpUserTurn(c.turn_index)}
                          >
                            <span>定位</span>
                            <ChevronRight size={11} strokeWidth={1.6} />
                          </button>
                        )}
                      </div>
                    </div>
                  ))}
                </div>
              )}
            </div>
          )}

          {/* 5. Turn-by-Turn Call Waterfall Table (linked to pulse brushing) */}
          <div className="obs-quiet-table-shell obs-quiet-table">
            <div className="obs-quiet-table-head">
              <div
                style={{ display: "inline-flex", alignItems: "center", gap: 8 }}
              >
                <span
                  style={{
                    fontSize: 13.5,
                    fontWeight: 600,
                    color: "var(--fg-white)",
                  }}
                >
                  逐轮调用
                </span>
                <Badge tone="neutral">{turnWaterfallRows.length}</Badge>
              </div>

              <div style={{ display: "flex", alignItems: "center", gap: 12 }}>
                {rep.cost > 0 && (
                  <span
                    className="tcer-num"
                    style={{ fontSize: 11.5, color: "var(--fg-muted)" }}
                    title="主线程逐轮成本与折叠子代理、1h 缓存分档合计对齐会话总计费"
                  >
                    {sessPulseRange
                      ? `区间小计 ${fmtUsd(
                          turnWaterfallRows.reduce((a, r) => a + r.cost, 0),
                        )}`
                      : `会话总计 ${fmtUsd(rep.cost)}`}
                  </span>
                )}
                {turnWaterfallRows.length > 14 && (
                  <button
                    type="button"
                    className="btn-link tcer-num"
                    onClick={() => setShowAllRows((v) => !v)}
                  >
                    {showAllRows
                      ? "收起"
                      : `展开全部 ${turnWaterfallRows.length} 轮`}
                  </button>
                )}
              </div>
            </div>

            <div
              ref={waterfallScrollRef}
              style={{
                overflowX: "auto",
                maxHeight: useWaterfallVirtual ? 540 : undefined,
                overflowY: useWaterfallVirtual ? "auto" : undefined,
              }}
            >
              <table className="data-table linked-telemetry-table">
                <thead>
                  <tr>
                    <th style={{ width: 96 }}>回合</th>
                    <th style={{ width: 146 }}>模型</th>
                    <th title="条长代表该轮上下文总规模；绿=缓存读，橙=缓存写，蓝=非缓存输入，青=输出">
                      上下文增长瀑布
                    </th>
                    <th className="num" style={{ width: 92 }}>
                      代码变更
                    </th>
                    <th className="num" style={{ width: 76 }}>
                      工具
                    </th>
                    <th className="num" style={{ width: 82 }}>
                      耗时
                    </th>
                    <th className="num" style={{ width: 132 }}>
                      单轮成本 / 占比
                    </th>
                  </tr>
                </thead>
                <tbody>
                  {(() => {
                    const wfVItems = useWaterfallVirtual
                      ? waterfallVirtualizer.getVirtualItems()
                      : null;
                    const wfPadTop =
                      wfVItems && wfVItems.length > 0 ? wfVItems[0].start : 0;
                    const wfPadBottom =
                      wfVItems && wfVItems.length > 0
                        ? Math.max(
                            0,
                            waterfallVirtualizer.getTotalSize() -
                              wfVItems[wfVItems.length - 1].end,
                          )
                        : 0;
                    const wfToRender = wfVItems
                      ? wfVItems.map((vi) => displayedWaterfallRows[vi.index])
                      : displayedWaterfallRows;
                    return (
                      <>
                        {wfPadTop > 0 && (
                          <tr aria-hidden="true">
                            <td
                              colSpan={7}
                              style={{
                                height: wfPadTop,
                                padding: 0,
                                border: "none",
                              }}
                            />
                          </tr>
                        )}
                        {wfToRender.map((row) => {
                          if (!row) return null;
                          const t = row.turn;
                          const userTurnZero = apiTurnToUserTurnZero(u, t.turn);
                          const isLinked = linkedTurnIdx === row.idx;
                          const isInspectedTurn = Boolean(
                            inspectedTarget &&
                              (resolvedSessionOrigIdx === null ||
                                inspectedTarget.sessionOrigIdx ===
                                  resolvedSessionOrigIdx) &&
                              inspectedTarget.turnZeroIdx === userTurnZero,
                          );
                          return (
                            <tr
                              key={`${t.turn}-${row.idx}`}
                              className={[
                                isLinked ? "is-linked-hover" : "",
                                isInspectedTurn ? "is-inspected-row" : "",
                              ]
                                .filter(Boolean)
                                .join(" ")}
                              style={{
                                cursor:
                                  onInspectTarget || onJumpTurn
                                    ? "pointer"
                                    : "default",
                              }}
                              title="点击在右侧同屏检视该回合取证细节（J/K 步进，全屏可切对话标签）"
                              onMouseEnter={() => setLinkedTurnIdx(row.idx)}
                              onMouseLeave={() => setLinkedTurnIdx(null)}
                              onClick={() => {
                                if (
                                  onInspectTarget &&
                                  resolvedSessionOrigIdx !== null
                                ) {
                                  onInspectTarget({
                                    sessionOrigIdx: resolvedSessionOrigIdx,
                                    turnZeroIdx: userTurnZero,
                                  });
                                } else {
                                  onJumpTurn?.(t.turn);
                                }
                              }}
                            >
                              <td className="tcer-num">
                                <span style={{ fontWeight: 600 }}>
                                  #{t.turn + 1}
                                </span>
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
                                  <span
                                    className="p90-tail-tag"
                                    style={{
                                      marginLeft: 5,
                                      color: "#67e8f9",
                                      background: "rgba(6,182,212,0.16)",
                                    }}
                                  >
                                    压缩
                                  </span>
                                )}
                                {turnWaterfallRows.length >= 2 && row.isSpike && (
                                  <span
                                    className="p90-tail-tag"
                                    style={{ marginLeft: 5 }}
                                  >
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
                                  {t.model && (
                                    <VendorIcon model={t.model} size={13} />
                                  )}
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
                                  title={`总计 ${row.tot.toLocaleString()}，缓存读 ${compactTelemetryNum(t.cache_read)} / 缓存写 ${compactTelemetryNum(t.cache_write)} / 输入 ${compactTelemetryNum(t.input_tokens)} / 输出 ${compactTelemetryNum(t.output_tokens)}`}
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
                                  <span style={{ color: "var(--fg-muted)" }}>
                                    -
                                  </span>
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
                                  <span style={{ color: "var(--fg-muted)" }}>
                                    -
                                  </span>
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
                                  <span style={{ color: "var(--fg-muted)" }}>
                                    -
                                  </span>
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
                        {wfPadBottom > 0 && (
                          <tr aria-hidden="true">
                            <td
                              colSpan={7}
                              style={{
                                height: wfPadBottom,
                                padding: 0,
                                border: "none",
                              }}
                            />
                          </tr>
                        )}
                      </>
                    );
                  })()}

                  {/* Accounting Reconciliation Row: Folded Subagents / 1h Cache TTL Premium */}
                  {(() => {
                    if (sessPulseRange) return null;
                    const sumTurnCost = turnCosts.reduce((a, b) => a + b, 0);
                    const residual = rep.cost - sumTurnCost;
                    if (residual <= 0.001) return null;
                    const resShare =
                      rep.cost > 1e-9 ? (residual / rep.cost) * 100 : 0;
                    const subBd = activeEnvelope.subagent_breakdown;
                    const hasSub =
                      rep.subagent_count > 0 ||
                      (subBd?.subagent_tokens ?? 0) > 0;
                    const has1h = (u.cache_write_1h_tokens ?? 0) > 0;
                    const label =
                      hasSub && has1h
                        ? `子代理并入 ${rep.subagent_count} 个与 1h 缓存溢价`
                        : hasSub
                          ? `子代理折叠消耗 ${rep.subagent_count} 个`
                          : has1h
                            ? "1h 长期缓存写分档溢价"
                            : "会话级附加计费差额";
                    return (
                      <tr
                        className="waterfall-reconcile-row"
                        title="子代理独立轨迹与 1 小时 TTL 缓存写溢价计入会话真实总成本，在此单列以确保逐轮账本 100% 守恒"
                      >
                        <td
                          className="tcer-num"
                          style={{ color: "var(--accent-orch-bright)" }}
                        >
                          <span
                            style={{
                              display: "inline-flex",
                              alignItems: "center",
                              gap: 4,
                            }}
                          >
                            <GitFork size={12} />
                            <span>并入</span>
                          </span>
                        </td>
                        <td
                          colSpan={2}
                          style={{ color: "var(--fg-secondary)", fontSize: 12 }}
                        >
                          <span>{label}</span>
                          {subBd && subBd.subagent_tokens > 0 && (
                            <span
                              className="tcer-num"
                              style={{
                                marginLeft: 8,
                                fontSize: 11,
                                color: "var(--fg-muted)",
                              }}
                            >
                              {compactTelemetryNum(subBd.subagent_tokens)} tok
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
          </div>
        </div>
      </div>

      {dockedInspectorSlot || null}
    </div>
  );
}

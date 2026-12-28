import React, { useMemo, useRef, useState } from "react";
import {
  AlertCircle,
  GitFork,
  RotateCcw,
  ZoomIn,
  ZoomOut,
} from "lucide-react";
import {
  Badge,
  shortenModelId,
  type SubagentEntryDto,
  type TranscriptStep,
} from "@tcer/ui";
import type { TranscriptBundleDto } from "../ipc";

export type SwimlaneAxisMode = "cost" | "duration";

interface AtomicSpanItem {
  id: string;
  category: "think" | "read" | "edit" | "bash" | "agent" | "other";
  label: string;
  detail: string;
  isError: boolean;
  x0: number;
  x1: number;
}

interface ParentTurnSpan {
  turnIdx: number; // 0-based
  uLabel: string;
  promptPreview: string;
  costUsd: number;
  durationMs: number;
  tokens: number;
  contextTokens: number;
  toolCount: number;
  errorCount: number;
  hasCompaction: boolean;
  x0: number; // normalized [0, 1]
  x1: number; // normalized [0, 1]
  steps: AtomicSpanItem[];
}

interface SubagentSwimlaneTrack {
  sub: SubagentEntryDto;
  trackRow: number; // 0..(maxRows-1)
  parentTurnIdx: number; // 0-based
  anchorX: number; // dispatch point in [0, 1]
  x0: number;
  x1: number;
  logicX0: number;
  logicX1: number;
}

const CAT_COLORS: Record<AtomicSpanItem["category"], string> = {
  think: "#a855f7",
  read: "#3b82f6",
  edit: "#22c55e",
  bash: "#f59e0b",
  agent: "#06b6d4",
  other: "#64748b",
};

const CAT_LABELS: Record<AtomicSpanItem["category"], string> = {
  think: "推理思考",
  read: "读取检索",
  edit: "编辑写入",
  bash: "终端命令",
  agent: "子代理委派",
  other: "其他工具",
};

// Keep all spans, but reuse the same small set of SVG paths as the user
// hovers, scrolls the reader or drags a selection across a dense turn.
const DenseSteps = React.memo(function DenseSteps({
  turn, width, height,
}: { turn: ParentTurnSpan; width: number; height: number }) {
  const paths = new Map<string, string>();
  for (const step of turn.steps) {
    const color = step.isError ? "#ef4444" : CAT_COLORS[step.category];
    const start = (step.x0 - turn.x0) * width;
    const end = (step.x1 - turn.x0) * width;
    paths.set(color, (paths.get(color) ?? "") + `M${start} 0H${end}V${height}H${start}Z`);
  }
  return <g pointerEvents="none">
    {Array.from(paths, ([color, d]) => <path key={color} fill={color} d={d} />)}
  </g>;
});

function stepAt(turn: ParentTurnSpan, x: number): AtomicSpanItem {
  let lo = 0;
  let hi = turn.steps.length - 1;
  while (lo < hi) {
    const mid = Math.floor((lo + hi) / 2);
    if (turn.steps[mid].x1 <= x) lo = mid + 1;
    else hi = mid;
  }
  return turn.steps[lo];
}

function classifyStep(step: TranscriptStep): {
  category: AtomicSpanItem["category"];
  label: string;
  detail: string;
  isError: boolean;
  weight: number;
} {
  if (step.kind === "thinking") {
    return {
      category: "think",
      label: "内部思考",
      detail: (step.summary || step.text || "").slice(0, 80),
      isError: false,
      weight: 1.1,
    };
  }
  if (step.kind === "tool") {
    const c = step.call;
    const raw = (c?.raw_name || c?.title || "").toLowerCase();
    const kind = (c?.kind || "").toLowerCase();
    const isErr = step.status === "error" || step.status === "interrupted";
    const compactPathOrTitle = (rawTitle: string | undefined, fallback: string) => {
      if (!rawTitle) return fallback;
      const t = rawTitle.trim();
      if ((t.includes("/") || t.includes("\\")) && !t.includes(" ")) {
        const parts = t.split(/[\\/]/).filter(Boolean);
        return parts[parts.length - 1] || t;
      }
      return t;
    };
    const fullDetail =
      c?.detail ||
      (c?.title && (c.title.includes("/") || c.title.includes("\\"))
        ? c.title
        : "");
    if (
      kind === "agent" ||
      raw.includes("agent") ||
      raw.includes("subagent") ||
      raw === "task" ||
      raw.includes("delegate")
    ) {
      return {
        category: "agent",
        label: c?.title || c?.raw_name || "委派子代理",
        detail: fullDetail,
        isError: isErr,
        weight: 1.8,
      };
    }
    if (
      kind === "edit" ||
      kind === "write" ||
      Boolean(c?.diff) ||
      raw.includes("edit") ||
      raw.includes("write") ||
      raw.includes("replace") ||
      raw.includes("patch")
    ) {
      return {
        category: "edit",
        label: compactPathOrTitle(c?.title || c?.raw_name, "代码编辑"),
        detail: fullDetail,
        isError: isErr,
        weight: 1.6,
      };
    }
    if (
      kind === "bash" ||
      kind === "command" ||
      raw.includes("bash") ||
      raw.includes("cmd") ||
      raw.includes("command") ||
      raw.includes("shell")
    ) {
      return {
        category: "bash",
        label: c?.title || c?.raw_name || "终端执行",
        detail: fullDetail,
        isError: isErr,
        weight: 1.5,
      };
    }
    if (
      kind === "read" ||
      kind === "search" ||
      raw.includes("read") ||
      raw.includes("view") ||
      raw.includes("grep") ||
      raw.includes("glob") ||
      raw.includes("search") ||
      raw.includes("list")
    ) {
      return {
        category: "read",
        label: compactPathOrTitle(c?.title || c?.raw_name, "读取检索"),
        detail: fullDetail,
        isError: isErr,
        weight: 1.0,
      };
    }
    return {
      category: "other",
      label: compactPathOrTitle(c?.title || c?.raw_name, "工具调用"),
      detail: fullDetail,
      isError: isErr,
      weight: 1.0,
    };
  }
  if (step.kind === "merged") {
    const cnt = step.children?.length ?? 1;
    const anyErr = (step.children ?? []).some((ch) => ch.status === "error");
    const childDetails = (step.children ?? [])
      .map((ch) => ch.call?.detail || ch.call?.title || "")
      .filter(Boolean)
      .slice(0, 3)
      .join(", ");
    return {
      category: "read",
      label: `批量读取 (${cnt})`,
      detail: childDetails,
      isError: anyErr,
      weight: Math.min(2.4, 0.8 + cnt * 0.25),
    };
  }
  return {
    category: "other",
    label: "步骤",
    detail: "",
    isError: false,
    weight: 0.7,
  };
}

function fmtUsd(v: number): string {
  if (v >= 1) return `$${v.toFixed(2)}`;
  if (v >= 0.01) return `$${v.toFixed(2)}`;
  if (v > 0) return `$${v.toFixed(4)}`;
  return "$0.00";
}

function fmtTok(n: number): string {
  if (n >= 1_000_000) return `${(n / 1_000_000).toFixed(2)}M`;
  if (n >= 1_000) return `${(n / 1_000).toFixed(1)}K`;
  return String(Math.round(n));
}

function fmtDur(ms: number): string {
  if (ms <= 0) return "-";
  if (ms < 1000) return `${Math.round(ms)}ms`;
  const s = ms / 1000;
  if (s < 60) return `${s.toFixed(1)}s`;
  return `${(s / 60).toFixed(1)}m`;
}

export function ExecutionSwimlaneChart({
  parentBundle,
  subagents,
  activeSubagentId,
  activeTurnIdx,
  onJumpToParentTurn,
  onSelectSubagent,
}: {
  parentBundle: TranscriptBundleDto;
  subagents: SubagentEntryDto[];
  activeSubagentId: string | null;
  activeTurnIdx: number;
  onJumpToParentTurn: (zeroBasedTurn: number) => void;
  onSelectSubagent: (subId: string | null) => void;
}) {
  const [axisMode, setAxisMode] = useState<SwimlaneAxisMode>("cost");
  const [zoom, setZoom] = useState<number>(1);
  const [brushNorm, setBrushNorm] = useState<[number, number] | null>(null);
  const [dragStartNorm, setDragStartNorm] = useState<number | null>(null);
  const [dragCurNorm, setDragCurNorm] = useState<number | null>(null);
  const [hoveredTip, setHoveredTip] = useState<string | null>(null);

  const svgRef = useRef<SVGSVGElement | null>(null);
  const didDragRef = useRef(false);

  const layout = useMemo(() => {
    const turns = parentBundle.transcript.turns || [];
    const teleMap = new Map<number, Record<string, unknown>>();
    for (const tm of parentBundle.telemetries || []) {
      teleMap.set(tm.turn_index, tm as unknown as Record<string, unknown>);
    }

    const rawWeights = turns.map((t, idx) => {
      const tm = teleMap.get(idx);
      const cost = Number(tm?.cost_usd ?? 0);
      const dur = Number(tm?.duration_ms ?? 0);
      const tok =
        Number(tm?.input_tokens ?? 0) +
        Number(tm?.output_tokens ?? 0) +
        Number(tm?.cache_read_tokens ?? 0) +
        Number(tm?.cache_write_tokens ?? 0);
      if (axisMode === "cost") {
        return Math.max(0.0025, cost > 0 ? cost : tok / 900_000 + 0.003);
      }
      return Math.max(1200, dur > 0 ? dur : Math.max(1500, t.steps.length * 900));
    });

    const totalWeight = rawWeights.reduce((a, b) => a + b, 0) || 1;
    let cursor = 0;
    let maxContext = 1;

    const turnSpans: ParentTurnSpan[] = turns.map((t, idx) => {
      const w = rawWeights[idx] / totalWeight;
      const x0 = cursor;
      const x1 = Math.min(1, cursor + w);
      cursor = x1;

      const tm = teleMap.get(idx);
      const costUsd = Number(tm?.cost_usd ?? 0);
      const durationMs = Number(tm?.duration_ms ?? 0);
      const inTok = Number(tm?.input_tokens ?? 0);
      const crTok = Number(tm?.cache_read_tokens ?? 0);
      const cwTok = Number(tm?.cache_write_tokens ?? 0);
      const outTok = Number(tm?.output_tokens ?? 0);
      const ctxTok = inTok + crTok + cwTok;
      if (ctxTok > maxContext) maxContext = ctxTok;

      const hasCompaction = Number(tm?.compaction_count ?? 0) > 0;

      const rawSteps = (t.steps || []).filter(
        (s) => s.kind === "tool" || s.kind === "thinking" || s.kind === "merged",
      );
      const classified = rawSteps.map((s) => ({
        id: s.id,
        ...classifyStep(s),
      }));
      const stepWeightSum =
        classified.reduce((acc, s) => acc + s.weight, 0) || 1;

      let sc = x0;
      const spanW = x1 - x0;
      const steps: AtomicSpanItem[] =
        classified.length > 0
          ? classified.map((cs) => {
              const sw = (cs.weight / stepWeightSum) * spanW;
              const sx0 = sc;
              const sx1 = Math.min(x1, sc + sw);
              sc = sx1;
              return {
                id: cs.id,
                category: cs.category,
                label: cs.label,
                detail: cs.detail,
                isError: cs.isError,
                x0: sx0,
                x1: sx1,
              };
            })
          : [
              {
                id: `turn-reply-${idx}`,
                category: "think",
                label: "直接回复",
                detail: (t.question?.text || "").slice(0, 60),
                isError: false,
                x0,
                x1,
              },
            ];

      const toolCount = (t.steps || []).filter((s) => s.kind === "tool").length;
      const errorCount = (t.steps || []).filter(
        (s) =>
          s.kind === "tool" &&
          (s.status === "error" || s.status === "interrupted"),
      ).length;

      return {
        turnIdx: idx,
        uLabel: `U${idx + 1}`,
        promptPreview: (t.question?.text || "").replace(/\s+/g, " ").slice(0, 72),
        costUsd,
        durationMs,
        tokens: ctxTok + outTok,
        contextTokens: ctxTok,
        toolCount,
        errorCount,
        hasCompaction,
        x0,
        x1,
        steps,
      };
    });

    // Pack child subagents into non-overlapping horizontal swimlane rows (Perfetto style, max 5 rows cycling cleanly)
    const totalParentCost =
      turnSpans.reduce((acc, ts) => acc + ts.costUsd, 0) || 0.05;
    const totalParentTok =
      turnSpans.reduce((acc, ts) => acc + ts.tokens, 0) || 10_000;
    const totalParentDur = Math.max(
      1,
      turnSpans.reduce((acc, ts) => acc + ts.durationMs, 0),
    );

    const rowEndCursor: number[] = [];
    const subTracks: SubagentSwimlaneTrack[] = subagents.map((sub, sIdx) => {
      // 1. Resolve parent turn index (0-based)
      let pIdx =
        sub.parent_turn_index && sub.parent_turn_index > 0
          ? Math.min(turnSpans.length - 1, sub.parent_turn_index - 1)
          : -1;

      if (pIdx < 0 && turnSpans.length > 0) {
        // Fallback: find turn containing an `agent` step, or distribute proportionally
        const agentTurn = turnSpans.find((ts) =>
          ts.steps.some((st) => st.category === "agent"),
        );
        pIdx = agentTurn
          ? agentTurn.turnIdx
          : Math.min(
              turnSpans.length - 1,
              Math.floor((sIdx / Math.max(1, subagents.length)) * turnSpans.length),
            );
      }
      if (pIdx < 0) pIdx = 0;

      const hostTurn = turnSpans[pIdx];
      const matchedStep = hostTurn
        ? hostTurn.steps.find(
            (st) =>
              (sub.parent_step_id && st.id === sub.parent_step_id) ||
              st.category === "agent",
          )
        : undefined;

      const anchorX = matchedStep
        ? (matchedStep.x0 + matchedStep.x1) / 2
        : hostTurn
          ? hostTurn.x0 + (hostTurn.x1 - hostTurn.x0) * 0.25
          : 0.05;

      const rawFrac =
        axisMode === "cost" && sub.cost_usd > 0
          ? sub.cost_usd / Math.max(totalParentCost, sub.cost_usd * 1.35)
          : axisMode === "duration" && sub.duration_ms && sub.duration_ms > 0
            ? sub.duration_ms / Math.max(totalParentDur, sub.duration_ms * 1.35)
            : sub.total_tokens / Math.max(totalParentTok, sub.total_tokens * 1.35);

      const logicX0 = matchedStep
        ? matchedStep.x0
        : hostTurn
          ? hostTurn.x0
          : Math.max(0, anchorX - 0.01);
      const logicX1 = Math.min(
        1,
        Math.max(
          logicX0 + 0.008,
          matchedStep
            ? matchedStep.x1
            : hostTurn
              ? Math.min(hostTurn.x1, logicX0 + Math.max(0.015, Math.min(0.48, rawFrac)))
              : logicX0 + Math.max(0.015, Math.min(0.48, rawFrac)),
        ),
      );

      const widthNorm = Math.max(0.165, Math.min(0.48, rawFrac));
      const x0 = Math.max(
        0,
        Math.min(1 - widthNorm, matchedStep ? matchedStep.x0 : anchorX - 0.02),
      );
      const x1 = Math.min(1, x0 + widthNorm);

      // Assign lowest non-overlapping swimlane row
      let chosenRow = -1;
      for (let r = 0; r < rowEndCursor.length; r++) {
        if (rowEndCursor[r] + 0.015 <= x0) {
          chosenRow = r;
          rowEndCursor[r] = x1;
          break;
        }
      }
      if (chosenRow < 0) {
        if (rowEndCursor.length < 5) {
          chosenRow = rowEndCursor.length;
          rowEndCursor.push(x1);
        } else {
          // Pick row with earliest end
          let bestR = 0;
          for (let r = 1; r < rowEndCursor.length; r++) {
            if (rowEndCursor[r] < rowEndCursor[bestR]) bestR = r;
          }
          chosenRow = bestR;
          rowEndCursor[bestR] = Math.max(rowEndCursor[bestR], x1);
        }
      }

      return {
        sub,
        trackRow: chosenRow,
        parentTurnIdx: pIdx,
        anchorX,
        x0,
        x1,
        logicX0,
        logicX1,
      };
    });

    const subRowCount =
      subTracks.length === 0
        ? 0
        : subTracks.reduce((max, t) => Math.max(max, t.trackRow), 0) + 1;

    return {
      turnSpans,
      subTracks,
      subRowCount,
      maxContext,
      totalCost: turnSpans.reduce((a, b) => a + b.costUsd, 0),
      totalTokens: turnSpans.reduce((a, b) => a + b.tokens, 0),
    };
  }, [parentBundle, subagents, axisMode]);

  const activeRange: [number, number] | null = useMemo(() => {
    if (dragStartNorm !== null && dragCurNorm !== null) {
      const a = Math.min(dragStartNorm, dragCurNorm);
      const b = Math.max(dragStartNorm, dragCurNorm);
      if (b - a > 0.012) return [a, b];
    }
    return brushNorm;
  }, [dragStartNorm, dragCurNorm, brushNorm]);

  const brushStats = useMemo(() => {
    if (!activeRange) return null;
    const [b0, b1] = activeRange;
    const hitTurns = layout.turnSpans.filter(
      (ts) => ts.x1 > b0 + 0.002 && ts.x0 < b1 - 0.002,
    );
    if (hitTurns.length === 0) return null;
    const hitSubs = layout.subTracks.filter(
      (st) => st.logicX1 > b0 + 0.002 && st.logicX0 < b1 - 0.002,
    );
    const cost = hitTurns.reduce((a, t) => a + t.costUsd, 0);
    const tokens = hitTurns.reduce((a, t) => a + t.tokens, 0);
    const tools = hitTurns.reduce((a, t) => a + t.toolCount, 0);
    const errors = hitTurns.reduce((a, t) => a + t.errorCount, 0);
    const dur = hitTurns.reduce((a, t) => a + t.durationMs, 0);
    const costPct =
      layout.totalCost > 0 ? (cost / layout.totalCost) * 100 : 0;
    return {
      firstTurn: hitTurns[0].turnIdx,
      lastTurn: hitTurns[hitTurns.length - 1].turnIdx,
      turnCount: hitTurns.length,
      subCount: hitSubs.length,
      cost,
      costPct,
      tokens,
      tools,
      errors,
      dur,
    };
  }, [activeRange, layout]);

  if (layout.turnSpans.length === 0) return null;

  const LABEL_W = 122;
  const BASE_TRACK_W = 860;
  const TRACK_W = Math.round(BASE_TRACK_W * zoom);
  const SVG_W = LABEL_W + TRACK_W + 16;

  const RULER_H = 22;
  const TRUNK_Y = RULER_H + 4;
  const TRUNK_H = 26;
  const SUB_START_Y = TRUNK_Y + TRUNK_H + (layout.subRowCount > 0 ? 10 : 4);
  const SUB_ROW_H = 24;
  const SUB_GAP = 5;
  const CTX_Y =
    SUB_START_Y +
    (layout.subRowCount > 0
      ? layout.subRowCount * (SUB_ROW_H + SUB_GAP) + 4
      : 2);
  const CTX_H = 18;
  const SVG_H = CTX_Y + CTX_H + 6;

  const toX = (norm: number) => LABEL_W + norm * TRACK_W;

  const clientXToNorm = (clientX: number): number => {
    const svg = svgRef.current;
    if (!svg) return 0;
    const matrix = svg.getScreenCTM();
    if (!matrix || matrix.a === 0) return 0;
    const svgX = (clientX - matrix.e) / matrix.a;
    return Math.max(0, Math.min(1, (svgX - LABEL_W) / TRACK_W));
  };

  return (
    <div className="swimlane-panel" data-testid="execution-swimlane-panel">
      {/* Top Controls & Legend */}
      <div className="swimlane-toolbar">
        <div style={{ display: "flex", alignItems: "center", gap: 10, flexWrap: "wrap" }}>
          <span
            style={{
              fontSize: 11.5,
              fontWeight: 650,
              color: "var(--fg-primary)",
              display: "inline-flex",
              alignItems: "center",
              gap: 6,
            }}
          >
            <GitFork size={13} style={{ color: "#38bdf8" }} />
            <span>多轨泳道执行火焰图</span>
            <Badge tone="neutral">
              {layout.turnSpans.length} 轮
              {subagents.length > 0 ? ` / ${subagents.length} 子代理` : ""}
            </Badge>
          </span>

          <div className="pill-strip">
            <button
              type="button"
              className={`pill-btn ${axisMode === "cost" ? "active" : ""}`}
              onClick={() => setAxisMode("cost")}
              title="按每轮真实成本与 Token 权重分配水平宽度"
            >
              成本权重
            </button>
            <button
              type="button"
              className={`pill-btn ${axisMode === "duration" ? "active" : ""}`}
              onClick={() => setAxisMode("duration")}
              title="按每轮执行耗时分配水平宽度"
            >
              时序耗时
            </button>
          </div>

          <div className="swimlane-legend">
            {(
              ["read", "edit", "bash", "agent", "think"] as AtomicSpanItem["category"][]
            ).map((cat) => (
              <span key={cat} className="swimlane-legend-item">
                <span
                  className="swimlane-swatch"
                  style={{ background: CAT_COLORS[cat] }}
                />
                <span>{CAT_LABELS[cat]}</span>
              </span>
            ))}
          </div>
        </div>

        <div style={{ display: "flex", alignItems: "center", gap: 5, flexShrink: 0 }}>
          <button
            type="button"
            className="wb-pane-icon-btn"
            title="缩小时间轴"
            disabled={zoom <= 1}
            onClick={() => setZoom((z) => Math.max(1, Number((z / 1.4).toFixed(2))))}
          >
            <ZoomOut size={12} />
          </button>
          <span
            className="tcer-mono tcer-num"
            style={{ fontSize: 11, color: "var(--fg-muted)", minWidth: 34, textAlign: "center" }}
          >
            {zoom.toFixed(1)}×
          </span>
          <button
            type="button"
            className="wb-pane-icon-btn"
            title="放大时间轴（或按住 Ctrl 滚动滚轮）"
            disabled={zoom >= 5}
            onClick={() => setZoom((z) => Math.min(5, Number((z * 1.4).toFixed(2))))}
          >
            <ZoomIn size={12} />
          </button>
          {(zoom > 1 || brushNorm) && (
            <button
              type="button"
              className="wb-pane-icon-btn"
              title="重置缩放与框选"
              onClick={() => {
                setZoom(1);
                setBrushNorm(null);
              }}
            >
              <RotateCcw size={12} />
            </button>
          )}
        </div>
      </div>

      {/* Horizontal Scrollable Multi-Track Flamechart SVG */}
      <div
        className="swimlane-scroll-viewport"
        onWheel={(e) => {
          if (e.ctrlKey || e.metaKey) {
            e.preventDefault();
            const factor = e.deltaY < 0 ? 1.22 : 1 / 1.22;
            setZoom((z) =>
              Math.max(1, Math.min(5, Number((z * factor).toFixed(2)))),
            );
          }
        }}
      >
        <svg
          ref={svgRef}
          width={SVG_W}
          height={SVG_H}
          viewBox={`0 0 ${SVG_W} ${SVG_H}`}
          style={{ display: "block", minWidth: "100%" }}
          onMouseDown={(e) => {
            if (e.button !== 0) return;
            const n = clientXToNorm(e.clientX);
            didDragRef.current = false;
            setDragStartNorm(n);
            setDragCurNorm(n);
          }}
          onMouseMove={(e) => {
            if (dragStartNorm === null) return;
            const n = clientXToNorm(e.clientX);
            if (Math.abs(n - dragStartNorm) > 0.012) {
              didDragRef.current = true;
            }
            setDragCurNorm(n);
          }}
          onMouseUp={() => {
            if (dragStartNorm !== null && dragCurNorm !== null) {
              const a = Math.min(dragStartNorm, dragCurNorm);
              const b = Math.max(dragStartNorm, dragCurNorm);
              if (b - a > 0.012) {
                setBrushNorm([a, b]);
              }
            }
            setDragStartNorm(null);
            setDragCurNorm(null);
          }}
          onMouseLeave={() => {
            setHoveredTip(null);
            if (dragStartNorm !== null && dragCurNorm !== null) {
              const a = Math.min(dragStartNorm, dragCurNorm);
              const b = Math.max(dragStartNorm, dragCurNorm);
              if (b - a > 0.012) {
                setBrushNorm([a, b]);
              }
            }
            setDragStartNorm(null);
            setDragCurNorm(null);
          }}
        >
          {/* Sticky Left Track Labels Column Background */}
          <rect
            x={0}
            y={0}
            width={LABEL_W - 4}
            height={SVG_H}
            fill="rgba(12, 16, 24, 0.92)"
          />
          <line
            x1={LABEL_W - 4}
            y1={0}
            x2={LABEL_W - 4}
            y2={SVG_H}
            stroke="rgba(255,255,255,0.08)"
          />

          {/* Top Turn Boundary Ruler (`U1..Un`) */}
          <text
            x={10}
            y={15}
            fill="var(--fg-muted)"
            fontSize={10}
            fontFamily="var(--font-sans)"
          >
            拖拽框选区间
          </text>
          {layout.turnSpans.map((ts) => {
            const x = toX(ts.x0);
            const w = Math.max(1, (ts.x1 - ts.x0) * TRACK_W);
            const isCur = activeSubagentId === null && activeTurnIdx === ts.turnIdx;
            return (
              <g key={`ruler-${ts.turnIdx}`}>
                <line
                  x1={x}
                  y1={4}
                  x2={x}
                  y2={SVG_H - 4}
                  stroke={
                    isCur
                      ? "rgba(96, 165, 250, 0.35)"
                      : "rgba(255, 255, 255, 0.05)"
                  }
                  strokeDasharray={isCur ? undefined : "2 3"}
                />
                {w >= 24 && (
                  <text
                    x={x + 4}
                    y={15}
                    fill={isCur ? "#93c5fd" : "var(--fg-muted)"}
                    fontSize={10}
                    fontWeight={isCur ? 700 : 500}
                    fontFamily="var(--font-mono)"
                  >
                    {ts.uLabel}
                  </text>
                )}
              </g>
            );
          })}

          {/* Track 0: Parent Session Trunk */}
          <g
            style={{ cursor: "pointer" }}
            onClick={() => {
              if (!didDragRef.current) onSelectSubagent(null);
            }}
          >
            <text
              x={10}
              y={TRUNK_Y + 17}
              fill={activeSubagentId === null ? "#f8fafc" : "var(--fg-secondary)"}
              fontSize={11}
              fontWeight={activeSubagentId === null ? 650 : 500}
              fontFamily="var(--font-sans)"
            >
              父会话主干
            </text>
          </g>
          <rect
            x={LABEL_W}
            y={TRUNK_Y}
            width={TRACK_W}
            height={TRUNK_H}
            rx={4}
            fill="rgba(255,255,255,0.025)"
          />

          {layout.turnSpans.map((ts) => {
            const isSelectedTurn =
              activeSubagentId === null && activeTurnIdx === ts.turnIdx;
            const turnWidth = (ts.x1 - ts.x0) * TRACK_W;
            if (ts.steps.length > 16 && turnWidth < ts.steps.length * 12) {
              return (
                <g key={ts.turnIdx} transform={`translate(${toX(ts.x0)} ${TRUNK_Y + 2})`}
                  opacity={isSelectedTurn ? 0.92 : 0.75}>
                  <DenseSteps turn={ts} width={TRACK_W} height={TRUNK_H - 4} />
                  <rect width={turnWidth} height={TRUNK_H - 4}
                    fill="transparent" stroke={isSelectedTurn ? "#f8fafc" : "none"}
                    style={{ cursor: "pointer" }}
                    onMouseMove={(e) => {
                      const step = stepAt(ts, clientXToNorm(e.clientX));
                      setHoveredTip(`${ts.uLabel} ${step.label}${step.detail && step.detail !== step.label ? ` (${step.detail})` : ""} — 本轮 ${fmtUsd(ts.costUsd)} / ${fmtTok(ts.tokens)} tok`);
                    }}
                    onClick={(e) => {
                      e.stopPropagation();
                      if (didDragRef.current) return;
                      onSelectSubagent(null);
                      onJumpToParentTurn(ts.turnIdx);
                    }}
                  />
                </g>
              );
            }
            return (
              <g key={`trunk-turn-${ts.turnIdx}`}>
                {ts.steps.map((st, sIdx) => {
                  const sx = toX(st.x0) + 0.6;
                  const sw = Math.max(2.2, (st.x1 - st.x0) * TRACK_W - 1.2);
                  const baseColor = st.isError ? "#ef4444" : CAT_COLORS[st.category];
                  const clipId = `sw-clip-tr-${ts.turnIdx}-${sIdx}`;
                  return (
                    <g
                      key={st.id}
                      style={{ cursor: "pointer" }}
                      onMouseEnter={() =>
                        setHoveredTip(
                          `${ts.uLabel} ${st.label}${st.detail && st.detail !== st.label ? ` (${st.detail})` : ""} — 本轮 ${fmtUsd(ts.costUsd)} / ${fmtTok(ts.tokens)} tok`,
                        )
                      }
                      onClick={(e) => {
                        e.stopPropagation();
                        if (didDragRef.current) return;
                        onSelectSubagent(null);
                        onJumpToParentTurn(ts.turnIdx);
                      }}
                    >
                      {sw >= 42 && (
                        <clipPath id={clipId}>
                          <rect
                            x={sx + 3}
                            y={TRUNK_Y + 2}
                            width={Math.max(0, sw - 7)}
                            height={TRUNK_H - 4}
                          />
                        </clipPath>
                      )}
                      <rect
                        x={sx}
                        y={TRUNK_Y + 2}
                        width={sw}
                        height={TRUNK_H - 4}
                        rx={3}
                        fill={baseColor}
                        fillOpacity={isSelectedTurn ? 0.92 : 0.75}
                        stroke={
                          st.isError
                            ? "#fecaca"
                            : isSelectedTurn
                              ? "#f8fafc"
                              : "rgba(0,0,0,0.35)"
                        }
                        strokeWidth={isSelectedTurn || st.isError ? 1.2 : 0.6}
                      />
                      {sw >= 42 && (
                        <text
                          clipPath={`url(#${clipId})`}
                          x={sx + 5}
                          y={TRUNK_Y + 16}
                          fill="#071019"
                          fontSize={10}
                          fontWeight={650}
                          fontFamily="var(--font-sans)"
                          style={{ pointerEvents: "none" }}
                        >
                          {st.label}
                        </text>
                      )}
                    </g>
                  );
                })}
              </g>
            );
          })}

          {/* Cubic Bezier Dispatch Curves from Parent Agent Step -> Child Subagent Swimlanes */}
          {layout.subTracks.map((tr) => {
            const startX = toX(tr.anchorX);
            const startY = TRUNK_Y + TRUNK_H - 1;
            const targetX = toX(tr.x0) + 4;
            const targetY =
              SUB_START_Y + tr.trackRow * (SUB_ROW_H + SUB_GAP) + SUB_ROW_H / 2;
            const midY = (startY + targetY) / 2;
            const isSel = activeSubagentId === tr.sub.id;
            return (
              <path
                key={`curve-${tr.sub.id}`}
                d={`M ${startX} ${startY} C ${startX} ${midY}, ${targetX} ${midY}, ${targetX} ${targetY}`}
                fill="none"
                stroke={
                  tr.sub.is_killed
                    ? "rgba(248, 113, 113, 0.55)"
                    : isSel
                      ? "rgba(56, 189, 248, 0.9)"
                      : "rgba(56, 189, 248, 0.36)"
                }
                strokeWidth={isSel ? 1.7 : 1.15}
                strokeDasharray={tr.sub.is_killed ? "3 2" : undefined}
              />
            );
          })}

          {/* Tracks 1..N: Folded Child Subagent Swimlanes */}
          {Array.from({ length: layout.subRowCount }).map((_, rIdx) => {
            const ry = SUB_START_Y + rIdx * (SUB_ROW_H + SUB_GAP);
            return (
              <g key={`sub-row-bg-${rIdx}`}>
                <text
                  x={10}
                  y={ry + 15}
                  fill="var(--fg-muted)"
                  fontSize={10.5}
                  fontFamily="var(--font-sans)"
                >
                  子代理泳道 #{rIdx + 1}
                </text>
                <rect
                  x={LABEL_W}
                  y={ry}
                  width={TRACK_W}
                  height={SUB_ROW_H}
                  rx={4}
                  fill="rgba(255,255,255,0.018)"
                />
              </g>
            );
          })}

          {layout.subTracks.map((tr, idx) => {
            const ry = SUB_START_Y + tr.trackRow * (SUB_ROW_H + SUB_GAP);
            const bx = toX(tr.x0);
            const bw = Math.max(36, (tr.x1 - tr.x0) * TRACK_W);
            const isSel = activeSubagentId === tr.sub.id;
            const roleOrLabel =
              tr.sub.agent_type ||
              (tr.sub.model ? shortenModelId(tr.sub.model) : tr.sub.label);
            const barTitle =
              bw >= 88
                ? `#${idx + 1} ${roleOrLabel} ${fmtUsd(tr.sub.cost_usd)}`
                : `#${idx + 1} ${roleOrLabel}`;
            const subClipId = `sw-clip-sub-${idx}`;

            return (
              <g
                key={`sub-bar-${tr.sub.id}`}
                data-testid={`swimlane-subagent-${idx}`}
                style={{ cursor: "pointer" }}
                onMouseEnter={() =>
                  setHoveredTip(
                    `子代理 #${idx + 1} ${tr.sub.label} (${tr.sub.agent_type || "通用"}) — 由 U${tr.parentTurnIdx + 1} 委派 / ${fmtUsd(tr.sub.cost_usd)} / ${fmtTok(tr.sub.total_tokens)} tok${tr.sub.is_killed ? " [已终止]" : ""}`,
                  )
                }
                onClick={(e) => {
                  e.stopPropagation();
                  if (didDragRef.current) return;
                  onSelectSubagent(isSel ? null : tr.sub.id);
                }}
              >
                <clipPath id={subClipId}>
                  <rect
                    x={bx + 3}
                    y={ry + 2}
                    width={Math.max(0, bw - 7)}
                    height={SUB_ROW_H - 4}
                  />
                </clipPath>
                <rect
                  x={bx}
                  y={ry + 2}
                  width={bw}
                  height={SUB_ROW_H - 4}
                  rx={4}
                  fill={
                    tr.sub.is_killed
                      ? "rgba(239, 68, 68, 0.22)"
                      : isSel
                        ? "rgba(14, 165, 233, 0.42)"
                        : "rgba(6, 182, 212, 0.24)"
                  }
                  stroke={
                    tr.sub.is_killed
                      ? "#f87171"
                      : isSel
                        ? "#7dd3fc"
                        : "rgba(56, 189, 248, 0.52)"
                  }
                  strokeWidth={isSel ? 1.5 : 1}
                  strokeDasharray={tr.sub.is_killed ? "4 2" : undefined}
                />
                {bw >= 38 && (
                  <text
                    clipPath={`url(#${subClipId})`}
                    x={bx + 6}
                    y={ry + 15}
                    fill={tr.sub.is_killed ? "#fecaca" : "#e0f2fe"}
                    fontSize={10.5}
                    fontWeight={600}
                    fontFamily="var(--font-sans)"
                    style={{ pointerEvents: "none" }}
                  >
                    {barTitle}
                  </text>
                )}
              </g>
            );
          })}

          {/* Bottom Strip: Context Watermark & Compaction Markers */}
          <text
            x={10}
            y={CTX_Y + 13}
            fill="var(--fg-muted)"
            fontSize={10}
            fontFamily="var(--font-sans)"
          >
            上下文水位
          </text>
          {layout.turnSpans.map((ts) => {
            const x = toX(ts.x0) + 0.5;
            const w = Math.max(1.5, (ts.x1 - ts.x0) * TRACK_W - 1);
            const ratio = Math.min(1, ts.contextTokens / layout.maxContext);
            const barH = Math.max(2, Math.round(ratio * (CTX_H - 4)));
            return (
              <g key={`ctx-${ts.turnIdx}`}>
                <rect
                  x={x}
                  y={CTX_Y + CTX_H - 2 - barH}
                  width={w}
                  height={barH}
                  rx={1.5}
                  fill={
                    ts.hasCompaction
                      ? "#22d3ee"
                      : ratio > 0.82
                        ? "rgba(245, 158, 11, 0.65)"
                        : "rgba(96, 165, 250, 0.38)"
                  }
                />
                {ts.hasCompaction && (
                  <circle
                    cx={x + w / 2}
                    cy={CTX_Y + 5}
                    r={3}
                    fill="#22d3ee"
                  />
                )}
              </g>
            );
          })}

          {/* Drag-Brush Selection Overlay */}
          {activeRange && (
            <g style={{ pointerEvents: "none" }}>
              <rect
                x={toX(activeRange[0])}
                y={RULER_H}
                width={Math.max(2, (activeRange[1] - activeRange[0]) * TRACK_W)}
                height={SVG_H - RULER_H - 2}
                fill="rgba(56, 189, 248, 0.14)"
                stroke="#38bdf8"
                strokeWidth={1.2}
              />
            </g>
          )}
        </svg>
      </div>

      {/* Fixed-Height Zero-Jitter Hover Readout Bar */}
      <div
        className="tcer-num"
        style={{
          height: 23,
          padding: "0 10px",
          display: "flex",
          alignItems: "center",
          fontSize: 11,
          color: hoveredTip ? "var(--fg-secondary)" : "var(--fg-muted)",
          borderTop: "1px solid rgba(255, 255, 255, 0.045)",
          whiteSpace: "nowrap",
          overflow: "hidden",
          textOverflow: "ellipsis",
        }}
      >
        {hoveredTip ||
          "悬停色块查看步骤与子代理详情，横向拖拽框选回合区间成本，点击色块直达对话或拆箱子代理"}
      </div>

      {/* Inline Brushed Interval Telemetry Summary */}
      {brushStats && (
        <div className="swimlane-brush-strip tcer-num" data-testid="swimlane-brush-summary">
          <div style={{ display: "flex", alignItems: "center", gap: 12, flexWrap: "wrap" }}>
            <Badge tone="native">
              框选区间 U{brushStats.firstTurn + 1} ~ U{brushStats.lastTurn + 1} (
              {brushStats.turnCount} 轮)
            </Badge>
            <span>
              区间成本{" "}
              <strong style={{ color: "var(--metric-cost)" }}>
                {fmtUsd(brushStats.cost)}
              </strong>{" "}
              ({brushStats.costPct.toFixed(1)}%)
            </span>
            <span>
              累计 Token <strong>{fmtTok(brushStats.tokens)}</strong>
            </span>
            <span>
              工具调用 <strong>{brushStats.tools}</strong> 次
            </span>
            {brushStats.dur > 0 && (
              <span>
                累计耗时 <strong>{fmtDur(brushStats.dur)}</strong>
              </span>
            )}
            {brushStats.subCount > 0 && (
              <span style={{ color: "#7dd3fc" }}>
                涉及子代理 <strong>{brushStats.subCount}</strong> 个
              </span>
            )}
            {brushStats.errors > 0 && (
              <span
                style={{
                  color: "#fca5a5",
                  display: "inline-flex",
                  alignItems: "center",
                  gap: 3,
                }}
              >
                <AlertCircle size={12} />
                报错 {brushStats.errors} 次
              </span>
            )}
          </div>

          <div style={{ display: "flex", alignItems: "center", gap: 6 }}>
            <button
              type="button"
              className="btn btn-xs btn-subtle-accent"
              onClick={() => {
                onSelectSubagent(null);
                onJumpToParentTurn(brushStats.firstTurn);
              }}
            >
              定位起点 U{brushStats.firstTurn + 1}
            </button>
            <button
              type="button"
              className="btn btn-xs"
              onClick={() => setBrushNorm(null)}
            >
              清除框选
            </button>
          </div>
        </div>
      )}
    </div>
  );
}

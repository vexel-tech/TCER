import React, { useEffect, useLayoutEffect, useMemo, useRef, useState } from "react";
import type { ReportEnvelopeDto, TurnStat } from "./types";
import { meteredText, netLinesText } from "./summaryValues";

function ClampedChartHud({
  containerRef,
  anchorXRatio,
  anchorYRatio = 0.16,
  children,
}: {
  containerRef: React.RefObject<HTMLDivElement | null>;
  anchorXRatio: number;
  anchorYRatio?: number;
  children: React.ReactNode;
}) {
  const hudRef = useRef<HTMLDivElement | null>(null);
  const [pos, setPos] = useState<{ x: number; y: number } | null>(null);

  useLayoutEffect(() => {
    const container = containerRef.current;
    const hud = hudRef.current;
    if (!container || !hud) return;
    const cw = container.clientWidth;
    const ch = container.clientHeight;
    const hw = hud.offsetWidth;
    const hh = hud.offsetHeight;
    if (cw <= 0 || ch <= 0) return;

    const pad = 8;
    const gap = 12;
    const ax = Math.max(0, Math.min(1, anchorXRatio)) * cw;
    const ay = Math.max(0, Math.min(1, anchorYRatio)) * ch;

    let x = ax + gap;
    if (x + hw > cw - pad) {
      x = ax - gap - hw;
    }
    x = Math.max(pad, Math.min(Math.max(pad, cw - hw - pad), x));

    let y = ay - 10;
    if (y + hh > ch - pad) {
      y = ay - hh - gap;
    }
    y = Math.max(pad, Math.min(Math.max(pad, ch - hh - pad), y));

    setPos((prev) =>
      prev && Math.abs(prev.x - x) < 0.5 && Math.abs(prev.y - y) < 0.5
        ? prev
        : { x, y },
    );
  }, [containerRef, anchorXRatio, anchorYRatio, children]);

  return (
    <div
      ref={hudRef}
      className="chart-floating-hud tcer-num"
      style={
        pos
          ? {
              left: `${pos.x}px`,
              top: `${pos.y}px`,
              right: "auto",
              bottom: "auto",
            }
          : {
              left: anchorXRatio > 0.55 ? undefined : `${Math.max(8, anchorXRatio * 100 + 2)}%`,
              right: anchorXRatio > 0.55 ? `${Math.max(8, (1 - anchorXRatio) * 100 + 2)}%` : undefined,
              visibility: "hidden",
            }
      }
    >
      {children}
    </div>
  );
}

// Spreading a long session into Math.min/max exceeds the engine's argument limit.
const minimum = (values: number[], initial = Infinity) =>
  values.reduce((lo, value) => Math.min(lo, value), initial);
const maximum = (values: number[], floor = -Infinity) =>
  values.reduce((hi, value) => Math.max(hi, value), floor);

function columnIndex(e: React.MouseEvent<SVGElement>, count: number): number {
  const rect = e.currentTarget.getBoundingClientRect();
  const x = (e.clientX - rect.left) / Math.max(1, rect.width);
  return Math.max(0, Math.min(count - 1, Math.floor(x * count)));
}

export function compactTelemetryNum(v: number): string {
  if (!Number.isFinite(v)) return "-";
  const abs = Math.abs(v);
  if (abs >= 1_000_000) return `${(v / 1_000_000).toFixed(2)}M`;
  if (abs >= 1_000) return `${(v / 1_000).toFixed(1)}K`;
  if (Number.isInteger(v)) return String(v);
  return abs < 1 ? v.toFixed(2) : v.toFixed(1);
}

function stripMiddleDots(s: string): string {
  return s.replace(/\s*\u00b7\s*/g, " / ").trim();
}

/**
 * Estimates visual pixel width of a string rendered in 10px Google Sans / Noto Sans SC inside SVG viewBox coordinates.
 */
function estimateSvgTextWidth(text: string, fontSize = 10): number {
  let width = 0;
  for (const ch of text) {
    const code = ch.codePointAt(0) ?? 0;
    if (code > 0x2e7f) {
      width += fontSize * 1.04;
    } else if (/[A-Z@%MW]/.test(ch)) {
      width += fontSize * 0.68;
    } else if (/[0-9#$-]/.test(ch)) {
      width += fontSize * 0.58;
    } else {
      width += fontSize * 0.54;
    }
  }
  return width;
}

/**
 * Truncates axis labels by visual column budget (CJK = 2 cols, ASCII = 1 col) so long Chinese titles stay compact.
 */
function shortAxisLabel(
  raw: string,
  fallbackIdx: number,
  maxCols = 13,
): string {
  const s = stripMiddleDots(raw || "");
  if (!s) return `#${fallbackIdx + 1}`;
  if (/^\d{4}-\d{2}-\d{2}$/.test(s)) return s.slice(5);
  if (/^\d{4}-\d{2}-\d{2}[T\s]\d{2}:\d{2}/.test(s)) {
    return maxCols >= 11 ? s.slice(5, 16).replace("T", " ") : s.slice(5, 10);
  }
  let cols = 0;
  let out = "";
  const chars = Array.from(s);
  for (let i = 0; i < chars.length; i++) {
    const ch = chars[i];
    const w = (ch.codePointAt(0) ?? 0) > 0x2e7f ? 2 : 1;
    if (cols + w > maxCols) {
      return `${out.trimEnd()}…`;
    }
    out += ch;
    cols += w;
  }
  return out;
}

function computeQuantile(sorted: number[], q: number): number {
  if (sorted.length === 0) return 0;
  if (sorted.length === 1) return sorted[0];
  const pos = (sorted.length - 1) * q;
  const base = Math.floor(pos);
  const rest = pos - base;
  const next = sorted[Math.min(sorted.length - 1, base + 1)];
  return sorted[base] + rest * (next - sorted[base]);
}

function computePercentileOverlay(values: number[]): PercentileOverlay | null {
  const sorted = values.filter((v) => Number.isFinite(v)).sort((a, b) => a - b);
  if (sorted.length < 2) return null;
  return {
    p25: computeQuantile(sorted, 0.25),
    p50: computeQuantile(sorted, 0.5),
    p75: computeQuantile(sorted, 0.75),
    p90: computeQuantile(sorted, 0.9),
  };
}

/**
 * Inline 2D Mini Sparkline (Polyline + Subtle Area Gradient) for Hero KPI Tiles.
 */
export function MiniSparkline({
  values,
  color = "#3b82f6",
  width = 68,
  height = 22,
}: {
  values: number[];
  color?: string;
  width?: number;
  height?: number;
}) {
  const clean = useMemo(
    () => values.filter((v) => Number.isFinite(v)),
    [values],
  );
  const gradId = useMemo(
    () =>
      `spk-${color.replace(/[^a-z0-9]/gi, "")}-${Math.random().toString(36).slice(2, 7)}`,
    [color],
  );

  if (clean.length < 4) return null;

  const minV = minimum(clean);
  const maxV = maximum(clean);
  const span = Math.max(1e-9, maxV - minV);
  const padX = 2;
  const padY = 3;
  const plotW = width - padX * 2;
  const plotH = height - padY * 2;

  const coords = clean.map((v, i) => {
    const x = padX + (i / (clean.length - 1)) * plotW;
    const norm = maxV === minV ? 0.5 : (v - minV) / span;
    const y = padY + plotH * (1 - norm);
    return { x, y };
  });

  const linePath = coords
    .map(
      (pt, i) => `${i === 0 ? "M" : "L"}${pt.x.toFixed(1)},${pt.y.toFixed(1)}`,
    )
    .join(" ");
  const areaPath = `${linePath} L${coords[coords.length - 1].x.toFixed(1)},${height - 1} L${coords[0].x.toFixed(1)},${height - 1} Z`;
  const last = coords[coords.length - 1];

  return (
    <svg
      width={width}
      height={height}
      viewBox={`0 0 ${width} ${height}`}
      style={{ display: "block", flexShrink: 0, overflow: "visible" }}
      aria-hidden="true"
    >
      <defs>
        <linearGradient id={gradId} x1="0" y1="0" x2="0" y2="1">
          <stop offset="0%" stopColor={color} stopOpacity={0.32} />
          <stop offset="100%" stopColor={color} stopOpacity={0.0} />
        </linearGradient>
      </defs>
      <path d={areaPath} fill={`url(#${gradId})`} />
      <path
        d={linePath}
        fill="none"
        stroke={color}
        strokeWidth={1.6}
        strokeLinecap="round"
        strokeLinejoin="round"
        vectorEffect="non-scaling-stroke"
      />
      <circle cx={last.x} cy={last.y} r={2.2} fill={color} />
    </svg>
  );
}

export interface PulseBucketItem {
  label: string;
  value: number;
  count: number;
  hasAnomaly?: boolean;
  detail?: string;
}

// One SVG path per color instead of a pair of DOM nodes per bucket.
const DensePulseBars = React.memo(function DensePulseBars({
  buckets, maxV, mode,
}: { buckets: PulseBucketItem[]; maxV: number; mode: string }) {
  const paths = ["", "", ""];
  buckets.forEach((bucket, i) => {
    const v = Math.max(0, bucket.value);
    if (v === 0 && !bucket.count) return;
    const y = v > 0 ? 100 - Math.max(12, Math.sqrt(v / maxV) * 100) : 92;
    paths[v === 0 ? 2 : bucket.hasAnomaly ? 1 : 0] += `M${i + 0.5} 100V${y.toFixed(2)}`;
  });
  const color = mode === "cost" ? "#f59e0b" : mode === "dur" ? "#38bdf8" : "#3b82f6";
  return <g fill="none" strokeWidth={0.92}>
    <path d={paths[0]} stroke={color} />
    <path d={paths[1]} stroke="#ef4444" />
    <path d={paths[2]} stroke="#64748b" />
  </g>;
});

/**
 * Langfuse v4-inspired `Pulse` Outlier Strip:
 * - Uses square-root height scaling (sqrt(v / maxV)) so baseline load remains legible while spikes stand out
 * - Renders a faint baseline tick when events exist with 0 metric value
 * - Supports single-bar click OR drag-brush range selection to narrow the table & explorer below
 */
export function PulseOutlierStrip({
  buckets,
  modeLabel,
  modes,
  activeMode,
  onModeChange,
  selectedRange,
  onSelectRange,
  highlightedIndex,
  onHoverIndex,
  formatValue = compactTelemetryNum,
}: {
  buckets: PulseBucketItem[];
  modeLabel?: string;
  modes: { id: string; label: string }[];
  activeMode: string;
  onModeChange: (id: string) => void;
  selectedRange: [number, number] | null;
  onSelectRange: (range: [number, number] | null) => void;
  highlightedIndex?: number | null;
  onHoverIndex?: (idx: number | null) => void;
  formatValue?: (v: number) => string;
}) {
  const [dragStart, setDragStart] = useState<number | null>(null);
  const [dragCur, setDragCur] = useState<number | null>(null);
  const [localHover, setLocalHover] = useState<number | null>(null);

  const maxV = useMemo(() => buckets?.reduce((max, b) => Math.max(max, b.value), 1e-9), [buckets]);
  if (!buckets || buckets.length < 2) return null;
  const activeRange: [number, number] | null =
    dragStart !== null && dragCur !== null
      ? [Math.min(dragStart, dragCur), Math.max(dragStart, dragCur)]
      : selectedRange;

  const effHover = localHover ?? highlightedIndex ?? null;
  const hovItem = effHover !== null ? buckets[effHover] : null;

  const finishDrag = () => {
    if (dragStart !== null && dragCur !== null) {
      const lo = Math.min(dragStart, dragCur);
      const hi = Math.max(dragStart, dragCur);
      if (
        selectedRange &&
        selectedRange[0] === lo &&
        selectedRange[1] === hi
      ) {
        onSelectRange(null);
      } else {
        onSelectRange([lo, hi]);
      }
    }
    setDragStart(null);
    setDragCur(null);
  };

  return (
    <div
      className="pulse-strip-card"
      onMouseUp={finishDrag}
      onMouseLeave={() => {
        if (dragStart !== null) finishDrag();
        setLocalHover(null);
        onHoverIndex?.(null);
      }}
    >
      <div className="pulse-strip-left">
        <span
          className="pulse-strip-tag"
          title="平方根缩放脉冲条：基线流量清晰可见，高成本或异常峰值一目了然；点击或拖拽柱体可框选局部区间"
        >
          脉冲
        </span>
        <div className="pill-strip">
          {modes.map((m) => (
            <button
              key={m.id}
              type="button"
              className={`pill-btn ${activeMode === m.id ? "active" : ""}`}
              onClick={() => onModeChange(m.id)}
            >
              {m.label}
            </button>
          ))}
        </div>
      </div>

      <div
        className="pulse-bars-track"
        role="region"
        aria-label={modeLabel || "异常脉冲条"}
      >
        <span className="sr-only">
          {`${modeLabel || "异常脉冲条"}，共 ${buckets.length} 个分桶，峰值 ${formatValue(maxV)}${
            selectedRange
              ? `，已筛选区间 ${buckets[selectedRange[0]]?.label ?? ""} 至 ${buckets[selectedRange[1]]?.label ?? ""}`
              : ""
          }`}
        </span>
        {buckets.length > 128 ? (
          <svg
            viewBox={`0 0 ${buckets.length} 100`}
            preserveAspectRatio="none"
            style={{ width: "100%", height: "100%", cursor: "crosshair" }}
            onMouseDown={(e) => {
              e.preventDefault();
              const i = columnIndex(e, buckets.length);
              setDragStart(i);
              setDragCur(i);
            }}
            onMouseMove={(e) => {
              const i = columnIndex(e, buckets.length);
              if (i === localHover) return;
              setLocalHover(i);
              onHoverIndex?.(i);
              if (dragStart !== null) setDragCur(i);
            }}
          >
            <DensePulseBars buckets={buckets} maxV={maxV} mode={activeMode} />
            {activeRange && <g fill="var(--bg-2)" opacity={0.76}>
              <rect width={activeRange[0]} height={100} />
              <rect x={activeRange[1] + 1} width={Math.max(0, buckets.length - activeRange[1] - 1)} height={100} />
            </g>}
            {effHover !== null && <rect x={effHover} width={Math.max(1, buckets.length / 600)} height={100} fill="white" opacity={0.6} />}
          </svg>
        ) : buckets.map((b, i) => {
          const v = Math.max(0, b.value);
          const sqrtPct = v > 0 ? Math.sqrt(v / maxV) * 100 : 0;
          const inSel =
            !activeRange || (i >= activeRange[0] && i <= activeRange[1]);
          const isHov = effHover === i;
          const barColor = b.hasAnomaly
            ? "#ef4444"
            : activeMode === "cost"
              ? "#f59e0b"
              : activeMode === "dur"
                ? "#38bdf8"
                : "#3b82f6";

          return (
            <div
              key={`${b.label}-${i}`}
              className={`pulse-bar-slot ${inSel ? "in-range" : "dimmed"} ${
                isHov ? "hovered" : ""
              }`}
              onMouseDown={(e) => {
                e.preventDefault();
                setDragStart(i);
                setDragCur(i);
              }}
              onMouseEnter={() => {
                setLocalHover(i);
                onHoverIndex?.(i);
                if (dragStart !== null) setDragCur(i);
              }}
            >
              {v > 0 ? (
                <div
                  className="pulse-bar-fill"
                  style={{
                    height: `${Math.max(12, sqrtPct)}%`,
                    background: barColor,
                  }}
                />
              ) : b.count > 0 ? (
                <div className="pulse-bar-tick" />
              ) : null}
            </div>
          );
        })}
      </div>

      <div className="pulse-strip-right tcer-num">
        {hovItem ? (
          <span className="pulse-hover-readout">
            <strong>{hovItem.label}</strong>
            <span>{formatValue(hovItem.value)}</span>
            {hovItem.detail && <small>{stripMiddleDots(hovItem.detail)}</small>}
          </span>
        ) : selectedRange ? (
          <button
            type="button"
            className="pulse-reset-btn"
            title="重置脉冲框选区间"
            onClick={() => onSelectRange(null)}
          >
            区间 {buckets[selectedRange[0]]?.label}–
            {buckets[selectedRange[1]]?.label} ×
          </button>
        ) : (
          <span className="pulse-hint">点击或拖拽峰值筛选</span>
        )}
      </div>
    </div>
  );
}

export interface LineSeriesPoint {
  xLabel: string;
  title: string;
  subtitle?: string;
  y1: number;
  y2?: number | null;
  marker?: "error" | "compaction" | null;
  pointColor?: string;
  segmentLabel?: string;
  extraLines?: string[];
}

export interface LineSeriesConfig {
  label: string;
  color: string;
  unit?: string;
  format?: (v: number) => string;
}

export interface PercentileOverlay {
  p25: number;
  p50: number;
  p75: number;
  p90: number;
}

export interface SegmentLegendItem {
  key: string;
  label: string;
  color: string;
}

interface PlacedAxisTick {
  idx: number;
  x: number;
  label: string;
  anchor: "start" | "middle" | "end";
  left: number;
  right: number;
}

function extractTimeHint(sub?: string): string | null {
  if (!sub) return null;
  const m = /(\d{1,2}:\d{2})/.exec(sub);
  return m ? m[1] : null;
}

function makePlacedAxisTick(
  idx: number,
  x: number,
  anchor: "start" | "middle" | "end",
  label: string,
): PlacedAxisTick {
  const w = estimateSvgTextWidth(label, 10);
  const left = anchor === "start" ? x : anchor === "end" ? x - w : x - w / 2;
  const right = anchor === "start" ? x + w : anchor === "end" ? x : x + w / 2;
  return { idx, x, label, anchor, left, right };
}

function selectNonCollidingAxisTicks(
  count: number,
  getRawLabel: (i: number) => string,
  xAt: (i: number) => number,
  plotW: number,
  maxTicks?: number,
  getSubtitle?: (i: number) => string | undefined,
): PlacedAxisTick[] {
  if (count <= 0) return [];
  // Only labels are thinned. Preserve source indices and both end points.
  if (count > 256) {
    const index = (i: number) => Math.round(i * (count - 1) / 255);
    return selectNonCollidingAxisTicks(
      256, (i) => getRawLabel(index(i)), (i) => xAt(index(i)), plotW, maxTicks,
      getSubtitle ? (i) => getSubtitle(index(i)) : undefined,
    ).map((tick) => ({ ...tick, idx: index(tick.idx) }));
  }
  if (count === 1) {
    const label = shortAxisLabel(getRawLabel(0), 0, 18);
    return [makePlacedAxisTick(0, xAt(0), "middle", label)];
  }

  const maxCols = count > 8 ? 11 : 13;
  const baseLabels: string[] = [];
  for (let i = 0; i < count; i++) {
    baseLabels.push(shortAxisLabel(getRawLabel(i), i, maxCols));
  }
  const distinctBaseCount = new Set(baseLabels).size;
  const useIntraDayTime = Boolean(getSubtitle) && distinctBaseCount <= 2;

  const candidates: PlacedAxisTick[] = [];
  let totalW = 0;

  for (let i = 0; i < count; i++) {
    let label = baseLabels[i];
    if (useIntraDayTime) {
      const hint = extractTimeHint(getSubtitle?.(i));
      if (hint) {
        if (distinctBaseCount === 1) {
          label = i === 0 ? `${label} ${hint}` : hint;
        } else {
          label = `${label} ${hint}`;
        }
      }
    }
    const anchor: "start" | "middle" | "end" =
      i === 0 ? "start" : i === count - 1 ? "end" : "middle";
    const tick = makePlacedAxisTick(i, xAt(i), anchor, label);
    totalW += tick.right - tick.left;
    candidates.push(tick);
  }

  const avgW = totalW / count;
  const minGapPx = 16;
  const autoCap = Math.max(
    2,
    Math.min(10, Math.floor(plotW / Math.max(42, avgW + minGapPx + 4))),
  );
  const targetTicks = maxTicks
    ? Math.max(2, Math.min(autoCap, maxTicks))
    : autoCap;
  const stride = Math.max(
    1,
    Math.ceil((count - 1) / Math.max(1, targetTicks - 1)),
  );

  const selected: PlacedAxisTick[] = [candidates[0]];
  let nextTarget = stride;

  for (let i = 1; i < count - 1; i++) {
    if (i < nextTarget) continue;
    const cand = candidates[i];
    const prev = selected[selected.length - 1];
    // Never place two adjacent ticks with the exact same rendered label (e.g. "12/25" "12/25")
    if (cand.label === prev.label) {
      continue;
    }
    if (cand.left >= prev.right + minGapPx) {
      selected.push(cand);
      nextTarget = i + stride;
    }
  }

  const last = candidates[count - 1];
  const prev = selected[selected.length - 1];
  if (last.label === prev.label) {
    // Move the duplicate date label to the rightmost endpoint if it fits cleanly
    if (selected.length > 1) {
      const beforePrev = selected[selected.length - 2];
      if (last.left >= beforePrev.right + minGapPx) {
        selected[selected.length - 1] = last;
      }
    }
  } else if (last.left >= prev.right + minGapPx) {
    selected.push(last);
  } else if (selected.length > 1) {
    const beforePrev = selected[selected.length - 2];
    if (last.label !== beforePrev.label && last.left >= beforePrev.right + minGapPx) {
      selected[selected.length - 1] = last;
    }
  }

  return selected;
}

/**
 * Interactive 2D Single / Dual-Axis Line & Distribution Chart:
 * - Supports Linear Insights P25–P75 interquartile shaded band + P50 median & P90 tail markers
 * - Deduplicates single-series title when `primary.label === title` and right-aligns P50/P90 stats
 * - Enforces collision-free X-axis tick stride & visual truncation
 */
export function MultiSeriesLineChart({
  title,
  headerRight,
  points,
  primary,
  secondary,
  dualAxis = true,
  showMedian = false,
  percentiles,
  segmentLegend,
  externalHoverIdx,
  onHoverIndexChange,
  height = 228,
  maxTicks,
  emptyText = "暂无序列样本",
  onSelectIndex,
  onBrushIndices,
}: {
  title: React.ReactNode;
  headerRight?: React.ReactNode;
  points: LineSeriesPoint[];
  primary: LineSeriesConfig;
  secondary?: LineSeriesConfig;
  dualAxis?: boolean;
  showMedian?: boolean;
  percentiles?: PercentileOverlay | null;
  segmentLegend?: SegmentLegendItem[];
  externalHoverIdx?: number | null;
  onHoverIndexChange?: (idx: number | null) => void;
  height?: number;
  maxTicks?: number;
  emptyText?: string;
  onSelectIndex?: (idx: number) => void;
  onBrushIndices?: (indices: number[]) => void;
}) {
  const [localHoverIdx, setLocalHoverIdx] = useState<number | null>(null);
  const [brushBox, setBrushBox] = useState<{
    x0: number;
    y0: number;
    x1: number;
    y1: number;
  } | null>(null);
  const didBrushRef = useRef(false);
  const svgRef = useRef<SVGSVGElement | null>(null);
  const plotContainerRef = useRef<HTMLDivElement | null>(null);
  const gradId = useMemo(
    () => `msl-${Math.random().toString(36).slice(2, 8)}`,
    [],
  );

  const hoverIdx = localHoverIdx ?? externalHoverIdx ?? null;

  const hasSecondary = Boolean(
    secondary &&
      points.some(
        (p) => p.y2 !== undefined && p.y2 !== null && Number.isFinite(p.y2),
      ),
  );

  const medianY1 = useMemo(() => {
    if (percentiles) return percentiles.p50;
    if (!showMedian || points.length === 0) return null;
    const sorted = points
      .map((p) => p.y1)
      .filter((v) => Number.isFinite(v))
      .sort((a, b) => a - b);
    if (sorted.length === 0) return null;
    const mid = Math.floor(sorted.length / 2);
    return sorted.length % 2 !== 0
      ? sorted[mid]
      : (sorted[mid - 1] + sorted[mid]) / 2;
  }, [points, showMedian, percentiles]);

  if (!points || points.length === 0) {
    return (
      <div
        className="card"
        style={{
          display: "flex",
          flexDirection: "column",
          justifyContent: "space-between",
        }}
      >
        <div className="card-header" style={{ marginBottom: 8 }}>
          <div className="card-title">{title}</div>
          {headerRight}
        </div>
        <div
          style={{
            height: height - 44,
            display: "flex",
            alignItems: "center",
            justifyContent: "center",
            color: "var(--fg-muted)",
            fontSize: 12,
          }}
        >
          {emptyText}
        </div>
      </div>
    );
  }

  const W = 760;
  const H = height;
  const padL = 54;
  const padR = hasSecondary && dualAxis ? 54 : percentiles ? 38 : 20;
  const padT = 16;
  const padB = 28;
  const plotW = W - padL - padR;
  const plotH = H - padT - padB;

  const y1Vals = points.map((p) => (Number.isFinite(p.y1) ? p.y1 : 0));
  const y2Vals = hasSecondary
    ? points.map((p) =>
        p.y2 !== null && p.y2 !== undefined && Number.isFinite(p.y2)
          ? p.y2
          : 0,
      )
    : [];

  const min1 = minimum(y1Vals, 0);
  const rawMax1 = Math.max(
    min1 + 1e-6,
    maximum(y1Vals),
    percentiles ? percentiles.p90 : 0,
    !dualAxis ? maximum(y2Vals, 0) : 0,
  );
  const max1 = min1 + (rawMax1 - min1) * 1.13;

  const min2 = hasSecondary && dualAxis ? minimum(y2Vals, 0) : min1;
  const rawMax2 =
    hasSecondary && dualAxis ? maximum(y2Vals, min2 + 1e-6) : max1;
  const max2 =
    hasSecondary && dualAxis ? min2 + (rawMax2 - min2) * 1.13 : max1;

  const xAt = (i: number) =>
    points.length === 1
      ? padL + plotW / 2
      : padL + (i / (points.length - 1)) * plotW;

  const y1At = (v: number) => {
    const ratio = (v - min1) / Math.max(1e-9, max1 - min1);
    return padT + plotH * (1 - Math.max(0, Math.min(1, ratio)));
  };

  const y2At = (v: number) => {
    const ratio = (v - min2) / Math.max(1e-9, max2 - min2);
    return padT + plotH * (1 - Math.max(0, Math.min(1, ratio)));
  };

  const base1Y = y1At(Math.max(0, min1));

  const pts1 = points.map((p, i) => ({ x: xAt(i), y: y1At(p.y1) }));
  const line1 = pts1
    .map(
      (pt, i) => `${i === 0 ? "M" : "L"}${pt.x.toFixed(1)},${pt.y.toFixed(1)}`,
    )
    .join(" ");
  const area1 =
    pts1.length > 1
      ? `${line1} L${pts1[pts1.length - 1].x.toFixed(1)},${base1Y.toFixed(1)} L${pts1[0].x.toFixed(1)},${base1Y.toFixed(1)} Z`
      : "";

  const pts2 = hasSecondary
    ? points
        .map((p, i) =>
          p.y2 !== null && p.y2 !== undefined && Number.isFinite(p.y2)
            ? { x: xAt(i), y: y2At(p.y2), idx: i }
            : null,
        )
        .filter((x): x is { x: number; y: number; idx: number } => x !== null)
    : [];
  const line2 = pts2
    .map(
      (pt, i) => `${i === 0 ? "M" : "L"}${pt.x.toFixed(1)},${pt.y.toFixed(1)}`,
    )
    .join(" ");

  const fmt1 = primary.format ?? compactTelemetryNum;
  const fmt2 = secondary?.format ?? compactTelemetryNum;

  const xTicks = selectNonCollidingAxisTicks(
    points.length,
    (i) => points[i]?.xLabel ?? "",
    xAt,
    plotW,
    maxTicks,
    (i) => points[i]?.subtitle,
  );

  const toSvgCoords = (e: React.MouseEvent<SVGSVGElement>) => {
    const el = svgRef.current;
    if (!el) return { x: 0, y: 0 };
    const rect = el.getBoundingClientRect();
    const x =
      rect.width > 0 ? ((e.clientX - rect.left) / rect.width) * W : 0;
    const y =
      rect.height > 0 ? ((e.clientY - rect.top) / rect.height) * H : 0;
    return {
      x: Math.max(padL, Math.min(padL + plotW, x)),
      y: Math.max(padT, Math.min(padT + plotH, y)),
    };
  };

  const finalizeBrush = (box: {
    x0: number;
    y0: number;
    x1: number;
    y1: number;
  }) => {
    if (!onBrushIndices || points.length < 2) return;
    const minX = Math.min(box.x0, box.x1);
    const maxX = Math.max(box.x0, box.x1);
    const minY = Math.min(box.y0, box.y1);
    const maxY = Math.max(box.y0, box.y1);
    const dx = maxX - minX;
    const dy = maxY - minY;
    if (dx < 10 && dy < 10) return;

    const is2D = dy >= 18 && dx >= 10;
    const picked: number[] = [];
    for (let i = 0; i < pts1.length; i++) {
      const pt = pts1[i];
      const inX = pt.x >= minX - 4 && pt.x <= maxX + 4;
      const inY = !is2D || (pt.y >= minY - 5 && pt.y <= maxY + 5);
      if (inX && inY) {
        picked.push(i);
      }
    }
    if (picked.length > 0 && picked.length < points.length) {
      onBrushIndices(picked);
    }
  };

  const handleMouseMove = (e: React.MouseEvent<SVGSVGElement>) => {
    const el = svgRef.current;
    if (!el || points.length === 0) return;
    if (brushBox) {
      const cur = toSvgCoords(e);
      if (
        Math.abs(cur.x - brushBox.x0) >= 8 ||
        Math.abs(cur.y - brushBox.y0) >= 8
      ) {
        didBrushRef.current = true;
      }
      setBrushBox((prev) =>
        prev ? { ...prev, x1: cur.x, y1: cur.y } : null,
      );
      return;
    }
    const rect = el.getBoundingClientRect();
    if (rect.width <= 0) return;
    const relX = ((e.clientX - rect.left) / rect.width) * W;
    const next =
      points.length === 1
        ? 0
        : Math.max(
            0,
            Math.min(
              points.length - 1,
              Math.round(
                ((Math.max(padL, Math.min(padL + plotW, relX)) - padL) /
                  plotW) *
                  (points.length - 1),
              ),
            ),
          );
    setLocalHoverIdx(next);
    onHoverIndexChange?.(next);
  };

  const hovPt =
    !brushBox && hoverIdx !== null && hoverIdx >= 0 && hoverIdx < points.length
      ? points[hoverIdx]
      : null;
  const hovX = hovPt && hoverIdx !== null ? xAt(hoverIdx) : 0;
  const hovY = hovPt && hoverIdx !== null ? y1At(hovPt.y1) : padT;
  const hovXRatio = hovPt && hoverIdx !== null ? hovX / W : 0.5;
  const hovYRatio = hovPt && hoverIdx !== null ? hovY / H : 0.16;

  const srSummary = `${typeof title === "string" ? stripMiddleDots(title) : primary.label}，共 ${points.length} 个数据点，${primary.label}范围 ${fmt1(minimum(y1Vals))} 至 ${fmt1(maximum(y1Vals))}，末值 ${fmt1(y1Vals[y1Vals.length - 1] ?? 0)}${
    percentiles ? `，P50 ${fmt1(percentiles.p50)}，P90 ${fmt1(percentiles.p90)}` : ""
  }`;

  const isSingleSeriesSameAsTitle =
    !hasSecondary &&
    (!segmentLegend || segmentLegend.length === 0) &&
    typeof title === "string" &&
    primary.label.trim() === title.trim();

  const percentileBadges = percentiles ? (
    <>
      <span
        className="chart-legend-item tcer-num"
        style={{ color: "var(--fg-secondary)" }}
        title={`四分位区间 P25 ${fmt1(percentiles.p25)} – P75 ${fmt1(percentiles.p75)}`}
      >
        P50{" "}
        <strong style={{ color: "var(--fg-primary)", fontWeight: 600 }}>
          {fmt1(percentiles.p50)}
        </strong>
      </span>
      <span
        className="chart-legend-item tcer-num"
        style={{ color: "#f59e0b" }}
        title="90% 分位长尾阈值线"
      >
        P90 <strong>{fmt1(percentiles.p90)}</strong>
      </span>
    </>
  ) : medianY1 !== null ? (
    <span
      className="chart-legend-item tcer-num"
      style={{ color: "var(--fg-secondary)" }}
    >
      P50{" "}
      <strong style={{ color: "var(--fg-primary)", fontWeight: 600 }}>
        {fmt1(medianY1)}
      </strong>
    </span>
  ) : null;

  return (
    <div className="card" style={{ position: "relative" }}>
      <div className="card-header" style={{ marginBottom: 8 }}>
        <div
          style={{
            display: "flex",
            alignItems: "center",
            gap: 12,
            flexWrap: "wrap",
          }}
        >
          <div className="card-title">
            {isSingleSeriesSameAsTitle && (
              <span
                className="chart-legend-dot"
                style={{ background: primary.color }}
              />
            )}
            <span>{title}</span>
            {isSingleSeriesSameAsTitle &&
              primary.unit &&
              typeof title === "string" &&
              !title.includes(primary.unit) && (
                <span
                  style={{
                    fontSize: 11,
                    fontWeight: 500,
                    color: "var(--fg-muted)",
                  }}
                >
                  ({primary.unit})
                </span>
              )}
          </div>

          {!isSingleSeriesSameAsTitle && (
            <div className="chart-legend-inline">
              {segmentLegend && segmentLegend.length > 0 ? (
                segmentLegend.map((seg) => (
                  <span key={seg.key} className="chart-legend-item">
                    <span
                      className="chart-legend-dot"
                      style={{ background: seg.color }}
                    />
                    {seg.label}
                  </span>
                ))
              ) : (
                <>
                  <span className="chart-legend-item">
                    <span
                      className="chart-legend-dot"
                      style={{ background: primary.color }}
                    />
                    {primary.label}
                  </span>
                  {hasSecondary && secondary && (
                    <span className="chart-legend-item">
                      <span
                        className="chart-legend-dot"
                        style={{ background: secondary.color }}
                      />
                      {secondary.label}
                    </span>
                  )}
                </>
              )}
              {headerRight ? percentileBadges : null}
            </div>
          )}
        </div>

        <div
          style={{
            display: "inline-flex",
            alignItems: "center",
            gap: 12,
            flexWrap: "wrap",
          }}
        >
          {(isSingleSeriesSameAsTitle || !headerRight) && percentileBadges && (
            <div className="chart-legend-inline">{percentileBadges}</div>
          )}
          {headerRight}
        </div>
      </div>

      <div ref={plotContainerRef} style={{ position: "relative" }}>
        <div className="sr-only">{srSummary}</div>
        <svg
          ref={svgRef}
          viewBox={`0 0 ${W} ${H}`}
          style={{
            width: "100%",
            height,
            display: "block",
            cursor: onBrushIndices
              ? "crosshair"
              : onSelectIndex
                ? "pointer"
                : "crosshair",
            userSelect: "none",
          }}
          onMouseDown={(e) => {
            if (!onBrushIndices || e.button !== 0 || points.length < 2) return;
            const c = toSvgCoords(e);
            didBrushRef.current = false;
            setBrushBox({ x0: c.x, y0: c.y, x1: c.x, y1: c.y });
          }}
          onMouseMove={handleMouseMove}
          onMouseUp={() => {
            if (brushBox) {
              const snap = brushBox;
              setBrushBox(null);
              finalizeBrush(snap);
            }
          }}
          onMouseLeave={() => {
            if (brushBox) {
              const snap = brushBox;
              setBrushBox(null);
              finalizeBrush(snap);
            }
            setLocalHoverIdx(null);
            onHoverIndexChange?.(null);
          }}
          onClick={() => {
            if (didBrushRef.current) {
              didBrushRef.current = false;
              return;
            }
            if (hoverIdx !== null && onSelectIndex) {
              onSelectIndex(hoverIdx);
            }
          }}
        >
          <defs>
            <linearGradient id={gradId} x1="0" y1="0" x2="0" y2="1">
              <stop offset="0%" stopColor={primary.color} stopOpacity={0.11} />
              <stop
                offset="100%"
                stopColor={primary.color}
                stopOpacity={0.0}
              />
            </linearGradient>
          </defs>

          {/* Linear Insights Interquartile Shaded Band (P25 - P75) */}
          {percentiles && percentiles.p75 > percentiles.p25 && (
            <rect
              x={padL}
              y={y1At(percentiles.p75)}
              width={plotW}
              height={Math.max(
                2,
                y1At(percentiles.p25) - y1At(percentiles.p75),
              )}
              fill="rgba(59, 130, 246, 0.075)"
            />
          )}

          {[0, 0.5, 1].map((frac) => {
            const y = padT + plotH * (1 - frac);
            const v1 = min1 + (max1 - min1) * frac;
            const v2 = min2 + (max2 - min2) * frac;
            return (
              <g key={frac}>
                <line
                  x1={padL}
                  x2={W - padR}
                  y1={y}
                  y2={y}
                  stroke="rgba(255,255,255,0.055)"
                />
                <text
                  x={padL - 7}
                  y={y + 3.5}
                  textAnchor="end"
                  fill="#687282"
                  fontSize={10}
                  style={{ fontVariantNumeric: "tabular-nums" }}
                >
                  {fmt1(v1)}
                </text>
                {hasSecondary && dualAxis && (
                  <text
                    x={W - padR + 7}
                    y={y + 3.5}
                    textAnchor="start"
                    fill="#687282"
                    fontSize={10}
                    style={{ fontVariantNumeric: "tabular-nums" }}
                  >
                    {fmt2(v2)}
                  </text>
                )}
              </g>
            );
          })}

          {/* P50 Median Reference Line */}
          {medianY1 !== null && (
            <g>
              <line
                x1={padL}
                x2={W - padR}
                y1={y1At(medianY1)}
                y2={y1At(medianY1)}
                stroke="rgba(148, 163, 184, 0.55)"
                strokeDasharray="4 4"
                strokeWidth={1.1}
              />
              {percentiles && !hasSecondary && (
                <text
                  x={W - padR + 4}
                  y={y1At(medianY1) + 3}
                  fill="#8b95a5"
                  fontSize={9.5}
                  style={{ fontVariantNumeric: "tabular-nums" }}
                >
                  P50
                </text>
              )}
            </g>
          )}

          {/* P90 Long-Tail Threshold Reference Line */}
          {percentiles &&
            percentiles.p90 > percentiles.p50 &&
            (!medianY1 ||
              Math.abs(y1At(percentiles.p90) - y1At(medianY1)) >= 11) && (
              <g>
                <line
                  x1={padL}
                  x2={W - padR}
                  y1={y1At(percentiles.p90)}
                  y2={y1At(percentiles.p90)}
                  stroke="#f59e0b"
                  strokeDasharray="3 3"
                  strokeOpacity={0.62}
                  strokeWidth={1.1}
                />
                {!hasSecondary && (
                  <text
                    x={W - padR + 4}
                    y={y1At(percentiles.p90) + 3}
                    fill="#f59e0b"
                    fontSize={9.5}
                    style={{ fontVariantNumeric: "tabular-nums" }}
                  >
                    P90
                  </text>
                )}
              </g>
            )}

          {/* Compaction vertical markers */}
          {points.map((p, i) =>
            p.marker === "compaction" ? (
              <g key={`comp-${i}`}>
                <line
                  x1={xAt(i)}
                  x2={xAt(i)}
                  y1={padT}
                  y2={padT + plotH}
                  stroke="#0a0c10"
                  strokeOpacity={0.8}
                  strokeWidth={3}
                />
                <line
                  x1={xAt(i)}
                  x2={xAt(i)}
                  y1={padT}
                  y2={padT + plotH}
                  stroke="#22d3ee"
                  strokeDasharray="3 3"
                  strokeOpacity={0.9}
                  strokeWidth={1.5}
                />
              </g>
            ) : null,
          )}

          {area1 && <path d={area1} fill={`url(#${gradId})`} />}

          {pts1.length > 1 && (
            <path
              d={line1}
              fill="none"
              stroke={primary.color}
              strokeOpacity={
                segmentLegend && segmentLegend.length > 0 ? 0.55 : 1
              }
              strokeWidth={1.95}
              strokeLinecap="round"
              strokeLinejoin="round"
              vectorEffect="non-scaling-stroke"
            />
          )}

          {hasSecondary && secondary && pts2.length > 1 && (
            <path
              d={line2}
              fill="none"
              stroke={secondary.color}
              strokeWidth={1.85}
              strokeLinecap="round"
              strokeLinejoin="round"
              vectorEffect="non-scaling-stroke"
            />
          )}

          {/* Hover vertical crosshair */}
          {hovPt && hoverIdx !== null && (
            <line
              x1={hovX}
              x2={hovX}
              y1={padT}
              y2={padT + plotH}
              stroke="rgba(255,255,255,0.28)"
              strokeDasharray="2 2"
              strokeWidth={1}
            />
          )}

          {/* Data dots */}
          {pts1.map((pt, i) => {
            const p = points[i];
            const isHov = hoverIdx === i;
            const isErr = p.marker === "error";
            const hasSegColor = Boolean(p.pointColor);
            const showDot =
              hasSegColor ||
              points.length <= 32 ||
              isHov ||
              isErr ||
              i === 0 ||
              i === points.length - 1;
            if (!showDot) return null;
            return (
              <circle
                key={`p1-${i}`}
                cx={pt.x}
                cy={pt.y}
                r={isHov ? 4.6 : isErr || hasSegColor ? 3.4 : 2.6}
                fill={
                  isErr ? "#ef4444" : p.pointColor ? p.pointColor : primary.color
                }
                stroke={isHov ? "#ffffff" : "#0f1218"}
                strokeWidth={isHov ? 1.8 : 1.1}
              />
            );
          })}

          {hasSecondary &&
            secondary &&
            pts2.map((pt) => {
              const isHov = hoverIdx === pt.idx;
              const showDot =
                points.length <= 32 ||
                isHov ||
                pt.idx === 0 ||
                pt.idx === points.length - 1;
              if (!showDot) return null;
              return (
                <circle
                  key={`p2-${pt.idx}`}
                  cx={pt.x}
                  cy={pt.y}
                  r={isHov ? 4.2 : 2.4}
                  fill={secondary.color}
                  stroke={isHov ? "#ffffff" : "#0f1218"}
                  strokeWidth={isHov ? 1.6 : 1}
                />
              );
            })}

          {/* 2D Marquee / Range Brush Visual Selection Box */}
          {brushBox &&
            (Math.abs(brushBox.x1 - brushBox.x0) >= 6 ||
              Math.abs(brushBox.y1 - brushBox.y0) >= 6) && (
              <rect
                x={Math.min(brushBox.x0, brushBox.x1)}
                y={
                  Math.abs(brushBox.y1 - brushBox.y0) >= 18
                    ? Math.min(brushBox.y0, brushBox.y1)
                    : padT
                }
                width={Math.max(4, Math.abs(brushBox.x1 - brushBox.x0))}
                height={
                  Math.abs(brushBox.y1 - brushBox.y0) >= 18
                    ? Math.max(4, Math.abs(brushBox.y1 - brushBox.y0))
                    : plotH
                }
                fill="rgba(56, 189, 248, 0.14)"
                stroke="#38bdf8"
                strokeWidth={1.3}
                strokeDasharray="3 2"
                pointerEvents="none"
              />
            )}

          {/* Collision-free X-axis ticks */}
          {xTicks.map((tick) => (
            <text
              key={`xl-${tick.idx}`}
              x={tick.x}
              y={H - 8}
              textAnchor={tick.anchor}
              fill="#768194"
              fontSize={10}
              style={{ fontVariantNumeric: "tabular-nums" }}
            >
              {tick.label}
            </text>
          ))}
        </svg>

        {/* 4-Way Container-Clamped Floating HUD Tooltip */}
        {hovPt && (
          <ClampedChartHud
            containerRef={plotContainerRef}
            anchorXRatio={hovXRatio}
            anchorYRatio={hovYRatio}
          >
            <div className="chart-hud-title">{stripMiddleDots(hovPt.title)}</div>
            {(hovPt.subtitle || hovPt.segmentLabel) && (
              <div className="chart-hud-sub">
                {[hovPt.segmentLabel, hovPt.subtitle]
                  .filter(Boolean)
                  .map((x) => stripMiddleDots(String(x)))
                  .join("  ")}
              </div>
            )}
            <div className="chart-hud-row">
              <span
                style={{ display: "inline-flex", alignItems: "center", gap: 5 }}
              >
                <span
                  className="chart-legend-dot"
                  style={{
                    background: hovPt.pointColor || primary.color,
                  }}
                />
                {primary.label}
              </span>
              <strong style={{ color: "var(--fg-white)" }}>
                {fmt1(hovPt.y1)}
                {primary.unit ? ` ${primary.unit}` : ""}
              </strong>
            </div>
            {hasSecondary &&
              secondary &&
              hovPt.y2 !== undefined &&
              hovPt.y2 !== null && (
                <div className="chart-hud-row">
                  <span
                    style={{
                      display: "inline-flex",
                      alignItems: "center",
                      gap: 5,
                    }}
                  >
                    <span
                      className="chart-legend-dot"
                      style={{ background: secondary.color }}
                    />
                    {secondary.label}
                  </span>
                  <strong style={{ color: "var(--fg-white)" }}>
                    {fmt2(hovPt.y2)}
                    {secondary.unit ? ` ${secondary.unit}` : ""}
                  </strong>
                </div>
              )}
            {hovPt.extraLines?.map((line, li) => (
              <div key={li} className="chart-hud-sub">
                {stripMiddleDots(line)}
              </div>
            ))}
          </ClampedChartHud>
        )}
      </div>
    </div>
  );
}

// Keep every turn, including errors and compactions. In dense mode one path
// per series is sufficient and mouse movement only updates the cursor.
const DenseTurnBars = React.memo(function DenseTurnBars({
  turns, maximum, step, height, compactions, chr,
}: {
  turns: TurnStat[]; maximum: number; step: number; height: number;
  compactions: Set<number>; chr: (number | null)[] | null;
}) {
  const paths = ["", "", "", ""];
  let errors = "";
  let boundaries = "";
  let hits = "";
  turns.forEach((turn, i) => {
    const x = i + 0.5;
    let y = height;
    const values = [turn.cache_read, turn.cache_write, turn.input_tokens, turn.output_tokens];
    for (let k = 0; k < 4; k++) {
      if (values[k] <= 0) continue;
      const next = y - height * values[k] / maximum;
      paths[k] += `M${x} ${y.toFixed(2)}V${next.toFixed(2)}`;
      y = next;
    }
    if (turn.errors > 0) errors += `M${x} ${Math.max(0, y - 5).toFixed(2)}v4`;
    if (compactions.has(turn.turn)) boundaries += `M${x} 0V${height}`;
    const rate = chr?.[i];
    if (rate != null) {
      hits += `${hits ? "L" : "M"}${x} ${(height * (1 - rate / 100)).toFixed(2)}`;
    }
  });
  return <g transform={`scale(${step} 1)`} fill="none" pointerEvents="none">
    {["#10b981", "#f59e0b", "#3b82f6", "#38bdf8"].map((color, i) =>
      <path key={color} stroke={color} strokeWidth={0.9} d={paths[i]} />)}
    <path d={hits} stroke="#fde047" vectorEffect="non-scaling-stroke" strokeWidth={1.5} />
    <path d={boundaries} stroke="#67e8f9" vectorEffect="non-scaling-stroke" strokeDasharray="3 3" />
    <path d={errors} stroke="#ef4444" vectorEffect="non-scaling-stroke" strokeWidth={2} />
  </g>;
});

export function TurnTimelineChart({
  turns,
  compactionTurns,
  showChrOverlay = true,
  onSelectTurn,
}: {
  turns: TurnStat[];
  compactionTurns?: number[];
  showChrOverlay?: boolean;
  onSelectTurn?: (turnIndex: number) => void;
}) {
  const [hoverIdx, setHoverIdx] = useState<number | null>(null);
  const [chrVisible, setChrVisible] = useState<boolean>(showChrOverlay);
  const plotContainerRef = useRef<HTMLDivElement | null>(null);

  useEffect(() => {
    setChrVisible(showChrOverlay);
  }, [showChrOverlay]);

  const compSet = useMemo(() => new Set(compactionTurns), [compactionTurns]);

  const chrByTurn = useMemo(() => {
    if (!turns) return [];
    return turns.map((t) => {
      const gross = t.input_tokens + t.cache_write + t.cache_read;
      return gross > 0 ? (t.cache_read / gross) * 100 : null;
    });
  }, [turns]);

  const hasChrSeries = useMemo(
    () => chrByTurn.filter((v): v is number => v !== null).length >= 2,
    [chrByTurn],
  );

  const maxTok = useMemo(() => turns?.reduce((max, t) =>
    Math.max(max, t.input_tokens + t.cache_write + t.cache_read + t.output_tokens), 1), [turns]);

  if (!turns || turns.length === 0) {
    return (
      <div className="card" style={{ color: "var(--fg-secondary)" }}>
        无逐回合时间线明细
      </div>
    );
  }

  const dense = turns.length > 256;
  const showChr = chrVisible && hasChrSeries;
  const hasCompAny = compSet.size > 0;

  const W = 880;
  const H = 236;
  const padL = 54;
  const padR = showChr ? 44 : 18;
  const padT = hasCompAny ? 30 : 20;
  const padB = 26;
  const plotW = W - padL - padR;
  const plotH = H - padT - padB;
  const barStep = plotW / Math.max(turns.length, 1);
  const barW = Math.max(3, Math.min(26, barStep * 0.68));

  const barCenterAt = (i: number) => padL + i * barStep + barStep / 2;

  const xTicks = selectNonCollidingAxisTicks(
    turns.length,
    (i) => `#${turns[i].turn + 1}`,
    barCenterAt,
    plotW,
    14,
  );

  const chrPts = showChr && !dense
    ? chrByTurn
        .map((val, i) =>
          val !== null
            ? {
                x: barCenterAt(i),
                y: padT + plotH * (1 - Math.max(0, Math.min(1, val / 100))),
                val,
                idx: i,
              }
            : null,
        )
        .filter(
          (x): x is { x: number; y: number; val: number; idx: number } =>
            x !== null,
        )
    : [];

  const chrPath = chrPts
    .map(
      (pt, i) => `${i === 0 ? "M" : "L"}${pt.x.toFixed(1)},${pt.y.toFixed(1)}`,
    )
    .join(" ");

  // De-collide top compaction flag pills if multiple adjacent turns compact
  const compactionFlags: {
    idx: number;
    cx: number;
    pillX: number;
    pillY: number;
  }[] = [];
  let lastFlagRight = -999;
  let lastFlagRow = 0;
  const pillW = 34;
  const pillH = 15;
  if (hasCompAny && (!dense || compSet.size <= 32)) turns.forEach((t, i) => {
    if (!compSet.has(t.turn)) return;
    const cx = barCenterAt(i);
    const pillX = Math.max(
      padL + 1,
      Math.min(W - padR - pillW - 1, cx - pillW / 2),
    );
    let row = 0;
    if (pillX < lastFlagRight + 4) {
      row = lastFlagRow === 0 ? 1 : 0;
    }
    const pillY = row === 0 ? 4 : 13;
    lastFlagRight = pillX + pillW;
    lastFlagRow = row;
    compactionFlags.push({ idx: i, cx, pillX, pillY });
  });

  const hovered = hoverIdx !== null ? turns[hoverIdx] : null;
  const hoveredChr = hoverIdx !== null ? chrByTurn[hoverIdx] : null;
  const hoveredComp = hovered ? compSet.has(hovered.turn) : false;
  const hovXRatio =
    hoverIdx !== null ? (padL + (hoverIdx + 0.5) * barStep) / W : 0.5;
  const hovTotTok = hovered
    ? hovered.cache_read +
      hovered.cache_write +
      hovered.input_tokens +
      hovered.output_tokens
    : 0;
  const hovYRatio = hovered
    ? (padT + plotH * (1 - Math.min(1, hovTotTok / Math.max(1, maxTok)))) / H
    : 0.16;
  const errorTurnCount = turns.filter((t) => t.errors > 0).length;
  const turnSrSummary = `逐回合 Token 构成，共 ${turns.length} 个回合，单回合峰值 ${compactTelemetryNum(maxTok)} Token，上下文压缩 ${compSet.size} 次，含报错回合 ${errorTurnCount} 个`;

  return (
    <div className="card">
      <div className="card-header" style={{ marginBottom: 8 }}>
        <h3 className="card-title">逐回合 Token 构成</h3>
        <div className="chart-legend-inline">
          <span className="chart-legend-item">
            <span
              className="chart-legend-dot"
              style={{ background: "#10b981" }}
            />
            缓存读
          </span>
          <span className="chart-legend-item">
            <span
              className="chart-legend-dot"
              style={{ background: "#f59e0b" }}
            />
            缓存写
          </span>
          <span className="chart-legend-item">
            <span
              className="chart-legend-dot"
              style={{ background: "#3b82f6" }}
            />
            输入
          </span>
          <span className="chart-legend-item">
            <span
              className="chart-legend-dot"
              style={{ background: "#38bdf8" }}
            />
            输出
          </span>
          <span className="chart-legend-item">
            <span
              className="chart-legend-dot"
              style={{ background: "#ef4444" }}
            />
            报错
          </span>
          {(compSet.size > 0 || hasCompAny) && (
            <span className="chart-legend-item">
              <span
                style={{
                  display: "inline-block",
                  width: 9,
                  height: 9,
                  borderRadius: 2,
                  background: "#083344",
                  border: "1.2px solid #22d3ee",
                  flexShrink: 0,
                }}
              />
              压缩
            </span>
          )}
          {hasChrSeries && (
            <button
              type="button"
              className="btn-link tcer-num"
              onClick={() => setChrVisible((v) => !v)}
              title="切换逐回合缓存命中率折线叠加"
              style={{
                display: "inline-flex",
                alignItems: "center",
                gap: 5,
                padding: "2px 7px",
                borderRadius: 999,
                border: chrVisible
                  ? "1px solid rgba(250, 204, 21, 0.38)"
                  : "1px solid var(--border-subtle)",
                background: chrVisible
                  ? "rgba(234, 179, 8, 0.12)"
                  : "rgba(255, 255, 255, 0.03)",
                color: chrVisible ? "#fde047" : "var(--fg-muted)",
              }}
            >
              <span
                style={{
                  width: 9,
                  height: 2,
                  background: chrVisible ? "#fde047" : "#687282",
                  borderRadius: 1,
                }}
              />
              命中率线
            </button>
          )}
        </div>
      </div>

      <div ref={plotContainerRef} style={{ position: "relative" }}>
        <div className="sr-only">{turnSrSummary}</div>
        <svg
          viewBox={`0 0 ${W} ${H}`}
          style={{ width: "100%", maxHeight: 246, display: "block" }}
        >
          {[0, 0.5, 1].map((frac) => {
            const y = padT + plotH * (1 - frac);
            return (
              <g key={frac}>
                <line
                  x1={padL}
                  x2={W - padR}
                  y1={y}
                  y2={y}
                  stroke="rgba(255,255,255,0.055)"
                />
                <text
                  x={padL - 8}
                  y={y + 3.5}
                  textAnchor="end"
                  fill="#687282"
                  fontSize={10}
                  style={{ fontVariantNumeric: "tabular-nums" }}
                >
                  {compactTelemetryNum(Math.round(maxTok * frac))}
                </text>
                {showChr && (
                  <text
                    x={W - padR + 7}
                    y={y + 3.5}
                    textAnchor="start"
                    fill="#a1883c"
                    fontSize={9.5}
                    style={{ fontVariantNumeric: "tabular-nums" }}
                  >
                    {Math.round(frac * 100)}%
                  </text>
                )}
              </g>
            );
          })}

          {/* Column backdrops + stacked Token bars */}
          {dense ? (
            <g transform={`translate(${padL} ${padT})`}>
              <DenseTurnBars turns={turns} maximum={maxTok} step={barStep}
                height={plotH} compactions={compSet} chr={showChr ? chrByTurn : null} />
              {hovered && hoverIdx !== null && (
                <line x1={(hoverIdx + 0.5) * barStep} x2={(hoverIdx + 0.5) * barStep}
                  y2={plotH} stroke="#fff" strokeOpacity={0.65} />
              )}
            </g>
          ) : turns.map((t, i) => {
            const x = padL + i * barStep + (barStep - barW) / 2;
            const hCr = (t.cache_read / maxTok) * plotH;
            const hCw = (t.cache_write / maxTok) * plotH;
            const hIn = (t.input_tokens / maxTok) * plotH;
            const hOut = (t.output_tokens / maxTok) * plotH;

            let curY = padT + plotH;
            const yCr = (curY -= hCr);
            const yCw = (curY -= hCw);
            const yIn = (curY -= hIn);
            const yOut = (curY -= hOut);

            const isComp = compSet.has(t.turn);
            const isHov = hoverIdx === i;

            return (
              <g key={`bar-${t.turn}-${i}`}>
                {(isComp || isHov) && (
                  <rect
                    x={padL + i * barStep}
                    y={padT}
                    width={barStep}
                    height={plotH}
                    fill={
                      isComp
                        ? isHov
                          ? "rgba(34, 211, 238, 0.16)"
                          : "rgba(34, 211, 238, 0.085)"
                        : "rgba(255, 255, 255, 0.055)"
                    }
                  />
                )}
                {hCr > 0 && (
                  <rect
                    x={x}
                    y={yCr}
                    width={barW}
                    height={hCr}
                    fill="#10b981"
                  />
                )}
                {hCw > 0 && (
                  <rect
                    x={x}
                    y={yCw}
                    width={barW}
                    height={hCw}
                    fill="#f59e0b"
                  />
                )}
                {hIn > 0 && (
                  <rect
                    x={x}
                    y={yIn}
                    width={barW}
                    height={hIn}
                    fill="#3b82f6"
                  />
                )}
                {hOut > 0 && (
                  <rect
                    x={x}
                    y={yOut}
                    width={barW}
                    height={hOut}
                    fill="#38bdf8"
                  />
                )}
                {t.errors > 0 && (
                  <circle
                    cx={isComp ? x + barW / 2 + Math.min(8, barW * 0.35) : x + barW / 2}
                    cy={Math.max(padT + 5, yOut - 6)}
                    r={3.6}
                    fill="#ef4444"
                    stroke="#0a0c10"
                    strokeWidth={1.3}
                  />
                )}
              </g>
            );
          })}

          {/* Optional CHR% overlay line with dark halo for crisp contrast over stacked bars */}
          {showChr && chrPts.length > 1 && (
            <g pointerEvents="none">
              <path
                d={chrPath}
                fill="none"
                stroke="#0a0c10"
                strokeOpacity={0.82}
                strokeWidth={3.4}
                strokeLinecap="round"
                strokeLinejoin="round"
                vectorEffect="non-scaling-stroke"
              />
              <path
                d={chrPath}
                fill="none"
                stroke="#fde047"
                strokeOpacity={0.92}
                strokeWidth={1.65}
                strokeLinecap="round"
                strokeLinejoin="round"
                vectorEffect="non-scaling-stroke"
              />
              {turns.length <= 36 &&
                chrPts.map((pt) => (
                  <circle
                    key={`chr-dot-${pt.idx}`}
                    cx={pt.x}
                    cy={pt.y}
                    r={hoverIdx === pt.idx ? 3.5 : 2.1}
                    fill="#fde047"
                    stroke="#0a0c10"
                    strokeWidth={1.1}
                  />
                ))}
            </g>
          )}

          {/* High-contrast Compaction vertical markers + Top `压缩` flag pills (drawn ABOVE orange cache-write bars) */}
          {compactionFlags.map((flag) => (
            <g key={`comp-flag-${flag.idx}`} pointerEvents="none">
              <line
                x1={flag.cx}
                x2={flag.cx}
                y1={flag.pillY + pillH}
                y2={padT + plotH}
                stroke="#0a0c10"
                strokeOpacity={0.88}
                strokeWidth={3.8}
              />
              <line
                x1={flag.cx}
                x2={flag.cx}
                y1={flag.pillY + pillH}
                y2={padT + plotH}
                stroke="#67e8f9"
                strokeDasharray="4 3"
                strokeWidth={1.95}
              />
              <polygon
                points={`${flag.cx - 3.5},${flag.pillY + pillH} ${flag.cx + 3.5},${flag.pillY + pillH} ${flag.cx},${flag.pillY + pillH + 4.5}`}
                fill="#22d3ee"
              />
              <rect
                x={flag.pillX}
                y={flag.pillY}
                width={pillW}
                height={pillH}
                rx={4}
                fill="#083344"
                stroke="#22d3ee"
                strokeWidth={1.2}
              />
              <text
                x={flag.pillX + pillW / 2}
                y={flag.pillY + pillH / 2 + 3.2}
                textAnchor="middle"
                fill="#ecfeff"
                fontSize={9.5}
                fontWeight={650}
              >
                压缩
              </text>
            </g>
          ))}

          {/* Collision-free X-axis turn labels */}
          {xTicks.map((tick) => (
            <text
              key={`tx-${tick.idx}`}
              x={tick.x}
              y={H - 7}
              textAnchor="middle"
              fill={
                compSet.has(turns[tick.idx].turn) ? "#67e8f9" : "#768194"
              }
              fontSize={10}
              fontWeight={compSet.has(turns[tick.idx].turn) ? 600 : 400}
              style={{ fontVariantNumeric: "tabular-nums" }}
            >
              {tick.label}
            </text>
          ))}

          <rect
            x={padL} y={0} width={plotW} height={H}
            fill="transparent"
            style={{ cursor: onSelectTurn ? "pointer" : "default" }}
            onMouseMove={(e) => setHoverIdx(columnIndex(e, turns.length))}
            onMouseLeave={() => setHoverIdx(null)}
            onClick={(e) => onSelectTurn?.(turns[columnIndex(e, turns.length)].turn)}
          />
        </svg>

        {hovered && (
          <ClampedChartHud
            containerRef={plotContainerRef}
            anchorXRatio={hovXRatio}
            anchorYRatio={hovYRatio}
          >
            <div
              className="chart-hud-title"
              style={{
                display: "flex",
                alignItems: "center",
                justifyContent: "space-between",
                gap: 6,
              }}
            >
              <span>
                回合 #{hovered.turn + 1}
                {hovered.user_turn !== null ? ` (U${hovered.user_turn})` : ""}
              </span>
              {hoveredComp && (
                <span
                  style={{
                    fontSize: 10,
                    padding: "0.5px 5px",
                    borderRadius: 4,
                    background: "rgba(8, 51, 68, 0.95)",
                    border: "1px solid #22d3ee",
                    color: "#67e8f9",
                  }}
                >
                  上下文压缩
                </span>
              )}
            </div>
            {hovered.model && (
              <div className="chart-hud-sub">{hovered.model}</div>
            )}
            <div className="chart-hud-row">
              <span>缓存读 / 写</span>
              <strong>
                {compactTelemetryNum(hovered.cache_read)} /{" "}
                {compactTelemetryNum(hovered.cache_write)}
              </strong>
            </div>
            <div className="chart-hud-row">
              <span>输入 / 输出</span>
              <strong>
                {compactTelemetryNum(hovered.input_tokens)} /{" "}
                {compactTelemetryNum(hovered.output_tokens)}
              </strong>
            </div>
            {hoveredChr !== null && (
              <div className="chart-hud-row">
                <span>缓存命中率</span>
                <strong style={{ color: "#fde047" }}>
                  {hoveredChr.toFixed(1)}%
                </strong>
              </div>
            )}
            {(hovered.duration_ms !== null ||
              hovered.tool_calls > 0 ||
              hovered.errors > 0) && (
              <div className="chart-hud-sub">
                {[
                  hovered.duration_ms !== null
                    ? `${(hovered.duration_ms / 1000).toFixed(1)}s`
                    : "",
                  hovered.tool_calls > 0 ? `工具 ${hovered.tool_calls}` : "",
                  hovered.errors > 0 ? `报错 ${hovered.errors}` : "",
                ]
                  .filter(Boolean)
                  .join("  ")}
              </div>
            )}
          </ClampedChartHud>
        )}
      </div>
    </div>
  );
}

/**
 * 2D Time-Series / Session Trend Line & Area Chart with Right-Aligned P50/P90 Quantiles & Zero Header Duplication.
 */
export function SessionTrendChart({
  title,
  points,
  unit = "",
  color = "#3b82f6",
  formatValue,
  height = 208,
  maxTicks,
  onSelectIndex,
}: {
  title: string;
  points: {
    label: string;
    value: number;
    sub?: string;
    title?: string;
    marker?: "error" | "compaction" | null;
    pointColor?: string;
  }[];
  unit?: string;
  color?: string;
  formatValue?: (v: number) => string;
  height?: number;
  maxTicks?: number;
  onSelectIndex?: (idx: number) => void;
}) {
  const linePts: LineSeriesPoint[] = useMemo(
    () =>
      points.map((p, i) => ({
        xLabel: p.label || `#${i + 1}`,
        title: p.title || p.label || `#${i + 1}`,
        subtitle: p.sub,
        y1: p.value,
        marker: p.marker,
        pointColor: p.pointColor,
      })),
    [points],
  );

  const percentiles = useMemo(
    () => computePercentileOverlay(points.map((p) => p.value)),
    [points],
  );

  const resolvedFormat = useMemo(() => {
    if (formatValue) return formatValue;
    if (unit === "USD" || unit === "$") {
      return (v: number) =>
        !Number.isFinite(v)
          ? "-"
          : Math.abs(v) < 1
            ? `$${v.toFixed(2)}`
            : `$${compactTelemetryNum(v)}`;
    }
    return undefined;
  }, [formatValue, unit]);

  return (
    <MultiSeriesLineChart
      title={title}
      points={linePts}
      primary={{
        label: title,
        color,
        unit: unit === "USD" || unit === "$" ? undefined : unit,
        format: resolvedFormat,
      }}
      showMedian
      percentiles={percentiles}
      height={height}
      maxTicks={maxTicks}
      onSelectIndex={onSelectIndex}
    />
  );
}

const CORR_AXES: {
  key: string;
  label: string;
  shortLabel: string;
  get: (e: ReportEnvelopeDto) => number | null;
}[] = [
  { key: "tcer", label: "TCER", shortLabel: "TCER", get: (e) => e.report.tcer },
  {
    key: "cost",
    label: "成本 ($)",
    shortLabel: "成本",
    get: (e) => e.metering_badge.kind === "unmetered" ? null : e.raw_values.cost,
  },
  {
    key: "chr",
    label: "缓存命中率 (%)",
    shortLabel: "缓存率",
    get: (e) => (e.report.chr !== null ? e.report.chr * 100 : null),
  },
  {
    key: "churn",
    label: "自返工率 (%)",
    shortLabel: "返工率",
    get: (e) =>
      e.report.churn_ratio !== null ? e.report.churn_ratio * 100 : null,
  },
  {
    key: "rbw",
    label: "先读后写率 (%)",
    shortLabel: "读后写",
    get: (e) =>
      e.report.read_before_write !== null
        ? e.report.read_before_write * 100
        : null,
  },
  {
    key: "err",
    label: "工具错误率 (%)",
    shortLabel: "错误率",
    get: (e) =>
      e.report.tool_error_rate !== null ? e.report.tool_error_rate * 100 : null,
  },
];

function pearson(xs: number[], ys: number[]): number | null {
  const n = xs.length;
  if (n < 3) return null;
  const mx = xs.reduce((a, b) => a + b, 0) / n;
  const my = ys.reduce((a, b) => a + b, 0) / n;
  let num = 0;
  let dx = 0;
  let dy = 0;
  for (let i = 0; i < n; i++) {
    const a = xs[i] - mx;
    const b = ys[i] - my;
    num += a * b;
    dx += a * a;
    dy += b * b;
  }
  const den = Math.sqrt(dx * dy);
  return den < 1e-12 ? null : num / den;
}

/**
 * Interactive Pearson Correlation Heatmap + Linked 2D Quadrant Bubble Scatter Drill-Down.
 */
export function CorrelationMatrixChart({
  sessions,
  onSelectSession,
}: {
  sessions: ReportEnvelopeDto[];
  onSelectSession?: (sessionIndex: number) => void;
}) {
  const [pair, setPair] = useState<[string, string]>(["cost", "tcer"]);

  const matrix = useMemo(() => {
    const res: Record<string, Record<string, number | null>> = {};
    for (const a of CORR_AXES) {
      res[a.key] = {};
      for (const b of CORR_AXES) {
        const xs: number[] = [];
        const ys: number[] = [];
        for (const s of sessions) {
          const va = a.get(s);
          const vb = b.get(s);
          if (
            va !== null &&
            vb !== null &&
            Number.isFinite(va) &&
            Number.isFinite(vb)
          ) {
            xs.push(va);
            ys.push(vb);
          }
        }
        res[a.key][b.key] = pearson(xs, ys);
      }
    }
    return res;
  }, [sessions]);

  const xAxis = CORR_AXES.find((a) => a.key === pair[0]) ?? CORR_AXES[1];
  const yAxis = CORR_AXES.find((a) => a.key === pair[1]) ?? CORR_AXES[0];
  const xLabel = xAxis.label;
  const yLabel = yAxis.label;
  const rVal = matrix[yAxis.key]?.[xAxis.key] ?? null;

  const scatterPts = useMemo(() => {
    const pts: {
      origIdx: number;
      x: number;
      y: number;
      tokens: number;
      anomaly: boolean;
      label: string;
      sub: string;
    }[] = [];
    sessions.forEach((s, idx) => {
      const vx = xAxis.get(s);
      const vy = yAxis.get(s);
      if (
        vx !== null &&
        vy !== null &&
        Number.isFinite(vx) &&
        Number.isFinite(vy)
      ) {
        const u = s.report.usage;
        const totTok =
          u.input_tokens +
          u.cache_creation_input_tokens +
          u.cache_read_input_tokens +
          u.output_tokens;
        const hasAnom =
          (s.economics?.anomaly_flags?.length ?? 0) > 0 ||
          (s.report.tool_error_rate ?? 0) > 0.15 ||
          (s.report.churn_ratio ?? 0) > 0.35;
        pts.push({
          origIdx: idx,
          x: vx,
          y: vy,
          tokens: totTok,
          anomaly: hasAnom,
          label: s.report.meta.title || `#${idx + 1}`,
          sub: `${meteredText(s, "cost")}  净增 ${netLinesText(s)}`,
        });
      }
    });
    return pts;
  }, [sessions, xAxis, yAxis]);

  if (sessions.length < 3) {
    return (
      <div
        className="card"
        style={{ color: "var(--fg-secondary)", fontSize: 12 }}
      >
        相关性矩阵需至少 3 个会话样本（当前 {sessions.length}）
      </div>
    );
  }

  return (
    <div
      style={{
        display: "grid",
        gridTemplateColumns: "repeat(auto-fit, minmax(410px, 1fr))",
        gap: 14,
      }}
    >
      <div className="card">
        <div className="card-header">
          <h3 className="card-title">相关性矩阵</h3>
          <span style={{ fontSize: 11, color: "var(--fg-muted)" }}>
            点击单元格联动右侧象限散点
          </span>
        </div>
        <div className="data-table-wrap">
          <table
            className="data-table"
            style={{ fontSize: 11.5, tableLayout: "fixed" }}
          >
            <thead>
              <tr>
                <th style={{ padding: "7px 8px", width: 64 }}>指标</th>
                {CORR_AXES.map((a) => (
                  <th
                    key={a.key}
                    className="num"
                    title={a.label}
                    style={{ padding: "7px 6px" }}
                  >
                    {a.shortLabel}
                  </th>
                ))}
              </tr>
            </thead>
            <tbody>
              {CORR_AXES.map((row) => (
                <tr key={row.key}>
                  <td
                    style={{
                      fontWeight: 600,
                      padding: "7px 8px",
                      whiteSpace: "nowrap",
                    }}
                    title={row.label}
                  >
                    {row.shortLabel}
                  </td>
                  {CORR_AXES.map((col) => {
                    const r = matrix[row.key]?.[col.key];
                    const selected =
                      pair[0] === col.key && pair[1] === row.key;
                    const bg =
                      r === null || r === undefined
                        ? "transparent"
                        : r >= 0
                          ? `rgba(59, 130, 246, ${(Math.abs(r) * 0.5).toFixed(2)})`
                          : `rgba(245, 158, 11, ${(Math.abs(r) * 0.5).toFixed(2)})`;
                    return (
                      <td
                        key={col.key}
                        className="num"
                        title={
                          row.key !== col.key
                            ? `点击查看 ${col.label} vs ${row.label} 散点分布`
                            : undefined
                        }
                        onClick={() => {
                          if (row.key !== col.key) {
                            setPair([col.key, row.key]);
                          }
                        }}
                        style={{
                          padding: "7px 6px",
                          background: bg,
                          cursor: row.key !== col.key ? "pointer" : "default",
                          outline: selected ? "1.5px solid #ffffff" : "none",
                        }}
                      >
                        {r === null || r === undefined ? "-" : r.toFixed(2)}
                      </td>
                    );
                  })}
                </tr>
              ))}
            </tbody>
          </table>
        </div>
      </div>

      <BubbleScatterChart
        title={`${xLabel} vs ${yLabel}${rVal !== null ? ` (r = ${rVal.toFixed(2)})` : ""}`}
        xLabel={xLabel}
        yLabel={yLabel}
        points={scatterPts.map((p) => ({
          x: p.x,
          y: p.y,
          tokens: p.tokens,
          anomaly: p.anomaly,
          label: p.label,
          sub: p.sub,
        }))}
        onSelectPoint={
          onSelectSession
            ? (ptIdx) => {
                const target = scatterPts[ptIdx];
                if (target) onSelectSession(target.origIdx);
              }
            : undefined
        }
      />
    </div>
  );
}

export interface ScatterPointItem {
  x: number;
  y: number;
  size?: number;
  tokens?: number;
  label: string;
  sub?: string;
  tone?: string;
  anomaly?: boolean;
  hasAnomaly?: boolean;
}

function shortAxisTag(axisLabel: string): string {
  const clean = axisLabel.replace(/\s*\([^)]*\)\s*/g, "").trim();
  return clean.length > 5 ? clean.slice(0, 5) : clean || "指标";
}

function deriveQuadrantLabels(xLabel: string, yLabel: string): {
  topLeft: string;
  topRight: string;
  bottomLeft: string;
  bottomRight: string;
} {
  const isCostX = /成本|费用|支出|\$|USD/i.test(xLabel);
  const isOutputY = /TCER|产出|净增|回报|行数/i.test(yLabel);
  if (isCostX && isOutputY) {
    return {
      topLeft: "低成本 / 高产出",
      topRight: "高投入 / 高产出",
      bottomLeft: "低投入 / 低产出",
      bottomRight: "高成本 / 低产出",
    };
  }
  const sx = shortAxisTag(xLabel);
  const sy = shortAxisTag(yLabel);
  return {
    topLeft: `低${sx} / 高${sy}`,
    topRight: `高${sx} / 高${sy}`,
    bottomLeft: `低${sx} / 低${sy}`,
    bottomRight: `高${sx} / 低${sy}`,
  };
}

/**
 * Shared 2D Bubble / Scatter Plot with P50 x P50 Quadrant Crosshairs, Token-Scaled Radii, Anomaly Rings & Click Drill-Down.
 */
export function BubbleScatterChart({
  title,
  xLabel,
  yLabel,
  points,
  showQuadrants = true,
  quadrantLabels,
  xFormat = compactTelemetryNum,
  yFormat = compactTelemetryNum,
  onSelectPoint,
}: {
  title: string;
  xLabel: string;
  yLabel: string;
  points: ScatterPointItem[];
  showQuadrants?: boolean;
  quadrantLabels?: {
    topLeft?: string;
    topRight?: string;
    bottomLeft?: string;
    bottomRight?: string;
  };
  xFormat?: (v: number) => string;
  yFormat?: (v: number) => string;
  onSelectPoint?: (index: number) => void;
}) {
  const [hover, setHover] = useState<number | null>(null);
  const plotContainerRef = useRef<HTMLDivElement | null>(null);

  if (points.length === 0) {
    return (
      <div className="card" style={{ color: "var(--fg-secondary)" }}>
        {title}：暂无散点数据
      </div>
    );
  }

  const xs = points.map((p) => (Number.isFinite(p.x) ? p.x : 0));
  const ys = points.map((p) => (Number.isFinite(p.y) ? p.y : 0));
  const rawMinX = minimum(xs);
  const rawMaxX = maximum(xs);
  const spanX =
    rawMaxX === rawMinX
      ? Math.max(1, Math.abs(rawMaxX) * 0.25)
      : rawMaxX - rawMinX;
  const minX = rawMinX - spanX * 0.18;
  const maxX = rawMaxX + spanX * 0.2;

  const rawMinY = minimum(ys);
  const rawMaxY = maximum(ys);
  const spanY =
    rawMaxY === rawMinY
      ? Math.max(1, Math.abs(rawMaxY) * 0.25)
      : rawMaxY - rawMinY;
  const minY = rawMinY - spanY * 0.2;
  const maxY = rawMaxY + spanY * 0.22;

  const sortedX = [...xs].sort((a, b) => a - b);
  const sortedY = [...ys].sort((a, b) => a - b);
  const medX = computeQuantile(sortedX, 0.5);
  const medY = computeQuantile(sortedY, 0.5);
  const drawQuadrants = showQuadrants && points.length >= 3;

  const hasTokenField = points.some(
    (p) => typeof p.tokens === "number" && p.tokens > 0,
  );
  const maxTokenVal = hasTokenField
    ? points.reduce((m, p) => Math.max(m, p.tokens ?? 0), 1)
    : 1;
  const maxRawSize = points.reduce((m, p) => Math.max(m, p.size ?? 0), 0);
  const sizeIsVolume = !hasTokenField && maxRawSize > 32;
  const hasAnyAnomaly = points.some((p) => Boolean(p.anomaly || p.hasAnomaly));

  const W = 820;
  const H = 246;
  const padL = 58;
  const padR = 26;
  const padT = 18;
  const padB = 34;
  const plotW = W - padL - padR;
  const plotH = H - padT - padB;

  const xToSvg = (v: number) =>
    padL + ((v - minX) / Math.max(1e-9, maxX - minX)) * plotW;
  const yToSvg = (v: number) =>
    padT + plotH - ((v - minY) / Math.max(1e-9, maxY - minY)) * plotH;

  const showDirectLabels = points.length <= 8;

  const placed = points.map((p) => {
    const cx = xToSvg(Number.isFinite(p.x) ? p.x : 0);
    const cy = yToSvg(Number.isFinite(p.y) ? p.y : 0);
    let r = 6.5;
    if (hasTokenField && typeof p.tokens === "number") {
      r = 5.0 + Math.sqrt(Math.max(0, p.tokens) / maxTokenVal) * 10.2;
    } else if (sizeIsVolume && typeof p.size === "number") {
      r = 5.0 + Math.sqrt(Math.max(0, p.size) / Math.max(1, maxRawSize)) * 10.2;
    } else if (typeof p.size === "number") {
      r = Math.max(4.8, Math.min(17, p.size));
    }
    const isAnom = Boolean(p.anomaly || p.hasAnomaly);
    const anchorLeft = cx > padL + plotW * 0.66;
    return { cx, cy, r, isAnom, anchorLeft, dyOffset: 3.5 };
  });

  for (let i = 1; i < placed.length; i++) {
    for (let j = 0; j < i; j++) {
      if (
        Math.abs(placed[i].cx - placed[j].cx) < 155 &&
        Math.abs(
          placed[i].cy +
            placed[i].dyOffset -
            (placed[j].cy + placed[j].dyOffset),
        ) < 14
      ) {
        placed[i].dyOffset = placed[j].dyOffset <= 0 ? 15 : -9;
      }
    }
  }

  const autoQ = deriveQuadrantLabels(xLabel, yLabel);
  const qLabels = {
    topLeft: quadrantLabels?.topLeft ?? autoQ.topLeft,
    topRight: quadrantLabels?.topRight ?? autoQ.topRight,
    bottomLeft: quadrantLabels?.bottomLeft ?? autoQ.bottomLeft,
    bottomRight: quadrantLabels?.bottomRight ?? autoQ.bottomRight,
  };

  const qx = xToSvg(medX);
  const qy = yToSvg(medY);

  const hovPt = hover !== null ? points[hover] : null;
  const hovPlaced = hover !== null ? placed[hover] : null;
  const hovXRatio = hovPlaced ? hovPlaced.cx / W : 0.5;
  const hovYRatio = hovPlaced ? hovPlaced.cy / H : 0.2;
  const anomalyCount = placed.filter((p) => p.isAnom).length;
  const scatterSrSummary = `${stripMiddleDots(title)}，共 ${points.length} 个散点，横轴 ${xLabel} 范围 ${xFormat(rawMinX)} 至 ${xFormat(rawMaxX)}，纵轴 ${yLabel} 范围 ${yFormat(rawMinY)} 至 ${yFormat(rawMaxY)}${anomalyCount > 0 ? `，其中 ${anomalyCount} 个触发异常信号` : ""}`;

  return (
    <div className="card">
      <div className="card-header" style={{ marginBottom: 8 }}>
        <h3 className="card-title">{stripMiddleDots(title)}</h3>
        <div className="chart-legend-inline" style={{ fontSize: 11 }}>
          {drawQuadrants && (
            <span className="tcer-num" style={{ color: "var(--fg-muted)" }}>
              P50 象限 ({xFormat(medX)}, {yFormat(medY)})
            </span>
          )}
          {(hasTokenField || sizeIsVolume) && (
            <span style={{ color: "var(--fg-muted)" }}>气泡 = Token 规模</span>
          )}
          {hasAnyAnomaly && (
            <span className="chart-legend-item" style={{ color: "#fca5a5" }}>
              <span
                style={{
                  width: 8,
                  height: 8,
                  borderRadius: "50%",
                  border: "1.4px dashed #f87171",
                  display: "inline-block",
                }}
              />
              异常信号
            </span>
          )}
        </div>
      </div>

      <div ref={plotContainerRef} style={{ position: "relative" }}>
        <div className="sr-only">{scatterSrSummary}</div>
        <svg
          viewBox={`0 0 ${W} ${H}`}
          style={{ width: "100%", maxHeight: 256, display: "block" }}
        >
          <rect
            x={padL}
            y={padT}
            width={plotW}
            height={plotH}
            rx={4}
            fill="rgba(10, 12, 16, 0.45)"
            stroke="rgba(255,255,255,0.065)"
          />

          {[0.25, 0.5, 0.75].map((f) => {
            const gy = padT + plotH * (1 - f);
            const gx = padL + plotW * f;
            return (
              <g key={f}>
                <line
                  x1={padL}
                  x2={padL + plotW}
                  y1={gy}
                  y2={gy}
                  stroke="rgba(255,255,255,0.04)"
                  strokeDasharray="3 3"
                />
                <line
                  x1={gx}
                  x2={gx}
                  y1={padT}
                  y2={padT + plotH}
                  stroke="rgba(255,255,255,0.04)"
                  strokeDasharray="3 3"
                />
                <text
                  x={padL - 8}
                  y={gy + 3.5}
                  textAnchor="end"
                  fill="#687282"
                  fontSize={10}
                  style={{ fontVariantNumeric: "tabular-nums" }}
                >
                  {yFormat(minY + (maxY - minY) * f)}
                </text>
                <text
                  x={gx}
                  y={padT + plotH + 13}
                  textAnchor="middle"
                  fill="#687282"
                  fontSize={9.5}
                  style={{ fontVariantNumeric: "tabular-nums" }}
                >
                  {xFormat(minX + (maxX - minX) * f)}
                </text>
              </g>
            );
          })}

          {/* P50 x P50 Dashed Quadrant Reference Lines + Corner Labels */}
          {drawQuadrants && (
            <g pointerEvents="none">
              <line
                x1={qx}
                x2={qx}
                y1={padT}
                y2={padT + plotH}
                stroke="rgba(148, 163, 184, 0.45)"
                strokeDasharray="4 4"
                strokeWidth={1.15}
              />
              <line
                x1={padL}
                x2={padL + plotW}
                y1={qy}
                y2={qy}
                stroke="rgba(148, 163, 184, 0.45)"
                strokeDasharray="4 4"
                strokeWidth={1.15}
              />
              <text
                x={padL + 8}
                y={padT + 13}
                textAnchor="start"
                fill="rgba(110, 231, 183, 0.65)"
                fontSize={9.5}
                fontWeight={500}
              >
                {qLabels.topLeft}
              </text>
              <text
                x={padL + plotW - 8}
                y={padT + 13}
                textAnchor="end"
                fill="rgba(147, 197, 253, 0.65)"
                fontSize={9.5}
                fontWeight={500}
              >
                {qLabels.topRight}
              </text>
              <text
                x={padL + 8}
                y={padT + plotH - 6}
                textAnchor="start"
                fill="rgba(148, 163, 184, 0.62)"
                fontSize={9.5}
                fontWeight={500}
              >
                {qLabels.bottomLeft}
              </text>
              <text
                x={padL + plotW - 8}
                y={padT + plotH - 6}
                textAnchor="end"
                fill="rgba(252, 211, 77, 0.68)"
                fontSize={9.5}
                fontWeight={500}
              >
                {qLabels.bottomRight}
              </text>
            </g>
          )}

          <text
            x={padL + plotW / 2}
            y={H - 4}
            textAnchor="middle"
            fill="#8b95a5"
            fontSize={10.5}
          >
            {xLabel}
          </text>
          <text
            x={14}
            y={padT + plotH / 2}
            textAnchor="middle"
            fill="#8b95a5"
            fontSize={10.5}
            transform={`rotate(-90 14 ${padT + plotH / 2})`}
          >
            {yLabel}
          </text>

          {points.map((p, idx) => {
            const { cx, cy, r, isAnom, anchorLeft, dyOffset } = placed[idx];
            const isHov = hover === idx;
            const shortLbl = shortAxisLabel(p.label, idx, 16);
            const fillTone = p.tone || (isAnom ? "#f59e0b" : "#3b82f6");
            const effR = isHov ? r + 2.2 : r;
            return (
              <g
                key={`${p.label}-${idx}`}
                style={{ cursor: onSelectPoint ? "pointer" : "crosshair" }}
                onMouseEnter={() => setHover(idx)}
                onMouseLeave={() => setHover(null)}
                onClick={() => onSelectPoint?.(idx)}
              >
                {isAnom && (
                  <circle
                    cx={cx}
                    cy={cy}
                    r={effR + 3.2}
                    fill="none"
                    stroke="#f87171"
                    strokeWidth={isHov ? 1.8 : 1.4}
                    strokeDasharray="3 2"
                  />
                )}
                <circle
                  cx={cx}
                  cy={cy}
                  r={effR}
                  fill={fillTone}
                  fillOpacity={isHov ? 0.92 : 0.72}
                  stroke={
                    isHov ? "#ffffff" : isAnom ? "#fcd34d" : "#93c5fd"
                  }
                  strokeWidth={isHov ? 1.9 : 1.05}
                />
                {showDirectLabels && (
                  <text
                    x={anchorLeft ? cx - effR - 6 : cx + effR + 6}
                    y={cy + dyOffset}
                    textAnchor={anchorLeft ? "end" : "start"}
                    fill="#edf0f5"
                    fontSize={10}
                    fontWeight={500}
                  >
                    {shortLbl}
                  </text>
                )}
              </g>
            );
          })}
        </svg>

        {hovPt && hovPlaced && (
          <ClampedChartHud
            containerRef={plotContainerRef}
            anchorXRatio={hovXRatio}
            anchorYRatio={hovYRatio}
          >
            <div className="chart-hud-title">
              {stripMiddleDots(hovPt.label)}
            </div>
            {hovPt.sub && (
              <div className="chart-hud-sub">{stripMiddleDots(hovPt.sub)}</div>
            )}
            <div className="chart-hud-row">
              <span>{xLabel}</span>
              <strong>{xFormat(hovPt.x)}</strong>
            </div>
            <div className="chart-hud-row">
              <span>{yLabel}</span>
              <strong>{yFormat(hovPt.y)}</strong>
            </div>
            {typeof hovPt.tokens === "number" && hovPt.tokens > 0 && (
              <div className="chart-hud-row">
                <span>总 Token</span>
                <strong>{compactTelemetryNum(hovPt.tokens)}</strong>
              </div>
            )}
            {(hovPlaced.isAnom || onSelectPoint) && (
              <div className="chart-hud-sub" style={{ color: hovPlaced.isAnom ? "#fca5a5" : undefined }}>
                {[
                  hovPlaced.isAnom ? "触发异常诊断信号" : "",
                  onSelectPoint ? "点击定位该会话" : "",
                ]
                  .filter(Boolean)
                  .join("  ")}
              </div>
            )}
          </ClampedChartHud>
        )}
      </div>
    </div>
  );
}

export interface ActivityRhythmInput {
  n_sessions?: number;
  task_type_dist?: [string, number][];
  top_tools?: [string, number][];
  time_of_day?: [string, number][];
  size_dist?: [string, number][];
  peak_hours?: [number, number][];
  total_net_loc?: number;
  total_tool_calls?: number;
}

const TASK_TYPE_CN: Record<string, string> = {
  code_creation: "代码创作",
  code_maintenance: "代码维护",
  non_coding: "非编码",
  debugging: "故障排查",
  unknown: "常规会话",
};

const CANONICAL_PERIODS: { key: string; match: string; color: string }[] = [
  { key: "凌晨 (0–6)", match: "凌晨", color: "#64748b" },
  { key: "上午 (6–12)", match: "上午", color: "#38bdf8" },
  { key: "下午 (12–18)", match: "下午", color: "#3b82f6" },
  { key: "晚间 (18–24)", match: "晚间", color: "#06b6d4" },
];

const CANONICAL_SCALES: { key: string; match: string; color: string }[] = [
  { key: "小 (<100 行)", match: "小", color: "#60a5fa" },
  { key: "中 (100–1k 行)", match: "中", color: "#10b981" },
  { key: "大 (>1k 行)", match: "大", color: "#f59e0b" },
];

const TASK_COLORS = ["#3b82f6", "#10b981", "#f59e0b", "#06b6d4", "#94a3b8"];

function RhythmDistColumn({
  heading,
  unitSuffix,
  items,
  extraTop,
}: {
  heading: string;
  unitSuffix: string;
  items: { label: string; count: number; color: string }[];
  extraTop?: React.ReactNode;
}) {
  const total = items.reduce((acc, it) => acc + Math.max(0, it.count), 0);

  return (
    <div
      style={{
        display: "flex",
        flexDirection: "column",
        gap: 8,
        padding: "10px 12px",
        borderRadius: 7,
        background: "var(--bg-tile)",
      }}
    >
      <div
        style={{
          display: "flex",
          alignItems: "center",
          justifyContent: "space-between",
          fontSize: 11.5,
          fontWeight: 600,
          color: "var(--fg-secondary)",
        }}
      >
        <span>{heading}</span>
        <span
          className="tcer-num"
          style={{ fontSize: 11, fontWeight: 500, color: "var(--fg-muted)" }}
        >
          共 {compactTelemetryNum(total)} {unitSuffix}
        </span>
      </div>

      {extraTop}

      <div className="token-comp-bar" style={{ height: 7 }}>
        {total > 0 ? (
          items
            .filter((it) => it.count > 0)
            .map((it) => (
              <div
                key={it.label}
                title={`${it.label}: ${it.count} (${Math.round((it.count / total) * 100)}%)`}
                style={{
                  width: `${(it.count / total) * 100}%`,
                  background: it.color,
                  minWidth: 3,
                }}
              />
            ))
        ) : (
          <div style={{ width: "100%", background: "rgba(255,255,255,0.04)" }} />
        )}
      </div>

      <div style={{ display: "flex", flexDirection: "column", gap: 5 }}>
        {items.map((it) => {
          const pct = total > 0 ? (it.count / total) * 100 : 0;
          return (
            <div
              key={it.label}
              className="tcer-num"
              style={{
                display: "grid",
                gridTemplateColumns: "minmax(90px, 1.2fr) minmax(48px, 1fr) auto",
                alignItems: "center",
                gap: 8,
                fontSize: 11.5,
              }}
            >
              <span
                style={{
                  display: "inline-flex",
                  alignItems: "center",
                  gap: 6,
                  color: it.count > 0 ? "var(--fg-primary)" : "var(--fg-muted)",
                  overflow: "hidden",
                  textOverflow: "ellipsis",
                  whiteSpace: "nowrap",
                }}
              >
                <span
                  style={{
                    width: 6,
                    height: 6,
                    borderRadius: 2,
                    background: it.color,
                    opacity: it.count > 0 ? 1 : 0.35,
                    flexShrink: 0,
                  }}
                />
                {it.label}
              </span>
              <div className="share-bar-track" style={{ height: 5 }}>
                <div
                  className="share-bar-fill"
                  style={{
                    width: `${pct}%`,
                    background: it.color,
                  }}
                />
              </div>
              <span
                style={{
                  textAlign: "right",
                  minWidth: 64,
                  color:
                    it.count > 0 ? "var(--fg-secondary)" : "var(--fg-muted)",
                }}
              >
                <strong
                  style={{
                    color: it.count > 0 ? "var(--fg-primary)" : "var(--fg-muted)",
                  }}
                >
                  {compactTelemetryNum(it.count)}
                </strong>{" "}
                <small style={{ fontSize: 10.5, color: "var(--fg-muted)" }}>
                  {total > 0 ? `${Math.round(pct)}%` : "0%"}
                </small>
              </span>
            </div>
          );
        })}
      </div>
    </div>
  );
}

/**
 * Compact 3-Column Visual Rhythm Strip for `project.activity_overview`:
 * - 24-Hour Time-of-Day Activity Distribution (with optional 24-slot hourly micro-histogram)
 * - Session Output Scale Distribution (S / M / L LOC tiers)
 * - Task Category Distribution (Creation / Maintenance / Non-Coding)
 */
export function ActivityRhythmStrip({
  overview,
  activity,
  sessions,
  title = "项目活动节律与规模分布",
}: {
  overview?: ActivityRhythmInput | null;
  activity?: ActivityRhythmInput | null;
  sessions?: ReportEnvelopeDto[];
  title?: string;
}) {
  const src = overview ?? activity ?? null;

  // Optional 24-hour fine histogram derived from `peak_hours` or `sessions[].report.usage.turn_stats[].ts`
  const hourlyBins = useMemo(() => {
    const bins = new Array<number>(24).fill(0);
    let hasAny = false;
    if (src?.peak_hours && src.peak_hours.length > 0) {
      for (const [hr, cnt] of src.peak_hours) {
        if (hr >= 0 && hr < 24 && cnt > 0) {
          bins[hr] += cnt;
          hasAny = true;
        }
      }
    } else if (sessions && sessions.length > 0) {
      for (const s of sessions) {
        let recordedTurnTs = false;
        for (const ts of s.report.usage.turn_stats) {
          if (ts.ts && ts.ts > 0) {
            const h = new Date(ts.ts).getHours();
            if (h >= 0 && h < 24) {
              bins[h] += 1;
              hasAny = true;
              recordedTurnTs = true;
            }
          }
        }
        if (!recordedTurnTs && s.report.usage.started_at) {
          const h = new Date(s.report.usage.started_at).getHours();
          if (h >= 0 && h < 24) {
            bins[h] += 1;
            hasAny = true;
          }
        }
      }
    }
    return hasAny ? bins : null;
  }, [src?.peak_hours, sessions]);

  const periodItems = useMemo(() => {
    const rawTod = (src as Record<string, unknown> | null)?.time_of_day as
      | [string, number][]
      | undefined;
    return CANONICAL_PERIODS.map((p) => {
      let count = 0;
      if (Array.isArray(rawTod) && rawTod.length > 0) {
        for (const [lbl, cnt] of rawTod) {
          if (String(lbl).includes(p.match)) count += Number(cnt) || 0;
        }
      } else if (hourlyBins) {
        const range =
          p.match === "凌晨"
            ? [0, 5]
            : p.match === "上午"
              ? [6, 11]
              : p.match === "下午"
                ? [12, 17]
                : [18, 23];
        for (let h = range[0]; h <= range[1]; h++) count += hourlyBins[h];
      }
      return { label: p.key, count, color: p.color };
    });
  }, [src, hourlyBins]);

  const scaleItems = useMemo(() => {
    const rawSize = (src as Record<string, unknown> | null)?.size_dist as
      | [string, number][]
      | undefined;
    return CANONICAL_SCALES.map((sc) => {
      let count = 0;
      if (Array.isArray(rawSize) && rawSize.length > 0) {
        for (const [lbl, cnt] of rawSize) {
          if (String(lbl).startsWith(sc.match)) count += Number(cnt) || 0;
        }
      } else if (sessions && sessions.length > 0) {
        for (const s of sessions) {
          const nl = s.report.net_loc ?? 0;
          if (sc.match === "小" && nl >= 0 && nl < 100) count += 1;
          else if (sc.match === "中" && nl >= 100 && nl < 1000) count += 1;
          else if (sc.match === "大" && nl >= 1000) count += 1;
        }
      }
      return { label: sc.key, count, color: sc.color };
    });
  }, [src, sessions]);

  const taskItems = useMemo(() => {
    const rawTasks = src?.task_type_dist ?? [];
    const merged = new Map<string, number>();
    for (const [rawKey, cnt] of rawTasks) {
      const k = String(rawKey).trim();
      const cn = TASK_TYPE_CN[k] ?? stripMiddleDots(k);
      merged.set(cn, (merged.get(cn) ?? 0) + (Number(cnt) || 0));
    }
    if (merged.size === 0 && sessions && sessions.length > 0) {
      for (const s of sessions) {
        const cat = s.economics?.inferred_task_category || "unknown";
        const cn = TASK_TYPE_CN[cat] ?? stripMiddleDots(cat);
        merged.set(cn, (merged.get(cn) ?? 0) + 1);
      }
    }
    return Array.from(merged.entries())
      .sort((a, b) => b[1] - a[1])
      .map(([label, count], idx) => ({
        label,
        count,
        color: TASK_COLORS[idx % TASK_COLORS.length],
      }));
  }, [src?.task_type_dist, sessions]);

  if (!src && (!sessions || sessions.length === 0)) return null;

  const nSessions = src?.n_sessions ?? sessions?.length ?? 0;
  const totalTools = (src as Record<string, unknown> | null)
    ?.total_tool_calls as number | undefined;
  const totalLoc = (src as Record<string, unknown> | null)?.total_net_loc as
    | number
    | undefined;
  const maxHourVal = hourlyBins ? Math.max(1, ...hourlyBins) : 1;

  return (
    <div className="card">
      <div className="card-header" style={{ marginBottom: 10 }}>
        <h3 className="card-title">{title}</h3>
        <div
          className="chart-legend-inline tcer-num"
          style={{ fontSize: 11.5, color: "var(--fg-muted)" }}
        >
          <span>{nSessions} 个会话</span>
          {typeof totalTools === "number" && totalTools > 0 && (
            <span>工具调用 {compactTelemetryNum(totalTools)} 次</span>
          )}
          {typeof totalLoc === "number" && totalLoc !== 0 && (
            <span>
              累计净增 {totalLoc > 0 ? "+" : ""}
              {compactTelemetryNum(totalLoc)} 行
            </span>
          )}
        </div>
      </div>

      <div
        style={{
          display: "grid",
          gridTemplateColumns: "repeat(auto-fit, minmax(226px, 1fr))",
          gap: 12,
        }}
      >
        <RhythmDistColumn
          heading="24 小时活跃时段"
          unitSuffix="回合"
          items={periodItems}
          extraTop={
            hourlyBins ? (
              <div
                style={{
                  display: "flex",
                  alignItems: "flex-end",
                  gap: 2,
                  height: 22,
                  padding: "2px 0",
                }}
                aria-label="24 小时分布"
              >
                {hourlyBins.map((v, hr) => {
                  const pct = v > 0 ? Math.max(16, Math.sqrt(v / maxHourVal) * 100) : 0;
                  const c =
                    hr < 6
                      ? "#64748b"
                      : hr < 12
                        ? "#38bdf8"
                        : hr < 18
                          ? "#3b82f6"
                          : "#06b6d4";
                  return (
                    <div
                      key={hr}
                      title={`${String(hr).padStart(2, "0")}:00–${String(hr).padStart(2, "0")}:59  活跃 ${v} 回合`}
                      style={{
                        flex: 1,
                        height: "100%",
                        display: "flex",
                        alignItems: "flex-end",
                      }}
                    >
                      <div
                        style={{
                          width: "100%",
                          height: v > 0 ? `${pct}%` : 2,
                          borderRadius: 1.5,
                          background:
                            v > 0 ? c : "rgba(255, 255, 255, 0.055)",
                        }}
                      />
                    </div>
                  );
                })}
              </div>
            ) : undefined
          }
        />

        <RhythmDistColumn
          heading="会话产出规模"
          unitSuffix="会话"
          items={scaleItems}
        />

        <RhythmDistColumn
          heading="任务形态构成"
          unitSuffix="会话"
          items={
            taskItems.length > 0
              ? taskItems
              : [{ label: "常规会话", count: nSessions, color: "#3b82f6" }]
          }
        />
      </div>
    </div>
  );
}

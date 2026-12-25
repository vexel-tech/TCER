import React, { useMemo, useRef, useState } from "react";
import type { ReportEnvelopeDto, TurnStat } from "./types";

export function compactTelemetryNum(v: number): string {
  if (!Number.isFinite(v)) return "-";
  const abs = Math.abs(v);
  if (abs >= 1_000_000) return `${(v / 1_000_000).toFixed(2)}M`;
  if (abs >= 1_000) return `${(v / 1_000).toFixed(1)}K`;
  if (Number.isInteger(v)) return String(v);
  return abs < 1 ? v.toFixed(2) : v.toFixed(1);
}

function shortAxisLabel(raw: string, fallbackIdx: number): string {
  const s = (raw || "").trim();
  if (!s) return `#${fallbackIdx + 1}`;
  if (/^\d{4}-\d{2}-\d{2}$/.test(s)) return s.slice(5);
  return s.length > 9 ? `${s.slice(0, 8)}…` : s;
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

  if (clean.length < 2) return null;

  const minV = Math.min(...clean);
  const maxV = Math.max(...clean);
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

  if (!buckets || buckets.length < 2) return null;

  const maxV = Math.max(1e-9, ...buckets.map((b) => Math.max(0, b.value)));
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

      <div className="pulse-bars-track" role="region" aria-label={modeLabel || "异常脉冲条"}>
        {buckets.map((b, i) => {
          const v = Math.max(0, b.value);
          // Square-root scale per Langfuse Pulse spec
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
            {hovItem.detail && <small>{hovItem.detail}</small>}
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

/**
 * Interactive 2D Single / Dual-Axis Line & Distribution Chart:
 * - Supports Linear Insights P25–P75 interquartile shaded band + P50 median & P90 tail markers
 * - Supports Segment-colored points & legend
 * - Supports bidirectional hover sync with the table below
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
  emptyText = "暂无序列样本",
  onSelectIndex,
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
  emptyText?: string;
  onSelectIndex?: (idx: number) => void;
}) {
  const [localHoverIdx, setLocalHoverIdx] = useState<number | null>(null);
  const svgRef = useRef<SVGSVGElement | null>(null);
  const gradId = useMemo(
    () => `msl-${Math.random().toString(36).slice(2, 8)}`,
    [],
  );

  const hoverIdx = localHoverIdx ?? externalHoverIdx ?? null;

  const hasSecondary = Boolean(
    secondary &&
      points.some(
        (p) =>
          p.y2 !== undefined && p.y2 !== null && Number.isFinite(p.y2),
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

  const min1 = Math.min(0, ...y1Vals);
  const rawMax1 = Math.max(
    min1 + 1e-6,
    ...y1Vals,
    percentiles ? percentiles.p90 : 0,
    !dualAxis ? Math.max(0, ...y2Vals) : 0,
  );
  const max1 = min1 + (rawMax1 - min1) * 1.13;

  const min2 = hasSecondary && dualAxis ? Math.min(0, ...y2Vals) : min1;
  const rawMax2 =
    hasSecondary && dualAxis ? Math.max(min2 + 1e-6, ...y2Vals) : max1;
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

  const handleMouseMove = (e: React.MouseEvent<SVGSVGElement>) => {
    const el = svgRef.current;
    if (!el || points.length === 0) return;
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
    hoverIdx !== null && hoverIdx >= 0 && hoverIdx < points.length
      ? points[hoverIdx]
      : null;
  const hovX = hovPt && hoverIdx !== null ? xAt(hoverIdx) : 0;
  const hovLeftPct = hovPt && hoverIdx !== null ? (hovX / W) * 100 : 50;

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
          <div className="card-title">{title}</div>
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
            {percentiles ? (
              <>
                <span
                  className="chart-legend-item tcer-num"
                  style={{ color: "var(--fg-muted)" }}
                  title={`四分位区间 P25 ${fmt1(percentiles.p25)} – P75 ${fmt1(percentiles.p75)}`}
                >
                  P50 {fmt1(percentiles.p50)}
                </span>
                <span
                  className="chart-legend-item tcer-num"
                  style={{ color: "#f59e0b" }}
                  title="90% 分位长尾阈值线"
                >
                  P90 {fmt1(percentiles.p90)}
                </span>
              </>
            ) : (
              medianY1 !== null && (
                <span
                  className="chart-legend-item tcer-num"
                  style={{ color: "var(--fg-muted)" }}
                >
                  P50 {fmt1(medianY1)}
                </span>
              )
            )}
          </div>
        </div>
        {headerRight}
      </div>

      <div style={{ position: "relative" }}>
        <svg
          ref={svgRef}
          viewBox={`0 0 ${W} ${H}`}
          style={{
            width: "100%",
            height,
            display: "block",
            cursor: onSelectIndex ? "pointer" : "crosshair",
            userSelect: "none",
          }}
          onMouseMove={handleMouseMove}
          onMouseLeave={() => {
            setLocalHoverIdx(null);
            onHoverIndexChange?.(null);
          }}
          onClick={() => {
            if (hoverIdx !== null && onSelectIndex) {
              onSelectIndex(hoverIdx);
            }
          }}
        >
          <defs>
            <linearGradient id={gradId} x1="0" y1="0" x2="0" y2="1">
              <stop offset="0%" stopColor={primary.color} stopOpacity={0.22} />
              <stop offset="100%" stopColor={primary.color} stopOpacity={0.01} />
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
                >
                  P50
                </text>
              )}
            </g>
          )}

          {/* P90 Long-Tail Threshold Reference Line */}
          {percentiles && percentiles.p90 > percentiles.p50 && (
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
                >
                  P90
                </text>
              )}
            </g>
          )}

          {/* Compaction vertical markers */}
          {points.map((p, i) =>
            p.marker === "compaction" ? (
              <line
                key={`comp-${i}`}
                x1={xAt(i)}
                x2={xAt(i)}
                y1={padT}
                y2={padT + plotH}
                stroke="#22d3ee"
                strokeDasharray="3 3"
                strokeOpacity={0.65}
                strokeWidth={1.2}
              />
            ) : null,
          )}

          {area1 && <path d={area1} fill={`url(#${gradId})`} />}

          {pts1.length > 1 && (
            <path
              d={line1}
              fill="none"
              stroke={primary.color}
              strokeOpacity={segmentLegend && segmentLegend.length > 0 ? 0.55 : 1}
              strokeWidth={1.95}
              strokeLinecap="round"
              strokeLinejoin="round"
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

          {/* X-axis sparse labels */}
          {points.map((p, i) => {
            const stride = Math.max(1, Math.ceil(points.length / 8));
            const showLbl =
              points.length <= 9 ||
              i % stride === 0 ||
              i === points.length - 1;
            if (!showLbl) return null;
            if (
              i !== points.length - 1 &&
              points.length > 9 &&
              points.length - 1 - i < Math.ceil(stride * 0.6)
            ) {
              return null;
            }
            return (
              <text
                key={`xl-${i}`}
                x={xAt(i)}
                y={H - 8}
                textAnchor={
                  i === 0 && points.length > 1
                    ? "start"
                    : i === points.length - 1 && points.length > 1
                      ? "end"
                      : "middle"
                }
                fill="#768194"
                fontSize={10}
                style={{ fontVariantNumeric: "tabular-nums" }}
              >
                {shortAxisLabel(p.xLabel, i)}
              </text>
            );
          })}
        </svg>

        {/* Floating HUD Tooltip inside chart bounds */}
        {hovPt && (
          <div
            className="chart-floating-hud tcer-num"
            style={{
              left:
                hovLeftPct > 56
                  ? undefined
                  : `${Math.max(8, hovLeftPct + 2)}%`,
              right:
                hovLeftPct > 56
                  ? `${Math.max(8, 100 - hovLeftPct + 2)}%`
                  : undefined,
            }}
          >
            <div className="chart-hud-title">{hovPt.title}</div>
            {(hovPt.subtitle || hovPt.segmentLabel) && (
              <div className="chart-hud-sub">
                {[hovPt.segmentLabel, hovPt.subtitle].filter(Boolean).join("  ")}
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
                {line}
              </div>
            ))}
          </div>
        )}
      </div>
    </div>
  );
}

/**
 * Synchronized multi-turn Token Stacked Bar + Error/Compaction Timeline.
 */
export function TurnTimelineChart({
  turns,
  compactionTurns = [],
  onSelectTurn,
}: {
  turns: TurnStat[];
  compactionTurns?: number[];
  onSelectTurn?: (turnIndex: number) => void;
}) {
  const [hoverIdx, setHoverIdx] = useState<number | null>(null);
  const compSet = useMemo(() => new Set(compactionTurns), [compactionTurns]);

  if (!turns || turns.length === 0) {
    return (
      <div className="card" style={{ color: "var(--fg-secondary)" }}>
        无逐回合时间线明细
      </div>
    );
  }

  const maxTok = Math.max(
    1,
    ...turns.map(
      (t) => t.input_tokens + t.cache_write + t.cache_read + t.output_tokens,
    ),
  );

  const W = 880;
  const H = 216;
  const padL = 54;
  const padR = 18;
  const padT = 16;
  const padB = 26;
  const plotW = W - padL - padR;
  const plotH = H - padT - padB;
  const barStep = plotW / Math.max(turns.length, 1);
  const barW = Math.max(3, Math.min(24, barStep * 0.7));

  const hovered = hoverIdx !== null ? turns[hoverIdx] : null;
  const hovLeftPct =
    hoverIdx !== null ? ((padL + hoverIdx * barStep) / W) * 100 : 50;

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
          {compactionTurns.length > 0 && (
            <span className="chart-legend-item">
              <span
                className="chart-legend-dot"
                style={{ background: "#22d3ee" }}
              />
              压缩
            </span>
          )}
        </div>
      </div>

      <div style={{ position: "relative" }}>
        <svg
          viewBox={`0 0 ${W} ${H}`}
          style={{ width: "100%", maxHeight: 230, display: "block" }}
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
              </g>
            );
          })}

          {turns.map((t, i) => {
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
            return (
              <g
                key={`${t.turn}-${i}`}
                style={{ cursor: onSelectTurn ? "pointer" : "default" }}
                onMouseEnter={() => setHoverIdx(i)}
                onMouseLeave={() => setHoverIdx(null)}
                onClick={() => onSelectTurn?.(t.turn)}
              >
                <rect
                  x={padL + i * barStep}
                  y={padT}
                  width={barStep}
                  height={plotH}
                  fill={
                    hoverIdx === i ? "rgba(255,255,255,0.055)" : "transparent"
                  }
                />
                {hCr > 0 && (
                  <rect x={x} y={yCr} width={barW} height={hCr} fill="#10b981" />
                )}
                {hCw > 0 && (
                  <rect x={x} y={yCw} width={barW} height={hCw} fill="#f59e0b" />
                )}
                {hIn > 0 && (
                  <rect x={x} y={yIn} width={barW} height={hIn} fill="#3b82f6" />
                )}
                {hOut > 0 && (
                  <rect x={x} y={yOut} width={barW} height={hOut} fill="#38bdf8" />
                )}
                {t.errors > 0 && (
                  <circle
                    cx={x + barW / 2}
                    cy={Math.max(padT + 5, yOut - 6)}
                    r={3.3}
                    fill="#ef4444"
                  />
                )}
                {isComp && (
                  <line
                    x1={x + barW / 2}
                    x2={x + barW / 2}
                    y1={padT}
                    y2={padT + plotH}
                    stroke="#22d3ee"
                    strokeDasharray="3 3"
                    strokeWidth={1.3}
                  />
                )}
                {(turns.length <= 24 ||
                  i % Math.ceil(turns.length / 14) === 0) && (
                  <text
                    x={x + barW / 2}
                    y={H - 7}
                    textAnchor="middle"
                    fill="#768194"
                    fontSize={10}
                    style={{ fontVariantNumeric: "tabular-nums" }}
                  >
                    #{t.turn + 1}
                  </text>
                )}
              </g>
            );
          })}
        </svg>

        {hovered && (
          <div
            className="chart-floating-hud tcer-num"
            style={{
              left:
                hovLeftPct > 56
                  ? undefined
                  : `${Math.max(8, hovLeftPct + 2)}%`,
              right:
                hovLeftPct > 56
                  ? `${Math.max(8, 100 - hovLeftPct + 2)}%`
                  : undefined,
            }}
          >
            <div className="chart-hud-title">
              回合 #{hovered.turn + 1}
              {hovered.user_turn !== null ? ` (U${hovered.user_turn})` : ""}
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
          </div>
        )}
      </div>
    </div>
  );
}

/**
 * 2D Time-Series / Session Trend Line & Area Chart with Median Reference Line.
 */
export function SessionTrendChart({
  title,
  points,
  unit = "",
  color = "#3b82f6",
  onSelectIndex,
}: {
  title: string;
  points: { label: string; value: number; sub?: string }[];
  unit?: string;
  color?: string;
  onSelectIndex?: (idx: number) => void;
}) {
  const linePts: LineSeriesPoint[] = useMemo(
    () =>
      points.map((p, i) => ({
        xLabel: p.label || `#${i + 1}`,
        title: p.label || `#${i + 1}`,
        subtitle: p.sub,
        y1: p.value,
      })),
    [points],
  );

  return (
    <MultiSeriesLineChart
      title={title}
      points={linePts}
      primary={{
        label: title,
        color,
        unit,
      }}
      showMedian
      height={208}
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
    get: (e) => e.report.cost,
  },
  {
    key: "chr",
    label: "缓存命中率",
    shortLabel: "缓存率",
    get: (e) => (e.report.chr !== null ? e.report.chr * 100 : null),
  },
  {
    key: "churn",
    label: "自返工率",
    shortLabel: "返工率",
    get: (e) =>
      e.report.churn_ratio !== null ? e.report.churn_ratio * 100 : null,
  },
  {
    key: "rbw",
    label: "先读后写率",
    shortLabel: "读后写",
    get: (e) =>
      e.report.read_before_write !== null
        ? e.report.read_before_write * 100
        : null,
  },
  {
    key: "err",
    label: "工具错误率",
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
 * Interactive Pearson Correlation Heatmap + Linked 2D Scatter Drill-Down.
 */
export function CorrelationMatrixChart({
  sessions,
}: {
  sessions: ReportEnvelopeDto[];
}) {
  const [pair, setPair] = useState<[string, string]>(["cost", "tcer"]);

  const matrix = useMemo(() => {
    const res: Record<string, Record<string, number | null>> = {};
    for (const a of CORR_AXES) {
      res[a.key] = {};
      for (const b of CORR_AXES) {
        if (a.key === b.key) {
          res[a.key][b.key] = 1;
          continue;
        }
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
    const pts: { x: number; y: number; label: string }[] = [];
    sessions.forEach((s, idx) => {
      const vx = xAxis.get(s);
      const vy = yAxis.get(s);
      if (
        vx !== null &&
        vy !== null &&
        Number.isFinite(vx) &&
        Number.isFinite(vy)
      ) {
        pts.push({
          x: vx,
          y: vy,
          label: s.report.meta.title || `#${idx + 1}`,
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
          size: 5.5,
          label: p.label,
        }))}
      />
    </div>
  );
}

/**
 * Shared 2D Bubble / Scatter Plot with Constrained Aspect Ratio & Floating Hover HUD.
 */
export function BubbleScatterChart({
  title,
  xLabel,
  yLabel,
  points,
}: {
  title: string;
  xLabel: string;
  yLabel: string;
  points: {
    x: number;
    y: number;
    size?: number;
    label: string;
    tone?: string;
  }[];
}) {
  const [hover, setHover] = useState<number | null>(null);

  if (points.length === 0) {
    return (
      <div className="card" style={{ color: "var(--fg-secondary)" }}>
        {title}：暂无散点数据
      </div>
    );
  }

  const xs = points.map((p) => p.x);
  const ys = points.map((p) => p.y);
  const rawMinX = Math.min(...xs);
  const rawMaxX = Math.max(...xs);
  const spanX = Math.max(1e-6, rawMaxX - rawMinX);
  const minX = rawMinX - spanX * 0.16;
  const maxX = rawMaxX + spanX * 0.18;

  const rawMinY = Math.min(...ys);
  const rawMaxY = Math.max(...ys);
  const spanY = Math.max(1e-6, rawMaxY - rawMinY);
  const minY = rawMinY - spanY * 0.18;
  const maxY = rawMaxY + spanY * 0.2;

  const W = 820;
  const H = 236;
  const padL = 58;
  const padR = 24;
  const padT = 16;
  const padB = 32;
  const plotW = W - padL - padR;
  const plotH = H - padT - padB;

  const showDirectLabels = points.length <= 10;

  const placed = points.map((p) => {
    const cx = padL + ((p.x - minX) / (maxX - minX)) * plotW;
    const cy = padT + plotH - ((p.y - minY) / (maxY - minY)) * plotH;
    const r = Math.max(5, Math.min(16, p.size ?? 6.5));
    const anchorLeft = cx > padL + plotW * 0.66;
    return { cx, cy, r, anchorLeft, dyOffset: 3.5 };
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

  const hovPt = hover !== null ? points[hover] : null;
  const hovLeftPct = hover !== null ? (placed[hover].cx / W) * 100 : 50;

  return (
    <div className="card">
      <div className="card-header" style={{ marginBottom: 8 }}>
        <h3 className="card-title">{title}</h3>
      </div>
      <div style={{ position: "relative" }}>
        <svg
          viewBox={`0 0 ${W} ${H}`}
          style={{ width: "100%", maxHeight: 248, display: "block" }}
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
                  stroke="rgba(255,255,255,0.045)"
                  strokeDasharray="3 3"
                />
                <line
                  x1={gx}
                  x2={gx}
                  y1={padT}
                  y2={padT + plotH}
                  stroke="rgba(255,255,255,0.045)"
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
                  {compactTelemetryNum(minY + (maxY - minY) * f)}
                </text>
                <text
                  x={gx}
                  y={padT + plotH + 13}
                  textAnchor="middle"
                  fill="#687282"
                  fontSize={9.5}
                  style={{ fontVariantNumeric: "tabular-nums" }}
                >
                  {compactTelemetryNum(minX + (maxX - minX) * f)}
                </text>
              </g>
            );
          })}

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
            const { cx, cy, r, anchorLeft, dyOffset } = placed[idx];
            const isHov = hover === idx;
            const shortLbl =
              p.label.length > 14 ? `${p.label.slice(0, 13)}…` : p.label;
            return (
              <g
                key={`${p.label}-${idx}`}
                style={{ cursor: "pointer" }}
                onMouseEnter={() => setHover(idx)}
                onMouseLeave={() => setHover(null)}
              >
                <circle
                  cx={cx}
                  cy={cy}
                  r={isHov ? r + 2.5 : r}
                  fill={p.tone || "#3b82f6"}
                  fillOpacity={isHov ? 0.94 : 0.74}
                  stroke={isHov ? "#ffffff" : "#93c5fd"}
                  strokeWidth={isHov ? 1.8 : 1}
                />
                {showDirectLabels && (
                  <text
                    x={anchorLeft ? cx - r - 6 : cx + r + 6}
                    y={cy + dyOffset}
                    textAnchor={anchorLeft ? "end" : "start"}
                    fill="#edf0f5"
                    fontSize={10.5}
                    fontWeight={500}
                  >
                    {shortLbl}
                  </text>
                )}
              </g>
            );
          })}
        </svg>

        {hovPt && (
          <div
            className="chart-floating-hud tcer-num"
            style={{
              left:
                hovLeftPct > 56
                  ? undefined
                  : `${Math.max(8, hovLeftPct + 2)}%`,
              right:
                hovLeftPct > 56
                  ? `${Math.max(8, 100 - hovLeftPct + 2)}%`
                  : undefined,
            }}
          >
            <div className="chart-hud-title">{hovPt.label}</div>
            <div className="chart-hud-row">
              <span>{xLabel}</span>
              <strong>{compactTelemetryNum(hovPt.x)}</strong>
            </div>
            <div className="chart-hud-row">
              <span>{yLabel}</span>
              <strong>{compactTelemetryNum(hovPt.y)}</strong>
            </div>
          </div>
        )}
      </div>
    </div>
  );
}

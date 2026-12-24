import React, { useMemo, useState } from "react";
import type { ReportEnvelopeDto, TurnStat } from "./types";

function compactNum(v: number): string {
  if (!Number.isFinite(v)) return "-";
  const abs = Math.abs(v);
  if (abs >= 1_000_000) return `${(v / 1_000_000).toFixed(2)}M`;
  if (abs >= 1_000) return `${(v / 1_000).toFixed(1)}K`;
  if (Number.isInteger(v)) return String(v);
  return abs < 1 ? v.toFixed(3) : v.toFixed(2);
}

function shortAxisLabel(raw: string, fallbackIdx: number): string {
  const s = (raw || "").trim();
  if (!s) return `#${fallbackIdx + 1}`;
  if (/^\d{4}-\d{2}-\d{2}$/.test(s)) return s.slice(5);
  return s.length > 9 ? `${s.slice(0, 8)}…` : s;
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
        该会话无逐回合 Token 时间线明细。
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
  const H = 220;
  const padL = 56;
  const padR = 18;
  const padT = 18;
  const padB = 28;
  const plotW = W - padL - padR;
  const plotH = H - padT - padB;
  const barStep = plotW / Math.max(turns.length, 1);
  const barW = Math.max(3, Math.min(26, barStep * 0.72));

  const hovered = hoverIdx !== null ? turns[hoverIdx] : null;

  return (
    <div className="card">
      <div className="card-header">
        <h3 className="card-title">逐回合 Token 结构与异常时间线</h3>
        <div
          style={{
            display: "flex",
            alignItems: "center",
            gap: 12,
            fontSize: 11.5,
            color: "var(--fg-secondary)",
            flexWrap: "wrap",
          }}
        >
          <span>
            <i style={{ color: "#3b82f6", fontStyle: "normal" }}>■</i> 非缓存输入
          </span>
          <span>
            <i style={{ color: "#f59e0b", fontStyle: "normal" }}>■</i> 缓存写
          </span>
          <span>
            <i style={{ color: "#10b981", fontStyle: "normal" }}>■</i> 缓存读
          </span>
          <span>
            <i style={{ color: "#38bdf8", fontStyle: "normal" }}>■</i> 输出
          </span>
          <span>
            <i style={{ color: "#ef4444", fontStyle: "normal" }}>●</i> 工具报错
          </span>
          <span>
            <i style={{ color: "#22d3ee", fontStyle: "normal" }}>◆</i> 上下文压缩
          </span>
        </div>
      </div>

      <svg
        viewBox={`0 0 ${W} ${H}`}
        style={{ width: "100%", maxHeight: 240, display: "block" }}
      >
        {[0, 0.25, 0.5, 0.75, 1].map((frac) => {
          const y = padT + plotH * (1 - frac);
          return (
            <g key={frac}>
              <line
                x1={padL}
                x2={W - padR}
                y1={y}
                y2={y}
                stroke="rgba(255,255,255,0.06)"
              />
              <text
                x={padL - 8}
                y={y + 3.5}
                textAnchor="end"
                fill="#687282"
                fontSize={10}
                fontFamily="var(--font-sans)"
                style={{ fontVariantNumeric: "tabular-nums" }}
              >
                {compactNum(Math.round(maxTok * frac))}
              </text>
            </g>
          );
        })}

        {turns.map((t, i) => {
          const x = padL + i * barStep + (barStep - barW) / 2;
          const hIn = (t.input_tokens / maxTok) * plotH;
          const hCw = (t.cache_write / maxTok) * plotH;
          const hCr = (t.cache_read / maxTok) * plotH;
          const hOut = (t.output_tokens / maxTok) * plotH;

          let curY = padT + plotH;
          const yIn = (curY -= hIn);
          const yCw = (curY -= hCw);
          const yCr = (curY -= hCr);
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
              {hIn > 0 && (
                <rect x={x} y={yIn} width={barW} height={hIn} fill="#3b82f6" />
              )}
              {hCw > 0 && (
                <rect x={x} y={yCw} width={barW} height={hCw} fill="#f59e0b" />
              )}
              {hCr > 0 && (
                <rect x={x} y={yCr} width={barW} height={hCr} fill="#10b981" />
              )}
              {hOut > 0 && (
                <rect x={x} y={yOut} width={barW} height={hOut} fill="#38bdf8" />
              )}
              {t.errors > 0 && (
                <circle
                  cx={x + barW / 2}
                  cy={Math.max(padT + 5, yOut - 6)}
                  r={3.5}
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
              {(turns.length <= 24 || i % Math.ceil(turns.length / 16) === 0) && (
                <text
                  x={x + barW / 2}
                  y={H - 8}
                  textAnchor="middle"
                  fill="#8b95a5"
                  fontSize={10}
                  fontFamily="var(--font-sans)"
                style={{ fontVariantNumeric: "tabular-nums" }}
                >
                  #{t.turn + 1}
                </text>
              )}
            </g>
          );
        })}
      </svg>

      <div
        className="tcer-num"
        style={{
          marginTop: 8,
          padding: "0 11px",
          borderRadius: 6,
          background: "var(--bg-1)",
          border: "1px solid var(--border-subtle)",
          fontSize: 11.5,
          height: 32,
          minHeight: 32,
          maxHeight: 32,
          display: "flex",
          alignItems: "center",
          whiteSpace: "nowrap",
          overflow: "hidden",
          gap: 12,
          color: "var(--fg-secondary)",
        }}
      >
        {hovered ? (
          <>
            <strong style={{ color: "var(--fg-white)" }}>
              回合 #{hovered.turn + 1}
            </strong>
            {hovered.user_turn !== null && (
              <span>提问 U{hovered.user_turn}</span>
            )}
            <span>模型：{hovered.model || "-"}</span>
            <span>非缓存输入：{compactNum(hovered.input_tokens)}</span>
            <span>缓存写：{compactNum(hovered.cache_write)}</span>
            <span>缓存读：{compactNum(hovered.cache_read)}</span>
            <span>输出：{compactNum(hovered.output_tokens)}</span>
            {hovered.duration_ms !== null && (
              <span>耗时：{(hovered.duration_ms / 1000).toFixed(1)}s</span>
            )}
            {hovered.tool_calls > 0 && (
              <span>工具：{hovered.tool_calls} 次</span>
            )}
            {hovered.errors > 0 && (
              <span style={{ color: "#fca5a5" }}>报错：{hovered.errors}</span>
            )}
          </>
        ) : (
          <span style={{ fontFamily: "var(--font-sans)", color: "var(--fg-muted)" }}>
            鼠标移至柱体查看单回合 Token 构成与耗时
            {onSelectTurn ? "（点击可跳转至对应对话回合）" : ""}
          </span>
        )}
      </div>
    </div>
  );
}

/**
 * Generic Time-Series / Session Trend Bar Chart with Median Reference Line.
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
  const [hover, setHover] = useState<number | null>(null);

  const median = useMemo(() => {
    if (points.length === 0) return 0;
    const sorted = [...points].map((p) => p.value).sort((a, b) => a - b);
    const mid = Math.floor(sorted.length / 2);
    return sorted.length % 2 !== 0
      ? sorted[mid]
      : (sorted[mid - 1] + sorted[mid]) / 2;
  }, [points]);

  if (points.length === 0) {
    return (
      <div className="card" style={{ color: "var(--fg-secondary)" }}>
        {title}：暂无足够的有效样本。
      </div>
    );
  }

  // Pad Y top by 12% so top bars & median line never collide with top Y-axis tick label
  const rawMax = Math.max(1e-9, ...points.map((p) => Math.max(0, p.value)));
  const maxV = rawMax * 1.12;
  const W = 560;
  const H = 200;
  const padL = 56;
  const padR = 16;
  const padT = 16;
  const padB = 30;
  const plotW = W - padL - padR;
  const plotH = H - padT - padB;
  const step = plotW / Math.max(points.length, 1);
  const barW = Math.max(4, Math.min(34, step * 0.62));
  const medY = padT + plotH * (1 - Math.min(1, Math.max(0, median / maxV)));

  return (
    <div className="card">
      <div className="card-header">
        <h3 className="card-title">{title}</h3>
        <span
          className="tcer-num"
          style={{
            fontSize: 11.5,
            color: "var(--fg-secondary)",
            display: "inline-flex",
            gap: 10,
          }}
        >
          <span>样本 {points.length}</span>
          <span style={{ color: "#eab308" }}>
            中位数 {compactNum(median)}
            {unit ? ` ${unit}` : ""}
          </span>
        </span>
      </div>
      <svg
        viewBox={`0 0 ${W} ${H}`}
        style={{ width: "100%", maxHeight: 220, display: "block" }}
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
                stroke="rgba(255,255,255,0.06)"
              />
              <text
                x={padL - 8}
                y={y + 3.5}
                textAnchor="end"
                fill="#687282"
                fontSize={10}
                fontFamily="var(--font-sans)"
                style={{ fontVariantNumeric: "tabular-nums" }}
              >
                {compactNum(maxV * frac)}
              </text>
            </g>
          );
        })}

        <line
          x1={padL}
          x2={W - padR}
          y1={medY}
          y2={medY}
          stroke="#eab308"
          strokeDasharray="4 4"
          strokeOpacity={0.75}
          strokeWidth={1.1}
        />

        {points.map((p, i) => {
          const v = Math.max(0, p.value);
          const h = (v / maxV) * plotH;
          const x = padL + i * step + (step - barW) / 2;
          const y = padT + plotH - h;
          const showLbl =
            points.length <= 10 || i % Math.ceil(points.length / 8) === 0;
          return (
            <g
              key={`${p.label}-${i}`}
              style={{ cursor: onSelectIndex ? "pointer" : "default" }}
              onMouseEnter={() => setHover(i)}
              onMouseLeave={() => setHover(null)}
              onClick={() => onSelectIndex?.(i)}
            >
              <rect
                x={padL + i * step}
                y={padT}
                width={step}
                height={plotH}
                fill={hover === i ? "rgba(255,255,255,0.045)" : "transparent"}
              />
              <rect
                x={x}
                y={y}
                width={barW}
                height={Math.max(2, h)}
                rx={3}
                fill={color}
                opacity={hover === i ? 1 : 0.84}
              />
              {showLbl && (
                <text
                  x={x + barW / 2}
                  y={H - 9}
                  textAnchor="middle"
                  fill="#8b95a5"
                  fontSize={10}
                >
                  {shortAxisLabel(p.label, i)}
                </text>
              )}
            </g>
          );
        })}
      </svg>
      <div
        className="tcer-num"
        style={{
          marginTop: 6,
          fontSize: 11.5,
          height: 20,
          lineHeight: "20px",
          whiteSpace: "nowrap",
          overflow: "hidden",
          textOverflow: "ellipsis",
          color: "var(--fg-secondary)",
        }}
      >
        {hover !== null && points[hover] ? (
          <>
            <strong style={{ color: "var(--fg-white)", marginRight: 10 }}>
              {points[hover].label || `#${hover + 1}`}
            </strong>
            {compactNum(points[hover].value)}
            {unit ? ` ${unit}` : ""}
            {points[hover].sub ? ` (${points[hover].sub})` : ""}
          </>
        ) : (
          <span style={{ fontFamily: "var(--font-sans)", color: "var(--fg-muted)" }}>
            鼠标移至柱体查看数值明细
          </span>
        )}
      </div>
    </div>
  );
}

const CORR_AXES: {
  key: string;
  label: string;
  shortLabel: string;
  get: (e: ReportEnvelopeDto) => number | null;
}[] = [
  { key: "tcer", label: "TCER", shortLabel: "TCER", get: (e) => e.report.tcer },
  { key: "cost", label: "成本 ($)", shortLabel: "成本", get: (e) => e.report.cost },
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
      <div className="card" style={{ color: "var(--fg-secondary)" }}>
        多维相关性矩阵：至少需要 3 个有效会话样本以计算皮尔逊相关系数（当前{" "}
        {sessions.length} 个）。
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
          <h3 className="card-title">指标皮尔逊相关性热力矩阵 (点击联动散点)</h3>
        </div>
        <div className="data-table-wrap">
          <table className="data-table" style={{ fontSize: 11.5, tableLayout: "fixed" }}>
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
 * Shared 2D Bubble / Scatter Plot with Constrained Aspect Ratio & Collision-Free Label Anchoring.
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
  points: { x: number; y: number; size?: number; label: string; tone?: string }[];
}) {
  const [hover, setHover] = useState<number | null>(null);

  if (points.length === 0) {
    return (
      <div className="card" style={{ color: "var(--fg-secondary)" }}>
        {title}：暂无散点数据。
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
  const H = 240;
  const padL = 62;
  const padR = 28;
  const padT = 18;
  const padB = 34;
  const plotW = W - padL - padR;
  const plotH = H - padT - padB;

  const showDirectLabels = points.length <= 10;

  // Precompute bubble coordinates & smart non-overlapping label positions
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
        Math.abs(placed[i].cy + placed[i].dyOffset - (placed[j].cy + placed[j].dyOffset)) < 14
      ) {
        placed[i].dyOffset = placed[j].dyOffset <= 0 ? 15 : -9;
      }
    }
  }

  return (
    <div className="card">
      <div className="card-header">
        <h3 className="card-title">{title}</h3>
      </div>
      <svg
        viewBox={`0 0 ${W} ${H}`}
        style={{ width: "100%", maxHeight: 255, display: "block" }}
      >
        <rect
          x={padL}
          y={padT}
          width={plotW}
          height={plotH}
          rx={4}
          fill="rgba(10, 12, 16, 0.55)"
          stroke="rgba(255,255,255,0.08)"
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
                fontFamily="var(--font-sans)"
                style={{ fontVariantNumeric: "tabular-nums" }}
              >
                {compactNum(minY + (maxY - minY) * f)}
              </text>
              <text
                x={gx}
                y={padT + plotH + 13}
                textAnchor="middle"
                fill="#687282"
                fontSize={9.5}
                fontFamily="var(--font-sans)"
                style={{ fontVariantNumeric: "tabular-nums" }}
              >
                {compactNum(minX + (maxX - minX) * f)}
              </text>
            </g>
          );
        })}

        <text
          x={padL + plotW / 2}
          y={H - 5}
          textAnchor="middle"
          fill="#9aa3b2"
          fontSize={11}
        >
          {xLabel}
        </text>
        <text
          x={15}
          y={padT + plotH / 2}
          textAnchor="middle"
          fill="#9aa3b2"
          fontSize={11}
          transform={`rotate(-90 15 ${padT + plotH / 2})`}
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
                fillOpacity={isHov ? 0.92 : 0.72}
                stroke={isHov ? "#ffffff" : "#93c5fd"}
                strokeWidth={isHov ? 1.8 : 1}
              />
              {showDirectLabels && (
                <text
                  x={anchorLeft ? cx - r - 6 : cx + r + 6}
                  y={cy + dyOffset}
                  textAnchor={anchorLeft ? "end" : "start"}
                  fill="#edf0f5"
                  fontSize={11}
                  fontWeight={500}
                >
                  {shortLbl}
                </text>
              )}
            </g>
          );
        })}
      </svg>
      <div
        className="tcer-num"
        style={{
          marginTop: 6,
          fontSize: 11.5,
          height: 20,
          lineHeight: "20px",
          whiteSpace: "nowrap",
          overflow: "hidden",
          textOverflow: "ellipsis",
          color: "var(--fg-secondary)",
        }}
      >
        {hover !== null && points[hover] ? (
          <>
            <strong style={{ color: "var(--fg-white)", marginRight: 10 }}>
              {points[hover].label}
            </strong>
            <span style={{ marginRight: 12 }}>
              {xLabel}: {compactNum(points[hover].x)}
            </span>
            <span>
              {yLabel}: {compactNum(points[hover].y)}
            </span>
          </>
        ) : (
          <span style={{ fontFamily: "var(--font-sans)", color: "var(--fg-muted)" }}>
            鼠标移至气泡查看对应坐标数值
          </span>
        )}
      </div>
    </div>
  );
}

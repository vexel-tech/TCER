import React, { useMemo, useState } from "react";
import type { ReportEnvelopeDto, TurnStat } from "./types";

function compactNum(v: number): string {
  const abs = Math.abs(v);
  if (abs >= 1_000_000) return `${(v / 1_000_000).toFixed(2)}M`;
  if (abs >= 1_000) return `${(v / 1_000).toFixed(1)}K`;
  if (Number.isInteger(v)) return String(v);
  return v.toFixed(2);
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

  const W = 860;
  const H = 220;
  const padL = 54;
  const padR = 16;
  const padT = 18;
  const padB = 28;
  const plotW = W - padL - padR;
  const plotH = H - padT - padB;
  const barStep = plotW / Math.max(turns.length, 1);
  const barW = Math.max(2, Math.min(22, barStep * 0.76));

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
          }}
        >
          <span>
            <i style={{ color: "#3b82f6" }}>■</i> 非缓存输入
          </span>
          <span>
            <i style={{ color: "#f59e0b" }}>■</i> 缓存写
          </span>
          <span>
            <i style={{ color: "#10b981" }}>■</i> 缓存读
          </span>
          <span>
            <i style={{ color: "#a855f7" }}>■</i> 输出
          </span>
          <span>
            <i style={{ color: "#ef4444" }}>●</i> 工具报错
          </span>
          <span>
            <i style={{ color: "#06b6d4" }}>◆</i> 上下文压缩
          </span>
        </div>
      </div>

      <svg
        viewBox={`0 0 ${W} ${H}`}
        style={{ width: "100%", height: "auto", display: "block" }}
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
                y={y + 4}
                textAnchor="end"
                fill="#6b7280"
                fontSize={10}
                fontFamily="var(--font-mono)"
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
              key={t.turn}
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
                  hoverIdx === i ? "rgba(255,255,255,0.05)" : "transparent"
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
                <rect x={x} y={yOut} width={barW} height={hOut} fill="#a855f7" />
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
                  stroke="#06b6d4"
                  strokeDasharray="3 3"
                  strokeWidth={1.3}
                />
              )}
              {(turns.length <= 24 || i % Math.ceil(turns.length / 16) === 0) && (
                <text
                  x={x + barW / 2}
                  y={H - 8}
                  textAnchor="middle"
                  fill="#6b7280"
                  fontSize={9.5}
                  fontFamily="var(--font-mono)"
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
          className="tcer-num"
          style={{
            marginTop: 8,
            padding: "7px 12px",
            borderRadius: 6,
            background: "var(--bg-1)",
            border: "1px solid var(--border-subtle)",
            fontSize: 12,
            display: "flex",
            flexWrap: "wrap",
            gap: 14,
          }}
        >
          <strong>回合 #{hovered.turn + 1}</strong>
          {hovered.user_turn !== null && <span>用户提问 U{hovered.user_turn}</span>}
          <span>模型：{hovered.model || "-"}</span>
          <span>非缓存输入：{compactNum(hovered.input_tokens)}</span>
          <span>缓存写：{compactNum(hovered.cache_write)}</span>
          <span>缓存读：{compactNum(hovered.cache_read)}</span>
          <span>输出：{compactNum(hovered.output_tokens)}</span>
          {hovered.duration_ms !== null && (
            <span>耗时：{(hovered.duration_ms / 1000).toFixed(1)}s</span>
          )}
          {hovered.tool_calls > 0 && <span>工具：{hovered.tool_calls} 次</span>}
          {hovered.errors > 0 && (
            <span style={{ color: "#fca5a5" }}>错误：{hovered.errors}</span>
          )}
        </div>
      )}
    </div>
  );
}

/**
 * Generic Time-Series / Session Trend Bar+Line Chart with Median Reference Line.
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

  const maxV = Math.max(1e-9, ...points.map((p) => Math.max(0, p.value)));
  const W = 860;
  const H = 200;
  const padL = 56;
  const padR = 18;
  const padT = 18;
  const padB = 28;
  const plotW = W - padL - padR;
  const plotH = H - padT - padB;
  const step = plotW / Math.max(points.length, 1);
  const barW = Math.max(3, Math.min(26, step * 0.68));
  const medY = padT + plotH * (1 - Math.min(1, Math.max(0, median / maxV)));

  return (
    <div className="card">
      <div className="card-header">
        <h3 className="card-title">{title}</h3>
        <span className="tcer-num" style={{ fontSize: 11.5, color: "var(--fg-secondary)" }}>
          样本 {points.length} · 中位数 {compactNum(median)}
          {unit ? ` ${unit}` : ""}
        </span>
      </div>
      <svg viewBox={`0 0 ${W} ${H}`} style={{ width: "100%", height: "auto" }}>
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
                y={y + 4}
                textAnchor="end"
                fill="#6b7280"
                fontSize={10}
                fontFamily="var(--font-mono)"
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
          strokeWidth={1.1}
        />

        {points.map((p, i) => {
          const v = Math.max(0, p.value);
          const h = (v / maxV) * plotH;
          const x = padL + i * step + (step - barW) / 2;
          const y = padT + plotH - h;
          return (
            <g
              key={`${p.label}-${i}`}
              style={{ cursor: onSelectIndex ? "pointer" : "default" }}
              onMouseEnter={() => setHover(i)}
              onMouseLeave={() => setHover(null)}
              onClick={() => onSelectIndex?.(i)}
            >
              <rect
                x={x}
                y={y}
                width={barW}
                height={Math.max(1.5, h)}
                rx={2}
                fill={color}
                opacity={hover === i ? 1 : 0.8}
              />
              {(points.length <= 16 || i % Math.ceil(points.length / 12) === 0) && (
                <text
                  x={x + barW / 2}
                  y={H - 8}
                  textAnchor="middle"
                  fill="#6b7280"
                  fontSize={9.5}
                >
                  {p.label.slice(0, 10)}
                </text>
              )}
            </g>
          );
        })}
      </svg>
      {hover !== null && points[hover] && (
        <div
          className="tcer-num"
          style={{
            marginTop: 6,
            fontSize: 12,
            color: "var(--fg-secondary)",
          }}
        >
          <strong>{points[hover].label}</strong>：{compactNum(points[hover].value)}
          {unit ? ` ${unit}` : ""}
          {points[hover].sub ? ` · ${points[hover].sub}` : ""}
        </div>
      )}
    </div>
  );
}

const CORR_AXES: { key: string; label: string }[] = [
  { key: "tcer", label: "TCER" },
  { key: "cpe", label: "每行成本" },
  { key: "chr", label: "缓存命中" },
  { key: "churn_ratio", label: "自返工率" },
  { key: "tool_error_rate", label: "工具错误" },
  { key: "read_before_write", label: "先读后写" },
  { key: "net_loc", label: "净增行数" },
  { key: "cost", label: "总成本" },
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
    const vx = xs[i] - mx;
    const vy = ys[i] - my;
    num += vx * vy;
    dx += vx * vx;
    dy += vy * vy;
  }
  const den = Math.sqrt(dx * dy);
  if (den <= 1e-12) return null;
  return Math.max(-1, Math.min(1, num / den));
}

/**
 * Interactive Pearson Correlation Heatmap + Bivariate Scatter Drill-down.
 */
export function CorrelationMatrixChart({
  sessions,
}: {
  sessions: ReportEnvelopeDto[];
}) {
  const [pair, setPair] = useState<[string, string]>(["chr", "cpe"]);

  const matrix = useMemo(() => {
    const res: Record<string, Record<string, number | null>> = {};
    for (const ax of CORR_AXES) {
      res[ax.key] = {};
      for (const ay of CORR_AXES) {
        if (ax.key === ay.key) {
          res[ax.key][ay.key] = 1;
          continue;
        }
        const xs: number[] = [];
        const ys: number[] = [];
        for (const s of sessions) {
          const vx = s.raw_values[ax.key];
          const vy = s.raw_values[ay.key];
          if (typeof vx === "number" && Number.isFinite(vx) && typeof vy === "number" && Number.isFinite(vy)) {
            xs.push(vx);
            ys.push(vy);
          }
        }
        res[ax.key][ay.key] = pearson(xs, ys);
      }
    }
    return res;
  }, [sessions]);

  const scatterPts = useMemo(() => {
    const [kx, ky] = pair;
    return sessions
      .map((s, idx) => {
        const x = s.raw_values[kx];
        const y = s.raw_values[ky];
        if (typeof x !== "number" || !Number.isFinite(x) || typeof y !== "number" || !Number.isFinite(y)) {
          return null;
        }
        return {
          x,
          y,
          label: s.report.meta.title || s.report.meta.session_id || `会话 #${idx + 1}`,
        };
      })
      .filter((p): p is { x: number; y: number; label: string } => p !== null);
  }, [sessions, pair]);

  if (sessions.length < 3) {
    return (
      <div className="card" style={{ color: "var(--fg-secondary)" }}>
        相关性矩阵需要至少 3 个会话样本（当前 {sessions.length} 个）。
      </div>
    );
  }

  const xLabel = CORR_AXES.find((a) => a.key === pair[0])?.label || pair[0];
  const yLabel = CORR_AXES.find((a) => a.key === pair[1])?.label || pair[1];
  const rVal = matrix[pair[0]]?.[pair[1]] ?? null;

  return (
    <div
      style={{
        display: "grid",
        gridTemplateColumns: "minmax(340px, 1.15fr) minmax(300px, 1fr)",
        gap: 14,
      }}
    >
      <div className="card">
        <div className="card-header">
          <h3 className="card-title">指标 Pearson 相关性热力矩阵（点击单元格下钻散点）</h3>
        </div>
        <div style={{ overflowX: "auto" }}>
          <table className="data-table" style={{ fontSize: 11.5 }}>
            <thead>
              <tr>
                <th>指标</th>
                {CORR_AXES.map((a) => (
                  <th key={a.key} className="num">
                    {a.label}
                  </th>
                ))}
              </tr>
            </thead>
            <tbody>
              {CORR_AXES.map((row) => (
                <tr key={row.key}>
                  <td style={{ fontWeight: 600 }}>{row.label}</td>
                  {CORR_AXES.map((col) => {
                    const r = matrix[row.key]?.[col.key];
                    const selected =
                      pair[0] === col.key && pair[1] === row.key;
                    const bg =
                      r === null || r === undefined
                        ? "transparent"
                        : r >= 0
                          ? `rgba(59, 130, 246, ${(Math.abs(r) * 0.55).toFixed(2)})`
                          : `rgba(245, 158, 11, ${(Math.abs(r) * 0.55).toFixed(2)})`;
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
          size: 5,
          label: p.label,
        }))}
      />
    </div>
  );
}

/**
 * Shared 2D Bubble / Scatter Plot (used in Correlation Drill-down & Team Server ROI Board).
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
  const minX = Math.min(...xs);
  const maxX = Math.max(minX + 1e-9, ...xs);
  const minY = Math.min(...ys);
  const maxY = Math.max(minY + 1e-9, ...ys);

  const W = 440;
  const H = 260;
  const padL = 52;
  const padR = 20;
  const padT = 18;
  const padB = 34;
  const plotW = W - padL - padR;
  const plotH = H - padT - padB;

  return (
    <div className="card">
      <div className="card-header">
        <h3 className="card-title">{title}</h3>
      </div>
      <svg viewBox={`0 0 ${W} ${H}`} style={{ width: "100%", height: "auto" }}>
        <rect
          x={padL}
          y={padT}
          width={plotW}
          height={plotH}
          fill="rgba(11, 13, 18, 0.5)"
          stroke="rgba(255,255,255,0.08)"
        />
        <text
          x={padL + plotW / 2}
          y={H - 8}
          textAnchor="middle"
          fill="#9ca3af"
          fontSize={10.5}
        >
          {xLabel} ({compactNum(minX)} ~ {compactNum(maxX)})
        </text>
        <text
          x={14}
          y={padT + plotH / 2}
          textAnchor="middle"
          fill="#9ca3af"
          fontSize={10.5}
          transform={`rotate(-90 14 ${padT + plotH / 2})`}
        >
          {yLabel}
        </text>

        {points.map((p, idx) => {
          const cx = padL + ((p.x - minX) / (maxX - minX)) * plotW;
          const cy = padT + plotH - ((p.y - minY) / (maxY - minY)) * plotH;
          const r = Math.max(4, Math.min(18, p.size ?? 6));
          return (
            <circle
              key={`${p.label}-${idx}`}
              cx={cx}
              cy={cy}
              r={hover === idx ? r + 2 : r}
              fill={p.tone || "#3b82f6"}
              fillOpacity={0.78}
              stroke="#ffffff"
              strokeOpacity={hover === idx ? 0.95 : 0.3}
              onMouseEnter={() => setHover(idx)}
              onMouseLeave={() => setHover(null)}
            />
          );
        })}
      </svg>
      {hover !== null && points[hover] && (
        <div className="tcer-num" style={{ fontSize: 12, color: "var(--fg-secondary)" }}>
          <strong>{points[hover].label}</strong> · {xLabel}={compactNum(points[hover].x)} ·{" "}
          {yLabel}={compactNum(points[hover].y)}
        </div>
      )}
    </div>
  );
}

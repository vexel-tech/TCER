import React, { useEffect, useMemo, useRef, useState } from "react";
import { Badge } from "./primitives";

export interface PhaseTrajectoryPoint {
  turn: number;
  user_turn?: number | null;
  semantic_distance?: number;
  ds?: number;
  cost_fraction?: number;
  vector?: string;
  event?: string;
  regime?: string;
  note?: string;
}

/**
 * Mirrors `tcer_core::metrics::compute_waddington_potential(ds, cost_fraction)`
 * for rendering the continuous 2D epigenetic potential-energy field on HTML5 Canvas.
 */
function waddingtonPotential(ds: number, costFrac: number): number {
  const d = Math.max(0, Math.min(1, ds));
  const c = Math.max(0, costFrac);
  const vDirac = 1.0 * (1.0 - Math.exp(-(d * d) / 0.035));
  const bifurcationShift = 0.28 * Math.min(1.2, c);
  const ridge =
    0.55 *
    Math.exp(-Math.pow(d - (0.48 - bifurcationShift * 0.35), 2) / 0.025);
  const driftTrap =
    -0.38 *
    Math.min(1.0, c) *
    Math.exp(-Math.pow(d - 0.78, 2) / 0.04);
  const costGravity = 0.32 * c;
  return vDirac + ridge + driftTrap + costGravity;
}

const LOGICAL_W = 780;
const LOGICAL_H = 300;
const PAD_L = 54;
const PAD_R = 24;
const PAD_T = 22;
const PAD_B = 36;

export function WaddingtonPhasePortrait({
  dynamics,
  onSelectTurn,
}: {
  dynamics: Record<string, unknown> | null | undefined;
  onSelectTurn?: (turn: number) => void;
}) {
  const canvasRef = useRef<HTMLCanvasElement | null>(null);
  const [selectedIdx, setSelectedIdx] = useState<number>(0);
  const [hoverIdx, setHoverIdx] = useState<number | null>(null);

  const trajectory: PhaseTrajectoryPoint[] = useMemo(() => {
    if (!dynamics || typeof dynamics !== "object") return [];
    const raw =
      (dynamics.trajectory as unknown[]) ||
      (dynamics.phase_trajectory as unknown[]) ||
      [];
    if (!Array.isArray(raw)) return [];
    return raw
      .map((item, idx): PhaseTrajectoryPoint | null => {
        if (!item || typeof item !== "object") return null;
        const obj = item as Record<string, unknown>;
        const turn = Number(obj.turn ?? idx + 1);
        const ds = Number(obj.semantic_distance ?? obj.ds ?? 0.5);
        const cf =
          obj.cost_fraction !== undefined
            ? Number(obj.cost_fraction)
            : raw.length > 1
              ? idx / (raw.length - 1)
              : 0.5;
        return {
          turn,
          user_turn:
            obj.user_turn !== undefined && obj.user_turn !== null
              ? Number(obj.user_turn)
              : null,
          ds: Math.max(0, Math.min(1, Number.isFinite(ds) ? ds : 0.5)),
          cost_fraction: Math.max(0, Math.min(1.2, Number.isFinite(cf) ? cf : 0)),
          vector: typeof obj.vector === "string" ? obj.vector : undefined,
          event: typeof obj.event === "string" ? obj.event : undefined,
          regime: typeof obj.regime === "string" ? obj.regime : undefined,
          note:
            typeof obj.note === "string"
              ? obj.note
              : typeof obj.summary === "string"
                ? obj.summary
                : undefined,
        };
      })
      .filter((x): x is PhaseTrajectoryPoint => x !== null);
  }, [dynamics]);

  const [fontTick, setFontTick] = useState(0);

  useEffect(() => {
    let alive = true;
    if (typeof document !== "undefined" && document.fonts?.ready) {
      document.fonts.ready.then(() => {
        if (alive) setFontTick((t) => t + 1);
      });
    }
    return () => {
      alive = false;
    };
  }, []);

  useEffect(() => {
    const canvas = canvasRef.current;
    if (!canvas) return;
    const dpr = typeof window !== "undefined" ? window.devicePixelRatio || 1 : 1;
    canvas.width = Math.round(LOGICAL_W * dpr);
    canvas.height = Math.round(LOGICAL_H * dpr);
    const ctx = canvas.getContext("2d");
    if (!ctx) return;

    ctx.setTransform(dpr, 0, 0, dpr, 0, 0);
    const pW = LOGICAL_W - PAD_L - PAD_R;
    const pH = LOGICAL_H - PAD_T - PAD_B;

    ctx.clearRect(0, 0, LOGICAL_W, LOGICAL_H);
    ctx.fillStyle = "#0a0c10";
    ctx.fillRect(0, 0, LOGICAL_W, LOGICAL_H);

    // Draw Waddington potential contour field U(ds, c)
    const cols = 96;
    const rows = 60;
    const cellW = pW / cols;
    const cellH = pH / rows;
    for (let r = 0; r < rows; r++) {
      const cFrac = r / Math.max(1, rows - 1);
      for (let c = 0; c < cols; c++) {
        const ds = c / Math.max(1, cols - 1);
        const u = waddingtonPotential(ds, cFrac);
        const norm = Math.max(0, Math.min(1, u / 1.65));
        const red = Math.round(14 + norm * 168 + (ds > 0.62 ? 36 : 0));
        const green = Math.round(32 + (1 - Math.abs(norm - 0.42)) * 66);
        const blue = Math.round(72 + (1 - norm) * 145);
        ctx.fillStyle = `rgba(${red}, ${green}, ${blue}, 0.54)`;
        ctx.fillRect(
          PAD_L + c * cellW,
          PAD_T + r * cellH,
          Math.ceil(cellW),
          Math.ceil(cellH),
        );
      }
    }

    // Subtle contour gridlines
    ctx.strokeStyle = "rgba(255,255,255,0.08)";
    ctx.lineWidth = 1;
    for (const f of [0.25, 0.5, 0.75]) {
      ctx.beginPath();
      ctx.moveTo(PAD_L + pW * f, PAD_T);
      ctx.lineTo(PAD_L + pW * f, PAD_T + pH);
      ctx.stroke();
    }
    ctx.strokeStyle = "rgba(255,255,255,0.14)";
    ctx.strokeRect(PAD_L, PAD_T, pW, pH);

    ctx.fillStyle = "rgba(125, 211, 252, 0.9)";
    ctx.font = '600 11px "Google Sans", sans-serif';
    ctx.fillText("← 收敛区 (ds → 0)", PAD_L + 10, PAD_T + 17);
    ctx.fillStyle = "rgba(252, 165, 165, 0.9)";
    ctx.fillText("发散区 (ds → 1) →", PAD_L + pW - 114, PAD_T + pH - 10);

    ctx.fillStyle = "#9aa3b2";
    ctx.font = '11px "Google Sans", sans-serif';
    ctx.fillText("语义距离 ds (0.0 → 1.0)", PAD_L + pW / 2 - 56, LOGICAL_H - 10);

    ctx.save();
    ctx.translate(16, PAD_T + pH / 2 + 26);
    ctx.rotate(-Math.PI / 2);
    ctx.fillText("累计成本占比", 0, 0);
    ctx.restore();

    // Trajectory polyline + directional nodes
    if (trajectory.length > 0) {
      ctx.beginPath();
      trajectory.forEach((pt, idx) => {
        const x = PAD_L + (pt.ds ?? 0.5) * pW;
        const y = PAD_T + Math.min(1, pt.cost_fraction ?? 0) * pH;
        if (idx === 0) ctx.moveTo(x, y);
        else ctx.lineTo(x, y);
      });
      ctx.strokeStyle = "rgba(248, 250, 252, 0.92)";
      ctx.lineWidth = 2.2;
      ctx.stroke();

      trajectory.forEach((pt, idx) => {
        const x = PAD_L + (pt.ds ?? 0.5) * pW;
        const y = PAD_T + Math.min(1, pt.cost_fraction ?? 0) * pH;
        const isSel = idx === (hoverIdx ?? selectedIdx);
        const isHighRisk = (pt.ds ?? 0) >= 0.62;
        if (isSel) {
          ctx.beginPath();
          ctx.arc(x, y, 12, 0, Math.PI * 2);
          ctx.fillStyle = "rgba(56, 189, 248, 0.22)";
          ctx.fill();
        }
        ctx.beginPath();
        ctx.arc(x, y, isSel ? 6.8 : 4.8, 0, Math.PI * 2);
        ctx.fillStyle =
          idx === trajectory.length - 1 && (pt.ds ?? 1) <= 0.2
            ? "#22c55e"
            : isHighRisk
              ? "#ef4444"
              : "#38bdf8";
        ctx.fill();
        ctx.lineWidth = isSel ? 2.2 : 1.3;
        ctx.strokeStyle = "#ffffff";
        ctx.stroke();

        ctx.fillStyle = "#ffffff";
        ctx.font = '600 10.5px "Google Sans", sans-serif';
        ctx.fillText(`T${pt.turn}`, x + 8, y - 6);
      });
    }
  }, [trajectory, selectedIdx, hoverIdx, fontTick]);

  if (trajectory.length === 0) {
    return null;
  }

  const findNearestPoint = (e: React.MouseEvent<HTMLCanvasElement>): number | null => {
    const canvas = canvasRef.current;
    if (!canvas) return null;
    const rect = canvas.getBoundingClientRect();
    const mx = ((e.clientX - rect.left) / Math.max(1, rect.width)) * LOGICAL_W;
    const my = ((e.clientY - rect.top) / Math.max(1, rect.height)) * LOGICAL_H;
    const pW = LOGICAL_W - PAD_L - PAD_R;
    const pH = LOGICAL_H - PAD_T - PAD_B;
    let bestIdx: number | null = null;
    let bestDist = 24;
    trajectory.forEach((pt, idx) => {
      const x = PAD_L + (pt.ds ?? 0.5) * pW;
      const y = PAD_T + Math.min(1, pt.cost_fraction ?? 0) * pH;
      const dist = Math.hypot(mx - x, my - y);
      if (dist < bestDist) {
        bestDist = dist;
        bestIdx = idx;
      }
    });
    return bestIdx;
  };

  const focusIdx = hoverIdx ?? selectedIdx;
  const active = trajectory[focusIdx] ?? trajectory[0];
  const damping =
    typeof dynamics?.cybernetic_damping === "number"
      ? (dynamics.cybernetic_damping as number)
      : typeof dynamics?.damping_ratio === "number"
        ? (dynamics.damping_ratio as number)
        : null;
  const rawVerdict =
    typeof dynamics?.verdict_label === "string"
      ? (dynamics.verdict_label as string)
      : typeof dynamics?.damping_label === "string"
        ? (dynamics.damping_label as string)
        : null;
  const verdictLabel = rawVerdict ? rawVerdict.replace(/\s*·\s*/g, " / ") : null;
  const caps =
    dynamics?.capabilities && typeof dynamics.capabilities === "object"
      ? (dynamics.capabilities as Record<string, unknown>)
      : null;

  return (
    <div className="card">
      <div className="card-header">
        <h3 className="card-title">
          <span>会话收敛轨迹</span>
          {verdictLabel && <Badge tone="success">{verdictLabel}</Badge>}
        </h3>
        {damping !== null && (
          <span className="tcer-num" style={{ fontSize: 12, color: "var(--fg-secondary)" }}>
            阻尼比 ζ = <strong style={{ color: "var(--fg-white)" }}>{damping.toFixed(2)}</strong>
          </span>
        )}
      </div>

      {caps && (
        <div
          style={{
            display: "grid",
            gridTemplateColumns: "repeat(4, minmax(0, 1fr))",
            gap: 8,
            marginBottom: 12,
          }}
        >
          {[
            ["intent_entropy_reduction", "意图清晰度"],
            ["drift_sensitivity", "偏离识别"],
            ["feedback_convergence", "反馈收敛"],
            ["cognitive_balance", "认知负荷"],
          ].map(([k, lbl]) => {
            const v = caps[k];
            if (v === undefined || v === null) return null;
            return (
              <div
                key={k}
                style={{
                  padding: "7px 10px",
                  borderRadius: 6,
                  background: "var(--bg-1)",
                  border: "1px solid var(--border-subtle)",
                  display: "flex",
                  alignItems: "center",
                  justifyContent: "space-between",
                }}
              >
                <span style={{ fontSize: 11.5, color: "var(--fg-secondary)" }}>
                  {lbl}
                </span>
                <span
                  className="tcer-num"
                  style={{ fontWeight: 650, color: "var(--accent-orch-bright)" }}
                >
                  {String(v)}
                </span>
              </div>
            );
          })}
        </div>
      )}

      <canvas
        ref={canvasRef}
        style={{
          width: "100%",
          height: "auto",
          borderRadius: 8,
          border: "1px solid var(--border-subtle)",
          cursor: hoverIdx !== null ? "pointer" : "crosshair",
          display: "block",
        }}
        onMouseMove={(e) => setHoverIdx(findNearestPoint(e))}
        onMouseLeave={() => setHoverIdx(null)}
        onClick={(e) => {
          const hit = findNearestPoint(e);
          if (hit !== null) {
            setSelectedIdx(hit);
            const pt = trajectory[hit];
            if (pt) onSelectTurn?.(pt.turn);
          }
        }}
      />

      <div
        style={{
          marginTop: 10,
          display: "flex",
          alignItems: "center",
          gap: 7,
          flexWrap: "wrap",
        }}
      >
        {trajectory.map((pt, idx) => (
          <button
            key={`${pt.turn}-${idx}`}
            type="button"
            className={`btn btn-sm ${idx === focusIdx ? "btn-primary" : ""}`}
            onClick={() => {
              setSelectedIdx(idx);
              onSelectTurn?.(pt.turn);
            }}
          >
            T{pt.turn}
            {pt.user_turn ? ` (U${pt.user_turn})` : ""} / {(pt.ds ?? 0).toFixed(2)}
          </button>
        ))}
      </div>

      {active && (
        <div
          style={{
            marginTop: 10,
            padding: "9px 12px",
            borderRadius: 7,
            background: "var(--bg-1)",
            border: "1px solid var(--border-subtle)",
            fontSize: 12.5,
          }}
        >
          <div
            style={{
              fontWeight: 600,
              marginBottom: 2,
              display: "flex",
              alignItems: "center",
              gap: 12,
              flexWrap: "wrap",
            }}
          >
            <span>节点 T{active.turn}</span>
            <span className="tcer-num" style={{ color: "var(--fg-secondary)", fontWeight: 500 }}>
              语义距离 {(active.ds ?? 0).toFixed(2)}
            </span>
            {active.regime && (
              <span style={{ color: "var(--fg-secondary)", fontWeight: 500 }}>
                状态：{active.regime}
              </span>
            )}
            {active.event && (
              <span style={{ color: "var(--fg-primary)", fontWeight: 500 }}>
                {active.event}
              </span>
            )}
          </div>
          {active.note && (
            <div style={{ color: "var(--fg-secondary)" }}>{active.note}</div>
          )}
        </div>
      )}
    </div>
  );
}

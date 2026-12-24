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

export function WaddingtonPhasePortrait({
  dynamics,
  onSelectTurn,
}: {
  dynamics: Record<string, unknown> | null | undefined;
  onSelectTurn?: (turn: number) => void;
}) {
  const canvasRef = useRef<HTMLCanvasElement | null>(null);
  const [selectedIdx, setSelectedIdx] = useState<number>(0);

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

  useEffect(() => {
    const canvas = canvasRef.current;
    if (!canvas) return;
    const ctx = canvas.getContext("2d");
    if (!ctx) return;

    const W = canvas.width;
    const H = canvas.height;
    const padL = 52;
    const padR = 22;
    const padT = 20;
    const padB = 36;
    const pW = W - padL - padR;
    const pH = H - padT - padB;

    ctx.clearRect(0, 0, W, H);
    ctx.fillStyle = "#0b0d12";
    ctx.fillRect(0, 0, W, H);

    // Draw Waddington potential contour field U(ds, c)
    const cols = 88;
    const rows = 56;
    const cellW = pW / cols;
    const cellH = pH / rows;
    for (let r = 0; r < rows; r++) {
      const cFrac = r / Math.max(1, rows - 1);
      for (let c = 0; c < cols; c++) {
        const ds = c / Math.max(1, cols - 1);
        const u = waddingtonPotential(ds, cFrac);
        const norm = Math.max(0, Math.min(1, u / 1.65));
        // Deep blue valley (Dirac attractor ds->0) -> slate ridge -> amber/red drift trap
        const red = Math.round(18 + norm * 165 + (ds > 0.62 ? 35 : 0));
        const green = Math.round(28 + (1 - Math.abs(norm - 0.45)) * 62);
        const blue = Math.round(68 + (1 - norm) * 145);
        ctx.fillStyle = `rgba(${red}, ${green}, ${blue}, 0.52)`;
        ctx.fillRect(
          padL + c * cellW,
          padT + r * cellH,
          Math.ceil(cellW),
          Math.ceil(cellH),
        );
      }
    }

    // Grid & attractor labels
    ctx.strokeStyle = "rgba(255,255,255,0.12)";
    ctx.lineWidth = 1;
    ctx.strokeRect(padL, padT, pW, pH);

    ctx.fillStyle = "rgba(147, 197, 253, 0.85)";
    ctx.font = "11px sans-serif";
    ctx.fillText("收敛谷 (ds → 0)", padL + 8, padT + 16);
    ctx.fillStyle = "rgba(252, 165, 165, 0.85)";
    ctx.fillText("发散陷阱 (ds → 1)", padL + pW - 106, padT + pH - 10);

    ctx.fillStyle = "#9ca3af";
    ctx.fillText("语义距离 ds (0 → 1)", padL + pW / 2 - 48, H - 10);

    // Trajectory polyline + directional nodes
    if (trajectory.length > 0) {
      ctx.beginPath();
      trajectory.forEach((pt, idx) => {
        const x = padL + (pt.ds ?? 0.5) * pW;
        const y = padT + Math.min(1, pt.cost_fraction ?? 0) * pH;
        if (idx === 0) ctx.moveTo(x, y);
        else ctx.lineTo(x, y);
      });
      ctx.strokeStyle = "#f8fafc";
      ctx.lineWidth = 2.2;
      ctx.stroke();

      trajectory.forEach((pt, idx) => {
        const x = padL + (pt.ds ?? 0.5) * pW;
        const y = padT + Math.min(1, pt.cost_fraction ?? 0) * pH;
        const isSel = idx === selectedIdx;
        const isHighRisk = (pt.ds ?? 0) >= 0.62;
        ctx.beginPath();
        ctx.arc(x, y, isSel ? 7 : 4.6, 0, Math.PI * 2);
        ctx.fillStyle =
          idx === 0
            ? "#22c55e"
            : isHighRisk
              ? "#ef4444"
              : "#38bdf8";
        ctx.fill();
        ctx.lineWidth = isSel ? 2.4 : 1.2;
        ctx.strokeStyle = "#ffffff";
        ctx.stroke();

        ctx.fillStyle = "#ffffff";
        ctx.font = "10px monospace";
        ctx.fillText(`T${pt.turn}`, x + 7, y - 5);
      });
    }
  }, [trajectory, selectedIdx]);

  if (trajectory.length === 0) {
    return null;
  }

  const active = trajectory[selectedIdx] ?? trajectory[0];
  const damping =
    typeof dynamics?.cybernetic_damping === "number"
      ? (dynamics.cybernetic_damping as number)
      : null;
  const dampingLabel =
    typeof dynamics?.damping_label === "string"
      ? (dynamics.damping_label as string)
      : null;

  return (
    <div className="card">
      <div className="card-header">
        <h3 className="card-title">
          <span>Waddington 相空间势能地形与收敛轨迹</span>
          {dampingLabel && <Badge tone="orch">{dampingLabel}</Badge>}
        </h3>
        {damping !== null && (
          <span className="tcer-num" style={{ fontSize: 12, color: "var(--fg-secondary)" }}>
            控制论阻尼比 ζ = {damping.toFixed(2)}
          </span>
        )}
      </div>

      <canvas
        ref={canvasRef}
        width={760}
        height={320}
        style={{
          width: "100%",
          height: "auto",
          borderRadius: 8,
          border: "1px solid var(--border-subtle)",
        }}
      />

      <div
        style={{
          marginTop: 10,
          display: "flex",
          alignItems: "center",
          gap: 8,
          flexWrap: "wrap",
        }}
      >
        {trajectory.map((pt, idx) => (
          <button
            key={`${pt.turn}-${idx}`}
            type="button"
            className={`btn btn-sm ${idx === selectedIdx ? "btn-primary" : ""}`}
            onClick={() => {
              setSelectedIdx(idx);
              onSelectTurn?.(pt.turn);
            }}
          >
            T{pt.turn}
            {pt.user_turn ? ` (U${pt.user_turn})` : ""} · ds={(pt.ds ?? 0).toFixed(2)}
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
          <div style={{ fontWeight: 600, marginBottom: 3 }}>
            节点 T{active.turn}
            {active.regime ? ` · 相态：${active.regime}` : ""}
            {active.event ? ` · 事件：${active.event}` : ""}
          </div>
          {active.note && (
            <div style={{ color: "var(--fg-secondary)" }}>{active.note}</div>
          )}
        </div>
      )}
    </div>
  );
}

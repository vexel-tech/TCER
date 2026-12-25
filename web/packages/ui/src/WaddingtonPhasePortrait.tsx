import React, { useEffect, useMemo, useRef, useState } from "react";
import { ArrowUpRight, ChevronLeft, ChevronRight } from "lucide-react";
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
  trigger?: string;
  snr?: number;
  potential_energy?: number;
  epistemic_debt?: number;
  note?: string;
}

type PortraitMode = "manifold" | "limit_cycle";

const LOGICAL_W = 780;
const LOGICAL_H = 316;
const PAD_L = 62;
const PAD_R = 26;
const PAD_T = 24;
const PAD_B = 44;

const BG_R = 10;
const BG_G = 12;
const BG_B = 16;

function stripMiddleDots(s: string): string {
  return s.replace(/\s*\u00b7\s*/g, " / ").trim();
}

const REGIME_LABELS: Record<string, string> = {
  exploration: "探索发散",
  explore: "探索发散",
  gas: "探索发散",
  convergence: "平稳收敛",
  converging: "平稳收敛",
  convergent: "平稳收敛",
  crystal: "平稳收敛",
  attractor: "稳态收敛",
  convergent_attractor: "稳态收敛",
  dirac: "稳态收敛",
  stable: "稳态收敛",
  oscillation: "反复震荡",
  oscillating: "反复震荡",
  waterbed: "反复震荡",
  stagnation: "停滞受阻",
  stalled: "停滞受阻",
  stuck: "停滞受阻",
  glass: "停滞受阻",
  trap: "局部受困",
  trapped: "局部受困",
  deadlock: "局部受困",
  local_minima: "局部受困",
  bifurcation: "分水岭转折",
  saddle: "分水岭转折",
  ridge: "分水岭转折",
  breakthrough: "分水岭转折",
  transition: "分水岭转折",
  liquid: "稳步构建",
  building: "稳步构建",
  construction: "稳步构建",
  divergence: "偏离发散",
  divergent: "偏离发散",
  drift: "偏离发散",
  wandering: "偏离发散",
  escaped: "纠偏回稳",
  recovery: "纠偏回稳",
};

const REGIME_COLORS: Record<string, string> = {
  探索发散: "#38bdf8",
  平稳收敛: "#22c55e",
  稳态收敛: "#10b981",
  反复震荡: "#f59e0b",
  停滞受阻: "#ef4444",
  局部受困: "#ef4444",
  分水岭转折: "#22d3ee",
  稳步构建: "#60a5fa",
  偏离发散: "#f87171",
  纠偏回稳: "#34d399",
  状态演进: "#94a3b8",
};

function formatRegimeLabel(raw?: string | null): string | null {
  if (!raw) return null;
  const trimmed = stripMiddleDots(raw);
  if (!trimmed) return null;
  const key = trimmed.toLowerCase().replace(/[\s-]+/g, "_");
  if (REGIME_LABELS[key]) return REGIME_LABELS[key];
  if (/[\u4e00-\u9fff]/.test(trimmed)) return trimmed;
  return "状态演进";
}

function regimeBadgeTone(
  cnLabel: string | null,
): "neutral" | "native" | "orch" | "success" | "warn" | "danger" {
  if (!cnLabel) return "neutral";
  if (cnLabel === "平稳收敛" || cnLabel === "稳态收敛" || cnLabel === "纠偏回稳") {
    return "success";
  }
  if (cnLabel === "停滞受阻" || cnLabel === "局部受困" || cnLabel === "偏离发散") {
    return "danger";
  }
  if (cnLabel === "反复震荡") return "warn";
  if (cnLabel === "分水岭转折" || cnLabel === "探索发散") return "orch";
  return "native";
}

const VECTOR_LABELS: Record<string, string> = {
  positive: "向目标推进",
  convergent: "向目标推进",
  toward: "向目标推进",
  negative: "偏离目标",
  divergent: "偏离目标",
  drift: "偏离漂移",
  impulse: "纠偏冲量",
  correction: "纠偏转向",
  neutral: "横向探查",
  lateral: "横向探查",
};

function formatVectorLabel(raw?: string | null): string | null {
  if (!raw) return null;
  const trimmed = stripMiddleDots(raw);
  if (!trimmed) return null;
  const key = trimmed.toLowerCase().replace(/[\s-]+/g, "_");
  if (VECTOR_LABELS[key]) return VECTOR_LABELS[key];
  if (/[\u4e00-\u9fff]/.test(trimmed)) return trimmed;
  return null;
}

const TRIGGER_LABELS: Record<string, string> = {
  user: "用户指令驱动",
  ai: "AI 自主推进",
  env: "环境反馈驱动",
  none: "常规演进",
};

function formatTriggerLabel(raw?: string | null): string | null {
  if (!raw) return null;
  const trimmed = stripMiddleDots(raw);
  if (!trimmed) return null;
  const key = trimmed.toLowerCase().replace(/[\s-]+/g, "_");
  if (TRIGGER_LABELS[key]) return TRIGGER_LABELS[key];
  if (/[\u4e00-\u9fff]/.test(trimmed)) return trimmed;
  return null;
}

const EVENT_ENUM_LABELS: Record<string, string> = {
  normal: "稳步推进",
  barrier_leap: "跨越关键关口",
  retry_loop: "陷入连续重试",
  course_correction: "响应纠偏转向",
  stabilization: "验证通过收尾",
  test_fail: "测试或工具报错",
  user_impulse: "用户介入引导",
  other: "其他状态事件",
};

function formatEventText(raw?: string | null): string | null {
  if (!raw) return null;
  const trimmed = stripMiddleDots(raw);
  if (!trimmed) return null;
  const key = trimmed.toLowerCase().replace(/[\s-]+/g, "_");
  if (EVENT_ENUM_LABELS[key]) return EVENT_ENUM_LABELS[key];
  if (/[\u4e00-\u9fff]/.test(trimmed)) return trimmed;
  return null;
}

function sanitizeNoteText(raw?: string | null): string | null {
  if (!raw) return null;
  let cleaned = stripMiddleDots(raw);
  cleaned = cleaned.replace(/\[([a-zA-Z_-]+)\]/g, (_, token: string) => {
    const mapped = formatRegimeLabel(token);
    return mapped ? `【${mapped}】` : "";
  });
  cleaned = cleaned.replace(
    /\b(positive|negative|neutral|convergent|divergent|drift|impulse)\b/gi,
    (token: string) => formatVectorLabel(token) ?? "",
  );
  cleaned = cleaned.replace(/\s{2,}/g, " ").trim();
  if (!cleaned) return null;
  if (!/[\u4e00-\u9fff]/.test(cleaned) && /^[a-z0-9_\s/-]+$/i.test(cleaned)) {
    return null;
  }
  return cleaned;
}

/**
 * Mirrors `tcer_core::metrics::compute_waddington_potential(ds, cost_fraction)`
 * for rendering the continuous 2D epigenetic potential-energy field via opaque ImageData.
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

function distPointToSegment(
  px: number,
  py: number,
  ax: number,
  ay: number,
  bx: number,
  by: number,
): number {
  const vx = bx - ax;
  const vy = by - ay;
  const wx = px - ax;
  const wy = py - ay;
  const lenSq = vx * vx + vy * vy;
  if (lenSq <= 1e-6) return Math.hypot(px - ax, py - ay);
  const t = Math.max(0, Math.min(1, (wx * vx + wy * vy) / lenSq));
  return Math.hypot(px - (ax + t * vx), py - (ay + t * vy));
}

interface LabelBox {
  x: number;
  y: number;
  w: number;
  h: number;
}

function boxesOverlap(a: LabelBox, b: LabelBox, pad = 3): boolean {
  return !(
    a.x + a.w + pad <= b.x ||
    b.x + b.w + pad <= a.x ||
    a.y + a.h + pad <= b.y ||
    b.y + b.h + pad <= a.y
  );
}

function drawRoundedRect(
  ctx: CanvasRenderingContext2D,
  x: number,
  y: number,
  w: number,
  h: number,
  r: number,
) {
  const rr = Math.min(r, w / 2, h / 2);
  ctx.beginPath();
  ctx.moveTo(x + rr, y);
  ctx.arcTo(x + w, y, x + w, y + h, rr);
  ctx.arcTo(x + w, y + h, x, y + h, rr);
  ctx.arcTo(x, y + h, x, y, rr);
  ctx.arcTo(x, y, x + w, y, rr);
  ctx.closePath();
}

export function WaddingtonPhasePortrait({
  dynamics,
  onSelectTurn,
}: {
  dynamics: Record<string, unknown> | null | undefined;
  onSelectTurn?: (turn: number) => void;
}) {
  const canvasRef = useRef<HTMLCanvasElement | null>(null);
  const turnStripRef = useRef<HTMLDivElement | null>(null);
  const [mode, setMode] = useState<PortraitMode>("manifold");
  const [selectedIdx, setSelectedIdx] = useState<number>(0);
  const [hoverIdx, setHoverIdx] = useState<number | null>(null);
  const [fontTick, setFontTick] = useState(0);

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
          obj.cost_fraction !== undefined && obj.cost_fraction !== null
            ? Number(obj.cost_fraction)
            : raw.length > 1
              ? idx / (raw.length - 1)
              : 0.5;
        return {
          turn: Number.isFinite(turn) ? turn : idx + 1,
          user_turn:
            obj.user_turn !== undefined && obj.user_turn !== null
              ? Number(obj.user_turn)
              : null,
          ds: Math.max(0, Math.min(1, Number.isFinite(ds) ? ds : 0.5)),
          cost_fraction: Math.max(0, Math.min(1.2, Number.isFinite(cf) ? cf : 0)),
          vector: typeof obj.vector === "string" ? obj.vector : undefined,
          event: typeof obj.event === "string" ? obj.event : undefined,
          regime: typeof obj.regime === "string" ? obj.regime : undefined,
          trigger: typeof obj.trigger === "string" ? obj.trigger : undefined,
          snr: typeof obj.snr === "number" ? obj.snr : undefined,
          potential_energy:
            typeof obj.potential_energy === "number"
              ? obj.potential_energy
              : undefined,
          epistemic_debt:
            typeof obj.epistemic_debt === "number"
              ? obj.epistemic_debt
              : undefined,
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
    setSelectedIdx(0);
    setHoverIdx(null);
  }, [trajectory.length]);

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

  // Phase velocity (-delta ds): positive = converging toward target (plots upward), negative = diverging (plots downward)
  const velocities = useMemo(() => {
    if (trajectory.length === 0) return { vals: [] as number[], bound: 0.4 };
    const vals = trajectory.map((pt, idx) => {
      if (idx === 0) return 0;
      const prevDs = trajectory[idx - 1].ds ?? 0.5;
      const curDs = pt.ds ?? 0.5;
      return prevDs - curDs;
    });
    const peak = Math.max(0.22, ...vals.map((v) => Math.abs(v)));
    const bound = Math.min(1.0, Math.ceil(peak * 1.22 * 20) / 20);
    return { vals, bound };
  }, [trajectory]);

  const coords = useMemo(() => {
    const pW = LOGICAL_W - PAD_L - PAD_R;
    const pH = LOGICAL_H - PAD_T - PAD_B;
    return trajectory.map((pt, idx) => {
      const ds = Math.max(0, Math.min(1, pt.ds ?? 0.5));
      const conv = 1 - ds;
      if (mode === "manifold") {
        // Temporal Manifold: X = cumulative progress (0% -> 100%), Y = semantic convergence (0% bottom -> 100% top)
        const cFrac = Math.max(0, Math.min(1, pt.cost_fraction ?? 0));
        return {
          x: PAD_L + cFrac * pW,
          y: PAD_T + (1 - conv) * pH,
          conv,
          ds,
          vel: velocities.vals[idx] ?? 0,
        };
      }
      // Phase Velocity Limit Cycle: X = semantic convergence (0% left -> 100% right), Y = convergence velocity (-Δds, +up / -down)
      const v = velocities.vals[idx] ?? 0;
      const normV = (v / Math.max(0.1, velocities.bound) + 1) * 0.5;
      return {
        x: PAD_L + conv * pW,
        y: PAD_T + (1 - Math.max(0.03, Math.min(0.97, normV))) * pH,
        conv,
        ds,
        vel: v,
      };
    });
  }, [trajectory, mode, velocities]);

  // Pre-blended opaque RGB offscreen ImageData buffer eliminates 2x DPR screen-door plaid moire
  const offscreenField = useMemo(() => {
    if (typeof document === "undefined") return null;
    const offW = 320;
    const offH = 160;
    const off = document.createElement("canvas");
    off.width = offW;
    off.height = offH;
    const octx = off.getContext("2d");
    if (!octx) return null;

    const img = octx.createImageData(offW, offH);
    const data = img.data;
    const alpha = 0.54;

    for (let py = 0; py < offH; py++) {
      const yBottomToTop = 1 - py / Math.max(1, offH - 1);
      for (let px = 0; px < offW; px++) {
        const xFrac = px / Math.max(1, offW - 1);
        let fgR: number;
        let fgG: number;
        let fgB: number;

        if (mode === "manifold") {
          // Y bottom-to-top is convergence (1 - ds), so ds = 1 - yBottomToTop (top = ds 0 Dirac well, bottom = ds 1 drift trap)
          const ds = 1 - yBottomToTop;
          const cFrac = xFrac;
          const u = waddingtonPotential(ds, cFrac);
          const norm = Math.max(0, Math.min(1, u / 1.65));
          const driftRamp = Math.max(0, Math.min(1, (ds - 0.5) / 0.24));
          fgR = 14 + norm * 168 + driftRamp * 36;
          fgG = 32 + (1 - Math.abs(norm - 0.42)) * 66;
          fgB = 74 + (1 - norm) * 146;
        } else {
          // Phase Velocity Limit Cycle field: X = convergence (0..1), Y = normalized velocity (-1..+1)
          const conv = xFrac;
          const velNorm = yBottomToTop * 2 - 1;
          const convBias = conv * 0.55 + Math.max(0, velNorm) * 0.45;
          const divBias = (1 - conv) * 0.55 + Math.max(0, -velNorm) * 0.45;
          fgR = 18 + divBias * 166;
          fgG = 34 + convBias * 88 + (1 - Math.abs(velNorm)) * 18;
          fgB = 64 + convBias * 138;
        }

        const i = (py * offW + px) * 4;
        data[i] = Math.min(
          255,
          Math.max(0, Math.round(BG_R * (1 - alpha) + fgR * alpha)),
        );
        data[i + 1] = Math.min(
          255,
          Math.max(0, Math.round(BG_G * (1 - alpha) + fgG * alpha)),
        );
        data[i + 2] = Math.min(
          255,
          Math.max(0, Math.round(BG_B * (1 - alpha) + fgB * alpha)),
        );
        data[i + 3] = 255;
      }
    }

    octx.putImageData(img, 0, 0);
    return off;
  }, [mode]);

  useEffect(() => {
    const canvas = canvasRef.current;
    if (!canvas) return;
    const dpr =
      typeof window !== "undefined" ? window.devicePixelRatio || 1 : 1;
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

    // 1. Smoothly composite opaque pre-blended offscreen potential field (zero overlap seams)
    if (offscreenField) {
      ctx.save();
      ctx.beginPath();
      ctx.rect(PAD_L, PAD_T, pW, pH);
      ctx.clip();
      ctx.imageSmoothingEnabled = true;
      ctx.imageSmoothingQuality = "high";
      ctx.drawImage(offscreenField, PAD_L, PAD_T, pW, pH);
      ctx.restore();
    }

    // 2. Subtle orthogonal gridlines + crisp Google Sans tabular-nums X & Y tick labels
    ctx.lineWidth = 1;
    for (const f of [0, 0.25, 0.5, 0.75, 1]) {
      const gx = PAD_L + pW * f;
      const gy = PAD_T + pH * (1 - f);

      if (f > 0 && f < 1) {
        ctx.strokeStyle =
          mode === "limit_cycle" && f === 0.5
            ? "rgba(226, 232, 240, 0.28)"
            : "rgba(255, 255, 255, 0.075)";
        ctx.setLineDash(mode === "limit_cycle" && f === 0.5 ? [5, 4] : []);
        ctx.beginPath();
        ctx.moveTo(PAD_L, gy);
        ctx.lineTo(PAD_L + pW, gy);
        ctx.stroke();

        ctx.strokeStyle = "rgba(255, 255, 255, 0.07)";
        ctx.setLineDash([]);
        ctx.beginPath();
        ctx.moveTo(gx, PAD_T);
        ctx.lineTo(gx, PAD_T + pH);
        ctx.stroke();
      }
    }
    ctx.setLineDash([]);

    // Saddle ridge bifurcation curve (manifold) or Saddle threshold vertical line (limit_cycle)
    ctx.save();
    ctx.strokeStyle = "rgba(250, 204, 21, 0.36)";
    ctx.lineWidth = 1.25;
    ctx.setLineDash([5, 4]);
    ctx.beginPath();
    if (mode === "manifold") {
      const steps = 32;
      for (let s = 0; s <= steps; s++) {
        const c = s / steps;
        const shift = 0.28 * Math.min(1.2, c);
        const dsRidge = 0.48 - shift * 0.35;
        const convRidge = 1 - dsRidge;
        const rx = PAD_L + c * pW;
        const ry = PAD_T + (1 - convRidge) * pH;
        if (s === 0) ctx.moveTo(rx, ry);
        else ctx.lineTo(rx, ry);
      }
    } else {
      const ridgeConv = 1 - 0.48;
      const rx = PAD_L + ridgeConv * pW;
      ctx.moveTo(rx, PAD_T);
      ctx.lineTo(rx, PAD_T + pH);
    }
    ctx.stroke();
    ctx.restore();

    // Plot border
    ctx.strokeStyle = "rgba(255, 255, 255, 0.15)";
    ctx.lineWidth = 1;
    ctx.strokeRect(PAD_L, PAD_T, pW, pH);

    // Y-axis ticks (0% / 50% / 100% bottom-to-top convergence in manifold; -bound / 0 / +bound in limit_cycle)
    ctx.font = '500 10.5px "Google Sans", sans-serif';
    ctx.fillStyle = "#8b95a5";
    ctx.textAlign = "right";
    ctx.textBaseline = "middle";
    for (const f of [0, 0.5, 1]) {
      const gy = PAD_T + pH * (1 - f);
      const yText =
        mode === "manifold"
          ? `${Math.round(f * 100)}%`
          : f === 0.5
            ? "0.00"
            : f > 0.5
              ? `+${velocities.bound.toFixed(2)}`
              : `-${velocities.bound.toFixed(2)}`;
      ctx.strokeStyle = "rgba(255, 255, 255, 0.2)";
      ctx.beginPath();
      ctx.moveTo(PAD_L - 4, gy);
      ctx.lineTo(PAD_L, gy);
      ctx.stroke();
      ctx.fillText(yText, PAD_L - 8, gy);
    }

    // X-axis ticks (0% / 25% / 50% / 75% / 100%)
    ctx.textAlign = "center";
    ctx.textBaseline = "top";
    for (const f of [0, 0.25, 0.5, 0.75, 1]) {
      const gx = PAD_L + pW * f;
      ctx.strokeStyle = "rgba(255, 255, 255, 0.2)";
      ctx.beginPath();
      ctx.moveTo(gx, PAD_T + pH);
      ctx.lineTo(gx, PAD_T + pH + 4);
      ctx.stroke();
      ctx.fillText(`${Math.round(f * 100)}%`, gx, PAD_T + pH + 7);
    }

    // Axis titles
    ctx.fillStyle = "#9aa3b2";
    ctx.font = '500 11px "Google Sans", sans-serif';
    ctx.textAlign = "center";
    ctx.textBaseline = "bottom";
    ctx.fillText(
      mode === "manifold"
        ? "累计成本与时序推进占比 (0% → 100%)"
        : "目标收敛度 1 − ds (0% 偏离 → 100% 契合)",
      PAD_L + pW / 2,
      LOGICAL_H - 4,
    );

    ctx.save();
    ctx.translate(15, PAD_T + pH / 2);
    ctx.rotate(-Math.PI / 2);
    ctx.textAlign = "center";
    ctx.textBaseline = "middle";
    ctx.fillText(
      mode === "manifold" ? "目标收敛度 (1 − ds)" : "单轮收敛速度 (−Δds)",
      0,
      0,
    );
    ctx.restore();

    // Corner semantic orientation badges
    const blockedBoxes: LabelBox[] = [];
    ctx.font = '600 10.5px "Google Sans", sans-serif';
    ctx.textBaseline = "top";
    if (mode === "manifold") {
      const topTag = "↑ 收敛目标区 (100%)";
      const botTag = "↓ 发散偏离区 (0%)";
      ctx.textAlign = "left";
      ctx.fillStyle = "rgba(125, 211, 252, 0.9)";
      ctx.fillText(topTag, PAD_L + 10, PAD_T + 8);
      blockedBoxes.push({
        x: PAD_L + 8,
        y: PAD_T + 6,
        w: ctx.measureText(topTag).width + 6,
        h: 15,
      });

      ctx.fillStyle = "rgba(252, 165, 165, 0.88)";
      ctx.fillText(botTag, PAD_L + 10, PAD_T + pH - 21);
      blockedBoxes.push({
        x: PAD_L + 8,
        y: PAD_T + pH - 23,
        w: ctx.measureText(botTag).width + 6,
        h: 15,
      });

      const ridgeTag = "分水岭脊线";
      ctx.textAlign = "right";
      ctx.fillStyle = "rgba(253, 224, 71, 0.72)";
      ctx.font = '500 10px "Google Sans", sans-serif';
      const shiftEnd = 0.28 * 1.0;
      const ridgeEndConv = 1 - (0.48 - shiftEnd * 0.35);
      const ryEnd = PAD_T + (1 - ridgeEndConv) * pH;
      ctx.fillText(ridgeTag, PAD_L + pW - 8, ryEnd - 14);
      blockedBoxes.push({
        x: PAD_L + pW - 8 - ctx.measureText(ridgeTag).width - 4,
        y: ryEnd - 16,
        w: ctx.measureText(ridgeTag).width + 6,
        h: 14,
      });
    } else {
      const trTag = "↗ 向心收敛加速区";
      const blTag = "↙ 发散震荡退步区";
      ctx.textAlign = "right";
      ctx.fillStyle = "rgba(110, 231, 183, 0.9)";
      ctx.fillText(trTag, PAD_L + pW - 10, PAD_T + 8);
      blockedBoxes.push({
        x: PAD_L + pW - 10 - ctx.measureText(trTag).width - 4,
        y: PAD_T + 6,
        w: ctx.measureText(trTag).width + 6,
        h: 15,
      });

      ctx.textAlign = "left";
      ctx.fillStyle = "rgba(252, 165, 165, 0.88)";
      ctx.fillText(blTag, PAD_L + 10, PAD_T + pH - 21);
      blockedBoxes.push({
        x: PAD_L + 8,
        y: PAD_T + pH - 23,
        w: ctx.measureText(blTag).width + 6,
        h: 15,
      });
    }

    // 3. Trajectory polyline + directional arrowheads + collision-free node labels
    if (coords.length > 0) {
      // Subtle dark backing stroke for contrast over bright contours
      ctx.save();
      ctx.lineJoin = "round";
      ctx.lineCap = "round";
      ctx.beginPath();
      coords.forEach((pt, idx) => {
        if (idx === 0) ctx.moveTo(pt.x, pt.y);
        else ctx.lineTo(pt.x, pt.y);
      });
      ctx.strokeStyle = "rgba(10, 12, 16, 0.65)";
      ctx.lineWidth = 4.2;
      ctx.stroke();

      ctx.strokeStyle = "rgba(248, 250, 252, 0.94)";
      ctx.lineWidth = 2.15;
      ctx.stroke();
      ctx.restore();

      // Directional arrowheads along segments
      for (let i = 0; i < coords.length - 1; i++) {
        const a = coords[i];
        const b = coords[i + 1];
        const dx = b.x - a.x;
        const dy = b.y - a.y;
        const segLen = Math.hypot(dx, dy);
        if (segLen < 24) continue;
        const t = 0.56;
        const mx = a.x + dx * t;
        const my = a.y + dy * t;
        const angle = Math.atan2(dy, dx);
        const headLen = 7.2;
        const wing = 0.46;

        ctx.save();
        ctx.beginPath();
        ctx.moveTo(mx + Math.cos(angle) * 2, my + Math.sin(angle) * 2);
        ctx.lineTo(
          mx - headLen * Math.cos(angle - wing),
          my - headLen * Math.sin(angle - wing),
        );
        ctx.lineTo(
          mx - headLen * 0.62 * Math.cos(angle),
          my - headLen * 0.62 * Math.sin(angle),
        );
        ctx.lineTo(
          mx - headLen * Math.cos(angle + wing),
          my - headLen * Math.sin(angle + wing),
        );
        ctx.closePath();
        ctx.fillStyle = "#f8fafc";
        ctx.strokeStyle = "rgba(10, 12, 16, 0.85)";
        ctx.lineWidth = 1.1;
        ctx.stroke();
        ctx.fill();
        ctx.restore();
      }

      const activeIdx = hoverIdx ?? selectedIdx;

      // Draw nodes
      coords.forEach((c, idx) => {
        const isSel = idx === activeIdx;
        const isHighRisk = c.ds >= 0.62;
        const isConvergedEnd = idx === coords.length - 1 && c.ds <= 0.22;
        if (isSel) {
          ctx.beginPath();
          ctx.arc(c.x, c.y, 12.5, 0, Math.PI * 2);
          ctx.fillStyle = "rgba(56, 189, 248, 0.24)";
          ctx.fill();
        }
        ctx.beginPath();
        ctx.arc(c.x, c.y, isSel ? 6.6 : 4.8, 0, Math.PI * 2);
        ctx.fillStyle = isConvergedEnd
          ? "#22c55e"
          : isHighRisk
            ? "#ef4444"
            : "#38bdf8";
        ctx.fill();
        ctx.lineWidth = isSel ? 2.2 : 1.35;
        ctx.strokeStyle = "#ffffff";
        ctx.stroke();
      });

      // Smart geometric label placement so trajectory lines NEVER slice through T1..Tn labels
      ctx.font = '600 10.5px "Google Sans", sans-serif';
      ctx.textAlign = "left";
      ctx.textBaseline = "middle";
      const labelStride =
        coords.length <= 16 ? 1 : Math.ceil(coords.length / 12);

      coords.forEach((c, idx) => {
        const isSel = idx === activeIdx;
        const showLabel =
          isSel ||
          idx === 0 ||
          idx === coords.length - 1 ||
          idx % labelStride === 0;
        if (!showLabel) return;

        const pt = trajectory[idx];
        const text = `T${pt.turn}`;
        const textW = ctx.measureText(text).width;
        const boxW = textW + 8;
        const boxH = 15;
        const r = isSel ? 8.5 : 6.5;

        // Compute outward normal hint away from incident segments
        let avoidX = 0;
        let avoidY = -1;
        if (coords.length > 1) {
          let vx = 0;
          let vy = 0;
          if (idx > 0) {
            const dx = coords[idx - 1].x - c.x;
            const dy = coords[idx - 1].y - c.y;
            const len = Math.max(1, Math.hypot(dx, dy));
            vx += dx / len;
            vy += dy / len;
          }
          if (idx < coords.length - 1) {
            const dx = coords[idx + 1].x - c.x;
            const dy = coords[idx + 1].y - c.y;
            const len = Math.max(1, Math.hypot(dx, dy));
            vx += dx / len;
            vy += dy / len;
          }
          const vLen = Math.hypot(vx, vy);
          if (vLen > 0.15) {
            avoidX = -vx / vLen;
            avoidY = -vy / vLen;
          } else if (idx > 0) {
            const dx = c.x - coords[idx - 1].x;
            const dy = c.y - coords[idx - 1].y;
            const len = Math.max(1, Math.hypot(dx, dy));
            avoidX = -dy / len;
            avoidY = dx / len;
          }
        }

        const candidates: { bx: number; by: number }[] = [
          { bx: c.x + r + 3, by: c.y - boxH - 2 }, // top-right
          { bx: c.x - r - 3 - boxW, by: c.y - boxH - 2 }, // top-left
          { bx: c.x + r + 3, by: c.y + 3 }, // bottom-right
          { bx: c.x - r - 3 - boxW, by: c.y + 3 }, // bottom-left
          { bx: c.x - boxW / 2, by: c.y - r - boxH - 3 }, // top-center
          { bx: c.x - boxW / 2, by: c.y + r + 4 }, // bottom-center
          { bx: c.x + r + 5, by: c.y - boxH / 2 }, // right-center
          { bx: c.x - r - 5 - boxW, by: c.y - boxH / 2 }, // left-center
        ];

        let bestBox: LabelBox = {
          x: candidates[0].bx,
          y: candidates[0].by,
          w: boxW,
          h: boxH,
        };
        let bestScore = Number.POSITIVE_INFINITY;

        for (const cand of candidates) {
          const box: LabelBox = { x: cand.bx, y: cand.by, w: boxW, h: boxH };
          let penalty = 0;

          // Keep strictly inside plot bounds
          if (
            box.x < PAD_L + 3 ||
            box.x + box.w > PAD_L + pW - 3 ||
            box.y < PAD_T + 3 ||
            box.y + box.h > PAD_T + pH - 3
          ) {
            penalty += 12000;
          }

          // Sample 5 points across label box against all trajectory segments
          const samplePts = [
            [box.x + 2, box.y + box.h / 2],
            [box.x + box.w / 2, box.y + box.h / 2],
            [box.x + box.w - 2, box.y + box.h / 2],
            [box.x + box.w / 2, box.y + 2],
            [box.x + box.w / 2, box.y + box.h - 2],
          ];

          for (let s = 0; s < coords.length - 1; s++) {
            const sa = coords[s];
            const sb = coords[s + 1];
            let minSegDist = Number.POSITIVE_INFINITY;
            for (const [sx, sy] of samplePts) {
              const d = distPointToSegment(sx, sy, sa.x, sa.y, sb.x, sb.y);
              if (d < minSegDist) minSegDist = d;
            }
            if (minSegDist < 7) {
              penalty += 6000 + (7 - minSegDist) * 400;
            } else if (minSegDist < 14) {
              penalty += (14 - minSegDist) * 45;
            }
          }

          // Avoid overlapping any node circle
          for (let j = 0; j < coords.length; j++) {
            const nc = coords[j];
            const nearX = Math.max(box.x, Math.min(nc.x, box.x + box.w));
            const nearY = Math.max(box.y, Math.min(nc.y, box.y + box.h));
            const dNode = Math.hypot(nc.x - nearX, nc.y - nearY);
            if (dNode < 7) {
              penalty += 5000 + (7 - dNode) * 300;
            }
          }

          // Avoid previously placed labels and corner badges
          for (const prev of blockedBoxes) {
            if (boxesOverlap(box, prev, 3)) {
              penalty += 4500;
            }
          }

          // Prefer outward direction away from incident trajectory angle
          const dirX = box.x + box.w / 2 - c.x;
          const dirY = box.y + box.h / 2 - c.y;
          const dirLen = Math.max(1, Math.hypot(dirX, dirY));
          const align = (dirX / dirLen) * avoidX + (dirY / dirLen) * avoidY;
          penalty -= align * 18;

          if (penalty < bestScore) {
            bestScore = penalty;
            bestBox = box;
          }
        }

        blockedBoxes.push(bestBox);

        drawRoundedRect(ctx, bestBox.x, bestBox.y, bestBox.w, bestBox.h, 4);
        ctx.fillStyle = isSel
          ? "rgba(14, 116, 144, 0.88)"
          : "rgba(10, 12, 16, 0.76)";
        ctx.fill();
        if (isSel) {
          ctx.strokeStyle = "rgba(103, 232, 249, 0.7)";
          ctx.lineWidth = 1;
          ctx.stroke();
        }

        ctx.fillStyle = "#ffffff";
        ctx.fillText(text, bestBox.x + 4, bestBox.y + bestBox.h / 2 + 0.5);
      });
    }
  }, [coords, trajectory, offscreenField, mode, velocities.bound, selectedIdx, hoverIdx, fontTick]);

  const focusIdx = Math.min(
    Math.max(0, hoverIdx ?? selectedIdx),
    Math.max(0, trajectory.length - 1),
  );

  // Keep active turn pill visible inside compact horizontal turn strip
  useEffect(() => {
    const strip = turnStripRef.current;
    if (!strip) return;
    const btn = strip.querySelector<HTMLButtonElement>(
      `[data-turn-idx="${selectedIdx}"]`,
    );
    if (btn) {
      const targetLeft =
        btn.offsetLeft - strip.clientWidth / 2 + btn.offsetWidth / 2;
      strip.scrollTo({ left: Math.max(0, targetLeft), behavior: "smooth" });
    }
  }, [selectedIdx]);

  if (trajectory.length === 0) {
    return null;
  }

  const findNearestPoint = (
    e: React.MouseEvent<HTMLCanvasElement>,
  ): number | null => {
    const canvas = canvasRef.current;
    if (!canvas) return null;
    const rect = canvas.getBoundingClientRect();
    const mx = ((e.clientX - rect.left) / Math.max(1, rect.width)) * LOGICAL_W;
    const my = ((e.clientY - rect.top) / Math.max(1, rect.height)) * LOGICAL_H;
    let bestIdx: number | null = null;
    let bestDist = 26;
    coords.forEach((pt, idx) => {
      const dist = Math.hypot(mx - pt.x, my - pt.y);
      if (dist < bestDist) {
        bestDist = dist;
        bestIdx = idx;
      }
    });
    return bestIdx;
  };

  const active = trajectory[focusIdx] ?? trajectory[0];
  const activeCoord = coords[focusIdx] ?? coords[0];
  const activeRegimeCn = formatRegimeLabel(active.regime);
  const activeVectorCn = formatVectorLabel(active.vector);
  const activeTriggerCn = formatTriggerLabel(active.trigger);
  const activeEventCn = formatEventText(active.event);
  const activeNoteCn = sanitizeNoteText(active.note);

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
  const verdictLabel = rawVerdict ? stripMiddleDots(rawVerdict) : null;
  const caps =
    dynamics?.capabilities && typeof dynamics.capabilities === "object"
      ? (dynamics.capabilities as Record<string, unknown>)
      : null;

  const capabilityRows: [string, unknown][] = caps
    ? [
        [
          "意图清晰度",
          caps.intent_entropy_reduction ?? caps.intent_formalization,
        ],
        ["偏离识别", caps.drift_sensitivity],
        [
          "反馈收敛",
          caps.feedback_convergence ?? caps.feedback_mutual_info,
        ],
        ["认知负荷", caps.cognitive_balance ?? caps.epistemic_balance],
      ].filter(([, v]) => v !== undefined && v !== null) as [string, unknown][]
    : [];

  return (
    <div className="card">
      <div className="card-header" style={{ marginBottom: 10 }}>
        <h3 className="card-title" style={{ flexWrap: "wrap" }}>
          <span>会话收敛轨迹</span>
          {verdictLabel && <Badge tone="success">{verdictLabel}</Badge>}
          {damping !== null && (
            <span
              className="tcer-num"
              style={{
                fontSize: 12,
                fontWeight: 500,
                color: "var(--fg-secondary)",
                marginLeft: 4,
              }}
            >
              阻尼比 ζ ={" "}
              <strong style={{ color: "var(--fg-white)" }}>
                {damping.toFixed(2)}
              </strong>
            </span>
          )}
        </h3>

        <div className="pill-strip" role="tablist" aria-label="相图视图模式">
          <button
            type="button"
            role="tab"
            aria-selected={mode === "manifold"}
            className={`pill-btn ${mode === "manifold" ? "active" : ""}`}
            style={{ padding: "4px 10px" }}
            onClick={() => setMode("manifold")}
          >
            时序流形
          </button>
          <button
            type="button"
            role="tab"
            aria-selected={mode === "limit_cycle"}
            className={`pill-btn ${mode === "limit_cycle" ? "active" : ""}`}
            style={{ padding: "4px 10px" }}
            onClick={() => setMode("limit_cycle")}
          >
            相速度极限环
          </button>
        </div>
      </div>

      {capabilityRows.length > 0 && (
        <div
          style={{
            display: "grid",
            gridTemplateColumns: `repeat(${capabilityRows.length}, minmax(0, 1fr))`,
            gap: 8,
            marginBottom: 12,
          }}
        >
          {capabilityRows.map(([lbl, v]) => (
            <div
              key={lbl}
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
          ))}
        </div>
      )}

      <canvas
        ref={canvasRef}
        className="tcer-num"
        style={{
          width: "100%",
          height: "auto",
          borderRadius: 8,
          border: "1px solid var(--border-subtle)",
          cursor: hoverIdx !== null ? "pointer" : "crosshair",
          display: "block",
          fontVariantNumeric: "tabular-nums",
        }}
        onMouseMove={(e) => setHoverIdx(findNearestPoint(e))}
        onMouseLeave={() => setHoverIdx(null)}
        onClick={(e) => {
          const hit = findNearestPoint(e);
          if (hit !== null) {
            if (hit === selectedIdx && onSelectTurn) {
              const pt = trajectory[hit];
              if (pt) onSelectTurn(pt.turn);
            } else {
              setSelectedIdx(hit);
            }
          }
        }}
      />

      {/* SLDS Phase Regime Color Spectrum Ribbon */}
      <div
        style={{
          marginTop: 8,
          display: "flex",
          height: 5,
          borderRadius: 999,
          overflow: "hidden",
          gap: 1.5,
          background: "rgba(255,255,255,0.04)",
        }}
        aria-label="相态演进色带"
      >
        {trajectory.map((pt, idx) => {
          const rCn = formatRegimeLabel(pt.regime) ?? "状态演进";
          const color = REGIME_COLORS[rCn] ?? "#38bdf8";
          const isAct = idx === focusIdx;
          return (
            <div
              key={`rib-${pt.turn}-${idx}`}
              title={`T${pt.turn} ${rCn}（目标收敛度 ${Math.round((1 - (pt.ds ?? 0.5)) * 100)}%）`}
              onClick={() => setSelectedIdx(idx)}
              style={{
                flex: 1,
                background: color,
                opacity: isAct ? 1 : 0.52,
                cursor: "pointer",
                transition: "opacity 0.12s ease",
              }}
            />
          );
        })}
      </div>

      {/* Stepper [◀ 上一轮 | T_k / N | 下一轮 ▶] + Compact Horizontally-Scrollable Turn Strip */}
      <div
        style={{
          marginTop: 9,
          display: "flex",
          alignItems: "center",
          gap: 8,
        }}
      >
        <div
          style={{
            display: "inline-flex",
            alignItems: "center",
            gap: 4,
            padding: 2,
            borderRadius: 7,
            background: "var(--bg-1)",
            border: "1px solid var(--border-subtle)",
            flexShrink: 0,
          }}
        >
          <button
            type="button"
            className="btn btn-xs btn-ghost"
            disabled={selectedIdx <= 0}
            onClick={() => setSelectedIdx((prev) => Math.max(0, prev - 1))}
            title="切换到上一里程碑回合"
          >
            <ChevronLeft size={13} />
            <span>上一轮</span>
          </button>
          <span
            className="tcer-num"
            style={{
              fontSize: 11.5,
              fontWeight: 600,
              color: "var(--fg-white)",
              padding: "0 6px",
              whiteSpace: "nowrap",
            }}
          >
            T{trajectory[selectedIdx]?.turn ?? active.turn} ({selectedIdx + 1}/
            {trajectory.length})
          </span>
          <button
            type="button"
            className="btn btn-xs btn-ghost"
            disabled={selectedIdx >= trajectory.length - 1}
            onClick={() =>
              setSelectedIdx((prev) =>
                Math.min(trajectory.length - 1, prev + 1),
              )
            }
            title="切换到下一里程碑回合"
          >
            <span>下一轮</span>
            <ChevronRight size={13} />
          </button>
        </div>

        <div
          ref={turnStripRef}
          style={{
            display: "flex",
            alignItems: "center",
            gap: 5,
            flex: 1,
            minWidth: 0,
            overflowX: "auto",
            flexWrap: "nowrap",
            padding: "2px 1px",
          }}
        >
          {trajectory.map((pt, idx) => {
            const isAct = idx === focusIdx;
            const rCn = formatRegimeLabel(pt.regime) ?? "状态演进";
            const dotColor = REGIME_COLORS[rCn] ?? "#38bdf8";
            const convPct = Math.round((1 - (pt.ds ?? 0.5)) * 100);
            return (
              <button
                key={`${pt.turn}-${idx}`}
                type="button"
                data-turn-idx={idx}
                className={`btn btn-xs tcer-num ${isAct ? "btn-primary" : ""}`}
                style={{
                  flexShrink: 0,
                  gap: 5,
                  background: isAct ? undefined : "var(--bg-1)",
                  borderColor: isAct ? undefined : "var(--border-subtle)",
                }}
                onClick={() => setSelectedIdx(idx)}
              >
                <span
                  style={{
                    width: 6,
                    height: 6,
                    borderRadius: "50%",
                    background: isAct ? "#ffffff" : dotColor,
                    flexShrink: 0,
                  }}
                />
                <span>
                  T{pt.turn}
                  {pt.user_turn ? ` (U${pt.user_turn})` : ""}
                </span>
                <span style={{ opacity: isAct ? 0.92 : 0.7 }}>{convPct}%</span>
              </button>
            );
          })}
        </div>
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
            display: "flex",
            flexDirection: "column",
            gap: 4,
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
            <div
              style={{
                display: "flex",
                alignItems: "center",
                gap: 10,
                flexWrap: "wrap",
              }}
            >
              <strong style={{ color: "var(--fg-white)" }}>
                节点 T{active.turn}
                {active.user_turn ? `（用户轮 U${active.user_turn}）` : ""}
              </strong>
              <span
                className="tcer-num"
                style={{ color: "var(--fg-secondary)" }}
              >
                目标收敛度 {Math.round((1 - (active.ds ?? 0)) * 100)}%（ds{" "}
                {(active.ds ?? 0).toFixed(2)}）
              </span>
              {activeCoord && (
                <span
                  className="tcer-num"
                  style={{
                    color:
                      activeCoord.vel > 0.02
                        ? "#6ee7b7"
                        : activeCoord.vel < -0.02
                          ? "#fca5a5"
                          : "var(--fg-muted)",
                  }}
                >
                  单轮速度 {activeCoord.vel >= 0 ? "+" : ""}
                  {activeCoord.vel.toFixed(2)}
                </span>
              )}
              {activeRegimeCn && (
                <Badge tone={regimeBadgeTone(activeRegimeCn)}>
                  状态：{activeRegimeCn}
                </Badge>
              )}
              {activeVectorCn && (
                <span
                  style={{ fontSize: 11.5, color: "var(--fg-secondary)" }}
                >
                  方向：{activeVectorCn}
                </span>
              )}
              {activeTriggerCn && (
                <span
                  style={{ fontSize: 11.5, color: "var(--fg-secondary)" }}
                >
                  驱动：{activeTriggerCn}
                </span>
              )}
            </div>

            {onSelectTurn && (
              <button
                type="button"
                className="btn btn-xs"
                onClick={() => onSelectTurn(active.turn)}
                title="跳转到对话视图对应回合"
              >
                <span>定位对话</span>
                <ArrowUpRight size={12} />
              </button>
            )}
          </div>

          {(activeEventCn || activeNoteCn) && (
            <div style={{ color: "var(--fg-primary)", lineHeight: 1.45 }}>
              {[activeEventCn, activeNoteCn]
                .filter(
                  (v, i, arr): v is string =>
                    Boolean(v) && arr.indexOf(v) === i,
                )
                .join(" — ")}
            </div>
          )}
        </div>
      )}
    </div>
  );
}

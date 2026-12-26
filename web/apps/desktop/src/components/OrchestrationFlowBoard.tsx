import React, { useEffect, useMemo, useState } from "react";
import {
  ArrowLeft,
  ArrowRight,
  Clock,
  ExternalLink,
  GitBranch,
  Layers,
  ShieldAlert,
} from "lucide-react";
import {
  Badge,
  Drawer,
  EmptyState,
  KpiCard,
  MeteringBadge,
  SegmentedTabs,
  SourceBadge,
  SourceIcon,
  VendorIcon,
  dominantModelId,
  shortenModelId,
  sourceDisplayName,
  type AnalyzedProjectDto,
  type ExecutionReconciliation,
  type NativeExecutionRef,
  type OrchestrationUnit,
  type ReportEnvelopeDto,
} from "@tcer/ui";
import { desktopApi, type NativeSessionTargetDto } from "../ipc";

export interface NormalizedDriver {
  sourceKey: string;
  iconKey?: string;
  label: string;
}

export function normalizeT3Driver(
  raw: string | null | undefined,
): NormalizedDriver {
  const s = (raw || "").trim();
  const lo = s.toLowerCase();
  if (!s || lo === "t3" || lo.startsWith("t3_") || lo.startsWith("t3code")) {
    return { sourceKey: "t3", label: "T3 Code" };
  }
  if (
    lo.includes("zclaude") ||
    lo.includes("ccswitch") ||
    lo.includes("cc-switch")
  ) {
    return {
      sourceKey: "claude",
      iconKey: "ccswitch",
      label: "Claude Code (自定义根)",
    };
  }
  if (
    lo.startsWith("claude") ||
    lo.includes("claudeagent") ||
    lo.includes("anthropic")
  ) {
    return { sourceKey: "claude", label: "Claude Code" };
  }
  if (
    lo.startsWith("codex") ||
    lo.includes("codexcli") ||
    lo.includes("openai")
  ) {
    return { sourceKey: "codex", label: "Codex" };
  }
  if (lo.startsWith("antigravity") || lo.startsWith("agy")) {
    return { sourceKey: "antigravity", label: "Antigravity" };
  }
  if (lo.startsWith("opencode")) {
    return { sourceKey: "opencode", label: "OpenCode" };
  }
  if (lo === "omp" || lo.startsWith("omp_") || lo.includes("ohmypi")) {
    return { sourceKey: "omp", label: "Oh My Pi" };
  }
  if (lo === "pi" || lo.startsWith("pi_")) {
    return { sourceKey: "pi", label: "Pi" };
  }
  return { sourceKey: s, label: sourceDisplayName(s) };
}

function normalizeDriverChain(chain: string[] | undefined): NormalizedDriver[] {
  if (!chain || chain.length === 0) return [];
  const out: NormalizedDriver[] = [];
  const seen = new Set<string>();
  for (const item of chain) {
    const norm = normalizeT3Driver(item);
    const key = `${norm.sourceKey}:${norm.iconKey ?? ""}`;
    if (!seen.has(key)) {
      seen.add(key);
      out.push(norm);
    }
  }
  return out;
}

function prettyModelName(raw: string | null | undefined): string {
  if (!raw) return "";
  const s = shortenModelId(raw);
  const clean = raw.replace(/^models\//i, "").trim();
  if (s && s !== clean && !s.endsWith("…")) return s;
  const mGpt =
    /^(gpt)-(\d+(?:\.\d+)?)(?:-(codex|mini|nano|pro|astra|sol|terra|luna))?/i.exec(
      clean,
    );
  if (mGpt) {
    const suf = mGpt[3]
      ? ` ${mGpt[3].charAt(0).toUpperCase()}${mGpt[3].slice(1).toLowerCase()}`
      : "";
    return `GPT-${mGpt[2]}${suf}`;
  }
  const mGem =
    /^gemini-(\d+(?:\.\d+)?)-(pro|flash|ultra|helium|carbon|argon)(?:-lite)?/i.exec(
      clean,
    );
  if (mGem) {
    const tier =
      mGem[2].charAt(0).toUpperCase() + mGem[2].slice(1).toLowerCase();
    const lite = /flash-lite/i.test(clean) ? " Lite" : "";
    return `Gemini ${mGem[1]} ${tier}${lite}`;
  }
  const mDs =
    /^deepseek-(v?\d+(?:\.\d+)?|r1|v3|coder|chat)(?:-(pro|flash|reasoner))?/i.exec(
      clean,
    );
  if (mDs) {
    const v = mDs[1].toUpperCase();
    const suf = mDs[2]
      ? ` ${mDs[2].charAt(0).toUpperCase()}${mDs[2].slice(1).toLowerCase()}`
      : "";
    return `DeepSeek ${v}${suf}`;
  }
  return s || clean;
}

export function fmtHumanDuration(ms: number | null | undefined): string | null {
  if (ms === null || ms === undefined || !Number.isFinite(ms) || ms <= 0) {
    return null;
  }
  if (ms < 1000) return `${Math.round(ms)}ms`;
  const sec = ms / 1000;
  if (sec < 60) return `${sec.toFixed(1)}s`;
  const min = sec / 60;
  if (min < 60) return `${min.toFixed(1)}m`;
  const hr = min / 60;
  return `${hr.toFixed(1)}h`;
}

function fmtShortTime(ms: number | null | undefined): string {
  if (!ms || ms <= 0) return "-";
  const d = new Date(ms);
  if (Number.isNaN(d.getTime())) return "-";
  const mm = String(d.getMonth() + 1).padStart(2, "0");
  const dd = String(d.getDate()).padStart(2, "0");
  const hh = String(d.getHours()).padStart(2, "0");
  const mi = String(d.getMinutes()).padStart(2, "0");
  return `${mm}-${dd} ${hh}:${mi}`;
}

function statusLabel(status: string): {
  text: string;
  tone: "success" | "native" | "warn" | "danger" | "neutral";
} {
  switch (status) {
    case "consistent":
      return { text: "双端吻合 (已对账去重)", tone: "success" };
    case "native_detailed":
      return { text: "原生更详尽 (采用原生分档)", tone: "native" };
    case "native_covering":
      return { text: "原生超集覆盖 (扣除重叠)", tone: "native" };
    case "native_authoritative":
      return { text: "原生权威计量", tone: "native" };
    case "divergent":
      return { text: "数值分歧 (保留双方绝不盲扣)", tone: "danger" };
    case "native_missing":
      return { text: "仅编排侧记录 (本地原生缺失)", tone: "warn" };
    default:
      return { text: status || "已记录", tone: "neutral" };
  }
}

function unitStatusLabel(status: string): {
  text: string;
  tone: "success" | "danger" | "warn" | "neutral";
} {
  switch (status) {
    case "completed":
      return { text: "已完成", tone: "success" };
    case "failed":
    case "error":
      return { text: "失败", tone: "danger" };
    case "cancelled":
    case "aborted":
      return { text: "已取消", tone: "warn" };
    case "running":
    case "in_progress":
      return { text: "运行中", tone: "warn" };
    default:
      return { text: "已记录", tone: "neutral" };
  }
}

function locStatusText(st: string): string {
  switch (st) {
    case "consistent":
      return "一致重叠";
    case "native_covering":
      return "原生超集覆盖";
    case "divergent":
      return "行数分歧";
    case "t3_only":
      return "仅编排流记录";
    default:
      return st || "-";
  }
}

function fmtTok(n: number): string {
  if (!Number.isFinite(n)) return "-";
  if (Math.abs(n) >= 1_000_000) return `${(n / 1_000_000).toFixed(2)}M`;
  if (Math.abs(n) >= 1_000) return `${(n / 1_000).toFixed(1)}K`;
  return String(Math.round(n));
}

function summarizeWorkflowRecon(recons: ExecutionReconciliation[]): {
  label: string;
  tone: "success" | "native" | "warn" | "danger" | "neutral";
} {
  if (!recons || recons.length === 0) {
    return { label: "内部完成", tone: "neutral" };
  }
  const divergent = recons.filter((r) => r.status === "divergent").length;
  if (divergent > 0) {
    return { label: `含分歧 ${divergent}`, tone: "danger" };
  }
  const missing = recons.filter((r) => r.status === "native_missing").length;
  if (missing === recons.length) {
    return { label: `仅编排侧 ${missing}`, tone: "warn" };
  }
  const matched = recons.length - missing;
  if (missing > 0) {
    return { label: `吻合 ${matched} / 仅T3 ${missing}`, tone: "native" };
  }
  return { label: `双端吻合 ${matched}`, tone: "success" };
}

/**
 * Compute ASCII/SVG tree connector geometry for DFS-ordered units by `depth`.
 * For each node `i` at `d = units[i].depth`:
 * - `guides[k]` (for `1 <= k < d`): true if a sibling at depth `k` appears later before returning to `< k`
 * - `isLastSibling`: true if no subsequent node at depth `d` appears before returning to `< d`
 */
function computeTreeConnectors(units: OrchestrationUnit[]): {
  guides: boolean[];
  isLastSibling: boolean;
}[] {
  return units.map((u, idx) => {
    const d = Math.min(Math.max(0, u.depth), 8);
    if (d === 0) {
      return { guides: [], isLastSibling: true };
    }
    const hasSiblingLaterAtDepth = (targetDepth: number): boolean => {
      for (let j = idx + 1; j < units.length; j++) {
        const dj = Math.min(Math.max(0, units[j].depth), 8);
        if (dj < targetDepth) return false;
        if (dj === targetDepth) return true;
      }
      return false;
    };
    const guides: boolean[] = [];
    for (let k = 1; k < d; k++) {
      guides.push(hasSiblingLaterAtDepth(k));
    }
    const isLastSibling = !hasSiblingLaterAtDepth(d);
    return { guides, isLastSibling };
  });
}

type MatrixSortKey = "recent" | "cost" | "units" | "loc";
type WaterfallBarMode = "timeline" | "tokens";

export function OrchestrationFlowBoard({
  project,
  activeEnvelope,
  selectedSessionIdx,
  onSelectSession,
  onJumpToNative,
}: {
  project: AnalyzedProjectDto;
  activeEnvelope: ReportEnvelopeDto;
  selectedSessionIdx?: number | null;
  onSelectSession?: (idx: number | null) => void;
  onJumpToNative: (target: NativeSessionTargetDto) => void;
}) {
  const [selectedRecon, setSelectedRecon] =
    useState<ExecutionReconciliation | null>(null);
  const [resolvingKey, setResolvingKey] = useState<string | null>(null);
  const [resolveNote, setResolveNote] = useState<string | null>(null);
  const [matrixSort, setMatrixSort] = useState<MatrixSortKey>("recent");
  const [waterfallMode, setWaterfallMode] =
    useState<WaterfallBarMode>("timeline");

  // Internal fallback selection if parent omits `selectedSessionIdx`/`onSelectSession`
  const [fallbackSessionIdx, setFallbackSessionIdx] = useState<number | null>(
    null,
  );
  useEffect(() => {
    setFallbackSessionIdx(null);
  }, [project.project_hash]);

  const effectiveIdx =
    selectedSessionIdx !== undefined ? selectedSessionIdx : fallbackSessionIdx;

  const selectWorkflow = (idx: number | null) => {
    if (onSelectSession) {
      onSelectSession(idx);
    } else {
      setFallbackSessionIdx(idx);
    }
  };

  const effectiveEnvelope = useMemo(() => {
    if (
      effectiveIdx !== null &&
      effectiveIdx >= 0 &&
      effectiveIdx < project.sessions.length
    ) {
      return project.sessions[effectiveIdx];
    }
    return activeEnvelope;
  }, [effectiveIdx, project.sessions, activeEnvelope]);

  const isAggregateMode =
    effectiveIdx === null &&
    (effectiveEnvelope.report.orchestration?.units?.length ?? 0) === 0;

  const rep = effectiveEnvelope.report;
  const orch = rep.orchestration;
  const rawUnits: OrchestrationUnit[] = orch?.units ?? [];
  const recons: ExecutionReconciliation[] =
    !isAggregateMode && rep.reconciliation.length > 0
      ? rep.reconciliation
      : isAggregateMode
        ? project.sessions.flatMap((s) => s.report.reconciliation)
        : rep.reconciliation;

  // Synthesize the depth-0 Root Coordinator node when viewing a single T3 flow whose units start at depth >= 1
  const displayUnits: OrchestrationUnit[] = useMemo(() => {
    if (rawUnits.length === 0) return [];
    if (rawUnits.some((u) => u.depth === 0)) return rawUnits;
    const childCost = rawUnits.reduce((acc, u) => acc + (u.cost_usd ?? 0), 0);
    const rootCost = Math.max(0, rep.cost - childCost);
    const childIn = rawUnits.reduce(
      (acc, u) =>
        acc +
        u.input_tokens +
        u.cache_creation_input_tokens +
        u.cache_read_input_tokens,
      0,
    );
    const childOut = rawUnits.reduce((acc, u) => acc + u.output_tokens, 0);
    const rootIn = Math.max(
      0,
      rep.usage.input_tokens +
        rep.usage.cache_creation_input_tokens +
        rep.usage.cache_read_input_tokens -
        childIn,
    );
    const rootOut = Math.max(0, rep.usage.output_tokens - childOut);
    const rootRawDriver = orch?.provider_chain?.[0] || "t3";
    const rootDriverKey = normalizeT3Driver(rootRawDriver).sourceKey;
    const matchesRootDriver = (mdl: string): boolean => {
      const m = mdl.toLowerCase();
      if (rootDriverKey === "claude") {
        return /claude|opus|sonnet|haiku|fable/.test(m);
      }
      if (rootDriverKey === "codex") {
        return /gpt|codex|^o[134](-|$)/.test(m);
      }
      if (rootDriverKey === "antigravity") {
        return /gemini|helium|carbon|argon/.test(m);
      }
      return true;
    };

    const childTokByModel: Record<string, number> = {};
    for (const u of rawUnits) {
      if (!u.model) continue;
      childTokByModel[u.model] =
        (childTokByModel[u.model] || 0) +
        u.input_tokens +
        u.cache_creation_input_tokens +
        u.cache_read_input_tokens +
        u.output_tokens;
    }

    const residualCandidates = Object.entries(rep.usage.per_model || {})
      .map(([mdl, mu]) => {
        const tot =
          (mu.input_tokens || 0) +
          (mu.cache_creation_input_tokens || 0) +
          (mu.cache_read_input_tokens || 0) +
          (mu.output_tokens || 0);
        const residual = Math.max(0, tot - (childTokByModel[mdl] || 0));
        return { mdl, residual };
      })
      .sort((a, b) => b.residual - a.residual);

    const firstTurnModel = rep.usage.turn_stats?.[0]?.model || "";
    const rootModel =
      (firstTurnModel && matchesRootDriver(firstTurnModel)
        ? firstTurnModel
        : "") ||
      residualCandidates.find(
        (c) => c.residual > 0 && matchesRootDriver(c.mdl),
      )?.mdl ||
      rep.usage.models.find((m) => m && matchesRootDriver(m)) ||
      residualCandidates.find((c) => c.residual > 0)?.mdl ||
      firstTurnModel ||
      rep.usage.models[0] ||
      dominantModelId(rep.usage.models, rep.usage.per_model) ||
      "";

    const rootNode: OrchestrationUnit = {
      unit_id: rep.meta.session_id || "root-coordinator",
      title: rep.meta.title || "根编排协调主线程",
      status: "completed",
      origin: "root",
      provider_instance_id: "t3",
      provider_key: rootRawDriver,
      driver: rootRawDriver,
      model: rootModel,
      depth: 0,
      started_at: rep.usage.started_at,
      completed_at: rep.usage.ended_at,
      cost_usd: rootCost,
      input_tokens: rootIn,
      cache_creation_input_tokens: 0,
      cache_read_input_tokens: 0,
      output_tokens: rootOut,
      assistant_turns: Math.max(
        1,
        rep.usage.assistant_msgs -
          rawUnits.reduce((acc, u) => acc + u.assistant_turns, 0),
      ),
      partial_usage_turns: 0,
      empty_usage_skipped: 0,
      unattributed_input_tokens: 0,
      unattributed_output_tokens: 0,
      native_ref: null,
    };
    return [rootNode, ...rawUnits];
  }, [rawUnits, rep, orch]);

  const treeConnectors = useMemo(
    () => computeTreeConnectors(displayUnits),
    [displayUnits],
  );

  // Waterfall timeline bounds & max unit tokens
  const waterfallStats = useMemo(() => {
    let minStart = Infinity;
    let maxEnd = -Infinity;
    let sumUnitDurMs = 0;
    let maxTokens = 1;

    for (const u of displayUnits) {
      if (u.started_at && u.started_at > 0) {
        minStart = Math.min(minStart, u.started_at);
      }
      if (u.completed_at && u.completed_at > 0) {
        maxEnd = Math.max(maxEnd, u.completed_at);
      }
      if (
        u.depth > 0 &&
        u.started_at &&
        u.completed_at &&
        u.completed_at > u.started_at
      ) {
        sumUnitDurMs += u.completed_at - u.started_at;
      }
      const tot =
        u.input_tokens +
        u.cache_creation_input_tokens +
        u.cache_read_input_tokens +
        u.output_tokens +
        u.unattributed_input_tokens +
        u.unattributed_output_tokens;
      if (tot > maxTokens) maxTokens = tot;
    }

    const hasTimeBounds =
      Number.isFinite(minStart) &&
      Number.isFinite(maxEnd) &&
      maxEnd > minStart;
    const wallSpanMs = hasTimeBounds ? maxEnd - minStart : 0;
    const speedup =
      wallSpanMs > 1000 && sumUnitDurMs > wallSpanMs * 1.05
        ? sumUnitDurMs / wallSpanMs
        : null;

    return {
      hasTimeBounds,
      minStart: hasTimeBounds ? minStart : 0,
      maxEnd: hasTimeBounds ? maxEnd : 0,
      wallSpanMs,
      speedup,
      maxTokens,
    };
  }, [displayUnits]);

  // Project-wide Driver Chain across all sessions when in aggregate mode
  const normalizedChain = useMemo(() => {
    if (!isAggregateMode && orch?.provider_chain?.length) {
      return normalizeDriverChain(orch.provider_chain);
    }
    const allProviders = project.sessions.flatMap(
      (s) => s.report.orchestration?.provider_chain ?? [],
    );
    return normalizeDriverChain(allProviders);
  }, [isAggregateMode, orch, project.sessions]);

  const totalProjectSubUnits = useMemo(
    () =>
      project.sessions.reduce(
        (acc, s) => acc + (s.report.orchestration?.units?.length ?? 0),
        0,
      ),
    [project.sessions],
  );

  // Project Orchestration Workflows Matrix rows
  const workflowMatrixRows = useMemo(() => {
    const rows = project.sessions.map((sEnv, origIdx) => {
      const sRep = sEnv.report;
      const sOrch = sRep.orchestration;
      const sUnits = sOrch?.units ?? [];
      const chain = normalizeDriverChain(
        sOrch?.provider_chain?.length
          ? sOrch.provider_chain
          : sUnits.map((u) => u.driver || u.provider_key),
      );
      const maxDepth = sUnits.reduce((m, u) => Math.max(m, u.depth), 0);
      const totTok =
        sRep.usage.input_tokens +
        sRep.usage.cache_creation_input_tokens +
        sRep.usage.cache_read_input_tokens +
        sRep.usage.output_tokens;
      const unattrTok =
        sRep.usage.unattributed_input_tokens +
        sRep.usage.unattributed_output_tokens;
      const durMs =
        sRep.usage.session_duration_ms && sRep.usage.session_duration_ms > 0
          ? sRep.usage.session_duration_ms
          : sRep.usage.started_at &&
              sRep.usage.ended_at &&
              sRep.usage.ended_at > sRep.usage.started_at
            ? sRep.usage.ended_at - sRep.usage.started_at
            : null;
      const domModel = dominantModelId(
        sRep.usage.models,
        sRep.usage.per_model,
      );
      const reconBadge = summarizeWorkflowRecon(sRep.reconciliation);
      const ts = sRep.usage.ended_at ?? sRep.usage.started_at ?? 0;

      return {
        origIdx,
        env: sEnv,
        title:
          sRep.meta.title ||
          sRep.meta.session_id ||
          `编排工作流 #${origIdx + 1}`,
        sessionId: sRep.meta.session_id,
        ts,
        durHuman: fmtHumanDuration(durMs),
        domModel,
        chain,
        unitCount: sUnits.length,
        maxDepth,
        cost: sRep.cost,
        totTok,
        unattrTok,
        netLoc: sRep.net_loc ?? 0,
        added: sRep.code_added ?? 0,
        deleted: sRep.code_deleted ?? 0,
        reconBadge,
      };
    });

    const maxCost = Math.max(1e-6, ...rows.map((r) => r.cost));

    const sorted = [...rows].sort((a, b) => {
      if (matrixSort === "cost") return b.cost - a.cost;
      if (matrixSort === "units") return b.unitCount - a.unitCount;
      if (matrixSort === "loc") return b.netLoc - a.netLoc;
      return b.ts - a.ts;
    });

    return { sorted, maxCost };
  }, [project.sessions, matrixSort]);

  const unattributedTokens =
    rep.usage.unattributed_input_tokens + rep.usage.unattributed_output_tokens;
  const ledger = project.reconciliation_ledger;
  const locOverlap = recons.reduce(
    (acc, r) => acc + (r.loc_overlap_added - r.loc_overlap_deleted),
    0,
  );
  const userMsgOverlap = recons.reduce(
    (acc, r) => acc + (r.user_msg_overlap || 0),
    0,
  );

  // Build map from native_id -> ExecutionReconciliation for instant lookup on DAG nodes
  const reconByNativeId = useMemo(() => {
    const m = new Map<string, ExecutionReconciliation>();
    for (const r of recons) {
      if (r.native_id) m.set(r.native_id, r);
    }
    return m;
  }, [recons]);

  const handleJump = async (r: ExecutionReconciliation) => {
    const normSrc = normalizeT3Driver(r.source).sourceKey;
    setResolvingKey(r.key);
    setResolveNote(null);
    try {
      const target = await desktopApi.resolveNativeSession(
        normSrc,
        r.native_id,
        r.native_path,
      );
      if (target.found && target.project_ref) {
        setSelectedRecon(null);
        onJumpToNative(target);
      } else {
        setResolveNote(target.note);
      }
    } catch (err) {
      setResolveNote(String(err));
    } finally {
      setResolvingKey(null);
    }
  };

  const handleJumpNativeRef = async (
    unitId: string,
    nRef: NativeExecutionRef,
  ) => {
    const normSrc = normalizeT3Driver(nRef.driver).sourceKey;
    const matchedRecon = reconByNativeId.get(nRef.native_id);
    const key = `unit:${unitId}`;
    setResolvingKey(key);
    setResolveNote(null);
    try {
      const target = await desktopApi.resolveNativeSession(
        normSrc,
        nRef.native_id,
        matchedRecon?.native_path ?? null,
      );
      if (target.found && target.project_ref) {
        onJumpToNative(target);
      } else {
        setResolveNote(target.note);
      }
    } catch (err) {
      setResolveNote(String(err));
    } finally {
      setResolvingKey(null);
    }
  };

  // 4-Segment Reconciliation Ledger computation
  const ledgerSegments = useMemo(() => {
    if (!ledger) return null;
    const matched = Math.max(0, ledger.duplicate_t3 || 0);
    const t3Only = Math.max(0, ledger.t3_only || 0);
    const nativeOnly = Math.max(0, ledger.native_only || 0);
    const conflict = Math.max(0, ledger.conflict || 0);
    const total = matched + t3Only + nativeOnly + conflict;
    return {
      total,
      items: [
        {
          key: "matched",
          label: "双端吻合",
          tokens: matched,
          pct: total > 0 ? (matched / total) * 100 : 0,
          color: "#10b981",
          tip: "T3 编排流与本地原生执行器计量吻合，已在项目聚合中自动扣除重叠",
        },
        {
          key: "t3_only",
          label: "仅编排侧",
          tokens: t3Only,
          pct: total > 0 ? (t3Only / total) * 100 : 0,
          color: "#06b6d4",
          tip: "仅在 T3 控制面记录的 Token（无外部原生文件或本地日志已清理）",
        },
        {
          key: "native_only",
          label: "仅原生侧",
          tokens: nativeOnly,
          pct: total > 0 ? (nativeOnly / total) * 100 : 0,
          color: "#3b82f6",
          tip: "原生执行器超集覆盖或独立会话产生的额外详尽 Token",
        },
        {
          key: "conflict",
          label: "数值分歧",
          tokens: conflict,
          pct: total > 0 ? (conflict / total) * 100 : 0,
          color: "#ef4444",
          tip: "双端存在计量分歧，严格保留双方原始记录，绝不盲目扣减",
        },
      ],
    };
  }, [ledger]);

  return (
    <div style={{ display: "flex", flexDirection: "column", gap: 16 }}>
      {/* Orchestration Control-Plane Header Card */}
      <div
        className="card"
        style={{
          background:
            "linear-gradient(135deg, rgba(6, 182, 212, 0.13) 0%, rgba(19, 23, 32, 0.96) 68%)",
          borderColor: "rgba(6, 182, 212, 0.28)",
        }}
      >
        <div
          style={{
            display: "flex",
            alignItems: "center",
            justifyContent: "space-between",
            gap: 12,
            flexWrap: "wrap",
          }}
        >
          <div>
            <div
              style={{
                display: "flex",
                alignItems: "center",
                gap: 8,
                flexWrap: "wrap",
              }}
            >
              <Badge tone="orch">
                <SourceIcon source="t3" size={12} />
                <span>T3 编排流</span>
              </Badge>
              <MeteringBadge badge={effectiveEnvelope.metering_badge} />

              {normalizedChain.length > 0 && (
                <span
                  style={{
                    display: "inline-flex",
                    alignItems: "center",
                    gap: 6,
                    fontSize: 12,
                    color: "var(--fg-secondary)",
                    marginLeft: 2,
                  }}
                >
                  <span>执行器链路：</span>
                  {normalizedChain.map((drv, idx) => (
                    <React.Fragment key={`${drv.sourceKey}-${idx}`}>
                      {idx > 0 && (
                        <ArrowRight
                          size={11}
                          style={{ color: "var(--fg-muted)" }}
                        />
                      )}
                      <span
                        style={{
                          display: "inline-flex",
                          alignItems: "center",
                          gap: 5,
                          padding: "2px 8px",
                          borderRadius: 999,
                          background: "rgba(255, 255, 255, 0.06)",
                          color: "var(--fg-primary)",
                          fontWeight: 550,
                          fontSize: 11.5,
                        }}
                      >
                        <SourceIcon
                          source={drv.sourceKey}
                          iconKey={drv.iconKey}
                          size={13}
                          title={drv.label}
                        />
                        <span>{drv.label}</span>
                      </span>
                    </React.Fragment>
                  ))}
                </span>
              )}
            </div>

            <div
              style={{
                marginTop: 6,
                fontSize: 12,
                color: "var(--fg-secondary)",
              }}
            >
              {effectiveEnvelope.metering_badge.detail}
            </div>
          </div>

          <div
            className="tcer-num"
            style={{ display: "flex", gap: 8, flexWrap: "wrap" }}
          >
            {isAggregateMode ? (
              <>
                <Badge tone="orch">
                  根工作流 {project.sessions.length} 条
                </Badge>
                <Badge tone="neutral">
                  委派子任务 {totalProjectSubUnits} 个
                </Badge>
              </>
            ) : (
              <Badge tone="neutral">子任务 {rawUnits.length} 个</Badge>
            )}
            <Badge tone="neutral">关联本地会话 {recons.length} 条</Badge>
            {unattributedTokens > 0 && (
              <Badge
                tone="warn"
                title="未标明具体模型的 Token 单独统计，绝不套用默认单价"
              >
                未归因 Token {fmtTok(unattributedTokens)}
              </Badge>
            )}
          </div>
        </div>
      </div>

      {/* Top KPI Summary Deck */}
      <div className="kpi-grid">
        <KpiCard
          label="已归因成本"
          value={
            effectiveEnvelope.display_values.cost ?? `$${rep.cost.toFixed(2)}`
          }
          sub={
            rep.usage.partial_usage_turns > 0
              ? `含 ${rep.usage.partial_usage_turns} 个部分记录回合`
              : "按精确模型单价分桶计算"
          }
        />
        <KpiCard
          label="未归因 Token"
          value={fmtTok(unattributedTokens)}
          sub={`输入 ${fmtTok(rep.usage.unattributed_input_tokens)} / 输出 ${fmtTok(
            rep.usage.unattributed_output_tokens,
          )}`}
          tip="T3 未指明具体模型的 otherUsage 单独建账，绝不编入模型单价"
        />
        <KpiCard
          label="双端吻合重叠"
          value={ledger ? fmtTok(ledger.duplicate_t3) : "0"}
          sub={
            recons.length > 0
              ? `重叠净增 ${locOverlap} 行，重叠提问 ${userMsgOverlap} 条`
              : "无跨平面重叠记录"
          }
        />
        <KpiCard
          label="分歧保留 Token"
          value={ledger ? fmtTok(ledger.conflict) : "0"}
          sub="数值不一致时保留双方原始记录，绝不盲扣"
        />
      </div>

      {/* 4-Segment Visual ReconciliationLedger Bar */}
      {ledgerSegments && ledgerSegments.total > 0 && (
        <div className="card" style={{ padding: "12px 15px" }}>
          <div
            style={{
              display: "flex",
              alignItems: "center",
              justifyContent: "space-between",
              gap: 10,
              flexWrap: "wrap",
              marginBottom: 9,
            }}
          >
            <div style={{ display: "flex", alignItems: "center", gap: 8 }}>
              <Layers size={14} style={{ color: "#22d3ee" }} />
              <h3 className="card-title" style={{ margin: 0 }}>
                跨平面 Token 对账账本
              </h3>
              <span
                style={{ fontSize: 11.5, color: "var(--fg-muted)" }}
              >
                编排平面与本地原生执行器四分位核对分布
              </span>
            </div>
            <span
              className="tcer-num"
              style={{ fontSize: 11.5, color: "var(--fg-secondary)" }}
            >
              对账总量 {fmtTok(ledgerSegments.total)} tok
            </span>
          </div>

          <div
            style={{
              height: 10,
              borderRadius: 999,
              overflow: "hidden",
              display: "flex",
              background: "rgba(255, 255, 255, 0.05)",
              gap: 1.5,
              marginBottom: 10,
            }}
          >
            {ledgerSegments.items.map((seg) =>
              seg.tokens > 0 ? (
                <div
                  key={seg.key}
                  title={`${seg.label}: ${seg.tokens.toLocaleString()} Token (${seg.pct.toFixed(1)}%)\n${seg.tip}`}
                  style={{
                    width: `${Math.max(1.5, seg.pct)}%`,
                    background: seg.color,
                    transition: "width 0.2s ease",
                  }}
                />
              ) : null,
            )}
          </div>

          <div
            className="tcer-num"
            style={{
              display: "grid",
              gridTemplateColumns: "repeat(auto-fit, minmax(170px, 1fr))",
              gap: 8,
            }}
          >
            {ledgerSegments.items.map((seg) => (
              <div
                key={seg.key}
                title={seg.tip}
                style={{
                  display: "flex",
                  alignItems: "center",
                  justifyContent: "space-between",
                  padding: "6px 10px",
                  borderRadius: 6,
                  background: "rgba(255, 255, 255, 0.025)",
                  fontSize: 11.5,
                }}
              >
                <span
                  style={{
                    display: "inline-flex",
                    alignItems: "center",
                    gap: 6,
                    color: "var(--fg-secondary)",
                  }}
                >
                  <span
                    style={{
                      width: 8,
                      height: 8,
                      borderRadius: 2,
                      background: seg.color,
                      display: "inline-block",
                    }}
                  />
                  <span>{seg.label}</span>
                </span>
                <span>
                  <strong style={{ color: "var(--fg-primary)" }}>
                    {fmtTok(seg.tokens)}
                  </strong>{" "}
                  <span style={{ color: "var(--fg-muted)", fontSize: 10.5 }}>
                    ({seg.pct.toFixed(0)}%)
                  </span>
                </span>
              </div>
            ))}
          </div>
        </div>
      )}

      {/* Main Stage: Project Orchestration Workflows Matrix (when aggregate) OR Single-Workflow Langfuse Agent Graph / Waterfall */}
      {isAggregateMode ? (
        <div className="card">
          <div
            className="card-header"
            style={{
              display: "flex",
              alignItems: "center",
              justifyContent: "space-between",
              gap: 10,
              flexWrap: "wrap",
              marginBottom: 10,
            }}
          >
            <div style={{ display: "flex", alignItems: "center", gap: 8 }}>
              <GitBranch size={15} style={{ color: "#22d3ee" }} />
              <h3 className="card-title" style={{ margin: 0 }}>
                项目编排工作流矩阵 ({project.sessions.length})
              </h3>
              <span style={{ fontSize: 11.5, color: "var(--fg-muted)" }}>
                点击任意根工作流即刻展开多执行器调用树与时序瀑布
              </span>
            </div>

            <div className="pill-strip">
              {(
                [
                  ["recent", "最新执行"],
                  ["cost", "成本最高"],
                  ["units", "子任务数"],
                  ["loc", "代码净增"],
                ] as [MatrixSortKey, string][]
              ).map(([sk, sl]) => (
                <button
                  key={sk}
                  type="button"
                  className={`pill-btn ${matrixSort === sk ? "active" : ""}`}
                  onClick={() => setMatrixSort(sk)}
                >
                  {sl}
                </button>
              ))}
            </div>
          </div>

          {workflowMatrixRows.sorted.length === 0 ? (
            <EmptyState
              title="当前项目暂无 T3 编排工作流记录"
              description="请确认当前时间筛选范围或切换其他编排项目。"
            />
          ) : (
            <div className="data-table-wrap">
              <table className="data-table">
                <thead>
                  <tr>
                    <th>根编排工作流</th>
                    <th>计量完整度</th>
                    <th>执行器调用链</th>
                    <th className="num">委派规模</th>
                    <th className="num">已归因成本 / Token</th>
                    <th className="num">代码净增</th>
                    <th>对账状态</th>
                    <th className="num">操作</th>
                  </tr>
                </thead>
                <tbody>
                  {workflowMatrixRows.sorted.map((row) => {
                    const badgeKind = row.env.metering_badge.kind;
                    const costStr =
                      badgeKind === "unmetered"
                        ? "-"
                        : badgeKind === "lower_bound"
                          ? `≥ $${row.cost.toFixed(2)}`
                          : `$${row.cost.toFixed(2)}`;
                    const costBarPct = Math.min(
                      100,
                      (row.cost / workflowMatrixRows.maxCost) * 100,
                    );

                    return (
                      <tr
                        key={`${row.sessionId ?? row.origIdx}-${row.origIdx}`}
                        style={{ cursor: "pointer" }}
                        onClick={() => selectWorkflow(row.origIdx)}
                      >
                        <td style={{ maxWidth: 280 }}>
                          <div
                            style={{
                              fontWeight: 600,
                              color: "var(--fg-primary)",
                              overflow: "hidden",
                              textOverflow: "ellipsis",
                              whiteSpace: "nowrap",
                            }}
                            title={row.title}
                          >
                            {row.title}
                          </div>
                          <div
                            className="tcer-num"
                            style={{
                              display: "flex",
                              alignItems: "center",
                              gap: 8,
                              fontSize: 11,
                              color: "var(--fg-muted)",
                              marginTop: 2,
                            }}
                          >
                            <span>{fmtShortTime(row.ts)}</span>
                            {row.durHuman && (
                              <span
                                style={{
                                  display: "inline-flex",
                                  alignItems: "center",
                                  gap: 3,
                                }}
                              >
                                <Clock size={10} />
                                {row.durHuman}
                              </span>
                            )}
                            {row.domModel && (
                              <span
                                style={{
                                  display: "inline-flex",
                                  alignItems: "center",
                                  gap: 4,
                                  color: "var(--fg-secondary)",
                                }}
                                title={row.domModel}
                              >
                                <VendorIcon model={row.domModel} size={11} />
                                {prettyModelName(row.domModel)}
                              </span>
                            )}
                          </div>
                        </td>

                        <td>
                          <div
                            style={{
                              display: "flex",
                              flexDirection: "column",
                              alignItems: "flex-start",
                              gap: 3,
                            }}
                          >
                            <MeteringBadge
                              badge={row.env.metering_badge}
                              compact
                            />
                            {row.unattrTok > 0 && (
                              <span
                                className="tcer-num"
                                style={{ fontSize: 10.5, color: "#fcd34d" }}
                              >
                                未归因 {fmtTok(row.unattrTok)}
                              </span>
                            )}
                          </div>
                        </td>

                        <td>
                          <div
                            style={{
                              display: "inline-flex",
                              alignItems: "center",
                              gap: 5,
                              flexWrap: "wrap",
                            }}
                          >
                            {(row.chain.length > 0
                              ? row.chain
                              : [{ sourceKey: "t3", label: "T3 Code" }]
                            ).map((drv, i) => (
                              <React.Fragment key={`${drv.sourceKey}-${i}`}>
                                {i > 0 && (
                                  <ArrowRight
                                    size={10}
                                    style={{ color: "var(--fg-muted)" }}
                                  />
                                )}
                                <span
                                  title={drv.label}
                                  style={{
                                    display: "inline-flex",
                                    alignItems: "center",
                                    gap: 4,
                                    padding: "2px 6px",
                                    borderRadius: 5,
                                    background: "rgba(255, 255, 255, 0.045)",
                                    fontSize: 11,
                                  }}
                                >
                                  <SourceIcon
                                    source={drv.sourceKey}
                                    iconKey={drv.iconKey}
                                    size={13}
                                    title={drv.label}
                                  />
                                  <span>{drv.label}</span>
                                </span>
                              </React.Fragment>
                            ))}
                          </div>
                        </td>

                        <td className="num tcer-num">
                          <span style={{ fontWeight: 600 }}>
                            {row.unitCount} 单元
                          </span>
                          {row.maxDepth > 0 && (
                            <div
                              style={{
                                fontSize: 10.5,
                                color: "var(--fg-muted)",
                              }}
                            >
                              深度 L{row.maxDepth}
                            </div>
                          )}
                        </td>

                        <td className="num tcer-num" style={{ minWidth: 132 }}>
                          <div
                            style={{
                              color:
                                badgeKind === "unmetered"
                                  ? "var(--fg-muted)"
                                  : "var(--metric-cost)",
                              fontWeight: 650,
                            }}
                          >
                            {costStr}
                          </div>
                          <div
                            style={{
                              fontSize: 11,
                              color: "var(--fg-secondary)",
                            }}
                          >
                            {fmtTok(row.totTok)} tok
                          </div>
                          {row.cost > 0 && (
                            <div
                              style={{
                                marginTop: 3,
                                height: 3,
                                borderRadius: 999,
                                background: "rgba(255,255,255,0.06)",
                                overflow: "hidden",
                              }}
                            >
                              <div
                                style={{
                                  width: `${Math.max(4, costBarPct)}%`,
                                  height: "100%",
                                  background: "#f59e0b",
                                  marginLeft: "auto",
                                }}
                              />
                            </div>
                          )}
                        </td>

                        <td className="num tcer-num">
                          <div
                            style={{
                              fontWeight: 600,
                              color:
                                row.netLoc > 0
                                  ? "var(--fg-primary)"
                                  : "var(--fg-secondary)",
                            }}
                          >
                            {row.netLoc >= 0 ? `+${row.netLoc}` : row.netLoc} 行
                          </div>
                          {(row.added > 0 || row.deleted > 0) && (
                            <div style={{ fontSize: 10.5 }}>
                              <span style={{ color: "#86efac" }}>
                                +{row.added}
                              </span>{" "}
                              <span style={{ color: "#fca5a5" }}>
                                -{row.deleted}
                              </span>
                            </div>
                          )}
                        </td>

                        <td>
                          <Badge tone={row.reconBadge.tone}>
                            {row.reconBadge.label}
                          </Badge>
                        </td>

                        <td className="num">
                          <button
                            type="button"
                            className="btn btn-sm btn-subtle-accent"
                            onClick={(e) => {
                              e.stopPropagation();
                              selectWorkflow(row.origIdx);
                            }}
                          >
                            <span>编排树</span>
                            <ArrowRight size={12} />
                          </button>
                        </td>
                      </tr>
                    );
                  })}
                </tbody>
              </table>
            </div>
          )}
        </div>
      ) : (
        /* Single-Workflow Langfuse Agent Graph & Execution Waterfall */
        <div className="card">
          <div
            className="card-header"
            style={{
              display: "flex",
              alignItems: "center",
              justifyContent: "space-between",
              gap: 10,
              flexWrap: "wrap",
              marginBottom: 12,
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
              {project.sessions.length > 1 && (
                <button
                  type="button"
                  className="btn btn-sm"
                  onClick={() => selectWorkflow(null)}
                  title="返回项目编排工作流矩阵"
                >
                  <ArrowLeft size={12} />
                  <span>全部工作流 ({project.sessions.length})</span>
                </button>
              )}
              <h3 className="card-title" style={{ margin: 0 }}>
                多智能体执行拓扑与时序瀑布
              </h3>
              {waterfallStats.wallSpanMs > 0 && (
                <Badge tone="neutral">
                  <Clock size={11} />
                  <span className="tcer-num">
                    总墙钟 {fmtHumanDuration(waterfallStats.wallSpanMs)}
                  </span>
                </Badge>
              )}
              {waterfallStats.speedup !== null && (
                <Badge
                  tone="orch"
                  title="各委派子单元累计执行时长 ÷ 工作流总墙钟跨度"
                >
                  <span className="tcer-num">
                    并行度 {waterfallStats.speedup.toFixed(2)}x
                  </span>
                </Badge>
              )}
            </div>

            <div
              style={{
                display: "flex",
                alignItems: "center",
                gap: 10,
                flexWrap: "wrap",
              }}
            >
              {resolveNote && (
                <span
                  style={{
                    fontSize: 11.5,
                    color: "#fcd34d",
                    display: "inline-flex",
                    alignItems: "center",
                    gap: 4,
                  }}
                >
                  <ShieldAlert size={12} />
                  {resolveNote}
                </span>
              )}
              <SegmentedTabs
                tabs={[
                  { id: "timeline", label: "时间轴瀑布" },
                  { id: "tokens", label: "Token 构成条" },
                ]}
                active={waterfallMode}
                onChange={(m) => setWaterfallMode(m)}
              />
            </div>
          </div>

          {displayUnits.length === 0 ? (
            <EmptyState
              title="该编排记录未包含子执行单元明细"
              description="当前线程在顶层直接结束，未产生委派子任务。"
            />
          ) : (
            <div style={{ display: "flex", flexDirection: "column", gap: 6 }}>
              {displayUnits.map((u, idx) => {
                const attrTok =
                  u.input_tokens +
                  u.cache_creation_input_tokens +
                  u.cache_read_input_tokens +
                  u.output_tokens;
                const unattrTok =
                  u.unattributed_input_tokens + u.unattributed_output_tokens;
                const totalNodeTok = attrTok + unattrTok;

                const durMs =
                  u.started_at &&
                  u.completed_at &&
                  u.completed_at >= u.started_at
                    ? u.completed_at - u.started_at
                    : null;
                const durHuman = fmtHumanDuration(durMs);
                const uSt = unitStatusLabel(u.status);
                const normDrv = normalizeT3Driver(
                  u.driver || u.provider_key || "t3",
                );
                const conn = treeConnectors[idx];
                const depthClamped = Math.min(Math.max(0, u.depth), 8);

                // Waterfall geometry
                let spanOffsetPct = 0;
                let spanWidthPct = 100;
                if (
                  waterfallStats.hasTimeBounds &&
                  u.started_at &&
                  u.started_at >= waterfallStats.minStart
                ) {
                  spanOffsetPct = Math.min(
                    96,
                    Math.max(
                      0,
                      ((u.started_at - waterfallStats.minStart) /
                        waterfallStats.wallSpanMs) *
                        100,
                    ),
                  );
                  const endTs =
                    u.completed_at && u.completed_at >= u.started_at
                      ? u.completed_at
                      : u.started_at;
                  spanWidthPct = Math.max(
                    3.5,
                    Math.min(
                      100 - spanOffsetPct,
                      ((endTs - u.started_at) / waterfallStats.wallSpanMs) *
                        100,
                    ),
                  );
                }

                const tokScalePct =
                  waterfallStats.maxTokens > 0
                    ? Math.max(
                        4,
                        (totalNodeTok / waterfallStats.maxTokens) * 100,
                      )
                    : 0;
                const crPct =
                  totalNodeTok > 0
                    ? (u.cache_read_input_tokens / totalNodeTok) * 100
                    : 0;
                const cwPct =
                  totalNodeTok > 0
                    ? (u.cache_creation_input_tokens / totalNodeTok) * 100
                    : 0;
                const inPct =
                  totalNodeTok > 0 ? (u.input_tokens / totalNodeTok) * 100 : 0;
                const outPct =
                  totalNodeTok > 0 ? (u.output_tokens / totalNodeTok) * 100 : 0;
                const unattrPct =
                  totalNodeTok > 0 ? (unattrTok / totalNodeTok) * 100 : 0;

                const normRefDrv = u.native_ref
                  ? normalizeT3Driver(u.native_ref.driver)
                  : null;
                const matchedRecon = u.native_ref
                  ? reconByNativeId.get(u.native_ref.native_id)
                  : undefined;
                const isResolvingUnit = resolvingKey === `unit:${u.unit_id}`;

                return (
                  <div
                    key={`${u.unit_id}-${idx}`}
                    style={{
                      display: "flex",
                      alignItems: "stretch",
                    }}
                  >
                    {/* Tree Connector Rails by Depth */}
                    {depthClamped > 0 && (
                      <div
                        aria-hidden="true"
                        style={{
                          display: "flex",
                          alignItems: "stretch",
                          flexShrink: 0,
                          userSelect: "none",
                        }}
                      >
                        {conn.guides.map((hasContinuation, gIdx) => (
                          <div
                            key={gIdx}
                            style={{
                              width: 22,
                              position: "relative",
                            }}
                          >
                            {hasContinuation && (
                              <div
                                style={{
                                  position: "absolute",
                                  left: 10,
                                  top: -6,
                                  bottom: -6,
                                  width: 1.5,
                                  background: "rgba(6, 182, 212, 0.28)",
                                }}
                              />
                            )}
                          </div>
                        ))}

                        {/* Immediate parent branch elbow (`├─` or `└─`) */}
                        <div
                          style={{
                            width: 24,
                            position: "relative",
                          }}
                        >
                          <div
                            style={{
                              position: "absolute",
                              left: 10,
                              top: -6,
                              height: conn.isLastSibling ? "calc(50% + 6px)" : "calc(100% + 12px)",
                              width: 1.5,
                              background: "rgba(6, 182, 212, 0.36)",
                            }}
                          />
                          <div
                            style={{
                              position: "absolute",
                              left: 10,
                              top: "50%",
                              width: 13,
                              height: 1.5,
                              background: "rgba(6, 182, 212, 0.36)",
                            }}
                          />
                        </div>
                      </div>
                    )}

                    {/* Node Card */}
                    <div
                      style={{
                        flex: 1,
                        minWidth: 0,
                        padding: "10px 13px",
                        borderRadius: 8,
                        background:
                          u.depth === 0
                            ? "rgba(6, 182, 212, 0.075)"
                            : "rgba(15, 18, 25, 0.72)",
                        border: "1px solid var(--border-subtle)",
                        borderLeft: `3px solid ${
                          u.status === "failed" || u.status === "error"
                            ? "#ef4444"
                            : u.depth === 0
                              ? "#06b6d4"
                              : "#3b82f6"
                        }`,
                        display: "grid",
                        gridTemplateColumns: "minmax(260px, 1.45fr) minmax(220px, 1fr)",
                        alignItems: "center",
                        gap: 14,
                      }}
                    >
                      {/* Left Column: Agent Identity, Model, Native Jump */}
                      <div
                        style={{
                          display: "flex",
                          flexDirection: "column",
                          gap: 5,
                          minWidth: 0,
                        }}
                      >
                        <div
                          style={{
                            display: "flex",
                            alignItems: "center",
                            gap: 7,
                            flexWrap: "wrap",
                          }}
                        >
                          <Badge tone={u.depth === 0 ? "orch" : "native"}>
                            {u.depth === 0 ? "主协调器" : `L${u.depth} 委派`}
                          </Badge>

                          <span
                            style={{
                              display: "inline-flex",
                              alignItems: "center",
                              gap: 5,
                              padding: "2px 7px",
                              borderRadius: 5,
                              background: "rgba(255, 255, 255, 0.05)",
                              fontSize: 11.5,
                              fontWeight: 550,
                            }}
                            title={`执行驱动: ${normDrv.label} (${u.driver || u.provider_key || "t3"})`}
                          >
                            <SourceIcon
                              source={normDrv.sourceKey}
                              iconKey={normDrv.iconKey}
                              size={13}
                              title={normDrv.label}
                            />
                            <span>{normDrv.label}</span>
                          </span>

                          <strong
                            style={{
                              fontSize: 13,
                              overflow: "hidden",
                              textOverflow: "ellipsis",
                              whiteSpace: "nowrap",
                              maxWidth: 320,
                            }}
                            title={u.title || u.unit_id}
                          >
                            {u.title || u.unit_id}
                          </strong>

                          {u.model && (
                            <span
                              style={{
                                display: "inline-flex",
                                alignItems: "center",
                                gap: 5,
                                padding: "1px 7px",
                                borderRadius: 999,
                                background: "rgba(255, 255, 255, 0.045)",
                                fontSize: 11,
                                color: "var(--fg-secondary)",
                              }}
                              title={u.model}
                            >
                              <VendorIcon model={u.model} size={12} />
                              <span>{prettyModelName(u.model)}</span>
                            </span>
                          )}

                          <Badge tone={uSt.tone}>{uSt.text}</Badge>
                        </div>

                        <div
                          className="tcer-num"
                          style={{
                            fontSize: 11.5,
                            color: "var(--fg-muted)",
                            display: "flex",
                            alignItems: "center",
                            gap: 10,
                            flexWrap: "wrap",
                          }}
                        >
                          <span>
                            单元 <span className="tcer-mono">{u.unit_id.slice(0, 14)}</span>
                          </span>

                          {durHuman && (
                            <span
                              style={{
                                display: "inline-flex",
                                alignItems: "center",
                                gap: 4,
                                color: "var(--fg-secondary)",
                              }}
                            >
                              <Clock size={11} />
                              <span>耗时 {durHuman}</span>
                            </span>
                          )}

                          <span>
                            {u.assistant_turns} 回合
                            {u.partial_usage_turns > 0
                              ? `（部分计量 ${u.partial_usage_turns} 轮）`
                              : ""}
                          </span>

                          {u.native_ref && normRefDrv && (
                            <button
                              type="button"
                              className="btn btn-sm"
                              disabled={isResolvingUnit}
                              onClick={() =>
                                void handleJumpNativeRef(
                                  u.unit_id,
                                  u.native_ref!,
                                )
                              }
                              title={`强关联本地 ${normRefDrv.label} 会话 (${u.native_ref.native_id})，点击一键定位原生转录`}
                              style={{
                                padding: "1px 8px",
                                height: 21,
                                fontSize: 11,
                                gap: 4,
                                borderColor: "rgba(59, 130, 246, 0.38)",
                                background: "rgba(59, 130, 246, 0.12)",
                                color: "#93c5fd",
                              }}
                            >
                              <SourceIcon
                                source={normRefDrv.sourceKey}
                                iconKey={normRefDrv.iconKey}
                                size={11}
                              />
                              <span>
                                {isResolvingUnit
                                  ? "定位中…"
                                  : "跳转原生会话"}
                              </span>
                              <ExternalLink size={10} />
                            </button>
                          )}

                          {matchedRecon && (
                            <Badge
                              tone={statusLabel(matchedRecon.status).tone}
                              title={matchedRecon.note}
                            >
                              {
                                statusLabel(matchedRecon.status).text.split(
                                  " ",
                                )[0]
                              }
                            </Badge>
                          )}
                        </div>
                      </div>

                      {/* Right Column: Waterfall Bar + Cost & Token Telemetry */}
                      <div
                        className="tcer-num"
                        style={{
                          display: "flex",
                          flexDirection: "column",
                          gap: 5,
                        }}
                      >
                        <div
                          style={{
                            display: "flex",
                            alignItems: "baseline",
                            justifyContent: "space-between",
                            gap: 8,
                            fontSize: 12,
                          }}
                        >
                          <span
                            style={{
                              fontSize: 11,
                              color: "var(--fg-muted)",
                            }}
                          >
                            {waterfallMode === "timeline" &&
                            waterfallStats.hasTimeBounds &&
                            u.started_at
                              ? `+${
                                  fmtHumanDuration(
                                    Math.max(
                                      1,
                                      u.started_at - waterfallStats.minStart,
                                    ),
                                  ) || "0s"
                                }`
                              : unattrTok > 0
                                ? `含未归因 ${fmtTok(unattrTok)}`
                                : `已归因 ${fmtTok(attrTok)}`}
                          </span>

                          <span
                            style={{
                              fontWeight: 650,
                              display: "inline-flex",
                              gap: 8,
                              alignItems: "baseline",
                            }}
                          >
                            <span style={{ color: "var(--metric-cost)" }}>
                              {u.cost_usd !== null
                                ? `$${u.cost_usd.toFixed(3)}`
                                : "-"}
                            </span>
                            <span style={{ color: "var(--fg-primary)" }}>
                              {fmtTok(totalNodeTok)} tok
                            </span>
                          </span>
                        </div>

                        {/* Visual Waterfall Track */}
                        {waterfallMode === "timeline" &&
                        waterfallStats.hasTimeBounds &&
                        u.started_at ? (
                          <div
                            title={`开始: ${fmtShortTime(u.started_at)}${
                              durHuman ? `  持续: ${durHuman}` : ""
                            }  Token: ${totalNodeTok.toLocaleString()}`}
                            style={{
                              position: "relative",
                              height: 8,
                              borderRadius: 999,
                              background: "rgba(255, 255, 255, 0.055)",
                              overflow: "hidden",
                            }}
                          >
                            <div
                              style={{
                                position: "absolute",
                                left: `${spanOffsetPct}%`,
                                width: `${spanWidthPct}%`,
                                top: 0,
                                bottom: 0,
                                borderRadius: 999,
                                display: "flex",
                                overflow: "hidden",
                                background:
                                  u.depth === 0 ? "#06b6d4" : "#3b82f6",
                              }}
                            >
                              {unattrPct > 0 && (
                                <div
                                  style={{
                                    marginLeft: "auto",
                                    width: `${unattrPct}%`,
                                    height: "100%",
                                    background:
                                      "repeating-linear-gradient(-45deg, rgba(245, 158, 11, 0.92) 0 4px, rgba(15, 18, 24, 0.65) 4px 8px)",
                                  }}
                                />
                              )}
                            </div>
                          </div>
                        ) : (
                          /* Token Composition Waterfall Bar with Striped Unattributed Segment */
                          <div
                            title={`缓存读 ${fmtTok(u.cache_read_input_tokens)} / 缓存写 ${fmtTok(u.cache_creation_input_tokens)} / 输入 ${fmtTok(u.input_tokens)} / 输出 ${fmtTok(u.output_tokens)}${
                              unattrTok > 0
                                ? ` / 未归因 ${fmtTok(unattrTok)}`
                                : ""
                            }`}
                            style={{
                              height: 8,
                              borderRadius: 999,
                              background: "rgba(255, 255, 255, 0.055)",
                              overflow: "hidden",
                              display: "flex",
                            }}
                          >
                            <div
                              style={{
                                width: `${tokScalePct}%`,
                                height: "100%",
                                display: "flex",
                                borderRadius: 999,
                                overflow: "hidden",
                              }}
                            >
                              {crPct > 0 && (
                                <div
                                  style={{
                                    width: `${crPct}%`,
                                    background: "#10b981",
                                  }}
                                />
                              )}
                              {cwPct > 0 && (
                                <div
                                  style={{
                                    width: `${cwPct}%`,
                                    background: "#f59e0b",
                                  }}
                                />
                              )}
                              {inPct > 0 && (
                                <div
                                  style={{
                                    width: `${inPct}%`,
                                    background: "#3b82f6",
                                  }}
                                />
                              )}
                              {outPct > 0 && (
                                <div
                                  style={{
                                    width: `${outPct}%`,
                                    background: "#38bdf8",
                                  }}
                                />
                              )}
                              {unattrPct > 0 && (
                                <div
                                  style={{
                                    width: `${unattrPct}%`,
                                    background:
                                      "repeating-linear-gradient(-45deg, rgba(245, 158, 11, 0.85) 0 4px, rgba(245, 158, 11, 0.22) 4px 8px)",
                                  }}
                                />
                              )}
                            </div>
                          </div>
                        )}
                      </div>
                    </div>
                  </div>
                );
              })}
            </div>
          )}
        </div>
      )}

      {/* Cross-Plane Native Session Reconciliation Table */}
      <div className="data-table-wrap">
        <div
          style={{
            padding: "11px 14px",
            background: "var(--bg-2)",
            borderBottom: "1px solid var(--border-subtle)",
            display: "flex",
            alignItems: "center",
            justifyContent: "space-between",
            gap: 10,
            flexWrap: "wrap",
          }}
        >
          <div style={{ fontWeight: 600 }}>
            关联本地原生执行会话核对 ({recons.length})
          </div>
          {resolveNote && (
            <span style={{ fontSize: 12, color: "#fcd34d" }}>
              {resolveNote}
            </span>
          )}
        </div>
        {recons.length === 0 ? (
          <div style={{ padding: 20, color: "var(--fg-secondary)" }}>
            当前范围没有关联外部原生执行器强引用（或全部在 T3 编排器内部完成）。
          </div>
        ) : (
          <table className="data-table">
            <thead>
              <tr>
                <th>原生执行器</th>
                <th>原生线程标识</th>
                <th>对账裁决状态</th>
                <th className="num">编排侧 Token</th>
                <th className="num">原生侧 Token</th>
                <th className="num">编排侧代码行</th>
                <th className="num">原生侧代码行</th>
                <th className="num">操作</th>
              </tr>
            </thead>
            <tbody>
              {recons.map((r, rIdx) => {
                const st = statusLabel(r.status);
                const normSrc = normalizeT3Driver(r.source);
                return (
                  <tr key={`${r.key}-${r.native_id}-${rIdx}`}>
                    <td>
                      <SourceBadge
                        source={normSrc.sourceKey}
                        iconKey={normSrc.iconKey}
                        label={normSrc.label}
                      />
                    </td>
                    <td className="tcer-mono" style={{ fontSize: 11.5 }}>
                      {r.native_id}
                    </td>
                    <td>
                      <Badge tone={st.tone} title={r.note}>
                        {st.text}
                      </Badge>
                    </td>
                    <td className="num tcer-num">{fmtTok(r.t3_tokens)}</td>
                    <td className="num tcer-num">{fmtTok(r.native_tokens)}</td>
                    <td className="num tcer-num">
                      <span style={{ color: "#86efac" }}>
                        +{r.t3_loc_added}
                      </span>{" "}
                      /{" "}
                      <span style={{ color: "#fca5a5" }}>
                        -{r.t3_loc_deleted}
                      </span>
                    </td>
                    <td className="num tcer-num">
                      <span style={{ color: "#86efac" }}>
                        +{r.native_loc_added}
                      </span>{" "}
                      /{" "}
                      <span style={{ color: "#fca5a5" }}>
                        -{r.native_loc_deleted}
                      </span>
                    </td>
                    <td className="num">
                      <div
                        style={{
                          display: "inline-flex",
                          gap: 6,
                          justifyContent: "flex-end",
                        }}
                      >
                        <button
                          type="button"
                          className="btn btn-sm"
                          onClick={() => setSelectedRecon(r)}
                        >
                          对账明细
                        </button>
                        <button
                          type="button"
                          className="btn btn-sm btn-subtle-accent"
                          disabled={resolvingKey === r.key}
                          onClick={() => void handleJump(r)}
                        >
                          <span>
                            {resolvingKey === r.key
                              ? "定位中…"
                              : "跳转原生会话"}
                          </span>
                          <ExternalLink size={11} />
                        </button>
                      </div>
                    </td>
                  </tr>
                );
              })}
            </tbody>
          </table>
        )}
      </div>

      {/* Reconciliation Detail Drawer */}
      <Drawer
        open={selectedRecon !== null}
        title="跨平面本地会话核对明细"
        onClose={() => setSelectedRecon(null)}
      >
        {selectedRecon && (
          <div style={{ display: "flex", flexDirection: "column", gap: 12 }}>
            <div className="card">
              <div
                style={{
                  display: "flex",
                  alignItems: "center",
                  gap: 8,
                  marginBottom: 8,
                }}
              >
                <SourceBadge
                  source={normalizeT3Driver(selectedRecon.source).sourceKey}
                  iconKey={normalizeT3Driver(selectedRecon.source).iconKey}
                  label={normalizeT3Driver(selectedRecon.source).label}
                />
                <Badge tone={statusLabel(selectedRecon.status).tone}>
                  {statusLabel(selectedRecon.status).text}
                </Badge>
              </div>
              <div
                className="tcer-mono"
                style={{ fontSize: 12, marginBottom: 6 }}
              >
                原生线程标识：{selectedRecon.native_id}
              </div>
              {selectedRecon.native_path && (
                <div
                  className="tcer-mono"
                  style={{
                    fontSize: 11.5,
                    color: "var(--fg-secondary)",
                    wordBreak: "break-all",
                  }}
                >
                  本地文件：{selectedRecon.native_path}
                </div>
              )}
              {selectedRecon.note && (
                <div
                  style={{
                    marginTop: 8,
                    fontSize: 12.5,
                    color: "var(--fg-secondary)",
                  }}
                >
                  核对说明：{selectedRecon.note}
                </div>
              )}
            </div>

            <div className="data-table-wrap">
              <table className="data-table">
                <thead>
                  <tr>
                    <th>计量维度</th>
                    <th className="num">T3 编排记录</th>
                    <th className="num">本地执行器记录</th>
                  </tr>
                </thead>
                <tbody>
                  <tr>
                    <td>总 Token</td>
                    <td className="num tcer-num">
                      {selectedRecon.t3_tokens.toLocaleString()}
                    </td>
                    <td className="num tcer-num">
                      {selectedRecon.native_tokens.toLocaleString()}
                    </td>
                  </tr>
                  <tr>
                    <td>计费成本 (USD)</td>
                    <td
                      className="num tcer-num"
                      style={{ color: "var(--metric-cost)" }}
                    >
                      {selectedRecon.t3_cost_usd !== null
                        ? `$${selectedRecon.t3_cost_usd.toFixed(4)}`
                        : "-"}
                    </td>
                    <td
                      className="num tcer-num"
                      style={{ color: "var(--metric-cost)" }}
                    >
                      {selectedRecon.native_cost_usd !== null
                        ? `$${selectedRecon.native_cost_usd.toFixed(4)}`
                        : "-"}
                    </td>
                  </tr>
                  <tr>
                    <td>代码新增 / 删除</td>
                    <td className="num tcer-num">
                      +{selectedRecon.t3_loc_added} / -
                      {selectedRecon.t3_loc_deleted}
                    </td>
                    <td className="num tcer-num">
                      +{selectedRecon.native_loc_added} / -
                      {selectedRecon.native_loc_deleted}
                    </td>
                  </tr>
                  <tr>
                    <td>代码行核对 / 重叠行数</td>
                    <td className="num">
                      {locStatusText(selectedRecon.loc_status)}
                    </td>
                    <td className="num tcer-num">
                      +{selectedRecon.loc_overlap_added} / -
                      {selectedRecon.loc_overlap_deleted} (匹配事件{" "}
                      {selectedRecon.loc_matched_events})
                    </td>
                  </tr>
                  <tr>
                    <td>用户提问数 / 重叠数</td>
                    <td className="num tcer-num">
                      {selectedRecon.t3_user_msgs}
                    </td>
                    <td className="num tcer-num">
                      {selectedRecon.native_user_msgs} (重叠{" "}
                      {selectedRecon.user_msg_overlap})
                    </td>
                  </tr>
                </tbody>
              </table>
            </div>

            <div>
              <button
                type="button"
                className="btn btn-primary"
                onClick={() => void handleJump(selectedRecon)}
              >
                <span>跳转到本地会话与对话记录</span>
                <ExternalLink size={13} />
              </button>
            </div>
          </div>
        )}
      </Drawer>
    </div>
  );
}

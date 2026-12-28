import React, {
  useCallback,
  useEffect,
  useMemo,
  useRef,
  useState,
} from "react";
import { useVirtualizer } from "@tanstack/react-virtual";
import {
  AlertCircle,
  ArrowLeft,
  ArrowUpRight,
  ChevronDown,
  ChevronRight,
  ChevronUp,
  FileCode2,
  Flame,
  GitFork,
  Minimize2,
  Search,
  Sparkles,
  Terminal,
  X,
} from "lucide-react";
import {
  Badge,
  CodeBlock,
  CopyButton,
  DiffViewer,
  Drawer,
  EmptyState,
  MarkdownBlock,
  SegmentedTabs,
  VendorIcon,
  copyToClipboardToast,
  openContextMenu,
  shortenModelId,
  type ContentRef,
  type SubagentEntryDto,
  type ToolCallBlock,
  type TranscriptRow,
  type TranscriptStep,
  type TurnTelemetry,
} from "@tcer/ui";
import {
  desktopApi,
  triggerBrowserDownload,
  type ToolDiffDto,
  type TranscriptBundleDto,
} from "../ipc";
import { ExecutionSwimlaneChart } from "./ExecutionSwimlaneChart";
import { FileTreeDiffReview } from "./FileTreeDiffReview";

interface FullTurnTelemetry extends TurnTelemetry {
  input_tokens?: number;
  output_tokens?: number;
  cache_read_tokens?: number;
  cache_write_tokens?: number;
  cost_share?: number;
  token_share?: number;
  files_changed?: number;
  atomic_steps?: number;
  has_context_shift?: boolean;
  compaction_count?: number;
  is_deep_turn?: boolean;
  is_severe_abort?: boolean;
}

interface SearchMatchItem {
  turn: number;
  target?: string;
  kind?: string;
  count?: number;
  target_id?: string | null;
  step_id?: string | null;
}

type SliceViewMode = "all" | "conversation" | "changes";
type OutlineFilter = "all" | "changes" | "hotspot" | "error" | "compaction";

function fmtTs(ts: number | null | undefined): string {
  if (!ts) return "";
  const d = new Date(ts);
  if (Number.isNaN(d.getTime())) return "";
  return d.toLocaleTimeString("zh-CN", {
    hour: "2-digit",
    minute: "2-digit",
    second: "2-digit",
  });
}

function fmtCompactTok(n: number | null | undefined): string {
  if (n === null || n === undefined || !Number.isFinite(n)) return "-";
  const abs = Math.abs(n);
  if (abs >= 1_000_000) return `${(n / 1_000_000).toFixed(2)}M`;
  if (abs >= 1_000) return `${(n / 1_000).toFixed(1)}K`;
  return String(Math.round(n));
}

function fmtTurnUsd(cost: number | null | undefined): string {
  if (cost === null || cost === undefined || !Number.isFinite(cost)) return "";
  if (cost === 0) return "$0.00";
  if (cost < 0.01) return `$${cost.toFixed(4)}`;
  if (cost < 1) return `$${cost.toFixed(3)}`;
  return `$${cost.toFixed(2)}`;
}

function fmtStepDur(ms: number | null | undefined): string {
  if (!ms || ms <= 0) return "";
  if (ms < 1000) return `${Math.round(ms)}ms`;
  const sec = ms / 1000;
  if (sec < 60) return `${sec.toFixed(1)}s`;
  return `${(sec / 60).toFixed(1)}m`;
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

function shortFileLabel(p: string): string {
  const clean = (p || "").replace(/\\/g, "/");
  const segs = clean.split("/").filter(Boolean);
  if (segs.length <= 2) return segs.join("/") || p;
  return `${segs[segs.length - 2]}/${segs[segs.length - 1]}`;
}

const PRIMARY_ARG_KEYS = new Set([
  "command",
  "cmd",
  "CommandLine",
  "file_path",
  "path",
  "TargetFile",
  "AbsolutePath",
  "filePath",
  "file",
  "url",
  "query",
  "pattern",
]);

const DIFF_BODY_KEYS = new Set([
  "old_string",
  "new_string",
  "old_str",
  "new_str",
  "oldText",
  "newText",
  "TargetContent",
  "ReplacementContent",
  "CodeContent",
  "content",
  "patch",
  "diff",
  "edits",
  "chunks",
  "replace_all",
  "AllowMultiple",
  "Overwrite",
]);

const PARAM_KEY_LABELS: Record<string, string> = {
  cwd: "目录",
  Cwd: "目录",
  workdir: "目录",
  description: "说明",
  Description: "说明",
  Instruction: "修改说明",
  timeout: "超时",
  WaitMsBeforeAsync: "同步等待",
  offset: "起始行",
  StartLine: "起始行",
  limit: "行数上限",
  EndLine: "结束行",
  glob: "文件匹配",
  include: "包含过滤",
  type: "类型",
  subagent_type: "子代理类型",
  prompt: "任务指令",
  skill: "技能",
  skill_name: "技能",
};

type ExtractedParams =
  | { mode: "kv"; pairs: [string, string][] }
  | { mode: "code"; title: string; text: string }
  | null;

function extractNonRedundantToolParams(
  callObj: ToolCallBlock | null | undefined,
  fullInputText: string | undefined,
  hasLoadedDiff: boolean,
): ExtractedParams {
  if (!callObj) return null;
  const raw = (fullInputText ?? callObj.input_preview ?? "").trim();
  if (!raw || raw === "{}" || raw === "null") return null;

  const detailNorm = (callObj.detail ?? "").trim().replace(/\\/g, "/");

  try {
    const parsed: unknown = JSON.parse(raw);
    if (parsed && typeof parsed === "object" && !Array.isArray(parsed)) {
      const entries = Object.entries(parsed as Record<string, unknown>).filter(
        ([k, v]) => {
          if (v === null || v === undefined || v === "") return false;
          if (k === "toolSummary" || k === "toolAction" || k === "waitForPreviousTools") {
            return false;
          }
          if (hasLoadedDiff && !fullInputText && DIFF_BODY_KEYS.has(k)) {
            return false;
          }
          if (PRIMARY_ARG_KEYS.has(k) && typeof v === "string") {
            const valNorm = v.trim().replace(/\\/g, "/");
            if (!valNorm) return false;
            if (
              detailNorm &&
              (valNorm === detailNorm ||
                detailNorm.includes(valNorm) ||
                (valNorm.endsWith(`/${detailNorm}`) && !valNorm.includes("\n")))
            ) {
              return false;
            }
          }
          return true;
        },
      );

      if (entries.length === 0) return null;

      if (
        entries.length === 1 &&
        typeof entries[0][1] === "string" &&
        (entries[0][0] === "command" ||
          entries[0][0] === "cmd" ||
          entries[0][0] === "CommandLine" ||
          entries[0][0] === "prompt" ||
          entries[0][0] === "content")
      ) {
        const keyName = entries[0][0];
        const title =
          keyName === "prompt"
            ? "子任务指令"
            : keyName === "content"
              ? "写入内容"
              : "完整命令";
        return { mode: "code", title, text: entries[0][1] };
      }

      const allCompactScalars =
        entries.length <= 6 &&
        entries.every(
          ([, v]) =>
            (typeof v === "string" && v.length <= 160 && !v.includes("\n")) ||
            typeof v === "number" ||
            typeof v === "boolean",
        );

      if (allCompactScalars) {
        return {
          mode: "kv",
          pairs: entries.map(([k, v]) => [
            PARAM_KEY_LABELS[k] || k,
            typeof v === "boolean" ? (v ? "是" : "否") : String(v),
          ]),
        };
      }

      return {
        mode: "code",
        title: "调用参数",
        text: JSON.stringify(Object.fromEntries(entries), null, 2),
      };
    }
  } catch {
    // Non-JSON or truncated JSON preview
    if (hasLoadedDiff && !fullInputText) return null;
    if (detailNorm && raw.replace(/\\/g, "/") === detailNorm) return null;
  }

  return { mode: "code", title: "调用参数", text: raw };
}

function findRowIndexForMatch(
  match: SearchMatchItem,
  currentRows: TranscriptRow[],
): number {
  const wantTarget = match.target || match.kind || "";
  const wantId = match.target_id ?? match.step_id ?? null;

  for (let i = 0; i < currentRows.length; i++) {
    const r = currentRows[i];
    if (r.turn !== match.turn) continue;
    if (wantTarget === "question" && r.kind === "question") return i;
    if (wantTarget === "final" && r.kind === "final") return i;
    if (
      wantTarget === "step" &&
      r.kind === "step" &&
      (!wantId || r.step.id === wantId)
    ) {
      return i;
    }
    if (
      wantTarget === "event" &&
      ((r.kind === "event" && (!wantId || r.event_id === wantId)) ||
        (r.kind === "step" && (!wantId || r.step.id === wantId)))
    ) {
      return i;
    }
  }
  return currentRows.findIndex(
    (r) => r.turn === match.turn && r.kind !== "turn_divider",
  );
}

export function TranscriptReader({
  source,
  path,
  sessionId,
  jump,
  onJumpConsumed,
}: {
  source: string;
  path: string;
  sessionId: string | null;
  jump: { turnZero: number; filePath?: string } | null;
  onJumpConsumed: () => void;
}) {
  const [bundle, setBundle] = useState<TranscriptBundleDto | null>(null);
  const [parentBundleCache, setParentBundleCache] =
    useState<TranscriptBundleDto | null>(null);
  const [rows, setRows] = useState<TranscriptRow[]>([]);
  const [loading, setLoading] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [subagents, setSubagents] = useState<SubagentEntryDto[]>([]);
  const [selectedSubagentId, setSelectedSubagentId] = useState<string | null>(
    null,
  );
  const [swimlaneManual, setSwimlaneManual] = useState<boolean | null>(null);
  const [changesLayout, setChangesLayout] = useState<"filetree" | "stream">(
    "filetree",
  );

  const [view, setView] = useState<SliceViewMode>("all");
  const [outlineFilter, setOutlineFilter] = useState<OutlineFilter>("all");
  const [expandAll, setExpandAll] = useState(false);
  const [showInjected, setShowInjected] = useState(false);

  const [searchInput, setSearchInput] = useState("");
  const [activeQuery, setActiveQuery] = useState("");
  const [matchCount, setMatchCount] = useState<number | null>(null);
  const [searchMatches, setSearchMatches] = useState<SearchMatchItem[]>([]);
  const [activeMatchIdx, setActiveMatchIdx] = useState<number>(0);

  const [turnOverrides, setTurnOverrides] = useState<Record<string, boolean>>(
    {},
  );
  const [stepOverrides, setStepOverrides] = useState<Record<string, boolean>>(
    {},
  );

  const [lazyTexts, setLazyTexts] = useState<Record<string, string>>({});
  const [lazyDiffs, setLazyDiffs] = useState<Record<string, ToolDiffDto>>({});
  const [filesDrawerOpen, setFilesDrawerOpen] = useState(false);
  const [inspectedTurnIdx, setInspectedTurnIdx] = useState<number | null>(null);
  const [activeFileChip, setActiveFileChip] = useState<string | null>(null);
  const fileCycleMapRef = useRef<Record<string, number>>({});

  const parentRef = useRef<HTMLDivElement | null>(null);
  const searchInputRef = useRef<HTMLInputElement | null>(null);
  const requestedDiffsRef = useRef<Set<string>>(new Set());
  const latestSliceReqRef = useRef<number>(0);
  const latestLoadReqRef = useRef<number>(0);
  const pendingFileChipRef = useRef<string | null>(null);
  const pendingParentJumpRef = useRef<{ index: number; byQuestion: boolean } | null>(null);
  const pendingSliceTurn = useRef<number | null>(null);

  // Discover folded child subagents whenever the parent session changes
  useEffect(() => {
    let cancelled = false;
    setSelectedSubagentId(null);
    setBundle(null);
    setParentBundleCache(null);
    setSubagents([]);
    desktopApi
      .listSessionSubagents(source, path, sessionId)
      .then((subs) => {
        if (!cancelled) setSubagents(subs);
      })
      .catch(() => {
        if (!cancelled) setSubagents([]);
      });
    return () => {
      cancelled = true;
    };
  }, [source, path, sessionId]);

  const activeSubagent = useMemo(
    () =>
      selectedSubagentId
        ? (subagents.find((s) => s.id === selectedSubagentId) ?? null)
        : null,
    [subagents, selectedSubagentId],
  );

  const targetSource = activeSubagent ? activeSubagent.source : source;
  const targetPath = activeSubagent ? activeSubagent.path : path;
  const targetSessionId = activeSubagent ? activeSubagent.session_id : sessionId;

  // Load transcript whenever parent or selected subagent changes
  useEffect(() => {
    let cancelled = false;
    const loadId = ++latestLoadReqRef.current;
    pendingSliceTurn.current = null;
    // Invalidate any in-flight `refreshSlice` from the previous parent/subagent
    latestSliceReqRef.current += 1;
    setLoading(true);
    setError(null);
    setTurnOverrides({});
    setStepOverrides({});
    setLazyTexts({});
    setLazyDiffs({});
    setInspectedTurnIdx(null);
    setActiveFileChip(pendingFileChipRef.current);
    setOutlineFilter("all");
    requestedDiffsRef.current.clear();
    fileCycleMapRef.current = {};

    desktopApi
      .loadTranscript({
        source: targetSource,
        path: targetPath,
        sessionId: targetSessionId,
        view: "all",
        expandAll: false,
        showInjected: false,
      })
      .then((res) => {
        if (cancelled || loadId !== latestLoadReqRef.current) return;
        setBundle(res);
        if (!activeSubagent) {
          setParentBundleCache(res);
        }
        setRows(res.rows);
        if (pendingFileChipRef.current) {
          setActiveFileChip(pendingFileChipRef.current);
          pendingFileChipRef.current = null;
        }
        setView("all");
        setExpandAll(false);
        setShowInjected(Boolean(res.auto_show_injected));
        setSearchInput("");
        setActiveQuery("");
        setMatchCount(null);
        setSearchMatches([]);
        setActiveMatchIdx(0);
        if (parentRef.current) {
          parentRef.current.scrollTop = 0;
        }
      })
      .catch((err) => {
        if (!cancelled && loadId === latestLoadReqRef.current) {
          setError(String(err));
        }
      })
      .finally(() => {
        if (!cancelled && loadId === latestLoadReqRef.current) {
          setLoading(false);
        }
      });
    return () => {
      cancelled = true;
    };
  }, [targetSource, targetPath, targetSessionId, activeSubagent]);

  // Fast row re-flattening in Rust when filters/overrides/search change
  const refreshSlice = useCallback(
    async (next: {
      view?: SliceViewMode;
      expandAll?: boolean;
      turnOverrides?: Record<string, boolean>;
      stepOverrides?: Record<string, boolean>;
      query?: string;
      showInjected?: boolean;
      resetScroll?: boolean;
      scrollTo?: number;
    }) => {
      if (!bundle || loading) return;
      const reqId = ++latestSliceReqRef.current;
      const v = next.view ?? view;
      const ea = next.expandAll ?? expandAll;
      const to = next.turnOverrides ?? turnOverrides;
      const so = next.stepOverrides ?? stepOverrides;
      const q = next.query ?? activeQuery;
      const si = next.showInjected ?? showInjected;
      try {
        const slice = await desktopApi.updateTranscriptView({
          view: v,
          expandAll: ea,
          turnOverrides: to,
          stepOverrides: so,
          query: q,
          showInjected: si,
        });
        if (reqId !== latestSliceReqRef.current) return;
        setError(null);
        pendingSliceTurn.current = next.scrollTo ?? null;
        if (next.resetScroll && parentRef.current) {
          parentRef.current.scrollTop = 0;
        }
        setRows(slice.rows);
        if (slice.search_hits && q.trim()) {
          const totalOcc =
            slice.search_hits.total ?? slice.search_hits.total_matches ?? 0;
          const matches = (slice.search_hits.matches ?? []) as SearchMatchItem[];
          setMatchCount(totalOcc);
          setSearchMatches(matches);
          setActiveMatchIdx(0);
        } else {
          setMatchCount(null);
          setSearchMatches([]);
          setActiveMatchIdx(0);
        }
      } catch (err) {
        if (reqId === latestSliceReqRef.current) {
          setError(String(err));
        }
      }
    },
    [
      bundle,
      loading,
      view,
      expandAll,
      turnOverrides,
      stepOverrides,
      activeQuery,
      showInjected,
    ],
  );

  // 150ms debounced full-text search
  useEffect(() => {
    if (!bundle) return;
    if (searchInput === activeQuery) return;
    const timer = window.setTimeout(() => {
      setActiveQuery(searchInput);
      void refreshSlice({ query: searchInput });
    }, 150);
    return () => window.clearTimeout(timer);
  }, [searchInput, activeQuery, bundle, refreshSlice]);

  const turnByIdx = useMemo(() => {
    const m = new Map<
      number,
      TranscriptBundleDto["transcript"]["turns"][number]
    >();
    if (bundle) {
      for (const t of bundle.transcript.turns) {
        m.set(t.index, t);
      }
    }
    return m;
  }, [bundle]);

  const telemetryByTurn = useMemo(() => {
    const m = new Map<number, FullTurnTelemetry>();
    if (bundle?.telemetries) {
      for (const tm of bundle.telemetries as FullTurnTelemetry[]) {
        m.set(tm.turn_index, tm);
      }
    }
    return m;
  }, [bundle]);

  const isStepExpandedEffective = useCallback(
    (row: Extract<TranscriptRow, { kind: "step" }>): boolean => {
      if (row.step.id in stepOverrides) {
        return Boolean(stepOverrides[row.step.id]);
      }
      if (view === "changes" && row.step.kind === "tool") {
        return true;
      }
      return row.expanded;
    },
    [stepOverrides, view],
  );

  // Composite item key incorporating sliceMode (`view`), `index`, `row.key`, expansion state, and loaded diff/text state
  // so React and @tanstack/react-virtual NEVER reuse stale row DOM/heights across mode switches or expansions!
  const getRowMeasurementKey = useCallback(
    (idx: number) => {
      const r = rows[idx];
      if (!r) return `${view}:${idx}:empty`;
      let exp = "s0";
      if (r.kind === "step") {
        exp = isStepExpandedEffective(r) ? "e1" : "e0";
      } else if (r.kind === "timeline") {
        exp = r.expanded ? "e1" : "e0";
      } else if (r.kind === "question" || r.kind === "final") {
        exp = r.force_expanded ? "f1" : "f0";
      }
      const diffFlag =
        r.kind === "step" &&
        r.step.kind === "tool" &&
        lazyDiffs[`diff:${r.step.id}`]
          ? "d1"
          : "d0";
      const textFlag =
        r.kind === "step"
          ? `${lazyTexts[`in:${r.step.id}`] ? "i1" : "i0"}${
              lazyTexts[`out:${r.step.id}`] ? "o1" : "o0"
            }${lazyTexts[`think:${r.step.id}`] ? "t1" : "t0"}`
          : r.kind === "question" && inspectedTurnIdx === r.turn
            ? "q1"
            : "q0";
      return `${view}:${idx}:${r.key}:${exp}:${diffFlag}:${textFlag}`;
    },
    [
      rows,
      view,
      isStepExpandedEffective,
      lazyDiffs,
      lazyTexts,
      inspectedTurnIdx,
    ],
  );

  const virtualizer = useVirtualizer({
    count: rows.length,
    getScrollElement: () => parentRef.current,
    getItemKey: getRowMeasurementKey,
    estimateSize: (idx) => {
      const r = rows[idx];
      if (!r) return 64;
      if (r.kind === "turn_divider") return 20;
      if (r.kind === "timeline") return 46;
      if (r.kind === "step") {
        const exp = isStepExpandedEffective(r);
        if (!exp) return 44;
        if (
          r.step.kind === "tool" &&
          lazyDiffs[`diff:${r.step.id}`]
        ) {
          return 290;
        }
        return 180;
      }
      return 128;
    },
    overscan: 10,
  });

  const handleLoadFullContent = useCallback(
    async (key: string, ref: ContentRef | null) => {
      if (!ref) return;
      const loadId = latestLoadReqRef.current;
      try {
        const full = await desktopApi.readTranscriptContent(ref);
        if (loadId !== latestLoadReqRef.current) return;
        setLazyTexts((prev) => ({ ...prev, [key]: full }));
      } catch (err) {
        if (loadId !== latestLoadReqRef.current) return;
        setLazyTexts((prev) => ({
          ...prev,
          [key]: `读取失败：${String(err)}`,
        }));
      }
    },
    [],
  );

  const handleLoadToolDiff = useCallback(
    async (key: string, callBlock: ToolCallBlock) => {
      const loadId = latestLoadReqRef.current;
      try {
        const diff = await desktopApi.parseToolDiff(callBlock, true);
        if (diff && loadId === latestLoadReqRef.current) {
          setLazyDiffs((prev) => ({ ...prev, [key]: diff }));
        }
      } catch {
        // ignore unparseable diff
      }
    },
    [],
  );

  const virtualItems = virtualizer.getVirtualItems();

  // Auto-load visible file diffs when in `仅代码变更` (`changes`) mode
  useEffect(() => {
    if (view !== "changes" || virtualItems.length === 0) return;
    for (const vItem of virtualItems) {
      const r = rows[vItem.index];
      if (!r || r.kind !== "step" || r.step.kind !== "tool" || !r.step.call) {
        continue;
      }
      const c = r.step.call;
      if (c.diff || c.kind === "edit" || c.kind === "write") {
        const dk = `diff:${r.step.id}`;
        if (!lazyDiffs[dk] && !requestedDiffsRef.current.has(dk)) {
          requestedDiffsRef.current.add(dk);
          void handleLoadToolDiff(dk, c);
        }
      }
    }
  }, [view, rows, virtualItems, lazyDiffs, handleLoadToolDiff]);

  // getVirtualItems includes ten overscan rows above the actual viewport.
  const visibleTurnIdx = rows[virtualizer.range?.startIndex ?? 0]?.turn ?? 0;

  const scrollToTurn = useCallback(
    (turnIdx: number) => {
      let targetRow = rows.findIndex(
        (r) => r.turn === turnIdx && r.kind !== "turn_divider",
      );
      if (targetRow < 0) {
        // Fallback to closest turn <= turnIdx or last row
        for (let i = rows.length - 1; i >= 0; i--) {
          if (rows[i].turn <= turnIdx && rows[i].kind !== "turn_divider") {
            targetRow = i;
            break;
          }
        }
      }
      if (targetRow < 0 && rows.length > 0) {
        targetRow = 0;
      }
      if (targetRow >= 0) {
        virtualizer.scrollToIndex(targetRow, { align: "start" });
        window.requestAnimationFrame(() => {
          virtualizer.scrollToIndex(targetRow, { align: "start" });
        });
      }
    },
    [rows, virtualizer],
  );

  useEffect(() => {
    if (pendingSliceTurn.current === null) return;
    const turn = pendingSliceTurn.current;
    pendingSliceTurn.current = null;
    scrollToTurn(turn);
  }, [rows, scrollToTurn]);

  const revealTurn = (turnZero: number) => {
    if (view === "changes" && (changesLayout === "filetree" || !rows.some((r) => r.turn === turnZero))) {
      setView("all");
      void refreshSlice({ view: "all", scrollTo: turnZero });
    } else {
      scrollToTurn(turnZero);
    }
  };

  useEffect(() => {
    if (!jump) return;
    pendingFileChipRef.current = jump.filePath ?? null;
    setActiveFileChip(jump.filePath ?? null);
    pendingParentJumpRef.current = { index: jump.turnZero, byQuestion: true };
    setSelectedSubagentId(null);
    onJumpConsumed();
  }, [jump, onJumpConsumed]);

  useEffect(() => {
    if (
      pendingParentJumpRef.current !== null &&
      selectedSubagentId === null &&
      bundle && bundle === parentBundleCache &&
      !loading &&
      rows.length > 0
    ) {
      const questions = bundle.transcript.turns.filter((turn) => turn.question != null);
      const { index, byQuestion } = pendingParentJumpRef.current;
      const target = byQuestion
        ? questions[Math.min(questions.length - 1, index)]?.index ?? index
        : index;
      pendingParentJumpRef.current = null;
      pendingFileChipRef.current = null;
      revealTurn(target);
    }
  }, [jump, selectedSubagentId, loading, bundle, parentBundleCache, rows, scrollToTurn]);

  const activeMatchedRowIdx = useMemo(() => {
    if (searchMatches.length === 0 || !activeQuery.trim()) return -1;
    const m = searchMatches[activeMatchIdx];
    if (!m) return -1;
    return findRowIndexForMatch(m, rows);
  }, [searchMatches, activeMatchIdx, activeQuery, rows]);

  const jumpToSearchMatch = useCallback(
    (nextIdx: number) => {
      if (searchMatches.length === 0) return;
      const len = searchMatches.length;
      const wrapped = ((nextIdx % len) + len) % len;
      setActiveMatchIdx(wrapped);
      const rowIdx = findRowIndexForMatch(searchMatches[wrapped], rows);
      if (rowIdx >= 0) {
        virtualizer.scrollToIndex(rowIdx, { align: "center" });
      }
    },
    [searchMatches, rows, virtualizer],
  );

  // Auto-scroll to first search match when a new search query returns matches
  useEffect(() => {
    if (searchMatches.length > 0 && activeQuery.trim()) {
      const rowIdx = findRowIndexForMatch(searchMatches[0], rows);
      if (rowIdx >= 0) {
        virtualizer.scrollToIndex(rowIdx, { align: "center" });
      }
    }
  }, [searchMatches, activeQuery]);

  const handleExportMd = async (turnIdx?: number | null) => {
    try {
      const res = await desktopApi.exportTranscriptMarkdown(
        turnIdx ?? null,
        true,
      );
      triggerBrowserDownload(res.filename, res.mime_type, res.content);
    } catch (err) {
      setError(String(err));
    }
  };

  const outlineItems = useMemo(() => {
    if (!bundle) return [];
    return bundle.turn_index.map((ti, idx) => {
      const tIdx = ti.turn_index ?? ti.index ?? idx;
      const tKey = ti.turn_id ?? ti.key ?? `turn-${tIdx}`;
      const qPrev = ti.question_preview ?? ti.preview ?? "";
      const tm = telemetryByTurn.get(tIdx);
      const added = tm?.added ?? tm?.added_lines ?? 0;
      const removed = tm?.removed ?? tm?.removed_lines ?? 0;
      const hasChange = Boolean(
        ti.has_change || tm?.has_code_change || added > 0 || removed > 0,
      );
      const hasErr = Boolean(
        ti.has_error ||
          ti.has_failure ||
          (ti.error_count ?? 0) > 0 ||
          (tm?.failures ?? 0) > 0,
      );
      const isHotspot = Boolean(tm?.is_hotspot);
      const compactionCount = tm?.compaction_count ?? 0;
      const hasCompaction = compactionCount > 0;
      return {
        ti,
        tIdx,
        tKey,
        qPrev,
        tm,
        added,
        removed,
        hasChange,
        hasErr,
        isHotspot,
        compactionCount,
        hasCompaction,
      };
    });
  }, [bundle, telemetryByTurn]);

  const outlineCounts = useMemo(
    () => ({
      all: outlineItems.length,
      changes: outlineItems.filter((x) => x.hasChange).length,
      hotspot: outlineItems.filter((x) => x.isHotspot).length,
      error: outlineItems.filter((x) => x.hasErr).length,
      compaction: outlineItems.filter((x) => x.hasCompaction).length,
    }),
    [outlineItems],
  );

  const filteredOutlineItems = useMemo(() => {
    return outlineItems.filter((item) => {
      if (outlineFilter === "changes") return item.hasChange;
      if (outlineFilter === "hotspot") return item.isHotspot;
      if (outlineFilter === "error") return item.hasErr;
      if (outlineFilter === "compaction") return item.hasCompaction;
      return true;
    });
  }, [outlineItems, outlineFilter]);

  const fileChangesSummary = useMemo(() => {
    if (!bundle) return { totalAdded: 0, totalRemoved: 0, sorted: [] };
    let totalAdded = 0;
    let totalRemoved = 0;
    for (const fc of bundle.file_changes) {
      totalAdded += fc.added || 0;
      totalRemoved += fc.removed || 0;
    }
    const sorted = [...bundle.file_changes].sort((a, b) => {
      const ea = a.edit_count ?? (a.turn_indices ?? a.turns ?? []).length ?? 1;
      const eb = b.edit_count ?? (b.turn_indices ?? b.turns ?? []).length ?? 1;
      if (eb !== ea) return eb - ea;
      return b.added + b.removed - (a.added + a.removed);
    });
    return { totalAdded, totalRemoved, sorted };
  }, [bundle]);

  if (loading && !bundle && !parentBundleCache) {
    return (
      <div className="card" style={{ padding: 28, textAlign: "center" }}>
          正在加载对话与逐轮用量…
      </div>
    );
  }

  if (error && !bundle) {
    return <EmptyState title="会话转录加载失败" description={error} />;
  }

  if (!bundle) {
    return <EmptyState title="请选择一个会话以查看完整转录" />;
  }

  const renderTurnTelemetryPills = (
    turnIdx: number,
    fallbackModel?: string | null,
    compact = false,
  ) => {
    const tm = telemetryByTurn.get(turnIdx);
    const mdl = tm?.model || fallbackModel || null;
    const totalTok = tm?.total_tokens ?? tm?.tokens ?? 0;
    const costUsd = tm?.cost_usd ?? null;
    const costSharePct =
      tm?.cost_share !== undefined && tm.cost_share > 0
        ? Math.round(tm.cost_share * 100)
        : null;
    const added = tm?.added ?? tm?.added_lines ?? 0;
    const removed = tm?.removed ?? tm?.removed_lines ?? 0;
    const compCnt = tm?.compaction_count ?? 0;

    if (
      !mdl &&
      totalTok <= 0 &&
      (costUsd === null || costUsd <= 0) &&
      added === 0 &&
      removed === 0 &&
      !tm?.is_hotspot &&
      compCnt === 0
    ) {
      return null;
    }

    const tokTip = tm
      ? [
          `总计 ${totalTok.toLocaleString()} Token`,
          tm.input_tokens !== undefined
            ? `输入 ${tm.input_tokens.toLocaleString()} / 输出 ${(tm.output_tokens ?? 0).toLocaleString()}`
            : "",
          tm.cache_read_tokens !== undefined
            ? `缓存读 ${tm.cache_read_tokens.toLocaleString()} / 缓存写 ${(tm.cache_write_tokens ?? 0).toLocaleString()}`
            : "",
          "点击展开本轮 Token 构成明细",
        ]
          .filter(Boolean)
          .join("\n")
      : undefined;

    return (
      <div
        style={{
          display: "inline-flex",
          alignItems: "center",
          gap: 6,
          flexWrap: "wrap",
        }}
      >
        {mdl && (
          <span
            style={{
              display: "inline-flex",
              alignItems: "center",
              gap: 5,
              padding: "1px 7px",
              borderRadius: 999,
              background: "rgba(255, 255, 255, 0.055)",
              color: "var(--fg-primary)",
              fontSize: 11,
              fontWeight: 500,
            }}
            title={mdl}
          >
            <VendorIcon model={mdl} size={12} />
            <span>{prettyModelName(mdl)}</span>
          </span>
        )}

        {(costUsd !== null || totalTok > 0) && (
          <button
            type="button"
            className="tcer-num"
            title={tokTip}
            onClick={(e) => {
              e.stopPropagation();
              setInspectedTurnIdx((prev) =>
                prev === turnIdx ? null : turnIdx,
              );
            }}
            style={{
              display: "inline-flex",
              alignItems: "center",
              gap: 6,
              padding: "1px 8px",
              borderRadius: 999,
              border: "1px solid var(--border-subtle)",
              background:
                inspectedTurnIdx === turnIdx
                  ? "rgba(59, 130, 246, 0.18)"
                  : "rgba(15, 18, 24, 0.65)",
              color: "var(--fg-secondary)",
              fontSize: 11,
              cursor: "pointer",
            }}
          >
            {costUsd !== null && costUsd > 0 && (
              <span style={{ color: "var(--metric-cost)", fontWeight: 600 }}>
                {fmtTurnUsd(costUsd)}
                {costSharePct !== null && costSharePct >= 1
                  ? ` (${costSharePct}%)`
                  : ""}
              </span>
            )}
            {totalTok > 0 && <span>{fmtCompactTok(totalTok)} tok</span>}
          </button>
        )}

        {!compact && (added > 0 || removed > 0) && (
          <span
            className="tcer-num"
            style={{
              display: "inline-flex",
              alignItems: "center",
              gap: 4,
              padding: "1px 7px",
              borderRadius: 999,
              background: "rgba(34, 197, 94, 0.1)",
              fontSize: 11,
            }}
          >
            <span style={{ color: "#86efac" }}>+{added}</span>
            <span style={{ color: "#fca5a5" }}>-{removed}</span>
          </span>
        )}

        {tm?.is_hotspot && (
          <Badge
            tone="warn"
            title="成本或 Token 显著高于本会话单轮均值的热点回合"
          >
            <Flame size={10} />
            <span>热点</span>
          </Badge>
        )}

        {compCnt > 0 && (
          <Badge
            tone="orch"
            title={`本轮触发上下文压缩 ${compCnt} 次`}
          >
            <Minimize2 size={10} />
            <span>压缩{compCnt > 1 ? ` ${compCnt}` : ""}</span>
          </Badge>
        )}
      </div>
    );
  };

  const renderInspectedTurnBreakdown = (turnIdx: number) => {
    if (inspectedTurnIdx !== turnIdx) return null;
    const tm = telemetryByTurn.get(turnIdx);
    if (!tm) return null;
    const inp = tm.input_tokens ?? 0;
    const cw = tm.cache_write_tokens ?? 0;
    const cr = tm.cache_read_tokens ?? 0;
    const out = tm.output_tokens ?? 0;
    const tot = Math.max(1, inp + cw + cr + out);
    const chrPct =
      inp + cw + cr > 0 ? ((cr / (inp + cw + cr)) * 100).toFixed(1) : null;

    return (
      <div
        className="tcer-num"
        style={{
          marginTop: 8,
          padding: "7px 10px",
          borderRadius: 6,
          background: "rgba(10, 12, 16, 0.62)",
          border: "1px solid var(--border-subtle)",
          fontSize: 11,
          display: "flex",
          flexDirection: "column",
          gap: 5,
        }}
      >
        <div
          style={{
            display: "flex",
            alignItems: "center",
            justifyContent: "space-between",
            flexWrap: "wrap",
            gap: 10,
            color: "var(--fg-secondary)",
          }}
        >
          <span>
            缓存读 <strong style={{ color: "#10b981" }}>{cr.toLocaleString()}</strong>
          </span>
          <span>
            缓存写 <strong style={{ color: "#f59e0b" }}>{cw.toLocaleString()}</strong>
          </span>
          <span>
            未缓存输入 <strong style={{ color: "#60a5fa" }}>{inp.toLocaleString()}</strong>
          </span>
          <span>
            输出 <strong style={{ color: "#38bdf8" }}>{out.toLocaleString()}</strong>
          </span>
          {chrPct !== null && (
            <span>
              本轮命中率 <strong style={{ color: "var(--fg-primary)" }}>{chrPct}%</strong>
            </span>
          )}
        </div>
        <div
          style={{
            height: 5,
            borderRadius: 999,
            overflow: "hidden",
            display: "flex",
            background: "rgba(255,255,255,0.06)",
          }}
        >
          {cr > 0 && (
            <div
              style={{
                width: `${(cr / tot) * 100}%`,
                background: "#10b981",
              }}
            />
          )}
          {cw > 0 && (
            <div
              style={{
                width: `${(cw / tot) * 100}%`,
                background: "#f59e0b",
              }}
            />
          )}
          {inp > 0 && (
            <div
              style={{
                width: `${(inp / tot) * 100}%`,
                background: "#3b82f6",
              }}
            />
          )}
          {out > 0 && (
            <div
              style={{
                width: `${(out / tot) * 100}%`,
                background: "#38bdf8",
              }}
            />
          )}
        </div>
      </div>
    );
  };

  const renderStepHeader = (
    step: TranscriptStep,
    isExpanded: boolean,
  ): React.ReactNode => {
    if (step.kind === "tool") {
      const c = step.call;
      const badgeName = c
        ? c.server
          ? `${c.server}:${c.title || c.raw_name}`
          : c.title || c.raw_name
        : "工具返回";
      const primaryArg = c?.detail?.trim() || "";
      const diffAdd = c?.diff?.added ?? 0;
      const diffRem = c?.diff?.removed ?? 0;
      const durStr = fmtStepDur(step.result?.duration_ms);
      const exitCode = step.result?.exit_code ?? null;
      const isErr = step.status === "error" || step.result?.status === "error";
      const isPending = step.status === "pending";

      return (
        <>
          <div
            style={{
              display: "flex",
              alignItems: "center",
              gap: 7,
              minWidth: 0,
              flex: 1,
              overflow: "hidden",
            }}
          >
            <span
              style={{
                display: "inline-flex",
                color: "var(--fg-muted)",
                flexShrink: 0,
              }}
            >
              {isExpanded ? (
                <ChevronDown size={13} />
              ) : (
                <ChevronRight size={13} />
              )}
            </span>

            <Badge
              tone={
                isErr
                  ? "danger"
                  : c?.kind === "edit" || c?.kind === "write"
                    ? "native"
                    : "neutral"
              }
            >
              {badgeName}
            </Badge>

            {primaryArg && (
              <span
                className="tcer-mono"
                title={primaryArg}
                style={{
                  fontSize: 12,
                  color: "var(--fg-primary)",
                  overflow: "hidden",
                  textOverflow: "ellipsis",
                  whiteSpace: "nowrap",
                }}
              >
                {primaryArg}
              </span>
            )}

            {(diffAdd > 0 || diffRem > 0) && (
              <span
                className="tcer-num"
                style={{
                  fontSize: 11,
                  flexShrink: 0,
                  display: "inline-flex",
                  gap: 4,
                }}
              >
                <span style={{ color: "#86efac" }}>+{diffAdd}</span>
                <span style={{ color: "#fca5a5" }}>-{diffRem}</span>
              </span>
            )}
          </div>

          <div
            className="tcer-num"
            style={{
              display: "inline-flex",
              alignItems: "center",
              gap: 6,
              flexShrink: 0,
              marginLeft: 8,
            }}
          >
            {!activeSubagent &&
              subagents.length > 0 &&
              c &&
              (c.kind === "agent" ||
                c.raw_name === "Agent" ||
                c.raw_name === "Task" ||
                c.raw_name === "invoke_subagent" ||
                c.raw_name === "delegate_task") &&
              (() => {
                const hay = `${c.title} ${c.detail || ""} ${c.input_preview || ""}`.toLowerCase();
                const matched =
                  subagents.find(
                    (s) =>
                      (s.id && hay.includes(s.id.toLowerCase())) ||
                      (s.label && hay.includes(s.label.slice(0, 14).toLowerCase())) ||
                      (s.agent_type && hay.includes(s.agent_type.toLowerCase())),
                  ) ?? subagents[0];
                return (
                  <button
                    type="button"
                    className="btn btn-sm"
                    title={`切入子代理「${matched.label}」的独立对话与代码变更轨迹`}
                    onClick={(e) => {
                      e.stopPropagation();
                      setSelectedSubagentId(matched.id);
                    }}
                    style={{
                      height: 21,
                      padding: "0 7px",
                      fontSize: 10.5,
                      gap: 3,
                      borderColor: "rgba(56, 189, 248, 0.38)",
                      background: "rgba(56, 189, 248, 0.11)",
                      color: "#7dd3fc",
                    }}
                  >
                    <GitFork size={10} />
                    <span>子代理轨迹</span>
                    <ArrowUpRight size={10} />
                  </button>
                );
              })()}
            {exitCode !== null && exitCode !== 0 && (
              <span style={{ fontSize: 11, color: "#fca5a5" }}>
                退出码 {exitCode}
              </span>
            )}
            {durStr && (
              <span style={{ fontSize: 11, color: "var(--fg-muted)" }}>
                {durStr}
              </span>
            )}
            <Badge
              tone={isErr ? "danger" : isPending ? "warn" : "neutral"}
            >
              {isErr ? "失败" : isPending ? "执行中" : "完成"}
            </Badge>
          </div>
        </>
      );
    }

    let label = "";
    if (step.kind === "thinking") {
      const dur = step.block?.duration_ms ?? step.duration_ms ?? null;
      label = `推理思考${dur ? ` (${fmtStepDur(dur)})` : ""}`;
    } else if (step.kind === "merged") {
      label = `聚合探索 (${(step.children || []).length} 步)`;
    } else if (step.kind === "note") {
      label = `中间说明：${(step.text || "").slice(0, 72)}`;
    } else if (step.kind === "event") {
      const evKind = step.block?.kind || "";
      label =
        evKind === "compaction"
          ? "上下文压缩事件"
          : `系统事件${evKind ? ` (${evKind})` : ""}`;
    } else {
      label = `图像 (${step.image?.media_type || step.media_type || "image"})`;
    }

    return (
      <div style={{ display: "flex", alignItems: "center", gap: 7 }}>
        <span style={{ display: "inline-flex", color: "var(--fg-muted)" }}>
          {isExpanded ? <ChevronDown size={13} /> : <ChevronRight size={13} />}
        </span>
        <span style={{ fontWeight: 500, fontSize: 12.5 }}>{label}</span>
      </div>
    );
  };

  const renderStepDetail = (step: TranscriptStep) => {
    if (step.kind === "tool") {
      const diffKey = `diff:${step.id}`;
      const loadedDiff = lazyDiffs[diffKey];
      const inputKey = `in:${step.id}`;
      const outKey = `out:${step.id}`;
      const callObj = step.call;
      const canHaveDiff = Boolean(
        callObj &&
          (callObj.diff ||
            callObj.kind === "edit" ||
            callObj.kind === "write"),
      );
      const hasMoreInput = Boolean(
        callObj?.input_full &&
          !lazyTexts[inputKey] &&
          callObj.input_total_len > (callObj.input_preview?.length ?? 0),
      );
      const extractedParams = extractNonRedundantToolParams(
        callObj,
        lazyTexts[inputKey],
        Boolean(loadedDiff),
      );

      return (
        <div
          style={{
            display: "flex",
            flexDirection: "column",
            gap: 8,
            marginTop: 8,
          }}
        >
          {callObj && ((canHaveDiff && !loadedDiff) || hasMoreInput) && (
            <div
              style={{
                display: "flex",
                alignItems: "center",
                gap: 8,
                flexWrap: "wrap",
              }}
            >
              {canHaveDiff && !loadedDiff && (
                <button
                  type="button"
                  className="btn btn-sm btn-primary"
                  onClick={() => void handleLoadToolDiff(diffKey, callObj)}
                >
                  展开代码变更 Diff
                </button>
              )}
              {hasMoreInput && callObj.input_full && (
                <button
                  type="button"
                  className="btn btn-sm"
                  onClick={() =>
                    void handleLoadFullContent(inputKey, callObj.input_full)
                  }
                >
                  加载完整入参 ({callObj.input_total_len.toLocaleString()} 字节)
                </button>
              )}
            </div>
          )}

          {extractedParams?.mode === "kv" && (
            <div
              style={{
                display: "flex",
                alignItems: "center",
                gap: 8,
                flexWrap: "wrap",
                padding: "5px 9px",
                borderRadius: 6,
                background: "rgba(255, 255, 255, 0.03)",
                fontSize: 11.5,
              }}
            >
              {extractedParams.pairs.map(([k, v]) => (
                <span
                  key={k}
                  style={{
                    display: "inline-flex",
                    alignItems: "center",
                    gap: 5,
                  }}
                >
                  <span style={{ color: "var(--fg-muted)" }}>{k}:</span>
                  <span
                    className="tcer-mono"
                    style={{ color: "var(--fg-secondary)" }}
                  >
                    {v}
                  </span>
                </span>
              ))}
            </div>
          )}

          {loadedDiff && (
            <DiffViewer
              title={callObj?.detail || callObj?.title || "代码变更"}
              lines={loadedDiff.lines}
              rawDiff={loadedDiff.raw_diff}
              newCode={loadedDiff.new_code}
            />
          )}

          {extractedParams?.mode === "code" && (
            <CodeBlock
              title={extractedParams.title}
              code={extractedParams.text}
              maxHeight={220}
            />
          )}

          {step.result && (
            <div>
              <div
                style={{
                  display: "flex",
                  alignItems: "center",
                  justifyContent: "space-between",
                  marginBottom: 4,
                  fontSize: 11.5,
                }}
              >
                <span
                  className="tcer-num"
                  style={{
                    color:
                      step.result.status === "error"
                        ? "#fca5a5"
                        : "var(--fg-secondary)",
                  }}
                >
                  执行输出 ({step.result.line_count} 行
                  {step.result.exit_code !== null
                    ? `，退出码 ${step.result.exit_code}`
                    : ""}
                  {step.result.duration_ms !== null
                    ? `，耗时 ${fmtStepDur(step.result.duration_ms)}`
                    : ""}
                  )
                </span>
                {step.result.truncated &&
                  step.result.full &&
                  !lazyTexts[outKey] && (
                    <button
                      type="button"
                      className="btn btn-sm"
                      onClick={() =>
                        void handleLoadFullContent(
                          outKey,
                          step.result?.full ?? null,
                        )
                      }
                    >
                      加载完整输出 ({step.result.total_len.toLocaleString()} 字节)
                    </button>
                  )}
              </div>
              {lazyTexts[outKey] || step.result.preview ? (
                <CodeBlock
                  title="工具输出"
                  code={lazyTexts[outKey] || step.result.preview}
                  maxHeight={260}
                />
              ) : (
                <div
                  style={{
                    fontSize: 11.5,
                    color: "var(--fg-muted)",
                    padding: "4px 2px",
                  }}
                >
                  （无标准输出文本）
                </div>
              )}
            </div>
          )}
        </div>
      );
    }

    if (step.kind === "thinking") {
      const tk = `think:${step.id}`;
      const bodyText =
        lazyTexts[tk] ||
        step.block?.text ||
        step.text ||
        step.block?.summary ||
        step.summary ||
        "（内部推理已折叠或脱敏）";
      const fullRef = step.block?.full ?? step.full ?? null;
      return (
        <div
          style={{
            marginTop: 6,
            padding: "8px 11px",
            borderRadius: 6,
            background: "rgba(6, 182, 212, 0.07)",
            border: "1px solid rgba(6, 182, 212, 0.24)",
            fontSize: 12,
            whiteSpace: "pre-wrap",
          }}
        >
          {bodyText}
          {fullRef && !lazyTexts[tk] && (
            <div style={{ marginTop: 6 }}>
              <button
                type="button"
                className="btn btn-sm"
                onClick={() => void handleLoadFullContent(tk, fullRef)}
              >
                展开完整思考链
              </button>
            </div>
          )}
        </div>
      );
    }

    if (step.kind === "merged") {
      return (
        <div
          style={{
            marginTop: 6,
            display: "flex",
            flexDirection: "column",
            gap: 4,
          }}
        >
          {(step.children || []).map((ch) => (
            <div
              key={ch.id}
              style={{
                padding: "5px 9px",
                borderRadius: 5,
                background: "rgba(255,255,255,0.03)",
                fontSize: 12,
                display: "flex",
                alignItems: "center",
                justifyContent: "space-between",
                gap: 8,
              }}
            >
              <span
                style={{
                  display: "inline-flex",
                  alignItems: "center",
                  gap: 7,
                  minWidth: 0,
                  overflow: "hidden",
                }}
              >
                <Badge tone="neutral">
                  {ch.call?.title || ch.call?.raw_name || "工具调用"}
                </Badge>
                <span
                  className="tcer-mono"
                  style={{
                    color: "var(--fg-secondary)",
                    overflow: "hidden",
                    textOverflow: "ellipsis",
                    whiteSpace: "nowrap",
                  }}
                >
                  {ch.call?.detail || ""}
                </span>
              </span>
              <Badge tone={ch.status === "error" ? "danger" : "neutral"}>
                {ch.status === "error" ? "失败" : "完成"}
              </Badge>
            </div>
          ))}
        </div>
      );
    }

    if (step.kind === "note") {
      return <MarkdownBlock text={step.text || ""} />;
    }

    if (step.kind === "event") {
      return (
        <div
          style={{ marginTop: 4, fontSize: 12, color: "var(--fg-secondary)" }}
        >
          {step.body || step.block?.text || step.block?.kind || ""}
        </div>
      );
    }

    return null;
  };

  return (
    <div
      style={{
        display: "flex",
        flexDirection: "column",
        height: "calc(100vh - 150px)",
        minHeight: 500,
        border: "1px solid var(--border-subtle)",
        borderRadius: "var(--radius-md)",
        background: "var(--bg-1)",
        overflow: "hidden",
      }}
    >
      {/* Top Action & Filter Bar */}
      <div
        style={{
          padding: "9px 14px",
          background: "var(--bg-2)",
          borderBottom: "1px solid var(--border-subtle)",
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
          <SegmentedTabs
            tabs={[
              { id: "all", label: "全部轨迹" },
              { id: "conversation", label: "仅对话" },
              { id: "changes", label: "仅代码变更" },
            ]}
            active={view}
            onChange={(v) => {
              setView(v);
              void refreshSlice({ view: v, resetScroll: true });
            }}
          />

          {view === "changes" && (
            <div className="pill-strip" title="切换代码变更审阅视图">
              <button
                type="button"
                className={`pill-btn ${
                  changesLayout === "filetree" ? "active" : ""
                }`}
                onClick={() => setChangesLayout("filetree")}
              >
                按文件树审阅
              </button>
              <button
                type="button"
                className={`pill-btn ${
                  changesLayout === "stream" ? "active" : ""
                }`}
                onClick={() => setChangesLayout("stream")}
              >
                按回合流水
              </button>
            </div>
          )}

          {/* 150ms Debounced Search + [↑][↓] k/N Match Jumper */}
          <div
            style={{
              display: "inline-flex",
              alignItems: "center",
              gap: 5,
            }}
          >
            <div style={{ position: "relative", display: "inline-flex", alignItems: "center" }}>
              <Search
                size={13}
                style={{
                  position: "absolute",
                  left: 9,
                  color: "var(--fg-muted)",
                  pointerEvents: "none",
                }}
              />
              <input
                ref={searchInputRef}
                type="text"
                className="input"
                placeholder="全文检索对话、命令或代码…"
                style={{ width: 214, paddingLeft: 28, paddingRight: searchInput ? 24 : 10 }}
                value={searchInput}
                onChange={(e) => setSearchInput(e.target.value)}
                onKeyDown={(e) => {
                  if (e.nativeEvent.isComposing) return;
                  if (e.key === "Enter") {
                    e.preventDefault();
                    if (searchInput !== activeQuery) {
                      setActiveQuery(searchInput);
                      void refreshSlice({ query: searchInput });
                    } else if (searchMatches.length > 0) {
                      jumpToSearchMatch(
                        e.shiftKey ? activeMatchIdx - 1 : activeMatchIdx + 1,
                      );
                    }
                  } else if (e.key === "Escape" && searchInput) {
                    e.preventDefault();
                    setSearchInput("");
                    setActiveQuery("");
                    void refreshSlice({ query: "" });
                  }
                }}
              />
              {searchInput && (
                <button
                  type="button"
                  title="清空检索"
                  onClick={() => {
                    setSearchInput("");
                    setActiveQuery("");
                    void refreshSlice({ query: "" });
                  }}
                  style={{
                    position: "absolute",
                    right: 6,
                    border: "none",
                    background: "transparent",
                    color: "var(--fg-muted)",
                    cursor: "pointer",
                    padding: 2,
                    display: "inline-flex",
                  }}
                >
                  <X size={12} />
                </button>
              )}
            </div>

            {activeQuery.trim() !== "" && matchCount !== null && (
              <div
                className="tcer-num"
                style={{
                  display: "inline-flex",
                  alignItems: "center",
                  gap: 3,
                  padding: "2px 6px",
                  borderRadius: 6,
                  background: "var(--bg-1)",
                  border: "1px solid var(--border-subtle)",
                  fontSize: 11.5,
                }}
                title={`共命中 ${matchCount} 处文本（分布在 ${searchMatches.length} 个位置），回车或点击上下箭头跳转`}
              >
                <span
                  style={{
                    color:
                      searchMatches.length > 0
                        ? "var(--fg-primary)"
                        : "var(--fg-muted)",
                    padding: "0 4px",
                  }}
                >
                  {searchMatches.length > 0
                    ? `${activeMatchIdx + 1} / ${searchMatches.length}`
                    : "0 / 0"}
                </span>
                <button
                  type="button"
                  className="wb-pane-icon-btn"
                  disabled={searchMatches.length === 0}
                  title="上一处命中 (Shift+Enter)"
                  onClick={() => jumpToSearchMatch(activeMatchIdx - 1)}
                >
                  <ChevronUp size={13} />
                </button>
                <button
                  type="button"
                  className="wb-pane-icon-btn"
                  disabled={searchMatches.length === 0}
                  title="下一处命中 (Enter)"
                  onClick={() => jumpToSearchMatch(activeMatchIdx + 1)}
                >
                  <ChevronDown size={13} />
                </button>
              </div>
            )}
          </div>
        </div>

        <div
          style={{
            display: "flex",
            alignItems: "center",
            gap: 8,
            flexWrap: "wrap",
          }}
        >
          <button
            type="button"
            className={`btn btn-sm ${
              (swimlaneManual ??
              (subagents.length > 0 ||
                (parentBundleCache ?? bundle).transcript.turns.length >= 2))
                ? "btn-subtle-accent"
                : ""
            }`}
            title="展开或收起多轨泳道执行火焰图（支持成本/时序双轴、Ctrl+滚轮缩放与拖拽框选）"
            onClick={() => {
              const cur =
                swimlaneManual ??
                (subagents.length > 0 ||
                  (parentBundleCache ?? bundle).transcript.turns.length >= 2);
              setSwimlaneManual(!cur);
            }}
          >
            <GitFork size={12} />
            <span>泳道火焰图</span>
          </button>
          {!(view === "changes" && changesLayout === "filetree") && (
            <>
              <button
                type="button"
                className="btn btn-sm"
                onClick={() => {
                  const next = !expandAll;
                  setExpandAll(next);
                  setTurnOverrides({});
                  setStepOverrides({});
                  void refreshSlice({
                    expandAll: next,
                    turnOverrides: {},
                    stepOverrides: {},
                  });
                }}
              >
                {expandAll ? "折叠全部过程" : "展开全部过程"}
              </button>
              <button
                type="button"
                className="btn btn-sm"
                onClick={() => {
                  const next = !showInjected;
                  setShowInjected(next);
                  void refreshSlice({ showInjected: next });
                }}
              >
                {showInjected ? "隐藏系统注入" : "显示系统注入"}
              </button>
            </>
          )}
          <button
            type="button"
            className="btn btn-sm"
            onClick={() => setFilesDrawerOpen(true)}
          >
            变更文件 ({bundle.file_changes.length})
          </button>
          {bundle.resume_cli && (
            <CopyButton
              text={bundle.cd_resume_bash || bundle.resume_cli}
              label="复制续聊命令"
            />
          )}
          <button
            type="button"
            className="btn btn-sm btn-primary"
            onClick={() => void handleExportMd(null)}
          >
            导出 Markdown
          </button>
        </div>
      </div>

      {/* Subagent / Swarm Forensic Topology Switcher Bar */}
      {subagents.length > 0 && (
        <div className="subagent-topology-bar">
          <span className="subagent-topology-label">
            <GitFork size={12} style={{ color: "#38bdf8" }} />
            <span>执行拓扑 ({subagents.length + 1})</span>
          </span>

          <button
            type="button"
            className={`subagent-chip ${activeSubagent === null ? "active" : ""}`}
            title="查看父会话主干对话与委派步骤"
            onClick={() => setSelectedSubagentId(null)}
          >
            {activeSubagent !== null && <ArrowLeft size={11} />}
            <span>父会话主干</span>
          </button>

          {subagents.map((sub, sIdx) => {
            const isSel = activeSubagent?.id === sub.id;
            const costText =
              sub.cost_usd >= 0.01
                ? `$${sub.cost_usd.toFixed(2)}`
                : sub.cost_usd > 0
                  ? `$${sub.cost_usd.toFixed(3)}`
                  : "$0.00";
            const shortMdl = sub.model ? shortenModelId(sub.model) : "";
            const displayLabel =
              sub.label && sub.label === sub.model
                ? shortMdl || sub.label
                : sub.label;
            const tipParts = [
              `子代理 #${sIdx + 1}: ${displayLabel}`,
              sub.agent_type ? `角色/类型: ${sub.agent_type}` : "",
              sub.model ? `模型: ${sub.model}` : "",
              `用量: ${(sub.total_tokens / 1000).toFixed(1)}K tok  成本: ${costText}  轮次: ${sub.turns}  净增: ${sub.net_loc >= 0 ? `+${sub.net_loc}` : sub.net_loc} 行`,
              sub.tool_errors > 0 ? `工具报错: ${sub.tool_errors} 次` : "",
              sub.is_killed ? "状态: 被中途终止的废弃执行体 (killed=1)" : "",
              sub.prompt_preview ? `委派指令: ${sub.prompt_preview}` : "",
            ]
              .filter(Boolean)
              .join("\n");

            return (
              <button
                key={sub.id}
                type="button"
                className={`subagent-chip ${isSel ? "active" : ""} ${
                  sub.is_killed ? "killed" : ""
                }`}
                title={tipParts}
                onClick={() => setSelectedSubagentId(sub.id)}
              >
                {sub.model && <VendorIcon model={sub.model} size={12} />}
                <span className="tcer-num" style={{ opacity: 0.72 }}>
                  #{sIdx + 1}
                </span>
                {sub.agent_type && (
                  <span className="subagent-role-pill">{sub.agent_type}</span>
                )}
                <span
                  style={{
                    maxWidth: 168,
                    overflow: "hidden",
                    textOverflow: "ellipsis",
                  }}
                >
                  {displayLabel}
                </span>
                {shortMdl && displayLabel !== shortMdl && (
                  <span
                    style={{
                      fontSize: 10.5,
                      color: "var(--fg-muted)",
                    }}
                  >
                    {shortMdl}
                  </span>
                )}
                <span
                  className="tcer-num"
                  style={{ color: "var(--metric-cost)", fontSize: 11 }}
                >
                  {costText}
                </span>
                <span
                  className="tcer-num"
                  style={{ color: "var(--fg-muted)", fontSize: 10.5 }}
                >
                  {sub.turns}轮
                </span>
                {sub.tool_errors > 0 && (
                  <span
                    className="tcer-num"
                    style={{
                      fontSize: 10,
                      padding: "0 4px",
                      borderRadius: 4,
                      background: "rgba(239, 68, 68, 0.18)",
                      color: "#fca5a5",
                    }}
                  >
                    错{sub.tool_errors}
                  </span>
                )}
                {sub.is_killed && (
                  <span
                    style={{
                      fontSize: 10,
                      padding: "0 5px",
                      borderRadius: 4,
                      background: "rgba(239, 68, 68, 0.22)",
                      color: "#fecaca",
                      fontWeight: 600,
                    }}
                  >
                    已终止
                  </span>
                )}
              </button>
            );
          })}
        </div>
      )}

      {/* Paradigm 1: Perfetto / Speedscope Multi-Track Execution Swimlane Flamechart */}
      {(swimlaneManual ??
        (subagents.length > 0 ||
          (parentBundleCache ?? bundle).transcript.turns.length >= 2)) && (
        <ExecutionSwimlaneChart
          parentBundle={parentBundleCache ?? bundle}
          subagents={subagents}
          activeSubagentId={selectedSubagentId}
          activeTurnIdx={visibleTurnIdx}
          onSelectSubagent={(sid) => setSelectedSubagentId(sid)}
          onJumpToParentTurn={(turnZero) => {
            if (selectedSubagentId !== null) {
              pendingParentJumpRef.current = { index: turnZero, byQuestion: false };
              setSelectedSubagentId(null);
            } else {
              revealTurn(turnZero);
            }
          }}
        />
      )}

      {/* Top Involved Files Churn Strip in `仅代码变更` (`changes`) Stream Mode */}
      {view === "changes" &&
        changesLayout === "stream" &&
        fileChangesSummary.sorted.length > 0 && (
          <div
            style={{
              padding: "8px 14px",
              background: "rgba(15, 18, 24, 0.92)",
              borderBottom: "1px solid var(--border-subtle)",
              display: "flex",
              alignItems: "center",
              gap: 8,
              overflowX: "auto",
              flexShrink: 0,
            }}
          >
            <span
              className="tcer-num"
              style={{
                display: "inline-flex",
                alignItems: "center",
                gap: 6,
                fontSize: 11.5,
                fontWeight: 600,
                color: "var(--fg-secondary)",
                flexShrink: 0,
                paddingRight: 4,
              }}
            >
              <FileCode2
                size={13}
                style={{ color: "var(--accent-native-bright)" }}
              />
              <span>涉及文件 ({fileChangesSummary.sorted.length})</span>
              <span style={{ color: "#86efac" }}>
                +{fileChangesSummary.totalAdded}
              </span>
              <span style={{ color: "#fca5a5" }}>
                -{fileChangesSummary.totalRemoved}
              </span>
            </span>

            {fileChangesSummary.sorted.map((fc) => {
              const turns = fc.turn_indices ?? fc.turns ?? [];
              const editCount = fc.edit_count ?? Math.max(1, turns.length);
              const isHighChurn = editCount >= 3;
              const isActive = activeFileChip === fc.path;
              const disp = fc.display_path || fc.path;
              return (
                <button
                  key={fc.path}
                  type="button"
                  onClick={() => {
                    setActiveFileChip(fc.path);
                    if (turns.length > 0) {
                      const cur = fileCycleMapRef.current[fc.path] ?? 0;
                      const targetTurn = turns[cur % turns.length];
                      fileCycleMapRef.current[fc.path] = cur + 1;
                      scrollToTurn(targetTurn);
                    }
                  }}
                  title={`${disp}\n编辑 ${editCount} 次（涉及回合：${turns
                    .map((t) => `U${t + 1}`)
                    .join(", ")}）\n点击定位对应代码变更 Diff（重复点击在多处改动间循环跳转）`}
                  style={{
                    display: "inline-flex",
                    alignItems: "center",
                    gap: 6,
                    padding: "3px 9px",
                    borderRadius: 6,
                    border: `1px solid ${
                      isActive
                        ? "var(--accent-native-bright)"
                        : isHighChurn
                          ? "rgba(245, 158, 11, 0.38)"
                          : "var(--border-subtle)"
                    }`,
                    background: isActive
                      ? "rgba(59, 130, 246, 0.16)"
                      : isHighChurn
                        ? "rgba(245, 158, 11, 0.08)"
                        : "var(--bg-2)",
                    color: "var(--fg-primary)",
                    fontSize: 11.5,
                    cursor: "pointer",
                    flexShrink: 0,
                  }}
                >
                  <span className="tcer-mono">{shortFileLabel(disp)}</span>
                  <span className="tcer-num" style={{ fontSize: 11 }}>
                    <span style={{ color: "#86efac" }}>+{fc.added}</span>{" "}
                    <span style={{ color: "#fca5a5" }}>-{fc.removed}</span>
                  </span>
                  <span
                    className="tcer-num"
                    style={{
                      padding: "0 5px",
                      borderRadius: 999,
                      fontSize: 10.5,
                      fontWeight: 600,
                      background: isHighChurn
                        ? "rgba(245, 158, 11, 0.22)"
                        : "rgba(255, 255, 255, 0.07)",
                      color: isHighChurn ? "#fcd34d" : "var(--fg-secondary)",
                    }}
                  >
                    {isHighChurn ? `返工 ${editCount} 次` : `${editCount} 次`}
                  </span>
                </button>
              );
            })}
          </div>
        )}

      {/* Paradigm 3: Cursor Composer / GitHub PR File-Tree Diff Review & Revision Scrubber */}
      {loading ? (
        <div
          className="card"
          style={{
            margin: 16,
            padding: 28,
            textAlign: "center",
            color: "var(--fg-secondary)",
          }}
        >
          正在切换会话并加载逐轮用量…
        </div>
      ) : error ? (
        <div style={{ padding: 20 }}>
          <EmptyState
            title="当前执行体转录加载失败"
            description={error}
            action={
              selectedSubagentId !== null ? (
                <button
                  type="button"
                  className="btn btn-sm btn-primary"
                  onClick={() => setSelectedSubagentId(null)}
                >
                  返回父会话主干
                </button>
              ) : undefined
            }
          />
        </div>
      ) : view === "changes" && changesLayout === "filetree" ? (
        <FileTreeDiffReview
          bundle={bundle}
          activeFileHint={activeFileChip}
          lazyDiffs={lazyDiffs}
          onRequestToolDiff={handleLoadToolDiff}
          onSelectFile={(fp) => setActiveFileChip(fp)}
          onJumpToConversationTurn={revealTurn}
        />
      ) : (
        /* Body: Left Turn Outline Rail + Right Virtualized Stream */
        <div style={{ display: "flex", flex: 1, minHeight: 0 }}>
        {/* Left Turn Outline Rail */}
        <div
          style={{
            width: 232,
            flexShrink: 0,
            borderRight: "1px solid var(--border-subtle)",
            display: "flex",
            flexDirection: "column",
            minHeight: 0,
            background: "rgba(11, 13, 18, 0.48)",
          }}
        >
          <div
            style={{
              padding: "8px 8px 6px",
              borderBottom: "1px solid var(--border-subtle)",
              display: "flex",
              flexDirection: "column",
              gap: 6,
              flexShrink: 0,
            }}
          >
            <div
              className="tcer-num"
              style={{
                fontSize: 11,
                fontWeight: 600,
                color: "var(--fg-muted)",
                padding: "0 2px",
                display: "flex",
                alignItems: "center",
                justifyContent: "space-between",
              }}
            >
              <span>回合导航</span>
              <span>
                {filteredOutlineItems.length} / {bundle.turn_index.length} 轮
              </span>
            </div>

            {/* [全部 | 改动 | 热点 | 报错 | 压缩] Semantic Filter Pills */}
            <div
              className="pill-strip"
              style={{ width: "100%", display: "flex", flexWrap: "wrap" }}
            >
              {(
                [
                  ["all", "全部", outlineCounts.all],
                  ["changes", "改动", outlineCounts.changes],
                  ["hotspot", "热点", outlineCounts.hotspot],
                  ["error", "报错", outlineCounts.error],
                  ["compaction", "压缩", outlineCounts.compaction],
                ] as [OutlineFilter, string, number][]
              ).map(([fid, flabel, fcnt]) => (
                <button
                  key={fid}
                  type="button"
                  className={`pill-btn ${outlineFilter === fid ? "active" : ""}`}
                  style={{
                    flex: 1,
                    padding: "2px 4px",
                    fontSize: 10.5,
                    opacity: fid !== "all" && fcnt === 0 ? 0.45 : 1,
                  }}
                  title={`${flabel}回合 (${fcnt})`}
                  onClick={() => setOutlineFilter(fid)}
                >
                  {flabel}
                </button>
              ))}
            </div>
          </div>

          <div
            style={{
              flex: 1,
              overflowY: "auto",
              padding: "6px 8px 18px",
            }}
          >
            {filteredOutlineItems.length === 0 ? (
              <div
                style={{
                  padding: "16px 8px",
                  fontSize: 11.5,
                  color: "var(--fg-muted)",
                  textAlign: "center",
                }}
              >
                无匹配的回合
              </div>
            ) : (
              filteredOutlineItems.map((item) => {
                const {
                  ti,
                  tIdx,
                  tKey,
                  qPrev,
                  tm,
                  added,
                  removed,
                  hasChange,
                  hasErr,
                  isHotspot,
                  hasCompaction,
                } = item;
                const isCurrentTurn = visibleTurnIdx === tIdx;
                const costTxt = fmtTurnUsd(tm?.cost_usd);

                return (
                  <button
                    key={tKey}
                    type="button"
                    className={`tree-item ${isCurrentTurn ? "active" : ""}`}
                    style={{
                      padding: "6px 8px",
                      marginBottom: 2,
                      width: "100%",
                      alignItems: "flex-start",
                    }}
                    onClick={() => revealTurn(tIdx)}
                    onContextMenu={(e) => {
                      e.preventDefault();
                      e.stopPropagation();
                      const fullTurn = turnByIdx.get(tIdx);
                      openContextMenu(
                        e.clientX,
                        e.clientY,
                        [
                          {
                            id: "jump-turn",
                            label: `跳转并聚焦 U${tIdx + 1}`,
                            tone: "accent",
                            onSelect: () => scrollToTurn(tIdx),
                          },
                          {
                            id: "toggle-breakdown",
                            label:
                              inspectedTurnIdx === tIdx
                                ? "收起本轮计费拆解"
                                : "展开本轮计费拆解",
                            onSelect: () => {
                              scrollToTurn(tIdx);
                              setInspectedTurnIdx((prev) =>
                                prev === tIdx ? null : tIdx,
                              );
                            },
                          },
                          { kind: "divider", id: "div-to-1" },
                          ...(fullTurn?.question?.text
                            ? [
                                {
                                  id: "copy-q",
                                  label: "复制本轮用户提问",
                                  onSelect: () =>
                                    copyToClipboardToast(
                                      fullTurn.question!.text,
                                      `已复制 U${tIdx + 1} 提问`,
                                    ),
                                },
                              ]
                            : []),
                          ...(fullTurn?.final_reply?.text
                            ? [
                                {
                                  id: "copy-a",
                                  label: "复制本轮助手回复",
                                  onSelect: () =>
                                    copyToClipboardToast(
                                      fullTurn.final_reply!.text,
                                      `已复制 U${tIdx + 1} 助手回复`,
                                    ),
                                },
                              ]
                            : []),
                          {
                            id: "export-turn",
                            label: `导出 U${tIdx + 1} Markdown`,
                            onSelect: () => void handleExportMd(tIdx),
                          },
                        ],
                        `回合 U${tIdx + 1}${costTxt ? ` (${costTxt})` : ""}`,
                      );
                    }}
                  >
                    <div
                      style={{
                        overflow: "hidden",
                        width: "100%",
                        textAlign: "left",
                      }}
                    >
                      <div
                        style={{
                          display: "flex",
                          alignItems: "center",
                          justifyContent: "space-between",
                          gap: 4,
                          fontSize: 11.5,
                          fontWeight: 600,
                        }}
                      >
                        <span
                          style={{
                            display: "inline-flex",
                            alignItems: "center",
                            gap: 5,
                          }}
                        >
                          <span className="tcer-num">U{tIdx + 1}</span>
                          {hasChange && (
                            <span
                              title={`包含代码改动 (+${added} / -${removed})`}
                              style={{
                                width: 6,
                                height: 6,
                                borderRadius: 999,
                                background: "#22c55e",
                                display: "inline-block",
                              }}
                            />
                          )}
                          {isHotspot && (
                            <span
                              title="高成本或高 Token 热点回合"
                              style={{
                                color: "#f59e0b",
                                display: "inline-flex",
                              }}
                            >
                              <Flame size={10} />
                            </span>
                          )}
                          {hasErr && (
                            <span
                              title="包含失败工具调用"
                              style={{
                                color: "#ef4444",
                                display: "inline-flex",
                              }}
                            >
                              <AlertCircle size={10} />
                            </span>
                          )}
                          {hasCompaction && (
                            <span
                              title="触发上下文压缩"
                              style={{
                                color: "#22d3ee",
                                fontSize: 10,
                                fontWeight: 600,
                              }}
                            >
                              压缩
                            </span>
                          )}
                          {ti.aborted && (
                            <span style={{ color: "#f59e0b", fontSize: 10 }}>
                              中断
                            </span>
                          )}
                        </span>

                        {costTxt && (
                          <span
                            className="tcer-num"
                            style={{
                              fontSize: 10.5,
                              color: isHotspot
                                ? "var(--metric-cost)"
                                : "var(--fg-muted)",
                              fontWeight: isHotspot ? 650 : 500,
                            }}
                          >
                            {costTxt}
                          </span>
                        )}
                      </div>

                      <div
                        style={{
                          fontSize: 11,
                          color: "var(--fg-secondary)",
                          whiteSpace: "nowrap",
                          overflow: "hidden",
                          textOverflow: "ellipsis",
                          marginTop: 1,
                        }}
                        title={qPrev}
                      >
                        {qPrev || "（无用户文本）"}
                      </div>
                    </div>
                  </button>
                );
              })
            )}
          </div>
        </div>

        {/* Virtualized Main Transcript Stream */}
        <div
          ref={parentRef}
          style={{
            flex: 1,
            overflowY: "auto",
            padding: "12px 18px 24px",
            position: "relative",
          }}
        >
          {rows.length === 0 ? (
            <EmptyState
              title={
                view === "changes"
                  ? "本会话没有记录到代码编辑或写入步骤"
                  : activeQuery
                    ? "未找到匹配的对话或命令内容"
                    : "暂无可展示的转录记录"
              }
            />
          ) : (
            <div
              style={{
                height: `${virtualizer.getTotalSize()}px`,
                width: "100%",
                position: "relative",
              }}
            >
              <div
                style={{
                  position: "absolute",
                  top: 0,
                  left: 0,
                  width: "100%",
                  transform: `translateY(${virtualItems[0]?.start ?? 0}px)`,
                }}
              >
              {virtualItems.map((vRow) => {
                const row = rows[vRow.index];
                if (!row) return null;
                const turnObj = turnByIdx.get(row.turn);
                const tm = telemetryByTurn.get(row.turn);
                const isActiveSearchRow = vRow.index === activeMatchedRowIdx;
                const stepExpanded =
                  row.kind === "step" ? isStepExpandedEffective(row) : false;

                return (
                  <div
                    key={String(vRow.key)}
                    data-index={vRow.index}
                    ref={virtualizer.measureElement}
                    style={{
                      width: "100%",
                      boxSizing: "border-box",
                      paddingBottom: 8,
                    }}
                  >
                    {row.kind === "turn_divider" && (
                      <div
                        style={{
                          height: 1,
                          background: "var(--border-subtle)",
                          margin: "6px 0",
                        }}
                      />
                    )}

                    {row.kind === "question" && turnObj?.question && (
                      <div
                        style={{
                          background: "rgba(59, 130, 246, 0.105)",
                          border: isActiveSearchRow
                            ? "1.5px solid rgba(245, 158, 11, 0.85)"
                            : "1px solid rgba(59, 130, 246, 0.28)",
                          borderRadius: 9,
                          padding: "11px 14px",
                        }}
                      >
                        <div
                          style={{
                            display: "flex",
                            alignItems: "center",
                            justifyContent: "space-between",
                            gap: 8,
                            flexWrap: "wrap",
                            marginBottom: 6,
                            fontSize: 11.5,
                            color: "#93c5fd",
                          }}
                        >
                          <div
                            style={{
                              display: "flex",
                              alignItems: "center",
                              gap: 9,
                              flexWrap: "wrap",
                            }}
                          >
                            <strong className="tcer-num">
                              用户提问 U{row.turn + 1}
                            </strong>
                            {turnObj.question.ts && (
                              <span
                                className="tcer-num"
                                style={{
                                  color: "var(--fg-muted)",
                                  fontWeight: 400,
                                }}
                              >
                                {fmtTs(turnObj.question.ts)}
                              </span>
                            )}
                            {renderTurnTelemetryPills(
                              row.turn,
                              turnObj.final_reply?.model,
                            )}
                          </div>

                          <div style={{ display: "flex", gap: 6 }}>
                            <CopyButton
                              text={turnObj.question.text}
                              label="复制提问"
                              className="btn btn-sm btn-ghost"
                            />
                            <button
                              type="button"
                              className="btn btn-sm btn-ghost"
                              onClick={() => void handleExportMd(row.turn)}
                            >
                              导出本轮
                            </button>
                          </div>
                        </div>

                        <div style={{ whiteSpace: "pre-wrap", fontSize: 13 }}>
                          {turnObj.question.text}
                        </div>

                        {renderInspectedTurnBreakdown(row.turn)}
                      </div>
                    )}

                    {row.kind === "timeline" && turnObj && (
                      <button
                        type="button"
                        className="btn"
                        style={{
                          width: "100%",
                          justifyContent: "space-between",
                          background: "var(--bg-2)",
                          padding: "7px 12px",
                          gap: 10,
                          flexWrap: "wrap",
                        }}
                        onClick={() => {
                          const nextTo = {
                            ...turnOverrides,
                            [turnObj.key]: !row.expanded,
                          };
                          setTurnOverrides(nextTo);
                          void refreshSlice({ turnOverrides: nextTo });
                        }}
                      >
                        <span
                          style={{
                            display: "inline-flex",
                            alignItems: "center",
                            gap: 8,
                            flexWrap: "wrap",
                          }}
                        >
                          <span
                            style={{
                              display: "inline-flex",
                              color: "var(--fg-muted)",
                            }}
                          >
                            {row.expanded ? (
                              <ChevronDown size={13} />
                            ) : (
                              <ChevronRight size={13} />
                            )}
                          </span>
                          <Terminal
                            size={12}
                            style={{ color: "var(--fg-secondary)" }}
                          />
                          <span>
                            {(
                              row.text ||
                              `执行过程 (${row.summary.tool_count} 次工具调用)`
                            ).replace(/\s*\u00b7\s*/g, "  ")}
                          </span>
                          {row.summary.failure_count > 0 && (
                            <Badge tone="danger">
                              失败 {row.summary.failure_count}
                            </Badge>
                          )}
                          {(row.summary.added_lines > 0 ||
                            row.summary.removed_lines > 0) && (
                            <span
                              className="tcer-num"
                              style={{ fontSize: 11.5 }}
                            >
                              <span style={{ color: "#86efac" }}>
                                +{row.summary.added_lines}
                              </span>{" "}
                              <span style={{ color: "#fca5a5" }}>
                                -{row.summary.removed_lines}
                              </span>
                            </span>
                          )}
                          {(tm?.compaction_count ?? 0) > 0 && (
                            <Badge tone="orch">
                              压缩 {tm?.compaction_count} 次
                            </Badge>
                          )}
                        </span>

                        <span
                          className="tcer-num"
                          style={{
                            fontSize: 11.5,
                            color: "var(--fg-secondary)",
                            display: "inline-flex",
                            alignItems: "center",
                            gap: 8,
                          }}
                        >
                          {row.summary.duration_ms !== null &&
                            row.summary.duration_ms > 0 && (
                              <span style={{ color: "var(--fg-muted)" }}>
                                {fmtStepDur(row.summary.duration_ms)}
                              </span>
                            )}
                          {row.summary.cost_usd !== null &&
                            row.summary.cost_usd > 0 && (
                              <span style={{ color: "var(--metric-cost)" }}>
                                {fmtTurnUsd(row.summary.cost_usd)}
                              </span>
                            )}
                        </span>
                      </button>
                    )}

                    {row.kind === "step" && (
                      <div
                        style={{
                          marginLeft: row.depth * 16 + (view === "changes" ? 0 : 10),
                          padding: "7px 12px",
                          borderRadius: 7,
                          background: "rgba(21, 25, 35, 0.76)",
                          border: isActiveSearchRow
                            ? "1.5px solid rgba(245, 158, 11, 0.85)"
                            : `1px solid ${
                                row.step.kind === "tool" &&
                                row.step.status === "error"
                                  ? "rgba(239, 68, 68, 0.4)"
                                  : "var(--border-subtle)"
                              }`,
                        }}
                      >
                        <div
                          style={{
                            display: "flex",
                            alignItems: "center",
                            justifyContent: "space-between",
                            cursor: "pointer",
                            userSelect: "none",
                          }}
                          onClick={() => {
                            const willExpand = !stepExpanded;
                            const nextSo = {
                              ...stepOverrides,
                              [row.step.id]: willExpand,
                            };
                            setStepOverrides(nextSo);
                            void refreshSlice({ stepOverrides: nextSo });
                            if (
                              willExpand &&
                              row.step.kind === "tool" &&
                              row.step.call &&
                              (row.step.call.diff ||
                                row.step.call.kind === "edit" ||
                                row.step.call.kind === "write") &&
                              !lazyDiffs[`diff:${row.step.id}`]
                            ) {
                              void handleLoadToolDiff(
                                `diff:${row.step.id}`,
                                row.step.call,
                              );
                            }
                          }}
                        >
                          {renderStepHeader(row.step, stepExpanded)}
                        </div>
                        {stepExpanded && renderStepDetail(row.step)}
                      </div>
                    )}

                    {row.kind === "final" && turnObj?.final_reply && (
                      <div
                        style={{
                          background: "var(--bg-2)",
                          border: isActiveSearchRow
                            ? "1.5px solid rgba(245, 158, 11, 0.85)"
                            : "1px solid var(--border-default)",
                          borderRadius: 9,
                          padding: "12px 15px",
                        }}
                      >
                        <div
                          style={{
                            display: "flex",
                            alignItems: "center",
                            justifyContent: "space-between",
                            gap: 8,
                            flexWrap: "wrap",
                            marginBottom: 8,
                            fontSize: 11.5,
                            color: "var(--fg-secondary)",
                          }}
                        >
                          <div
                            style={{
                              display: "flex",
                              alignItems: "center",
                              gap: 8,
                              flexWrap: "wrap",
                            }}
                          >
                            <span
                              style={{
                                display: "inline-flex",
                                alignItems: "center",
                                gap: 5,
                                color: "var(--fg-primary)",
                                fontWeight: 600,
                              }}
                            >
                              <Sparkles
                                size={12}
                                style={{ color: "var(--accent-native-bright)" }}
                              />
                              <span>助手回复</span>
                            </span>

                            {renderTurnTelemetryPills(
                              row.turn,
                              turnObj.final_reply.model,
                              true,
                            )}

                            {turnObj.final_reply.ts && (
                              <span
                                className="tcer-num"
                                style={{ color: "var(--fg-muted)" }}
                              >
                                {fmtTs(turnObj.final_reply.ts)}
                              </span>
                            )}
                          </div>

                          <CopyButton
                            text={turnObj.final_reply.text}
                            label="复制回复"
                            className="btn btn-sm btn-ghost"
                          />
                        </div>
                        <MarkdownBlock text={turnObj.final_reply.text} />
                      </div>
                    )}

                    {row.kind === "event" && (
                      <div
                        style={{
                          padding: "6px 12px",
                          borderRadius: 6,
                          background: "rgba(6, 182, 212, 0.08)",
                          border: isActiveSearchRow
                            ? "1.5px solid rgba(245, 158, 11, 0.85)"
                            : "1px solid rgba(6, 182, 212, 0.25)",
                          fontSize: 11.5,
                          color: "#a5f3fc",
                          display: "flex",
                          alignItems: "center",
                          gap: 8,
                        }}
                      >
                        <Minimize2 size={12} />
                        <span>
                          {(
                            row.body ||
                            row.block.text ||
                            row.block.kind ||
                            "系统上下文事件"
                          ).replace(/\s*\u00b7\s*/g, "  ")}
                        </span>
                      </div>
                    )}

                    {row.kind === "injected" && (
                      <div
                        style={{
                          padding: "5px 10px",
                          borderRadius: 6,
                          background: "rgba(255,255,255,0.03)",
                          fontSize: 11.5,
                          color: "var(--fg-muted)",
                        }}
                      >
                        [系统与编排器注入上下文 #{row.message_index}]
                      </div>
                    )}
                  </div>
                );
              })}
              </div>
            </div>
          )}
        </div>
      </div>
      )}

      {/* File Changes Drawer */}
      <Drawer
        open={filesDrawerOpen}
        title={`本会话变更文件汇总 (${bundle.file_changes.length})`}
        onClose={() => setFilesDrawerOpen(false)}
      >
        {bundle.file_changes.length === 0 ? (
          <EmptyState title="本会话没有记录到代码或文档修改" />
        ) : (
          <div className="data-table-wrap">
            <table className="data-table">
              <thead>
                <tr>
                  <th>文件路径</th>
                  <th>操作</th>
                  <th className="num">编辑次数</th>
                  <th className="num">新增</th>
                  <th className="num">删除</th>
                  <th>涉及回合</th>
                </tr>
              </thead>
              <tbody>
                {fileChangesSummary.sorted.map((fc) => {
                  const turnList = fc.turn_indices ?? fc.turns ?? [];
                  const opsList = Array.isArray(fc.ops) ? fc.ops : [];
                  const editCount =
                    fc.edit_count ?? Math.max(1, turnList.length);
                  return (
                    <tr key={fc.path}>
                      <td className="tcer-mono" style={{ fontSize: 12 }}>
                        {fc.display_path || fc.path}
                      </td>
                      <td>{opsList.join(", ")}</td>
                      <td className="num tcer-num">
                        {editCount >= 3 ? (
                          <Badge tone="warn">{editCount} 次</Badge>
                        ) : (
                          `${editCount} 次`
                        )}
                      </td>
                      <td className="num tcer-num" style={{ color: "#86efac" }}>
                        +{fc.added}
                      </td>
                      <td className="num tcer-num" style={{ color: "#fca5a5" }}>
                        -{fc.removed}
                      </td>
                      <td>
                        <div
                          style={{ display: "flex", gap: 4, flexWrap: "wrap" }}
                        >
                          {turnList.slice(0, 8).map((tIdx) => (
                            <button
                              key={tIdx}
                              type="button"
                              className="btn btn-sm tcer-num"
                              onClick={() => {
                                setFilesDrawerOpen(false);
                                revealTurn(tIdx);
                              }}
                            >
                              U{tIdx + 1}
                            </button>
                          ))}
                        </div>
                      </td>
                    </tr>
                  );
                })}
              </tbody>
            </table>
          </div>
        )}
      </Drawer>
    </div>
  );
}

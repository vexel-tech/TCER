import React, {
  Suspense,
  lazy,
  useCallback,
  useEffect,
  useMemo,
  useRef,
  useState,
} from "react";
import { useVirtualizer } from "@tanstack/react-virtual";
import { getCurrentWindow } from "@tauri-apps/api/window";
import { matchesSession } from "./sessionNavigation";
import { buildWorkspaceDisambigHints } from "./projectDisplay";
import {
  DEFAULT_QUICK_RANGE,
  formatLocalIsoDate,
  msUntilNextLocalMidnight,
  projectDirectorySignature,
  sinceForQuickRange,
  type QuickRange,
} from "./timeRange";
import {
  Archive,
  ArrowDownWideNarrow,
  ArrowLeft,
  BookOpen,
  Calendar,
  Check,
  ChevronDown,
  ChevronRight,
  CloudUpload,
  Command as CommandIcon,
  Copy,
  Download,
  Eye,
  EyeOff,
  Flag,
  Folder,
  GitBranch,
  GitFork,
  HelpCircle,
  Keyboard,
  Layers,
  ListFilter,
  MessageSquare,
  Minus,
  PanelLeftClose,
  PanelLeftOpen,
  PanelRight,
  Pin,
  RefreshCw,
  RotateCw,
  Search,
  Settings,
  ShieldCheck,
  Square,
  Terminal,
  Trash2,
  X,
} from "lucide-react";
import {
  ActivityRhythmStrip,
  BubbleScatterChart,
  CommandPalette,
  ContextMenuHost,
  CorrelationMatrixChart,
  Drawer,
  EmptyState,
  ErrorBoundary,
  Keycap,
  MeteringBadge,
  Modal,
  ModelComparisonGrid,
  MultiSeriesLineChart,
  ObservatoryOverview,
  SegmentedTabs,
  SessionTrendChart,
  SourceBadge,
  SourceIcon,
  ToastHost,
  TooltipHost,
  TurnTimelineChart,
  VendorIcon,
  apiTurnToUserTurnZero,
  compactTelemetryNum,
  copyToClipboardToast,
  dominantModelId,
  meteredText,
  netLinesText,
  hasActiveOverlay,
  notifyToast,
  openContextMenu,
  shortenModelId,
  sourceDisplayName,
  type AnalyzedProjectDto,
  type CommandItem,
  type ContextBloatAnatomyDto,
  type CrossSourceModelRow,
  type GlobalFileHitDto,
  type GlobalSessionHitDto,
  type GlobalWorkspaceHitDto,
  type ModelTransitionDto,
  type ProjectEntryDto,
  type ProjectRef,
  type ReportEnvelopeDto,
  type SessionMeta,
} from "@tcer/ui";
import {
  desktopApi,
  type BootstrapBundleDto,
  type HiddenEntry,
  type NativeSessionTargetDto,
  type SessionIdentity,
  type UpdateCheckDto,
} from "./ipc";
import { TranscriptReader } from "./components/TranscriptReader";
import { DockedTurnInspector } from "./components/DockedTurnInspector";
import {
  InsightsPanel,
  SemanticsAndDynamicsPanel,
} from "./components/InsightsAndSemantics";
import {
  DeleteModal,
  ExportModal,
  UpdateModal,
  UploadModal,
} from "./components/GlobalToolsViews";

const OrchestrationFlowBoard = lazy(() =>
  import("./components/OrchestrationFlowBoard").then((m) => ({
    default: m.OrchestrationFlowBoard,
  })),
);
const RealProjectsView = lazy(() =>
  import("./components/RealProjectsView").then((m) => ({
    default: m.RealProjectsView,
  })),
);
const TermbaseView = lazy(() =>
  import("./components/GlobalToolsViews").then((m) => ({
    default: m.TermbaseView,
  })),
);
const ArtifactsView = lazy(() =>
  import("./components/GlobalToolsViews").then((m) => ({
    default: m.ArtifactsView,
  })),
);
const WeeklyView = lazy(() =>
  import("./components/GlobalToolsViews").then((m) => ({
    default: m.WeeklyView,
  })),
);

type ActivityRoute =
  | "native"
  | "orchestration"
  | "rollup"
  | "termbase"
  | "artifacts"
  | "weekly";

type StageTab =
  | "overview"
  | "orchestration_dag"
  | "models"
  | "timeline"
  | "transcript"
  | "insights"
  | "semantics";

interface T3OriginLinkLike {
  t3_project_key?: string;
  t3_thread_id?: string;
  t3_title?: string | null;
  unit_id?: string | null;
}

function parseLocalDateBoundaryMs(
  dateStr: string,
  endOfDay: boolean,
): number | null {
  const m = /^(\d{4})-(\d{2})-(\d{2})$/.exec(dateStr.trim());
  if (!m) return null;
  const y = Number(m[1]);
  const mo = Number(m[2]) - 1;
  const d = Number(m[3]);
  const dt = endOfDay
    ? new Date(y, mo, d, 23, 59, 59, 999)
    : new Date(y, mo, d, 0, 0, 0, 0);
  const ms = dt.getTime();
  return Number.isFinite(ms) ? ms : null;
}

function projectRefUid(r: ProjectRef | null | undefined): string {
  if (!r) return "";
  return `${r.source}:${r.config_root ?? ""}:${r.key}`;
}

function sameProjectRef(
  a: ProjectRef | null | undefined,
  b: ProjectRef | null | undefined,
): boolean {
  if (!a || !b) return false;
  return projectRefUid(a) === projectRefUid(b);
}

function normPathKey(p: string | null | undefined): string {
  return (p || "")
    .trim()
    .replace(/\\/g, "/")
    .replace(/\/+$/, "")
    .toLowerCase();
}

function parseProjectDisplay(
  ref: ProjectRef | null | undefined,
  iconKey?: string,
): {
  baseName: string;
  parentHint: string | null;
  rootBadge: string | null;
} {
  if (!ref) {
    return { baseName: "-", parentHint: null, rootBadge: null };
  }
  const rawDisplay = (ref.display_name || ref.cwd || ref.key || "").trim();
  const pathCandidate = (ref.cwd || rawDisplay).replace(/\\/g, "/");
  const segs = pathCandidate.split("/").filter(Boolean);
  const dispSegs = rawDisplay.replace(/\\/g, "/").split("/").filter(Boolean);

  const baseName =
    dispSegs.length > 0
      ? dispSegs[dispSegs.length - 1]
      : segs.length > 0
        ? segs[segs.length - 1]
        : rawDisplay || ref.key;

  let parentHint: string | null = null;
  if (dispSegs.length >= 2) {
    parentHint = dispSegs[dispSegs.length - 2];
  } else if (segs.length >= 2) {
    const cand = segs[segs.length - 2];
    if (
      cand &&
      !["home", "users", "work", "root", "tmp"].includes(cand.toLowerCase())
    ) {
      parentHint = cand;
    }
  }

  let rootBadge: string | null = null;
  if (ref.config_root) {
    const cfgSegs = ref.config_root
      .replace(/\\/g, "/")
      .split("/")
      .filter(Boolean);
    const cfgBase = cfgSegs[cfgSegs.length - 1] || "";
    if (
      iconKey === "ccswitch" ||
      (ref.source === "claude" &&
        cfgBase &&
        cfgBase.toLowerCase() !== ".claude")
    ) {
      rootBadge = cfgBase || "自定义根";
    }
  } else if (iconKey === "ccswitch") {
    rootBadge = "自定义根";
  }

  return { baseName, parentHint, rootBadge };
}

function prettyShortModel(raw: string | null | undefined): string {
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

function identityFromMeta(meta: SessionMeta, project: string): SessionIdentity {
  const stem =
    meta.path.split(/[/\\]/).pop()?.replace(/\.jsonl(\.zst)?$/, "") || "";
  return {
    source: String(meta.source || "claude"),
    key: meta.session_id || stem,
    path: meta.path || null,
    title: meta.title || meta.session_id || stem,
    project,
    config_root: null,
  };
}

function sessionMarkKey(meta: SessionMeta): string {
  const stem =
    meta.path.split(/[/\\]/).pop()?.replace(/\.jsonl(\.zst)?$/, "") || "";
  return `${meta.source}:${meta.session_id || stem || meta.path}`;
}

function fmtShortSessionTime(ms: number | null | undefined): string {
  if (!ms || ms <= 0) return "-";
  const d = new Date(ms);
  if (Number.isNaN(d.getTime())) return "-";
  const mm = String(d.getMonth() + 1).padStart(2, "0");
  const dd = String(d.getDate()).padStart(2, "0");
  const hh = String(d.getHours()).padStart(2, "0");
  const mi = String(d.getMinutes()).padStart(2, "0");
  return `${mm}-${dd} ${hh}:${mi}`;
}

function fmtAxisDateLabel(ms: number | null | undefined, seq: number): string {
  if (!ms || ms <= 0) return `#${seq + 1}`;
  const d = new Date(ms);
  if (Number.isNaN(d.getTime())) return `#${seq + 1}`;
  const mm = String(d.getMonth() + 1).padStart(2, "0");
  const dd = String(d.getDate()).padStart(2, "0");
  return `${mm}/${dd}`;
}

function fmtCompactDuration(
  durMs: number | null | undefined,
  startMs: number | null | undefined,
  endMs: number | null | undefined,
): string {
  let ms = durMs && durMs > 0 ? durMs : 0;
  if (!ms && startMs && endMs && endMs > startMs) {
    ms = endMs - startMs;
  }
  if (ms <= 0) return "";
  const totalSec = Math.round(ms / 1000);
  if (totalSec < 60) return `${totalSec}s`;
  const totalMin = totalSec / 60;
  if (totalMin < 60) return `${Math.round(totalMin)}m`;
  return `${(totalMin / 60).toFixed(1)}h`;
}

function fmtCompactCostUsd(cost: number): string {
  const abs = Math.abs(cost);
  const sign = cost < 0 ? "-" : "";
  if (abs === 0) return "$0.00";
  if (abs < 0.01) return `${sign}$${abs.toFixed(4)}`;
  if (abs < 1) return `${sign}$${abs.toFixed(3)}`;
  if (abs >= 1000) {
    return `${sign}$${abs.toLocaleString("en-US", {
      minimumFractionDigits: 2,
      maximumFractionDigits: 2,
    })}`;
  }
  return `${sign}$${abs.toFixed(2)}`;
}

function sessionCostText(sEnv: ReportEnvelopeDto): {
  text: string;
  exact: string;
  muted: boolean;
} {
  const exact = meteredText(sEnv, "cost");
  if (sEnv.metering_badge.kind === "unmetered") {
    return { text: "不适用", exact, muted: true };
  }
  const prefix = sEnv.metering_badge.kind === "lower_bound" ? "≥ " : "";
  return {
    text: `${prefix}${fmtCompactCostUsd(sEnv.report.cost)}`,
    exact,
    muted: sEnv.report.cost <= 0,
  };
}

function extractT3Origin(
  env: ReportEnvelopeDto | null | undefined,
): T3OriginLinkLike | null {
  if (!env) return null;
  const candidate = (env as unknown as { t3_origin?: T3OriginLinkLike | null })
    .t3_origin;
  if (
    candidate &&
    (candidate.t3_thread_id || candidate.t3_project_key || candidate.unit_id)
  ) {
    return candidate;
  }
  return null;
}

function workspacePinKey(wsId: string, ref: ProjectRef): string {
  const cwdKey = normPathKey(ref.cwd || ref.display_name);
  return cwdKey ? `cwd:${cwdKey}` : wsId;
}

interface SidebarWorkspaceItem {
  id: string;
  pinKey: string;
  primaryRef: ProjectRef;
  memberEntries: ProjectEntryDto[];
  memberRefs: ProjectRef[];
  distinctIcons: { source: string; iconKey?: string; label: string }[];
  hasSessions: boolean;
  approxSessions: number;
  pinned: boolean;
  latestActivityMs: number | null;
  isMultiSource: boolean;
  baseName: string;
  parentHint: string | null;
  rootBadge: string | null;
}

const SOURCE_ICON_ORDER = [
  "claude",
  "ccswitch",
  "codex",
  "opencode",
  "omp",
  "pi",
  "antigravity",
  "t3",
];

const UI_FONT_OPTIONS = [
  { id: "google-sans", label: "Google Sans", css: '"Google Sans", "Microsoft YaHei UI", sans-serif' },
  { id: "inter", label: "Inter Variable", css: '"Inter Variable", "Inter", "Segoe UI", "Microsoft YaHei UI", sans-serif' },
  { id: "segoe-ui", label: "Segoe UI", css: '"Segoe UI", "Microsoft YaHei UI", sans-serif' },
  { id: "yahei", label: "微软雅黑", css: '"Microsoft YaHei UI", "PingFang SC", sans-serif' },
  { id: "system", label: "系统默认", css: 'system-ui, -apple-system, "Segoe UI", sans-serif' },
] as const;

const MONO_FONT_OPTIONS = [
  { id: "google-sans-code", label: "Google Sans Code", css: '"Google Sans Code", "Consolas", monospace' },
  { id: "consolas", label: "Consolas", css: '"Consolas", "Google Sans Code", monospace' },
  { id: "cascadia", label: "Cascadia Code", css: '"Cascadia Code", "Cascadia Mono", "Consolas", monospace' },
  { id: "jetbrains", label: "JetBrains Mono", css: '"JetBrains Mono", "Consolas", monospace' },
  { id: "system-mono", label: "系统等宽", css: 'ui-monospace, SFMono-Regular, Menlo, Consolas, monospace' },
] as const;

const UI_FONT_SIZES = [12, 13, 14, 15, 16] as const;
const MONO_FONT_SIZES = [11, 12, 13, 14, 15] as const;

const DEFAULT_UI_FONT_ID = "google-sans";
const DEFAULT_UI_FONT_SIZE = 14;
const DEFAULT_MONO_FONT_ID = "google-sans-code";
const DEFAULT_MONO_FONT_SIZE = 13;

export function App() {
  const [bootstrap, setBootstrap] = useState<BootstrapBundleDto | null>(null);
  const [bootError, setBootError] = useState<string | null>(null);

  const [route, setRoute] = useState<ActivityRoute>("native");
  const lastExplorerRouteRef = useRef<"native" | "orchestration">("native");
  if (route === "native" || route === "orchestration") {
    lastExplorerRouteRef.current = route;
  }
  // Default to "native" (全部原生来源) so projects across all tools appear together unified by physical workspace
  const [nativeSource, setNativeSource] = useState<string>("native");
  const [orchSource] = useState<string>("t3");

  const [quickRange, setQuickRange] = useState<QuickRange>(DEFAULT_QUICK_RANGE);
  const [calendarDay, setCalendarDay] = useState<string>(() =>
    formatLocalIsoDate(new Date()),
  );
  const calendarDayRef = useRef<string>(calendarDay);
  calendarDayRef.current = calendarDay;
  const [until, setUntil] = useState<string>("");
  const since = useMemo(
    () => sinceForQuickRange(quickRange, calendarDay),
    [quickRange, calendarDay],
  );
  const [hideEmptyProjects, setHideEmptyProjects] = useState<boolean>(true);
  const [sidebarQuery, setSidebarQuery] = useState<string>("");
  const [flagOnly, setFlagOnly] = useState<boolean>(false);
  const [pinnedSessions, setPinnedSessions] = useState<string[]>([]);
  const [flaggedSessions, setFlaggedSessions] = useState<string[]>([]);
  const [pinnedWorkspaces, setPinnedWorkspaces] = useState<string[]>([]);
  const [workspaceSort, setWorkspaceSort] = useState<"recent" | "volume">(
    "recent",
  );

  const [sidebarWidth, setSidebarWidth] = useState<number>(276);
  const [resizingSidebar, setResizingSidebar] = useState<boolean>(false);
  const [expandedWorkspaces, setExpandedWorkspaces] = useState<
    Record<string, boolean>
  >({});
  const [workspaceAnalyses, setWorkspaceAnalyses] = useState<
    Record<string, AnalyzedProjectDto>
  >({});
  const [loadingWorkspaceKeys, setLoadingWorkspaceKeys] = useState<
    Record<string, boolean>
  >({});
  const workspaceAnalysesRef = useRef<Record<string, AnalyzedProjectDto>>({});
  workspaceAnalysesRef.current = workspaceAnalyses;
  const resultKeyRef = useRef<string>("");
  const expandedWorkspacesRef = useRef<Record<string, boolean>>({});
  expandedWorkspacesRef.current = expandedWorkspaces;
  const filteredWorkspacesRef = useRef<SidebarWorkspaceItem[]>([]);
  const inFlightPeeksRef = useRef<Set<string>>(new Set());
  const manuallyToggledWsRef = useRef<Set<string>>(new Set());
  const pendingSelectSessionRef = useRef<{
    wsKey: string;
    origIdx: number;
    openTranscript?: boolean;
  } | null>(null);
  const [filterPopoverOpen, setFilterPopoverOpen] = useState<boolean>(false);
  const [settingsOpen, setSettingsOpen] = useState<boolean>(false);
  const [settingsTab, setSettingsTab] = useState<"typography" | "general">(
    "typography",
  );
  const [updateInfo, setUpdateInfo] = useState<UpdateCheckDto | null>(null);
  const [updateHover, setUpdateHover] = useState<boolean>(false);
  const [uiFontId, setUiFontId] = useState<string>(DEFAULT_UI_FONT_ID);
  const [uiFontSize, setUiFontSize] = useState<number>(DEFAULT_UI_FONT_SIZE);
  const [monoFontId, setMonoFontId] = useState<string>(DEFAULT_MONO_FONT_ID);
  const [monoFontSize, setMonoFontSize] = useState<number>(
    DEFAULT_MONO_FONT_SIZE,
  );
  const [showTelemetryInspector, setShowTelemetryInspector] =
    useState<boolean>(true);
  const [windowMaximized, setWindowMaximized] = useState<boolean>(false);

  const appWindow = useMemo(() => {
    try {
      return getCurrentWindow();
    } catch {
      return null;
    }
  }, []);

  useEffect(() => {
    if (!appWindow) return;
    let active = true;
    appWindow
      .isMaximized()
      .then((m) => {
        if (active) setWindowMaximized(m);
      })
      .catch(() => {});
    let unlisten: (() => void) | null = null;
    appWindow
      .onResized(() => {
        appWindow
          .isMaximized()
          .then((m) => {
            if (active) setWindowMaximized(m);
          })
          .catch(() => {});
      })
      .then((fn) => {
        unlisten = fn;
      })
      .catch(() => {});
    return () => {
      active = false;
      unlisten?.();
    };
  }, [appWindow]);

  const [directory, setDirectory] = useState<{
    source: string;
    projects: ProjectEntryDto[];
  } | null>(null);
  const [loadingProjects, setLoadingProjects] = useState<boolean>(false);
  const [selectedRef, setSelectedRef] = useState<ProjectRef | null>(null);
  const savedLastProjectRef = useRef<string | null>(null);
  const beforeEmptyRangeRef = useRef<ProjectRef | null>(null);

  const [result, setResult] = useState<{
    key: string;
    data: AnalyzedProjectDto;
  } | null>(null);
  const [analyzing, setAnalyzing] = useState<boolean>(false);
  const [analyzeError, setAnalyzeError] = useState<string | null>(null);

  // `null` = Project Aggregate view; `0..N-1` = individual Session/Flow view
  const [selectedSessionIdx, setSelectedSessionIdx] = useState<number | null>(
    null,
  );
  const [stageTab, setStageTab] = useState<StageTab>("overview");
  const [transcriptJump, setTranscriptJump] = useState<{
    session: string;
    turnZero: number;
    filePath?: string;
  } | null>(null);
  const consumeTranscriptJump = useCallback(() => setTranscriptJump(null), []);
  const projectsReqSeqRef = useRef<number>(0);
  const analyzeReqSeqRef = useRef<number>(0);
  const [contextAnatomy, setContextAnatomy] =
    useState<ContextBloatAnatomyDto | null>(null);
  const [drillDownFilter, setDrillDownFilter] = useState<{
    indices: number[];
    label: string;
  } | null>(null);
  const [inspectedTarget, setInspectedTarget] = useState<{
    sessionOrigIdx: number;
    turnZeroIdx: number;
  } | null>(null);

  // Live Copilot File Watcher state (100% local stat() FNV-1a fingerprint, zero network)
  const [liveWatch, setLiveWatch] = useState<boolean>(true);
  const [liveSyncedPulse, setLiveSyncedPulse] = useState(false);
  const [lastLiveSyncTime, setLastLiveSyncTime] = useState<string | null>(null);
  const liveFingerprintRef = useRef<{ key: string; fp: string } | null>(null);
  const livePollingBusyRef = useRef<boolean>(false);
  const dirSyncBusyRef = useRef<boolean>(false);
  const directorySigRef = useRef<{ source: string; sig: string } | null>(null);

  const analysisRef = useRef<AnalyzedProjectDto | null>(null);
  const analysisBusyRef = useRef(false);
  const selectedSessionIdxRef = useRef<number | null>(null);
  selectedSessionIdxRef.current = selectedSessionIdx;
  const stageTabRef = useRef<StageTab>("overview");
  stageTabRef.current = stageTab;

  // Pending deep-link jump from Orchestration Reconciliation or Global Spotlight -> Session / Turn
  const pendingJumpRef = useRef<{
    source: string;
    projectRef: ProjectRef;
    sessionId: string;
    sessionPath?: string;
    targetTab?: StageTab;
    turnZeroBased?: number;
    filePath?: string;
  } | null>(null);

  // Pending reverse jump from Native Harness session (`t3_origin`) -> Orchestration Flow DAG
  const pendingT3JumpRef = useRef<{
    t3ProjectKey: string;
    t3ThreadId: string;
    unitId: string;
    cwdHint: string | null;
  } | null>(null);

  // Pending jump from All-Projects Rollup -> Workbench project
  const pendingRollupProjectRef = useRef<{
    source: string;
    keyOrCwd: string;
  } | null>(null);

  const sidebarSearchInputRef = useRef<HTMLInputElement | null>(null);
  const sessionScrollRef = useRef<HTMLDivElement | null>(null);
  const filterPopoverRef = useRef<HTMLDivElement | null>(null);

  // Modals & Drawers
  const [paletteOpen, setPaletteOpen] = useState(false);
  const [exportOpen, setExportOpen] = useState(false);
  const [uploadOpen, setUploadOpen] = useState(false);
  const [updateOpen, setUpdateOpen] = useState(false);
  const [shortcutsOpen, setShortcutsOpen] = useState(false);
  const [guideOpen, setGuideOpen] = useState(false);
  const [sidebarCollapsed, setSidebarCollapsed] = useState(false);
  const [pendingModelFilter, setPendingModelFilter] = useState<string | null>(
    null,
  );
  const [hiddenDrawerOpen, setHiddenDrawerOpen] = useState(false);
  const [deleteTarget, setDeleteTarget] = useState<{
    open: boolean;
    wholeProject: boolean;
    identities: SessionIdentity[];
  }>({ open: false, wholeProject: false, identities: [] });
  const [hiddenEntries, setHiddenEntries] = useState<HiddenEntry[]>([]);

  const activeSource =
    lastExplorerRouteRef.current === "orchestration" ? orchSource : nativeSource;
  const projects = useMemo(
    () => directory?.source === activeSource ? directory.projects : [],
    [directory, activeSource],
  );
  const showExplorer = route === "native" || route === "orchestration";
  const isUnifiedAllNative = route === "native" && nativeSource === "native";

  const pinnedWorkspaceSet = useMemo(
    () => new Set(pinnedWorkspaces),
    [pinnedWorkspaces],
  );

  const toggleSidebarCollapsed = useCallback(() => {
    setSidebarCollapsed((prev) => {
      const next = !prev;
      desktopApi.saveUiPrefs({ sidebar_collapsed: next }).catch(() => {});
      return next;
    });
  }, []);

  const toggleWorkspaceSort = useCallback(() => {
    setWorkspaceSort((prev) => {
      const next = prev === "recent" ? "volume" : "recent";
      desktopApi.saveUiPrefs({ workspace_sort: next }).catch(() => {});
      notifyToast(
        next === "volume" ? "项目已按会话体量排序" : "项目已按最近活跃排序",
        "info",
      );
      return next;
    });
  }, []);

  const togglePinWorkspace = useCallback(
    (ws: SidebarWorkspaceItem, e: React.MouseEvent) => {
      e.stopPropagation();
      e.preventDefault();
      const currently =
        pinnedWorkspaceSet.has(ws.pinKey) || pinnedWorkspaceSet.has(ws.id);
      const next = currently
        ? pinnedWorkspaces.filter((k) => k !== ws.pinKey && k !== ws.id)
        : [...pinnedWorkspaces, ws.pinKey];
      setPinnedWorkspaces(next);
      desktopApi.saveUiPrefs({ pinned_workspaces: next }).catch(() => {});
      notifyToast(
        currently ? `已取消置顶 ${ws.baseName}` : `已置顶工作区 ${ws.baseName}`,
        "info",
      );
    },
    [pinnedWorkspaceSet, pinnedWorkspaces],
  );

  const toggleLiveWatch = useCallback(() => {
    setLiveWatch((prev) => {
      const next = !prev;
      desktopApi.saveUiPrefs({ live_watch: next }).catch(() => {});
      notifyToast(next ? "已开启实时跟随同步" : "已暂停实时跟随同步", "info");
      return next;
    });
  }, []);

  const applyQuickRange = useCallback((r: QuickRange) => {
    const today = formatLocalIsoDate(new Date());
    if (today !== calendarDayRef.current) {
      calendarDayRef.current = today;
      setCalendarDay(today);
    }
    manuallyToggledWsRef.current.clear();
    setQuickRange(r);
    setUntil("");
  }, []);

  // Group ProjectEntryDto items by physical workspace in `[全部]` mode, or 1-to-1 in single-source tabs
  const allWorkspaces: SidebarWorkspaceItem[] = useMemo(() => {
    const srcOrder = ["claude", "ccswitch", "codex", "opencode", "omp", "pi", "antigravity", "t3"];
    const sortList = (items: SidebarWorkspaceItem[]) =>
      items.sort((a, b) => {
        if (a.hasSessions !== b.hasSessions) {
          return Number(b.hasSessions) - Number(a.hasSessions);
        }
        if (a.pinned !== b.pinned) {
          return Number(b.pinned) - Number(a.pinned);
        }
        if (workspaceSort === "volume" && b.approxSessions !== a.approxSessions) {
          return b.approxSessions - a.approxSessions;
        }
        if ((b.latestActivityMs ?? 0) !== (a.latestActivityMs ?? 0)) {
          return (b.latestActivityMs ?? 0) - (a.latestActivityMs ?? 0);
        }
        if (b.approxSessions !== a.approxSessions) {
          return b.approxSessions - a.approxSessions;
        }
        return a.baseName.localeCompare(b.baseName);
      });

    if (!isUnifiedAllNative) {
      const single = projects.map((entry) => {
        const uid = projectRefUid(entry.project_ref);
        const pinKey = workspacePinKey(uid, entry.project_ref);
        const parsed = parseProjectDisplay(entry.project_ref, entry.icon_key);
        const approxSessions =
          entry.approx_sessions ?? (entry.has_sessions ? 1 : 0);
        return {
          id: uid,
          pinKey,
          primaryRef: entry.project_ref,
          memberEntries: [entry],
          memberRefs: [entry.project_ref],
          distinctIcons: [
            {
              source: entry.project_ref.source,
              iconKey: entry.icon_key,
              label: sourceDisplayName(entry.project_ref.source, entry.icon_key),
            },
          ],
          hasSessions: entry.has_sessions,
          approxSessions,
          pinned: pinnedWorkspaceSet.has(pinKey) || pinnedWorkspaceSet.has(uid),
          latestActivityMs: entry.latest_activity_ms,
          isMultiSource: false,
          baseName: parsed.baseName,
          parentHint: parsed.parentHint,
          rootBadge: parsed.rootBadge,
        };
      });
      return sortList(single);
    }

    const groups = new Map<string, ProjectEntryDto[]>();
    for (const entry of projects) {
      const rawKey =
        entry.workspace_key ||
        entry.project_ref.cwd ||
        projectRefUid(entry.project_ref);
      const gk = normPathKey(rawKey) || projectRefUid(entry.project_ref);
      const list = groups.get(gk) ?? [];
      list.push(entry);
      groups.set(gk, list);
    }

    const out: SidebarWorkspaceItem[] = [];
    for (const [gk, entries] of groups.entries()) {
      const sorted = [...entries].sort((a, b) => {
        if (a.has_sessions !== b.has_sessions) {
          return Number(b.has_sessions) - Number(a.has_sessions);
        }
        return (b.latest_activity_ms ?? 0) - (a.latest_activity_ms ?? 0);
      });
      const hasSessions = sorted.some((e) => e.has_sessions);
      const activeEntries = hasSessions
        ? sorted.filter((e) => e.has_sessions)
        : sorted;
      const memberRefs = activeEntries.map((e) => e.project_ref);
      const approxSessions = activeEntries.reduce(
        (sum, e) => sum + (e.approx_sessions ?? (e.has_sessions ? 1 : 0)),
        0,
      );
      let latestMs: number | null = null;
      for (const e of sorted) {
        if (
          e.latest_activity_ms &&
          (latestMs === null || e.latest_activity_ms > latestMs)
        ) {
          latestMs = e.latest_activity_ms;
        }
      }

      const iconMap = new Map<
        string,
        { source: string; iconKey?: string; label: string }
      >();
      for (const e of activeEntries) {
        const ik = e.icon_key || e.project_ref.source;
        if (!iconMap.has(ik)) {
          iconMap.set(ik, {
            source: e.project_ref.source,
            iconKey: e.icon_key,
            label: sourceDisplayName(e.project_ref.source, e.icon_key),
          });
        }
      }
      const distinctIcons = Array.from(iconMap.entries())
        .sort((a, b) => {
          const ia = srcOrder.indexOf(a[0]);
          const ib = srcOrder.indexOf(b[0]);
          return (ia < 0 ? 99 : ia) - (ib < 0 ? 99 : ib);
        })
        .map(([, v]) => v);

      const primary = activeEntries[0] ?? sorted[0];
      const displaySeed: ProjectRef = primary.workspace_display
        ? { ...primary.project_ref, display_name: primary.workspace_display }
        : primary.project_ref;
      const parsed = parseProjectDisplay(
        displaySeed,
        activeEntries.length === 1 ? primary.icon_key : undefined,
      );
      const wsId = `ws:${gk}`;
      const pinKey = workspacePinKey(wsId, displaySeed);

      out.push({
        id: wsId,
        pinKey,
        primaryRef: primary.project_ref,
        memberEntries: sorted,
        memberRefs,
        distinctIcons,
        hasSessions,
        approxSessions,
        pinned: pinnedWorkspaceSet.has(pinKey) || pinnedWorkspaceSet.has(wsId),
        latestActivityMs: latestMs,
        isMultiSource: memberRefs.length > 1,
        baseName: parsed.baseName,
        parentHint: parsed.parentHint,
        rootBadge: activeEntries.length === 1 ? parsed.rootBadge : null,
      });
    }

    return sortList(out);
  }, [projects, isUnifiedAllNative, pinnedWorkspaceSet, workspaceSort]);

  const workspaceKeyFor = useCallback(
    (ws: SidebarWorkspaceItem) =>
      JSON.stringify([
        activeSource,
        ws.id,
        ws.memberRefs.map(projectRefUid),
        since,
        until,
      ]),
    [activeSource, since, until],
  );

  const activeWorkspace = useMemo(() => {
    if (!selectedRef) return null;
    return (
      allWorkspaces.find((ws) =>
        ws.memberEntries.some((e) => sameProjectRef(e.project_ref, selectedRef)),
      ) ?? null
    );
  }, [allWorkspaces, selectedRef]);

  const activeWorkspaceRef = useRef<SidebarWorkspaceItem | null>(null);
  activeWorkspaceRef.current = activeWorkspace;

  const setActiveProjectExpanded = useCallback((expanded: boolean) => {
    const cur = activeWorkspaceRef.current;
    if (!cur) return;
    if (!expanded) {
      manuallyToggledWsRef.current.add(cur.id);
    } else {
      manuallyToggledWsRef.current.delete(cur.id);
    }
    setExpandedWorkspaces((prev) =>
      prev[cur.id] === expanded ? prev : { ...prev, [cur.id]: expanded },
    );
  }, []);

  const preloadWorkspace = useCallback(
    (ws: SidebarWorkspaceItem, opts?: { force?: boolean }) => {
      if (!ws.memberRefs.length) return;
      const wsKey = workspaceKeyFor(ws);
      if (!opts?.force && workspaceAnalysesRef.current[wsKey]) return;
      if (!opts?.force && inFlightPeeksRef.current.has(wsKey)) return;
      inFlightPeeksRef.current.add(wsKey);
      if (!workspaceAnalysesRef.current[wsKey]) {
        setLoadingWorkspaceKeys((prev) =>
          prev[wsKey] ? prev : { ...prev, [wsKey]: true },
        );
      }
      desktopApi
        .peekWorkspace(ws.memberRefs, since || undefined, until || undefined)
        .then((res) => {
          setWorkspaceAnalyses((prev) => ({ ...prev, [wsKey]: res }));
        })
        .catch(() => {
          // Transient peek errors leave the project clickable for direct foreground load.
        })
        .finally(() => {
          inFlightPeeksRef.current.delete(wsKey);
          setLoadingWorkspaceKeys((prev) => {
            if (!prev[wsKey]) return prev;
            const next = { ...prev };
            delete next[wsKey];
            return next;
          });
        });
    },
    [workspaceKeyFor, since, until],
  );

  const activeWorkspaceKey = activeWorkspace
    ? workspaceKeyFor(activeWorkspace)
    : "";
  // Never pair the new workspace's title or actions with a previous result.
  const analysis =
    result?.key === activeWorkspaceKey
      ? result.data
      : activeWorkspaceKey
        ? (workspaceAnalyses[activeWorkspaceKey] ?? null)
        : null;
  resultKeyRef.current = result?.key ?? "";
  analysisRef.current = analysis;

  // 1. Bootstrap initial SSOT schema & local preferences (100% offline)
  useEffect(() => {
    desktopApi
      .getBootstrap()
      .then((b) => {
        setBootstrap(b);
        setHiddenEntries(b.hidden_entries);
        const savedSrc = String(b.ui_prefs.last_source ?? "native");
        if (
          savedSrc === "native" ||
          savedSrc === "all" ||
          b.native_sources.some((s) => s.id === savedSrc)
        ) {
          setNativeSource(savedSrc === "all" ? "native" : savedSrc);
        }
        if (typeof b.ui_prefs.last_project === "string") {
          savedLastProjectRef.current = b.ui_prefs.last_project;
        }
        if (Array.isArray(b.ui_prefs.pinned_sessions)) {
          setPinnedSessions(b.ui_prefs.pinned_sessions.map((x) => String(x)));
        }
        if (Array.isArray(b.ui_prefs.flagged_sessions)) {
          setFlaggedSessions(b.ui_prefs.flagged_sessions.map((x) => String(x)));
        }
        if (Array.isArray(b.ui_prefs.pinned_workspaces)) {
          setPinnedWorkspaces(
            b.ui_prefs.pinned_workspaces.map((x) => String(x)),
          );
        }
        if (
          b.ui_prefs.workspace_sort === "volume" ||
          b.ui_prefs.workspace_sort === "recent"
        ) {
          setWorkspaceSort(b.ui_prefs.workspace_sort);
        }
        if (typeof b.ui_prefs.live_watch === "boolean") {
          setLiveWatch(b.ui_prefs.live_watch);
        }
        if (
          typeof (b.ui_prefs as Record<string, unknown>).sidebar_collapsed ===
          "boolean"
        ) {
          setSidebarCollapsed(
            Boolean((b.ui_prefs as Record<string, unknown>).sidebar_collapsed),
          );
        }
        const prefs = b.ui_prefs as Record<string, unknown>;
        if (
          typeof prefs.ui_font_family === "string" &&
          UI_FONT_OPTIONS.some((o) => o.id === prefs.ui_font_family)
        ) {
          setUiFontId(prefs.ui_font_family);
        }
        if (
          typeof prefs.ui_font_size === "number" &&
          prefs.ui_font_size >= 11 &&
          prefs.ui_font_size <= 18
        ) {
          setUiFontSize(prefs.ui_font_size);
        }
        if (
          typeof prefs.mono_font_family === "string" &&
          MONO_FONT_OPTIONS.some((o) => o.id === prefs.mono_font_family)
        ) {
          setMonoFontId(prefs.mono_font_family);
        }
        if (
          typeof prefs.mono_font_size === "number" &&
          prefs.mono_font_size >= 10 &&
          prefs.mono_font_size <= 18
        ) {
          setMonoFontSize(prefs.mono_font_size);
        }
      })
      .catch((err) => setBootError(String(err)));
  }, []);

  // Apply typography settings live to CSS variables
  useEffect(() => {
    const uiOpt =
      UI_FONT_OPTIONS.find((o) => o.id === uiFontId) ?? UI_FONT_OPTIONS[0];
    const monoOpt =
      MONO_FONT_OPTIONS.find((o) => o.id === monoFontId) ??
      MONO_FONT_OPTIONS[0];
    const root = document.documentElement.style;
    root.setProperty("--font-sans", uiOpt.css);
    root.setProperty("--ui-font-size", `${uiFontSize}px`);
    root.setProperty("--font-mono", monoOpt.css);
    root.setProperty("--mono-font-size", `${monoFontSize}px`);
  }, [uiFontId, uiFontSize, monoFontId, monoFontSize]);

  const updateTypographyPrefs = useCallback(
    (patch: {
      uiFontId?: string;
      uiFontSize?: number;
      monoFontId?: string;
      monoFontSize?: number;
    }) => {
      const prefsPatch: Record<string, unknown> = {};
      if (patch.uiFontId !== undefined) {
        setUiFontId(patch.uiFontId);
        prefsPatch.ui_font_family = patch.uiFontId;
      }
      if (patch.uiFontSize !== undefined) {
        setUiFontSize(patch.uiFontSize);
        prefsPatch.ui_font_size = patch.uiFontSize;
      }
      if (patch.monoFontId !== undefined) {
        setMonoFontId(patch.monoFontId);
        prefsPatch.mono_font_family = patch.monoFontId;
      }
      if (patch.monoFontSize !== undefined) {
        setMonoFontSize(patch.monoFontSize);
        prefsPatch.mono_font_size = patch.monoFontSize;
      }
      desktopApi.saveUiPrefs(prefsPatch).catch(() => {});
    },
    [],
  );

  // Close floating popovers on outside click or Escape
  useEffect(() => {
    if (!filterPopoverOpen) return;
    const onDown = (e: MouseEvent) => {
      const target = e.target as Node | null;
      if (
        filterPopoverOpen &&
        filterPopoverRef.current &&
        target &&
        !filterPopoverRef.current.contains(target)
      ) {
        setFilterPopoverOpen(false);
      }
    };
    const onEsc = (e: KeyboardEvent) => {
      if (e.key === "Escape") {
        setFilterPopoverOpen(false);
      }
    };
    document.addEventListener("mousedown", onDown);
    window.addEventListener("keydown", onEsc);
    return () => {
      document.removeEventListener("mousedown", onDown);
      window.removeEventListener("keydown", onEsc);
    };
  }, [filterPopoverOpen]);

  // Draggable horizontal sidebar width splitter
  useEffect(() => {
    if (!resizingSidebar) return;
    const onMove = (e: MouseEvent) => {
      const next = Math.max(248, Math.min(420, e.clientX));
      setSidebarWidth(next);
    };
    const onUp = () => setResizingSidebar(false);
    window.addEventListener("mousemove", onMove);
    window.addEventListener("mouseup", onUp);
    return () => {
      window.removeEventListener("mousemove", onMove);
      window.removeEventListener("mouseup", onUp);
    };
  }, [resizingSidebar]);

  // 2. Load project cards whenever active source changes in Plane 1 / Plane 2
  const refreshProjects = useCallback(
    (srcOverride?: string, keepRef?: ProjectRef | null) => {
      const src = srcOverride ?? activeSource;
      const reqId = ++projectsReqSeqRef.current;
      setLoadingProjects(true);
      desktopApi
        .listProjects(src)
        .then((list) => {
          if (reqId !== projectsReqSeqRef.current) return;
          directorySigRef.current = {
            source: src,
            sig: projectDirectorySignature(list),
          };
          setDirectory({ source: src, projects: list });

          // Check pending reverse T3 jump
          const pendingT3 = pendingT3JumpRef.current;
          if (pendingT3 && src === "t3") {
            const wantCwd = normPathKey(pendingT3.cwdHint);
            const matchedT3 =
              list.find((p) => p.project_ref.key === pendingT3.t3ProjectKey) ??
              list.find((p) => wantCwd && normPathKey(p.project_ref.cwd) === wantCwd);
            if (matchedT3) {
              setSelectedRef(matchedT3.project_ref);
              return;
            }
            pendingT3JumpRef.current = null;
            notifyToast("未找到对应的编排项目", "info");
          }

          // Check pending Rollup -> Project jump
          const pendingRollup = pendingRollupProjectRef.current;
          if (pendingRollup) {
            const wantNorm = normPathKey(pendingRollup.keyOrCwd);
            const hit = list.find(
              (p) =>
                (pendingRollup.source === "all" ||
                  pendingRollup.source === "native" ||
                  p.project_ref.source === pendingRollup.source) &&
                (normPathKey(p.workspace_key) === wantNorm ||
                  normPathKey(p.project_ref.cwd) === wantNorm ||
                  normPathKey(p.project_ref.key) === wantNorm ||
                  normPathKey(p.project_ref.display_name) === wantNorm),
            );
            pendingRollupProjectRef.current = null;
            if (hit) {
              setSelectedRef(hit.project_ref);
              return;
            }
          }

          if (keepRef) {
            const keepWsNorm = normPathKey(keepRef.cwd || keepRef.display_name);
            const matched =
              list.find((p) => sameProjectRef(p.project_ref, keepRef)) ??
              (keepWsNorm
                ? list.find(
                    (p) =>
                      p.has_sessions &&
                      (normPathKey(p.workspace_key) === keepWsNorm ||
                        normPathKey(p.project_ref.cwd) === keepWsNorm),
                  )
                : undefined);
            if (matched) {
              setSelectedRef(matched.project_ref);
              return;
            }
            if (pendingJumpRef.current && sameProjectRef(pendingJumpRef.current.projectRef, keepRef)) {
              pendingJumpRef.current = null;
              notifyToast("目标项目已不在当前目录中", "info");
            }
          }

          const savedUid = savedLastProjectRef.current;
          if (savedUid) {
            const restored = list.find(
              (p) =>
                p.has_sessions &&
                (projectRefUid(p.project_ref) === savedUid ||
                  `${p.project_ref.source}:${p.project_ref.key}` === savedUid ||
                  p.project_ref.key === savedUid),
            );
            if (restored) {
              setSelectedRef(restored.project_ref);
              return;
            }
          }
          const firstNonEmpty =
            list.find((p) => p.has_sessions) ?? list[0] ?? null;
          setSelectedRef(firstNonEmpty ? firstNonEmpty.project_ref : null);
        })
        .catch((err) => {
          if (reqId === projectsReqSeqRef.current) {
            pendingJumpRef.current = null;
            pendingT3JumpRef.current = null;
            pendingRollupProjectRef.current = null;
            setAnalyzeError(String(err));
          }
        })
        .finally(() => {
          if (reqId === projectsReqSeqRef.current) {
            setLoadingProjects(false);
          }
        });
    },
    [activeSource],
  );

  useEffect(() => {
    if (!bootstrap) return;
    if (route === "native" || route === "orchestration") {
      setSidebarQuery("");
      setActiveProjectExpanded(true);
      setFlagOnly(false);
      beforeEmptyRangeRef.current = null;
      const pending = pendingJumpRef.current;
      if (
        pending &&
        ((route === "native" &&
          (activeSource === "native" || pending.source === activeSource)) ||
          (route === "orchestration" && pending.source === "t3"))
      ) {
        refreshProjects(activeSource, pending.projectRef);
      } else {
        refreshProjects(activeSource);
      }
    }
  }, [bootstrap !== null, route, activeSource, refreshProjects]);

  // 3. Run Rust parallel project/workspace analysis (supports silent flicker-free in-place refresh)
  const runAnalyzeRefs = useCallback(
    (
      refsToRun: ProjectRef[],
      opts?: { silent?: boolean; preserveSelection?: boolean },
    ) => {
      if (!refsToRun || refsToRun.length === 0) {
        analyzeReqSeqRef.current += 1;
        setAnalyzing(false);
        setAnalyzeError(null);
        analysisBusyRef.current = false;
        setResult(null);
        setSelectedSessionIdx(null);
        return;
      }
      const reqId = ++analyzeReqSeqRef.current;
      analysisBusyRef.current = true;

      if (!opts?.silent) {
        setAnalyzing(true);
      }
      setAnalyzeError(null);

      const req =
        refsToRun.length > 1
          ? desktopApi.analyzeWorkspace(
              refsToRun,
              since || undefined,
              until || undefined,
            )
          : desktopApi.analyzeProject(
              refsToRun[0],
              since || undefined,
              until || undefined,
            );

      req
        .then((res) => {
          if (reqId !== analyzeReqSeqRef.current) return;
          const prevIdx = selectedSessionIdxRef.current;
          const prevMeta = prevIdx === null
            ? null
            : analysisRef.current?.sessions[prevIdx]?.report.meta;
          setResult({ key: activeWorkspaceKey, data: res });
          if (activeWorkspaceKey) {
            setWorkspaceAnalyses((prev) => ({
              ...prev,
              [activeWorkspaceKey]: res,
            }));
          }
          if (opts?.silent) {
            setLastLiveSyncTime(new Date().toLocaleTimeString("zh-CN", { hour12: false }));
            setLiveSyncedPulse(true);
          }

          // Forward jump: T3 -> Native session OR Global Spotlight -> Session / Exact File Turn
          const pending = pendingJumpRef.current;
          if (
            pending &&
            (pending.source === res.source ||
              (res.active_sources ?? []).includes(pending.source))
          ) {
            const hitIdx = res.sessions.findIndex((s) =>
              matchesSession(s.report.meta, pending.source, pending.sessionId, pending.sessionPath),
            );
            pendingJumpRef.current = null;
            if (hitIdx >= 0) {
              setSidebarQuery("");
              setActiveProjectExpanded(true);
              setFlagOnly(false);
              setSelectedSessionIdx(hitIdx);
              const destTab = pending.targetTab ?? "transcript";
              if (
                destTab === "transcript" &&
                pending.turnZeroBased !== undefined
              ) {
                setTranscriptJump({
                  session: sessionMarkKey(res.sessions[hitIdx].report.meta),
                  turnZero: Math.max(0, pending.turnZeroBased),
                  filePath: pending.filePath,
                });
              }
              setStageTab(destTab);
              return;
            }
            notifyToast("未找到目标会话，可能已被隐藏或清理", "info");
          }

          // Reverse jump: Native (`t3_origin`) -> T3 workflow DAG
          const pendingT3 = pendingT3JumpRef.current;
          if (pendingT3 && res.source === "t3") {
            const hitIdx = res.sessions.findIndex((s) => {
              if (
                pendingT3.t3ThreadId &&
                s.report.meta.session_id === pendingT3.t3ThreadId
              ) {
                return true;
              }
              if (pendingT3.unitId) {
                return Boolean(
                  s.report.orchestration?.units.some(
                    (u) => u.unit_id === pendingT3.unitId,
                  ),
                );
              }
              return false;
            });
            pendingT3JumpRef.current = null;
            setSidebarQuery("");
            setActiveProjectExpanded(true);
            setFlagOnly(false);
            if (hitIdx < 0) notifyToast("未找到对应的编排工作流", "info");
            setSelectedSessionIdx(hitIdx >= 0 ? hitIdx : null);
            setStageTab("orchestration_dag");
            return;
          }

          if (opts?.preserveSelection) {
            if (prevMeta) {
              const matchedIdx = res.sessions.findIndex((s) =>
                matchesSession(s.report.meta, prevMeta.source, prevMeta.session_id, prevMeta.path),
              );
              setSelectedSessionIdx(matchedIdx >= 0 ? matchedIdx : null);
            }
            return;
          }

          setSelectedSessionIdx(null);
          setInspectedTarget(null);
          const curTab = stageTabRef.current;
          if (res.plane === "orchestration_flow" && curTab === "overview") {
            setStageTab("orchestration_dag");
          } else if (
            res.plane === "native_harness" &&
            curTab === "orchestration_dag"
          ) {
            setStageTab("overview");
          }
        })
        .catch((err) => {
          if (reqId !== analyzeReqSeqRef.current) return;
          const msg = String(err);
          if (!msg.includes("cancelled")) {
            setAnalyzeError(msg);
          }
        })
        .finally(() => {
          if (reqId === analyzeReqSeqRef.current) {
            analysisBusyRef.current = false;
            setAnalyzing(false);
          }
        });
    },
    [since, until, activeWorkspaceKey],
  );

  useEffect(() => {
    if (!showExplorer) {
      analyzeReqSeqRef.current += 1;
      analysisBusyRef.current = false;
      setAnalyzing(false);
      return;
    }
    if (directory?.source !== activeSource || !activeWorkspace) {
      runAnalyzeRefs([]);
      return;
    }
    const isSameWorkspaceRefresh =
      resultKeyRef.current === activeWorkspaceKey &&
      resultKeyRef.current !== "";
    const pendingPick =
      pendingSelectSessionRef.current?.wsKey === activeWorkspaceKey
        ? pendingSelectSessionRef.current
        : null;
    if (pendingPick) {
      pendingSelectSessionRef.current = null;
    }

    const cached = workspaceAnalysesRef.current[activeWorkspaceKey];
    if (
      cached &&
      !isSameWorkspaceRefresh &&
      !pendingJumpRef.current &&
      !pendingT3JumpRef.current
    ) {
      analyzeReqSeqRef.current += 1;
      analysisBusyRef.current = false;
      setAnalyzing(false);
      setAnalyzeError(null);
      setDrillDownFilter(null);
      setInspectedTarget(null);
      setTranscriptJump(null);
      setResult({ key: activeWorkspaceKey, data: cached });
      setSelectedSessionIdx(pendingPick ? pendingPick.origIdx : null);
      if (pendingPick?.openTranscript) {
        setStageTab("transcript");
      } else if (
        cached.plane === "orchestration_flow" &&
        stageTabRef.current === "overview"
      ) {
        setStageTab("orchestration_dag");
      } else if (
        cached.plane === "native_harness" &&
        stageTabRef.current === "orchestration_dag"
      ) {
        setStageTab("overview");
      }
      desktopApi
        .activateCachedWorkspace(
          activeWorkspace.memberRefs,
          since || undefined,
          until || undefined,
        )
        .then((ok) => {
          if (!ok) {
            runAnalyzeRefs(activeWorkspace.memberRefs, {
              silent: true,
              preserveSelection: true,
            });
          }
        })
        .catch(() => {});
      return;
    }

    if (!isSameWorkspaceRefresh) {
      setDrillDownFilter(null);
      setInspectedTarget(null);
      setSelectedSessionIdx(pendingPick ? pendingPick.origIdx : null);
      setTranscriptJump(null);
    }
    runAnalyzeRefs(activeWorkspace.memberRefs, {
      silent: Boolean(cached),
      preserveSelection: isSameWorkspaceRefresh || Boolean(pendingPick),
    });
  }, [activeWorkspaceKey, activeSource, directory, showExplorer, runAnalyzeRefs, since, until]);

  // Silent directory sync: updates project activity/counts without resetting open session or flashing loading state
  const refreshDirectorySilent = useCallback(
    async (srcOverride?: string): Promise<boolean> => {
      const src = srcOverride ?? activeSource;
      if (dirSyncBusyRef.current) return false;
      dirSyncBusyRef.current = true;
      const reqId = projectsReqSeqRef.current;
      try {
        const list = await desktopApi.listProjects(src);
        if (reqId !== projectsReqSeqRef.current) return false;
        const nextSig = projectDirectorySignature(list);
        const prevSig = directorySigRef.current;
        if (prevSig?.source === src && prevSig.sig === nextSig) {
          return false;
        }
        directorySigRef.current = { source: src, sig: nextSig };
        setDirectory({ source: src, projects: list });
        return true;
      } catch {
        return false;
      } finally {
        dirSyncBusyRef.current = false;
      }
    },
    [activeSource],
  );

  // Local calendar day rollover detector (exact midnight timer + wake/focus + live-watch safety net)
  const syncCalendarDay = useCallback((): boolean => {
    const today = formatLocalIsoDate(new Date());
    if (today === calendarDayRef.current) return false;
    calendarDayRef.current = today;
    setCalendarDay(today);
    liveFingerprintRef.current = null;
    if (showExplorer) {
      void refreshDirectorySilent(activeSource);
    }
    return true;
  }, [showExplorer, activeSource, refreshDirectorySilent]);

  useEffect(() => {
    let timerId = 0;
    const armMidnightTimer = () => {
      const delay = msUntilNextLocalMidnight(new Date());
      timerId = window.setTimeout(() => {
        syncCalendarDay();
        armMidnightTimer();
      }, delay);
    };
    armMidnightTimer();
    const onResume = () => {
      if (!document.hidden) {
        syncCalendarDay();
      }
    };
    window.addEventListener("focus", onResume);
    document.addEventListener("visibilitychange", onResume);
    return () => {
      window.clearTimeout(timerId);
      window.removeEventListener("focus", onResume);
      document.removeEventListener("visibilitychange", onResume);
    };
  }, [syncCalendarDay]);

  // 4. Real-Time Local File Watcher ("Live Copilot Pulse" — zero-read stat() FNV-1a delta polling + cross-day directory sync)
  useEffect(() => {
    liveFingerprintRef.current = null;
    setLastLiveSyncTime(null);
    setLiveSyncedPulse(false);
  }, [activeWorkspaceKey, liveWatch]);

  useEffect(() => {
    if (!liveSyncedPulse) return;
    const timer = window.setTimeout(() => setLiveSyncedPulse(false), 1800);
    return () => window.clearTimeout(timer);
  }, [liveSyncedPulse, lastLiveSyncTime]);

  useEffect(() => {
    if (!liveWatch || !showExplorer) return;
    let disposed = false;
    let tickCount = 0;
    const watchedRefs = activeWorkspace?.memberRefs ?? [];
    const checkDelta = async () => {
      if (document.hidden || livePollingBusyRef.current || analysisBusyRef.current) return;
      if (syncCalendarDay()) return;
      livePollingBusyRef.current = true;
      tickCount += 1;
      try {
        let workspaceChanged = false;
        if (watchedRefs.length > 0 && activeWorkspaceKey) {
          const tick = await desktopApi.pollLiveTelemetry(watchedRefs);
          if (disposed || analysisBusyRef.current) return;
          const prev = liveFingerprintRef.current;
          liveFingerprintRef.current = { key: activeWorkspaceKey, fp: tick.fingerprint };
          if (prev?.key === activeWorkspaceKey && prev.fp !== tick.fingerprint) {
            workspaceChanged = true;
            runAnalyzeRefs(watchedRefs, { silent: true, preserveSelection: true });
          }
        }
        // Keep sidebar projects/activity fresh across projects & after midnight (every 5s when empty, 10s otherwise, or right after a change)
        const dirInterval = watchedRefs.length === 0 ? 2 : 4;
        if (workspaceChanged || tickCount % dirInterval === 0) {
          const dirChanged = await refreshDirectorySilent(activeSource);
          if (!disposed && dirChanged) {
            for (const ws of filteredWorkspacesRef.current) {
              if (
                expandedWorkspacesRef.current[ws.id] &&
                ws.id !== activeWorkspace?.id
              ) {
                preloadWorkspace(ws, { force: true });
              }
            }
            if (!workspaceChanged) {
              setLastLiveSyncTime(
                new Date().toLocaleTimeString("zh-CN", { hour12: false }),
              );
              setLiveSyncedPulse(true);
            }
          }
        }
      } catch {
        // A transient file lock should not interrupt navigation.
      } finally {
        livePollingBusyRef.current = false;
      }
    };
    void checkDelta();
    const timer = window.setInterval(checkDelta, 2500);
    return () => {
      disposed = true;
      window.clearInterval(timer);
    };
  }, [
    liveWatch,
    showExplorer,
    activeSource,
    activeWorkspace,
    activeWorkspaceKey,
    runAnalyzeRefs,
    syncCalendarDay,
    refreshDirectorySilent,
  ]);

  const handleJumpToNative = useCallback(
    (target: NativeSessionTargetDto) => {
      if (!target.found || !target.project_ref) return;
      if (since) applyQuickRange("all");
      setSidebarQuery("");
      setActiveProjectExpanded(true);
      pendingJumpRef.current = {
        source: target.source,
        projectRef: target.project_ref,
        sessionId: target.session_id,
        sessionPath: target.session_path ?? undefined,
      };
      const canKeepAll = nativeSource === "native";
      const nextSrc = canKeepAll ? "native" : target.source;
      const sameRouteAndSource = route === "native" && nativeSource === nextSrc;
      setNativeSource(nextSrc);
      setRoute("native");
      if (sameRouteAndSource) {
        refreshProjects(nextSrc, target.project_ref);
      }
    },
    [nativeSource, route, refreshProjects, since, applyQuickRange],
  );

  const handleJumpToT3Origin = useCallback(
    (origin: T3OriginLinkLike) => {
      if (since) applyQuickRange("all");
      setSidebarQuery("");
      setActiveProjectExpanded(true);
      pendingT3JumpRef.current = {
        t3ProjectKey: origin.t3_project_key || "",
        t3ThreadId: origin.t3_thread_id || "",
        unitId: origin.unit_id || "",
        cwdHint: analysis?.code_dir || selectedRef?.cwd || null,
      };
      setStageTab("orchestration_dag");
      if (route === "orchestration") {
        refreshProjects("t3");
      } else {
        setRoute("orchestration");
      }
    },
    [analysis?.code_dir, selectedRef?.cwd, route, refreshProjects, since, applyQuickRange],
  );

  const handleOpenProjectFromRollup = useCallback(
    (source: string, keyOrCwd: string) => {
      setSidebarQuery("");
      setActiveProjectExpanded(true);
      setFlagOnly(false);
      const cleanSrc = (source || "native").toLowerCase();
      pendingRollupProjectRef.current = { source: cleanSrc, keyOrCwd };
      if (cleanSrc === "t3") {
        setStageTab("orchestration_dag");
        setRoute("orchestration");
      } else {
        setNativeSource("native");
        setStageTab("overview");
        setRoute("native");
      }
    },
    [],
  );

  const jumpToTranscriptTurn = useCallback(
    (
      env: ReportEnvelopeDto,
      turnOrApiIdx: number,
      isZeroBasedUserTurn = false,
      filePath?: string,
    ) => {
      const maxUserZero =
        env.report.usage.user_msgs > 0
          ? env.report.usage.user_msgs - 1
          : Number.MAX_SAFE_INTEGER;
      const targetUserTurn = isZeroBasedUserTurn
        ? Math.max(0, Math.min(maxUserZero, turnOrApiIdx))
        : apiTurnToUserTurnZero(env.report.usage, turnOrApiIdx);
      setTranscriptJump({
        session: sessionMarkKey(env.report.meta),
        turnZero: targetUserTurn,
        filePath,
      });
      setStageTab("transcript");
    },
    [],
  );

  const handleGlobalSearch = useCallback(
    (q: string) => desktopApi.globalSearch(q, 18),
    [],
  );

  const handlePickGlobalWorkspace = useCallback(
    (ws: GlobalWorkspaceHitDto) => {
      setSidebarQuery("");
      setActiveProjectExpanded(true);
      setFlagOnly(false);
      const lower = parseLocalDateBoundaryMs(since, false);
      if (lower !== null && (ws.latest_activity_ms ?? 0) < lower) applyQuickRange("all");
      const targetRoute: ActivityRoute =
        ws.plane === "orchestration_flow" ? "orchestration" : "native";
      const uid = projectRefUid(ws.primary_ref);
      savedLastProjectRef.current = uid;
      desktopApi.saveUiPrefs({ last_project: uid }).catch(() => {});
      setSelectedSessionIdx(null);
      setStageTab(
        targetRoute === "orchestration" ? "orchestration_dag" : "overview",
      );
      if (targetRoute === "orchestration") {
        setSelectedRef(ws.primary_ref);
        if (route === "orchestration") {
          refreshProjects("t3", ws.primary_ref);
        } else {
          setRoute("orchestration");
        }
        return;
      }
      const nextSrc =
        nativeSource === "native" || ws.sources.includes(nativeSource)
          ? nativeSource
          : "native";
      const sameRouteAndSrc = route === "native" && nativeSource === nextSrc;
      if (nextSrc !== nativeSource) {
        setNativeSource(nextSrc);
        desktopApi.saveUiPrefs({ last_source: nextSrc }).catch(() => {});
      }
      setSelectedRef(ws.primary_ref);
      if (route !== "native") {
        setRoute("native");
      } else if (sameRouteAndSrc) {
        refreshProjects(nextSrc, ws.primary_ref);
      }
    },
    [route, nativeSource, refreshProjects, since, applyQuickRange],
  );

  const handlePickGlobalSession = useCallback(
    (sess: GlobalSessionHitDto) => {
      const startMs = parseLocalDateBoundaryMs(since, false);
      const needClearDate =
        startMs !== null && (!sess.ended_at || sess.ended_at < startMs);
      if (needClearDate) {
        applyQuickRange("all");
      }
      setSidebarQuery("");
      setActiveProjectExpanded(true);
      setFlagOnly(false);
      const targetRoute: ActivityRoute =
        sess.plane === "orchestration_flow" ? "orchestration" : "native";
      const destTab: StageTab =
        targetRoute === "orchestration" ? "orchestration_dag" : "overview";

      if (!needClearDate && analysis) {
        const existingIdx = analysis.sessions.findIndex(
          (s) =>
            matchesSession(s.report.meta, sess.source, sess.session_id, sess.path),
        );
        if (existingIdx >= 0) {
          if (route !== targetRoute) setRoute(targetRoute);
          setSelectedSessionIdx(existingIdx);
          setStageTab(destTab);
          return;
        }
      }

      const uid = projectRefUid(sess.project_ref);
      savedLastProjectRef.current = uid;
      desktopApi.saveUiPrefs({ last_project: uid }).catch(() => {});
      pendingJumpRef.current = {
        source: sess.source,
        projectRef: sess.project_ref,
        sessionId: sess.session_id || "",
        sessionPath: sess.path,
        targetTab: destTab,
      };
      setSelectedRef(sess.project_ref);
      if (targetRoute === "orchestration") {
        if (route === "orchestration") {
          refreshProjects("t3", sess.project_ref);
        } else {
          setRoute("orchestration");
        }
        return;
      }
      const nextSrc =
        nativeSource === "native" || nativeSource === sess.source
          ? nativeSource
          : "native";
      const sameRouteAndSrc = route === "native" && nativeSource === nextSrc;
      if (nextSrc !== nativeSource) {
        setNativeSource(nextSrc);
        desktopApi.saveUiPrefs({ last_source: nextSrc }).catch(() => {});
      }
      if (route !== "native") {
        setRoute("native");
      } else if (sameRouteAndSrc) {
        refreshProjects(nextSrc, sess.project_ref);
      }
    },
    [since, applyQuickRange, analysis, route, nativeSource, refreshProjects],
  );

  const handleOpenGlobalSessionTranscript = useCallback(
    (sess: GlobalSessionHitDto) => {
      const needClearDate = Boolean(since);
      if (needClearDate) {
        applyQuickRange("all");
      }
      setSidebarQuery("");
      setActiveProjectExpanded(true);
      setFlagOnly(false);
      const targetRoute: ActivityRoute =
        sess.plane === "orchestration_flow" ? "orchestration" : "native";
      if (!needClearDate && analysis) {
        const existingIdx = analysis.sessions.findIndex(
          (s) =>
            matchesSession(s.report.meta, sess.source, sess.session_id, sess.path),
        );
        if (existingIdx >= 0) {
          if (route !== targetRoute) setRoute(targetRoute);
          setSelectedSessionIdx(existingIdx);
          setStageTab("transcript");
          return;
        }
      }
      const uid = projectRefUid(sess.project_ref);
      savedLastProjectRef.current = uid;
      desktopApi.saveUiPrefs({ last_project: uid }).catch(() => {});
      pendingJumpRef.current = {
        source: sess.source,
        projectRef: sess.project_ref,
        sessionId: sess.session_id || "",
        sessionPath: sess.path,
        targetTab: "transcript",
      };
      setSelectedRef(sess.project_ref);
      if (targetRoute === "orchestration") {
        if (route === "orchestration") {
          refreshProjects("t3", sess.project_ref);
        } else {
          setRoute("orchestration");
        }
        return;
      }
      const nextSrc =
        nativeSource === "native" || nativeSource === sess.source
          ? nativeSource
          : "native";
      const sameRouteAndSrc = route === "native" && nativeSource === nextSrc;
      if (nextSrc !== nativeSource) {
        setNativeSource(nextSrc);
        desktopApi.saveUiPrefs({ last_source: nextSrc }).catch(() => {});
      }
      if (route !== "native") {
        setRoute("native");
      } else if (sameRouteAndSrc) {
        refreshProjects(nextSrc, sess.project_ref);
      }
    },
    [since, applyQuickRange, analysis, route, nativeSource, refreshProjects],
  );

  const handleSpotlightPreview = useCallback(
    (req: {
      source: string;
      path: string;
      sessionId?: string | null;
      turnIndex?: number | null;
      filePath?: string | null;
    }) => desktopApi.spotlightPreview(req),
    [],
  );

  const handleJumpFromArtifact = useCallback(
    (source: string, projectHint: string, sessionId: string) => {
      if (sessionId) {
        desktopApi
          .globalSearch(sessionId, 12)
          .then((res) => {
            const hit =
              res.sessions.find(
                (s) => s.source === source && s.session_id === sessionId,
              ) ?? res.sessions.find((s) => s.session_id === sessionId);
            if (hit) {
              handlePickGlobalSession(hit);
              notifyToast("已跳转至对应会话工作区", "info");
              return;
            }
            if (projectHint) {
              handleOpenProjectFromRollup(source, projectHint);
              notifyToast(`已打开所属项目 ${projectHint}`, "info");
            }
          })
          .catch(() => {
            if (projectHint) {
              handleOpenProjectFromRollup(source, projectHint);
            }
          });
        return;
      }
      if (projectHint) {
        handleOpenProjectFromRollup(source, projectHint);
        notifyToast(`已打开所属项目 ${projectHint}`, "info");
      }
    },
    [handlePickGlobalSession, handleOpenProjectFromRollup],
  );

  const handlePickGlobalFile = useCallback(
    (file: GlobalFileHitDto) => {
      if (since) {
        applyQuickRange("all");
      }
      setSidebarQuery("");
      setActiveProjectExpanded(true);
      setFlagOnly(false);
      const targetRoute: ActivityRoute =
        file.plane === "orchestration_flow" ? "orchestration" : "native";
      const zeroBasedTurn = Math.max(0, (file.turn_index || 1) - 1);

      if (!since && analysis) {
        const existingIdx = analysis.sessions.findIndex(
          (s) =>
            matchesSession(s.report.meta, file.source, file.session_id, file.session_path),
        );
        if (existingIdx >= 0) {
          const hitEnv = analysis.sessions[existingIdx];
          const maxUserZero =
            hitEnv.report.usage.user_msgs > 0
              ? hitEnv.report.usage.user_msgs - 1
              : Number.MAX_SAFE_INTEGER;
          const clampedTurn = Math.max(0, Math.min(maxUserZero, zeroBasedTurn));
          if (route !== targetRoute) setRoute(targetRoute);
          setSelectedSessionIdx(existingIdx);
          jumpToTranscriptTurn(hitEnv, clampedTurn, true, file.file_path);
          return;
        }
      }

      const uid = projectRefUid(file.project_ref);
      savedLastProjectRef.current = uid;
      desktopApi.saveUiPrefs({ last_project: uid }).catch(() => {});
      pendingJumpRef.current = {
        source: file.source,
        projectRef: file.project_ref,
        sessionId: file.session_id || "",
        sessionPath: file.session_path,
        targetTab: "transcript",
        turnZeroBased: zeroBasedTurn,
        filePath: file.file_path,
      };
      setSelectedRef(file.project_ref);
      if (targetRoute === "orchestration") {
        if (route === "orchestration") {
          refreshProjects("t3", file.project_ref);
        } else {
          setRoute("orchestration");
        }
        return;
      }
      const nextSrc =
        nativeSource === "native" || nativeSource === file.source
          ? nativeSource
          : "native";
      const sameRouteAndSrc = route === "native" && nativeSource === nextSrc;
      if (nextSrc !== nativeSource) {
        setNativeSource(nextSrc);
        desktopApi.saveUiPrefs({ last_source: nextSrc }).catch(() => {});
      }
      if (route !== "native") {
        setRoute("native");
      } else if (sameRouteAndSrc) {
        refreshProjects(nextSrc, file.project_ref);
      }
    },
    [
      since,
      applyQuickRange,
      analysis,
      route,
      nativeSource,
      jumpToTranscriptTurn,
      refreshProjects,
    ],
  );

  const pinnedSet = useMemo(() => new Set(pinnedSessions), [pinnedSessions]);
  const flaggedSet = useMemo(() => new Set(flaggedSessions), [flaggedSessions]);

  const isSessionPinned = useCallback(
    (meta: SessionMeta): boolean => {
      const k = sessionMarkKey(meta);
      return (
        pinnedSet.has(k) ||
        Boolean(meta.session_id && pinnedSet.has(meta.session_id))
      );
    },
    [pinnedSet],
  );

  const isSessionFlagged = useCallback(
    (meta: SessionMeta): boolean => {
      const k = sessionMarkKey(meta);
      return (
        flaggedSet.has(k) ||
        Boolean(meta.session_id && flaggedSet.has(meta.session_id))
      );
    },
    [flaggedSet],
  );

  const togglePinSession = (meta: SessionMeta, e: React.MouseEvent) => {
    e.stopPropagation();
    const k = sessionMarkKey(meta);
    const sid = meta.session_id;
    const currently = isSessionPinned(meta);
    const next = currently
      ? pinnedSessions.filter((x) => x !== k && x !== sid)
      : [...pinnedSessions, k];
    setPinnedSessions(next);
    desktopApi.saveUiPrefs({ pinned_sessions: next }).catch(() => {});
  };

  const toggleFlagSession = (meta: SessionMeta, e: React.MouseEvent) => {
    e.stopPropagation();
    const k = sessionMarkKey(meta);
    const sid = meta.session_id;
    const currently = isSessionFlagged(meta);
    const next = currently
      ? flaggedSessions.filter((x) => x !== k && x !== sid)
      : [...flaggedSessions, k];
    setFlaggedSessions(next);
    desktopApi.saveUiPrefs({ flagged_sessions: next }).catch(() => {});
  };

  const timeWindowSinceMs = useMemo(
    () => parseLocalDateBoundaryMs(since, false),
    [since],
  );

  const timeMatchedWorkspaces = useMemo(() => {
    if (timeWindowSinceMs === null) return allWorkspaces;
    return allWorkspaces.filter(
      (ws) =>
        ws.latestActivityMs !== null &&
        ws.latestActivityMs >= timeWindowSinceMs,
    );
  }, [allWorkspaces, timeWindowSinceMs]);

  const nonEmptyCount = useMemo(
    () => timeMatchedWorkspaces.filter((ws) => ws.hasSessions).length,
    [timeMatchedWorkspaces],
  );

  const filterSessionsForAnalysis = useCallback(
    (wsAnalysis: AnalyzedProjectDto | null) => {
      if (!wsAnalysis) return [];
      const q = sidebarQuery.trim().toLowerCase();
      const items = wsAnalysis.sessions
        .map((env, origIdx) => ({
          env,
          origIdx,
          pinned: isSessionPinned(env.report.meta),
          flagged: isSessionFlagged(env.report.meta),
        }))
        .filter((item) => {
          if (flagOnly && !item.flagged) return false;
          if (!q) return true;
          const m = item.env.report.meta;
          const u = item.env.report.usage;
          if ((m.title ?? "").toLowerCase().includes(q)) return true;
          if ((m.session_id ?? "").toLowerCase().includes(q)) return true;
          if (String(m.source ?? "").toLowerCase().includes(q)) return true;
          if (u.models.some((mod) => mod.toLowerCase().includes(q))) return true;
          const orchUnits = item.env.report.orchestration?.units ?? [];
          if (
            orchUnits.some(
              (ou) =>
                (ou.title ?? "").toLowerCase().includes(q) ||
                (ou.model ?? "").toLowerCase().includes(q) ||
                (ou.provider_key ?? "").toLowerCase().includes(q) ||
                (ou.provider_instance_id ?? "").toLowerCase().includes(q),
            )
          ) {
            return true;
          }
          return false;
        });
      return items.sort((a, b) => Number(b.pinned) - Number(a.pinned));
    },
    [sidebarQuery, flagOnly, isSessionPinned, isSessionFlagged],
  );

  const visibleSessions = useMemo(
    () => filterSessionsForAnalysis(analysis),
    [analysis, filterSessionsForAnalysis],
  );

  const filteredWorkspaces = useMemo(() => {
    const q = sidebarQuery.trim().toLowerCase();
    return timeMatchedWorkspaces.filter((ws) => {
      if (hideEmptyProjects && !ws.hasSessions) return false;
      if (!q) return true;
      const wsData = workspaceAnalyses[workspaceKeyFor(ws)] ?? null;
      if (wsData && filterSessionsForAnalysis(wsData).length > 0) {
        return true;
      }
      if (activeWorkspace?.id === ws.id && visibleSessions.length > 0) {
        return true;
      }
      if (ws.baseName.toLowerCase().includes(q)) return true;
      if ((ws.parentHint ?? "").toLowerCase().includes(q)) return true;
      return ws.memberEntries.some(
        (p) =>
          p.project_ref.display_name.toLowerCase().includes(q) ||
          p.project_ref.key.toLowerCase().includes(q) ||
          p.source_label.toLowerCase().includes(q) ||
          (p.project_ref.cwd ?? "").toLowerCase().includes(q) ||
          (p.project_ref.config_root ?? "").toLowerCase().includes(q),
      );
    });
  }, [
    timeMatchedWorkspaces,
    hideEmptyProjects,
    sidebarQuery,
    workspaceAnalyses,
    workspaceKeyFor,
    filterSessionsForAnalysis,
    activeWorkspace?.id,
    visibleSessions.length,
  ]);

  filteredWorkspacesRef.current = filteredWorkspaces;

  // Auto-expand all projects under default "today" window (and always ensure active project is expanded unless user collapsed it),
  // and preload expanded workspaces in the background so switching projects is instantaneous with zero re-parse.
  useEffect(() => {
    if (!showExplorer || loadingProjects) return;
    const autoExpandAll =
      quickRange === "today" && filteredWorkspaces.length <= 12;
    const toExpand: SidebarWorkspaceItem[] = [];
    for (const ws of filteredWorkspaces) {
      if (manuallyToggledWsRef.current.has(ws.id)) continue;
      if (autoExpandAll || activeWorkspace?.id === ws.id) {
        toExpand.push(ws);
      }
    }
    if (toExpand.length > 0) {
      setExpandedWorkspaces((prev) => {
        let changed = false;
        const next = { ...prev };
        for (const ws of toExpand) {
          if (!next[ws.id]) {
            next[ws.id] = true;
            changed = true;
          }
        }
        return changed ? next : prev;
      });
    }
  }, [
    showExplorer,
    loadingProjects,
    quickRange,
    filteredWorkspaces,
    activeWorkspace?.id,
  ]);

  useEffect(() => {
    if (!showExplorer || loadingProjects) return;
    const targets = filteredWorkspaces.filter((ws) => {
      if (!expandedWorkspaces[ws.id]) return false;
      if (activeWorkspace?.id === ws.id && !workspaceAnalysesRef.current[workspaceKeyFor(ws)]) {
        // Active workspace is already loaded by foreground `runAnalyzeRefs`.
        return false;
      }
      const wsKey = workspaceKeyFor(ws);
      return (
        !workspaceAnalysesRef.current[wsKey] &&
        !inFlightPeeksRef.current.has(wsKey)
      );
    });
    if (targets.length === 0) return;

    let cancelled = false;
    let cursor = 0;
    const concurrency = Math.min(3, targets.length);
    const worker = async () => {
      while (!cancelled && cursor < targets.length) {
        const ws = targets[cursor++];
        if (!ws) break;
        const wsKey = workspaceKeyFor(ws);
        if (
          workspaceAnalysesRef.current[wsKey] ||
          inFlightPeeksRef.current.has(wsKey)
        ) {
          continue;
        }
        inFlightPeeksRef.current.add(wsKey);
        setLoadingWorkspaceKeys((prev) =>
          prev[wsKey] ? prev : { ...prev, [wsKey]: true },
        );
        try {
          const res = await desktopApi.peekWorkspace(
            ws.memberRefs,
            since || undefined,
            until || undefined,
          );
          setWorkspaceAnalyses((prev) => ({ ...prev, [wsKey]: res }));
        } catch {
          // Ignore background preload errors.
        } finally {
          inFlightPeeksRef.current.delete(wsKey);
          setLoadingWorkspaceKeys((prev) => {
            if (!prev[wsKey]) return prev;
            const next = { ...prev };
            delete next[wsKey];
            return next;
          });
        }
      }
    };
    for (let i = 0; i < concurrency; i++) {
      void worker();
    }
    return () => {
      cancelled = true;
    };
  }, [
    showExplorer,
    loadingProjects,
    filteredWorkspaces,
    expandedWorkspaces,
    activeWorkspace?.id,
    workspaceKeyFor,
    since,
    until,
  ]);

  const workspaceDisambigHints = useMemo(
    () =>
      buildWorkspaceDisambigHints(
        filteredWorkspaces.map((w) => ({
          id: w.id,
          baseName: w.baseName,
          parentHint: w.parentHint,
          cwd: w.primaryRef.cwd,
          displayName: w.primaryRef.display_name,
          key: w.primaryRef.key,
          sourceLabels: w.distinctIcons.map((ic) => ic.label),
        })),
      ),
    [filteredWorkspaces],
  );

  // Keep selected project aligned with the active time window when filtering projects by time
  useEffect(() => {
    if (!showExplorer || loadingProjects) return;
    if (
      pendingJumpRef.current ||
      pendingT3JumpRef.current ||
      pendingRollupProjectRef.current
    ) {
      return;
    }
    const candidates = hideEmptyProjects
      ? timeMatchedWorkspaces.filter((ws) => ws.hasSessions)
      : timeMatchedWorkspaces;
    if (candidates.length === 0) {
      if (timeWindowSinceMs !== null && selectedRef !== null) {
        beforeEmptyRangeRef.current = selectedRef;
        setSelectedRef(null);
      }
      return;
    }
    const stillVisible =
      activeWorkspace !== null &&
      candidates.some((ws) => ws.id === activeWorkspace.id);
    if (!stillVisible) {
      const previous = beforeEmptyRangeRef.current;
      const restored = previous && candidates.find((ws) =>
        ws.memberRefs.some((ref) => sameProjectRef(ref, previous)),
      );
      beforeEmptyRangeRef.current = null;
      setSelectedRef(restored?.primaryRef ?? candidates[0].primaryRef);
    }
  }, [
    showExplorer,
    loadingProjects,
    timeWindowSinceMs,
    hideEmptyProjects,
    timeMatchedWorkspaces,
    activeWorkspace,
    selectedRef,
  ]);

  const shouldVirtualizeSessions = visibleSessions.length > 36;
  const previousSelectionRef = useRef<string | null>(null);
  const sessionVirtualizer = useVirtualizer({
    count: shouldVirtualizeSessions ? visibleSessions.length : 0,
    getScrollElement: () => sessionScrollRef.current,
    estimateSize: () => 56,
    overscan: 8,
  });

  useEffect(() => {
    const previous = previousSelectionRef.current;
    const selected = selectedSessionIdx === null ? null : analysis?.sessions[selectedSessionIdx];
    previousSelectionRef.current = selected ? sessionMarkKey(selected.report.meta) : null;
    if (!selected) return;
    const vIdx = visibleSessions.findIndex(
      (x) => x.origIdx === selectedSessionIdx,
    );
    if (vIdx < 0) {
      if (previous === previousSelectionRef.current) {
        // The user narrowed the list and excluded the current session.
        setSelectedSessionIdx(null);
        setInspectedTarget(null);
      } else {
        // A chart or search explicitly selected a session outside the filter.
        setSidebarQuery("");
        setActiveProjectExpanded(true);
        setFlagOnly(false);
      }
    } else if (shouldVirtualizeSessions) {
      sessionVirtualizer.scrollToIndex(vIdx, { align: "auto" });
    } else {
      sessionScrollRef.current?.querySelector(".session-card.active")
        ?.scrollIntoView({ block: "nearest" });
    }
  }, [
    analysis,
    selectedSessionIdx,
    shouldVirtualizeSessions,
    visibleSessions,
    sessionVirtualizer,
  ]);

  // Chronologically sorted sessions for Project-Level Timeline Evolution (`origIdx` preserved!)
  const chronoSessions = useMemo(() => {
    if (!analysis) return [];
    const mapped = analysis.sessions.map((env, origIdx) => {
      const u = env.report.usage;
      const ts = u.started_at ?? u.ended_at ?? 0;
      const totTok =
        u.input_tokens +
        u.cache_creation_input_tokens +
        u.cache_read_input_tokens +
        u.output_tokens;
      const hasAnomaly =
        (env.economics?.anomaly_flags?.length ?? 0) > 0 ||
        (env.report.tool_error_rate ?? 0) > 0.15 ||
        (env.report.churn_ratio ?? 0) > 0.35;
      const title =
        env.report.meta.title ||
        env.report.meta.session_id?.slice(0, 12) ||
        `会话 #${origIdx + 1}`;
      return {
        env,
        origIdx,
        ts,
        totTok,
        hasAnomaly,
        title,
      };
    });
    return mapped.sort((a, b) =>
      a.ts === b.ts ? a.origIdx - b.origIdx : a.ts - b.ts,
    );
  }, [analysis]);

  const meteredChronoSessions = useMemo(
    () => chronoSessions.filter((c) => c.env.raw_values.cost != null && c.env.metering_badge.kind !== "unmetered"),
    [chronoSessions],
  );

  const validTcerChronoSessions = useMemo(
    () =>
      meteredChronoSessions.filter((c) =>
        c.env.raw_values.tcer != null && Number.isFinite(c.env.raw_values.tcer)
      ),
    [meteredChronoSessions],
  );

  // Global keyboard ergonomics: Ctrl+K Command Palette, Ctrl+B Sidebar Toggle, Ctrl+F Context Search, ? Shortcuts Modal, F5/Ctrl+R Refresh, Alt+Up/Down Session Stepping
  useEffect(() => {
    const onKey = (e: KeyboardEvent) => {
      if ((e.ctrlKey || e.metaKey) && e.key.toLowerCase() === "k") {
        e.preventDefault();
        setPaletteOpen((v) => !v);
        return;
      }
      if (hasActiveOverlay()) return;
      if (
        showExplorer &&
        (e.ctrlKey || e.metaKey) &&
        e.key.toLowerCase() === "b"
      ) {
        e.preventDefault();
        toggleSidebarCollapsed();
        return;
      }
      if (
        e.key === "?" &&
        !e.ctrlKey &&
        !e.metaKey &&
        !e.altKey
      ) {
        const activeEl = document.activeElement as HTMLElement | null;
        const tag = activeEl?.tagName ?? "";
        if (
          tag !== "INPUT" &&
          tag !== "TEXTAREA" &&
          tag !== "SELECT" &&
          !activeEl?.isContentEditable
        ) {
          e.preventDefault();
          setShortcutsOpen((v) => !v);
          return;
        }
      }
      if (
        showExplorer &&
        (e.key === "F5" ||
          ((e.ctrlKey || e.metaKey) && e.key.toLowerCase() === "r"))
      ) {
        e.preventDefault();
        refreshProjects(activeSource, selectedRef);
        return;
      }
      if (
        showExplorer &&
        (e.ctrlKey || e.metaKey) &&
        e.key.toLowerCase() === "f"
      ) {
        const activeEl = document.activeElement as HTMLElement | null;
        if (
          activeEl &&
          activeEl.tagName === "INPUT" &&
          activeEl !== sidebarSearchInputRef.current
        ) {
          return;
        }
        e.preventDefault();
        if (sidebarCollapsed) {
          toggleSidebarCollapsed();
          window.requestAnimationFrame(() => {
            sidebarSearchInputRef.current?.focus();
            sidebarSearchInputRef.current?.select();
          });
          return;
        }
        sidebarSearchInputRef.current?.focus();
        sidebarSearchInputRef.current?.select();
        return;
      }
      if (
        showExplorer &&
        visibleSessions.length > 0 &&
        e.altKey &&
        (e.key === "ArrowDown" || e.key === "ArrowUp")
      ) {
        e.preventDefault();
        setSelectedSessionIdx((prev) => {
          const curPos =
            prev === null
              ? -1
              : visibleSessions.findIndex((x) => x.origIdx === prev);
          if (e.key === "ArrowDown") {
            if (curPos < 0) return visibleSessions[0].origIdx;
            return curPos + 1 < visibleSessions.length
              ? visibleSessions[curPos + 1].origIdx
              : null;
          }
          if (curPos < 0) {
            return visibleSessions[visibleSessions.length - 1].origIdx;
          }
          return curPos - 1 >= 0 ? visibleSessions[curPos - 1].origIdx : null;
        });
      }
    };
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
  }, [
    showExplorer,
    sidebarCollapsed,
    toggleSidebarCollapsed,
    visibleSessions,
    activeSource,
    selectedRef,
    refreshProjects,
  ]);

  const activeEnvelope = useMemo(() => {
    if (!analysis) return null;
    if (selectedSessionIdx === null) return analysis.aggregate;
    return analysis.sessions[selectedSessionIdx] ?? analysis.aggregate;
  }, [analysis, selectedSessionIdx]);

  const activeSessionMeta =
    selectedSessionIdx !== null && analysis?.sessions[selectedSessionIdx]
      ? analysis.sessions[selectedSessionIdx].report.meta
      : null;

  useEffect(() => {
    if (!showExplorer || stageTab !== "overview" || !activeSessionMeta?.path) {
      setContextAnatomy(null);
      return;
    }
    let cancelled = false;
    setContextAnatomy(null);
    // Let rapid keyboard navigation and a double-click into the reader settle
    // before asking Rust to decode a potentially very large transcript.
    const timer = window.setTimeout(() => {
      desktopApi
        .sessionContextAnatomy(
          String(activeSessionMeta.source),
          activeSessionMeta.path,
          activeSessionMeta.session_id ?? null,
        )
        .then((res) => {
          if (!cancelled) setContextAnatomy(res);
        })
        .catch(() => {
          if (!cancelled) setContextAnatomy(null);
        });
    }, 180);
    return () => {
      cancelled = true;
      window.clearTimeout(timer);
    };
  }, [
    showExplorer,
    stageTab,
    activeSessionMeta?.source,
    activeSessionMeta?.path,
    activeSessionMeta?.session_id,
  ]);

  const activeT3Origin = useMemo(
    () => (selectedSessionIdx !== null ? extractT3Origin(activeEnvelope) : null),
    [selectedSessionIdx, activeEnvelope],
  );

  const isOrchView =
    route === "orchestration" || analysis?.plane === "orchestration_flow";

  const stageTabs = useMemo(
    () =>
      isOrchView
        ? ([
            { id: "orchestration_dag", label: "编排树" },
            { id: "overview", label: "概览" },
            { id: "models", label: "模型", badge: analysis?.models.length },
            { id: "timeline", label: "趋势" },
            { id: "transcript", label: "对话" },
            { id: "insights", label: "工具" },
            { id: "semantics", label: "收敛" },
          ] as { id: StageTab; label: string; badge?: number }[])
        : ([
            { id: "overview", label: "概览" },
            { id: "models", label: "模型", badge: analysis?.models.length },
            { id: "timeline", label: "趋势" },
            { id: "transcript", label: "对话" },
            { id: "insights", label: "工具" },
            { id: "semantics", label: "收敛" },
          ] as { id: StageTab; label: string; badge?: number }[]),
    [isOrchView, analysis?.models.length],
  );

  // Alt+1..7 instantaneous stage sub-view tab switching
  useEffect(() => {
    const onTabKey = (e: KeyboardEvent) => {
      if (hasActiveOverlay()) return;
      if (!showExplorer || !analysis || !e.altKey || e.ctrlKey || e.metaKey) {
        return;
      }
      if (/^[1-7]$/.test(e.key)) {
        const idx = Number(e.key) - 1;
        const target = stageTabs[idx];
        if (target) {
          e.preventDefault();
          setStageTab(target.id);
        }
      }
    };
    window.addEventListener("keydown", onTabKey);
    return () => window.removeEventListener("keydown", onTabKey);
  }, [showExplorer, analysis, stageTabs]);

  // Enriched Dynamic CommandPalette items: Workbench Tabs, Active Sessions, Loaded Workspaces, Sources & Global Tools
  const commands: CommandItem[] = useMemo(() => {
    const list: CommandItem[] = [];

    // 1. Current Stage Tabs & Context Navigation
    if (analysis) {
      if (selectedSessionIdx !== null) {
        list.push({
          id: "ctx-back-aggregate",
          group: "当前工作区",
          label: "返回项目全量汇总视角",
          hint: analysis.project_ref?.display_name || analysis.project_hash,
          onRun: () => setSelectedSessionIdx(null),
        });
      }
      if (activeT3Origin) {
        list.push({
          id: "ctx-jump-t3-origin",
          group: "当前工作区",
          label: "跳转关联的 T3 编排源工作流",
          hint:
            activeT3Origin.t3_title ||
            activeT3Origin.t3_thread_id ||
            "T3 Code",
          onRun: () => handleJumpToT3Origin(activeT3Origin),
        });
      }
      stageTabs.forEach((tab, idx) => {
        list.push({
          id: `tab-${tab.id}`,
          group: "视图页签",
          label: `切换视图：${tab.label}`,
          shortcut: `Alt+${idx + 1}`,
          hint: stageTab === tab.id ? "当前页签" : undefined,
          onRun: () => {
            if (!showExplorer) {
              setRoute(
                analysis.plane === "orchestration_flow"
                  ? "orchestration"
                  : "native",
              );
            }
            setStageTab(tab.id);
          },
        });
      });
    }

    // 2. Global Navigation & Tools
    list.push(
      {
        id: "src-native-all",
        group: "数据源",
        label: "切换数据源：全部原生来源",
        shortcut: "1",
        onRun: () => {
          setRoute("native");
          setNativeSource("native");
          desktopApi.saveUiPrefs({ last_source: "native" }).catch(() => {});
        },
      },
      {
        id: "nav-orch",
        group: "导航",
        label: "切换至「编排流」(T3 Code)",
        shortcut: "2",
        onRun: () => {
          setRoute("orchestration");
          setStageTab("orchestration_dag");
        },
      },
      {
        id: "nav-rollup",
        group: "导航",
        label: "打开「项目聚合」跨平面总览",
        shortcut: "3",
        onRun: () => setRoute("rollup"),
      },
      {
        id: "nav-termbase",
        group: "工具",
        label: "打开「术语库」",
        onRun: () => setRoute("termbase"),
      },
      {
        id: "nav-artifacts",
        group: "工具",
        label: "打开「会话产物」",
        onRun: () => setRoute("artifacts"),
      },
      {
        id: "nav-weekly",
        group: "工具",
        label: "打开「工作周报」",
        onRun: () => setRoute("weekly"),
      },
      {
        id: "act-toggle-sidebar",
        group: "布局与帮助",
        label: sidebarCollapsed ? "展开左侧目录栏" : "折叠左侧目录栏（全宽画布）",
        shortcut: "Ctrl+B",
        onRun: () => toggleSidebarCollapsed(),
      },
      {
        id: "act-toggle-inspector",
        group: "布局与帮助",
        label: showTelemetryInspector ? "收起右侧遥测检视栏" : "展开右侧遥测检视栏",
        onRun: () => setShowTelemetryInspector((v) => !v),
      },
      {
        id: "act-shortcuts-modal",
        group: "布局与帮助",
        label: "查看键盘快捷键与高效操作速查",
        shortcut: "?",
        onRun: () => setShortcutsOpen(true),
      },
      {
        id: "act-metering-guide",
        group: "布局与帮助",
        label: "查看 TCER 计量口径与颜色语义指南",
        onRun: () => setGuideOpen(true),
      },
      {
        id: "act-toggle-live",
        group: "系统",
        label: liveWatch ? "暂停实时跟随自动同步" : "开启实时跟随自动同步",
        hint: liveWatch ? "实时开启中" : "已暂停",
        onRun: () => toggleLiveWatch(),
      },
      {
        id: "act-refresh",
        group: "系统",
        label: "刷新本地项目与会话目录",
        shortcut: "F5",
        onRun: () => {
          refreshProjects(activeSource, selectedRef);
        },
      },
      {
        id: "act-export",
        group: "导出与同步",
        label: "导出 HTML / CSV / JSON / Markdown 报告",
        onRun: () => setExportOpen(true),
      },
      {
        id: "act-upload",
        group: "导出与同步",
        label: "上传数据至团队服务端",
        onRun: () => setUploadOpen(true),
      },
      {
        id: "act-update",
        group: "系统",
        label: "检查版本更新",
        onRun: () => setUpdateOpen(true),
      },
    );

    // 3. Quick Time Ranges
    for (const [rid, rlabel] of [
      ["all", "全部时间"],
      ["today", "今天"],
      ["7d", "最近 7 天"],
      ["30d", "最近 30 天"],
    ] as [QuickRange, string][]) {
      list.push({
        id: `range-${rid}`,
        group: "时间筛选",
        label: `时间范围：${rlabel}`,
        hint: quickRange === rid ? "当前生效" : undefined,
        onRun: () => applyQuickRange(rid),
      });
    }

    // 4. Individual Native Sources
    for (const s of bootstrap?.native_sources ?? []) {
      list.push({
        id: `src-${s.id}`,
        group: "数据源",
        label: `切换数据源：${s.label}`,
        hint: s.subtitle,
        onRun: () => {
          setRoute("native");
          setNativeSource(s.id);
          desktopApi.saveUiPrefs({ last_source: s.id }).catch(() => {});
        },
      });
    }

    // 5. Loaded Workspaces / Projects
    for (const ws of allWorkspaces.filter((w) => w.hasSessions)) {
      const hintLabel = ws.distinctIcons.map((ic) => ic.label).join(" / ");
      const uid = projectRefUid(ws.primaryRef);
      list.push({
        id: `proj-${ws.id}`,
        group: "项目切换",
        label: ws.rootBadge ? `${ws.baseName} (${ws.rootBadge})` : ws.baseName,
        hint: hintLabel,
        keywords: `${ws.baseName} ${ws.parentHint ?? ""} ${hintLabel} ${ws.memberEntries.map((e) => `${e.project_ref.display_name} ${e.project_ref.cwd ?? ""}`).join(" ")}`,
        icon: (
          <SourceIcon
            source={ws.primaryRef.source}
            iconKey={ws.distinctIcons[0]?.iconKey}
            size={14}
          />
        ),
        onRun: () => {
          const targetRoute: ActivityRoute =
            ws.memberEntries[0]?.plane === "orchestration_flow"
              ? "orchestration"
              : "native";
          if (route !== targetRoute) {
            setRoute(targetRoute);
          }
          setSelectedRef(ws.primaryRef);
          savedLastProjectRef.current = uid;
          desktopApi.saveUiPrefs({ last_project: uid }).catch(() => {});
        },
      });
    }

    // 6. Current Project's Sessions
    if (analysis) {
      analysis.sessions.forEach((sEnv, origIdx) => {
        const m = sEnv.report.meta;
        const u = sEnv.report.usage;
        const dom = dominantModelId(u.models, u.per_model);
        const shortMdl = prettyShortModel(dom);
        const costTxt = sessionCostText(sEnv).text;
        const title =
          m.title || m.session_id?.slice(0, 12) || `会话 #${origIdx + 1}`;
        list.push({
          id: `sess-${origIdx}-${m.session_id ?? origIdx}`,
          group: "当前会话",
          label: title,
          hint: [shortMdl, costTxt].filter(Boolean).join("  "),
          keywords: `${title} ${m.session_id ?? ""} ${u.models.join(" ")}`,
          icon: dom ? <VendorIcon model={dom} size={14} /> : undefined,
          onRun: () => {
            if (!showExplorer) {
              setRoute(
                analysis.plane === "orchestration_flow"
                  ? "orchestration"
                  : "native",
              );
            }
            setSelectedSessionIdx(origIdx);
          },
        });
      });
    }

    return list;
  }, [
    bootstrap,
    analysis,
    selectedSessionIdx,
    activeT3Origin,
    handleJumpToT3Origin,
    stageTabs,
    stageTab,
    showExplorer,
    sidebarCollapsed,
    toggleSidebarCollapsed,
    liveWatch,
    toggleLiveWatch,
    refreshProjects,
    activeSource,
    selectedRef,
    quickRange,
    applyQuickRange,
    allWorkspaces,
    route,
  ]);

  if (bootError) {
    return (
      <div style={{ padding: 40 }}>
        <EmptyState title="TCER 启动提示" description={bootError} />
      </div>
    );
  }

  if (!bootstrap) {
    return (
      <div
        style={{
          height: "100vh",
          display: "flex",
          alignItems: "center",
          justifyContent: "center",
          color: "var(--fg-secondary)",
        }}
      >
        正在加载…
      </div>
    );
  }

  const activeParsedProj = analysis
    ? parseProjectDisplay(analysis.project_ref, analysis.icon_key)
    : null;

  const statusDomModel = activeEnvelope
    ? dominantModelId(
        activeEnvelope.report.usage.models,
        activeEnvelope.report.usage.per_model,
      )
    : "";
  const noSourceProjects = directory?.source === activeSource && !loadingProjects &&
    !analyzeError && projects.length === 0;
  const emptySourceTitle = activeSource === "native"
    ? "未发现本地原生会话"
    : `未发现 ${sourceDisplayName(activeSource)} 会话`;
  const subagentCount = selectedSessionIdx === null
    ? analysis?.n_subagents ?? 0
    : activeEnvelope?.report.subagent_count ?? 0;
  const killedSubagentCount = selectedSessionIdx === null
    ? analysis?.n_killed_subagents ?? 0
    : activeEnvelope?.report.killed_subagent_count ?? 0;
  const hasNonDefaultFilters =
    (route === "native" && nativeSource !== "native") ||
    quickRange !== DEFAULT_QUICK_RANGE ||
    flagOnly ||
    !hideEmptyProjects;

  const analyticsTransitions = (
    analysis?.analytics as unknown as {
      model_transitions?: ModelTransitionDto[];
    }
  )?.model_transitions;

  const renderSidebarSessionRow = (
    item: (typeof visibleSessions)[number],
    rowWs: SidebarWorkspaceItem,
    rowAnalysis: AnalyzedProjectDto,
    isActiveWs: boolean,
  ) => {
    const { env: sEnv, origIdx, pinned, flagged } = item;
    const rep = sEnv.report;
    const m = rep.meta;
    const u = rep.usage;
    const isSelected = showExplorer && isActiveWs && selectedSessionIdx === origIdx;
    const showHarnessIcon = (rowAnalysis.active_sources?.length ?? 0) > 1;
    const title =
      m.title || m.session_id?.slice(0, 12) || `会话 #${origIdx + 1}`;
    const timeLabel = fmtShortSessionTime(u.ended_at ?? u.started_at);
    const domRawModel = dominantModelId(u.models, u.per_model);
    const modelShort = prettyShortModel(domRawModel);
    const durShort = fmtCompactDuration(
      u.session_duration_ms,
      u.started_at,
      u.ended_at,
    );
    const costInfo = sessionCostText(sEnv);
    const sT3Origin = extractT3Origin(sEnv);
    const tipLines = [
      title,
      `工具源: ${sourceDisplayName(String(m.source))}`,
      m.session_id ? `ID: ${m.session_id}` : "",
      u.models.length > 0 ? `模型: ${u.models.join(", ")}` : "",
      `轮次: ${u.assistant_msgs}  提问: ${u.user_msgs}${durShort ? `  时长: ${durShort}` : ""}  净增: ${netLinesText(sEnv)}  费用: ${costInfo.exact}`,
      sT3Origin
        ? `T3 编排源: ${sT3Origin.t3_title || sT3Origin.t3_thread_id || "已关联"}`
        : "",
      "单击查看指标（再次单击返回项目汇总），双击阅读对话",
    ]
      .filter(Boolean)
      .join("\n");

    const activateRowSession = (opts?: {
      toggleIfSelected?: boolean;
      openTranscript?: boolean;
      targetTab?: StageTab;
    }) => {
      if (!showExplorer) {
        setRoute(lastExplorerRouteRef.current);
      }
      if (isActiveWs) {
        if (
          showExplorer &&
          opts?.toggleIfSelected &&
          selectedSessionIdx === origIdx
        ) {
          setSelectedSessionIdx(null);
        } else {
          setSelectedSessionIdx(origIdx);
          if (opts?.openTranscript) {
            setStageTab("transcript");
          } else if (opts?.targetTab) {
            setStageTab(opts.targetTab);
          }
        }
        return;
      }
      const wsKey = workspaceKeyFor(rowWs);
      pendingSelectSessionRef.current = {
        wsKey,
        origIdx,
        openTranscript: opts?.openTranscript,
      };
      setSelectedRef(rowWs.primaryRef);
      const uid = projectRefUid(rowWs.primaryRef);
      savedLastProjectRef.current = uid;
      desktopApi.saveUiPrefs({ last_project: uid }).catch(() => {});
      if (opts?.openTranscript) {
        setStageTab("transcript");
      } else if (opts?.targetTab) {
        setStageTab(opts.targetTab);
      }
    };

    return (
      <div
        key={`${rowWs.id}-${m.path}-${m.session_id ?? origIdx}`}
        role="button"
        tabIndex={0}
        className={`t3-session-row ${isSelected ? "active" : ""}`}
        title={tipLines}
        onClick={() => activateRowSession({ toggleIfSelected: true })}
        onDoubleClick={(e) => {
          if ((e.target as Element).closest("button")) return;
          activateRowSession({ openTranscript: true });
        }}
        onKeyDown={(e) => {
          if (e.target !== e.currentTarget) return;
          if (e.key === "Enter" || e.key === " ") {
            e.preventDefault();
            activateRowSession({ toggleIfSelected: true });
          }
        }}
        onContextMenu={(e) => {
          e.preventDefault();
          e.stopPropagation();
          openContextMenu(
            e.clientX,
            e.clientY,
            [
              {
                id: "open-sess-overview",
                label: "查看单会话概览与瀑布流",
                tone: "accent",
                onSelect: () => {
                  activateRowSession({
                    targetTab:
                      route === "orchestration"
                        ? "orchestration_dag"
                        : "overview",
                  });
                },
              },
              {
                id: "open-sess-transcript",
                label: "打开完整对话与多轨泳道图",
                shortcut: "双击",
                onSelect: () => {
                  activateRowSession({ openTranscript: true });
                },
              },
              {
                id: "open-docked-inspector",
                label: "在右侧同屏检视窗打开",
                onSelect: () => {
                  activateRowSession({ targetTab: "overview" });
                  setInspectedTarget({
                    sessionOrigIdx: origIdx,
                    turnZeroIdx: 0,
                  });
                },
              },
              { kind: "divider", id: "div-sc-1" },
              {
                id: "toggle-pin",
                label: pinned ? "取消置顶该会话" : "置顶该会话",
                onSelect: () =>
                  togglePinSession(m, e as unknown as React.MouseEvent),
              },
              {
                id: "toggle-flag",
                label: flagged ? "取消红旗标记" : "添加红旗标记",
                onSelect: () =>
                  toggleFlagSession(m, e as unknown as React.MouseEvent),
              },
              ...(m.session_id &&
              (String(m.source) === "claude" ||
                String(m.source) === "ccswitch" ||
                String(m.source) === "codex")
                ? [
                    {
                      id: "copy-resume-cli",
                      label: "复制官方 CLI 续接命令",
                      onSelect: () => {
                        const cmd =
                          String(m.source) === "codex"
                            ? `codex resume ${m.session_id}`
                            : `claude --resume ${m.session_id}`;
                        copyToClipboardToast(cmd, "已复制官方 CLI 续接命令");
                      },
                    },
                  ]
                : []),
              ...(m.session_id
                ? [
                    {
                      id: "copy-sid",
                      label: `复制会话 ID (${m.session_id.slice(0, 10)}…)`,
                      onSelect: () =>
                        copyToClipboardToast(m.session_id!, "已复制会话 ID"),
                    },
                  ]
                : []),
              {
                id: "copy-spath",
                label: "复制本地会话文件路径",
                onSelect: () =>
                  copyToClipboardToast(m.path, "已复制本地会话文件路径"),
              },
              { kind: "divider", id: "div-sc-2" },
              {
                id: "delete-sess",
                label:
                  String(m.source) === "t3"
                    ? "隐藏该编排记录…"
                    : "通过官方命令清理该会话…",
                tone: "danger",
                onSelect: () => {
                  const projName =
                    rowAnalysis.project_ref?.display_name ||
                    rowAnalysis.project_hash ||
                    "";
                  setDeleteTarget({
                    open: true,
                    wholeProject: false,
                    identities: [identityFromMeta(m, projName)],
                  });
                },
              },
            ],
            `${title} (${costInfo.text})`,
          );
        }}
      >
        <div className="t3-session-top">
          <span className="t3-session-title">{title}</span>
          <span className="t3-session-time tcer-num">{timeLabel}</span>
        </div>

        <div className="t3-session-sub">
          <span
            style={{
              display: "inline-flex",
              alignItems: "center",
              gap: 5,
              minWidth: 0,
              flex: 1,
              overflow: "hidden",
            }}
          >
            <span className="t3-session-model">
              {showHarnessIcon && (
                <SourceIcon
                  source={String(m.source)}
                  size={12.5}
                  title={sourceDisplayName(String(m.source))}
                />
              )}
              {domRawModel && <VendorIcon model={domRawModel} size={13} />}
              {modelShort && (
                <span
                  style={{
                    overflow: "hidden",
                    textOverflow: "ellipsis",
                    whiteSpace: "nowrap",
                  }}
                >
                  {modelShort}
                </span>
              )}
            </span>
            {sT3Origin && (
              <span
                title="该原生会话由 T3 Code 编排委派触发"
                style={{
                  color: "#67e8f9",
                  fontSize: 10,
                  fontWeight: 550,
                  flexShrink: 0,
                }}
              >
                T3
              </span>
            )}
          </span>

          <span style={{ display: "inline-flex", alignItems: "center", gap: 4, flexShrink: 0 }}>
            <span
              className={`t3-session-marks ${pinned || flagged ? "has-mark" : ""}`}
            >
              <button
                type="button"
                className={`session-mark-btn ${pinned ? "pinned" : ""}`}
                title={pinned ? "取消置顶" : "置顶该会话"}
                onClick={(e) => togglePinSession(m, e)}
              >
                <Pin size={10} />
              </button>
              <button
                type="button"
                className={`session-mark-btn ${flagged ? "flagged" : ""}`}
                title={flagged ? "取消红旗标记" : "标记红旗"}
                onClick={(e) => toggleFlagSession(m, e)}
              >
                <Flag size={10} />
              </button>
            </span>
            <span
              className="tcer-num"
              style={{
                color: costInfo.muted
                  ? "var(--fg-muted)"
                  : isSelected
                    ? "var(--fg-primary)"
                    : "var(--fg-secondary)",
                fontWeight: 500,
              }}
            >
              {costInfo.text}
            </span>
          </span>
        </div>
      </div>
    );
  };

  return (
    <div className="wb-shell">
      <div className="wb-body">
        {/* Unified T3-Style Left Sidebar (Brand + Search/Filter + Project→Session Tree + Bottom Icon Dock) */}
        {!sidebarCollapsed && (
          <>
            <aside className="t3-sidebar" style={{ width: sidebarWidth }}>
              <div className="t3-sidebar-cosmos" aria-hidden="true">
                <img
                  className="t3-cosmos-img"
                  src="/assets/tcer_sidebar_header.jpg"
                  alt=""
                />
              </div>
              <div
                className="t3-sidebar-brand"
                data-tauri-drag-region
                onDoubleClick={(e) => {
                  if ((e.target as Element).closest("button")) return;
                  appWindow?.toggleMaximize().catch(() => {});
                }}
              >
                <div
                  className="t3-brand-id"
                  data-tauri-drag-region
                  title={`TCER v${bootstrap.version}\n纯离线本地日志计量`}
                >
                  <span>TCER</span>
                  {route === "orchestration" && (
                    <span
                      style={{
                        fontSize: 12,
                        fontWeight: 500,
                        color: "#67e8f9",
                      }}
                    >
                      编排流
                    </span>
                  )}
                </div>
                <div style={{ display: "inline-flex", alignItems: "center", gap: 3 }}>
                  <button
                    type="button"
                    className="icon-btn"
                    title={"命令面板与全局搜索\nCtrl+K"}
                    onClick={() => setPaletteOpen(true)}
                  >
                    <CommandIcon size={14.5} strokeWidth={1.65} />
                  </button>
                  <button
                    type="button"
                    className="icon-btn"
                    title={"折叠左侧栏\nCtrl+B"}
                    onClick={toggleSidebarCollapsed}
                  >
                    <PanelLeftClose size={15.5} strokeWidth={1.65} />
                  </button>
                </div>
              </div>

              {/* Persistent Search + Filter Popover + Refresh + Project Tree across all routes */}
              <>
                <div
                  ref={filterPopoverRef}
                  className="t3-sidebar-search-wrap"
                >
                    <div className="t3-sidebar-search-row">
                      <div className="t3-search-box">
                        <Search size={14} style={{ flexShrink: 0 }} />
                        <input
                          ref={sidebarSearchInputRef}
                          type="text"
                          className="t3-search-input"
                          placeholder="搜索项目或会话…"
                          title={"搜索项目或会话\nCtrl+F"}
                          value={sidebarQuery}
                          onChange={(e) => setSidebarQuery(e.target.value)}
                          onKeyDown={(e) => {
                            if (e.key === "Escape" && sidebarQuery) {
                              e.stopPropagation();
                              setSidebarQuery("");
                            }
                          }}
                        />
                        {sidebarQuery && (
                          <button
                            type="button"
                            className="wb-pane-icon-btn"
                            title="清空搜索"
                            onClick={() => setSidebarQuery("")}
                          >
                            <X size={12} />
                          </button>
                        )}
                      </div>

                      <button
                        type="button"
                        className={`icon-btn t3-filter-trigger ${
                          filterPopoverOpen ? "active" : ""
                        }`}
                        title={`来源与时间筛选\n当前范围：${
                          quickRange === "today"
                            ? `今天 ${calendarDay.slice(5)}`
                            : quickRange === "7d"
                              ? "最近 7 天"
                              : quickRange === "30d"
                                ? "最近 30 天"
                                : "全部时间"
                        }`}
                        onClick={() => setFilterPopoverOpen((v) => !v)}
                      >
                        <ListFilter size={15} />
                        {hasNonDefaultFilters && (
                          <span className="t3-filter-dot" />
                        )}
                      </button>

                      <button
                        type="button"
                        className="icon-btn"
                        title={"刷新目录与工作区\nF5"}
                        onClick={() => {
                          refreshProjects(activeSource, selectedRef);
                          for (const ws of filteredWorkspaces) {
                            if (
                              expandedWorkspaces[ws.id] &&
                              ws.id !== activeWorkspace?.id
                            ) {
                              preloadWorkspace(ws, { force: true });
                            }
                          }
                        }}
                      >
                        <RefreshCw size={14} />
                      </button>
                    </div>

                    {/* Active non-default filter chips (only source or flag — time range lives cleanly in the Filter popover) */}
                    {((route === "native" && nativeSource !== "native") ||
                      flagOnly) && (
                      <div className="t3-active-filters">
                        {route === "native" && nativeSource !== "native" && (
                          <button
                            type="button"
                            className="t3-active-filter-tag"
                            title="点击恢复全部原生来源"
                            onClick={() => {
                              setNativeSource("native");
                              desktopApi
                                .saveUiPrefs({ last_source: "native" })
                                .catch(() => {});
                            }}
                          >
                            <SourceIcon source={nativeSource} size={11} />
                            <span>{sourceDisplayName(nativeSource)}</span>
                            <X size={10} />
                          </button>
                        )}
                        {flagOnly && (
                          <button
                            type="button"
                            className="t3-active-filter-tag"
                            title="点击显示全部会话"
                            onClick={() => setFlagOnly(false)}
                          >
                            <span>红旗</span>
                            <X size={10} />
                          </button>
                        )}
                      </div>
                    )}

                    {/* Floating Filter Popover */}
                    {filterPopoverOpen && (
                      <div className="t3-filter-popover">
                        {route === "native" && (
                          <div className="t3-popover-section">
                            <span className="t3-popover-label">原生执行源</span>
                            <div className="t3-popover-grid">
                              <button
                                type="button"
                                className={`t3-popover-opt ${
                                  nativeSource === "native" ? "active" : ""
                                }`}
                                onClick={() => {
                                  setNativeSource("native");
                                  desktopApi
                                    .saveUiPrefs({ last_source: "native" })
                                    .catch(() => {});
                                }}
                              >
                                <span>全部来源</span>
                              </button>
                              {bootstrap.native_sources.map((s) => (
                                <button
                                  key={s.id}
                                  type="button"
                                  className={`t3-popover-opt ${
                                    nativeSource === s.id ? "active" : ""
                                  }`}
                                  title={s.subtitle}
                                  onClick={() => {
                                    setNativeSource(s.id);
                                    desktopApi
                                      .saveUiPrefs({ last_source: s.id })
                                      .catch(() => {});
                                  }}
                                >
                                  <SourceIcon source={s.id} size={13} />
                                  <span
                                    style={{
                                      overflow: "hidden",
                                      textOverflow: "ellipsis",
                                      whiteSpace: "nowrap",
                                    }}
                                  >
                                    {s.label}
                                  </span>
                                </button>
                              ))}
                            </div>
                          </div>
                        )}

                        <div className="t3-popover-section">
                          <span className="t3-popover-label">时间范围</span>
                          <div className="pill-strip" style={{ width: "100%" }}>
                            {(
                              [
                                ["all", "全部"],
                                ["today", "今天"],
                                ["7d", "7天"],
                                ["30d", "30天"],
                              ] as [QuickRange, string][]
                            ).map(([id, lbl]) => (
                              <button
                                key={id}
                                type="button"
                                className={`pill-btn ${
                                  quickRange === id ? "active" : ""
                                }`}
                                onClick={() => applyQuickRange(id)}
                              >
                                {lbl}
                              </button>
                            ))}
                          </div>
                        </div>

                        <div className="t3-popover-toggles">
                          <button
                            type="button"
                            className={`t3-popover-toggle-row ${
                              hideEmptyProjects ? "active" : ""
                            }`}
                            onClick={() => setHideEmptyProjects((v) => !v)}
                          >
                            <span
                              style={{
                                display: "inline-flex",
                                alignItems: "center",
                                gap: 7,
                              }}
                            >
                              {hideEmptyProjects ? (
                                <EyeOff size={12} />
                              ) : (
                                <Eye size={12} />
                              )}
                              <span>隐藏无会话空项目</span>
                            </span>
                            <span className="tcer-num" style={{ color: "var(--fg-muted)" }}>
                              {hideEmptyProjects
                                ? `${nonEmptyCount}/${allWorkspaces.length}`
                                : "关"}
                            </span>
                          </button>

                          <button
                            type="button"
                            className={`t3-popover-toggle-row ${
                              flagOnly ? "active" : ""
                            }`}
                            onClick={() => setFlagOnly((v) => !v)}
                          >
                            <span
                              style={{
                                display: "inline-flex",
                                alignItems: "center",
                                gap: 7,
                              }}
                            >
                              <Flag size={12} />
                              <span>只看红旗标记会话</span>
                            </span>
                            <span style={{ color: "var(--fg-muted)" }}>
                              {flagOnly ? "开" : "关"}
                            </span>
                          </button>

                          <button
                            type="button"
                            className={`t3-popover-toggle-row ${
                              workspaceSort === "volume" ? "active" : ""
                            }`}
                            onClick={toggleWorkspaceSort}
                          >
                            <span
                              style={{
                                display: "inline-flex",
                                alignItems: "center",
                                gap: 7,
                              }}
                            >
                              <ArrowDownWideNarrow size={12} />
                              <span>项目排序</span>
                            </span>
                            <span style={{ color: "var(--fg-muted)" }}>
                              {workspaceSort === "volume"
                                ? "按会话量"
                                : "按最近"}
                            </span>
                          </button>
                        </div>
                      </div>
                    )}
                  </div>

                  {/* Unified Project → Session Collapsible Tree */}
                  <div className="t3-tree-scroll">
                    {loadingProjects && filteredWorkspaces.length === 0 ? (
                      <div
                        style={{
                          padding: "14px 10px",
                          fontSize: 12,
                          color: "var(--fg-muted)",
                        }}
                      >
                        正在扫描目录…
                      </div>
                    ) : filteredWorkspaces.length === 0 ? (
                      <div
                        style={{
                          padding: "14px 10px",
                          fontSize: 12,
                          color: "var(--fg-muted)",
                          display: "flex",
                          flexDirection: "column",
                          alignItems: "flex-start",
                          gap: 8,
                        }}
                      >
                        <span>
                          {noSourceProjects
                            ? emptySourceTitle
                            : timeWindowSinceMs !== null && !sidebarQuery.trim()
                              ? "当前时间范围内暂无活跃项目"
                              : "暂无匹配项目"}
                        </span>
                        {!noSourceProjects && timeWindowSinceMs !== null && (
                          <button
                            type="button"
                            className="btn btn-xs"
                            onClick={() => applyQuickRange("all")}
                          >
                            查看全部时间
                          </button>
                        )}
                      </div>
                    ) : (
                      filteredWorkspaces.map((ws) => {
                        const isSelectedProj = activeWorkspace?.id === ws.id;
                        const wsKey = workspaceKeyFor(ws);
                        const wsAnalysis = isSelectedProj
                          ? (analysis ?? workspaceAnalyses[wsKey] ?? null)
                          : (workspaceAnalyses[wsKey] ?? null);
                        const wsSessions = isSelectedProj
                          ? visibleSessions
                          : filterSessionsForAnalysis(wsAnalysis);
                        const isExpanded = Boolean(expandedWorkspaces[ws.id]);
                        const isWsLoading =
                          !wsAnalysis &&
                          ((isSelectedProj && analyzing) ||
                            Boolean(loadingWorkspaceKeys[wsKey]));
                        const useVirtualList =
                          isSelectedProj && shouldVirtualizeSessions;
                        const displaySessionCount = wsAnalysis
                          ? wsAnalysis.n_sessions
                          : ws.approxSessions;
                        const disambigHint = workspaceDisambigHints.get(ws.id);
                        const toggleThisExpand = (e?: React.MouseEvent) => {
                          e?.stopPropagation();
                          manuallyToggledWsRef.current.add(ws.id);
                          setExpandedWorkspaces((prev) => {
                            const nextVal = !prev[ws.id];
                            if (nextVal && !workspaceAnalysesRef.current[wsKey]) {
                              preloadWorkspace(ws);
                            }
                            return { ...prev, [ws.id]: nextVal };
                          });
                        };
                        const windowEntries =
                          timeWindowSinceMs === null
                            ? ws.memberEntries.filter((e) => e.has_sessions)
                            : ws.memberEntries.filter(
                                (e) =>
                                  e.has_sessions &&
                                  e.latest_activity_ms !== null &&
                                  e.latest_activity_ms >= timeWindowSinceMs,
                              );
                        const activeIconMap = new Map<
                          string,
                          { source: string; iconKey?: string; label: string }
                        >();
                        for (const e of windowEntries) {
                          const ik = e.icon_key || e.project_ref.source;
                          if (!activeIconMap.has(ik)) {
                            activeIconMap.set(ik, {
                              source: e.project_ref.source,
                              iconKey: e.icon_key,
                              label: sourceDisplayName(
                                e.project_ref.source,
                                e.icon_key,
                              ),
                            });
                          }
                        }
                        const activeIcons =
                          activeIconMap.size > 0
                            ? Array.from(activeIconMap.entries())
                                .sort((a, b) => {
                                  const ia = SOURCE_ICON_ORDER.indexOf(a[0]);
                                  const ib = SOURCE_ICON_ORDER.indexOf(b[0]);
                                  return (ia < 0 ? 99 : ia) - (ib < 0 ? 99 : ib);
                                })
                                .map(([, v]) => v)
                            : ws.distinctIcons;
                        const srcNames = activeIcons
                          .map((ic) => ic.label)
                          .join(" / ");
                        const fullTip = [
                          `${ws.baseName} [${srcNames}]`,
                          ws.primaryRef.cwd ||
                            ws.primaryRef.display_name ||
                            ws.primaryRef.key,
                          ws.approxSessions > 0
                            ? `约 ${ws.approxSessions} 个会话`
                            : "",
                        ]
                          .filter(Boolean)
                          .join("\n");

                        return (
                          <div key={ws.id} className="t3-tree-group">
                            <div
                              role="button"
                              tabIndex={0}
                              className={`t3-project-row ${
                                showExplorer && isSelectedProj ? "active" : ""
                              } ${
                                showExplorer &&
                                isSelectedProj &&
                                selectedSessionIdx === null
                                  ? "selected-agg"
                                  : ""
                              } ${!ws.hasSessions ? "empty" : ""}`}
                              title={fullTip}
                              onClick={() => {
                                if (!showExplorer) {
                                  setRoute(lastExplorerRouteRef.current);
                                  setSelectedRef(ws.primaryRef);
                                  setSelectedSessionIdx(null);
                                  manuallyToggledWsRef.current.delete(ws.id);
                                  setExpandedWorkspaces((prev) => ({
                                    ...prev,
                                    [ws.id]: true,
                                  }));
                                  const uid = projectRefUid(ws.primaryRef);
                                  savedLastProjectRef.current = uid;
                                  desktopApi
                                    .saveUiPrefs({ last_project: uid })
                                    .catch(() => {});
                                  return;
                                }
                                if (isSelectedProj) {
                                  if (selectedSessionIdx !== null) {
                                    setSelectedSessionIdx(null);
                                    manuallyToggledWsRef.current.delete(ws.id);
                                    setExpandedWorkspaces((prev) => ({
                                      ...prev,
                                      [ws.id]: true,
                                    }));
                                  } else {
                                    toggleThisExpand();
                                  }
                                } else {
                                  setSelectedRef(ws.primaryRef);
                                  manuallyToggledWsRef.current.delete(ws.id);
                                  setExpandedWorkspaces((prev) => ({
                                    ...prev,
                                    [ws.id]: true,
                                  }));
                                  const uid = projectRefUid(ws.primaryRef);
                                  savedLastProjectRef.current = uid;
                                  desktopApi
                                    .saveUiPrefs({ last_project: uid })
                                    .catch(() => {});
                                }
                              }}
                              onKeyDown={(e) => {
                                if (e.target !== e.currentTarget) return;
                                if (e.key === "Enter" || e.key === " ") {
                                  e.preventDefault();
                                  if (isSelectedProj) {
                                    setSelectedSessionIdx(null);
                                    toggleThisExpand();
                                  } else {
                                    setSelectedRef(ws.primaryRef);
                                    manuallyToggledWsRef.current.delete(ws.id);
                                    setExpandedWorkspaces((prev) => ({
                                      ...prev,
                                      [ws.id]: true,
                                    }));
                                  }
                                }
                              }}
                              onContextMenu={(e) => {
                                e.preventDefault();
                                e.stopPropagation();
                                const wsPath =
                                  ws.primaryRef.cwd ||
                                  ws.primaryRef.path ||
                                  ws.primaryRef.key;
                                openContextMenu(
                                  e.clientX,
                                  e.clientY,
                                  [
                                    {
                                      id: "open-ws",
                                      label: "打开工作区全量汇总",
                                      tone: "accent",
                                      onSelect: () => {
                                        setSelectedSessionIdx(null);
                                        setSelectedRef(ws.primaryRef);
                                        setActiveProjectExpanded(true);
                                        setStageTab(
                                          route === "orchestration"
                                            ? "orchestration_dag"
                                            : "overview",
                                        );
                                        if (isSelectedProj) {
                                          runAnalyzeRefs(ws.memberRefs, {
                                            preserveSelection: false,
                                          });
                                        }
                                      },
                                    },
                                    {
                                      id: "refresh-ws",
                                      label: "重新扫描并刷新该工作区",
                                      shortcut: "F5",
                                      onSelect: () => {
                                        refreshProjects(
                                          activeSource,
                                          ws.primaryRef,
                                        );
                                      },
                                    },
                                    {
                                      id: "pin-ws",
                                      label: ws.pinned
                                        ? "取消置顶该工作区"
                                        : "置顶该工作区",
                                      onSelect: () =>
                                        togglePinWorkspace(
                                          ws,
                                          e as unknown as React.MouseEvent,
                                        ),
                                    },
                                    { kind: "divider", id: "div-ws-1" },
                                    {
                                      id: "copy-ws-path",
                                      label: "复制工作区路径",
                                      onSelect: () =>
                                        copyToClipboardToast(
                                          String(wsPath),
                                          "已复制工作区路径",
                                        ),
                                    },
                                    {
                                      id: "export-ws",
                                      label: "导出工作区报告 (HTML / CSV / JSON)",
                                      onSelect: () => {
                                        setSelectedRef(ws.primaryRef);
                                        setSelectedSessionIdx(null);
                                        setExportOpen(true);
                                      },
                                    },
                                  ],
                                  `${ws.baseName} (${srcNames})`,
                                );
                              }}
                            >
                              <span className="t3-project-main">
                                <span
                                  role="button"
                                  aria-label={isExpanded ? "折叠项目" : "展开项目"}
                                  onClick={toggleThisExpand}
                                  style={{
                                    display: "inline-flex",
                                    alignItems: "center",
                                    justifyContent: "center",
                                    width: 16,
                                    height: 16,
                                    marginLeft: -2,
                                    borderRadius: 4,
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
                                <span className="t3-project-name">
                                  {ws.baseName}
                                </span>
                                {disambigHint && (
                                  <span className="t3-project-hint">
                                    {disambigHint}
                                  </span>
                                )}
                                {ws.rootBadge && (
                                  <span
                                    className="tcer-mono"
                                    style={{
                                      fontSize: 10,
                                      color: "var(--fg-muted)",
                                      flexShrink: 0,
                                    }}
                                  >
                                    {ws.rootBadge}
                                  </span>
                                )}
                              </span>

                              <span className="t3-project-meta tcer-num">
                                {activeIcons.length > 0 && (
                                  <span className="t3-project-sources">
                                    {activeIcons.slice(0, 4).map((ic) => (
                                      <SourceIcon
                                        key={`${ws.id}-${ic.iconKey || ic.source}`}
                                        source={ic.source}
                                        iconKey={ic.iconKey}
                                        size={14}
                                        title={ic.label}
                                      />
                                    ))}
                                  </span>
                                )}
                                {ws.pinned && (
                                  <Pin
                                    size={10}
                                    style={{ color: "var(--fg-secondary)" }}
                                  />
                                )}
                                {displaySessionCount > 0 && (
                                  <span>{displaySessionCount}</span>
                                )}
                              </span>
                            </div>

                            {/* Nested Sessions under Any Expanded Project */}
                            {isExpanded && (
                              <div
                                ref={
                                  useVirtualList
                                    ? sessionScrollRef
                                    : undefined
                                }
                                className="t3-session-list"
                                style={
                                  useVirtualList
                                    ? { maxHeight: "56vh", overflowY: "auto" }
                                    : undefined
                                }
                              >
                                {isWsLoading ? (
                                  <div
                                    style={{
                                      padding: "6px 10px",
                                      fontSize: 12,
                                      color: "var(--fg-muted)",
                                    }}
                                  >
                                    正在加载…
                                  </div>
                                ) : !wsAnalysis ? null : wsSessions.length ===
                                  0 ? (
                                  <div
                                    style={{
                                      padding: "6px 10px",
                                      fontSize: 12,
                                      color: "var(--fg-muted)",
                                      display: "flex",
                                      alignItems: "center",
                                      gap: 8,
                                    }}
                                  >
                                    <span>
                                      {wsAnalysis.n_sessions === 0
                                        ? "时间范围内无会话"
                                        : "无匹配会话"}
                                    </span>
                                    {wsAnalysis.n_sessions === 0 &&
                                      quickRange !== "all" && (
                                        <button
                                          type="button"
                                          className="btn-link"
                                          onClick={() => applyQuickRange("all")}
                                        >
                                          看全部
                                        </button>
                                      )}
                                  </div>
                                ) : !useVirtualList ? (
                                  wsSessions.map((it) =>
                                    renderSidebarSessionRow(
                                      it,
                                      ws,
                                      wsAnalysis,
                                      isSelectedProj,
                                    ),
                                  )
                                ) : (
                                  <div
                                    style={{
                                      height: `${sessionVirtualizer.getTotalSize()}px`,
                                      width: "100%",
                                      position: "relative",
                                    }}
                                  >
                                    {sessionVirtualizer
                                      .getVirtualItems()
                                      .map((vRow) => {
                                        const item = wsSessions[vRow.index];
                                        if (!item) return null;
                                        return (
                                          <div
                                            key={vRow.key}
                                            data-index={vRow.index}
                                            ref={
                                              sessionVirtualizer.measureElement
                                            }
                                            style={{
                                              position: "absolute",
                                              top: 0,
                                              left: 0,
                                              width: "100%",
                                              transform: `translateY(${vRow.start}px)`,
                                              paddingBottom: 2,
                                            }}
                                          >
                                            {renderSidebarSessionRow(
                                              item,
                                              ws,
                                              wsAnalysis,
                                              isSelectedProj,
                                            )}
                                          </div>
                                        );
                                      })}
                                  </div>
                                )}
                              </div>
                            )}
                          </div>
                        );
                      })
                    )}
                  </div>
                </>

              {/* T3-Style Quiet Bottom Icon Dock */}
              <div className="t3-sidebar-footer">
                <div className="t3-dock-group">
                  <button
                    type="button"
                    className={`t3-dock-btn ${
                      route === "native" ? "active" : ""
                    }`}
                    title={"工作台\n6 个本地原生执行源"}
                    onClick={() => setRoute("native")}
                  >
                    <Terminal size={16} />
                  </button>
                  <button
                    type="button"
                    className={`t3-dock-btn orch ${
                      route === "orchestration" ? "active" : ""
                    }`}
                    title={"编排流\nT3 Code 多执行器调用与对账"}
                    onClick={() => {
                      setRoute("orchestration");
                      setStageTab("orchestration_dag");
                    }}
                  >
                    <GitBranch size={16} />
                  </button>
                  <button
                    type="button"
                    className={`t3-dock-btn ${
                      route === "rollup" ? "active" : ""
                    }`}
                    title={"项目聚合\n跨工具去重总览"}
                    onClick={() => setRoute("rollup")}
                  >
                    <Layers size={16} />
                  </button>
                  <button
                    type="button"
                    className={`t3-dock-btn ${
                      route === "termbase" ? "active" : ""
                    }`}
                    title={"术语库\n团队概念词典与扫描"}
                    onClick={() => setRoute("termbase")}
                  >
                    <BookOpen size={16} />
                  </button>
                  <button
                    type="button"
                    className={`t3-dock-btn ${
                      route === "artifacts" ? "active" : ""
                    }`}
                    title={"会话产物\n会话外部生成文件索引"}
                    onClick={() => setRoute("artifacts")}
                  >
                    <Archive size={16} />
                  </button>
                  <button
                    type="button"
                    className={`t3-dock-btn ${
                      route === "weekly" ? "active" : ""
                    }`}
                    title={"工作周报\n周报汇总与 AI 文档库"}
                    onClick={() => setRoute("weekly")}
                  >
                    <Calendar size={16} />
                  </button>
                </div>

                <div className="t3-dock-group">
                  {analysis && (
                    <button
                      type="button"
                      className="t3-dock-btn"
                      title={"导出报告\nHTML / CSV / JSON / Markdown"}
                      onClick={() => setExportOpen(true)}
                    >
                      <Download size={15.5} />
                    </button>
                  )}

                  <button
                    type="button"
                    className={`t3-dock-btn ${settingsOpen ? "active" : ""}`}
                    title="设置"
                    onClick={() => setSettingsOpen(true)}
                  >
                    <Settings size={15.5} />
                  </button>

                  <button
                    type="button"
                    className={`t3-update-btn ${
                      updateInfo?.has_update ? "ready" : ""
                    }`}
                    aria-label="检查更新"
                    onMouseEnter={() => setUpdateHover(true)}
                    onMouseLeave={() => setUpdateHover(false)}
                    onClick={() => {
                      setUpdateHover(false);
                      setUpdateOpen(true);
                    }}
                  >
                    <RotateCw size={14.5} />
                    {updateInfo?.has_update && (
                      <span className="t3-update-ready-badge">
                        <Check size={8} strokeWidth={3.2} />
                      </span>
                    )}
                  </button>
                </div>
              </div>

              {updateHover && !updateOpen && (
                <div className="t3-update-hover-card">
                  {updateInfo?.has_update ? (
                    <>
                      <div className="t3-update-hover-title">更新已可安装</div>
                      <div className="t3-update-hover-sub tcer-num">
                        <span>{updateInfo.release?.tag}</span>
                        <span>当前 v{bootstrap.version}</span>
                      </div>
                      {updateInfo.rendered_notes && (
                        <ul className="t3-update-hover-notes">
                          {updateInfo.rendered_notes
                            .split(/\r?\n/)
                            .map((line) =>
                              line.replace(/^\s*[-*+•]\s+/, "").trim(),
                            )
                            .filter((line) => line && !line.startsWith("#"))
                            .slice(0, 5)
                            .map((line, i) => (
                              <li key={i}>{line}</li>
                            ))}
                        </ul>
                      )}
                      <div className="t3-update-hover-foot">
                        <span>点击弹出更新确认</span>
                        <span className="tcer-num">
                          {updateInfo.platform_asset_name || "GitHub Release"}
                        </span>
                      </div>
                    </>
                  ) : updateInfo ? (
                    <>
                      <div className="t3-update-hover-title">已是最新版本</div>
                      <div className="t3-update-hover-sub tcer-num">
                        <span>TCER v{bootstrap.version}</span>
                        <span>纯离线计量</span>
                      </div>
                      <div className="t3-update-hover-body">
                        当前与远端最新稳定版一致，点击可重新联网检查。
                      </div>
                    </>
                  ) : (
                    <>
                      <div className="t3-update-hover-title">检查应用更新</div>
                      <div className="t3-update-hover-sub tcer-num">
                        <span>TCER v{bootstrap.version}</span>
                        <span>纯离线模式</span>
                      </div>
                      <div className="t3-update-hover-body">
                        启动默认零联网。点击主动查询最新稳定版本，发现新版本后可一键确认安装并重启。
                      </div>
                    </>
                  )}
                </div>
              )}
            </aside>

            <div
              className={`wb-resizer ${resizingSidebar ? "dragging" : ""}`}
              title={"拖拽调节侧栏宽度\n双击恢复默认"}
              onMouseDown={() => setResizingSidebar(true)}
              onDoubleClick={() => setSidebarWidth(276)}
            />
          </>
        )}

        {/* Main Observatory Stage */}
        <main className="wb-main">
          {showExplorer ? (
            <>
              {/* Minimal Integrated Frameless Topbar */}
              <header
                className="wb-topbar"
                data-tauri-drag-region
                onDoubleClick={(e) => {
                  if ((e.target as Element).closest("button, a, input")) return;
                  appWindow?.toggleMaximize().catch(() => {});
                }}
              >
                <div
                  data-tauri-drag-region
                  style={{
                    display: "flex",
                    alignItems: "center",
                    gap: 8,
                    minWidth: 0,
                    overflow: "hidden",
                    flex: 1,
                  }}
                >
                  {sidebarCollapsed && (
                    <button
                      type="button"
                      className="icon-btn"
                      title="展开左侧目录栏 (Ctrl+B)"
                      onClick={toggleSidebarCollapsed}
                    >
                      <PanelLeftOpen size={14} strokeWidth={1.6} />
                    </button>
                  )}

                  {analysis && activeEnvelope ? (
                    <>
                      {selectedSessionIdx !== null ? (
                        <SourceBadge
                          source={String(activeEnvelope.report.meta.source)}
                          label={sourceDisplayName(
                            String(activeEnvelope.report.meta.source),
                          )}
                          iconOnly
                        />
                      ) : (
                        <Folder
                          size={14}
                          strokeWidth={1.6}
                          style={{ color: "var(--fg-secondary)", flexShrink: 0 }}
                        />
                      )}

                      {selectedSessionIdx !== null ? (
                        <button
                          type="button"
                          className="obs-inline-link"
                          title="点击返回项目全量汇总"
                          style={{
                            fontSize: 13.5,
                            fontWeight: 550,
                            color: "var(--fg-secondary)",
                            padding: "2px 4px",
                            flexShrink: 0,
                          }}
                          onClick={() => setSelectedSessionIdx(null)}
                        >
                          {activeWorkspace?.baseName ||
                            activeParsedProj?.baseName ||
                            analysis.project_hash}
                        </button>
                      ) : (
                        <span
                          style={{
                            fontSize: 13.5,
                            fontWeight: 600,
                            color: "var(--fg-white)",
                            flexShrink: 0,
                          }}
                        >
                          {activeWorkspace?.baseName ||
                            activeParsedProj?.baseName ||
                            analysis.project_hash}
                        </span>
                      )}

                      <span style={{ color: "var(--fg-muted)" }}>/</span>

                      <span
                        style={{
                          fontSize: 13.5,
                          fontWeight: selectedSessionIdx !== null ? 550 : 450,
                          color:
                            selectedSessionIdx !== null
                              ? "var(--fg-white)"
                              : "var(--fg-secondary)",
                          overflow: "hidden",
                          textOverflow: "ellipsis",
                          whiteSpace: "nowrap",
                        }}
                        title={
                          selectedSessionIdx === null
                            ? `项目全量汇总（共 ${analysis.n_sessions} 个会话）`
                            : activeEnvelope.report.meta.title ||
                              activeEnvelope.report.meta.session_id ||
                              ""
                        }
                      >
                        {selectedSessionIdx === null
                          ? `汇总 (${analysis.n_sessions})`
                          : activeEnvelope.report.meta.title ||
                            activeEnvelope.report.meta.session_id ||
                            `会话 #${selectedSessionIdx + 1}`}
                      </span>

                      {activeEnvelope.metering_badge.kind !== "exact" && (
                        <MeteringBadge
                          badge={activeEnvelope.metering_badge}
                          compact
                        />
                      )}

                      {!isOrchView && activeT3Origin && (
                        <button
                          type="button"
                          className="obs-inline-link"
                          title={`由 T3 Code 编排发起：${
                            activeT3Origin.t3_title ||
                            activeT3Origin.t3_thread_id ||
                            "查看编排树"
                          }`}
                          onClick={() => handleJumpToT3Origin(activeT3Origin)}
                          style={{
                            color: "#67e8f9",
                            fontSize: 11.5,
                            flexShrink: 0,
                          }}
                        >
                          <SourceIcon source="t3" size={11.5} />
                          <span>编排树</span>
                          <ChevronRight size={11} strokeWidth={1.6} />
                        </button>
                      )}

                      {subagentCount > 0 && (
                        <span
                          className="tcer-num"
                          style={{
                            display: "inline-flex",
                            alignItems: "center",
                            gap: 3,
                            fontSize: 11.5,
                            color: "var(--fg-muted)",
                            flexShrink: 0,
                          }}
                          title={`已自动折叠并入 ${subagentCount} 个子代理会话${
                            killedSubagentCount > 0
                              ? `（含废弃执行体 ${killedSubagentCount} 个）`
                              : ""
                          }`}
                        >
                          <GitFork size={11} />
                          <span>{subagentCount}</span>
                        </span>
                      )}
                    </>
                  ) : (
                    <span style={{ color: "var(--fg-muted)", fontSize: 13 }}>
                      {noSourceProjects
                        ? emptySourceTitle
                        : analyzing
                          ? "正在解析会话…"
                          : "请选择项目"}
                    </span>
                  )}
                </div>

                {/* Right Topbar: Flat Tabs + Quiet Live Dot + Inspector Toggle + More */}
                <div
                  style={{
                    display: "flex",
                    alignItems: "center",
                    gap: 8,
                    flexShrink: 0,
                  }}
                >
                  {analysis && activeEnvelope && (
                    <SegmentedTabs
                      tabs={stageTabs}
                      active={stageTab}
                      onChange={(id) => setStageTab(id)}
                    />
                  )}

                  {analysis && (
                    <div
                      style={{ display: "flex", alignItems: "center", gap: 3 }}
                    >
                      <button
                        type="button"
                        className={`live-pulse-btn ${liveWatch ? "active" : ""} ${
                          liveWatch && liveSyncedPulse ? "synced" : ""
                        }`}
                        title={
                          liveWatch
                            ? `实时跟随已开启${
                                lastLiveSyncTime
                                  ? `（最近同步 ${lastLiveSyncTime}）`
                                  : ""
                              }，点击暂停`
                            : "实时跟随已暂停，点击开启"
                        }
                        onClick={toggleLiveWatch}
                      >
                        <span className="live-dot" />
                        {!liveWatch ? <span>已暂停</span> : null}
                      </button>

                      {stageTab === "overview" && (
                        <button
                          type="button"
                          className={`icon-btn ${
                            showTelemetryInspector || inspectedTarget
                              ? "active"
                              : ""
                          }`}
                          title={
                            showTelemetryInspector
                              ? "收起右侧遥测检视栏"
                              : "展开右侧遥测检视栏"
                          }
                          onClick={() => {
                            if (inspectedTarget) {
                              setInspectedTarget(null);
                            } else {
                              setShowTelemetryInspector((v) => !v);
                            }
                          }}
                        >
                          <PanelRight size={15.5} strokeWidth={1.65} />
                        </button>
                      )}
                    </div>
                  )}

                  {appWindow && (
                    <div className="t3-win-controls">
                      <button
                        type="button"
                        className="t3-win-btn"
                        title="最小化"
                        onClick={() => appWindow.minimize().catch(() => {})}
                      >
                        <Minus size={14} strokeWidth={1.5} />
                      </button>
                      <button
                        type="button"
                        className="t3-win-btn"
                        title={windowMaximized ? "还原" : "最大化"}
                        onClick={() =>
                          appWindow.toggleMaximize().catch(() => {})
                        }
                      >
                        {windowMaximized ? (
                          <Copy size={11.5} strokeWidth={1.5} />
                        ) : (
                          <Square size={11.5} strokeWidth={1.5} />
                        )}
                      </button>
                      <button
                        type="button"
                        className="t3-win-btn t3-win-btn-close"
                        title="关闭"
                        onClick={() => appWindow.close().catch(() => {})}
                      >
                        <X size={14} strokeWidth={1.5} />
                      </button>
                    </div>
                  )}
                </div>
              </header>

              {/* Stage Content */}
              <div className="wb-stage">
                <ErrorBoundary
                  resetKey={`${route}:${activeWorkspaceKey}:${stageTab}:${selectedSessionIdx}`}
                >
                  {analyzeError && (
                    <div
                      className="card"
                      style={{
                        borderColor: "rgba(239,68,68,0.45)",
                        color: "#fca5a5",
                        marginBottom: 14,
                      }}
                    >
                      {analyzeError}
                    </div>
                  )}

                  {noSourceProjects ? (
                    <EmptyState
                      title={emptySourceTitle}
                      description="请确认此来源已在本机生成会话记录，也可以切换到其他来源。"
                      action={
                        <button type="button" className="btn btn-sm btn-primary"
                          onClick={() => refreshProjects(activeSource)}>
                          重新扫描
                        </button>
                      }
                    />
                  ) : !analysis || !activeEnvelope ? (
                    <EmptyState
                      title={
                        analyzing
                          ? "正在解析本地会话…"
                          : timeWindowSinceMs !== null &&
                              timeMatchedWorkspaces.length === 0
                            ? "当前时间范围内暂无活跃项目"
                            : "在左侧选择一个项目"
                      }
                      description={
                        !analyzing &&
                        timeWindowSinceMs !== null &&
                        timeMatchedWorkspaces.length === 0
                          ? "可切换 7天 / 30天 或查看全部时间范围以浏览历史项目"
                          : undefined
                      }
                      action={
                        !analyzing &&
                        timeWindowSinceMs !== null &&
                        timeMatchedWorkspaces.length === 0 ? (
                          <button
                            type="button"
                            className="btn btn-sm btn-primary"
                            onClick={() => applyQuickRange("all")}
                          >
                            查看全部时间
                          </button>
                        ) : undefined
                      }
                    />
                  ) : (
                    <>
                      {stageTab === "orchestration_dag" && (
                        <Suspense
                          fallback={
                            <div className="card" style={{ padding: 24 }}>
                              正在加载编排工作台…
                            </div>
                          }
                        >
                          <OrchestrationFlowBoard
                            project={analysis}
                            activeEnvelope={activeEnvelope}
                            selectedSessionIdx={selectedSessionIdx}
                            onSelectSession={(idx) => setSelectedSessionIdx(idx)}
                            onJumpToNative={handleJumpToNative}
                          />
                        </Suspense>
                      )}

                      {stageTab === "overview" && (
                        <ObservatoryOverview
                          project={analysis}
                          activeEnvelope={activeEnvelope}
                          schema={bootstrap.schema}
                          isAggregate={selectedSessionIdx === null}
                          activeSessionOrigIdx={selectedSessionIdx}
                          showTelemetryInspector={showTelemetryInspector}
                          inspectedTarget={inspectedTarget}
                          onInspectTarget={setInspectedTarget}
                          dockedInspectorSlot={
                            inspectedTarget &&
                            analysis.sessions[inspectedTarget.sessionOrigIdx] ? (
                              <DockedTurnInspector
                                sessionEnvelope={
                                  analysis.sessions[
                                    inspectedTarget.sessionOrigIdx
                                  ]
                                }
                                sessionOrigIdx={inspectedTarget.sessionOrigIdx}
                                totalSessions={analysis.sessions.length}
                                turnZeroIdx={inspectedTarget.turnZeroIdx}
                                onChangeTurn={(nextTurnZero) =>
                                  setInspectedTarget((prev) =>
                                    prev
                                      ? { ...prev, turnZeroIdx: nextTurnZero }
                                      : null,
                                  )
                                }
                                onStepSession={(delta) => {
                                  setInspectedTarget((prev) => {
                                    if (!prev || analysis.sessions.length === 0)
                                      return prev;
                                    const nextS = Math.max(
                                      0,
                                      Math.min(
                                        analysis.sessions.length - 1,
                                        prev.sessionOrigIdx + delta,
                                      ),
                                    );
                                    if (selectedSessionIdx !== null) {
                                      setSelectedSessionIdx(nextS);
                                    }
                                    return {
                                      sessionOrigIdx: nextS,
                                      turnZeroIdx: 0,
                                    };
                                  });
                                }}
                                onOpenFullTranscript={(sIdx, tZero) => {
                                  const env = analysis.sessions[sIdx];
                                  setSelectedSessionIdx(sIdx);
                                  setInspectedTarget(null);
                                  if (env) {
                                    jumpToTranscriptTurn(env, tZero, true);
                                  } else {
                                    setStageTab("transcript");
                                  }
                                }}
                                onClose={() => setInspectedTarget(null)}
                              />
                            ) : null
                          }
                          onSelectSession={(idx) => {
                            setSelectedSessionIdx(idx);
                            if (
                              inspectedTarget &&
                              inspectedTarget.sessionOrigIdx !== idx
                            ) {
                              setInspectedTarget(null);
                            }
                          }}
                          onOpenTranscript={(idx) => {
                            setSelectedSessionIdx(idx);
                            setInspectedTarget(null);
                            setStageTab("transcript");
                          }}
                          onJumpTurn={(t) => {
                            if (selectedSessionIdx !== null) {
                              jumpToTranscriptTurn(activeEnvelope, t);
                            }
                          }}
                          onJumpUserTurn={(oneBasedTurn) => {
                            if (selectedSessionIdx !== null) {
                              jumpToTranscriptTurn(
                                activeEnvelope,
                                Math.max(0, oneBasedTurn - 1),
                                true,
                              );
                            }
                          }}
                          onOpenModels={() => setStageTab("models")}
                          onOpenInsights={() => setStageTab("insights")}
                          onJumpT3Origin={(origin) =>
                            handleJumpToT3Origin(origin)
                          }
                          drillDownFilter={drillDownFilter}
                          onClearDrillDown={() => setDrillDownFilter(null)}
                          contextAnatomy={
                            selectedSessionIdx !== null ? contextAnatomy : null
                          }
                          externalModelFilter={pendingModelFilter}
                          onConsumeExternalModelFilter={() =>
                            setPendingModelFilter(null)
                          }
                        />
                      )}

                      {stageTab === "models" && (
                        <ModelComparisonGrid
                          schema={bootstrap.schema}
                          models={analysis.models}
                          modelSwitchStats={analysis.model_switch_stats}
                          modelTransitions={analyticsTransitions}
                          crossSourceModels={
                            analysis.cross_source_models as CrossSourceModelRow[]
                          }
                          activeSessionModels={
                            selectedSessionIdx !== null
                              ? activeEnvelope.report.usage.models
                              : undefined
                          }
                          onSelectModel={(modelId) => {
                            setPendingModelFilter(modelId);
                            setSelectedSessionIdx(null);
                            setStageTab("overview");
                            notifyToast(
                              `已按模型筛选：${prettyShortModel(modelId) || modelId}`,
                              "info",
                            );
                          }}
                        />
                      )}

                      {stageTab === "timeline" && (
                        <div
                          style={{
                            display: "flex",
                            flexDirection: "column",
                            gap: 16,
                          }}
                        >
                          {selectedSessionIdx === null ? (
                            /* Project Aggregate Timeline: Chronological Cost & TCER Evolution + Scatter Quadrant + Correlation + Activity Rhythm */
                            <>
                              <div
                                style={{
                                  display: "grid",
                                  gridTemplateColumns:
                                    "repeat(auto-fit, minmax(380px, 1fr))",
                                  gap: 14,
                                }}
                              >
                                <SessionTrendChart
                                  title={meteredChronoSessions.length === chronoSessions.length
                                    ? "各会话成本演进"
                                    : "各会话成本演进（已排除未计量会话）"}
                                  unit="USD"
                                  color="#f59e0b"
                                  points={meteredChronoSessions.map((c, seqIdx) => ({
                                    label: fmtAxisDateLabel(c.ts, seqIdx),
                                    title: c.title,
                                    value: c.env.report.cost,
                                    sub: `${fmtShortSessionTime(c.ts)}  净增 ${netLinesText(c.env)}`,
                                    marker: c.hasAnomaly ? "error" : null,
                                  }))}
                                  onSelectIndex={(chartIdx) => {
                                    const hit = meteredChronoSessions[chartIdx];
                                    if (hit) {
                                      setSelectedSessionIdx(hit.origIdx);
                                    }
                                  }}
                                />

                                <SessionTrendChart
                                  title="各会话 TCER 效率演进"
                                  unit="行/MT"
                                  color="#eab308"
                                  points={validTcerChronoSessions.map(
                                    (c, seqIdx) => ({
                                      label: fmtAxisDateLabel(c.ts, seqIdx),
                                      title: c.title,
                                      value: c.env.report.tcer ?? 0,
                                      sub: `${meteredText(c.env, "cost")}  净增 ${netLinesText(c.env)}`,
                                      marker: c.hasAnomaly ? "error" : null,
                                    }),
                                  )}
                                  onSelectIndex={(chartIdx) => {
                                    const hit =
                                      validTcerChronoSessions[chartIdx];
                                    if (hit) {
                                      setSelectedSessionIdx(hit.origIdx);
                                    }
                                  }}
                                />
                              </div>

                              <BubbleScatterChart
                                title="成本 vs TCER 投入产出象限（气泡大小 = 总 Token，点击定位会话）"
                                xLabel="成本 ($)"
                                yLabel="TCER (行/MT)"
                                points={validTcerChronoSessions.map((c) => ({
                                  x: c.env.report.cost,
                                  y: c.env.report.tcer ?? 0,
                                  tokens: c.totTok,
                                  anomaly: c.hasAnomaly,
                                  label: c.title,
                                  sub: `${fmtShortSessionTime(c.ts)}  净增 ${netLinesText(c.env)}`,
                                }))}
                                onSelectPoint={(ptIdx) => {
                                  const hit = validTcerChronoSessions[ptIdx];
                                  if (hit) {
                                    setSelectedSessionIdx(hit.origIdx);
                                  }
                                }}
                              />

                              <CorrelationMatrixChart
                                sessions={analysis.sessions}
                                onSelectSession={(origIdx) =>
                                  setSelectedSessionIdx(origIdx)
                                }
                              />

                              <ActivityRhythmStrip
                                overview={analysis.activity_overview}
                                sessions={analysis.sessions}
                                title="项目活动节律与产出规模分布"
                              />
                            </>
                          ) : (
                            /* Single-Session Timeline: Turn-by-Turn Token Stack + Compaction Flags + Click-to-Transcript */
                            <>
                              <div
                                className="card"
                                style={{
                                  padding: "10px 14px",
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
                                  <button
                                    type="button"
                                    className="btn btn-sm"
                                    onClick={() => setSelectedSessionIdx(null)}
                                  >
                                    <ArrowLeft size={12} />
                                    <span>返回项目全量趋势</span>
                                  </button>
                                  <span
                                    style={{
                                      fontSize: 12.5,
                                      fontWeight: 600,
                                      color: "var(--fg-primary)",
                                    }}
                                  >
                                    {activeEnvelope.report.meta.title ||
                                      activeEnvelope.report.meta.session_id ||
                                      `会话 #${selectedSessionIdx + 1}`}
                                  </span>
                                  {statusDomModel && (
                                    <span
                                      style={{
                                        display: "inline-flex",
                                        alignItems: "center",
                                        gap: 5,
                                        fontSize: 11.5,
                                        color: "var(--fg-secondary)",
                                      }}
                                    >
                                      <VendorIcon
                                        model={statusDomModel}
                                        size={13}
                                      />
                                      <span>
                                        {prettyShortModel(statusDomModel)}
                                      </span>
                                    </span>
                                  )}
                                  <span
                                    className="tcer-num"
                                    style={{
                                      fontSize: 11.5,
                                      color: "var(--fg-muted)",
                                    }}
                                  >
                                    共{" "}
                                    {
                                      activeEnvelope.report.usage.turn_stats
                                        .length
                                    }{" "}
                                    个请求回合（点击任意柱体直达对应对话回合）
                                  </span>
                                </div>

                                <button
                                  type="button"
                                  className="btn btn-sm btn-primary"
                                  onClick={() => setStageTab("transcript")}
                                >
                                  <MessageSquare size={12} />
                                  <span>阅读完整对话</span>
                                </button>
                              </div>

                              <TurnTimelineChart
                                turns={activeEnvelope.report.usage.turn_stats}
                                compactionTurns={
                                  activeEnvelope.report.usage.compaction_turns
                                }
                                onSelectTurn={(t) => {
                                  jumpToTranscriptTurn(activeEnvelope, t);
                                }}
                              />

                              {activeEnvelope.report.usage.turn_stats.length >=
                                2 && (
                                <MultiSeriesLineChart
                                  title="逐回合上下文窗口负载与输出演进"
                                  points={activeEnvelope.report.usage.turn_stats.map(
                                    (ts) => {
                                      const promptTok =
                                        ts.cache_read +
                                        ts.cache_write +
                                        ts.input_tokens;
                                      const isComp =
                                        activeEnvelope.report.usage.compaction_turns.includes(
                                          ts.turn,
                                        );
                                      return {
                                        xLabel: `#${ts.turn + 1}`,
                                        title: `请求回合 #${ts.turn + 1}${
                                          ts.user_turn !== null
                                            ? ` (U${ts.user_turn})`
                                            : ""
                                        }`,
                                        subtitle: ts.model
                                          ? prettyShortModel(ts.model)
                                          : undefined,
                                        y1: promptTok,
                                        y2: ts.output_tokens,
                                        marker: isComp
                                          ? "compaction"
                                          : ts.errors > 0
                                            ? "error"
                                            : null,
                                      };
                                    },
                                  )}
                                  primary={{
                                    label: "上下文输入总量",
                                    color: "#3b82f6",
                                    unit: "tok",
                                    format: compactTelemetryNum,
                                  }}
                                  secondary={{
                                    label: "单轮生成输出",
                                    color: "#38bdf8",
                                    unit: "tok",
                                    format: compactTelemetryNum,
                                  }}
                                  onSelectIndex={(idx) => {
                                    const hit =
                                      activeEnvelope.report.usage.turn_stats[
                                        idx
                                      ];
                                    if (hit) {
                                      jumpToTranscriptTurn(
                                        activeEnvelope,
                                        hit.turn,
                                      );
                                    }
                                  }}
                                />
                              )}
                            </>
                          )}
                        </div>
                      )}

                      {stageTab === "transcript" && (
                        <>
                          {selectedSessionIdx === null &&
                          analysis.sessions.length > 0 ? (
                            <div className="card">
                              <div
                                style={{
                                  marginBottom: 10,
                                  fontWeight: 600,
                                  fontSize: 13,
                                  color: "var(--fg-secondary)",
                                }}
                              >
                                选择会话查看对话与改动
                              </div>
                              <div
                                style={{
                                  display: "flex",
                                  flexDirection: "column",
                                  gap: 5,
                                }}
                              >
                                {analysis.sessions.map((s, idx) => {
                                  const dm = dominantModelId(
                                    s.report.usage.models,
                                    s.report.usage.per_model,
                                  );
                                  return (
                                    <button
                                      key={idx}
                                      type="button"
                                      className="tree-item"
                                      style={{
                                        border:
                                          "1px solid var(--border-subtle)",
                                        padding: "8px 12px",
                                      }}
                                      onClick={() => setSelectedSessionIdx(idx)}
                                    >
                                      <span
                                        style={{
                                          display: "inline-flex",
                                          alignItems: "center",
                                          gap: 8,
                                          minWidth: 0,
                                          overflow: "hidden",
                                        }}
                                      >
                                        {(analysis.active_sources?.length ??
                                          0) > 1 && (
                                          <SourceIcon
                                            source={String(
                                              s.report.meta.source,
                                            )}
                                            size={13}
                                            title={sourceDisplayName(
                                              String(s.report.meta.source),
                                            )}
                                          />
                                        )}
                                        {dm && (
                                          <VendorIcon model={dm} size={14} />
                                        )}
                                        <span
                                          style={{
                                            overflow: "hidden",
                                            textOverflow: "ellipsis",
                                            whiteSpace: "nowrap",
                                          }}
                                        >
                                          {s.report.meta.title ||
                                            s.report.meta.session_id ||
                                            `会话 #${idx + 1}`}
                                        </span>
                                      </span>
                                      <span
                                        className="tcer-num"
                                        style={{
                                          display: "inline-flex",
                                          alignItems: "center",
                                          gap: 12,
                                          flexShrink: 0,
                                        }}
                                      >
                                        <span
                                          style={{ color: "var(--metric-cost)" }}
                                        >
                                          {sessionCostText(s).text}
                                        </span>
                                        <span
                                          style={{
                                            color: "var(--fg-secondary)",
                                          }}
                                        >
                                          {netLinesText(s)}
                                        </span>
                                      </span>
                                    </button>
                                  );
                                })}
                              </div>
                            </div>
                          ) : (
                            <TranscriptReader
                              key={sessionMarkKey(activeEnvelope.report.meta)}
                              source={String(activeEnvelope.report.meta.source)}
                              path={activeEnvelope.report.meta.path}
                              sessionId={activeEnvelope.report.meta.session_id}
                              jump={transcriptJump?.session === sessionMarkKey(activeEnvelope.report.meta)
                                ? transcriptJump : null}
                              onJumpConsumed={consumeTranscriptJump}
                            />
                          )}
                        </>
                      )}

                      {stageTab === "insights" && (
                        <InsightsPanel
                          project={analysis}
                          activeEnvelope={activeEnvelope}
                          isAggregate={selectedSessionIdx === null}
                          schema={bootstrap.schema}
                          onSelectSession={(idx, openTranscript) => {
                            setSelectedSessionIdx(idx);
                            setStageTab(
                              openTranscript ? "transcript" : "overview",
                            );
                          }}
                          onDrillDownSessions={(indices, label) => {
                            setDrillDownFilter({ indices, label });
                            setSelectedSessionIdx(null);
                            setStageTab("overview");
                          }}
                        />
                      )}

                      {stageTab === "semantics" && (
                        <SemanticsAndDynamicsPanel
                          sessionIndex={selectedSessionIdx}
                          initialLlmPrefs={bootstrap.llm_prefs}
                          initialTypesafeUsage={bootstrap.typesafe_usage}
                          initialTypesafeCost={bootstrap.typesafe_cost_usd}
                          project={analysis}
                          activeEnvelope={activeEnvelope}
                          onSelectTurn={(t) => {
                            if (selectedSessionIdx !== null) {
                              jumpToTranscriptTurn(
                                activeEnvelope,
                                Math.max(0, t - 1),
                                false,
                              );
                            }
                          }}
                        />
                      )}
                    </>
                  )}
                </ErrorBoundary>
              </div>
            </>
          ) : (
            <>
              <header
                className="wb-topbar"
                data-tauri-drag-region
                onDoubleClick={(e) => {
                  if ((e.target as Element).closest("button")) return;
                  appWindow?.toggleMaximize().catch(() => {});
                }}
              >
                <div
                  data-tauri-drag-region
                  style={{ display: "flex", alignItems: "center", gap: 8, flex: 1 }}
                >
                  {sidebarCollapsed && (
                    <button
                      type="button"
                      className="icon-btn"
                      title="展开左侧目录栏 (Ctrl+B)"
                      onClick={toggleSidebarCollapsed}
                    >
                      <PanelLeftOpen size={14} strokeWidth={1.6} />
                    </button>
                  )}
                  <span style={{ fontSize: 13.5, fontWeight: 600 }}>
                    {route === "rollup"
                      ? "项目聚合"
                      : route === "termbase"
                        ? "术语库"
                        : route === "artifacts"
                          ? "会话产物"
                          : "工作周报"}
                  </span>
                </div>
                {appWindow && (
                  <div className="t3-win-controls">
                    <button
                      type="button"
                      className="t3-win-btn"
                      title="最小化"
                      onClick={() => appWindow.minimize().catch(() => {})}
                    >
                      <Minus size={14} strokeWidth={1.5} />
                    </button>
                    <button
                      type="button"
                      className="t3-win-btn"
                      title={windowMaximized ? "还原" : "最大化"}
                      onClick={() => appWindow.toggleMaximize().catch(() => {})}
                    >
                      {windowMaximized ? (
                        <Copy size={11.5} strokeWidth={1.5} />
                      ) : (
                        <Square size={11.5} strokeWidth={1.5} />
                      )}
                    </button>
                    <button
                      type="button"
                      className="t3-win-btn t3-win-btn-close"
                      title="关闭"
                      onClick={() => appWindow.close().catch(() => {})}
                    >
                      <X size={14} strokeWidth={1.5} />
                    </button>
                  </div>
                )}
              </header>
              <div className="wb-stage">
                <ErrorBoundary resetKey={route}>
                  <Suspense
                    fallback={
                      <div className="card" style={{ padding: 24 }}>
                        正在加载视图模块…
                      </div>
                    }
                  >
                    {route === "rollup" && (
                      <RealProjectsView
                        since={since}
                        until={until}
                        onOpenProject={handleOpenProjectFromRollup}
                        onClearDateFilter={() => applyQuickRange("all")}
                      />
                    )}
                    {route === "termbase" && <TermbaseView />}
                    {route === "artifacts" && (
                      <ArtifactsView onJumpToSession={handleJumpFromArtifact} />
                    )}
                    {route === "weekly" && (
                      <WeeklyView onOpenProject={handleOpenProjectFromRollup} />
                    )}
                  </Suspense>
                </ErrorBoundary>
              </div>
            </>
          )}
        </main>
      </div>

      {/* Global Overlays */}
      <CommandPalette
        open={paletteOpen}
        onClose={() => setPaletteOpen(false)}
        commands={commands}
        onGlobalSearch={handleGlobalSearch}
        onPickWorkspace={handlePickGlobalWorkspace}
        onPickSession={handlePickGlobalSession}
        onOpenSessionTranscript={handleOpenGlobalSessionTranscript}
        onPickFile={handlePickGlobalFile}
        onPreviewTarget={handleSpotlightPreview}
      />

      <ExportModal
        open={exportOpen}
        sessionIndex={selectedSessionIdx}
        onClose={() => setExportOpen(false)}
      />

      <UploadModal
        open={uploadOpen}
        initialConfig={bootstrap.upload_config}
        onClose={() => setUploadOpen(false)}
      />

      <UpdateModal
        open={updateOpen}
        cachedInfo={updateInfo}
        onChecked={setUpdateInfo}
        onClose={() => setUpdateOpen(false)}
      />

      {/* Settings Modal (Typography + General & Tools) */}
      <Modal
        open={settingsOpen}
        title="设置"
        onClose={() => setSettingsOpen(false)}
        large
        footer={
          <>
            {settingsTab === "typography" && (
              <button
                type="button"
                className="btn"
                onClick={() =>
                  updateTypographyPrefs({
                    uiFontId: DEFAULT_UI_FONT_ID,
                    uiFontSize: DEFAULT_UI_FONT_SIZE,
                    monoFontId: DEFAULT_MONO_FONT_ID,
                    monoFontSize: DEFAULT_MONO_FONT_SIZE,
                  })
                }
              >
                恢复默认
              </button>
            )}
            <button
              type="button"
              className="btn btn-primary"
              onClick={() => setSettingsOpen(false)}
            >
              完成
            </button>
          </>
        }
      >
        <div style={{ display: "flex", flexDirection: "column", gap: 16 }}>
          <div style={{ display: "flex", alignItems: "center", justifyContent: "space-between", gap: 12, flexWrap: "wrap" }}>
            <SegmentedTabs<"typography" | "general">
              active={settingsTab}
              onChange={setSettingsTab}
              tabs={[
                { id: "typography", label: "字体排版" },
                { id: "general", label: "通用与工具" },
              ]}
            />
            <span
              className="tcer-num"
              style={{
                display: "inline-flex",
                alignItems: "center",
                gap: 6,
                fontSize: 12,
                color: "var(--fg-muted)",
              }}
            >
              <ShieldCheck size={13} style={{ color: "#4ade80" }} />
              <span>纯离线计量</span>
              <span>v{bootstrap.version}</span>
            </span>
          </div>

          {settingsTab === "typography" ? (
        <div className="t3-settings-stack">
          <div className="t3-settings-block">
            <div className="t3-settings-row">
              <div>
                <div className="t3-settings-title">界面字体</div>
                <div className="t3-settings-desc">代码块和终端以外的界面。</div>
              </div>
              <div className="t3-settings-controls">
                <select
                  className="t3-settings-select"
                  value={uiFontId}
                  onChange={(e) =>
                    updateTypographyPrefs({ uiFontId: e.target.value })
                  }
                >
                  {UI_FONT_OPTIONS.map((opt) => (
                    <option key={opt.id} value={opt.id}>
                      {opt.label}
                    </option>
                  ))}
                </select>
                <select
                  className="t3-settings-select tcer-num"
                  value={uiFontSize}
                  onChange={(e) =>
                    updateTypographyPrefs({
                      uiFontSize: Number(e.target.value),
                    })
                  }
                >
                  {UI_FONT_SIZES.map((sz) => (
                    <option key={sz} value={sz}>
                      {sz} px
                    </option>
                  ))}
                </select>
              </div>
            </div>

            <div
              className="t3-font-preview"
              style={{
                fontFamily:
                  UI_FONT_OPTIONS.find((o) => o.id === uiFontId)?.css ??
                  UI_FONT_OPTIONS[0].css,
                fontSize: `${uiFontSize}px`,
              }}
            >
              在 <span style={{ color: "#67e8f9" }}>ObservatoryOverview.tsx</span>{" "}
              与 <span style={{ color: "#c4b5fd" }}>projectDisplay.ts</span>{" "}
              完成跨源会话对账，今天累计实测 12 场会话，缓存命中率 91.4%。
            </div>
          </div>

          <div className="t3-settings-block">
            <div className="t3-settings-row">
              <div>
                <div className="t3-settings-title">等宽字体</div>
                <div className="t3-settings-desc">
                  代码块、差异、文件预览和终端。
                </div>
              </div>
              <div className="t3-settings-controls">
                <select
                  className="t3-settings-select"
                  value={monoFontId}
                  onChange={(e) =>
                    updateTypographyPrefs({ monoFontId: e.target.value })
                  }
                >
                  {MONO_FONT_OPTIONS.map((opt) => (
                    <option key={opt.id} value={opt.id}>
                      {opt.label}
                    </option>
                  ))}
                </select>
                <select
                  className="t3-settings-select tcer-num"
                  value={monoFontSize}
                  onChange={(e) =>
                    updateTypographyPrefs({
                      monoFontSize: Number(e.target.value),
                    })
                  }
                >
                  {MONO_FONT_SIZES.map((sz) => (
                    <option key={sz} value={sz}>
                      {sz} px
                    </option>
                  ))}
                </select>
              </div>
            </div>

            <div
              className="t3-diff-preview"
              style={{
                fontFamily:
                  MONO_FONT_OPTIONS.find((o) => o.id === monoFontId)?.css ??
                  MONO_FONT_OPTIONS[0].css,
                fontSize: `${monoFontSize}px`,
              }}
            >
              <div className="t3-diff-preview-head">
                <span>src/formatMetric.ts</span>
                <span className="tcer-num" style={{ display: "inline-flex", gap: 6 }}>
                  <span style={{ color: "#f87171" }}>-1</span>
                  <span style={{ color: "#4ade80" }}>+1</span>
                </span>
              </div>
              <div className="t3-diff-preview-body">
                <div className="t3-diff-preview-line">
                  <span style={{ color: "var(--fg-muted)", width: 16, textAlign: "right" }}>1</span>
                  <span>{"export function formatCost(usd: number) {"}</span>
                </div>
                <div className="t3-diff-preview-line del">
                  <span style={{ color: "#f87171", width: 16, textAlign: "right" }}>2</span>
                  <span>{"  return `$${usd.toFixed(4)}`;"}</span>
                </div>
                <div className="t3-diff-preview-line add">
                  <span style={{ color: "#4ade80", width: 16, textAlign: "right" }}>2</span>
                  <span>{"  return usd < 1 ? `$${usd.toFixed(3)}` : `$${usd.toFixed(2)}`; // 0O 1lI"}</span>
                </div>
                <div className="t3-diff-preview-line">
                  <span style={{ color: "var(--fg-muted)", width: 16, textAlign: "right" }}>3</span>
                  <span>{"}"}</span>
                </div>
              </div>
            </div>
          </div>
        </div>
          ) : (
            <div style={{ display: "flex", flexDirection: "column", gap: 10 }}>
              <div className="t3-settings-tool-row">
                <div className="t3-settings-tool-left">
                  <span className="t3-settings-tool-icon">
                    <CloudUpload size={15} />
                  </span>
                  <div>
                    <div className="t3-settings-title">团队服务端上传</div>
                    <div className="t3-settings-desc">
                      可选外发至内部团队看板，每次上传前强制展示明文载荷确认。
                    </div>
                  </div>
                </div>
                <button
                  type="button"
                  className="btn btn-sm"
                  onClick={() => {
                    setSettingsOpen(false);
                    setUploadOpen(true);
                  }}
                >
                  打开上传
                </button>
              </div>

              <div className="t3-settings-tool-row">
                <div className="t3-settings-tool-left">
                  <span className="t3-settings-tool-icon">
                    <Keyboard size={15} />
                  </span>
                  <div>
                    <div className="t3-settings-title">快捷键速查</div>
                    <div className="t3-settings-desc">
                      查看全局搜索、目录折叠、会话步进与舞台切换快捷键。
                    </div>
                  </div>
                </div>
                <button
                  type="button"
                  className="btn btn-sm"
                  onClick={() => {
                    setSettingsOpen(false);
                    setShortcutsOpen(true);
                  }}
                >
                  查看速查
                </button>
              </div>

              <div className="t3-settings-tool-row">
                <div className="t3-settings-tool-left">
                  <span className="t3-settings-tool-icon">
                    <HelpCircle size={15} />
                  </span>
                  <div>
                    <div className="t3-settings-title">计量口径与颜色语义指南</div>
                    <div className="t3-settings-desc">
                      了解纯白实测真值、琥珀参考基准、缓存净省与双平面去重规则。
                    </div>
                  </div>
                </div>
                <button
                  type="button"
                  className="btn btn-sm"
                  onClick={() => {
                    setSettingsOpen(false);
                    setGuideOpen(true);
                  }}
                >
                  阅读指南
                </button>
              </div>

              {hiddenEntries.length > 0 && (
                <div className="t3-settings-tool-row">
                  <div className="t3-settings-tool-left">
                    <span className="t3-settings-tool-icon">
                      <EyeOff size={15} />
                    </span>
                    <div>
                      <div className="t3-settings-title">
                        已隐藏记录 {hiddenEntries.length} 条
                      </div>
                      <div className="t3-settings-desc">
                        管理或恢复本地隐藏的 T3 编排流记录。
                      </div>
                    </div>
                  </div>
                  <button
                    type="button"
                    className="btn btn-sm"
                    onClick={() => {
                      setSettingsOpen(false);
                      setHiddenDrawerOpen(true);
                    }}
                  >
                    管理隐藏
                  </button>
                </div>
              )}

              {analysis && (
                <div className="t3-settings-tool-row">
                  <div className="t3-settings-tool-left">
                    <span
                      className="t3-settings-tool-icon"
                      style={{ color: "#fca5a5" }}
                    >
                      <Trash2 size={15} />
                    </span>
                    <div>
                      <div className="t3-settings-title">
                        {selectedSessionIdx === null
                          ? isOrchView
                            ? "隐藏当前项目编排流"
                            : "清理当前项目全部会话"
                          : isOrchView
                            ? "隐藏当前编排流"
                            : "通过官方命令清理当前会话"}
                      </div>
                      <div className="t3-settings-desc">
                        优先调用各工具官方清理命令，执行前预览清单并二次确认。
                      </div>
                    </div>
                  </div>
                  <button
                    type="button"
                    className="btn btn-sm"
                    style={{ color: "#fca5a5" }}
                    onClick={() => {
                      setSettingsOpen(false);
                      const projName =
                        analysis.project_ref?.display_name ||
                        analysis.project_hash;
                      if (selectedSessionIdx !== null) {
                        const s = analysis.sessions[selectedSessionIdx];
                        if (s) {
                          setDeleteTarget({
                            open: true,
                            wholeProject: false,
                            identities: [
                              identityFromMeta(s.report.meta, projName),
                            ],
                          });
                        }
                      } else {
                        setDeleteTarget({
                          open: true,
                          wholeProject: true,
                          identities: analysis.sessions.map((s) =>
                            identityFromMeta(s.report.meta, projName),
                          ),
                        });
                      }
                    }}
                  >
                    清理会话
                  </button>
                </div>
              )}
            </div>
          )}
        </div>
      </Modal>

      {/* Keyboard Shortcuts & Power Operations Cheat Sheet Modal */}
      <Modal
        open={shortcutsOpen}
        title="键盘快捷键与高效操作速查"
        onClose={() => setShortcutsOpen(false)}
        large
        footer={
          <button
            type="button"
            className="btn"
            onClick={() => setShortcutsOpen(false)}
          >
            关闭
          </button>
        }
      >
        <div className="shortcut-section-grid">
          <div className="shortcut-card">
            <h4>全局导航与布局</h4>
            <div className="shortcut-row">
              <span>打开全局跨源双栏搜索与实时预览</span>
              <span style={{ display: "inline-flex", gap: 4 }}>
                <Keycap>Ctrl</Keycap>
                <Keycap>K</Keycap>
              </span>
            </div>
            <div className="shortcut-row">
              <span>折叠 / 展开左侧目录栏（全宽画布）</span>
              <span style={{ display: "inline-flex", gap: 4 }}>
                <Keycap>Ctrl</Keycap>
                <Keycap>B</Keycap>
              </span>
            </div>
            <div className="shortcut-row">
              <span>刷新当前本地会话目录</span>
              <Keycap>F5</Keycap>
            </div>
            <div className="shortcut-row">
              <span>唤起本快捷键速查卡片</span>
              <Keycap>?</Keycap>
            </div>
          </div>

          <div className="shortcut-card">
            <h4>侧栏与跨源检索</h4>
            <div className="shortcut-row">
              <span>聚焦项目或会话过滤搜索框</span>
              <span style={{ display: "inline-flex", gap: 4 }}>
                <Keycap>Ctrl</Keycap>
                <Keycap>F</Keycap>
              </span>
            </div>
            <div className="shortcut-row">
              <span>上 / 下快速步进切换会话</span>
              <span style={{ display: "inline-flex", gap: 4 }}>
                <Keycap>Alt</Keycap>
                <Keycap>↑ / ↓</Keycap>
              </span>
            </div>
            <div className="shortcut-row">
              <span>右键项目 / 会话 / 指标 / 回合</span>
              <Keycap>唤起上下文菜单</Keycap>
            </div>
            <div className="shortcut-row">
              <span>点击侧栏图钉或排序按钮</span>
              <Keycap>置顶 / 切体量排序</Keycap>
            </div>
          </div>

          <div className="shortcut-card">
            <h4>舞台页签与深度对比</h4>
            <div className="shortcut-row">
              <span>瞬切舞台子页签（概览 / 模型 / 趋势…）</span>
              <span className="shortcut-keys">
                <Keycap>Alt</Keycap>
                <Keycap>1~7</Keycap>
              </span>
            </div>
            <div className="shortcut-row">
              <span>同屏联动检视窗上下切换回合</span>
              <span className="shortcut-keys">
                <Keycap>J</Keycap>
                <Keycap>K</Keycap>
              </span>
            </div>
            <div className="shortcut-row">
              <span>双会话并排效能与成本曲线对比</span>
              <Keycap>点选两行 A/B</Keycap>
            </div>
            <div className="shortcut-row">
              <span>框选脉搏条或散点图触发归因对比</span>
              <Keycap>拖拽框选</Keycap>
            </div>
          </div>

          <div className="shortcut-card">
            <h4>转录取证与跨页联动</h4>
            <div className="shortcut-row">
              <span>多轨泳道执行火焰图缩放与框选</span>
              <Keycap>Ctrl+滚轮 / 拖拽</Keycap>
            </div>
            <div className="shortcut-row">
              <span>文件树代码审阅与返工版本步进</span>
              <span className="shortcut-keys">
                <Keycap>[</Keycap>
                <Keycap>]</Keycap>
              </span>
            </div>
            <div className="shortcut-row">
              <span>复制代码块或新建/修改补丁</span>
              <Keycap>自动剥离行号</Keycap>
            </div>
            <div className="shortcut-row">
              <span>关闭任意弹窗或检视窗面板</span>
              <Keycap>Esc</Keycap>
            </div>
          </div>
        </div>
      </Modal>

      {/* TCER Metering Semantics & Color Guide Modal */}
      <Modal
        open={guideOpen}
        title="TCER 计量口径与颜色语义指南"
        onClose={() => setGuideOpen(false)}
        large
        footer={
          <button
            type="button"
            className="btn"
            onClick={() => setGuideOpen(false)}
          >
            明白了
          </button>
        }
      >
        <div style={{ display: "flex", flexDirection: "column", gap: 14 }}>
          <div>
            <div
              style={{
                fontSize: 12,
                fontWeight: 600,
                color: "var(--fg-secondary)",
                marginBottom: 8,
              }}
            >
              1. 数值与徽标颜色语义（严格区分实测真值与拟合参考）
            </div>
            <div className="guide-semantic-grid">
              <div className="guide-swatch-card">
                <div className="guide-swatch-head">
                  <span
                    className="guide-swatch-dot"
                    style={{ background: "#f3f4f6" }}
                  />
                  <span style={{ color: "#f3f4f6" }}>纯白真值 (Basic)</span>
                </div>
                <p>
                  100% 来自本地会话原始日志回放的物理实测值（Token、净增代码行、逐模型真实成本、缓存命中率）。拿不准的字段宁可显示「不适用」或「-」，绝不编造。
                </p>
              </div>

              <div className="guide-swatch-card">
                <div className="guide-swatch-head">
                  <span
                    className="guide-swatch-dot"
                    style={{ background: "#eab308" }}
                  />
                  <span style={{ color: "#eab308" }}>琥珀参考 (Compound)</span>
                </div>
                <p>
                  含参考基准或复合比率的效率指标（如 TCER = 每百万计费 Token 净增代码行、效率衰减比），受任务类型（功能创建 / 维护调试 / 探索问答）影响，供横向对照参考。
                </p>
              </div>

              <div className="guide-swatch-card">
                <div className="guide-swatch-head">
                  <span
                    className="guide-swatch-dot"
                    style={{ background: "#10b981" }}
                  />
                  <span style={{ color: "#6ee7b7" }}>反事实缓存净省</span>
                </div>
                <p>
                  对比「假设所有上下文均按无缓存标准输入单价计费」的反事实账单，精确扣除缓存写入溢价（含 1h TTL +60% 溢价）后的真实净省美元金额。
                </p>
              </div>

              <div className="guide-swatch-card">
                <div className="guide-swatch-head">
                  <span
                    className="guide-swatch-dot"
                    style={{ background: "#06b6d4" }}
                  />
                  <span style={{ color: "#67e8f9" }}>双平面强关联去重</span>
                </div>
                <p>
                  编排流（T3 Code）委派本地原生工具执行时，项目聚合与周报通过强会话指纹自动核销重叠 Token 与成本；口径分歧会话（divergent）单列提示，绝不盲扣。
                </p>
              </div>
            </div>
          </div>

          <div
            style={{
              display: "grid",
              gridTemplateColumns: "repeat(auto-fit, minmax(260px, 1fr))",
              gap: 10,
            }}
          >
            <div className="guide-swatch-card">
              <div className="guide-swatch-head">
                <span>2. 纯离线代码产出回放（零 Git 依赖）</span>
              </div>
              <p>
                代码净增行仅由会话内已被成功执行的编辑/写入工具回放计算（报错调用自动剔除）；首次覆盖未知旧文件时标记首写未知并在后续 originalFile 到达时自动回溯修正；子代理成本与产出完整折叠并入父会话。
              </p>
            </div>

            <div className="guide-swatch-card">
              <div className="guide-swatch-head">
                <span>3. 零后台联网与双重外发门禁</span>
              </div>
              <p>
                TCER 启动、多源扫描、实时跟随与离线诊断全程零网络请求。仅当您主动点击「团队上传」或「LLM / Jev 语义解读」时，才会在明文载荷确认框经您二次确认后发起单次请求。
              </p>
            </div>
          </div>
        </div>
      </Modal>

      <DeleteModal
        open={deleteTarget.open}
        projectRef={selectedRef}
        identities={deleteTarget.identities}
        wholeProject={deleteTarget.wholeProject}
        hiddenEntries={hiddenEntries}
        onClose={() => {
          setDeleteTarget((prev) => ({ ...prev, open: false }));
        }}
        onCompleted={(nextHidden) => {
          setHiddenEntries(nextHidden);
          refreshProjects(activeSource, selectedRef);
        }}
      />

      {/* Hidden T3 Entries Restore Drawer */}
      <Drawer
        open={hiddenDrawerOpen}
        title={`已隐藏记录管理 (${hiddenEntries.length})`}
        onClose={() => setHiddenDrawerOpen(false)}
      >
        {hiddenEntries.length === 0 ? (
          <EmptyState title="当前没有已隐藏的记录" />
        ) : (
          <div style={{ display: "flex", flexDirection: "column", gap: 10 }}>
            <div style={{ fontSize: 12, color: "var(--fg-secondary)" }}>
              T3 事件溯源库不支持单条物理删除，以下记录仅在本地 TCER 视图中隐藏，随时可恢复显示。
            </div>
            <div className="data-table-wrap">
              <table className="data-table">
                <thead>
                  <tr>
                    <th>来源</th>
                    <th>标题 / 标识</th>
                    <th>所属项目</th>
                    <th className="num">操作</th>
                  </tr>
                </thead>
                <tbody>
                  {hiddenEntries.map((h) => (
                    <tr key={`${h.source}:${h.key}`}>
                      <td>
                        <SourceBadge source={h.source} />
                      </td>
                      <td>
                        <div style={{ fontWeight: 500 }}>
                          {h.title || h.key}
                        </div>
                        <div
                          className="tcer-mono"
                          style={{ fontSize: 11, color: "var(--fg-muted)" }}
                        >
                          {h.key}
                        </div>
                      </td>
                      <td>{h.project || "-"}</td>
                      <td className="num">
                        <button
                          type="button"
                          className="btn btn-sm btn-subtle-accent"
                          onClick={() => {
                            desktopApi
                              .unhideSession(h.source, h.key)
                              .then((next) => {
                                setHiddenEntries(next);
                                notifyToast("已恢复隐藏记录", "success");
                                refreshProjects(activeSource, selectedRef);
                              })
                              .catch(() => {});
                          }}
                        >
                          恢复显示
                        </button>
                      </td>
                    </tr>
                  ))}
                </tbody>
              </table>
            </div>
          </div>
        )}
      </Drawer>

      <ContextMenuHost />
      <TooltipHost />
      <ToastHost />
    </div>
  );
}

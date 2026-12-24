import React, { useEffect, useMemo, useRef, useState } from "react";
import {
  Activity,
  Archive,
  BookOpen,
  Calendar,
  CloudUpload,
  Command as CommandIcon,
  Download,
  GitBranch,
  Layers,
  RefreshCw,
  ShieldCheck,
  Terminal,
  Trash2,
} from "lucide-react";
import {
  Badge,
  CommandPalette,
  ConceptNotesPanel,
  CorrelationMatrixChart,
  EmptyState,
  ErrorBoundary,
  FeaturedKpiStrip,
  MeteringBadge,
  MetricGrid,
  ModelComparisonGrid,
  PlaneBadge,
  SegmentedTabs,
  SessionTrendChart,
  SourceBadge,
  TurnTimelineChart,
  type AnalyzedProjectDto,
  type CommandItem,
  type ProjectEntryDto,
  type ProjectRef,
  type SessionMeta,
} from "@tcer/ui";
import {
  desktopApi,
  type BootstrapBundleDto,
  type HiddenEntry,
  type NativeSessionTargetDto,
  type SessionIdentity,
} from "./ipc";
import { TranscriptReader } from "./components/TranscriptReader";
import { OrchestrationFlowBoard } from "./components/OrchestrationFlowBoard";
import { RealProjectsView } from "./components/RealProjectsView";
import {
  InsightsPanel,
  SemanticsAndDynamicsPanel,
} from "./components/InsightsAndSemantics";
import {
  ArtifactsView,
  DeleteModal,
  ExportModal,
  TermbaseView,
  UpdateModal,
  UploadModal,
  WeeklyView,
} from "./components/GlobalToolsViews";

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

type QuickRange = "all" | "today" | "7d" | "30d";

function isoDateDaysAgo(daysAgo: number): string {
  const d = new Date(Date.now() - daysAgo * 86_400_000);
  const yyyy = d.getFullYear();
  const mm = String(d.getMonth() + 1).padStart(2, "0");
  const dd = String(d.getDate()).padStart(2, "0");
  return `${yyyy}-${mm}-${dd}`;
}

function routeStatusLabel(
  route: ActivityRoute,
  sourceLabel?: string,
  fallbackSource?: string,
): string {
  switch (route) {
    case "native":
      return `原生执行 (${sourceLabel || fallbackSource || "Claude Code"})`;
    case "orchestration":
      return "编排流 (T3 Code)";
    case "rollup":
      return "项目聚合总览";
    case "termbase":
      return "术语库工作台";
    case "artifacts":
      return "会话产物索引";
    case "weekly":
      return "跨源工作周报";
  }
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

export function App() {
  const [bootstrap, setBootstrap] = useState<BootstrapBundleDto | null>(null);
  const [bootError, setBootError] = useState<string | null>(null);

  const [route, setRoute] = useState<ActivityRoute>("native");
  const [nativeSource, setNativeSource] = useState<string>("claude");
  const [orchSource] = useState<string>("t3");

  const [quickRange, setQuickRange] = useState<QuickRange>("all");
  const [since, setSince] = useState<string>("");
  const [until, setUntil] = useState<string>("");
  const [hideEmptyProjects, setHideEmptyProjects] = useState<boolean>(true);
  const [sidebarQuery, setSidebarQuery] = useState<string>("");
  const [sidebarWidth, setSidebarWidth] = useState<number>(292);
  const [resizingSidebar, setResizingSidebar] = useState<boolean>(false);

  const [projects, setProjects] = useState<ProjectEntryDto[]>([]);
  const [loadingProjects, setLoadingProjects] = useState<boolean>(false);
  const [selectedRef, setSelectedRef] = useState<ProjectRef | null>(null);

  const [analysis, setAnalysis] = useState<AnalyzedProjectDto | null>(null);
  const [analyzing, setAnalyzing] = useState<boolean>(false);
  const [analyzeError, setAnalyzeError] = useState<string | null>(null);

  // `null` = Project Aggregate view; `0..N-1` = individual Session/Flow view
  const [selectedSessionIdx, setSelectedSessionIdx] = useState<number | null>(
    null,
  );
  const [stageTab, setStageTab] = useState<StageTab>("overview");
  const [jumpTurn, setJumpTurn] = useState<number | null>(null);

  // Pending deep-link jump from Orchestration Reconciliation -> Native Harness session
  const pendingJumpRef = useRef<{
    source: string;
    projectRef: ProjectRef;
    sessionId: string;
  } | null>(null);
  const searchInputRef = useRef<HTMLInputElement | null>(null);

  // Modals
  const [paletteOpen, setPaletteOpen] = useState(false);
  const [exportOpen, setExportOpen] = useState(false);
  const [uploadOpen, setUploadOpen] = useState(false);
  const [updateOpen, setUpdateOpen] = useState(false);
  const [deleteTarget, setDeleteTarget] = useState<{
    open: boolean;
    wholeProject: boolean;
    identities: SessionIdentity[];
  }>({ open: false, wholeProject: false, identities: [] });
  const [hiddenEntries, setHiddenEntries] = useState<HiddenEntry[]>([]);

  const activeSource =
    route === "orchestration" ? orchSource : nativeSource;
  const showExplorer = route === "native" || route === "orchestration";

  const applyQuickRange = (r: QuickRange) => {
    setQuickRange(r);
    setUntil("");
    if (r === "all") setSince("");
    else if (r === "today") setSince(isoDateDaysAgo(0));
    else if (r === "7d") setSince(isoDateDaysAgo(7));
    else if (r === "30d") setSince(isoDateDaysAgo(30));
  };

  // 1. Bootstrap initial SSOT schema & local preferences (100% offline)
  useEffect(() => {
    desktopApi
      .getBootstrap()
      .then((b) => {
        setBootstrap(b);
        setHiddenEntries(b.hidden_entries);
        const savedSrc = String(b.ui_prefs.last_source ?? "claude");
        if (b.native_sources.some((s) => s.id === savedSrc)) {
          setNativeSource(savedSrc);
        }
      })
      .catch((err) => setBootError(String(err)));
  }, []);

  // Draggable sidebar splitter
  useEffect(() => {
    if (!resizingSidebar) return;
    const onMove = (e: MouseEvent) => {
      const next = Math.max(236, Math.min(440, e.clientX - 58));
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

  // Global keyboard ergonomics: Ctrl+K Command Palette, Ctrl+F Search, Alt+Up/Down Session Stepping
  useEffect(() => {
    const onKey = (e: KeyboardEvent) => {
      if ((e.ctrlKey || e.metaKey) && e.key.toLowerCase() === "k") {
        e.preventDefault();
        setPaletteOpen((v) => !v);
        return;
      }
      if (
        showExplorer &&
        (e.ctrlKey || e.metaKey) &&
        e.key.toLowerCase() === "f"
      ) {
        if (document.activeElement?.tagName !== "INPUT") {
          e.preventDefault();
          searchInputRef.current?.focus();
        }
        return;
      }
      if (showExplorer && analysis && e.altKey && (e.key === "ArrowDown" || e.key === "ArrowUp")) {
        e.preventDefault();
        const total = analysis.sessions.length;
        if (total === 0) return;
        setSelectedSessionIdx((prev) => {
          if (e.key === "ArrowDown") {
            if (prev === null) return 0;
            return prev + 1 < total ? prev + 1 : null;
          }
          if (prev === null) return total - 1;
          return prev - 1 >= 0 ? prev - 1 : null;
        });
      }
    };
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
  }, [showExplorer, analysis]);

  // 2. Load project cards whenever active source changes in Plane 1 / Plane 2
  const refreshProjects = (srcOverride?: string, keepRef?: ProjectRef | null) => {
    const src = srcOverride ?? activeSource;
    setLoadingProjects(true);
    desktopApi
      .listProjects(src)
      .then((list) => {
        setProjects(list);
        if (keepRef) {
          const matched = list.find(
            (p) =>
              p.project_ref.key === keepRef.key &&
              p.project_ref.source === keepRef.source,
          );
          setSelectedRef(matched ? matched.project_ref : keepRef);
          return;
        }
        const firstNonEmpty =
          list.find((p) => p.has_sessions) ?? list[0] ?? null;
        setSelectedRef(firstNonEmpty ? firstNonEmpty.project_ref : null);
      })
      .catch((err) => setAnalyzeError(String(err)))
      .finally(() => setLoadingProjects(false));
  };

  useEffect(() => {
    if (!bootstrap) return;
    if (route === "native" || route === "orchestration") {
      const pending = pendingJumpRef.current;
      if (pending && pending.source === activeSource && route === "native") {
        refreshProjects(activeSource, pending.projectRef);
      } else {
        refreshProjects(activeSource);
      }
    }
  }, [bootstrap !== null, route, activeSource]);

  // 3. Run Rust parallel project analysis when selectedRef or date range changes
  const runAnalyze = (refToRun: ProjectRef | null) => {
    if (!refToRun) {
      setAnalysis(null);
      return;
    }
    setAnalyzing(true);
    setAnalyzeError(null);
    desktopApi
      .analyzeProject(refToRun, since || undefined, until || undefined)
      .then((res) => {
        setAnalysis(res);
        const pending = pendingJumpRef.current;
        if (pending && pending.source === res.source) {
          const hitIdx = res.sessions.findIndex(
            (s) =>
              s.report.meta.session_id === pending.sessionId ||
              s.report.meta.path.includes(pending.sessionId),
          );
          pendingJumpRef.current = null;
          if (hitIdx >= 0) {
            setSelectedSessionIdx(hitIdx);
            setStageTab("transcript");
            return;
          }
        }
        setSelectedSessionIdx(null);
        if (res.plane === "orchestration_flow" && stageTab === "overview") {
          setStageTab("orchestration_dag");
        } else if (
          res.plane === "native_harness" &&
          stageTab === "orchestration_dag"
        ) {
          setStageTab("overview");
        }
      })
      .catch((err) => {
        const msg = String(err);
        if (!msg.includes("cancelled")) {
          setAnalyzeError(msg);
        }
      })
      .finally(() => setAnalyzing(false));
  };

  useEffect(() => {
    if (selectedRef && (route === "native" || route === "orchestration")) {
      runAnalyze(selectedRef);
    }
  }, [selectedRef, since, until]);

  const handleJumpToNative = (target: NativeSessionTargetDto) => {
    if (!target.found || !target.project_ref) return;
    pendingJumpRef.current = {
      source: target.source,
      projectRef: target.project_ref,
      sessionId: target.session_id,
    };
    const sameRouteAndSource =
      route === "native" && nativeSource === target.source;
    setNativeSource(target.source);
    setRoute("native");
    if (sameRouteAndSource) {
      refreshProjects(target.source, target.project_ref);
    }
  };

  const nonEmptyCount = useMemo(
    () => projects.filter((p) => p.has_sessions).length,
    [projects],
  );

  const filteredProjects = useMemo(() => {
    const q = sidebarQuery.trim().toLowerCase();
    return projects.filter((p) => {
      if (hideEmptyProjects && !p.has_sessions) return false;
      if (!q) return true;
      return (
        p.project_ref.display_name.toLowerCase().includes(q) ||
        p.project_ref.key.toLowerCase().includes(q)
      );
    });
  }, [projects, hideEmptyProjects, sidebarQuery]);

  const activeEnvelope = useMemo(() => {
    if (!analysis) return null;
    if (selectedSessionIdx === null) return analysis.aggregate;
    return analysis.sessions[selectedSessionIdx] ?? analysis.aggregate;
  }, [analysis, selectedSessionIdx]);

  const commands: CommandItem[] = useMemo(() => {
    const list: CommandItem[] = [
      {
        id: "nav-native",
        group: "导航",
        label: "切换至「原生执行」",
        shortcut: "1",
        onRun: () => setRoute("native"),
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
        label: "打开「项目汇总」",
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
    ];
    for (const s of bootstrap?.native_sources ?? []) {
      list.push({
        id: `src-${s.id}`,
        group: "数据源",
        label: `切换数据源：${s.label}`,
        hint: s.subtitle,
        onRun: () => {
          setRoute("native");
          setNativeSource(s.id);
        },
      });
    }
    return list;
  }, [bootstrap]);

  if (bootError) {
    return (
      <div style={{ padding: 40 }}>
        <EmptyState
          title="TCER 启动提示"
          description={bootError}
        />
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
        正在加载本地配置…
      </div>
    );
  }

  const activeSourceLabel =
    bootstrap.native_sources.find((s) => s.id === activeSource)?.label ??
    (activeSource === "t3" ? "T3 Code" : activeSource);

  const stageTabs =
    route === "orchestration"
      ? ([
          { id: "orchestration_dag", label: "调用树与核对" },
          { id: "overview", label: "指标详情" },
          { id: "models", label: "模型对比", badge: analysis?.models.length },
          { id: "timeline", label: "时序分析" },
          { id: "transcript", label: "对话记录" },
          { id: "insights", label: "诊断建议" },
          { id: "semantics", label: "收敛分析" },
        ] as { id: StageTab; label: string; badge?: number }[])
      : ([
          { id: "overview", label: "指标详情" },
          { id: "models", label: "模型对比", badge: analysis?.models.length },
          { id: "timeline", label: "时序分析" },
          { id: "transcript", label: "对话记录" },
          { id: "insights", label: "诊断建议" },
          { id: "semantics", label: "收敛分析" },
        ] as { id: StageTab; label: string; badge?: number }[]);

  return (
    <div className="wb-shell">
      <div className="wb-body">
        {/* Zone 1: Left Activity Bar (Two-Plane First-Class Navigation) */}
        <aside className="wb-activity-bar">
          <div className="wb-activity-logo" title={`TCER v${bootstrap.version}`}>
            <img src="/assets/tcer_logo_64.png" alt="TCER" />
          </div>

          <button
            type="button"
            className={`wb-activity-btn ${route === "native" ? "active" : ""}`}
            title="原生执行器（Claude Code / Codex / OpenCode / Oh My Pi / Pi / Antigravity）"
            onClick={() => setRoute("native")}
          >
            <Terminal size={18} />
            <span>原生执行</span>
          </button>

          <button
            type="button"
            className={`wb-activity-btn orch ${
              route === "orchestration" ? "active orch" : ""
            }`}
            title="编排流（T3 Code 多执行器调用与本地会话核对）"
            onClick={() => {
              setRoute("orchestration");
              setStageTab("orchestration_dag");
            }}
          >
            <GitBranch size={18} />
            <span>编排流</span>
          </button>

          <button
            type="button"
            className={`wb-activity-btn ${route === "rollup" ? "active" : ""}`}
            title="项目聚合：跨工具去重总览"
            onClick={() => setRoute("rollup")}
          >
            <Layers size={18} />
            <span>项目聚合</span>
          </button>

          <div className="wb-activity-divider" />

          <button
            type="button"
            className={`wb-activity-btn ${route === "termbase" ? "active" : ""}`}
            title="术语库管理"
            onClick={() => setRoute("termbase")}
          >
            <BookOpen size={18} />
            <span>术语库</span>
          </button>

          <button
            type="button"
            className={`wb-activity-btn ${route === "artifacts" ? "active" : ""}`}
            title="会话产物浏览"
            onClick={() => setRoute("artifacts")}
          >
            <Archive size={18} />
            <span>产物</span>
          </button>

          <button
            type="button"
            className={`wb-activity-btn ${route === "weekly" ? "active" : ""}`}
            title="工作周报汇总"
            onClick={() => setRoute("weekly")}
          >
            <Calendar size={18} />
            <span>周报</span>
          </button>

          <div style={{ flex: 1 }} />

          <button
            type="button"
            className="wb-activity-btn"
            title="上传至团队服务端"
            onClick={() => setUploadOpen(true)}
          >
            <CloudUpload size={18} />
            <span>上传</span>
          </button>

          <button
            type="button"
            className="wb-activity-btn"
            title="命令面板 (Ctrl+K)"
            onClick={() => setPaletteOpen(true)}
          >
            <CommandIcon size={18} />
            <span>命令</span>
          </button>
        </aside>

        {/* Zone 2: Context Explorer Sidebar (Native Harnesses vs Orchestration Flows) */}
        {showExplorer && (
          <>
            <aside
              className="wb-sidebar"
              style={{ width: sidebarWidth }}
            >
              <div className="wb-sidebar-header">
                <div
                  style={{
                    display: "flex",
                    alignItems: "center",
                    justifyContent: "space-between",
                  }}
                >
                  <PlaneBadge
                    plane={
                      route === "orchestration"
                        ? "orchestration_flow"
                        : "native_harness"
                    }
                  />
                  <button
                    type="button"
                    className="btn btn-sm btn-ghost"
                    title="刷新本地目录"
                    onClick={() => refreshProjects(activeSource, selectedRef)}
                  >
                    <RefreshCw size={13} />
                  </button>
                </div>

                {route === "native" ? (
                  <select
                    className="select"
                    value={nativeSource}
                    onChange={(e) => {
                      const next = e.target.value;
                      setNativeSource(next);
                      desktopApi.saveUiPrefs({ last_source: next }).catch(() => {});
                    }}
                  >
                    {bootstrap.native_sources.map((s) => (
                      <option key={s.id} value={s.id}>
                        {s.label}
                      </option>
                    ))}
                  </select>
                ) : (
                  <div
                    style={{
                      padding: "6px 10px",
                      borderRadius: 6,
                      background: "var(--accent-orch-soft)",
                      border: "1px solid rgba(6, 182, 212, 0.3)",
                      fontSize: 12,
                      color: "#67e8f9",
                      fontWeight: 600,
                    }}
                  >
                    T3 Code
                  </div>
                )}

                <input
                  ref={searchInputRef}
                  type="search"
                  className="input"
                  placeholder={
                    route === "orchestration"
                      ? "搜索编排项目或工作区… (Ctrl+F)"
                      : "搜索项目目录… (Ctrl+F)"
                  }
                  value={sidebarQuery}
                  onChange={(e) => setSidebarQuery(e.target.value)}
                />

                {/* Clean Quick Date Filter Strip (replaces raw browser mm/dd/yyyy boxes) */}
                <div className="pill-strip" title="按会话时间范围过滤">
                  {(
                    [
                      ["all", "全部"],
                      ["today", "今天"],
                      ["7d", "近 7 天"],
                      ["30d", "近 30 天"],
                    ] as [QuickRange, string][]
                  ).map(([id, lbl]) => (
                    <button
                      key={id}
                      type="button"
                      className={`pill-btn ${quickRange === id ? "active" : ""}`}
                      onClick={() => applyQuickRange(id)}
                    >
                      {lbl}
                    </button>
                  ))}
                </div>

                <label
                  style={{
                    display: "inline-flex",
                    alignItems: "center",
                    gap: 6,
                    fontSize: 11.5,
                    color: "var(--fg-secondary)",
                    cursor: "pointer",
                  }}
                >
                  <input
                    type="checkbox"
                    checked={hideEmptyProjects}
                    onChange={(e) => setHideEmptyProjects(e.target.checked)}
                  />
                  隐藏无会话空项目 ({nonEmptyCount}/{projects.length})
                </label>
              </div>

              {/* Project & Session Tree */}
              <div className="wb-sidebar-list">
                {loadingProjects ? (
                  <div
                    style={{
                      padding: 16,
                      fontSize: 12,
                      color: "var(--fg-muted)",
                    }}
                  >
                    正在扫描本地会话目录…
                  </div>
                ) : filteredProjects.length === 0 ? (
                  <div
                    style={{
                      padding: 16,
                      fontSize: 12,
                      color: "var(--fg-muted)",
                    }}
                  >
                    当前筛选条件下暂无非空项目。
                  </div>
                ) : (
                  filteredProjects.map((entry) => {
                    const isSelectedProj =
                      selectedRef?.key === entry.project_ref.key &&
                      selectedRef?.source === entry.project_ref.source;
                    return (
                      <div key={`${entry.project_ref.source}:${entry.project_ref.key}`}>
                        <button
                          type="button"
                          className={`tree-item ${
                            isSelectedProj ? "active" : ""
                          } ${route === "orchestration" ? "orch" : ""} ${
                            !entry.has_sessions ? "empty" : ""
                          }`}
                          title={entry.project_ref.key}
                          onClick={() => setSelectedRef(entry.project_ref)}
                        >
                          <div
                            style={{
                              overflow: "hidden",
                              textOverflow: "ellipsis",
                              whiteSpace: "nowrap",
                              fontWeight: isSelectedProj ? 650 : 500,
                            }}
                          >
                            {entry.project_ref.display_name}
                          </div>
                          {entry.latest_activity_ms && (
                            <span
                              className="tcer-num"
                              style={{ fontSize: 10.5, color: "var(--fg-muted)", flexShrink: 0 }}
                            >
                              {new Date(entry.latest_activity_ms).toLocaleDateString(
                                "zh-CN",
                                { month: "2-digit", day: "2-digit" },
                              )}
                            </span>
                          )}
                        </button>

                        {/* Nested Session / Flow List under Active Project */}
                        {isSelectedProj && analysis && (
                          <div
                            style={{
                              marginLeft: 10,
                              paddingLeft: 8,
                              borderLeft: "1px solid var(--border-subtle)",
                              marginTop: 4,
                              marginBottom: 8,
                              display: "flex",
                              flexDirection: "column",
                              gap: 2,
                            }}
                          >
                            <button
                              type="button"
                              className={`tree-item ${
                                selectedSessionIdx === null ? "active" : ""
                              } ${route === "orchestration" ? "orch" : ""}`}
                              style={{ fontSize: 12, padding: "5px 8px" }}
                              onClick={() => setSelectedSessionIdx(null)}
                            >
                              <span>
                                ★ 项目汇总 ({analysis.n_sessions}{" "}
                                {route === "orchestration" ? "条编排流" : "个会话"})
                              </span>
                              <span
                                className="tcer-num"
                                style={{
                                  fontSize: 11,
                                  color: "var(--metric-cost)",
                                  fontWeight: 600,
                                }}
                              >
                                ${analysis.aggregate.report.cost.toFixed(2)}
                              </span>
                            </button>

                            {analysis.sessions.map((sEnv, idx) => {
                              const m = sEnv.report.meta;
                              const title =
                                m.title ||
                                m.session_id?.slice(0, 12) ||
                                `#${idx + 1}`;
                              return (
                                <button
                                  key={`${m.path}-${m.session_id ?? idx}`}
                                  type="button"
                                  className={`tree-item ${
                                    selectedSessionIdx === idx ? "active" : ""
                                  } ${route === "orchestration" ? "orch" : ""}`}
                                  style={{ fontSize: 11.5, padding: "5px 8px" }}
                                  onClick={() => setSelectedSessionIdx(idx)}
                                >
                                  <span
                                    style={{
                                      overflow: "hidden",
                                      textOverflow: "ellipsis",
                                      whiteSpace: "nowrap",
                                    }}
                                    title={title}
                                  >
                                    {title}
                                  </span>
                                  <span
                                    className="tcer-num"
                                    style={{
                                      fontSize: 10.5,
                                      color: "var(--metric-cost)",
                                      opacity: 0.9,
                                      flexShrink: 0,
                                    }}
                                  >
                                    ${sEnv.report.cost.toFixed(2)}
                                  </span>
                                </button>
                              );
                            })}
                          </div>
                        )}
                      </div>
                    );
                  })
                )}
              </div>
            </aside>

            <div
              className={`wb-resizer ${resizingSidebar ? "dragging" : ""}`}
              title="拖拽调节侧栏宽度（双击恢复默认）"
              onMouseDown={() => setResizingSidebar(true)}
              onDoubleClick={() => setSidebarWidth(292)}
            />
          </>
        )}

        {/* Zone 3: Main Observatory Stage */}
        <main className="wb-main">
          {showExplorer ? (
            <>
              {/* Stage Topbar */}
              <header className="wb-topbar">
                <div
                  style={{
                    display: "flex",
                    alignItems: "center",
                    gap: 10,
                    flexWrap: "wrap",
                  }}
                >
                  {analysis && activeEnvelope ? (
                    <>
                      <SourceBadge
                        source={analysis.source}
                        label={analysis.source_label}
                      />
                      <strong style={{ fontSize: 14 }}>
                        {analysis.project_ref?.display_name ||
                          analysis.project_hash}
                      </strong>
                      <span style={{ color: "var(--fg-muted)" }}>/</span>
                      <span style={{ color: "var(--fg-secondary)" }}>
                        {selectedSessionIdx === null
                          ? `全部汇总 (${analysis.n_sessions})`
                          : activeEnvelope.report.meta.title ||
                            activeEnvelope.report.meta.session_id ||
                            `会话 #${selectedSessionIdx + 1}`}
                      </span>
                      <MeteringBadge badge={activeEnvelope.metering_badge} />
                      {analysis.n_subagents > 0 && (
                        <Badge tone="neutral">
                          已折叠子代理 {analysis.n_subagents}
                          {analysis.n_killed_subagents > 0
                            ? ` (含废弃执行体 ${analysis.n_killed_subagents})`
                            : ""}
                        </Badge>
                      )}
                    </>
                  ) : (
                    <span style={{ color: "var(--fg-secondary)" }}>
                      {analyzing ? "正在回放工具调用与精确计价…" : "请选择左侧项目"}
                    </span>
                  )}
                </div>

                <div style={{ display: "flex", alignItems: "center", gap: 8 }}>
                  {analysis && (
                    <>
                      <button
                        type="button"
                        className="btn btn-sm"
                        onClick={() => setExportOpen(true)}
                      >
                        <Download size={13} />
                        导出报告
                      </button>
                      <button
                        type="button"
                        className="btn btn-sm btn-danger"
                        onClick={() => {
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
                        <Trash2 size={13} />
                        {selectedSessionIdx === null
                          ? route === "orchestration"
                            ? "隐藏全部"
                            : "清理项目"
                          : route === "orchestration"
                            ? "隐藏工作流"
                            : "删除会话"}
                      </button>
                    </>
                  )}
                </div>
              </header>

              {/* Sub-view Tab Strip */}
              {analysis && activeEnvelope && (
                <div
                  style={{
                    padding: "8px 20px",
                    background: "var(--bg-1)",
                    borderBottom: "1px solid var(--border-subtle)",
                  }}
                >
                  <SegmentedTabs
                    tabs={stageTabs}
                    active={stageTab}
                    onChange={(id) => setStageTab(id)}
                  />
                </div>
              )}

              {/* Stage Content */}
              <div className="wb-stage">
                <ErrorBoundary resetKey={`${route}:${activeSource}:${stageTab}:${selectedSessionIdx}`}>
                  {analyzeError && (
                    <div
                      className="card"
                      style={{
                        borderColor: "rgba(239,68,68,0.45)",
                        color: "#fca5a5",
                        marginBottom: 14,
                      }}
                    >
                      分析提示：{analyzeError}
                    </div>
                  )}

                  {!analysis || !activeEnvelope ? (
                    <EmptyState
                      title={
                        analyzing
                          ? "正在并行解析会话日志与代码行回放…"
                          : "请在左侧资源树选择一个项目"
                      }
                      description="TCER 完全基于本地原始会话日志回放计算，零依赖版本控制与外部网络。"
                    />
                  ) : (
                    <>
                      {stageTab === "orchestration_dag" && (
                        <OrchestrationFlowBoard
                          project={analysis}
                          activeEnvelope={activeEnvelope}
                          onJumpToNative={handleJumpToNative}
                        />
                      )}

                      {stageTab === "overview" && (
                        <>
                          <FeaturedKpiStrip
                            schema={bootstrap.schema}
                            displayValues={activeEnvelope.display_values}
                          />
                          <MetricGrid
                            schema={bootstrap.schema}
                            displayValues={activeEnvelope.display_values}
                          />
                          <ConceptNotesPanel
                            notes={bootstrap.schema.concept_notes}
                          />
                        </>
                      )}

                      {stageTab === "models" && (
                        <ModelComparisonGrid
                          schema={bootstrap.schema}
                          models={analysis.models}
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
                          <TurnTimelineChart
                            turns={activeEnvelope.report.usage.turn_stats}
                            compactionTurns={
                              activeEnvelope.report.usage.compaction_turns
                            }
                            onSelectTurn={(t) => {
                              if (selectedSessionIdx !== null) {
                                setJumpTurn(t);
                                setStageTab("transcript");
                              }
                            }}
                          />

                          <div
                            style={{
                              display: "grid",
                              gridTemplateColumns:
                                "repeat(auto-fit, minmax(380px, 1fr))",
                              gap: 14,
                            }}
                          >
                            <SessionTrendChart
                              title="各会话 TCER 效率趋势"
                              unit="行/MT"
                              color="#3b82f6"
                              points={analysis.sessions
                                .map((s, idx) => ({
                                  idx,
                                  label:
                                    s.report.meta.title?.slice(0, 10) ||
                                    `#${idx + 1}`,
                                  value: s.report.tcer ?? -1,
                                  sub: `$${s.report.cost.toFixed(2)}`,
                                }))
                                .filter((p) => p.value >= 0)}
                              onSelectIndex={(i) => setSelectedSessionIdx(i)}
                            />
                            <SessionTrendChart
                              title="各会话计费成本分布"
                              unit="USD"
                              color="#f59e0b"
                              points={analysis.sessions.map((s, idx) => ({
                                label:
                                  s.report.meta.title?.slice(0, 10) ||
                                  `#${idx + 1}`,
                                value: s.report.cost,
                                sub: `净增 ${s.report.net_loc ?? 0} 行`,
                              }))}
                              onSelectIndex={(i) => setSelectedSessionIdx(i)}
                            />
                          </div>

                          <CorrelationMatrixChart sessions={analysis.sessions} />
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
                                }}
                              >
                                当前为项目汇总视图，请选择一个会话查看对话记录与文件改动：
                              </div>
                              <div
                                style={{
                                  display: "flex",
                                  flexDirection: "column",
                                  gap: 6,
                                }}
                              >
                                {analysis.sessions.map((s, idx) => (
                                  <button
                                    key={idx}
                                    type="button"
                                    className="tree-item"
                                    style={{
                                      border: "1px solid var(--border-subtle)",
                                      padding: "8px 12px",
                                    }}
                                    onClick={() => setSelectedSessionIdx(idx)}
                                  >
                                    <span>
                                      {s.report.meta.title ||
                                        s.report.meta.session_id ||
                                        `会话 #${idx + 1}`}
                                    </span>
                                    <span
                                      className="tcer-num"
                                      style={{
                                        display: "inline-flex",
                                        alignItems: "center",
                                        gap: 12,
                                      }}
                                    >
                                      <span style={{ color: "var(--metric-cost)" }}>
                                        ${s.report.cost.toFixed(2)}
                                      </span>
                                      <span>净增 {s.report.net_loc ?? 0} 行</span>
                                    </span>
                                  </button>
                                ))}
                              </div>
                            </div>
                          ) : (
                            <TranscriptReader
                              source={String(activeEnvelope.report.meta.source)}
                              path={activeEnvelope.report.meta.path}
                              sessionId={activeEnvelope.report.meta.session_id}
                              jumpToTurn={jumpTurn}
                            />
                          )}
                        </>
                      )}

                      {stageTab === "insights" && (
                        <InsightsPanel
                          project={analysis}
                          activeEnvelope={activeEnvelope}
                          isAggregate={selectedSessionIdx === null}
                        />
                      )}

                      {stageTab === "semantics" && (
                        <SemanticsAndDynamicsPanel
                          sessionIndex={selectedSessionIdx}
                          initialLlmPrefs={bootstrap.llm_prefs}
                          initialTypesafeUsage={bootstrap.typesafe_usage}
                          initialTypesafeCost={bootstrap.typesafe_cost_usd}
                          onSelectTurn={(t) => {
                            if (selectedSessionIdx !== null) {
                              setJumpTurn(Math.max(0, t - 1));
                              setStageTab("transcript");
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
            <div className="wb-stage">
              <ErrorBoundary resetKey={route}>
                {route === "rollup" && (
                  <RealProjectsView since={since} until={until} />
                )}
                {route === "termbase" && <TermbaseView />}
                {route === "artifacts" && <ArtifactsView />}
                {route === "weekly" && <WeeklyView />}
              </ErrorBoundary>
            </div>
          )}
        </main>
      </div>

      {/* Zone 4: Telemetry Status Bar */}
      <footer className="wb-statusbar">
        <div className="wb-status-group">
          <span
            style={{
              display: "inline-flex",
              alignItems: "center",
              gap: 4,
              color: "#86efac",
            }}
          >
            <ShieldCheck size={13} />
            离线模式
          </span>
          <span>
            {routeStatusLabel(route, analysis?.source_label, activeSourceLabel)}
          </span>
          {showExplorer && analysis && (
            <>
              <span>
                项目：{analysis.project_ref?.display_name || analysis.project_hash}
              </span>
              <span className="tcer-num">会话 {analysis.n_sessions}</span>
              <span className="tcer-num">
                成本{" "}
                <span style={{ color: "var(--metric-cost)" }}>
                  ${analysis.aggregate.report.cost.toFixed(2)}
                </span>
              </span>
              <span className="tcer-num">
                净增 {(analysis.aggregate.report.net_loc ?? 0).toLocaleString()} 行
              </span>
            </>
          )}
        </div>

        <div className="wb-status-group">
          {showExplorer && (
            <>
              <span style={{ color: "var(--fg-muted)" }}>Alt+↑↓ 切换会话</span>
              <span style={{ color: "var(--fg-muted)" }}>Ctrl+K 命令</span>
            </>
          )}
          {hiddenEntries.length > 0 && (
            <span>已隐藏记录 {hiddenEntries.length}</span>
          )}
          <button
            type="button"
            className="btn-ghost"
            style={{
              border: "none",
              fontSize: 11.5,
              cursor: "pointer",
              padding: "0 6px",
            }}
            onClick={() => setUpdateOpen(true)}
          >
            <Activity size={12} style={{ verticalAlign: "middle", marginRight: 4 }} />
            TCER v{bootstrap.version}
          </button>
        </div>
      </footer>

      {/* Global Overlays */}
      <CommandPalette
        open={paletteOpen}
        onClose={() => setPaletteOpen(false)}
        commands={commands}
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

      <UpdateModal open={updateOpen} onClose={() => setUpdateOpen(false)} />

      <DeleteModal
        open={deleteTarget.open}
        projectRef={selectedRef}
        identities={deleteTarget.identities}
        wholeProject={deleteTarget.wholeProject}
        hiddenEntries={hiddenEntries}
        onClose={() => {
          setDeleteTarget({ ...deleteTarget, open: false });
          refreshProjects(activeSource, selectedRef);
          if (selectedRef) runAnalyze(selectedRef);
        }}
        onCompleted={(nextHidden) => {
          setHiddenEntries(nextHidden);
        }}
      />
    </div>
  );
}

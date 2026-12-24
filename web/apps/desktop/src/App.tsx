import React, { useEffect, useMemo, useState } from "react";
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
  isTauriRuntime,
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

  const [since, setSince] = useState<string>("");
  const [until, setUntil] = useState<string>("");
  const [hideEmptyProjects, setHideEmptyProjects] = useState<boolean>(true);
  const [sidebarQuery, setSidebarQuery] = useState<string>("");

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
  const [pendingNativeSessionId, setPendingNativeSessionId] = useState<
    string | null
  >(null);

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

  // Global Ctrl+K / Cmd+K shortcut
  useEffect(() => {
    const onKey = (e: KeyboardEvent) => {
      if ((e.ctrlKey || e.metaKey) && e.key.toLowerCase() === "k") {
        e.preventDefault();
        setPaletteOpen((v) => !v);
      }
    };
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
  }, []);

  // 2. Load project cards whenever active source changes in Plane 1 / Plane 2
  const refreshProjects = (srcOverride?: string, keepRef?: ProjectRef | null) => {
    if (!isTauriRuntime()) return;
    const src = srcOverride ?? activeSource;
    setLoadingProjects(true);
    desktopApi
      .listProjects(src)
      .then((list) => {
        setProjects(list);
        if (keepRef) {
          setSelectedRef(keepRef);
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
      refreshProjects(activeSource);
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
        if (pendingNativeSessionId) {
          const hitIdx = res.sessions.findIndex(
            (s) =>
              s.report.meta.session_id === pendingNativeSessionId ||
              s.report.meta.path.includes(pendingNativeSessionId),
          );
          setPendingNativeSessionId(null);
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
    setPendingNativeSessionId(target.session_id);
    setNativeSource(target.source);
    setRoute("native");
    refreshProjects(target.source, target.project_ref);
  };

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
        group: "工作平面",
        label: "切换至「原生执行平面」（六大直接执行器）",
        shortcut: "1",
        onRun: () => setRoute("native"),
      },
      {
        id: "nav-orch",
        group: "工作平面",
        label: "切换至「编排流平面」（T3 Code 多执行器工作流）",
        shortcut: "2",
        onRun: () => {
          setRoute("orchestration");
          setStageTab("orchestration_dag");
        },
      },
      {
        id: "nav-rollup",
        group: "全局分析",
        label: "打开「项目聚合」（双平面去重总览）",
        shortcut: "3",
        onRun: () => setRoute("rollup"),
      },
      {
        id: "nav-termbase",
        group: "全局工具",
        label: "打开「术语库与概念对齐工作台」",
        onRun: () => setRoute("termbase"),
      },
      {
        id: "nav-artifacts",
        group: "全局工具",
        label: "打开「项目外会话产物索引」",
        onRun: () => setRoute("artifacts"),
      },
      {
        id: "nav-weekly",
        group: "全局工具",
        label: "打开「跨源工作回顾周报」",
        onRun: () => setRoute("weekly"),
      },
      {
        id: "act-export",
        group: "导出与协作",
        label: "导出 HTML / CSV / JSON / Markdown 报告",
        onRun: () => setExportOpen(true),
      },
      {
        id: "act-upload",
        group: "导出与协作",
        label: "上传指标至 TCER 团队服务端",
        onRun: () => setUploadOpen(true),
      },
      {
        id: "act-update",
        group: "系统",
        label: "检查 GitHub Releases 更新",
        onRun: () => setUpdateOpen(true),
      },
    ];
    for (const s of bootstrap?.native_sources ?? []) {
      list.push({
        id: `src-${s.id}`,
        group: "原生执行器",
        label: `切换原生源：${s.label}`,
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
          title="TCER Workbench 3.0 启动提示"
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
        正在初始化 TCER Rust 遥测内核与 89 项 SSOT 指标体系…
      </div>
    );
  }

  const showExplorer = route === "native" || route === "orchestration";

  const stageTabs =
    route === "orchestration"
      ? ([
          { id: "orchestration_dag", label: "编排流拓扑与跨源对账" },
          { id: "overview", label: "6 组指标看板" },
          { id: "models", label: "模型归因对比", badge: analysis?.models.length },
          { id: "timeline", label: "时序与相关性" },
          { id: "transcript", label: "工作流转录" },
          { id: "insights", label: "离线洞察与建议" },
          { id: "semantics", label: "语义与相空间动力学" },
        ] as { id: StageTab; label: string; badge?: number }[])
      : ([
          { id: "overview", label: "6 组指标看板" },
          { id: "models", label: "模型归因对比", badge: analysis?.models.length },
          { id: "timeline", label: "时序与相关性" },
          { id: "transcript", label: "会话取证转录" },
          { id: "insights", label: "离线洞察与建议" },
          { id: "semantics", label: "语义与相空间动力学" },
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
            title="平面一：原生执行器（Claude Code / Codex / OpenCode / Oh My Pi / Pi / Antigravity）"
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
            title="平面二：编排流（T3 Code 多执行器控制流与跨源对账）"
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
            title="项目聚合：跨工具双平面去重总览"
            onClick={() => setRoute("rollup")}
          >
            <Layers size={18} />
            <span>项目聚合</span>
          </button>

          <div className="wb-activity-divider" />

          <button
            type="button"
            className={`wb-activity-btn ${route === "termbase" ? "active" : ""}`}
            title="术语库与概念对齐工作台"
            onClick={() => setRoute("termbase")}
          >
            <BookOpen size={18} />
            <span>术语库</span>
          </button>

          <button
            type="button"
            className={`wb-activity-btn ${route === "artifacts" ? "active" : ""}`}
            title="项目外会话产物索引"
            onClick={() => setRoute("artifacts")}
          >
            <Archive size={18} />
            <span>产物</span>
          </button>

          <button
            type="button"
            className={`wb-activity-btn ${route === "weekly" ? "active" : ""}`}
            title="跨源工作回顾周报"
            onClick={() => setRoute("weekly")}
          >
            <Calendar size={18} />
            <span>周报</span>
          </button>

          <div style={{ flex: 1 }} />

          <button
            type="button"
            className="wb-activity-btn"
            title="上传至团队服务端（Opt-in）"
            onClick={() => setUploadOpen(true)}
          >
            <CloudUpload size={18} />
            <span>上传</span>
          </button>

          <button
            type="button"
            className="wb-activity-btn"
            title="命令面板 (Ctrl+K / Cmd+K)"
            onClick={() => setPaletteOpen(true)}
          >
            <CommandIcon size={18} />
            <span>命令</span>
          </button>
        </aside>

        {/* Zone 2: Context Explorer Sidebar (Native Harnesses vs Orchestration Flows) */}
        {showExplorer && (
          <aside className="wb-sidebar">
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
                    background: "rgba(139, 92, 246, 0.14)",
                    border: "1px solid rgba(139, 92, 246, 0.35)",
                    fontSize: 12,
                    color: "#e9d5ff",
                    fontWeight: 600,
                  }}
                >
                  T3 Code · 元编排流投影
                </div>
              )}

              <input
                type="search"
                className="input"
                placeholder={
                  route === "orchestration"
                    ? "搜索编排项目或工作区…"
                    : "搜索项目目录…"
                }
                value={sidebarQuery}
                onChange={(e) => setSidebarQuery(e.target.value)}
              />

              <div
                style={{
                  display: "grid",
                  gridTemplateColumns: "1fr 1fr",
                  gap: 6,
                }}
              >
                <input
                  type="date"
                  className="input"
                  style={{ fontSize: 11, padding: "4px 6px" }}
                  title="起始日期过滤"
                  value={since}
                  onChange={(e) => setSince(e.target.value)}
                />
                <input
                  type="date"
                  className="input"
                  style={{ fontSize: 11, padding: "4px 6px" }}
                  title="截止日期过滤"
                  value={until}
                  onChange={(e) => setUntil(e.target.value)}
                />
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
                隐藏无会话的空项目 ({projects.length})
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
                  当前数据源下没有非空项目。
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
                            style={{ fontSize: 10.5, color: "var(--fg-muted)" }}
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
                            <span className="tcer-num" style={{ fontSize: 11 }}>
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
                                    color: "var(--fg-secondary)",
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
                            ? ` (含废弃 Worker ${analysis.n_killed_subagents})`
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
                        ? "正在并行解析会话日志与 LOC 回放…"
                        : "请在左侧资源树选择一个项目"
                    }
                    description="TCER 完全基于本地原始 JSONL / SQLite / Protobuf 回放计算，零依赖 git 与互联网。"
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
                            color="#8b5cf6"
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
                              当前处于项目汇总视角，请选择一条具体会话以打开取证转录阅读器：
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
                                  }}
                                  onClick={() => setSelectedSessionIdx(idx)}
                                >
                                  <span>
                                    {s.report.meta.title ||
                                      s.report.meta.session_id ||
                                      `会话 #${idx + 1}`}
                                  </span>
                                  <span className="tcer-num">
                                    ${s.report.cost.toFixed(2)} · 净增{" "}
                                    {s.report.net_loc ?? 0} 行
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
              </div>
            </>
          ) : (
            <div className="wb-stage">
              {route === "rollup" && (
                <RealProjectsView since={since} until={until} />
              )}
              {route === "termbase" && <TermbaseView />}
              {route === "artifacts" && <ArtifactsView />}
              {route === "weekly" && <WeeklyView />}
            </div>
          )}
        </main>
      </div>

      {/* Zone 4: Precision Telemetry Status Bar */}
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
            纯离线真值模式
          </span>
          <span>
            平面：
            {route === "orchestration"
              ? "编排流 (T3 Code)"
              : route === "native"
                ? `原生执行 (${activeSource})`
                : route}
          </span>
          {analysis && (
            <span className="tcer-num">
              会话 {analysis.n_sessions} · 总成本 $
              {analysis.aggregate.report.cost.toFixed(2)} · 净增{" "}
              {(analysis.aggregate.report.net_loc ?? 0).toLocaleString()} 行
            </span>
          )}
        </div>

        <div className="wb-status-group">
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
            TCER Rust v{bootstrap.version}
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

import React, { useEffect, useMemo, useRef, useState } from "react";
import { createPortal } from "react-dom";
import {
  AlertCircle,
  ArrowDown,
  ArrowUp,
  ChevronDown,
  ChevronLeft,
  ChevronRight,
  Terminal,
  X,
} from "lucide-react";
import {
  Badge,
  DiffViewer,
  Keycap,
  Skeleton,
  SourceIcon,
  VendorIcon,
  compactTelemetryNum,
  copyToClipboardToast,
  prettifyHomePath,
  shortenModelId,
  useOverlayLayer,
  useFocusTrap,
  type ReportEnvelopeDto,
  type ToolCallBlock,
} from "@tcer/ui";
import {
  desktopApi,
  type ToolDiffDto,
  type TranscriptBundleDto,
} from "../ipc";
import { AssistantMessage, UserMessage } from "./TranscriptMessages";

const DOCKED_CACHE_CAP = 20;

function fmtUsd(v: number | null | undefined): string {
  if (v === null || v === undefined || !Number.isFinite(v)) return "-";
  if (v === 0) return "$0.00";
  if (v < 0.01) return `$${v.toFixed(4)}`;
  if (v < 1) return `$${v.toFixed(3)}`;
  return `$${v.toFixed(2)}`;
}

export function DockedTurnInspector({
  floating,
  sessionEnvelope,
  sessionOrigIdx,
  totalSessions,
  turnZeroIdx,
  onChangeTurn,
  onStepSession,
  onClose,
}: {
  floating: boolean;
  sessionEnvelope: ReportEnvelopeDto;
  sessionOrigIdx: number;
  totalSessions: number;
  turnZeroIdx: number;
  onChangeTurn: (nextTurnZero: number) => void;
  onStepSession?: (delta: -1 | 1) => void;
  onClose: () => void;
}) {
  const [width, setWidth] = useState<number>(436);
  const [bundle, setBundle] = useState<TranscriptBundleDto | null>(null);
  const [loading, setLoading] = useState<boolean>(false);
  const [err, setErr] = useState<string | null>(null);
  const [reloadNonce, setReloadNonce] = useState<number>(0);
  const [diffs, setDiffs] = useState<Record<string, ToolDiffDto>>({});
  const [openSteps, setOpenSteps] = useState<Record<string, boolean>>({});
  const [expandedDiffs, setExpandedDiffs] = useState<Record<string, boolean>>(
    {},
  );
  const [showThinking, setShowThinking] = useState<boolean>(false);

  const shellRef = useRef<HTMLElement | null>(null);
  const dragCleanupRef = useRef<(() => void) | null>(null);
  const cacheRef = useRef<Map<string, TranscriptBundleDto>>(new Map());
  const requestedDiffsRef = useRef<Set<string>>(new Set());

  // Integrate Esc cleanly with the unified LIFO overlay stack (includes IME guard)
  useOverlayLayer(true, onClose);

  useFocusTrap(floating, shellRef, shellRef);

  // Guarantee drag resize listeners & rAF are released on unmount (even if closed via Esc mid-drag)
  useEffect(() => {
    return () => {
      dragCleanupRef.current?.();
      dragCleanupRef.current = null;
    };
  }, []);

  const meta = sessionEnvelope.report.meta;
  const usage = sessionEnvelope.report.usage;
  const source = String(meta.source || "claude");
  const path = meta.path;
  const sessionId = meta.session_id ?? null;
  // Incorporate live-watcher telemetry stamp (`assistant_msgs:ended_at`) so active sessions auto-refresh
  const cacheKey = `${source}:${path}:${sessionId ?? ""}:${usage.assistant_msgs}:${usage.ended_at ?? 0}`;

  // Statelessly load & cache transcript bundle without mutating `DesktopState::loaded_transcript`
  useEffect(() => {
    let cancelled = false;
    setErr(null);
    setBundle(null);
    setDiffs({});
    setOpenSteps({});
    setExpandedDiffs({});
    setShowThinking(false);
    requestedDiffsRef.current.clear();

    const hit = reloadNonce === 0 ? cacheRef.current.get(cacheKey) : undefined;
    if (hit) {
      cacheRef.current.delete(cacheKey);
      cacheRef.current.set(cacheKey, hit);
      setBundle(hit);
      setLoading(false);
      return;
    }

    setLoading(true);
    desktopApi
      .peekTranscript(source, path, sessionId)
      .then((res) => {
        if (cancelled) return;
        cacheRef.current.delete(cacheKey);
        if (cacheRef.current.size >= DOCKED_CACHE_CAP) {
          const oldest = cacheRef.current.keys().next().value;
          if (oldest !== undefined) {
            cacheRef.current.delete(oldest);
          }
        }
        cacheRef.current.set(cacheKey, res);
        setBundle(res);
      })
      .catch((e) => {
        if (!cancelled) setErr(String(e));
      })
      .finally(() => {
        if (!cancelled) setLoading(false);
      });

    return () => {
      cancelled = true;
    };
  }, [cacheKey, source, path, sessionId, reloadNonce]);

  const turns = bundle?.transcript.turns ?? [];
  const clampedTurnIdx =
    turns.length === 0
      ? 0
      : Math.max(0, Math.min(turns.length - 1, turnZeroIdx));
  const activeTurn = turns[clampedTurnIdx] ?? null;

  const activeTelemetry = useMemo(() => {
    if (!bundle?.telemetries) return null;
    return (
      bundle.telemetries.find((t) => t.turn_index === clampedTurnIdx) ??
      null
    );
  }, [bundle, clampedTurnIdx]);

  // Auto-parse diffs for any edit/write tool call in the active turn
  useEffect(() => {
    if (!activeTurn) return;
    for (const st of activeTurn.steps || []) {
      if (st.kind !== "tool" || !st.call) continue;
      const c: ToolCallBlock = st.call;
      if (c.diff || c.kind === "edit" || c.kind === "write") {
        const dk = `peek-diff:${cacheKey}:${st.id}`;
        if (!diffs[dk] && !requestedDiffsRef.current.has(dk)) {
          requestedDiffsRef.current.add(dk);
          desktopApi
            .parseToolDiff(c, true)
            .then((d) => {
              if (d) {
                setDiffs((prev) => ({ ...prev, [dk]: d }));
              }
            })
            .catch(() => {});
        }
      }
    }
  }, [activeTurn, cacheKey, diffs]);

  // Keyboard J / K turn stepping (IME-guarded and deferred whenever a Modal / Drawer / Popover / Menu is active)
  useEffect(() => {
    const onKey = (e: KeyboardEvent) => {
      if (e.defaultPrevented || e.isComposing || e.keyCode === 229) return;
      const key = e.key.toLowerCase();
      if ((key !== "j" && key !== "k") || e.ctrlKey || e.metaKey || e.altKey) return;
      // The inspector itself and passive hover previews don't own keyboard input.
      if (
        document.querySelector(
          '[aria-modal="true"]:not(.docked-trace-shell), [role="menu"], [role="listbox"], .tcer-popover-panel:not([role="tooltip"])',
        )
      ) {
        return;
      }
      const activeEl = document.activeElement as HTMLElement | null;
      const tag = activeEl?.tagName ?? "";
      if (
        tag === "INPUT" ||
        tag === "TEXTAREA" ||
        tag === "SELECT" ||
        activeEl?.isContentEditable
      ) {
        return;
      }
      if (turns.length > 0) {
        e.preventDefault();
        const next = clampedTurnIdx + (key === "j" ? 1 : -1);
        onChangeTurn(Math.max(0, Math.min(turns.length - 1, next)));
      }
    };
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
  }, [turns.length, clampedTurnIdx, onChangeTurn]);

  const startResize = (e: React.MouseEvent) => {
    e.preventDefault();
    dragCleanupRef.current?.();
    const startX = e.clientX;
    const startW = shellRef.current?.offsetWidth ?? width;
    let latestW = startW;
    let rafId: number | null = null;
    const prevUserSelect = document.body.style.userSelect;
    const prevCursor = document.body.style.cursor;
    document.body.style.userSelect = "none";
    document.body.style.cursor = "col-resize";

    const cleanup = (commit: boolean) => {
      window.removeEventListener("mousemove", onMove);
      window.removeEventListener("mouseup", onUp);
      window.removeEventListener("blur", onUp);
      if (rafId !== null) {
        window.cancelAnimationFrame(rafId);
        rafId = null;
      }
      document.body.style.userSelect = prevUserSelect;
      document.body.style.cursor = prevCursor;
      dragCleanupRef.current = null;
      if (commit) {
        if (shellRef.current) {
          shellRef.current.style.setProperty("--docked-width", `${latestW}px`);
        }
        setWidth(latestW);
      }
    };

    const onMove = (ev: MouseEvent) => {
      latestW = Math.max(360, Math.min(600, startW + (startX - ev.clientX)));
      if (rafId === null) {
        rafId = window.requestAnimationFrame(() => {
          rafId = null;
          if (shellRef.current) {
            shellRef.current.style.setProperty(
              "--docked-width",
              `${latestW}px`,
            );
          }
        });
      }
    };

    const onUp = () => {
      cleanup(true);
    };

    dragCleanupRef.current = () => cleanup(false);
    window.addEventListener("mousemove", onMove);
    window.addEventListener("mouseup", onUp);
    window.addEventListener("blur", onUp);
  };

  const sessTitle =
    meta.title || meta.session_id?.slice(0, 12) || `会话 #${sessionOrigIdx + 1}`;
  const rawTm = activeTelemetry as Record<string, unknown> | null;
  const inTok = Number(rawTm?.input_tokens ?? 0);
  const crTok = Number(rawTm?.cache_read_tokens ?? 0);
  const cwTok = Number(rawTm?.cache_write_tokens ?? 0);
  const outTok = Number(rawTm?.output_tokens ?? 0);
  const ctxTok = inTok + crTok + cwTok;
  const added = Number(activeTelemetry?.added ?? activeTelemetry?.added_lines ?? 0);
  const removed = Number(
    activeTelemetry?.removed ?? activeTelemetry?.removed_lines ?? 0,
  );
  const turnModel =
    activeTurn?.final_reply?.model ||
    activeTelemetry?.model ||
    null;

  const panel = (
    <aside
      ref={shellRef}
      tabIndex={-1}
      role={floating ? "dialog" : undefined}
      aria-modal={floating || undefined}
      aria-label="回合检视"
      className="docked-trace-shell"
      style={
        {
          "--docked-width": `${width}px`,
        } as React.CSSProperties
      }
      data-testid="docked-turn-inspector"
    >
      <div
        className="docked-trace-resizer"
        title="左右拖拽调节同屏取证检视窗宽度"
        onMouseDown={startResize}
      />

      <div className="docked-trace-pane">
        <div className="docked-trace-header">
          <div className="docked-trace-identity">
            <div className="docked-trace-meta">
              <SourceIcon source={source} size={14} />
              <span>回合检视</span>
              {turnModel && (
                <>
                  <VendorIcon model={turnModel} size={13} />
                  <span className="docked-trace-model" title={turnModel}>
                    {shortenModelId(turnModel)}
                  </span>
                </>
              )}
            </div>
            <div className="docked-trace-title" title={sessTitle}>{sessTitle}</div>
          </div>
          <button
            type="button"
            className="icon-btn"
            aria-label="关闭回合检视"
            title="关闭回合检视 (Esc)"
            onClick={onClose}
          >
            <X size={16} />
          </button>
        </div>

        <nav className="docked-trace-nav" aria-label="切换回合与会话">
          <div className="docked-trace-stepper">
            <button
              type="button"
              className="icon-btn"
              aria-label="上一轮"
              aria-keyshortcuts="K"
              disabled={clampedTurnIdx <= 0}
              title="上一轮 (K)"
              onClick={() => onChangeTurn(clampedTurnIdx - 1)}
            >
              <ArrowUp size={15} />
            </button>
            <span className="tcer-num" aria-live="polite">
              {turns.length ? `回合 ${clampedTurnIdx + 1} / ${turns.length}` : "回合 -"}
            </span>
            <button
              type="button"
              className="icon-btn"
              aria-label="下一轮"
              aria-keyshortcuts="J"
              disabled={clampedTurnIdx >= turns.length - 1}
              title="下一轮 (J)"
              onClick={() => onChangeTurn(clampedTurnIdx + 1)}
            >
              <ArrowDown size={15} />
            </button>
          </div>
          {onStepSession && totalSessions > 1 && (
            <div className="docked-trace-stepper">
              <button
                type="button"
                className="icon-btn"
                disabled={sessionOrigIdx <= 0}
                aria-label="上一条会话"
                title="上一条会话"
                onClick={() => onStepSession(-1)}
              >
                <ChevronLeft size={15} />
              </button>
              <span className="tcer-num">会话 {sessionOrigIdx + 1} / {totalSessions}</span>
              <button
                type="button"
                className="icon-btn"
                disabled={sessionOrigIdx >= totalSessions - 1}
                aria-label="下一条会话"
                title="下一条会话"
                onClick={() => onStepSession(1)}
              >
                <ChevronRight size={15} />
              </button>
            </div>
          )}
        </nav>

        {/* Scrollable Forensic Turn Body */}
        <div key={`${cacheKey}:${clampedTurnIdx}`} className="docked-trace-body">
          {loading ? (
            <div
              style={{
                display: "flex",
                flexDirection: "column",
                gap: 10,
                padding: "8px 2px",
              }}
              aria-busy="true"
              aria-label="正在加载本地原始会话轨迹"
            >
              <Skeleton width="100%" height={48} radius={8} />
              <div className="tcer-user-bubble" style={{ display: "flex", flexDirection: "column", gap: 6 }}>
                <Skeleton width="35%" height={11} />
                <Skeleton width="90%" height={13} />
                <Skeleton width="68%" height={13} />
              </div>
              <div className="tcer-worklog-rail" style={{ gap: 6 }}>
                <Skeleton width="78%" height={12} />
                <Skeleton width="60%" height={12} />
              </div>
              <div style={{ display: "flex", flexDirection: "column", gap: 6 }}>
                <Skeleton width="28%" height={11} />
                <Skeleton width="96%" height={13} />
                <Skeleton width="84%" height={13} />
              </div>
            </div>
          ) : err ? (
            <div
              style={{
                padding: "12px",
                borderRadius: 8,
                background: "rgba(239, 68, 68, 0.08)",
                border: "1px solid rgba(239, 68, 68, 0.3)",
                color: "#fca5a5",
                fontSize: "var(--text-sm)",
                display: "flex",
                flexDirection: "column",
                gap: 8,
              }}
            >
              <div style={{ overflowWrap: "anywhere" }}>{err}</div>
              <div style={{ display: "inline-flex", gap: 6, flexWrap: "wrap" }}>
                <button
                  type="button"
                  className="btn btn-xs btn-primary"
                  onClick={() => setReloadNonce((n) => n + 1)}
                >
                  重试
                </button>
                <button
                  type="button"
                  className="btn btn-xs"
                  onClick={() =>
                    void copyToClipboardToast(err, "已复制错误信息")
                  }
                >
                  复制错误信息
                </button>
              </div>
            </div>
          ) : !activeTurn ? (
            <div
              style={{
                padding: "24px 12px",
                textAlign: "center",
                fontSize: "var(--text-sm)",
                color: "var(--fg-muted)",
              }}
            >
              该会话暂无可检视的对话回合
            </div>
          ) : (
            <>
              <dl className="docked-trace-stats tcer-num">
                <div>
                  <dt>本轮计费</dt>
                  <dd>{fmtUsd(activeTelemetry?.cost_usd)}</dd>
                </div>
                <div>
                  <dt>上下文窗口</dt>
                  <dd>{ctxTok > 0 ? compactTelemetryNum(ctxTok) : "-"}</dd>
                </div>
                <div>
                  <dt>输出 Token</dt>
                  <dd>{outTok > 0 ? compactTelemetryNum(outTok) : "-"}</dd>
                </div>
                <div>
                  <dt>代码变更</dt>
                  <dd>
                    {!activeTelemetry ? "-" : added > 0 || removed > 0 ? (
                      <>
                        <span style={{ color: "#86efac" }}>+{added}</span>{" "}
                        <span style={{ color: "#fca5a5" }}>-{removed}</span>
                      </>
                    ) : "无修改"}
                  </dd>
                </div>
              </dl>

              {/* User Question U# */}
              {activeTurn.question ? (
                <UserMessage
                  text={activeTurn.question.text}
                  timestamp={activeTurn.question.ts}
                  turn={clampedTurnIdx}
                />
              ) : (
                <div
                  style={{
                    padding: "7px 10px",
                    borderRadius: 6,
                    background: "rgba(255,255,255,0.03)",
                    fontSize: "var(--text-sm)",
                    color: "var(--fg-muted)",
                  }}
                >
                  U{clampedTurnIdx + 1} 为工具续跑或系统触发轮次（无直接用户文本）
                </div>
              )}

              {/* Steps: Borderless WorkLog Trajectory + Collapsible Compact Patch Summary */}
              {activeTurn.steps && activeTurn.steps.length > 0 && (
                <div className="tcer-worklog-group">
                  <div
                    style={{
                      fontSize: "var(--text-xs)",
                      fontWeight: 650,
                      color: "var(--fg-muted)",
                      display: "flex",
                      alignItems: "center",
                      justifyContent: "space-between",
                      padding: "2px 0 4px",
                    }}
                  >
                    <span className="tcer-num">
                      执行过程 · {activeTurn.steps.length} 步
                    </span>
                    {activeTurn.steps.some((s) => s.kind === "thinking") && (
                      <button
                        type="button"
                        className="btn-link"
                        style={{ fontSize: "var(--text-xs)" }}
                        onClick={() => setShowThinking((v) => !v)}
                      >
                        {showThinking ? "折叠思考链" : "展开思考链"}
                      </button>
                    )}
                  </div>

                  <div className="tcer-worklog-rail">
                  {activeTurn.steps.map((st) => {
                    if (st.kind === "thinking") {
                      if (!showThinking) return null;
                      return (
                        <div
                          key={st.id}
                          style={{
                            padding: "7px 10px",
                            margin: "2px 0",
                            borderRadius: 6,
                            background: "rgba(255, 255, 255, 0.03)",
                            border: "1px solid var(--border-subtle)",
                            fontSize: "var(--text-sm)",
                            color: "var(--fg-secondary)",
                            whiteSpace: "pre-wrap",
                            overflowWrap: "anywhere",
                          }}
                        >
                          {st.text || st.summary || "（内部推理已脱敏或省略）"}
                        </div>
                      );
                    }

                    if (st.kind === "tool" && st.call) {
                      const c = st.call;
                      const isErr =
                        st.status === "error" || st.status === "interrupted";
                      const dk = `peek-diff:${cacheKey}:${st.id}`;
                      const loadedDiff = diffs[dk];
                      const hasDiff =
                        Boolean(loadedDiff) ||
                        Boolean(c.diff) ||
                        c.kind === "edit" ||
                        c.kind === "write";
                      const isExpanded =
                        openSteps[st.id] ?? (hasDiff || isErr);
                      const isDiffInlineOpen = Boolean(expandedDiffs[st.id]);
                      const diffAdded =
                        c.diff?.added ??
                        loadedDiff?.lines.filter(
                          (l) => (l.type || l.line_type || l.kind) === "add",
                        ).length ??
                        0;
                      const diffRemoved =
                        c.diff?.removed ??
                        loadedDiff?.lines.filter(
                          (l) => (l.type || l.line_type || l.kind) === "del",
                        ).length ??
                        0;

                      return (
                        <div key={st.id} style={{ minWidth: 0 }}>
                          <button
                            type="button"
                            className={`tcer-worklog-row${isErr ? " is-error" : ""}`}
                            aria-expanded={isExpanded}
                            onClick={() =>
                              setOpenSteps((prev) => ({
                                ...prev,
                                [st.id]: !isExpanded,
                              }))
                            }
                            style={{
                              width: "100%",
                              cursor: "pointer",
                              textAlign: "left",
                            }}
                          >
                            <span
                              style={{
                                display: "inline-flex",
                                alignItems: "center",
                                gap: 6,
                                minWidth: 0,
                                overflow: "hidden",
                              }}
                            >
                              {isExpanded ? (
                                <ChevronDown size={12} style={{ flexShrink: 0 }} />
                              ) : (
                                <ChevronRight size={12} style={{ flexShrink: 0 }} />
                              )}
                              <Terminal
                                size={11.5}
                                style={{
                                  color: isErr ? "#f87171" : "var(--fg-muted)",
                                  flexShrink: 0,
                                }}
                              />
                              <span
                                style={{
                                  overflow: "hidden",
                                  textOverflow: "ellipsis",
                                  whiteSpace: "nowrap",
                                  fontSize: "var(--text-sm)",
                                  fontWeight: 500,
                                  color: isErr ? "#fca5a5" : "var(--fg-primary)",
                                }}
                              >
                                {c.title || c.raw_name}
                              </span>
                              {c.detail && (
                                <span
                                  className="tcer-mono"
                                  title={prettifyHomePath(c.detail)}
                                  style={{
                                    fontSize: "var(--text-xs)",
                                    color: "var(--fg-muted)",
                                    overflow: "hidden",
                                    textOverflow: "ellipsis",
                                    whiteSpace: "nowrap",
                                  }}
                                >
                                  {prettifyHomePath(c.detail)}
                                </span>
                              )}
                            </span>

                            <span
                              style={{
                                display: "inline-flex",
                                alignItems: "center",
                                gap: 5,
                                flexShrink: 0,
                              }}
                            >
                              {(diffAdded > 0 || diffRemoved > 0) && (
                                <span
                                  className="tcer-num"
                                  style={{ fontSize: "var(--text-xs)" }}
                                >
                                  <span style={{ color: "#86efac" }}>
                                    +{diffAdded}
                                  </span>{" "}
                                  <span style={{ color: "#fca5a5" }}>
                                    -{diffRemoved}
                                  </span>
                                </span>
                              )}
                              {isErr && (
                                <Badge tone="danger">
                                  <AlertCircle size={10} />
                                  <span>失败</span>
                                </Badge>
                              )}
                            </span>
                          </button>

                          {isExpanded && (
                            <div
                              style={{
                                padding: "4px 4px 8px 18px",
                                display: "flex",
                                flexDirection: "column",
                                gap: 6,
                                minWidth: 0,
                              }}
                            >
                              {hasDiff ? (
                                <>
                                  {/* Compact narrow-column patch summary bar (eliminates horizontal scrollbars by default) */}
                                  <div
                                    style={{
                                      display: "flex",
                                      alignItems: "center",
                                      justifyContent: "space-between",
                                      gap: 6,
                                      flexWrap: "wrap",
                                      padding: "6px 8px",
                                      borderRadius: 6,
                                      background: "rgba(255, 255, 255, 0.03)",
                                      border: "1px solid var(--border-subtle)",
                                      fontSize: "var(--text-xs)",
                                    }}
                                  >
                                    <span
                                      className="tcer-num"
                                      style={{
                                        color: "var(--fg-secondary)",
                                        display: "inline-flex",
                                        alignItems: "center",
                                        gap: 6,
                                        minWidth: 0,
                                      }}
                                    >
                                      <span>补丁摘要</span>
                                      <span style={{ color: "#86efac" }}>
                                        +{diffAdded}
                                      </span>
                                      <span style={{ color: "#fca5a5" }}>
                                        -{diffRemoved}
                                      </span>
                                      {loadedDiff && (
                                        <span style={{ color: "var(--fg-muted)" }}>
                                          {loadedDiff.lines.length} 行
                                        </span>
                                      )}
                                    </span>
                                    <span
                                      style={{
                                        display: "inline-flex",
                                        alignItems: "center",
                                        gap: 4,
                                        flexShrink: 0,
                                      }}
                                    >
                                      {loadedDiff && (
                                        <button
                                          type="button"
                                          className="btn btn-xs"
                                          onClick={() =>
                                            setExpandedDiffs((prev) => ({
                                              ...prev,
                                              [st.id]: !isDiffInlineOpen,
                                            }))
                                          }
                                        >
                                          {isDiffInlineOpen
                                            ? "收起补丁"
                                            : "展开补丁"}
                                        </button>
                                      )}
                                    </span>
                                  </div>

                                  {loadedDiff && isDiffInlineOpen && (
                                    <div style={{ minWidth: 0, maxWidth: "100%" }}>
                                      <DiffViewer
                                        lines={loadedDiff.lines}
                                        rawDiff={loadedDiff.raw_diff}
                                        newCode={loadedDiff.new_code}
                                      />
                                    </div>
                                  )}
                                </>
                              ) : (
                                <>
                                  {c.input_preview && (
                                    <pre
                                      className="tcer-mono"
                                      style={{
                                        margin: 0,
                                        padding: "6px 8px",
                                        borderRadius: 5,
                                        background: "var(--surface-raised)",
                                        border: "1px solid var(--border-subtle)",
                                        fontSize: "var(--text-xs)",
                                        color: "var(--fg-secondary)",
                                        maxHeight: 130,
                                        overflowY: "auto",
                                        overflowX: "hidden",
                                        whiteSpace: "pre-wrap",
                                        overflowWrap: "anywhere",
                                      }}
                                    >
                                      {c.input_preview}
                                    </pre>
                                  )}
                                  {st.result?.preview && (
                                    <pre
                                      className="tcer-mono"
                                      style={{
                                        margin: 0,
                                        padding: "6px 8px",
                                        borderRadius: 5,
                                        background: isErr
                                          ? "rgba(127, 29, 29, 0.24)"
                                          : "var(--surface-raised)",
                                        border: "1px solid var(--border-subtle)",
                                        fontSize: "var(--text-xs)",
                                        color: isErr
                                          ? "#fecaca"
                                          : "var(--fg-muted)",
                                        maxHeight: 150,
                                        overflowY: "auto",
                                        overflowX: "hidden",
                                        whiteSpace: "pre-wrap",
                                        overflowWrap: "anywhere",
                                      }}
                                    >
                                      {st.result.preview.slice(0, 1400)}
                                    </pre>
                                  )}
                                </>
                              )}
                            </div>
                          )}
                        </div>
                      );
                    }
                    return null;
                  })}
                  </div>
                </div>
              )}

              {/* Assistant Final Reply */}
              {activeTurn.final_reply?.text && (
                <AssistantMessage
                  text={activeTurn.final_reply.text}
                  timestamp={activeTurn.final_reply.ts}
                />
              )}
            </>
          )}
        </div>

        <div className="docked-trace-footer">
          <span style={{ display: "inline-flex", alignItems: "center", gap: 5 }}>
            <Keycap>J</Keycap>
            <Keycap>K</Keycap>
            <span>切换回合</span>
          </span>
          <span style={{ display: "inline-flex", alignItems: "center", gap: 4 }}>
            <Keycap>Esc</Keycap>
            <span>收起</span>
          </span>
        </div>
      </div>
    </aside>
  );
  if (!floating) return panel;
  return createPortal(
    <div
      className="tcer-trace-overlay"
      onClick={(event) => {
        if (event.target === event.currentTarget) onClose();
      }}
    >
      {panel}
    </div>,
    document.body,
  );
}

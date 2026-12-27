import React, { useEffect, useMemo, useRef, useState } from "react";
import {
  AlertCircle,
  ArrowDown,
  ArrowUp,
  ArrowUpRight,
  ChevronDown,
  ChevronRight,
  Sparkles,
  Terminal,
  X,
} from "lucide-react";
import {
  Badge,
  CopyButton,
  DiffViewer,
  Keycap,
  MarkdownBlock,
  SourceIcon,
  VendorIcon,
  compactTelemetryNum,
  hasActiveOverlay,
  prettifyHomePath,
  shortenModelId,
  type ReportEnvelopeDto,
  type ToolCallBlock,
} from "@tcer/ui";
import {
  desktopApi,
  type ToolDiffDto,
  type TranscriptBundleDto,
} from "../ipc";

const DOCKED_CACHE_CAP = 20;

function fmtUsd(v: number | null | undefined): string {
  if (v === null || v === undefined || !Number.isFinite(v)) return "$0.00";
  if (v === 0) return "$0.00";
  if (v < 0.01) return `$${v.toFixed(4)}`;
  if (v < 1) return `$${v.toFixed(3)}`;
  return `$${v.toFixed(2)}`;
}

export function DockedTurnInspector({
  sessionEnvelope,
  sessionOrigIdx,
  totalSessions,
  turnZeroIdx,
  onChangeTurn,
  onStepSession,
  onOpenFullTranscript,
  onClose,
}: {
  sessionEnvelope: ReportEnvelopeDto;
  sessionOrigIdx: number;
  totalSessions: number;
  turnZeroIdx: number;
  onChangeTurn: (nextTurnZero: number) => void;
  onStepSession?: (delta: -1 | 1) => void;
  onOpenFullTranscript: (sessionOrigIdx: number, turnZeroIdx: number) => void;
  onClose: () => void;
}) {
  const [width, setWidth] = useState<number>(436);
  const [bundle, setBundle] = useState<TranscriptBundleDto | null>(null);
  const [loading, setLoading] = useState<boolean>(false);
  const [err, setErr] = useState<string | null>(null);
  const [diffs, setDiffs] = useState<Record<string, ToolDiffDto>>({});
  const [openSteps, setOpenSteps] = useState<Record<string, boolean>>({});
  const [showThinking, setShowThinking] = useState<boolean>(false);

  const cacheRef = useRef<Map<string, TranscriptBundleDto>>(new Map());
  const requestedDiffsRef = useRef<Set<string>>(new Set());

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
    setDiffs({});
    setOpenSteps({});
    setShowThinking(false);
    requestedDiffsRef.current.clear();

    const hit = cacheRef.current.get(cacheKey);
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
  }, [cacheKey, source, path, sessionId]);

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
      bundle.telemetries[clampedTurnIdx] ??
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

  // Keyboard J / K turn stepping and Esc to close (deferred whenever any Modal / Drawer / ContextMenu / Palette is active)
  useEffect(() => {
    const onKey = (e: KeyboardEvent) => {
      if (hasActiveOverlay()) return;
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
      if (e.key === "Escape") {
        e.preventDefault();
        onClose();
      } else if (
        (e.key === "j" || e.key === "J") &&
        !e.ctrlKey &&
        !e.metaKey &&
        !e.altKey
      ) {
        if (turns.length > 0) {
          e.preventDefault();
          onChangeTurn(Math.min(turns.length - 1, clampedTurnIdx + 1));
        }
      } else if (
        (e.key === "k" || e.key === "K") &&
        !e.ctrlKey &&
        !e.metaKey &&
        !e.altKey
      ) {
        if (turns.length > 0) {
          e.preventDefault();
          onChangeTurn(Math.max(0, clampedTurnIdx - 1));
        }
      }
    };
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
  }, [turns.length, clampedTurnIdx, onChangeTurn, onClose]);

  const startResize = (e: React.MouseEvent) => {
    e.preventDefault();
    const startX = e.clientX;
    const startW = width;
    const onMove = (ev: MouseEvent) => {
      const delta = startX - ev.clientX;
      setWidth(Math.max(360, Math.min(600, startW + delta)));
    };
    const onUp = () => {
      window.removeEventListener("mousemove", onMove);
      window.removeEventListener("mouseup", onUp);
    };
    window.addEventListener("mousemove", onMove);
    window.addEventListener("mouseup", onUp);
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
    sessionEnvelope.report.usage.models[0] ||
    null;

  return (
    <aside
      className="docked-trace-shell"
      style={{ width }}
      data-testid="docked-turn-inspector"
    >
      <div
        className="docked-trace-resizer"
        title="左右拖拽调节同屏取证检视窗宽度"
        onMouseDown={startResize}
      />

      <div className="docked-trace-pane">
        {/* Top Sticky Navigation Header */}
        <div className="docked-trace-header">
          <div style={{ minWidth: 0, flex: 1 }}>
            <div
              style={{
                display: "flex",
                alignItems: "center",
                gap: 6,
                fontSize: 11,
                color: "var(--fg-secondary)",
                marginBottom: 2,
              }}
            >
              <SourceIcon source={source} size={12} />
              <span style={{ fontWeight: 650, color: "#93c5fd" }}>
                同屏取证检视
              </span>
              {turnModel && (
                <span
                  style={{
                    display: "inline-flex",
                    alignItems: "center",
                    gap: 4,
                    color: "var(--fg-muted)",
                  }}
                >
                  <VendorIcon model={turnModel} size={11.5} />
                  <span>{shortenModelId(turnModel)}</span>
                </span>
              )}
              {onStepSession && totalSessions > 1 && (
                <span
                  className="tcer-num"
                  style={{ marginLeft: "auto", color: "var(--fg-muted)" }}
                >
                  会话 {sessionOrigIdx + 1}/{totalSessions}
                </span>
              )}
            </div>
            <div
              style={{
                fontSize: 12.5,
                fontWeight: 650,
                color: "var(--fg-white)",
                overflow: "hidden",
                textOverflow: "ellipsis",
                whiteSpace: "nowrap",
              }}
              title={sessTitle}
            >
              {sessTitle}
            </div>
          </div>

          <button
            type="button"
            className="wb-pane-icon-btn"
            title="关闭同屏检视窗 (Esc)"
            onClick={onClose}
          >
            <X size={13} />
          </button>
        </div>

        {/* Turn & Session Stepper Sub-Bar */}
        <div
          style={{
            padding: "6px 12px",
            background: "rgba(17, 22, 33, 0.9)",
            borderBottom: "1px solid var(--border-subtle)",
            display: "flex",
            alignItems: "center",
            justifyContent: "space-between",
            gap: 8,
            flexWrap: "wrap",
          }}
        >
          <div style={{ display: "inline-flex", alignItems: "center", gap: 5 }}>
            <button
              type="button"
              className="btn btn-xs"
              disabled={clampedTurnIdx <= 0}
              title="上一轮 (快捷键 K)"
              onClick={() => onChangeTurn(Math.max(0, clampedTurnIdx - 1))}
            >
              <ArrowUp size={11} />
              <span>K</span>
            </button>
            <span
              className="tcer-mono tcer-num"
              style={{
                fontSize: 11.5,
                fontWeight: 650,
                padding: "2px 8px",
                borderRadius: 5,
                background: "rgba(59, 130, 246, 0.16)",
                color: "#bfdbfe",
              }}
            >
              U{clampedTurnIdx + 1} / {Math.max(1, turns.length)}
            </span>
            <button
              type="button"
              className="btn btn-xs"
              disabled={clampedTurnIdx >= turns.length - 1}
              title="下一轮 (快捷键 J)"
              onClick={() =>
                onChangeTurn(Math.min(turns.length - 1, clampedTurnIdx + 1))
              }
            >
              <ArrowDown size={11} />
              <span>J</span>
            </button>

            {onStepSession && totalSessions > 1 && (
              <div
                style={{
                  display: "inline-flex",
                  gap: 3,
                  marginLeft: 4,
                  paddingLeft: 6,
                  borderLeft: "1px solid var(--border-subtle)",
                }}
              >
                <button
                  type="button"
                  className="btn btn-xs"
                  disabled={sessionOrigIdx <= 0}
                  title="切换上一条会话"
                  onClick={() => onStepSession(-1)}
                >
                  上一会话
                </button>
                <button
                  type="button"
                  className="btn btn-xs"
                  disabled={sessionOrigIdx >= totalSessions - 1}
                  title="切换下一条会话"
                  onClick={() => onStepSession(1)}
                >
                  下一会话
                </button>
              </div>
            )}
          </div>

          <button
            type="button"
            className="btn btn-xs btn-subtle-accent"
            onClick={() => onOpenFullTranscript(sessionOrigIdx, clampedTurnIdx)}
            title="打开全屏对话视图并定位到本轮"
          >
            <span>全屏对话</span>
            <ArrowUpRight size={11} />
          </button>
        </div>

        {/* Scrollable Forensic Turn Body */}
        <div className="docked-trace-body">
          {loading ? (
            <div
              style={{
                padding: "28px 12px",
                textAlign: "center",
                fontSize: 12,
                color: "var(--fg-muted)",
              }}
            >
              正在加载本地原始会话轨迹…
            </div>
          ) : err ? (
            <div
              style={{
                padding: "14px 12px",
                borderRadius: 7,
                background: "rgba(239, 68, 68, 0.12)",
                border: "1px solid rgba(239, 68, 68, 0.35)",
                color: "#fca5a5",
                fontSize: 12,
              }}
            >
              {err}
            </div>
          ) : !activeTurn ? (
            <div
              style={{
                padding: "24px 12px",
                textAlign: "center",
                fontSize: 12,
                color: "var(--fg-muted)",
              }}
            >
              该会话暂无可检视的对话回合
            </div>
          ) : (
            <>
              {/* 4-Column Micro Telemetry Strip */}
              <div className="cmdk-preview-kpis tcer-num">
                <div className="cmdk-preview-kpi">
                  <span className="cmdk-preview-kpi-lbl">本轮计费</span>
                  <span
                    className="cmdk-preview-kpi-val"
                    style={{ color: "var(--metric-cost)" }}
                  >
                    {fmtUsd(activeTelemetry?.cost_usd)}
                  </span>
                </div>
                <div className="cmdk-preview-kpi">
                  <span className="cmdk-preview-kpi-lbl">上下文窗口</span>
                  <span className="cmdk-preview-kpi-val">
                    {ctxTok > 0 ? compactTelemetryNum(ctxTok) : "-"}
                  </span>
                </div>
                <div className="cmdk-preview-kpi">
                  <span className="cmdk-preview-kpi-lbl">输出 Token</span>
                  <span className="cmdk-preview-kpi-val">
                    {outTok > 0 ? compactTelemetryNum(outTok) : "-"}
                  </span>
                </div>
                <div className="cmdk-preview-kpi">
                  <span className="cmdk-preview-kpi-lbl">代码变更</span>
                  <span
                    className="cmdk-preview-kpi-val"
                    style={{
                      color:
                        added > 0 || removed > 0 ? "#86efac" : "var(--fg-muted)",
                    }}
                  >
                    {added > 0 || removed > 0
                      ? `+${added} / -${removed}`
                      : "无修改"}
                  </span>
                </div>
              </div>

              {/* User Question U# */}
              {activeTurn.question ? (
                <div
                  style={{
                    padding: "9px 11px",
                    borderRadius: 8,
                    background: "rgba(59, 130, 246, 0.11)",
                    border: "1px solid rgba(59, 130, 246, 0.28)",
                  }}
                >
                  <div
                    style={{
                      display: "flex",
                      alignItems: "center",
                      justifyContent: "space-between",
                      marginBottom: 4,
                      fontSize: 11,
                      color: "#93c5fd",
                    }}
                  >
                    <strong className="tcer-num">
                      用户提问 U{clampedTurnIdx + 1}
                    </strong>
                    <CopyButton
                      text={activeTurn.question.text}
                      label="复制"
                      className="btn btn-xs btn-ghost"
                    />
                  </div>
                  <div
                    style={{
                      fontSize: 12.5,
                      lineHeight: 1.55,
                      whiteSpace: "pre-wrap",
                      color: "var(--fg-primary)",
                    }}
                  >
                    {activeTurn.question.text}
                  </div>
                </div>
              ) : (
                <div
                  style={{
                    padding: "7px 10px",
                    borderRadius: 6,
                    background: "rgba(255,255,255,0.03)",
                    fontSize: 11.5,
                    color: "var(--fg-muted)",
                  }}
                >
                  U{clampedTurnIdx + 1} 为工具续跑或系统触发轮次（无直接用户文本）
                </div>
              )}

              {/* Steps: Thinking + Tool Calls + Inline Diffs */}
              {activeTurn.steps && activeTurn.steps.length > 0 && (
                <div style={{ display: "flex", flexDirection: "column", gap: 6 }}>
                  <div
                    style={{
                      fontSize: 11,
                      fontWeight: 650,
                      color: "var(--fg-muted)",
                      display: "flex",
                      alignItems: "center",
                      justifyContent: "space-between",
                    }}
                  >
                    <span>
                      本轮原子执行步骤 ({activeTurn.steps.length})
                    </span>
                    {activeTurn.steps.some((s) => s.kind === "thinking") && (
                      <button
                        type="button"
                        className="btn-link"
                        style={{ fontSize: 11 }}
                        onClick={() => setShowThinking((v) => !v)}
                      >
                        {showThinking ? "折叠思考链" : "展开思考链"}
                      </button>
                    )}
                  </div>

                  {activeTurn.steps.map((st) => {
                    if (st.kind === "thinking") {
                      if (!showThinking) return null;
                      return (
                        <div
                          key={st.id}
                          style={{
                            padding: "7px 10px",
                            borderRadius: 6,
                            background: "rgba(6, 182, 212, 0.08)",
                            border: "1px solid rgba(6, 182, 212, 0.24)",
                            fontSize: 11.5,
                            color: "var(--fg-secondary)",
                            whiteSpace: "pre-wrap",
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

                      return (
                        <div
                          key={st.id}
                          style={{
                            borderRadius: 7,
                            border: `1px solid ${
                              isErr
                                ? "rgba(239, 68, 68, 0.42)"
                                : "var(--border-subtle)"
                            }`,
                            background: "rgba(18, 22, 32, 0.84)",
                            overflow: "hidden",
                          }}
                        >
                          <button
                            type="button"
                            onClick={() =>
                              setOpenSteps((prev) => ({
                                ...prev,
                                [st.id]: !isExpanded,
                              }))
                            }
                            style={{
                              appearance: "none",
                              border: "none",
                              background: "transparent",
                              width: "100%",
                              padding: "6px 9px",
                              display: "flex",
                              alignItems: "center",
                              justifyContent: "space-between",
                              gap: 6,
                              cursor: "pointer",
                              color: "var(--fg-primary)",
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
                                <ChevronDown size={12} />
                              ) : (
                                <ChevronRight size={12} />
                              )}
                              <Terminal
                                size={11.5}
                                style={{
                                  color: isErr ? "#f87171" : "#38bdf8",
                                  flexShrink: 0,
                                }}
                              />
                              <span
                                style={{
                                  fontSize: 11.5,
                                  fontWeight: 600,
                                  flexShrink: 0,
                                }}
                              >
                                {c.title || c.raw_name}
                              </span>
                              {c.detail && (
                                <span
                                  className="tcer-mono"
                                  style={{
                                    fontSize: 11,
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
                              {c.diff && (
                                <span
                                  className="tcer-num"
                                  style={{ fontSize: 10.5 }}
                                >
                                  <span style={{ color: "#86efac" }}>
                                    +{c.diff.added}
                                  </span>{" "}
                                  <span style={{ color: "#fca5a5" }}>
                                    -{c.diff.removed}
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
                                padding: "0 9px 9px",
                                display: "flex",
                                flexDirection: "column",
                                gap: 6,
                              }}
                            >
                              {loadedDiff ? (
                                <DiffViewer
                                  lines={loadedDiff.lines}
                                  rawDiff={loadedDiff.raw_diff}
                                  newCode={loadedDiff.new_code}
                                />
                              ) : (
                                <>
                                  {c.input_preview && (
                                    <pre
                                      className="tcer-mono"
                                      style={{
                                        margin: 0,
                                        padding: "6px 8px",
                                        borderRadius: 5,
                                        background: "#0a0d13",
                                        fontSize: 11,
                                        color: "var(--fg-secondary)",
                                        maxHeight: 130,
                                        overflow: "auto",
                                        whiteSpace: "pre-wrap",
                                        wordBreak: "break-all",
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
                                          : "#0a0d13",
                                        fontSize: 11,
                                        color: isErr
                                          ? "#fecaca"
                                          : "var(--fg-muted)",
                                        maxHeight: 150,
                                        overflow: "auto",
                                        whiteSpace: "pre-wrap",
                                        wordBreak: "break-all",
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
              )}

              {/* Assistant Final Reply */}
              {activeTurn.final_reply?.text && (
                <div
                  style={{
                    padding: "10px 12px",
                    borderRadius: 8,
                    background: "var(--bg-2)",
                    border: "1px solid var(--border-default)",
                  }}
                >
                  <div
                    style={{
                      display: "flex",
                      alignItems: "center",
                      justifyContent: "space-between",
                      marginBottom: 6,
                      fontSize: 11,
                      color: "var(--fg-secondary)",
                    }}
                  >
                    <span
                      style={{
                        display: "inline-flex",
                        alignItems: "center",
                        gap: 5,
                        fontWeight: 600,
                        color: "var(--fg-primary)",
                      }}
                    >
                      <Sparkles
                        size={11.5}
                        style={{ color: "var(--accent-native-bright)" }}
                      />
                      <span>助手回复</span>
                    </span>
                    <CopyButton
                      text={activeTurn.final_reply.text}
                      label="复制"
                      className="btn btn-xs btn-ghost"
                    />
                  </div>
                  <MarkdownBlock text={activeTurn.final_reply.text} />
                </div>
              )}
            </>
          )}
        </div>

        {/* Subtle Shortcut Footer */}
        <div
          style={{
            padding: "5px 12px",
            background: "var(--bg-1)",
            borderTop: "1px solid var(--border-subtle)",
            display: "flex",
            alignItems: "center",
            justifyContent: "space-between",
            fontSize: 10.5,
            color: "var(--fg-muted)",
          }}
        >
          <span style={{ display: "inline-flex", alignItems: "center", gap: 5 }}>
            <Keycap>J</Keycap>
            <Keycap>K</Keycap>
            <span>步进回合与左图同步高亮</span>
          </span>
          <span style={{ display: "inline-flex", alignItems: "center", gap: 4 }}>
            <Keycap>Esc</Keycap>
            <span>收起</span>
          </span>
        </div>
      </div>
    </aside>
  );
}

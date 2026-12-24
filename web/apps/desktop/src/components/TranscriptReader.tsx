import React, { useEffect, useMemo, useRef, useState } from "react";
import { useVirtualizer } from "@tanstack/react-virtual";
import {
  Badge,
  CodeBlock,
  CopyButton,
  DiffViewer,
  Drawer,
  EmptyState,
  MarkdownBlock,
  SegmentedTabs,
  type ContentRef,
  type ToolCallBlock,
  type TranscriptRow,
  type TranscriptStep,
} from "@tcer/ui";
import {
  desktopApi,
  triggerBrowserDownload,
  type ToolDiffDto,
  type TranscriptBundleDto,
} from "../ipc";

function fmtTs(ts: number | null): string {
  if (!ts) return "";
  const d = new Date(ts);
  return d.toLocaleTimeString("zh-CN", {
    hour: "2-digit",
    minute: "2-digit",
    second: "2-digit",
  });
}

export function TranscriptReader({
  source,
  path,
  sessionId,
  jumpToTurn,
}: {
  source: string;
  path: string;
  sessionId: string | null;
  jumpToTurn?: number | null;
}) {
  const [bundle, setBundle] = useState<TranscriptBundleDto | null>(null);
  const [rows, setRows] = useState<TranscriptRow[]>([]);
  const [loading, setLoading] = useState(false);
  const [error, setError] = useState<string | null>(null);

  const [view, setView] = useState<"all" | "conversation" | "changes">("all");
  const [expandAll, setExpandAll] = useState(false);
  const [showInjected, setShowInjected] = useState(false);
  const [query, setQuery] = useState("");
  const [matchCount, setMatchCount] = useState<number | null>(null);
  const [turnOverrides, setTurnOverrides] = useState<Record<string, boolean>>({});
  const [stepOverrides, setStepOverrides] = useState<Record<string, boolean>>({});

  const [lazyTexts, setLazyTexts] = useState<Record<string, string>>({});
  const [lazyDiffs, setLazyDiffs] = useState<Record<string, ToolDiffDto>>({});
  const [filesDrawerOpen, setFilesDrawerOpen] = useState(false);

  const parentRef = useRef<HTMLDivElement | null>(null);

  // Initial load when session changes
  useEffect(() => {
    let cancelled = false;
    setLoading(true);
    setError(null);
    setTurnOverrides({});
    setStepOverrides({});
    setLazyTexts({});
    setLazyDiffs({});
    desktopApi
      .loadTranscript({
        source,
        path,
        sessionId,
        view: "all",
        expandAll: false,
        showInjected: false,
      })
      .then((res) => {
        if (cancelled) return;
        setBundle(res);
        setRows(res.rows);
        setView("all");
        setExpandAll(false);
        setShowInjected(false);
        setQuery("");
        setMatchCount(null);
      })
      .catch((err) => {
        if (!cancelled) setError(String(err));
      })
      .finally(() => {
        if (!cancelled) setLoading(false);
      });
    return () => {
      cancelled = true;
    };
  }, [source, path, sessionId]);

  // Fast row re-flattening in Rust when filters/overrides/search change
  const refreshSlice = async (next: {
    view?: "all" | "conversation" | "changes";
    expandAll?: boolean;
    turnOverrides?: Record<string, boolean>;
    stepOverrides?: Record<string, boolean>;
    query?: string;
    showInjected?: boolean;
  }) => {
    if (!bundle) return;
    const v = next.view ?? view;
    const ea = next.expandAll ?? expandAll;
    const to = next.turnOverrides ?? turnOverrides;
    const so = next.stepOverrides ?? stepOverrides;
    const q = next.query ?? query;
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
      setRows(slice.rows);
      setMatchCount(
        slice.search_hits
          ? (slice.search_hits.total ?? slice.search_hits.total_matches ?? 0)
          : null,
      );
    } catch (err) {
      setError(String(err));
    }
  };

  const turnByIdx = useMemo(() => {
    const m = new Map<number, TranscriptBundleDto["transcript"]["turns"][number]>();
    if (bundle) {
      for (const t of bundle.transcript.turns) {
        m.set(t.index, t);
      }
    }
    return m;
  }, [bundle]);

  const virtualizer = useVirtualizer({
    count: rows.length,
    getScrollElement: () => parentRef.current,
    estimateSize: (idx) => {
      const r = rows[idx];
      if (!r) return 64;
      if (r.kind === "turn_divider") return 20;
      if (r.kind === "timeline") return 46;
      if (r.kind === "step") return r.expanded ? 220 : 44;
      return 120;
    },
    overscan: 10,
  });

  const scrollToTurn = (turnIdx: number) => {
    const targetRow = rows.findIndex((r) => r.turn === turnIdx);
    if (targetRow >= 0) {
      virtualizer.scrollToIndex(targetRow, { align: "start" });
    }
  };

  useEffect(() => {
    if (jumpToTurn !== undefined && jumpToTurn !== null && rows.length > 0) {
      scrollToTurn(jumpToTurn);
    }
  }, [jumpToTurn, rows.length]);

  const handleLoadFullContent = async (key: string, ref: ContentRef | null) => {
    if (!ref) return;
    try {
      const full = await desktopApi.readTranscriptContent(ref);
      setLazyTexts((prev) => ({ ...prev, [key]: full }));
    } catch (err) {
      setLazyTexts((prev) => ({ ...prev, [key]: `读取失败：${String(err)}` }));
    }
  };

  const handleLoadToolDiff = async (key: string, callBlock: ToolCallBlock) => {
    try {
      const diff = await desktopApi.parseToolDiff(callBlock, true);
      if (diff) {
        setLazyDiffs((prev) => ({ ...prev, [key]: diff }));
      }
    } catch {
      // ignore
    }
  };

  const handleExportMd = async (turnIdx?: number | null) => {
    try {
      const res = await desktopApi.exportTranscriptMarkdown(turnIdx ?? null, true);
      triggerBrowserDownload(res.filename, res.mime_type, res.content);
    } catch (err) {
      setError(String(err));
    }
  };

  if (loading) {
    return (
      <div className="card" style={{ padding: 28, textAlign: "center" }}>
        正在解码会话转录与逐回合遥测 AST…
      </div>
    );
  }

  if (error) {
    return (
      <EmptyState
        title="会话转录加载失败"
        description={error}
      />
    );
  }

  if (!bundle) {
    return <EmptyState title="请选择一个会话以查看完整转录" />;
  }

  const renderStepDetail = (step: TranscriptStep) => {
    if (step.kind === "tool") {
      const diffKey = `diff:${step.id}`;
      const loadedDiff = lazyDiffs[diffKey];
      const inputKey = `in:${step.id}`;
      const outKey = `out:${step.id}`;
      const callObj = step.call;
      return (
        <div style={{ display: "flex", flexDirection: "column", gap: 8, marginTop: 8 }}>
          {callObj && (
            <div style={{ display: "flex", alignItems: "center", gap: 8, flexWrap: "wrap" }}>
              <Badge tone="neutral">{callObj.raw_name}</Badge>
              {callObj.detail && (
                <span className="tcer-mono" style={{ fontSize: 11.5, color: "var(--fg-secondary)" }}>
                  {callObj.detail}
                </span>
              )}
              {(callObj.diff || callObj.kind === "edit" || callObj.kind === "write") &&
                !loadedDiff && (
                  <button
                    type="button"
                    className="btn btn-sm btn-primary"
                    onClick={() => handleLoadToolDiff(diffKey, callObj)}
                  >
                    展开代码变更 Diff
                  </button>
                )}
              {callObj.input_full && !lazyTexts[inputKey] && (
                <button
                  type="button"
                  className="btn btn-sm"
                  onClick={() => handleLoadFullContent(inputKey, callObj.input_full)}
                >
                  加载完整入参 ({callObj.input_total_len} 字节)
                </button>
              )}
            </div>
          )}

          {loadedDiff ? (
            <DiffViewer
              title={callObj?.detail || callObj?.title || "代码变更"}
              lines={loadedDiff.lines}
              rawDiff={loadedDiff.raw_diff}
              newCode={loadedDiff.new_code}
            />
          ) : (
            callObj?.input_preview && (
              <CodeBlock
                title="调用参数"
                code={lazyTexts[inputKey] || callObj.input_preview}
                maxHeight={240}
              />
            )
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
                  style={{
                    color:
                      step.result.status === "error"
                        ? "#fca5a5"
                        : "var(--fg-secondary)",
                  }}
                >
                  执行结果 ({step.result.line_count} 行
                  {step.result.exit_code !== null
                    ? `，退出码 ${step.result.exit_code}`
                    : ""}
                  {step.result.duration_ms !== null
                    ? `，耗时 ${(step.result.duration_ms / 1000).toFixed(1)}s`
                    : ""}
                  )
                </span>
                {step.result.truncated && step.result.full && !lazyTexts[outKey] && (
                  <button
                    type="button"
                    className="btn btn-sm"
                    onClick={() =>
                      handleLoadFullContent(outKey, step.result?.full ?? null)
                    }
                  >
                    加载完整输出 ({step.result.total_len} 字节)
                  </button>
                )}
              </div>
              {(lazyTexts[outKey] || step.result.preview) && (
                <CodeBlock
                  title="工具输出"
                  code={lazyTexts[outKey] || step.result.preview}
                  maxHeight={260}
                />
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
                onClick={() => handleLoadFullContent(tk, fullRef)}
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
        <div style={{ marginTop: 6, display: "flex", flexDirection: "column", gap: 4 }}>
          {(step.children || []).map((ch) => (
            <div
              key={ch.id}
              style={{
                padding: "5px 9px",
                borderRadius: 5,
                background: "rgba(255,255,255,0.03)",
                fontSize: 12,
                display: "flex",
                justifyContent: "space-between",
              }}
            >
              <span>
                <strong>{ch.call?.title || ch.call?.raw_name || "工具调用"}</strong>{" "}
                <span className="tcer-mono" style={{ color: "var(--fg-secondary)" }}>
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
        <div style={{ marginTop: 4, fontSize: 12, color: "var(--fg-secondary)" }}>
          {step.body || step.block?.text || step.block?.kind || ""}
        </div>
      );
    }

    return null;
  };

  const stepHeadline = (step: TranscriptStep): string => {
    if (step.kind === "tool") {
      const c = step.call;
      if (!c) return "工具返回结果";
      return `${c.title || c.raw_name}${c.detail ? ` — ${c.detail}` : ""}`;
    }
    if (step.kind === "thinking") {
      const dur = step.block?.duration_ms ?? step.duration_ms ?? null;
      return `推理思考${dur ? ` (${(dur / 1000).toFixed(1)}s)` : ""}`;
    }
    if (step.kind === "merged") {
      return `聚合探索 (${(step.children || []).length} 步)`;
    }
    if (step.kind === "note") {
      return `中间说明：${(step.text || "").slice(0, 72)}`;
    }
    if (step.kind === "event") {
      return `事件：${step.block?.kind || ""}`;
    }
    return `图像 (${step.image?.media_type || step.media_type || "image"})`;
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
        <div style={{ display: "flex", alignItems: "center", gap: 10, flexWrap: "wrap" }}>
          <SegmentedTabs
            tabs={[
              { id: "all", label: "全部轨迹" },
              { id: "conversation", label: "仅对话" },
              { id: "changes", label: "仅代码变更" },
            ]}
            active={view}
            onChange={(v) => {
              setView(v);
              refreshSlice({ view: v });
            }}
          />

          <input
            type="search"
            className="input"
            placeholder="全文检索对话、命令或代码…"
            style={{ width: 220 }}
            value={query}
            onChange={(e) => {
              const q = e.target.value;
              setQuery(q);
              refreshSlice({ query: q });
            }}
          />
          {matchCount !== null && (
            <Badge tone="native">命中 {matchCount} 处</Badge>
          )}
        </div>

        <div style={{ display: "flex", alignItems: "center", gap: 8, flexWrap: "wrap" }}>
          <button
            type="button"
            className="btn btn-sm"
            onClick={() => {
              const next = !expandAll;
              setExpandAll(next);
              setTurnOverrides({});
              setStepOverrides({});
              refreshSlice({ expandAll: next, turnOverrides: {}, stepOverrides: {} });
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
              refreshSlice({ showInjected: next });
            }}
          >
            {showInjected ? "隐藏系统注入" : "显示系统注入"}
          </button>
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
            onClick={() => handleExportMd(null)}
          >
            导出 Markdown
          </button>
        </div>
      </div>

      {/* Body: Left Turn Marker Rail + Right Virtualized Stream */}
      <div style={{ display: "flex", flex: 1, minHeight: 0 }}>
        {/* Left Turn Index Rail */}
        <div
          style={{
            width: 215,
            flexShrink: 0,
            borderRight: "1px solid var(--border-subtle)",
            overflowY: "auto",
            padding: 8,
            background: "rgba(11, 13, 18, 0.45)",
          }}
        >
          <div
            style={{
              fontSize: 11,
              fontWeight: 600,
              color: "var(--fg-muted)",
              padding: "2px 6px 8px",
            }}
          >
            回合导航 ({bundle.turn_index.length} 轮)
          </div>
          {bundle.turn_index.map((ti, idx) => {
            const tIdx = ti.turn_index ?? ti.index ?? idx;
            const tKey = ti.turn_id ?? ti.key ?? `turn-${tIdx}`;
            const qPrev = ti.question_preview ?? ti.preview ?? "";
            const tm = bundle.telemetries?.find((x) => x.turn_index === tIdx);
            const hasChange = Boolean(ti.has_change || tm?.has_code_change);
            const hasErr = Boolean(ti.has_error || ti.has_failure);
            return (
              <button
                key={tKey}
                type="button"
                className="tree-item"
                style={{ padding: "6px 8px", marginBottom: 2 }}
                onClick={() => scrollToTurn(tIdx)}
              >
                <div style={{ overflow: "hidden", textOverflow: "ellipsis" }}>
                  <div
                    style={{
                      display: "flex",
                      alignItems: "center",
                      gap: 5,
                      fontSize: 11.5,
                      fontWeight: 600,
                    }}
                  >
                    <span className="tcer-num">U{tIdx + 1}</span>
                    {hasChange && (
                      <span
                        title="包含文件编辑/写入"
                        style={{ color: "#22c55e", fontSize: 10 }}
                      >
                        ●
                      </span>
                    )}
                    {hasErr && (
                      <span
                        title="包含失败工具调用"
                        style={{ color: "#ef4444", fontSize: 10 }}
                      >
                        ▲
                      </span>
                    )}
                    {ti.aborted && (
                      <span style={{ color: "#f59e0b", fontSize: 10 }}>中断</span>
                    )}
                  </div>
                  <div
                    style={{
                      fontSize: 11,
                      color: "var(--fg-secondary)",
                      whiteSpace: "nowrap",
                      overflow: "hidden",
                      textOverflow: "ellipsis",
                    }}
                    title={qPrev}
                  >
                    {qPrev || "（无用户文本）"}
                  </div>
                </div>
              </button>
            );
          })}
        </div>

        {/* Virtualized Main Transcript Stream */}
        <div
          ref={parentRef}
          style={{
            flex: 1,
            overflowY: "auto",
            padding: "12px 18px",
            position: "relative",
          }}
        >
          <div
            style={{
              height: `${virtualizer.getTotalSize()}px`,
              width: "100%",
              position: "relative",
            }}
          >
            {virtualizer.getVirtualItems().map((vRow) => {
              const row = rows[vRow.index];
              if (!row) return null;
              const turnObj = turnByIdx.get(row.turn);

              return (
                <div
                  key={row.key}
                  data-index={vRow.index}
                  ref={virtualizer.measureElement}
                  style={{
                    position: "absolute",
                    top: 0,
                    left: 0,
                    width: "100%",
                    transform: `translateY(${vRow.start}px)`,
                    paddingBottom: 8,
                  }}
                >
                  {row.kind === "turn_divider" && (
                    <div
                      style={{
                        height: 1,
                        background: "var(--border-subtle)",
                        margin: "8px 0",
                      }}
                    />
                  )}

                  {row.kind === "question" && turnObj?.question && (
                    <div
                      style={{
                        background: "rgba(59, 130, 246, 0.11)",
                        border: "1px solid rgba(59, 130, 246, 0.3)",
                        borderRadius: 9,
                        padding: "11px 14px",
                      }}
                    >
                      <div
                        style={{
                          display: "flex",
                          alignItems: "center",
                          justifyContent: "space-between",
                          marginBottom: 6,
                          fontSize: 11.5,
                          color: "#93c5fd",
                        }}
                      >
                        <div style={{ display: "flex", alignItems: "center", gap: 10 }}>
                          <strong>用户提问 U{row.turn + 1}</strong>
                          {turnObj.question.ts && (
                            <span style={{ color: "var(--fg-muted)", fontWeight: 400 }}>
                              {fmtTs(turnObj.question.ts)}
                            </span>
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
                            onClick={() => handleExportMd(row.turn)}
                          >
                            导出本轮
                          </button>
                        </div>
                      </div>
                      <div style={{ whiteSpace: "pre-wrap", fontSize: 13 }}>
                        {turnObj.question.text}
                      </div>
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
                      }}
                      onClick={() => {
                        const nextTo = {
                          ...turnOverrides,
                          [turnObj.key]: !row.expanded,
                        };
                        setTurnOverrides(nextTo);
                        refreshSlice({ turnOverrides: nextTo });
                      }}
                    >
                      <span style={{ display: "flex", alignItems: "center", gap: 8 }}>
                        <span>{row.expanded ? "▾" : "▸"}</span>
                        <span>{row.text || `执行过程 (${row.summary.tool_count} 次工具调用)`}</span>
                        {row.summary.failure_count > 0 && (
                          <Badge tone="danger">
                            失败 {row.summary.failure_count}
                          </Badge>
                        )}
                        {(row.summary.added_lines > 0 ||
                          row.summary.removed_lines > 0) && (
                          <span className="tcer-num" style={{ fontSize: 11.5 }}>
                            <span style={{ color: "#86efac" }}>
                              +{row.summary.added_lines}
                            </span>{" "}
                            <span style={{ color: "#fca5a5" }}>
                              -{row.summary.removed_lines}
                            </span>
                          </span>
                        )}
                      </span>
                      <span
                        className="tcer-num"
                        style={{ fontSize: 11.5, color: "var(--fg-secondary)" }}
                      >
                        {row.summary.cost_usd !== null
                          ? `$${row.summary.cost_usd.toFixed(3)}`
                          : ""}
                      </span>
                    </button>
                  )}

                  {row.kind === "step" && (
                    <div
                      style={{
                        marginLeft: row.depth * 16 + 10,
                        padding: "7px 12px",
                        borderRadius: 7,
                        background: "rgba(21, 25, 35, 0.72)",
                        border: `1px solid ${
                          row.step.kind === "tool" && row.step.status === "error"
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
                        }}
                        onClick={() => {
                          const willExpand = !row.expanded;
                          const nextSo = {
                            ...stepOverrides,
                            [row.step.id]: willExpand,
                          };
                          setStepOverrides(nextSo);
                          refreshSlice({ stepOverrides: nextSo });
                          if (
                            willExpand &&
                            row.step.kind === "tool" &&
                            row.step.call &&
                            (row.step.call.diff ||
                              row.step.call.kind === "edit" ||
                              row.step.call.kind === "write") &&
                            !lazyDiffs[`diff:${row.step.id}`]
                          ) {
                            handleLoadToolDiff(`diff:${row.step.id}`, row.step.call);
                          }
                        }}
                      >
                        <div style={{ display: "flex", alignItems: "center", gap: 8 }}>
                          <span>{row.expanded ? "▾" : "▸"}</span>
                          <span style={{ fontWeight: 500, fontSize: 12.5 }}>
                            {stepHeadline(row.step)}
                          </span>
                        </div>
                        {row.step.kind === "tool" && (
                          <Badge
                            tone={
                              row.step.status === "error"
                                ? "danger"
                                : "neutral"
                            }
                          >
                            {row.step.status === "error"
                              ? "失败"
                              : row.step.status === "pending"
                                ? "执行中"
                                : "完成"}
                          </Badge>
                        )}
                      </div>
                      {row.expanded && renderStepDetail(row.step)}
                    </div>
                  )}

                  {row.kind === "final" && turnObj?.final_reply && (
                    <div
                      style={{
                        background: "var(--bg-2)",
                        border: "1px solid var(--border-default)",
                        borderRadius: 9,
                        padding: "12px 15px",
                      }}
                    >
                      <div
                        style={{
                          display: "flex",
                          alignItems: "center",
                          justifyContent: "space-between",
                          marginBottom: 6,
                          fontSize: 11.5,
                          color: "var(--fg-secondary)",
                        }}
                      >
                        <div style={{ display: "flex", alignItems: "center", gap: 10 }}>
                          <strong>AI 回复</strong>
                          {turnObj.final_reply.model && (
                            <span className="tcer-mono" style={{ color: "var(--fg-muted)" }}>
                              {turnObj.final_reply.model}
                            </span>
                          )}
                          {turnObj.final_reply.ts && (
                            <span style={{ color: "var(--fg-muted)" }}>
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
                        padding: "5px 12px",
                        borderRadius: 6,
                        background: "rgba(6, 182, 212, 0.08)",
                        border: "1px solid rgba(6, 182, 212, 0.25)",
                        fontSize: 11.5,
                        color: "#a5f3fc",
                      }}
                    >
                      系统事件：{row.body || row.block.text || row.block.kind}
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
                      [系统/编排器注入消息 #{row.message_index}]
                    </div>
                  )}
                </div>
              );
            })}
          </div>
        </div>
      </div>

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
                  <th className="num">新增</th>
                  <th className="num">删除</th>
                  <th>涉及回合</th>
                </tr>
              </thead>
              <tbody>
                {bundle.file_changes.map((fc) => {
                  const turnList = fc.turn_indices ?? fc.turns ?? [];
                  const opsList = Array.isArray(fc.ops) ? fc.ops : [];
                  return (
                    <tr key={fc.path}>
                      <td className="tcer-mono" style={{ fontSize: 12 }}>
                        {fc.display_path || fc.path}
                      </td>
                      <td>{opsList.join(", ")}</td>
                      <td className="num" style={{ color: "#86efac" }}>
                        +{fc.added}
                      </td>
                      <td className="num" style={{ color: "#fca5a5" }}>
                        -{fc.removed}
                      </td>
                      <td>
                        <div style={{ display: "flex", gap: 4, flexWrap: "wrap" }}>
                          {turnList.slice(0, 8).map((tIdx) => (
                            <button
                              key={tIdx}
                              type="button"
                              className="btn btn-sm"
                              onClick={() => {
                                setFilesDrawerOpen(false);
                                scrollToTurn(tIdx);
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

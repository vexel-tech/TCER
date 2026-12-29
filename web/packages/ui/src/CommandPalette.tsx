import { meteredText, netLinesText } from "./summaryValues";
import React, { useEffect, useId, useMemo, useRef, useState } from "react";
import {
  Archive,
  ArrowUpRight,
  BookOpen,
  Calendar,
  CloudUpload,
  Copy,
  Download,
  FileCode2,
  Folder,
  GitBranch,
  Layers,
  MessageSquare,
  RefreshCw,
  Search,
  Terminal,
  X,
} from "lucide-react";
import {
  SourceIcon,
  VendorIcon,
  formatProviderLabel,
  shortenModelId,
} from "./BrandIcons";
import {
  Badge,
  Keycap,
  copyToClipboardToast,
  dismissAllFloatingLayers,
  prettifyHomePath,
  useFocusTrap,
  useOverlayLayer,
} from "./primitives";
import type {
  GlobalFileHitDto,
  GlobalSearchResultsDto,
  GlobalSessionHitDto,
  GlobalWorkspaceHitDto,
  SpotlightPreviewDto,
} from "./types";

export interface CommandItem {
  id: string;
  group: string;
  label: string;
  hint?: string;
  shortcut?: string;
  keywords?: string;
  icon?: React.ReactNode;
  onRun: () => void;
}

export interface SpotlightPreviewRequest {
  source: string;
  path: string;
  sessionId?: string | null;
  turnIndex?: number | null;
  filePath?: string | null;
}

function resolveCommandIcon(cmd: CommandItem): React.ReactNode {
  if (cmd.icon) return cmd.icon;
  const id = cmd.id.toLowerCase();
  const grp = cmd.group.toLowerCase();
  if (id.startsWith("src-")) {
    const src = id.slice(4);
    if (src === "native-all" || src === "all" || src === "native") {
      return <Layers size={14} />;
    }
    return <SourceIcon source={src} size={14} />;
  }
  if (id.includes("orch")) return <GitBranch size={14} />;
  if (id.includes("rollup")) return <Layers size={14} />;
  if (id.includes("term")) return <BookOpen size={14} />;
  if (id.includes("artifact")) return <Archive size={14} />;
  if (id.includes("weekly")) return <Calendar size={14} />;
  if (id.includes("export")) return <Download size={14} />;
  if (id.includes("upload")) return <CloudUpload size={14} />;
  if (id.includes("update") || id.includes("refresh")) return <RefreshCw size={14} />;
  if (grp.includes("项目") || id.startsWith("proj-")) return <Folder size={14} />;
  if (grp.includes("会话") || id.startsWith("sess-")) return <MessageSquare size={14} />;
  return <Terminal size={14} />;
}

type UnifiedEntry =
  | { kind: "cmd"; section: string; id: string; cmd: CommandItem }
  | { kind: "ws"; section: string; id: string; ws: GlobalWorkspaceHitDto }
  | { kind: "sess"; section: string; id: string; sess: GlobalSessionHitDto }
  | { kind: "file"; section: string; id: string; file: GlobalFileHitDto };

const PREVIEW_MAP_LRU_CAP = 40;

export function CommandPalette({
  open,
  onClose,
  commands,
  onGlobalSearch,
  onPickWorkspace,
  onPickSession,
  onOpenSessionTranscript,
  onPickFile,
  onPreviewTarget,
}: {
  open: boolean;
  onClose: () => void;
  commands: CommandItem[];
  onGlobalSearch?: (query: string) => Promise<GlobalSearchResultsDto>;
  onPickWorkspace?: (ws: GlobalWorkspaceHitDto) => void;
  onPickSession?: (sess: GlobalSessionHitDto) => void;
  onOpenSessionTranscript?: (sess: GlobalSessionHitDto) => void;
  onPickFile?: (file: GlobalFileHitDto) => void;
  onPreviewTarget?: (req: SpotlightPreviewRequest) => Promise<SpotlightPreviewDto>;
}) {
  const [query, setQuery] = useState("");
  const [activeIdx, setActiveIdx] = useState(0);
  const [globalRes, setGlobalRes] = useState<GlobalSearchResultsDto | null>(
    null,
  );
  const [searching, setSearching] = useState(false);
  const [previewMap, setPreviewMap] = useState<
    Record<string, SpotlightPreviewDto>
  >({});
  const [loadingPreviewKey, setLoadingPreviewKey] = useState<string | null>(
    null,
  );

  const panelRef = useRef<HTMLDivElement | null>(null);
  const inputRef = useRef<HTMLInputElement | null>(null);
  const itemRefs = useRef<(HTMLButtonElement | null)[]>([]);
  const reqSeqRef = useRef(0);
  const previewSeqRef = useRef(0);
  const mouseDownOnBackdropRef = useRef(false);
  const titleId = useId();

  useOverlayLayer(open, onClose);
  useFocusTrap(open, panelRef, inputRef);

  useEffect(() => {
    if (open) {
      dismissAllFloatingLayers();
      setQuery("");
      setActiveIdx(0);
      const timer = window.setTimeout(() => inputRef.current?.focus(), 10);
      return () => window.clearTimeout(timer);
    } else {
      setSearching(false);
      setGlobalRes(null);
      setPreviewMap({});
      setLoadingPreviewKey(null);
    }
  }, [open]);

  useEffect(() => {
    if (!open || !onGlobalSearch) return;
    const seq = ++reqSeqRef.current;
    setGlobalRes(null);
    setSearching(true);
    const delay = query.trim() === "" ? 0 : 80;
    const timer = window.setTimeout(() => {
      onGlobalSearch(query)
        .then((res) => {
          if (seq === reqSeqRef.current) {
            setGlobalRes(res);
          }
        })
        .catch(() => {})
        .finally(() => {
          if (seq === reqSeqRef.current) {
            setSearching(false);
          }
        });
    }, delay);
    return () => {
      reqSeqRef.current += 1;
      window.clearTimeout(timer);
    };
  }, [open, query, onGlobalSearch]);

  const filteredCommands = useMemo(() => {
    const q = query.trim().toLowerCase();
    const base = onGlobalSearch
      ? commands.filter(
          (c) => !c.id.startsWith("proj-") && !c.id.startsWith("sess-"),
        )
      : commands;
    if (!q) return base.slice(0, 8);
    const terms = q.split(/\s+/).filter(Boolean);
    return base.filter((c) => {
      const hay = `${c.label} ${c.group} ${c.hint || ""} ${c.keywords || ""}`.toLowerCase();
      return terms.every((t) => hay.includes(t));
    });
  }, [commands, query, onGlobalSearch]);

  const unified = useMemo<UnifiedEntry[]>(() => {
    const list: UnifiedEntry[] = [];
    const hasQuery = query.trim().length > 0;

    const cmdSlice = hasQuery ? filteredCommands.slice(0, 5) : filteredCommands;
    for (const c of cmdSlice) {
      list.push({
        kind: "cmd",
        section: "快捷命令与视图导航",
        id: `cmd:${c.id}`,
        cmd: c,
      });
    }

    if (globalRes) {
      for (const ws of globalRes.workspaces) {
        list.push({
          kind: "ws",
          section: hasQuery ? "跨源工作区命中" : "最近活跃工作区",
          id: `ws:${ws.plane}:${ws.workspace_key}`,
          ws,
        });
      }
      for (const s of globalRes.sessions) {
        list.push({
          kind: "sess",
          section: hasQuery ? "跨工作区会话与提问命中" : "最近跨源会话",
          id: `sess:${s.source}:${s.path}:${s.session_id ?? s.title}`,
          sess: s,
        });
      }
      for (const f of globalRes.files) {
        list.push({
          kind: "file",
          section: "代码变更与触达文件直达",
          id: `file:${f.source}:${f.session_path}:${f.session_id ?? ""}:${f.file_path}:${f.turn_index}`,
          file: f,
        });
      }
    }

    return list;
  }, [filteredCommands, globalRes, query]);

  useEffect(() => {
    setActiveIdx(0);
  }, [query, globalRes]);

  useEffect(() => {
    if (activeIdx >= unified.length && unified.length > 0) {
      setActiveIdx(0);
    }
  }, [activeIdx, unified.length]);

  useEffect(() => {
    if (!open) return;
    const el = itemRefs.current[activeIdx];
    if (el && typeof el.scrollIntoView === "function") {
      el.scrollIntoView({ block: "nearest" });
    }
  }, [activeIdx, open]);

  const activeEntry = unified[activeIdx] ?? null;

  const activePreviewReq = useMemo<{
    cacheKey: string;
    req: SpotlightPreviewRequest;
  } | null>(() => {
    if (!activeEntry) return null;
    if (activeEntry.kind === "sess") {
      const s = activeEntry.sess;
      if (!s.path) return null;
      return {
        cacheKey: `sess:${s.source}:${s.path}:${s.session_id || ""}`,
        req: {
          source: s.source,
          path: s.path,
          sessionId: s.session_id,
        },
      };
    }
    if (activeEntry.kind === "file") {
      const f = activeEntry.file;
      if (!f.session_path) return null;
      return {
        cacheKey: `file:${f.source}:${f.session_path}:${f.session_id || ""}:${f.turn_index}:${f.file_path}`,
        req: {
          source: f.source,
          path: f.session_path,
          sessionId: f.session_id,
          turnIndex: f.turn_index,
          filePath: f.file_path,
        },
      };
    }
    return null;
  }, [activeEntry]);

  useEffect(() => {
    if (!open || !onPreviewTarget || !activePreviewReq) return;
    if (previewMap[activePreviewReq.cacheKey]) return;
    const seq = ++previewSeqRef.current;
    const key = activePreviewReq.cacheKey;
    const timer = window.setTimeout(() => {
      setLoadingPreviewKey(key);
      onPreviewTarget(activePreviewReq.req)
        .then((dto) => {
          if (seq !== previewSeqRef.current) return;
          setPreviewMap((prev) => {
            const next: Record<string, SpotlightPreviewDto> = { ...prev };
            delete next[key];
            next[key] = dto;
            const keys = Object.keys(next);
            if (keys.length > PREVIEW_MAP_LRU_CAP) {
              delete next[keys[0]];
            }
            return next;
          });
        })
        .catch(() => {})
        .finally(() => {
          if (seq === previewSeqRef.current) {
            setLoadingPreviewKey((cur) => (cur === key ? null : cur));
          }
        });
    }, 55);
    return () => {
      previewSeqRef.current += 1;
      window.clearTimeout(timer);
    };
  }, [open, onPreviewTarget, activePreviewReq, previewMap]);

  if (!open) return null;

  const runEntry = (entry: UnifiedEntry, directTranscript = false) => {
    onClose();
    if (entry.kind === "cmd") {
      entry.cmd.onRun();
    } else if (entry.kind === "ws") {
      onPickWorkspace?.(entry.ws);
    } else if (entry.kind === "sess") {
      if (directTranscript && onOpenSessionTranscript) {
        onOpenSessionTranscript(entry.sess);
      } else {
        onPickSession?.(entry.sess);
      }
    } else if (entry.kind === "file") {
      onPickFile?.(entry.file);
    }
  };

  const handleKeyDown = (e: React.KeyboardEvent) => {
    if (e.nativeEvent.isComposing || e.keyCode === 229) return;
    if (e.key === "ArrowDown") {
      e.preventDefault();
      e.stopPropagation();
      setActiveIdx((i) => (unified.length === 0 ? 0 : (i + 1) % unified.length));
    } else if (e.key === "ArrowUp") {
      e.preventDefault();
      e.stopPropagation();
      setActiveIdx((i) =>
        unified.length === 0 ? 0 : (i - 1 + unified.length) % unified.length,
      );
    } else if (e.key === "Enter" && unified[activeIdx]) {
      e.preventDefault();
      e.stopPropagation();
      runEntry(unified[activeIdx], e.ctrlKey || e.metaKey);
    }
  };

  const activePreview = activePreviewReq
    ? previewMap[activePreviewReq.cacheKey] ?? null
    : null;
  const isPreviewLoading =
    activePreviewReq !== null &&
    loadingPreviewKey === activePreviewReq.cacheKey &&
    !activePreview;

  return (
    <div
      className="modal-backdrop tcer-dialog-backdrop"
      onMouseDown={(e) => {
        mouseDownOnBackdropRef.current = e.target === e.currentTarget;
      }}
      onClick={(e) => {
        if (mouseDownOnBackdropRef.current && e.target === e.currentTarget) {
          onClose();
        }
        mouseDownOnBackdropRef.current = false;
      }}
    >
      <div
        ref={panelRef}
        role="dialog"
        aria-modal="true"
        aria-labelledby={titleId}
        className="modal-panel cmdk-split-modal tcer-dialog-glass"
        tabIndex={-1}
        style={{ alignSelf: "flex-start", marginTop: "6.5vh", outline: "none" }}
        onClick={(e) => e.stopPropagation()}
        onKeyDown={handleKeyDown}
      >
        <span
          id={titleId}
          style={{
            position: "absolute",
            width: 1,
            height: 1,
            padding: 0,
            margin: -1,
            overflow: "hidden",
            clip: "rect(0, 0, 0, 0)",
            whiteSpace: "nowrap",
            border: 0,
          }}
        >
          跨源全局命令面板与实时检索
        </span>
        {/* Top Spotlight Input Bar */}
        <div
          style={{
            padding: "11px 15px",
            borderBottom: "1px solid var(--border-subtle)",
            background: "var(--bg-3)",
            display: "flex",
            alignItems: "center",
            gap: 10,
          }}
        >
          <Search size={15} style={{ color: "var(--fg-muted)", flexShrink: 0 }} />
          <input
            ref={inputRef}
            type="text"
            className="input"
            aria-label="跨全部工作区搜索项目、会话标题、用户提问、变更文件路径或快捷命令"
            style={{
              flex: 1,
              fontSize: 13.5,
              padding: "6px 10px",
              background: "var(--bg-1)",
            }}
            placeholder="跨全部工作区搜索项目、会话标题、用户提问、变更文件路径或快捷命令…"
            value={query}
            onChange={(e) => {
              setGlobalRes(null);
              setQuery(e.target.value);
            }}
          />
          <span
            className="wb-pane-count tcer-num"
            title={`共 ${unified.length} 项匹配结果`}
          >
            {searching ? "…" : unified.length}
          </span>
          <button
            type="button"
            className="icon-btn"
            aria-label="关闭"
            title="关闭"
            onClick={onClose}
          >
            <X size={15} />
          </button>
        </div>

        {/* Dual-Pane Raycast Split Stage */}
        <div className="cmdk-split-grid">
          {/* Left Column: Navigable Hit List */}
          <div className="cmdk-list-pane">
            {unified.length === 0 ? (
              <div
                style={{
                  padding: "36px 14px",
                  textAlign: "center",
                  color: "var(--fg-muted)",
                  fontSize: 12.5,
                }}
              >
                {searching
                  ? "正在跨源检索本地遥测索引…"
                  : "无匹配命令、工作区、会话或变更文件"}
              </div>
            ) : (
              unified.map((entry, idx) => {
                const showSection =
                  idx === 0 || unified[idx - 1].section !== entry.section;
                const isAct = idx === activeIdx;

                return (
                  <React.Fragment key={entry.id}>
                    {showSection && (
                      <div className="cmd-group-heading">
                        <span>{entry.section}</span>
                      </div>
                    )}

                    {entry.kind === "cmd" && (
                      <button
                        ref={(el) => {
                          itemRefs.current[idx] = el;
                        }}
                        type="button"
                        className={`tree-item ${isAct ? "active" : ""}`}
                        style={{ padding: "7px 10px 7px 11px" }}
                        onMouseEnter={() => setActiveIdx(idx)}
                        onClick={() => runEntry(entry)}
                      >
                        <div
                          style={{
                            display: "flex",
                            alignItems: "center",
                            gap: 8,
                            minWidth: 0,
                            overflow: "hidden",
                          }}
                        >
                          <span
                            style={{
                              display: "inline-flex",
                              alignItems: "center",
                              justifyContent: "center",
                              width: 17,
                              color: isAct
                                ? "var(--fg-white)"
                                : "var(--fg-secondary)",
                              flexShrink: 0,
                            }}
                          >
                            {resolveCommandIcon(entry.cmd)}
                          </span>
                          <span
                            style={{
                              fontSize: 10.5,
                              color: "var(--fg-muted)",
                              minWidth: 46,
                              flexShrink: 0,
                            }}
                          >
                            {entry.cmd.group}
                          </span>
                          <span
                            style={{
                              fontWeight: 500,
                              overflow: "hidden",
                              textOverflow: "ellipsis",
                              whiteSpace: "nowrap",
                            }}
                          >
                            {entry.cmd.label}
                          </span>
                        </div>
                        {entry.cmd.shortcut && (
                          <Keycap>{entry.cmd.shortcut}</Keycap>
                        )}
                      </button>
                    )}

                    {entry.kind === "ws" && (
                      <button
                        ref={(el) => {
                          itemRefs.current[idx] = el;
                        }}
                        type="button"
                        className={`tree-item ${isAct ? "active" : ""}`}
                        style={{ padding: "7px 10px 7px 11px" }}
                        onMouseEnter={() => setActiveIdx(idx)}
                        onClick={() => runEntry(entry)}
                      >
                        <div
                          style={{
                            display: "flex",
                            alignItems: "center",
                            gap: 8,
                            minWidth: 0,
                            overflow: "hidden",
                          }}
                        >
                          <span className="ws-source-stack">
                            {entry.ws.icon_keys.slice(0, 4).map((ik, i) => (
                              <span key={`${ik}-${i}`} className="ws-source-chip">
                                <SourceIcon
                                  source={entry.ws.sources[i] || ik}
                                  iconKey={ik}
                                  size={12}
                                />
                              </span>
                            ))}
                          </span>
                          <span
                            style={{
                              fontWeight: 600,
                              overflow: "hidden",
                              textOverflow: "ellipsis",
                              whiteSpace: "nowrap",
                            }}
                          >
                            {entry.ws.display_name.split(/[\\/]/).pop() ||
                              entry.ws.display_name}
                          </span>
                        </div>
                        <span className="ws-count-pill tcer-num">
                          {entry.ws.session_count} 会话
                        </span>
                      </button>
                    )}

                    {entry.kind === "sess" && (
                      <button
                        ref={(el) => {
                          itemRefs.current[idx] = el;
                        }}
                        type="button"
                        className={`tree-item ${isAct ? "active" : ""}`}
                        style={{
                          padding: "7px 10px 7px 11px",
                          flexDirection: "column",
                          alignItems: "stretch",
                          gap: 3,
                        }}
                        onMouseEnter={() => setActiveIdx(idx)}
                        onClick={() => runEntry(entry)}
                      >
                        <div
                          style={{
                            display: "flex",
                            alignItems: "center",
                            justifyContent: "space-between",
                            gap: 8,
                            width: "100%",
                          }}
                        >
                          <div
                            style={{
                              display: "flex",
                              alignItems: "center",
                              gap: 6,
                              minWidth: 0,
                              overflow: "hidden",
                            }}
                          >
                            <SourceIcon
                              source={entry.sess.source}
                              iconKey={entry.sess.icon_key}
                              size={13}
                            />
                            {entry.sess.model && (
                              <VendorIcon model={entry.sess.model} size={13} />
                            )}
                            <span
                              style={{
                                fontSize: 10.5,
                                padding: "0 5px",
                                borderRadius: 4,
                                background: "rgba(255,255,255,0.06)",
                                color: "var(--fg-secondary)",
                                flexShrink: 0,
                              }}
                            >
                              {entry.sess.workspace_name}
                            </span>
                            <span
                              style={{
                                fontWeight: 550,
                                overflow: "hidden",
                                textOverflow: "ellipsis",
                                whiteSpace: "nowrap",
                              }}
                            >
                              {entry.sess.title}
                            </span>
                          </div>
                          <div
                            className="tcer-num"
                            style={{
                              display: "inline-flex",
                              alignItems: "center",
                              gap: 7,
                              fontSize: 11,
                              flexShrink: 0,
                            }}
                          >
                            <span
                              style={{
                                color:
                                  entry.sess.net_loc > 0
                                    ? "#86efac"
                                    : "var(--fg-muted)",
                              }}
                            >
                              {netLinesText(entry.sess, false)}
                            </span>
                            <span style={{ color: "var(--metric-cost)" }}>
                              {meteredText(entry.sess, "cost")}
                            </span>
                          </div>
                        </div>
                        {entry.sess.match_snippet && (
                          <div
                            style={{
                              fontSize: 10.5,
                              color: "var(--fg-muted)",
                              paddingLeft: 19,
                              overflow: "hidden",
                              textOverflow: "ellipsis",
                              whiteSpace: "nowrap",
                              textAlign: "left",
                            }}
                          >
                            提问：{entry.sess.match_snippet}
                          </div>
                        )}
                      </button>
                    )}

                    {entry.kind === "file" && (
                      <button
                        ref={(el) => {
                          itemRefs.current[idx] = el;
                        }}
                        type="button"
                        className={`tree-item ${isAct ? "active" : ""}`}
                        style={{ padding: "7px 10px 7px 11px" }}
                        onMouseEnter={() => setActiveIdx(idx)}
                        onClick={() => runEntry(entry)}
                      >
                        <div
                          style={{
                            display: "flex",
                            alignItems: "center",
                            gap: 6,
                            minWidth: 0,
                            overflow: "hidden",
                          }}
                        >
                          <FileCode2
                            size={13}
                            style={{ color: "#38bdf8", flexShrink: 0 }}
                          />
                          <SourceIcon
                            source={entry.file.source}
                            iconKey={entry.file.icon_key}
                            size={12}
                          />
                          <span
                            className="tcer-mono"
                            style={{
                              fontWeight: 550,
                              fontSize: 11.5,
                              overflow: "hidden",
                              textOverflow: "ellipsis",
                              whiteSpace: "nowrap",
                            }}
                          >
                            {prettifyHomePath(entry.file.file_path)}
                          </span>
                        </div>
                        <span
                          className="tcer-mono tcer-num"
                          style={{
                            fontSize: 10.5,
                            padding: "1px 6px",
                            borderRadius: 4,
                            background: "rgba(56, 189, 248, 0.13)",
                            color: "#7dd3fc",
                            flexShrink: 0,
                          }}
                        >
                          直达 U{entry.file.turn_index}
                        </span>
                      </button>
                    )}
                  </React.Fragment>
                );
              })
            )}
          </div>

          {/* Right Column: Live Telemetry, Prompt & Diff Preview */}
          <div className="cmdk-preview-pane">
            {!activeEntry ? (
              <div
                style={{
                  margin: "auto",
                  textAlign: "center",
                  color: "var(--fg-muted)",
                  fontSize: 12,
                }}
              >
                输入关键词实时预览会话、提示词与代码变更片段
              </div>
            ) : activeEntry.kind === "cmd" ? (
              <div
                style={{
                  display: "flex",
                  flexDirection: "column",
                  gap: 12,
                  height: "100%",
                  justifyContent: "space-between",
                }}
              >
                <div style={{ display: "flex", flexDirection: "column", gap: 10 }}>
                  <div style={{ display: "flex", alignItems: "center", gap: 8 }}>
                    <Badge tone="native">{activeEntry.cmd.group}</Badge>
                    {activeEntry.cmd.shortcut && (
                      <Keycap>{activeEntry.cmd.shortcut}</Keycap>
                    )}
                  </div>
                  <div
                    style={{
                      display: "flex",
                      alignItems: "center",
                      gap: 9,
                      fontSize: 15,
                      fontWeight: 650,
                      color: "var(--fg-white)",
                    }}
                  >
                    {resolveCommandIcon(activeEntry.cmd)}
                    <span>{activeEntry.cmd.label}</span>
                  </div>
                  <div
                    style={{
                      fontSize: 12.5,
                      color: "var(--fg-secondary)",
                      lineHeight: 1.6,
                    }}
                  >
                    {activeEntry.cmd.hint ||
                      "纯本地瞬时执行该工作台导航或动作，零后台网络开销。"}
                  </div>
                </div>
                <div style={{ display: "flex", justifyContent: "flex-end" }}>
                  <button
                    type="button"
                    className="btn btn-sm btn-primary"
                    onClick={() => runEntry(activeEntry)}
                  >
                    <span>立即执行</span>
                    <ArrowUpRight size={13} />
                  </button>
                </div>
              </div>
            ) : activeEntry.kind === "ws" ? (
              <div
                style={{
                  display: "flex",
                  flexDirection: "column",
                  gap: 12,
                  height: "100%",
                  justifyContent: "space-between",
                }}
              >
                <div style={{ display: "flex", flexDirection: "column", gap: 10 }}>
                  <div style={{ display: "flex", alignItems: "center", gap: 7, flexWrap: "wrap" }}>
                    <Badge
                      tone={
                        activeEntry.ws.plane === "orchestration_flow"
                          ? "orch"
                          : "native"
                      }
                    >
                      {activeEntry.ws.plane === "orchestration_flow"
                        ? "编排流工作区"
                        : "统一物理工作区"}
                    </Badge>
                    <span className="ws-count-pill tcer-num">
                      {activeEntry.ws.session_count} 个本地会话
                    </span>
                  </div>
                  <div
                    style={{
                      fontSize: 15.5,
                      fontWeight: 650,
                      color: "var(--fg-white)",
                    }}
                  >
                    {activeEntry.ws.display_name.split(/[\\/]/).pop() ||
                      activeEntry.ws.display_name}
                  </div>
                  {activeEntry.ws.cwd && (
                    <div
                      className="tcer-mono"
                      style={{
                        fontSize: 11.5,
                        color: "var(--fg-secondary)",
                        padding: "6px 9px",
                        borderRadius: 6,
                        background: "rgba(255,255,255,0.035)",
                        border: "1px solid var(--border-subtle)",
                        wordBreak: "break-all",
                      }}
                    >
                      {prettifyHomePath(activeEntry.ws.cwd)}
                    </div>
                  )}
                  <div style={{ display: "flex", flexDirection: "column", gap: 6 }}>
                    <span
                      style={{
                        fontSize: 11,
                        color: "var(--fg-muted)",
                        display: "inline-flex",
                        alignItems: "center",
                        gap: 6,
                      }}
                    >
                      <span>已归并工具数据源</span>
                      <span className="ws-count-pill tcer-num">
                        {activeEntry.ws.sources.length}
                      </span>
                    </span>
                    <div style={{ display: "flex", gap: 6, flexWrap: "wrap" }}>
                      {activeEntry.ws.sources.map((src, idx) => {
                        const ik = activeEntry.ws.icon_keys[idx] || src;
                        return (
                          <Badge key={`${src}-${idx}`} tone="neutral">
                            <SourceIcon source={src} iconKey={ik} size={12} />
                            <span>{formatProviderLabel(src, ik)}</span>
                          </Badge>
                        );
                      })}
                    </div>
                  </div>
                </div>
                <div style={{ display: "flex", gap: 8, justifyContent: "flex-end" }}>
                  {activeEntry.ws.cwd && (
                    <button
                      type="button"
                      className="btn btn-sm"
                      onClick={() =>
                        copyToClipboardToast(
                          activeEntry.ws.cwd!,
                          "已复制工作区路径",
                        )
                      }
                    >
                      <Copy size={12} />
                      <span>复制路径</span>
                    </button>
                  )}
                  <button
                    type="button"
                    className="btn btn-sm btn-primary"
                    onClick={() => runEntry(activeEntry)}
                  >
                    <span>打开工作区汇总</span>
                    <ArrowUpRight size={13} />
                  </button>
                </div>
              </div>
            ) : (
              /* Live Session or Touched File Preview */
              <div
                style={{
                  display: "flex",
                  flexDirection: "column",
                  gap: 9,
                  height: "100%",
                  justifyContent: "space-between",
                }}
              >
                <div style={{ display: "flex", flexDirection: "column", gap: 9 }}>
                  {/* Header */}
                  <div style={{ display: "flex", flexDirection: "column", gap: 4 }}>
                    <div
                      style={{
                        display: "flex",
                        alignItems: "center",
                        justifyContent: "space-between",
                        gap: 8,
                        flexWrap: "wrap",
                      }}
                    >
                      <div
                        style={{
                          display: "inline-flex",
                          alignItems: "center",
                          gap: 6,
                        }}
                      >
                        <SourceIcon
                          source={
                            activeEntry.kind === "sess"
                              ? activeEntry.sess.source
                              : activeEntry.file.source
                          }
                          iconKey={
                            activeEntry.kind === "sess"
                              ? activeEntry.sess.icon_key
                              : activeEntry.file.icon_key
                          }
                          size={13}
                        />
                        <span
                          style={{
                            fontSize: 11,
                            color: "var(--fg-secondary)",
                            fontWeight: 600,
                          }}
                        >
                          {activeEntry.kind === "sess"
                            ? activeEntry.sess.workspace_name
                            : activeEntry.file.workspace_name}
                        </span>
                        {activeEntry.kind === "sess" && activeEntry.sess.model && (
                          <span
                            style={{
                              display: "inline-flex",
                              alignItems: "center",
                              gap: 4,
                              fontSize: 11,
                              color: "var(--fg-muted)",
                            }}
                          >
                            <VendorIcon model={activeEntry.sess.model} size={12} />
                            <span>{shortenModelId(activeEntry.sess.model)}</span>
                          </span>
                        )}
                      </div>
                      {activeEntry.kind === "file" && (
                        <Badge tone="native">
                          第 {activeEntry.file.turn_index} 轮变更 U
                          {activeEntry.file.turn_index}
                        </Badge>
                      )}
                    </div>

                    <div
                      style={{
                        fontSize: 13.5,
                        fontWeight: 650,
                        color: "var(--fg-white)",
                        lineHeight: 1.35,
                      }}
                    >
                      {activeEntry.kind === "sess"
                        ? activeEntry.sess.title
                        : prettifyHomePath(activeEntry.file.file_path)}
                    </div>
                    {activeEntry.kind === "file" && (
                      <div style={{ fontSize: 11, color: "var(--fg-muted)" }}>
                        所属会话：{activeEntry.file.session_title}
                      </div>
                    )}
                  </div>

                  {/* 4-Column Telemetry Micro Grid */}
                  <div className="cmdk-preview-kpis tcer-num">
                    <div className="cmdk-preview-kpi">
                      <span className="cmdk-preview-kpi-lbl">
                        {activeEntry.kind === "sess" ? "成本账单" : "对焦轮次"}
                      </span>
                      <span
                        className="cmdk-preview-kpi-val"
                        style={{
                          color:
                            activeEntry.kind === "sess"
                              ? "var(--metric-cost)"
                              : "#7dd3fc",
                        }}
                      >
                        {activeEntry.kind === "sess"
                          ? meteredText(activeEntry.sess, "cost")
                          : `U${activeEntry.file.turn_index} / ${activePreview?.turn_count ?? "…"}`}
                      </span>
                    </div>
                    <div className="cmdk-preview-kpi">
                      <span className="cmdk-preview-kpi-lbl">
                        {activeEntry.kind === "sess" ? "总 Token" : "新增 / 删除"}
                      </span>
                      <span className="cmdk-preview-kpi-val">
                        {activeEntry.kind === "sess"
                          ? meteredText(activeEntry.sess, "total_tokens")
                          : activePreview
                            ? `+${activePreview.added_lines} / -${activePreview.removed_lines}`
                            : "…"}
                      </span>
                    </div>
                    <div className="cmdk-preview-kpi">
                      <span className="cmdk-preview-kpi-lbl">代码产出</span>
                      <span
                        className="cmdk-preview-kpi-val"
                        style={{ color: "#86efac" }}
                      >
                        {activeEntry.kind === "sess"
                          ? netLinesText(activeEntry.sess)
                          : activePreview
                            ? `${activePreview.touched_files.length} 文件`
                            : "…"}
                      </span>
                    </div>
                    <div className="cmdk-preview-kpi">
                      <span className="cmdk-preview-kpi-lbl">对话 / 工具</span>
                      <span className="cmdk-preview-kpi-val">
                        {activePreview
                          ? `${activePreview.turn_count}轮 ${activePreview.tool_calls}调`
                          : isPreviewLoading
                            ? "加载中…"
                            : "-"}
                      </span>
                    </div>
                  </div>

                  {/* Prompt Snippet Box */}
                  {(activePreview?.target_turn_prompt ||
                    activePreview?.first_prompt ||
                    (activeEntry.kind === "sess" &&
                      activeEntry.sess.match_snippet)) && (
                    <div className="cmdk-preview-prompt">
                      <span
                        style={{
                          fontWeight: 650,
                          color: "#93c5fd",
                          marginRight: 6,
                        }}
                      >
                        {activeEntry.kind === "file" &&
                        activePreview?.target_turn_prompt
                          ? `U${activeEntry.file.turn_index} 提问：`
                          : "首轮提问："}
                      </span>
                      {activePreview?.target_turn_prompt ||
                        (activeEntry.kind === "sess"
                          ? activeEntry.sess.match_snippet
                          : null) ||
                        activePreview?.first_prompt}
                    </div>
                  )}

                  {/* Live Mini Diff Preview */}
                  {activePreview && activePreview.diff_lines.length > 0 && (
                    <div className="cmdk-preview-diff">
                      <div className="cmdk-preview-diff-head">
                        <span
                          className="tcer-mono"
                          style={{
                            overflow: "hidden",
                            textOverflow: "ellipsis",
                            whiteSpace: "nowrap",
                          }}
                        >
                          {prettifyHomePath(
                            activePreview.diff_file || "代码变更实时快照",
                          )}
                        </span>
                        <span className="tcer-num" style={{ flexShrink: 0 }}>
                          <span style={{ color: "#86efac" }}>
                            +{activePreview.added_lines}
                          </span>{" "}
                          <span style={{ color: "#fca5a5" }}>
                            -{activePreview.removed_lines}
                          </span>
                        </span>
                      </div>
                      <div className="cmdk-preview-diff-body">
                        {activePreview.diff_lines
                          .filter((dl) => {
                            const t = dl.type || dl.line_type || dl.kind || "";
                            return t !== "file" && t !== "meta";
                          })
                          .slice(0, 14)
                          .map((dl, di) => {
                            const lt =
                              dl.type || dl.line_type || dl.kind || "context";
                            const rowCls =
                              lt === "add"
                                ? "diff-row diff-row-add"
                                : lt === "del"
                                  ? "diff-row diff-row-del"
                                  : lt === "hunk" || lt === "gap"
                                    ? "diff-row diff-row-hunk"
                                    : "diff-row";
                            const lineNo =
                              dl.new_no ??
                              dl.old_no ??
                              dl.new_lineno ??
                              dl.old_lineno ??
                              "";
                            const sign =
                              lt === "add" ? "+" : lt === "del" ? "-" : " ";
                            return (
                              <div key={di} className={rowCls}>
                                <span
                                  className="tcer-gutter"
                                  style={{ width: 32, fontSize: 10 }}
                                >
                                  {lineNo}
                                </span>
                                <span className="diff-code">
                                  {lt === "hunk" || lt === "gap"
                                    ? dl.text
                                    : `${sign} ${dl.text}`}
                                </span>
                              </div>
                            );
                          })}
                      </div>
                    </div>
                  )}

                  {/* Touched Files Chips */}
                  {activePreview && activePreview.touched_files.length > 0 && (
                    <div
                      style={{
                        display: "flex",
                        alignItems: "center",
                        gap: 5,
                        flexWrap: "wrap",
                      }}
                    >
                      {activePreview.touched_files.slice(0, 4).map((fp) => (
                        <span
                          key={fp}
                          className="tcer-mono"
                          style={{
                            fontSize: 10.5,
                            padding: "1.5px 6px",
                            borderRadius: 4,
                            background: "rgba(255,255,255,0.05)",
                            color: "var(--fg-secondary)",
                            maxWidth: 185,
                            overflow: "hidden",
                            textOverflow: "ellipsis",
                            whiteSpace: "nowrap",
                          }}
                          title={fp}
                        >
                          {fp.split(/[\\/]/).pop() || fp}
                        </span>
                      ))}
                      {activePreview.touched_files.length > 4 && (
                        <span
                          className="tcer-num"
                          style={{ fontSize: 10.5, color: "var(--fg-muted)" }}
                        >
                          +{activePreview.touched_files.length - 4} 文件
                        </span>
                      )}
                    </div>
                  )}
                </div>

                {/* Action Footer inside Right Pane */}
                <div
                  style={{
                    display: "flex",
                    alignItems: "center",
                    justifyContent: "flex-end",
                    gap: 7,
                    paddingTop: 4,
                  }}
                >
                  {activePreview?.resume_cli && (
                    <button
                      type="button"
                      className="btn btn-xs"
                      onClick={() =>
                        copyToClipboardToast(
                          activePreview.resume_cli!,
                          "已复制终端恢复命令",
                        )
                      }
                    >
                      <Copy size={11} />
                      <span>复制恢复命令</span>
                    </button>
                  )}
                  {activeEntry.kind === "sess" && onOpenSessionTranscript && (
                    <button
                      type="button"
                      className="btn btn-xs btn-subtle-accent"
                      onClick={() => runEntry(activeEntry, true)}
                      title="直接进入对话取证视图"
                    >
                      <span>直达对话</span>
                      <Keycap>Ctrl+Enter</Keycap>
                    </button>
                  )}
                  <button
                    type="button"
                    className="btn btn-xs btn-primary"
                    onClick={() => runEntry(activeEntry, false)}
                  >
                    <span>
                      {activeEntry.kind === "file"
                        ? `直达 U${activeEntry.file.turn_index}`
                        : "打开概览"}
                    </span>
                    <Keycap>Enter</Keycap>
                    <ArrowUpRight size={12} />
                  </button>
                </div>
              </div>
            )}
          </div>
        </div>

        {/* Bottom Shortcut Legend */}
        <div
          style={{
            padding: "6px 15px",
            background: "var(--bg-1)",
            borderTop: "1px solid var(--border-subtle)",
            display: "flex",
            alignItems: "center",
            justifyContent: "space-between",
            fontSize: 11,
            color: "var(--fg-muted)",
            userSelect: "none",
          }}
        >
          <div style={{ display: "flex", alignItems: "center", gap: 12, flexWrap: "wrap" }}>
            <span style={{ display: "inline-flex", alignItems: "center", gap: 5 }}>
              <Keycap>上下键</Keycap>
              <span>切换预览</span>
            </span>
            <span style={{ display: "inline-flex", alignItems: "center", gap: 5 }}>
              <Keycap>Enter</Keycap>
              <span>打开</span>
            </span>
            <span style={{ display: "inline-flex", alignItems: "center", gap: 5 }}>
              <Keycap>Ctrl+Enter</Keycap>
              <span>打开对话</span>
            </span>
            <span style={{ display: "inline-flex", alignItems: "center", gap: 5 }}>
              <Keycap>Esc</Keycap>
              <span>关闭</span>
            </span>
          </div>
          <span style={{ display: "inline-flex", alignItems: "center", gap: 5 }}>
            <Keycap>Ctrl+K</Keycap>
            <span>跨源双栏瞬时检索</span>
          </span>
        </div>
      </div>
    </div>
  );
}


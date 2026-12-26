import React, { useEffect, useMemo, useRef, useState } from "react";
import {
  Archive,
  BookOpen,
  Calendar,
  CloudUpload,
  Download,
  FileCode2,
  Folder,
  GitBranch,
  Layers,
  MessageSquare,
  RefreshCw,
  Search,
  Terminal,
} from "lucide-react";
import { SourceIcon, VendorIcon } from "./BrandIcons";
import type {
  GlobalFileHitDto,
  GlobalSearchResultsDto,
  GlobalSessionHitDto,
  GlobalWorkspaceHitDto,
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

function fmtUsdShort(v: number): string {
  if (v >= 10) return `$${v.toFixed(1)}`;
  if (v >= 0.01) return `$${v.toFixed(2)}`;
  if (v > 0) return `$${v.toFixed(3)}`;
  return "$0.00";
}

type UnifiedEntry =
  | { kind: "cmd"; section: string; id: string; cmd: CommandItem }
  | { kind: "ws"; section: string; id: string; ws: GlobalWorkspaceHitDto }
  | { kind: "sess"; section: string; id: string; sess: GlobalSessionHitDto }
  | { kind: "file"; section: string; id: string; file: GlobalFileHitDto };

export function CommandPalette({
  open,
  onClose,
  commands,
  onGlobalSearch,
  onPickWorkspace,
  onPickSession,
  onPickFile,
}: {
  open: boolean;
  onClose: () => void;
  commands: CommandItem[];
  onGlobalSearch?: (query: string) => Promise<GlobalSearchResultsDto>;
  onPickWorkspace?: (ws: GlobalWorkspaceHitDto) => void;
  onPickSession?: (sess: GlobalSessionHitDto) => void;
  onPickFile?: (file: GlobalFileHitDto) => void;
}) {
  const [query, setQuery] = useState("");
  const [activeIdx, setActiveIdx] = useState(0);
  const [globalRes, setGlobalRes] = useState<GlobalSearchResultsDto | null>(
    null,
  );
  const [searching, setSearching] = useState(false);
  const inputRef = useRef<HTMLInputElement | null>(null);
  const itemRefs = useRef<(HTMLButtonElement | null)[]>([]);
  const reqSeqRef = useRef(0);

  useEffect(() => {
    if (open) {
      setQuery("");
      setActiveIdx(0);
      setTimeout(() => inputRef.current?.focus(), 10);
    } else {
      setGlobalRes(null);
    }
  }, [open]);

  useEffect(() => {
    if (!open || !onGlobalSearch) return;
    const seq = ++reqSeqRef.current;
    const delay = query.trim() === "" ? 0 : 85;
    const timer = window.setTimeout(() => {
      setSearching(true);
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
    return () => window.clearTimeout(timer);
  }, [open, query, onGlobalSearch]);

  const filteredCommands = useMemo(() => {
    const q = query.trim().toLowerCase();
    // When global search is active and query is empty, omit per-project/session static clones so the palette stays clean
    const base = onGlobalSearch
      ? commands.filter(
          (c) => !c.id.startsWith("proj-") && !c.id.startsWith("sess-"),
        )
      : commands;
    if (!q) return base.slice(0, 10);
    const terms = q.split(/\s+/).filter(Boolean);
    return base.filter((c) => {
      const hay = `${c.label} ${c.group} ${c.hint || ""} ${c.keywords || ""}`.toLowerCase();
      return terms.every((t) => hay.includes(t));
    });
  }, [commands, query, onGlobalSearch]);

  const unified = useMemo<UnifiedEntry[]>(() => {
    const list: UnifiedEntry[] = [];
    const hasQuery = query.trim().length > 0;

    // When user typed a search term, put matching files / sessions / workspaces right at the top if commands didn't match,
    // or show concise commands first (max 5 when searching) followed by workspaces, sessions, and touched files!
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
          id: `file:${f.source}:${f.session_path}:${f.file_path}:${f.turn_index}`,
          file: f,
        });
      }
    }

    return list;
  }, [filteredCommands, globalRes, query]);

  useEffect(() => {
    setActiveIdx(0);
  }, [query]);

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

  if (!open) return null;

  const runEntry = (entry: UnifiedEntry) => {
    onClose();
    if (entry.kind === "cmd") {
      entry.cmd.onRun();
    } else if (entry.kind === "ws") {
      onPickWorkspace?.(entry.ws);
    } else if (entry.kind === "sess") {
      onPickSession?.(entry.sess);
    } else if (entry.kind === "file") {
      onPickFile?.(entry.file);
    }
  };

  const handleKeyDown = (e: React.KeyboardEvent) => {
    if (e.key === "Escape") {
      e.preventDefault();
      onClose();
    } else if (e.key === "ArrowDown") {
      e.preventDefault();
      setActiveIdx((i) => (unified.length === 0 ? 0 : (i + 1) % unified.length));
    } else if (e.key === "ArrowUp") {
      e.preventDefault();
      setActiveIdx((i) =>
        unified.length === 0 ? 0 : (i - 1 + unified.length) % unified.length,
      );
    } else if (e.key === "Enter" && unified[activeIdx]) {
      e.preventDefault();
      runEntry(unified[activeIdx]);
    }
  };

  return (
    <div className="modal-backdrop" onClick={onClose}>
      <div
        className="modal-panel"
        style={{ maxWidth: 660, alignSelf: "flex-start", marginTop: "7.5vh" }}
        onClick={(e) => e.stopPropagation()}
        onKeyDown={handleKeyDown}
      >
        <div
          style={{
            padding: "11px 14px",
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
            style={{
              flex: 1,
              fontSize: 13.5,
              padding: "6px 10px",
              background: "var(--bg-1)",
            }}
            placeholder="跨全部工作区搜索项目、会话标题、用户提问、变更文件路径或快捷命令…"
            value={query}
            onChange={(e) => setQuery(e.target.value)}
          />
          <span
            className="wb-pane-count tcer-num"
            title={`共 ${unified.length} 项匹配结果`}
          >
            {searching ? "…" : unified.length}
          </span>
        </div>

        <div
          style={{
            maxHeight: 440,
            overflowY: "auto",
            padding: "6px 8px 12px",
          }}
        >
          {unified.length === 0 ? (
            <div
              style={{
                padding: "28px 12px",
                textAlign: "center",
                color: "var(--fg-muted)",
                fontSize: 12.5,
              }}
            >
              {searching ? "正在跨源检索本地遥测索引…" : "无匹配命令、工作区、会话或变更文件"}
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
                      style={{ padding: "7px 10px 7px 12px" }}
                      onMouseEnter={() => setActiveIdx(idx)}
                      onClick={() => runEntry(entry)}
                    >
                      <div
                        style={{
                          display: "flex",
                          alignItems: "center",
                          gap: 9,
                          minWidth: 0,
                          overflow: "hidden",
                        }}
                      >
                        <span
                          style={{
                            display: "inline-flex",
                            alignItems: "center",
                            justifyContent: "center",
                            width: 18,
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
                            minWidth: 50,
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
                      <div
                        style={{
                          display: "flex",
                          alignItems: "center",
                          gap: 8,
                          flexShrink: 0,
                        }}
                      >
                        {entry.cmd.hint && (
                          <span
                            style={{
                              fontSize: 11,
                              color: "var(--fg-muted)",
                              maxWidth: 168,
                              overflow: "hidden",
                              textOverflow: "ellipsis",
                              whiteSpace: "nowrap",
                            }}
                          >
                            {entry.cmd.hint}
                          </span>
                        )}
                        {entry.cmd.shortcut && (
                          <span
                            className="tcer-mono tcer-num"
                            style={{
                              fontSize: 10.5,
                              padding: "1px 6px",
                              borderRadius: 4,
                              background: "rgba(255,255,255,0.08)",
                              color: "var(--fg-secondary)",
                            }}
                          >
                            {entry.cmd.shortcut}
                          </span>
                        )}
                      </div>
                    </button>
                  )}

                  {entry.kind === "ws" && (
                    <button
                      ref={(el) => {
                        itemRefs.current[idx] = el;
                      }}
                      type="button"
                      className={`tree-item ${isAct ? "active" : ""}`}
                      style={{ padding: "7px 10px 7px 12px" }}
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
                        {entry.ws.cwd && (
                          <span
                            className="tcer-mono"
                            style={{
                              fontSize: 10.5,
                              color: "var(--fg-muted)",
                              overflow: "hidden",
                              textOverflow: "ellipsis",
                              whiteSpace: "nowrap",
                            }}
                          >
                            {entry.ws.cwd}
                          </span>
                        )}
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
                        padding: "7.5px 10px 7.5px 12px",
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
                          gap: 10,
                          width: "100%",
                        }}
                      >
                        <div
                          style={{
                            display: "flex",
                            alignItems: "center",
                            gap: 7,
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
                            gap: 8,
                            fontSize: 11,
                            flexShrink: 0,
                          }}
                        >
                          {query.trim() && (
                            <span
                              style={{
                                fontSize: 10,
                                color: "#7dd3fc",
                                background: "rgba(56,189,248,0.12)",
                                padding: "0 5px",
                                borderRadius: 4,
                              }}
                            >
                              {entry.sess.match_kind}
                            </span>
                          )}
                          <span
                            style={{
                              color:
                                entry.sess.net_loc > 0
                                  ? "#86efac"
                                  : "var(--fg-muted)",
                            }}
                          >
                            {entry.sess.net_loc > 0
                              ? `+${entry.sess.net_loc}`
                              : entry.sess.net_loc}
                          </span>
                          <span style={{ color: "var(--metric-cost)" }}>
                            {fmtUsdShort(entry.sess.cost_usd)}
                          </span>
                        </div>
                      </div>
                      {entry.sess.match_snippet && (
                        <div
                          style={{
                            fontSize: 11,
                            color: "var(--fg-muted)",
                            paddingLeft: 20,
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
                      style={{ padding: "7px 10px 7px 12px" }}
                      onMouseEnter={() => setActiveIdx(idx)}
                      onClick={() => runEntry(entry)}
                    >
                      <div
                        style={{
                          display: "flex",
                          alignItems: "center",
                          gap: 7,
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
                            fontSize: 12,
                            overflow: "hidden",
                            textOverflow: "ellipsis",
                            whiteSpace: "nowrap",
                          }}
                        >
                          {entry.file.file_path}
                        </span>
                        <span
                          style={{
                            fontSize: 11,
                            color: "var(--fg-muted)",
                            overflow: "hidden",
                            textOverflow: "ellipsis",
                            whiteSpace: "nowrap",
                          }}
                        >
                          {entry.file.workspace_name} / {entry.file.session_title}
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

        <div
          style={{
            padding: "6px 14px",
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
          <div style={{ display: "flex", alignItems: "center", gap: 14 }}>
            <span>↑↓ 选择</span>
            <span>↵ 直达</span>
            <span>Esc 关闭</span>
          </div>
          <span>Ctrl+K 跨源瞬时检索</span>
        </div>
      </div>
    </div>
  );
}

import React, { useEffect, useMemo, useRef, useState } from "react";
import {
  Archive,
  BookOpen,
  Calendar,
  CloudUpload,
  Download,
  Folder,
  GitBranch,
  Layers,
  MessageSquare,
  RefreshCw,
  Search,
  Terminal,
} from "lucide-react";
import { SourceIcon } from "./BrandIcons";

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

export function CommandPalette({
  open,
  onClose,
  commands,
}: {
  open: boolean;
  onClose: () => void;
  commands: CommandItem[];
}) {
  const [query, setQuery] = useState("");
  const [activeIdx, setActiveIdx] = useState(0);
  const inputRef = useRef<HTMLInputElement | null>(null);
  const itemRefs = useRef<(HTMLButtonElement | null)[]>([]);

  useEffect(() => {
    if (open) {
      setQuery("");
      setActiveIdx(0);
      setTimeout(() => inputRef.current?.focus(), 10);
    }
  }, [open]);

  const filtered = useMemo(() => {
    const q = query.trim().toLowerCase();
    if (!q) return commands;
    const terms = q.split(/\s+/).filter(Boolean);
    return commands.filter((c) => {
      const hay = `${c.label} ${c.group} ${c.hint || ""} ${c.keywords || ""}`.toLowerCase();
      return terms.every((t) => hay.includes(t));
    });
  }, [commands, query]);

  useEffect(() => {
    setActiveIdx(0);
  }, [query]);

  useEffect(() => {
    if (!open) return;
    const el = itemRefs.current[activeIdx];
    if (el && typeof el.scrollIntoView === "function") {
      el.scrollIntoView({ block: "nearest" });
    }
  }, [activeIdx, open]);

  if (!open) return null;

  const handleKeyDown = (e: React.KeyboardEvent) => {
    if (e.key === "Escape") {
      e.preventDefault();
      onClose();
    } else if (e.key === "ArrowDown") {
      e.preventDefault();
      setActiveIdx((i) =>
        filtered.length === 0 ? 0 : (i + 1) % filtered.length,
      );
    } else if (e.key === "ArrowUp") {
      e.preventDefault();
      setActiveIdx((i) =>
        filtered.length === 0 ? 0 : (i - 1 + filtered.length) % filtered.length,
      );
    } else if (e.key === "Enter" && filtered[activeIdx]) {
      e.preventDefault();
      const target = filtered[activeIdx];
      onClose();
      target.onRun();
    }
  };

  return (
    <div className="modal-backdrop" onClick={onClose}>
      <div
        className="modal-panel"
        style={{ maxWidth: 580, alignSelf: "flex-start", marginTop: "8.5vh" }}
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
            placeholder="输入命令、切换数据源、跳转项目或会话…"
            value={query}
            onChange={(e) => setQuery(e.target.value)}
          />
          <span
            className="wb-pane-count tcer-num"
            title={`共 ${filtered.length} 项可执行命令`}
          >
            {filtered.length}
          </span>
        </div>

        <div
          style={{
            maxHeight: 376,
            overflowY: "auto",
            padding: "8px 8px 14px",
          }}
        >
          {filtered.length === 0 ? (
            <div
              style={{
                padding: "26px 12px",
                textAlign: "center",
                color: "var(--fg-muted)",
                fontSize: 12.5,
              }}
            >
              无匹配命令或工作区条目
            </div>
          ) : (
            filtered.map((cmd, idx) => (
              <button
                key={cmd.id}
                ref={(el) => {
                  itemRefs.current[idx] = el;
                }}
                type="button"
                className={`tree-item ${idx === activeIdx ? "active" : ""}`}
                style={{ padding: "7.5px 10px 7.5px 12px" }}
                onMouseEnter={() => setActiveIdx(idx)}
                onClick={() => {
                  onClose();
                  cmd.onRun();
                }}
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
                      color:
                        idx === activeIdx
                          ? "var(--fg-white)"
                          : "var(--fg-secondary)",
                      flexShrink: 0,
                    }}
                  >
                    {resolveCommandIcon(cmd)}
                  </span>
                  <span
                    style={{
                      fontSize: 10.5,
                      color: "var(--fg-muted)",
                      minWidth: 54,
                      flexShrink: 0,
                    }}
                  >
                    {cmd.group}
                  </span>
                  <span
                    style={{
                      fontWeight: 500,
                      overflow: "hidden",
                      textOverflow: "ellipsis",
                      whiteSpace: "nowrap",
                    }}
                  >
                    {cmd.label}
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
                  {cmd.hint && (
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
                      {cmd.hint}
                    </span>
                  )}
                  {cmd.shortcut && (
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
                      {cmd.shortcut}
                    </span>
                  )}
                </div>
              </button>
            ))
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
            <span>↵ 执行</span>
            <span>Esc 关闭</span>
          </div>
          <span>Ctrl+K 随时唤起</span>
        </div>
      </div>
    </div>
  );
}

import React, { useEffect, useMemo, useRef, useState } from "react";
import {
  ArrowLeft,
  ArrowRight,
  ArrowUpRight,
  FileCode2,
  Folder,
  ListTree,
} from "lucide-react";
import {
  Badge,
  DiffViewer,
  Drawer,
  EmptyState,
  Skeleton,
  copyToClipboardToast,
  hasActiveOverlay,
  openContextMenu,
  prettifyHomePath,
  type ToolCallBlock,
} from "@tcer/ui";
import type { ToolDiffDto, TranscriptBundleDto } from "../ipc";

interface FileRevisionEntry {
  revIndex: number; // 0-based
  turnIdx: number; // 0-based
  uLabel: string;
  stepId: string;
  diffKey: string;
  opLabel: string;
  added: number;
  removed: number;
  isError: boolean;
  promptSnippet: string;
  call: ToolCallBlock;
}

interface TouchedFileNode {
  fullPath: string;
  displayPath: string;
  dirGroup: string;
  baseName: string;
  totalAdded: number;
  totalRemoved: number;
  isReworked: boolean;
  revisions: FileRevisionEntry[];
}

function normalizePath(p: string): string {
  return (p || "").trim().replace(/\\/g, "/");
}

function inferPathFromCall(call: ToolCallBlock): string | null {
  if (call.diff?.files && call.diff.files.length > 0) {
    return call.diff.files[0].path;
  }
  const det = (call.detail || "").trim();
  if (det && (det.includes("/") || det.includes("\\") || /\.[a-z0-9]{1,6}$/i.test(det))) {
    return det.split(/\s+/)[0];
  }
  return null;
}

function inferOpLabel(call: ToolCallBlock, revIndex: number, removed: number): string {
  const k = (call.kind || "").toLowerCase();
  const raw = (call.raw_name || "").toLowerCase();
  if (k === "write" || raw.includes("write")) {
    return revIndex === 0 ? "新建写入" : "覆写";
  }
  if (revIndex > 0 && removed > 0) {
    return "返工修改";
  }
  return "编辑补丁";
}

export function FileTreeDiffReview({
  bundle,
  activeFileHint,
  lazyDiffs,
  onRequestToolDiff,
  onSelectFile,
  onJumpToConversationTurn,
}: {
  bundle: TranscriptBundleDto;
  activeFileHint: string | null;
  lazyDiffs: Record<string, ToolDiffDto>;
  onRequestToolDiff: (diffKey: string, call: ToolCallBlock) => Promise<void>;
  onSelectFile?: (path: string) => void;
  onJumpToConversationTurn: (zeroBasedTurn: number) => void;
}) {
  const [treeOpen, setTreeOpen] = useState(false);
  const [treeSort, setTreeSort] = useState<"churn" | "dir">("churn");
  const [selectedPath, setSelectedPath] = useState<string | null>(
    activeFileHint,
  );
  // `"all"` = stacked all revisions; `number` = single revision index (0-based)
  const [selectedRev, setSelectedRev] = useState<"all" | number>("all");
  const requestedRef = useRef<Set<string>>(new Set());

  const fileNodes = useMemo<TouchedFileNode[]>(() => {
    const byPath = new Map<string, TouchedFileNode>();
    const cwdNorm = normalizePath(bundle.transcript.cwd || "");

    const stripCwd = (raw: string): string => {
      const n = normalizePath(raw);
      if (cwdNorm && n.startsWith(`${cwdNorm}/`)) {
        return n.slice(cwdNorm.length + 1);
      }
      return prettifyHomePath(n);
    };

    for (const turn of bundle.transcript.turns || []) {
      const tIdx = turn.index;
      const promptSnippet = (turn.question?.text || "")
        .replace(/\s+/g, " ")
        .trim()
        .slice(0, 140);

      for (const step of turn.steps || []) {
        if (step.kind !== "tool" || !step.call) continue;
        const c = step.call;
        const isEditOrWrite =
          Boolean(c.diff) ||
          c.kind === "edit" ||
          c.kind === "write" ||
          /edit|write|replace|patch/i.test(c.raw_name || "");
        if (!isEditOrWrite) continue;
        if (step.status === "error" || step.status === "interrupted") {
          continue;
        }

        const candidateFiles =
          c.diff?.files && c.diff.files.length > 0
            ? c.diff.files.map((f) => ({
                path: f.path,
                added: f.added,
                removed: f.removed,
              }))
            : (() => {
                const p = inferPathFromCall(c);
                return p
                  ? [
                      {
                        path: p,
                        added: c.diff?.added ?? 0,
                        removed: c.diff?.removed ?? 0,
                      },
                    ]
                  : [];
              })();

        for (const cf of candidateFiles) {
          const normFull = normalizePath(cf.path);
          if (!normFull) continue;
          let node = byPath.get(normFull);
          if (!node) {
            const disp = stripCwd(normFull);
            const slashIdx = disp.lastIndexOf("/");
            const dirGroup = slashIdx >= 0 ? disp.slice(0, slashIdx) : ".";
            const baseName = slashIdx >= 0 ? disp.slice(slashIdx + 1) : disp;
            node = {
              fullPath: normFull,
              displayPath: disp,
              dirGroup,
              baseName,
              totalAdded: 0,
              totalRemoved: 0,
              isReworked: false,
              revisions: [],
            };
            byPath.set(normFull, node);
          }

          const revIdx = node.revisions.length;
          const added = cf.added ?? c.diff?.added ?? 0;
          const removed = cf.removed ?? c.diff?.removed ?? 0;
          node.totalAdded += added;
          node.totalRemoved += removed;
          node.revisions.push({
            revIndex: revIdx,
            turnIdx: tIdx,
            uLabel: `U${tIdx + 1}`,
            stepId: step.id,
            diffKey: `diff:${step.id}`,
            opLabel: inferOpLabel(c, revIdx, removed),
            added,
            removed,
            isError: false,
            promptSnippet,
            call: c,
          });
        }
      }
    }

    const arr = Array.from(byPath.values());
    for (const n of arr) {
      n.isReworked = n.revisions.length >= 2 && n.totalRemoved > 0;
    }

    if (treeSort === "churn") {
      arr.sort((a, b) => {
        if (Number(b.isReworked) !== Number(a.isReworked)) {
          return Number(b.isReworked) - Number(a.isReworked);
        }
        if (b.revisions.length !== a.revisions.length) {
          return b.revisions.length - a.revisions.length;
        }
        return (
          b.totalAdded +
          b.totalRemoved -
          (a.totalAdded + a.totalRemoved)
        );
      });
    } else {
      arr.sort((a, b) => a.displayPath.localeCompare(b.displayPath));
    }
    return arr;
  }, [bundle, treeSort]);

  // Sync external `activeFileHint` chip clicks
  useEffect(() => {
    if (!activeFileHint) return;
    const norm = normalizePath(activeFileHint);
    const matched = fileNodes.find(
      (n) =>
        n.fullPath === norm ||
        n.displayPath === norm ||
        n.fullPath.endsWith(`/${norm}`),
    );
    if (matched) {
      setSelectedPath(matched.fullPath);
      setSelectedRev(matched.revisions.length >= 2 ? 0 : "all");
    }
  }, [activeFileHint, fileNodes]);

  // Ensure a valid file is always selected
  const activeNode = useMemo<TouchedFileNode | null>(() => {
    if (fileNodes.length === 0) return null;
    if (selectedPath) {
      const found = fileNodes.find((n) => n.fullPath === selectedPath);
      if (found) return found;
    }
    return fileNodes[0];
  }, [fileNodes, selectedPath]);

  // Reset revision index if out of bounds when switching files
  useEffect(() => {
    if (!activeNode) return;
    if (
      typeof selectedRev === "number" &&
      selectedRev >= activeNode.revisions.length
    ) {
      setSelectedRev("all");
    }
  }, [activeNode, selectedRev]);

  // Load tool diffs on demand for the active file's revisions
  useEffect(() => {
    if (!activeNode) return;
    for (const rev of activeNode.revisions) {
      if (!lazyDiffs[rev.diffKey] && !requestedRef.current.has(rev.diffKey)) {
        requestedRef.current.add(rev.diffKey);
        void onRequestToolDiff(rev.diffKey, rev.call);
      }
    }
  }, [activeNode, lazyDiffs, onRequestToolDiff]);

  // Keyboard `[` and `]` stepping across revisions of the selected file
  useEffect(() => {
    if (!activeNode || activeNode.revisions.length <= 1) return;
    const onKey = (e: KeyboardEvent) => {
      if (e.isComposing || e.keyCode === 229) return;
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
      if (e.key === "[" || e.key === "]") {
        e.preventDefault();
        const total = activeNode.revisions.length;
        if (selectedRev === "all") {
          setSelectedRev(e.key === "]" ? 0 : total - 1);
        } else {
          const next =
            e.key === "]"
              ? (selectedRev + 1) % total
              : (selectedRev - 1 + total) % total;
          setSelectedRev(next);
        }
      }
    };
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
  }, [activeNode, selectedRev]);

  const groupedByDir = useMemo(() => {
    if (treeSort === "churn") {
      return [{ dir: "按返工频次与改动量排序", items: fileNodes }];
    }
    const groups: { dir: string; items: TouchedFileNode[] }[] = [];
    for (const n of fileNodes) {
      const last = groups[groups.length - 1];
      if (last && last.dir === n.dirGroup) {
        last.items.push(n);
      } else {
        groups.push({ dir: n.dirGroup, items: [n] });
      }
    }
    return groups;
  }, [fileNodes, treeSort]);

  if (fileNodes.length === 0) {
    return (
      <div style={{ padding: 28, flex: 1 }}>
        <EmptyState
          title="本会话没有记录到已成功执行的文件编辑或新建写入"
          description="仅统计非报错的代码/配置/文本工具调用回放。"
        />
      </div>
    );
  }

  const visibleRevisions = activeNode
    ? selectedRev === "all"
      ? activeNode.revisions
      : [activeNode.revisions[selectedRev]].filter(Boolean)
    : [];

  const fileTree = (
    <aside className="filetree-sidebar">
      <div
        style={{
          padding: "4px 6px 7px",
          borderBottom: "1px solid var(--border-subtle)",
          display: "flex",
          alignItems: "center",
          justifyContent: "space-between",
          gap: 6,
        }}
      >
        <span
          className="tcer-num"
          style={{ fontSize: "var(--text-sm)", fontWeight: 550 }}
        >
          变更文件树 ({fileNodes.length})
        </span>
        <div className="pill-strip">
          <button
            type="button"
            className={`pill-btn ${treeSort === "churn" ? "active" : ""}`}
            style={{ fontSize: "var(--text-xs)", padding: "3px 6px" }}
            onClick={() => setTreeSort("churn")}
            title="优先排列多次修改与返工热点文件"
          >
            按返工
          </button>
          <button
            type="button"
            className={`pill-btn ${treeSort === "dir" ? "active" : ""}`}
            style={{ fontSize: "var(--text-xs)", padding: "3px 6px" }}
            onClick={() => setTreeSort("dir")}
            title="按目录层级结构分组审阅"
          >
            按目录
          </button>
        </div>
      </div>

      {groupedByDir.map((grp) => (
        <React.Fragment key={grp.dir}>
          <div className="filetree-dir-header" title={grp.dir}>
            {treeSort === "dir" && (
              <Folder
                size={10.5}
                style={{
                  display: "inline",
                  verticalAlign: "middle",
                  marginRight: 4,
                }}
              />
            )}
            {grp.dir === "." ? "工作区根目录" : grp.dir}
          </div>

          {grp.items.map((node) => {
            const isAct = activeNode?.fullPath === node.fullPath;
            return (
              <button
                key={node.fullPath}
                type="button"
                className={`filetree-node ${isAct ? "active" : ""}`}
                title={`${node.displayPath}\n共 ${node.revisions.length} 次编辑 (+${node.totalAdded} / -${node.totalRemoved})\n右键查看更多操作`}
                onClick={() => {
                  setTreeOpen(false);
                  setSelectedPath(node.fullPath);
                  onSelectFile?.(node.fullPath);
                  setSelectedRev(node.revisions.length >= 2 ? 0 : "all");
                }}
                onContextMenu={(e) => {
                  e.preventDefault();
                  e.stopPropagation();
                  const firstTurn = node.revisions[0]?.turnIdx ?? 0;
                  const lastTurn =
                    node.revisions[node.revisions.length - 1]?.turnIdx ?? 0;
                  openContextMenu(
                    e.clientX,
                    e.clientY,
                    [
                      {
                        id: "jump-first",
                        label: `跳转首次修改对话 (U${firstTurn + 1})`,
                        tone: "accent",
                        onSelect: () => onJumpToConversationTurn(firstTurn),
                      },
                      ...(node.revisions.length > 1
                        ? [
                            {
                              id: "jump-last",
                              label: `跳转末次修改对话 (U${lastTurn + 1})`,
                              onSelect: () =>
                                onJumpToConversationTurn(lastTurn),
                            },
                          ]
                        : []),
                      { kind: "divider", id: "div-ft-1" },
                      {
                        id: "copy-rel",
                        label: "复制相对文件路径",
                        onSelect: () =>
                          copyToClipboardToast(
                            node.displayPath,
                            "已复制文件路径",
                          ),
                      },
                      {
                        id: "copy-abs",
                        label: "复制完整路径",
                        onSelect: () =>
                          copyToClipboardToast(
                            node.fullPath,
                            "已复制完整路径",
                          ),
                      },
                    ],
                    node.baseName,
                  );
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
                  <FileCode2
                    size={13}
                    style={{
                      color: node.isReworked ? "#f59e0b" : "#38bdf8",
                      flexShrink: 0,
                    }}
                  />
                  <div style={{ minWidth: 0, overflow: "hidden" }}>
                    <div
                      className="tcer-mono"
                      style={{
                        fontSize: 11.5,
                        fontWeight: isAct ? 650 : 500,
                        overflow: "hidden",
                        textOverflow: "ellipsis",
                        whiteSpace: "nowrap",
                      }}
                    >
                      {node.baseName}
                    </div>
                    {treeSort === "churn" && node.dirGroup !== "." && (
                      <div
                        className="tcer-mono"
                        style={{
                          fontSize: 10,
                          color: "var(--fg-muted)",
                          overflow: "hidden",
                          textOverflow: "ellipsis",
                          whiteSpace: "nowrap",
                        }}
                      >
                        {node.dirGroup}
                      </div>
                    )}
                  </div>
                </div>

                <div
                  className="tcer-num"
                  style={{
                    display: "inline-flex",
                    alignItems: "center",
                    gap: 5,
                    flexShrink: 0,
                    fontSize: 10.5,
                  }}
                >
                  <span style={{ color: "#86efac" }}>+{node.totalAdded}</span>
                  {node.totalRemoved > 0 && (
                    <span style={{ color: "#fca5a5" }}>
                      -{node.totalRemoved}
                    </span>
                  )}
                  <span
                    style={{
                      padding: "0 5px",
                      borderRadius: 999,
                      fontWeight: 650,
                      fontSize: 10,
                      background: node.isReworked
                        ? "rgba(245, 158, 11, 0.22)"
                        : "rgba(255, 255, 255, 0.08)",
                      color: node.isReworked
                        ? "#fcd34d"
                        : "var(--fg-secondary)",
                    }}
                  >
                    {node.isReworked
                      ? `返工 ${node.revisions.length}`
                      : `${node.revisions.length}改`}
                  </span>
                </div>
              </button>
            );
          })}
        </React.Fragment>
      ))}
    </aside>
  );

  return (
    <div className="filetree-review-split" data-testid="filetree-diff-review">
      {treeOpen ? (
        <Drawer open title="选择变更文件" className="filetree-drawer" onClose={() => setTreeOpen(false)}>
          {fileTree}
        </Drawer>
      ) : fileTree}
      {/* Right Column: Revision Scrubber + Chronological Patch Inspector */}
      <div className="filetree-stage">
        {activeNode && (
          <>
            <div className="rev-scrubber-bar" data-testid="revision-scrubber-bar">
              <div
                style={{
                  display: "flex",
                  alignItems: "center",
                  gap: 9,
                  minWidth: 0,
                  flexWrap: "wrap",
                }}
              >
                <button
                  type="button"
                  className="icon-btn filetree-toggle"
                  title="变更文件树"
                  aria-label="变更文件树"
                  aria-haspopup="dialog"
                  aria-expanded={treeOpen}
                  onClick={() => setTreeOpen(true)}
                >
                  <ListTree size={16} />
                </button>
                <span className="tcer-mono filetree-path" title={activeNode.displayPath}>
                  {activeNode.displayPath}
                </span>
                <span className="tcer-num" style={{ fontSize: 11.5 }}>
                  <span style={{ color: "#86efac" }}>
                    +{activeNode.totalAdded}
                  </span>{" "}
                  <span style={{ color: "#fca5a5" }}>
                    -{activeNode.totalRemoved}
                  </span>
                </span>
                {activeNode.isReworked && (
                  <Badge
                    tone="warn"
                    title="该文件在本会话内被多次编辑并发生行删除/覆盖返工，可用下方版本步进条逐版审阅"
                  >
                    自返工文件 ({activeNode.revisions.length} 次修订)
                  </Badge>
                )}
              </div>

              {/* Revision Stepper Pills (`全部修订 | 第 1 改 (U1) -> 第 2 改 (U3) ...`) */}
              <div className="rev-pill-track">
                {activeNode.revisions.length > 1 && (
                  <button
                    type="button"
                    className={`rev-pill ${selectedRev === "all" ? "active" : ""}`}
                    onClick={() => setSelectedRev("all")}
                  >
                    全部合集 ({activeNode.revisions.length})
                  </button>
                )}

                {activeNode.revisions.map((rev, idx) => {
                  const isSel =
                    selectedRev === idx ||
                    (activeNode.revisions.length === 1 && selectedRev === "all");
                  return (
                    <button
                      key={rev.stepId}
                      type="button"
                      data-testid={`revision-pill-${idx}`}
                      className={`rev-pill tcer-num ${isSel ? "active" : ""}`}
                      onClick={() => setSelectedRev(idx)}
                      title={`第 ${idx + 1} 次修改 (${rev.uLabel} ${rev.opLabel})：+${rev.added} / -${rev.removed}`}
                    >
                      <span>
                        第 {idx + 1} 改 ({rev.uLabel})
                      </span>
                      {idx > 0 && rev.removed > 0 && (
                        <span style={{ color: "#fcd34d", fontSize: 10 }}>
                          返工
                        </span>
                      )}
                    </button>
                  );
                })}

                {activeNode.revisions.length > 1 && (
                  <div style={{ display: "inline-flex", gap: 4, marginLeft: 4 }}>
                    <button
                      type="button"
                      className="btn btn-xs"
                      title="上一修订版本 (快捷键 [)"
                      onClick={() => {
                        const total = activeNode.revisions.length;
                        setSelectedRev((cur) =>
                          cur === "all" ? total - 1 : (cur - 1 + total) % total,
                        );
                      }}
                    >
                      <ArrowLeft size={11} />
                    </button>
                    <button
                      type="button"
                      className="btn btn-xs"
                      title="下一修订版本 (快捷键 ])"
                      onClick={() => {
                        const total = activeNode.revisions.length;
                        setSelectedRev((cur) =>
                          cur === "all" ? 0 : (cur + 1) % total,
                        );
                      }}
                    >
                      <ArrowRight size={11} />
                    </button>
                  </div>
                )}
              </div>
            </div>

            {/* Scrollable Revision Diff Stream */}
            <div
              style={{
                flex: 1,
                overflowY: "auto",
                padding: "12px 16px 24px",
                display: "flex",
                flexDirection: "column",
                gap: 14,
              }}
            >
              {visibleRevisions.map((rev) => {
                const loaded = lazyDiffs[rev.diffKey];
                return (
                  <div
                    key={rev.stepId}
                    style={{
                      display: "flex",
                      flexDirection: "column",
                      gap: 7,
                    }}
                  >
                    {/* Revision Context Banner */}
                    <div
                      style={{
                        display: "flex",
                        alignItems: "center",
                        justifyContent: "space-between",
                        gap: 10,
                        padding: "7px 11px",
                        borderRadius: 7,
                        background: "rgba(255, 255, 255, 0.03)",
                        border: "1px solid var(--border-subtle)",
                        flexWrap: "wrap",
                      }}
                    >
                      <div
                        style={{
                          display: "flex",
                          alignItems: "center",
                          gap: 8,
                          minWidth: 0,
                          flex: 1,
                        }}
                      >
                        <Badge
                          tone={
                            rev.revIndex > 0 && rev.removed > 0
                              ? "warn"
                              : "native"
                          }
                        >
                          第 {rev.revIndex + 1} 改 / {rev.uLabel} {rev.opLabel}
                        </Badge>
                        <span
                          className="tcer-num"
                          style={{ fontSize: 11.5, flexShrink: 0 }}
                        >
                          <span style={{ color: "#86efac" }}>+{rev.added}</span>{" "}
                          <span style={{ color: "#fca5a5" }}>
                            -{rev.removed}
                          </span>
                        </span>
                        {rev.promptSnippet && (
                          <span
                            style={{
                              fontSize: 11.5,
                              color: "var(--fg-secondary)",
                              overflow: "hidden",
                              textOverflow: "ellipsis",
                              whiteSpace: "nowrap",
                            }}
                            title={rev.promptSnippet}
                          >
                            提问：{rev.promptSnippet}
                          </span>
                        )}
                      </div>

                      <button
                        type="button"
                        className="btn btn-xs btn-subtle-accent"
                        onClick={() => onJumpToConversationTurn(rev.turnIdx)}
                      >
                        <span>定位对话 {rev.uLabel}</span>
                        <ArrowUpRight size={11} />
                      </button>
                    </div>

                    {loaded ? (
                      <DiffViewer
                        lines={loaded.lines}
                        rawDiff={loaded.raw_diff}
                        newCode={loaded.new_code}
                      />
                    ) : (
                      <div
                        className="card"
                        style={{
                          padding: "14px",
                          display: "flex",
                          flexDirection: "column",
                          gap: 8,
                        }}
                        aria-busy="true"
                        aria-label={`正在解析第 ${rev.revIndex + 1} 版补丁`}
                      >
                        <Skeleton width="38%" height={12} />
                        <Skeleton width="92%" height={13} />
                        <Skeleton width="76%" height={13} />
                      </div>
                    )}
                  </div>
                );
              })}
            </div>
          </>
        )}
      </div>
    </div>
  );
}

import React, { useEffect, useLayoutEffect, useMemo, useRef, useState } from "react";
import {
  ArrowDown,
  ArrowUp,
  ArrowUpRight,
  Calendar,
  ChevronDown,
  ChevronRight,
  Clock,
  FileText,
  Info,
  RefreshCw,
  Sparkles,
  Trash2,
} from "lucide-react";
import {
  Badge,
  CodeBlock,
  CopyButton,
  Drawer,
  EmptyState,
  KpiCard,
  MarkdownBlock,
  Modal,
  SegmentedTabs,
  Skeleton,
  SourceBadge,
  SourceIcon,
  VendorIcon,
  notifyToast,
  prettifyHomePath,
  shortenModelId,
  sourceDisplayName,
  type Artifact,
  type ProjectRef,
} from "@tcer/ui";
import {
  desktopApi,
  listenLlmProgress,
  triggerBrowserDownload,
  type DeleteOutcomeDto,
  type DeletePreviewDto,
  type HiddenEntry,
  type PreparedOutboundRequestDto,
  type SessionIdentity,
  type StoredUploadConfig,
  type UpdateCheckDto,
  type UploadPreviewDto,
  type WeeklyBundleDto,
  type WeeklyProjectSummaryDto,
} from "../ipc";
import { OutboundConfirmModal } from "./InsightsAndSemantics";
import { UpdateSpinnerIcon } from "../sidebarTree";

function fmtTok(n: number): string {
  if (Math.abs(n) >= 1_000_000_000) return `${(n / 1_000_000_000).toFixed(2)}B`;
  if (Math.abs(n) >= 1_000_000) return `${(n / 1_000_000).toFixed(2)}M`;
  if (Math.abs(n) >= 1_000) return `${(n / 1_000).toFixed(1)}K`;
  return String(Math.round(n));
}

function fmtBytes(bytes: number): string {
  if (bytes >= 1024 * 1024) return `${(bytes / (1024 * 1024)).toFixed(1)} MB`;
  if (bytes >= 1024) return `${(bytes / 1024).toFixed(1)} KB`;
  return `${bytes} B`;
}

function fmtMtimeNs(ns: number | undefined | null): string {
  if (!ns || ns <= 0) return "-";
  const ms = ns > 1e15 ? Math.floor(ns / 1_000_000) : ns > 1e12 ? ns : ns * 1000;
  const d = new Date(ms);
  if (Number.isNaN(d.getTime())) return "-";
  const mm = String(d.getMonth() + 1).padStart(2, "0");
  const dd = String(d.getDate()).padStart(2, "0");
  const hh = String(d.getHours()).padStart(2, "0");
  const mi = String(d.getMinutes()).padStart(2, "0");
  return `${mm}-${dd} ${hh}:${mi}`;
}

function deleteModeLabel(mode: string): string {
  switch (mode) {
    case "official":
      return "官方命令";
    case "physical":
      return "直接清理";
    case "hidden":
      return "本地隐藏";
    case "unsupported":
      return "保留不删";
    default:
      return "本地清理";
  }
}

/* ==========================================================================
   2. Global Artifacts Index (会话产物索引)
   ========================================================================== */

function artifactFileName(path: string): string {
  return path.split(/[/\\]/).pop() || path;
}

function effectiveArtifactKind(a: Artifact): string {
  const raw = (a.kind || "").toLowerCase();
  const fname = artifactFileName(a.path).toLowerCase();
  if (fname.startsWith("walkthrough") || fname.includes("_walkthrough")) {
    return "walkthrough";
  }
  if (fname === "task.md" || fname.startsWith("task_") || fname.startsWith("todo")) {
    return "task";
  }
  return raw || "other";
}

function artifactKindLabel(kind: string): string {
  switch ((kind || "").toLowerCase()) {
    case "doc":
    case "brain_doc":
      return "知识文档";
    case "worker":
      return "协同代理记录";
    case "teamwork":
      return "协同记录";
    case "plan":
      return "规划方案";
    case "walkthrough":
      return "验收走查";
    case "task":
      return "任务清单";
    case "report":
      return "调研与审计报告";
    case "code":
    case "scratch":
      return "代码与脚本";
    case "data":
      return "结构化数据";
    case "media":
      return "媒体与图表";
    case "backup":
      return "历史文件备份";
    case "upload":
      return "上传附件";
    case "internal":
      return "运行归档";
    case "other":
    default:
      return "其他产物";
  }
}

function artifactKindTone(
  kind: string,
): "native" | "orch" | "success" | "warn" | "neutral" {
  switch ((kind || "").toLowerCase()) {
    case "plan":
      return "native";
    case "walkthrough":
    case "report":
      return "success";
    case "worker":
    case "teamwork":
      return "orch";
    case "task":
      return "warn";
    default:
      return "neutral";
  }
}

/**
 * Prettifies Claude encoded workspace folder hashes (`-tmp-tcer-swarm-visual-home-work-TCER`
 * or `-home-user-repos-my-app` or `C--Users-foo-work-TCER`) into clean workspace basenames
 * while preserving the full raw path/hash for hover tooltips.
 */
function prettifyArtifactProject(rawProject: string): {
  display: string;
  fullPathHint: string;
} {
  const raw = (rawProject || "").trim();
  if (!raw) return { display: "", fullPathHint: "" };

  if (raw.includes("/") || raw.includes("\\")) {
    const parts = raw.split(/[/\\]/).filter(Boolean);
    return {
      display: parts[parts.length - 1] || raw,
      fullPathHint: raw,
    };
  }

  if (raw.startsWith("-") || /^[A-Za-z]--/.test(raw)) {
    const stripped = raw.replace(/^[A-Za-z]--/, "").replace(/^-+/, "");
    const segs = stripped.split("-").filter(Boolean);
    if (segs.length === 0) return { display: raw, fullPathHint: raw };

    const markers = new Set([
      "work",
      "workspace",
      "workspaces",
      "projects",
      "project",
      "repos",
      "repo",
      "code",
      "dev",
      "Desktop",
      "Documents",
      "src",
    ]);
    let markerIdx = -1;
    for (let i = segs.length - 2; i >= 0; i--) {
      if (markers.has(segs[i])) {
        markerIdx = i;
        break;
      }
    }
    if (markerIdx >= 0 && segs.length - 1 - markerIdx <= 3) {
      return {
        display: segs.slice(markerIdx + 1).join("-"),
        fullPathHint: `/${segs.join("/")}`,
      };
    }
    return {
      display: segs[segs.length - 1],
      fullPathHint: `/${segs.join("/")}`,
    };
  }

  return { display: raw, fullPathHint: raw };
}

type ArtifactSortField = "mtime" | "size";

function DocumentBrowser<T>({
  compact,
  title,
  items,
  selected,
  itemKey,
  renderRow,
  onSelect,
  empty,
  children,
}: {
  compact: boolean;
  title: string;
  items: T[];
  selected: T | null;
  itemKey: (item: T) => string;
  renderRow: (item: T) => React.ReactNode;
  onSelect: (item: T) => void;
  empty: string;
  children: React.ReactNode;
}) {
  const [open, setOpen] = useState(false);
  useEffect(() => {
    if (!compact || !selected) setOpen(false);
  }, [compact, selected]);

  if (!selected) return <EmptyState title={empty} />;
  const activeKey = itemKey(selected);
  return (
    <div className="document-browser" data-compact={compact}>
      <div className="document-list" aria-label={title} role="group">
        {items.map((item) => (
          <button
            type="button"
            key={itemKey(item)}
            className="document-row"
            aria-current={!compact && itemKey(item) === activeKey ? "true" : undefined}
            aria-haspopup={compact ? "dialog" : undefined}
            onClick={() => {
              onSelect(item);
              if (compact) setOpen(true);
            }}
          >
            {renderRow(item)}
            {compact && <ChevronRight size={15} aria-hidden="true" />}
          </button>
        ))}
      </div>
      {compact ? (
        <Drawer
          key={activeKey}
          open={open}
          title={title}
          className="document-drawer"
          onClose={() => setOpen(false)}
        >
          <div className="document-preview">{children}</div>
        </Drawer>
      ) : (
        <section className="document-preview" aria-label={title} key={activeKey}>
          {children}
        </section>
      )}
    </div>
  );
}

export function ArtifactsView({
  compact = false,
  onJumpToSession,
}: {
  compact?: boolean;
  onJumpToSession?: (
    source: string,
    projectHint: string,
    sessionId: string,
  ) => void;
} = {}) {
  const [items, setItems] = useState<Artifact[]>([]);
  const [loading, setLoading] = useState(true);
  const [search, setSearch] = useState("");
  const [sourceFilter, setSourceFilter] = useState<string>("all");
  const [kindFilter, setKindFilter] = useState<string>("all");
  const [sortBy, setSortBy] = useState<ArtifactSortField>("mtime");
  const [sortDir, setSortDir] = useState<"desc" | "asc">("desc");
  const [selectedPath, setSelectedPath] = useState<string | null>(null);
  const [content, setContent] = useState<{ item: Artifact; text: string } | null>(null);

  const load = () => {
    setLoading(true);
    desktopApi
      .collectArtifacts()
      .then(setItems)
      .catch((err) => notifyToast(`读取产物列表失败：${String(err)}`, "warn"))
      .finally(() => setLoading(false));
  };

  useEffect(() => {
    load();
  }, []);

  const sourceOptions = useMemo(() => {
    const m = new Map<string, number>();
    for (const a of items) {
      m.set(a.source, (m.get(a.source) || 0) + 1);
    }
    return Array.from(m.entries()).sort((a, b) => b[1] - a[1]);
  }, [items]);

  const kindOptions = useMemo(() => {
    const m = new Map<string, number>();
    for (const a of items) {
      if (sourceFilter !== "all" && a.source !== sourceFilter) continue;
      const k = effectiveArtifactKind(a);
      m.set(k, (m.get(k) || 0) + 1);
    }
    return Array.from(m.entries()).sort((a, b) => b[1] - a[1]);
  }, [items, sourceFilter]);

  const filtered = useMemo(() => {
    const q = search.trim().toLowerCase();
    const list = items.filter((a) => {
      if (sourceFilter !== "all" && a.source !== sourceFilter) return false;
      const effKind = effectiveArtifactKind(a);
      if (kindFilter !== "all" && effKind !== kindFilter) return false;
      if (!q) return true;
      const fname = artifactFileName(a.path).toLowerCase();
      const proj = prettifyArtifactProject(a.project);
      return (
        fname.includes(q) ||
        proj.display.toLowerCase().includes(q) ||
        (a.project || "").toLowerCase().includes(q) ||
        (a.session_title || "").toLowerCase().includes(q) ||
        artifactKindLabel(effKind).toLowerCase().includes(q)
      );
    });

    return [...list].sort((a, b) => {
      const va = sortBy === "mtime" ? a.mtime_ns || 0 : a.size || 0;
      const vb = sortBy === "mtime" ? b.mtime_ns || 0 : b.size || 0;
      const diff = sortDir === "desc" ? vb - va : va - vb;
      return diff !== 0 ? diff : a.path.localeCompare(b.path);
    });
  }, [items, search, sourceFilter, kindFilter, sortBy, sortDir]);

  const toggleSort = (field: ArtifactSortField) => {
    if (sortBy === field) {
      setSortDir((d) => (d === "desc" ? "asc" : "desc"));
    } else {
      setSortBy(field);
      setSortDir("desc");
    }
  };

  const selected = filtered.find((a) => a.path === selectedPath) ?? filtered[0] ?? null;
  useEffect(() => {
    if (!selected || selected.count > 1) return;
    let stale = false;
    desktopApi.readArtifactPreview(selected.path).then(
      (text) => { if (!stale) setContent({ item: selected, text }); },
      (err) => { if (!stale) setContent({ item: selected, text: `读取失败：${String(err)}` }); },
    );
    return () => { stale = true; };
  }, [selected]);

  const preview = selected && selected.count > 1
    ? `# 运行归档目录\n\n- 目录路径：\`${prettifyHomePath(selected.path)}\`\n- 文件数：${selected.count}\n- 合计大小：${fmtBytes(selected.size)}\n- 最近更新：${fmtMtimeNs(selected.mtime_ns)}`
    : content && content.item === selected ? content.text : "正在读取产物内容…";
  const selName = selected ? artifactFileName(selected.path) : "";
  const isMarkdownPreview =
    Boolean(selected && selected.count > 1) ||
    selName.toLowerCase().endsWith(".md");

  return (
    <div className="library-page">
      <div className="page-controls">
        <div className="page-toolbar">
          <span className="page-caption tcer-num">{filtered.length} 项产物</span>
          <div className="document-tools">
            <input
              type="search"
              className="input"
              aria-label="搜索文件名、项目或类型"
              placeholder="搜索产物"
              value={search}
              onChange={(e) => setSearch(e.target.value)}
            />
            <div className="pill-strip">
              <button
                type="button"
                className="pill-btn"
                aria-pressed={sortBy === "mtime"}
                onClick={() => toggleSort("mtime")}
              >
                <Clock size={12} />
                <span>更新时间</span>
                {sortBy === "mtime" &&
                  (sortDir === "desc" ? (
                    <ArrowDown size={11} />
                  ) : (
                    <ArrowUp size={11} />
                  ))}
              </button>
              <button
                type="button"
                className="pill-btn"
                aria-pressed={sortBy === "size"}
                onClick={() => toggleSort("size")}
              >
                <FileText size={12} />
                <span>文件大小</span>
                {sortBy === "size" &&
                  (sortDir === "desc" ? (
                    <ArrowDown size={11} />
                  ) : (
                    <ArrowUp size={11} />
                  ))}
              </button>
            </div>
            <button
              type="button"
              className="btn btn-sm"
              disabled={loading}
              onClick={load}
              style={{ display: "inline-flex", alignItems: "center", gap: 4 }}
            >
              <RefreshCw size={12} />
              <span>刷新</span>
            </button>
          </div>
        </div>

        {/* Source & Kind Filter Pills */}
        {items.length > 0 && (
          <div
            style={{
              display: "flex",
              alignItems: "center",
              gap: 8,
              flexWrap: "wrap",
            }}
          >
            <div className="pill-strip">
              <button
                type="button"
                className="pill-btn"
                aria-pressed={sourceFilter === "all"}
                onClick={() => { setSourceFilter("all"); setKindFilter("all"); }}
              >
                <span>全部来源</span>
                <span className="pill-count tcer-num">{items.length}</span>
              </button>
              {sourceOptions.map(([src, cnt]) => (
                <button
                  key={`src-${src}`}
                  type="button"
                  className="pill-btn"
                  aria-pressed={sourceFilter === src}
                  onClick={() => { setSourceFilter(src); setKindFilter("all"); }}
                >
                  <SourceIcon source={src} size={13} />
                  <span>{sourceDisplayName(src)}</span>
                  <span className="pill-count tcer-num">{cnt}</span>
                </button>
              ))}
            </div>

            <div className="pill-strip">
              <button
                type="button"
                className="pill-btn"
                aria-pressed={kindFilter === "all"}
                onClick={() => setKindFilter("all")}
              >
                <span>全部类型</span>
              </button>
              {kindOptions.map(([k, cnt]) => (
                <button
                  key={`kind-${k}`}
                  type="button"
                  className="pill-btn"
                  aria-pressed={kindFilter === k}
                  onClick={() => setKindFilter(k)}
                >
                  <span>{artifactKindLabel(k)}</span>
                  <span className="pill-count tcer-num">{cnt}</span>
                </button>
              ))}
            </div>
          </div>
        )}
      </div>

      <DocumentBrowser
        compact={compact}
        title="产物预览"
        items={filtered}
        selected={selected}
        empty={loading ? "正在读取产物…" : items.length ? "没有匹配的产物" : "暂无会话产物"}
        itemKey={(item) => item.path}
        onSelect={(item) => setSelectedPath(item.path)}
        renderRow={(item) => (
          <>
            <SourceIcon source={item.source} size={16} />
            <span className="document-label" title={prettifyHomePath(item.path)}>
              <strong>{artifactFileName(item.path)}{item.count > 1 && `（${item.count} 项）`}</strong>
              <span>{[prettifyArtifactProject(item.project).display, item.session_title || item.session_id].filter(Boolean).join(" / ")}</span>
            </span>
            <span className="document-meta tcer-num">
              <span>{fmtMtimeNs(item.mtime_ns)}</span>
              <span>{artifactKindLabel(effectiveArtifactKind(item))} · {fmtBytes(item.size)}</span>
            </span>
          </>
        )}
      >
        {selected && (
          <>
            <header className="document-heading">
              <div>
                <div className="document-title">
                  <SourceIcon source={selected.source} size={15} />
                  <span style={{ fontWeight: 650, fontSize: 14 }}>
                    {selName}
                  </span>
                  <Badge
                    tone={artifactKindTone(effectiveArtifactKind(selected))}
                  >
                    {artifactKindLabel(effectiveArtifactKind(selected))}
                  </Badge>
                  {selected.project && (
                    <Badge
                      tone="neutral"
                      title={prettifyHomePath(
                        prettifyArtifactProject(selected.project).fullPathHint,
                      )}
                    >
                      项目：{prettifyArtifactProject(selected.project).display}
                    </Badge>
                  )}
                </div>
                <div
                  className="tcer-mono"
                  title={selected.path}
                  style={{
                    fontSize: 11,
                    color: "var(--fg-muted)",
                    wordBreak: "break-all",
                    marginTop: 4,
                  }}
                >
                  {prettifyHomePath(selected.path)}
                </div>
              </div>
              <div
                style={{
                  display: "flex",
                  alignItems: "center",
                  gap: 6,
                  flexShrink: 0,
                }}
              >
                {onJumpToSession &&
                  (selected.session_id || selected.project) && (
                    <button
                      type="button"
                      className="btn btn-sm btn-subtle-accent"
                      title="跳转至产生该产物的会话转录或所属工作区"
                      onClick={() =>
                        onJumpToSession(
                          selected.source,
                          prettifyArtifactProject(selected.project).display ||
                            selected.project ||
                            "",
                          selected.session_id || "",
                        )
                      }
                    >
                      <span>跳转会话</span>
                      <ArrowUpRight size={12} />
                    </button>
                  )}
                <CopyButton text={preview} label="复制全文" />
              </div>
            </header>
            {isMarkdownPreview ? (
              <MarkdownBlock text={preview} />
            ) : (
              <CodeBlock title={selName} code={preview} maxHeight={540} />
            )}
          </>
        )}
      </DocumentBrowser>
    </div>
  );
}

/* ==========================================================================
   3. Cross-Source Weekly Report & Saved AI Documents Archive
   ========================================================================== */

type WeeklyTopMode = "live" | "archive";
type WeeklyContentMode = "board" | "markdown";

interface SavedReportItem {
  id: string;
  kind: string;
  title: string;
  text: string;
  created_at: number;
  model: string;
  scope: string;
  cost_display: string;
  net_loc: number | null;
  source: string;
}

function normalizeSavedReport(raw: Record<string, unknown>, idx: number): SavedReportItem {
  const rawTs = raw.created_at ?? raw.saved_at ?? 0;
  let ts = 0;
  if (typeof rawTs === "number" && Number.isFinite(rawTs)) {
    ts = rawTs > 1e11 ? rawTs : rawTs * 1000;
  } else if (typeof rawTs === "string") {
    const parsed = Date.parse(rawTs);
    if (!Number.isNaN(parsed)) ts = parsed;
  }
  const text = String(raw.text ?? raw.markdown ?? raw.content ?? "");
  const kind = String(raw.kind ?? "report").trim().toLowerCase() || "report";
  const title = String(raw.title ?? "").trim() || `已存文档 #${idx + 1}`;
  const rawScope = String(raw.scope ?? "").replace(/\s*\u00b7\s*/g, " ");
  return {
    id: String(raw.id ?? `rep-${idx}`),
    kind,
    title,
    text,
    created_at: ts,
    model: String(raw.model ?? ""),
    scope: rawScope,
    cost_display: String(raw.cost_display ?? ""),
    net_loc:
      typeof raw.net_loc === "number" && Number.isFinite(raw.net_loc)
        ? raw.net_loc
        : null,
    source: String(raw.source ?? ""),
  };
}

function savedReportKindLabel(kind: string): string {
  switch (kind) {
    case "weekly":
      return "研发周报";
    case "dynamics":
      return "收敛分析";
    case "terms":
      return "术语检测";
    case "crosscheck":
    case "jev_cascade":
      return "交叉复核";
    case "session":
    case "convergence":
      return "会话解读";
    default:
      return "分析文档";
  }
}

function savedReportKindTone(
  kind: string,
): "native" | "orch" | "success" | "warn" | "neutral" {
  switch (kind) {
    case "weekly":
      return "native";
    case "dynamics":
      return "orch";
    case "terms":
      return "warn";
    case "crosscheck":
    case "jev_cascade":
      return "success";
    default:
      return "neutral";
  }
}

function fmtSavedReportTime(ms: number): string {
  if (!ms || ms <= 0) return "-";
  const d = new Date(ms);
  if (Number.isNaN(d.getTime())) return "-";
  const yyyy = d.getFullYear();
  const mm = String(d.getMonth() + 1).padStart(2, "0");
  const dd = String(d.getDate()).padStart(2, "0");
  const hh = String(d.getHours()).padStart(2, "0");
  const mi = String(d.getMinutes()).padStart(2, "0");
  return `${yyyy}-${mm}-${dd} ${hh}:${mi}`;
}

const WEEKDAY_SHORT = ["周日", "周一", "周二", "周三", "周四", "周五", "周六"];

const WEEKLY_SOURCE_COLORS: Record<string, string> = {
  claude: "#e07a5f",
  codex: "#10b981",
  antigravity: "#3b82f6",
  opencode: "#94a3b8",
  omp: "#f59e0b",
  pi: "#34d399",
  t3: "#06b6d4",
};

function enumerateDateRange(since: string, until: string): string[] {
  const m1 = /^(\d{4})-(\d{2})-(\d{2})$/.exec((since || "").trim());
  const m2 = /^(\d{4})-(\d{2})-(\d{2})$/.exec((until || "").trim());
  if (!m1 || !m2) return [];
  const start = new Date(Number(m1[1]), Number(m1[2]) - 1, Number(m1[3]));
  const end = new Date(Number(m2[1]), Number(m2[2]) - 1, Number(m2[3]));
  if (Number.isNaN(start.getTime()) || Number.isNaN(end.getTime()) || end < start) {
    return [];
  }
  const out: string[] = [];
  const cur = new Date(start);
  let guard = 0;
  while (cur <= end && guard < 45) {
    const yyyy = cur.getFullYear();
    const mm = String(cur.getMonth() + 1).padStart(2, "0");
    const dd = String(cur.getDate()).padStart(2, "0");
    out.push(`${yyyy}-${mm}-${dd}`);
    cur.setDate(cur.getDate() + 1);
    guard += 1;
  }
  return out;
}

function computeBiweeklyFallbackRange(workdayOnly: boolean): {
  since: string;
  until: string;
} {
  const now = new Date();
  const jsDay = now.getDay(); // Sun=0..Sat=6
  const daysSinceSat = (jsDay + 1) % 7;
  const thisSat = new Date(now.getFullYear(), now.getMonth(), now.getDate() - daysSinceSat);
  const lastSat = new Date(thisSat);
  lastSat.setDate(thisSat.getDate() - 7);

  const start = new Date(lastSat);
  if (workdayOnly) start.setDate(start.getDate() + 2);
  const end = new Date(thisSat);
  end.setDate(thisSat.getDate() + (workdayOnly ? 5 : 6));

  const fmt = (d: Date) =>
    `${d.getFullYear()}-${String(d.getMonth() + 1).padStart(2, "0")}-${String(
      d.getDate(),
    ).padStart(2, "0")}`;
  return { since: fmt(start), until: fmt(end) };
}

function formatDayHeader(dateStr: string): { md: string; wd: string } {
  const m = /^(\d{4})-(\d{2})-(\d{2})$/.exec(dateStr);
  if (!m) return { md: dateStr, wd: "" };
  const d = new Date(Number(m[1]), Number(m[2]) - 1, Number(m[3]));
  return {
    md: `${m[2]}-${m[3]}`,
    wd: WEEKDAY_SHORT[d.getDay()] || "",
  };
}

function projCost(p: WeeklyProjectSummaryDto): number {
  return p.total_cost ?? p.cost ?? 0;
}
function projTokens(p: WeeklyProjectSummaryDto): number {
  return p.total_tokens ?? p.tokens ?? 0;
}
function projNetLoc(p: WeeklyProjectSummaryDto): number {
  return p.total_net_loc ?? p.net_loc ?? 0;
}
function projPrompts(p: WeeklyProjectSummaryDto): number {
  return p.total_prompts ?? p.prompt_count ?? 0;
}
function projSessionCount(p: WeeklyProjectSummaryDto): number {
  return p.sessions?.length ?? p.session_count ?? 0;
}

// Rust keeps one weekly snapshot for the outbound preview. Serialize writes
// across navigation, and skip obsolete filters before they reach the bridge.
let weeklyQueue = Promise.resolve();

export function WeeklyView({
  compact = false,
  onOpenProject,
  configVersion = 0,
}: {
  compact?: boolean;
  onOpenProject?: (source: string, projectName: string) => void;
  configVersion?: number;
} = {}) {
  const [topMode, setTopMode] = useState<WeeklyTopMode>("live");
  const [savedReports, setSavedReports] = useState<SavedReportItem[]>([]);
  const [archiveLoading, setArchiveLoading] = useState(true);
  const [archiveSearch, setArchiveSearch] = useState("");
  const [archiveKindFilter, setArchiveKindFilter] = useState<string>("all");
  const [selectedReportId, setSelectedReportId] = useState<string | null>(null);

  const [preset, setPreset] = useState("this_week");
  const [workdayOnly, setWorkdayOnly] = useState(false);
  const [source, setSource] = useState("all");
  const [customSince, setCustomSince] = useState("");
  const [customUntil, setCustomUntil] = useState("");
  const [bundle, setBundle] = useState<WeeklyBundleDto | null>(null);
  const [polishedMd, setPolishedMd] = useState<string | null>(null);
  const [showRawMd, setShowRawMd] = useState(false);
  const [contentMode, setContentMode] = useState<WeeklyContentMode>("board");
  const [activeDateFilter, setActiveDateFilter] = useState<string | null>(null);
  const [showSessionDetails, setShowSessionDetails] = useState(false);
  const [loading, setLoading] = useState(true);
  const [error, setError] = useState<string | null>(null);
  const [confirmOpen, setConfirmOpen] = useState(false);
  const [aiJob, setAiJob] = useState<{
    stage:
      | "collecting"
      | "preparing"
      | "connecting"
      | "connected"
      | "thinking"
      | "streaming"
      | "saving";
    model: string;
    range: string;
    estimatedTokens: number | null;
    chars: number;
    reasoningChars: number;
    chunks: number;
    startedAt: number;
    liveMarkdown: string;
  } | null>(null);
  const [showLivePreview, setShowLivePreview] = useState(true);
  const [elapsedSec, setElapsedSec] = useState(0);
  const [aiError, setAiError] = useState<string | null>(null);
  const [autoFallbackNotice, setAutoFallbackNotice] = useState<string | null>(
    null,
  );
  const latestBundleRef = useRef<WeeklyBundleDto | null>(null);
  latestBundleRef.current = bundle;
  const latestErrorRef = useRef<string | null>(null);
  latestErrorRef.current = error;
  const mountedRef = useRef(true);
  useEffect(() => {
    mountedRef.current = true;
    return () => {
      mountedRef.current = false;
    };
  }, []);

  useEffect(() => {
    if (!aiJob) {
      setElapsedSec(0);
      return;
    }
    const tick = () => {
      setElapsedSec(Math.max(0, Math.floor((Date.now() - aiJob.startedAt) / 1000)));
    };
    tick();
    const timer = window.setInterval(tick, 1000);
    return () => window.clearInterval(timer);
  }, [aiJob?.startedAt]);

  useEffect(() => {
    if (!aiJob) return;
    return listenLlmProgress((ev) => {
      if (ev.task !== "weekly") return;
      setAiJob((prev) => {
        if (!prev) return prev;
        const nextStage =
          ev.stage === "connecting" ||
          ev.stage === "connected" ||
          ev.stage === "thinking" ||
          ev.stage === "streaming" ||
          ev.stage === "saving"
            ? ev.stage
            : prev.stage;
        return {
          ...prev,
          stage: nextStage,
          chars: Math.max(prev.chars, ev.chars || 0),
          reasoningChars: Math.max(prev.reasoningChars, ev.reasoning_chars || 0),
          chunks: Math.max(prev.chunks, ev.chunks || 0),
          liveMarkdown: ev.delta ? prev.liveMarkdown + ev.delta : prev.liveMarkdown,
        };
      });
    });
  }, [Boolean(aiJob)]);
  const weeklyRequest = useRef(0);
  const initialAutoCheckedRef = useRef(false);
  const skipNextPresetEffectRef = useRef(false);

  const archiveRequest = useRef(0);
  const loadSavedReports = () => {
    const request = ++archiveRequest.current;
    setArchiveLoading(true);
    desktopApi
      .listSavedLlmReports()
      .then((rawReps) => {
        if (request !== archiveRequest.current) return;
        const normalized = rawReps
          .map((r, i) => normalizeSavedReport(r, i))
          .sort((a, b) => b.created_at - a.created_at);
        setSavedReports(normalized);
        setSelectedReportId((prev) =>
          prev && normalized.some((item) => item.id === prev)
            ? prev
            : (normalized[0]?.id ?? null),
        );
      })
      .catch((err) => {
        if (request === archiveRequest.current) notifyToast(`读取文档库失败：${err}`, "warn");
      })
      .finally(() => {
        if (request === archiveRequest.current) setArchiveLoading(false);
      });
  };

  useEffect(() => {
    loadSavedReports();
  }, []);

  useEffect(() => {
    if (topMode === "archive") {
      loadSavedReports();
    }
  }, [topMode]);

  const archiveKindOptions = useMemo(() => {
    const m = new Map<string, number>();
    for (const r of savedReports) {
      m.set(r.kind, (m.get(r.kind) || 0) + 1);
    }
    return Array.from(m.entries()).sort((a, b) => b[1] - a[1]);
  }, [savedReports]);

  const filteredSavedReports = useMemo(() => {
    const q = archiveSearch.trim().toLowerCase();
    const list = savedReports.filter((r) => {
      if (archiveKindFilter !== "all" && r.kind !== archiveKindFilter) {
        return false;
      }
      if (!q) return true;
      return (
        r.title.toLowerCase().includes(q) ||
        r.scope.toLowerCase().includes(q) ||
        r.model.toLowerCase().includes(q) ||
        savedReportKindLabel(r.kind).toLowerCase().includes(q) ||
        r.text.toLowerCase().includes(q)
      );
    });
    return [...list].sort((a, b) => b.created_at - a.created_at);
  }, [savedReports, archiveKindFilter, archiveSearch]);

  const activeSavedReport = useMemo(
    () =>
      filteredSavedReports.find((r) => r.id === selectedReportId) ??
      filteredSavedReports[0] ??
      null,
    [filteredSavedReports, selectedReportId],
  );

  const handleDeleteSavedReport = async (rep: SavedReportItem) => {
    try {
      const nextRaw = await desktopApi.deleteSavedLlmReport(rep.id);
      archiveRequest.current++;
      setArchiveLoading(false);
      const next = nextRaw
        .map((r, i) => normalizeSavedReport(r, i))
        .sort((a, b) => b.created_at - a.created_at);
      setSavedReports(next);
      if (selectedReportId === rep.id) {
        setSelectedReportId(next[0]?.id ?? null);
      }
      notifyToast(`已删除「${rep.title}」`, "info");
    } catch (err) {
      notifyToast(`删除失败：${String(err)}`, "warn");
    }
  };

  const generate = () => {
    const request = ++weeklyRequest.current;
    const current = () => request === weeklyRequest.current;
    if (preset === "custom" && (!customSince || !customUntil || customSince > customUntil)) {
      setError("请选择有效的日期区间，结束日期不能早于起始日期");
      return;
    }
    setBundle(null);
    setAutoFallbackNotice(null);
    setLoading(true);
    setError(null);
    setAiError(null);
    setPolishedMd(null);
    setActiveDateFilter(null);
    weeklyQueue = weeklyQueue.then(async () => {
      if (!current()) return;
      let res = await desktopApi.collectWeekly({
        preset,
        workdayOnly,
        customSince,
        customUntil,
        source,
      });
      if (!current()) return;
      // Defensive fallback if binary predates native `biweekly` preset arm
      if (preset === "biweekly") {
        const span = enumerateDateRange(
          res.aggregate.since,
          res.aggregate.until,
        );
        if (span.length > 0 && span.length <= 7) {
          const fb = computeBiweeklyFallbackRange(workdayOnly);
          res = await desktopApi.collectWeekly({
            preset: "custom",
            workdayOnly,
            customSince: fb.since,
            customUntil: fb.until,
            source,
          });
          if (!current()) return;
        }
      }

      // Smart initial-mount fallback: when opening on Saturday morning before
      // any sessions in the new Sat..Fri cycle, seamlessly fall back to `last_week`
      if (!initialAutoCheckedRef.current) {
        initialAutoCheckedRef.current = true;
        if (
          preset === "this_week" &&
          (res.aggregate.total_sessions ?? 0) === 0 &&
          (res.aggregate.project_summaries?.length ?? 0) === 0
        ) {
          const lastRes = await desktopApi.collectWeekly({
            preset: "last_week",
            workdayOnly,
            customSince: "",
            customUntil: "",
            source,
          });
          if (!current()) return;
          if (
            (lastRes.aggregate.total_sessions ?? 0) > 0 ||
            (lastRes.aggregate.project_summaries?.length ?? 0) > 0
          ) {
            skipNextPresetEffectRef.current = true;
            setPreset("last_week");
            latestBundleRef.current = lastRes;
            setBundle(lastRes);
            setAutoFallbackNotice(
              "本周新周期（周六起算）尚无会话记录，已自动切换展示上一完整周报",
            );
            return;
          }
        }
      }

      if (current()) {
        latestBundleRef.current = res;
        setBundle(res);
      }
    }).catch((err) => {
      if (current()) {
        latestErrorRef.current = String(err);
        setError(String(err));
      }
    }).finally(() => {
      if (current()) setLoading(false);
    });
  };

  useLayoutEffect(() => {
    if (skipNextPresetEffectRef.current) {
      skipNextPresetEffectRef.current = false;
      setLoading(false);
    } else if (preset !== "custom") {
      generate();
    } else if (customSince && customUntil) {
      if (customSince <= customUntil) {
        generate();
      } else {
        setBundle(null);
        setPolishedMd(null);
        setLoading(false);
        setError("结束日期不能早于起始日期");
      }
    } else {
      setBundle(null);
      setPolishedMd(null);
      setError(null);
      setLoading(false);
    }
    return () => { weeklyRequest.current++; };
  }, [preset, workdayOnly, source, customSince, customUntil]);

  useEffect(() => {
    if (!confirmOpen || loading) return;
    if (error) {
      setConfirmOpen(false);
    } else if (bundle && bundle.aggregate.total_sessions === 0) {
      setConfirmOpen(false);
      notifyToast("所选时间区间内暂无实质性会话，无需 AI 总结", "info");
    }
  }, [confirmOpen, loading, error, bundle]);

  const customRangeInvalid =
    preset === "custom" &&
    (!customSince || !customUntil || customSince > customUntil);
  const canStartAiSummary =
    !aiJob &&
    !customRangeInvalid &&
    (loading || (Boolean(bundle) && (bundle?.aggregate.total_sessions ?? 0) > 0));

  const startWeeklyAiBackgroundJob = async (req: {
    prepared: PreparedOutboundRequestDto | null;
    scopes: string[];
    detail: string;
  }) => {
    const startedAt = Date.now();
    setAiError(null);
    setShowLivePreview(true);
    setAiJob({
      stage: req.prepared ? "connecting" : latestBundleRef.current ? "preparing" : "collecting",
      model: req.prepared?.model || "",
      range: latestBundleRef.current
        ? `${latestBundleRef.current.aggregate.since} ~ ${latestBundleRef.current.aggregate.until}`
        : preset === "custom" && customSince && customUntil
          ? `${customSince} ~ ${customUntil}`
          : "",
      estimatedTokens: req.prepared?.estimated_tokens ?? null,
      chars: 0,
      reasoningChars: 0,
      chunks: 0,
      startedAt,
      liveMarkdown: "",
    });

    try {
      let prep = req.prepared;
      if (!prep) {
        await weeklyQueue;
        if (latestErrorRef.current) {
          throw new Error(latestErrorRef.current);
        }
        const curBundle = latestBundleRef.current;
        if (!curBundle || curBundle.aggregate.total_sessions === 0) {
          if (mountedRef.current) setAiJob(null);
          notifyToast("所选时间区间内暂无实质性会话，无需 AI 总结", "info");
          return;
        }
        if (mountedRef.current) {
          setAiJob((prev) =>
            prev
              ? {
                  ...prev,
                  stage: "preparing",
                  range: `${curBundle.aggregate.since} ~ ${curBundle.aggregate.until}`,
                }
              : prev,
          );
        }
        prep = await desktopApi.prepareLlmRequest({
          task: "weekly",
          sessionIndex: null,
          scopesOverride: req.scopes,
          dialogDetailOverride: req.detail,
          inputText: null,
        });
      }

      if (prep.warnings.length > 0) {
        throw new Error(prep.warnings.join("；"));
      }
      if (!prep.payload_sha256) {
        throw new Error("外发摘要校验缺失，请重试");
      }

      if (mountedRef.current) {
        setAiJob((prev) =>
          prev
            ? {
                ...prev,
                stage: "connecting",
                model: prep.model || prev.model || "远端模型",
                estimatedTokens: prep.estimated_tokens,
              }
            : prev,
        );
      }

      const res = await desktopApi.executeConfirmedLlm({
        confirmed: true,
        expectedSha256: prep.payload_sha256,
        task: "weekly",
        sessionIndex: null,
        scopesOverride: req.scopes,
        dialogDetailOverride: req.detail,
        inputText: null,
      });

      if (!res.saved_report_id) {
        notifyToast(
          res.audit_warnings[0] ?? "周报未保存到文档库，请下载留存",
          "warn",
        );
      } else {
        notifyToast("AI 周报总结已生成并存入 AI 文档库", "success");
      }
      if (!mountedRef.current) return;
      setPolishedMd(res.markdown);
      setShowRawMd(false);
      setContentMode("markdown");
      loadSavedReports();
    } catch (err) {
      const msg = err instanceof Error ? err.message : String(err);
      notifyToast(`AI 周报总结失败：${msg}`, "warn");
      if (mountedRef.current) setAiError(msg);
    } finally {
      if (mountedRef.current) setAiJob(null);
    }
  };

  const dedupeCost =
    bundle?.dedupe_cost ?? bundle?.aggregate.dedupe_cost ?? 0;
  const dedupeTokens =
    bundle?.dedupe_tokens ?? bundle?.aggregate.dedupe_tokens ?? 0;

  // Daily engineering rhythm across the date span
  const rhythmDays = useMemo(() => {
    if (!bundle) return [];
    const dates = enumerateDateRange(
      bundle.aggregate.since,
      bundle.aggregate.until,
    );
    const dayIdx = bundle.aggregate.day_index || {};
    const statsByDate = new Map<
      string,
      {
        sessions: number;
        prompts: number;
        cost: number;
        netLoc: number;
        projects: Set<string>;
      }
    >();

    for (const d of dates) {
      statsByDate.set(d, {
        sessions: 0,
        prompts: 0,
        cost: 0,
        netLoc: 0,
        projects: new Set(dayIdx[d] || []),
      });
    }

    for (const p of bundle.aggregate.project_summaries || []) {
      for (const s of p.sessions || []) {
        const activeDates =
          s.active_dates && s.active_dates.length > 0
            ? s.active_dates
            : s.date_str
              ? [s.date_str]
              : [];
        const primaryDate = s.date_str || activeDates[0];
        if (primaryDate && statsByDate.has(primaryDate)) {
          const st = statsByDate.get(primaryDate)!;
          st.sessions += 1;
          st.prompts += s.prompts?.length ?? 0;
          st.cost += s.cost || 0;
          st.netLoc += s.net_loc || 0;
          st.projects.add(p.name);
        }
        for (const ad of activeDates) {
          if (statsByDate.has(ad)) {
            const st = statsByDate.get(ad)!;
            if (ad !== primaryDate && st.sessions === 0) {
              st.sessions += 1;
            }
            st.projects.add(p.name);
          }
        }
      }
    }

    const list = dates.map((d) => {
      const st = statsByDate.get(d)!;
      const hdr = formatDayHeader(d);
      const activityScore =
        st.sessions > 0
          ? st.sessions
          : st.projects.size > 0
            ? st.projects.size
            : 0;
      return {
        date: d,
        md: hdr.md,
        wd: hdr.wd,
        sessions: st.sessions,
        prompts: st.prompts,
        cost: st.cost,
        netLoc: st.netLoc,
        projectNames: Array.from(st.projects),
        activityScore,
      };
    });

    const maxScore = list.reduce((max, x) => Math.max(max, x.activityScore), 1);
    return list.map((x) => ({
      ...x,
      heightPct: (x.activityScore / maxScore) * 100,
    }));
  }, [bundle]);

  // Source & Model breakdown
  const sourceShares = useMemo(() => {
    if (!bundle) return [];
    const counts = new Map<string, number>();
    const rawMap = bundle.aggregate.source_counts;
    if (rawMap && Object.keys(rawMap).length > 0) {
      for (const [k, v] of Object.entries(rawMap)) {
        if (v > 0) counts.set(k, v);
      }
    } else {
      for (const p of bundle.aggregate.project_summaries || []) {
        if (p.sessions && p.sessions.length > 0) {
          for (const s of p.sessions) {
            counts.set(s.source, (counts.get(s.source) || 0) + 1);
          }
        } else {
          for (const src of p.sources || []) {
            counts.set(src, (counts.get(src) || 0) + 1);
          }
        }
      }
    }
    const total = Array.from(counts.values()).reduce((a, b) => a + b, 0);
    return Array.from(counts.entries())
      .sort((a, b) => b[1] - a[1])
      .map(([src, cnt]) => ({
        source: src,
        count: cnt,
        pct: total > 0 ? (cnt / total) * 100 : 0,
        color: WEEKLY_SOURCE_COLORS[src] || "#60a5fa",
      }));
  }, [bundle]);

  const modelShares = useMemo(() => {
    if (!bundle) return [];
    const counts = new Map<string, number>();
    const rawMap = bundle.aggregate.model_counts;
    if (rawMap && Object.keys(rawMap).length > 0) {
      for (const [k, v] of Object.entries(rawMap)) {
        if (k && v > 0) counts.set(k, v);
      }
    } else {
      for (const p of bundle.aggregate.project_summaries || []) {
        for (const s of p.sessions || []) {
          for (const m of s.models || []) {
            if (m) counts.set(m, (counts.get(m) || 0) + 1);
          }
        }
      }
    }
    const total = Array.from(counts.values()).reduce((a, b) => a + b, 0);
    const entries = Array.from(counts.entries()).sort((a, b) => b[1] - a[1]);
    const maxCnt = entries[0]?.[1] || 1;
    return entries.slice(0, 6).map(([model, cnt]) => ({
      model,
      count: cnt,
      pct: total > 0 ? (cnt / total) * 100 : 0,
      barPct: (cnt / maxCnt) * 100,
    }));
  }, [bundle]);

  const filteredProjects = useMemo(() => {
    const projs = bundle?.aggregate.project_summaries || [];
    if (!activeDateFilter) return projs;
    return projs.filter((p) => {
      if ((p.active_dates || []).includes(activeDateFilter)) return true;
      return (p.sessions || []).some(
        (s) =>
          s.date_str === activeDateFilter ||
          (s.active_dates || []).includes(activeDateFilter),
      );
    });
  }, [bundle, activeDateFilter]);

  const activeMd =
    polishedMd && !showRawMd
      ? polishedMd
      : bundle?.offline_markdown || "";

  return (
    <div className={topMode === "archive" ? "library-page" : "report-page weekly-page"}>
      <div className="page-controls">
        <div
          style={{
            display: "flex",
            alignItems: "center",
            justifyContent: "space-between",
            gap: 12,
            flexWrap: "wrap",
          }}
        >
          <SegmentedTabs<WeeklyTopMode>
            active={topMode}
            onChange={setTopMode}
            tabs={[
              {
                id: "live",
                label: "周报汇总",
              },
              {
                id: "archive",
                label: "AI 文档库",
                badge: savedReports.length,
              },
            ]}
          />

          {topMode === "live" ? (
            <div className="page-actions" style={{ gap: 6 }}>
              {activeMd && (
                <>
                  <CopyButton
                    className="btn btn-sm"
                    text={activeMd}
                    label="复制周报"
                  />
                  <button
                    type="button"
                    className="btn btn-sm"
                    onClick={() => {
                      triggerBrowserDownload(
                        `tcer-weekly-${bundle?.aggregate.since || "report"}.md`,
                        "text/markdown; charset=utf-8",
                        activeMd,
                      );
                      notifyToast("已导出周报 Markdown", "success");
                    }}
                  >
                    导出 Markdown
                  </button>
                </>
              )}
              <button
                type="button"
                className="btn btn-sm btn-primary"
                disabled={!canStartAiSummary}
                onClick={() => setConfirmOpen(true)}
                title={
                  aiJob
                    ? "正在后台生成 AI 周报总结…"
                    : "AI 总结周报\n随时可点；确认后后台自动收集、组装并实时流式生成"
                }
              >
                {aiJob ? (
                  <UpdateSpinnerIcon size={12} />
                ) : (
                  <Sparkles size={12} />
                )}
                <span>{aiJob ? "AI 总结中…" : "AI 总结周报"}</span>
              </button>
            </div>
          ) : (
            <div className="document-tools">
              <input
                type="search"
                className="input"
                aria-label="搜索标题、范围或正文"
                placeholder="搜索文档"
                value={archiveSearch}
                onChange={(e) => setArchiveSearch(e.target.value)}
              />
            </div>
          )}
        </div>

        {topMode === "live" ? (
          <div
            style={{
              display: "flex",
              alignItems: "center",
              gap: 10,
              flexWrap: "wrap",
              paddingTop: 8,
              borderTop: "1px solid var(--border-subtle)",
            }}
          >
            <select
              className="select"
              value={preset}
              onChange={(e) => {
                setAutoFallbackNotice(null);
                setPreset(e.target.value);
              }}
            >
              <option value="this_week">本周迭代</option>
              <option value="last_week">上周迭代</option>
              <option value="biweekly">近两周</option>
              <option value="last_30_days">近 30 天</option>
              <option value="custom">自定义区间</option>
            </select>

            {preset === "custom" && (
              <>
                <input
                  type="date"
                  className="input"
                  value={customSince}
                  onChange={(e) => setCustomSince(e.target.value)}
                />
                <span>~</span>
                <input
                  type="date"
                  className="input"
                  value={customUntil}
                  onChange={(e) => setCustomUntil(e.target.value)}
                />
              </>
            )}

            <select
              className="select"
              value={source}
              onChange={(e) => setSource(e.target.value)}
            >
              <option value="all">全部数据源</option>
              <option value="claude">Claude Code</option>
              <option value="codex">Codex</option>
              <option value="opencode">OpenCode</option>
              <option value="omp">Oh My Pi</option>
              <option value="pi">Pi</option>
              <option value="antigravity">Antigravity</option>
              <option value="t3">T3 Code</option>
            </select>

            {preset !== "last_30_days" && preset !== "custom" && (
              <label
                style={{
                  display: "inline-flex",
                  alignItems: "center",
                  gap: 5,
                  fontSize: 12.5,
                  cursor: "pointer",
                }}
              >
                <input
                  type="checkbox"
                  checked={workdayOnly}
                  onChange={(e) => setWorkdayOnly(e.target.checked)}
                />
                仅统计工作日
              </label>
            )}

            <button
              type="button"
              className="btn"
              disabled={loading}
              onClick={generate}
              style={{ display: "inline-flex", alignItems: "center", gap: 5 }}
            >
              <RefreshCw size={13} />
              <span>{loading ? "汇总中…" : "重新生成"}</span>
            </button>
          </div>
        ) : (
          savedReports.length > 0 && (
            <div
              style={{
                display: "flex",
                alignItems: "center",
                gap: 8,
                flexWrap: "wrap",
                paddingTop: 8,
                borderTop: "1px solid var(--border-subtle)",
              }}
            >
              <div className="pill-strip">
                <button
                  type="button"
                  className="pill-btn"
                  aria-pressed={archiveKindFilter === "all"}
                  onClick={() => setArchiveKindFilter("all")}
                >
                  <span>全部文档</span>
                  <span className="pill-count tcer-num">
                    {savedReports.length}
                  </span>
                </button>
                {archiveKindOptions.map(([k, cnt]) => (
                  <button
                    key={`wk-rk-${k}`}
                    type="button"
                    className="pill-btn"
                    aria-pressed={archiveKindFilter === k}
                    onClick={() => setArchiveKindFilter(k)}
                  >
                    <span>{savedReportKindLabel(k)}</span>
                    <span className="pill-count tcer-num">{cnt}</span>
                  </button>
                ))}
              </div>
            </div>
          )
        )}
      </div>

      {aiJob && (
        <div
          className="card"
          style={{
            display: "flex",
            flexDirection: "column",
            gap: 10,
            padding: "11px 14px",
            borderColor: "rgba(96, 165, 250, 0.35)",
            background: "rgba(59, 130, 246, 0.08)",
          }}
        >
          <div
            style={{
              display: "flex",
              alignItems: "center",
              justifyContent: "space-between",
              gap: 12,
              flexWrap: "wrap",
            }}
          >
            <div style={{ display: "inline-flex", alignItems: "center", gap: 9 }}>
              <UpdateSpinnerIcon size={14} />
              <span style={{ fontSize: 12.5, color: "#dbeafe" }}>
                {aiJob.stage === "collecting" && "① 正在后台收集所选区间的本地会话…"}
                {aiJob.stage === "preparing" && "② 正在提取对话进展并组装外发提示词…"}
                {aiJob.stage === "connecting" && (
                  <>
                    ③ 正在发送至{" "}
                    <strong className="tcer-mono">
                      {shortenModelId(aiJob.model) || aiJob.model}
                    </strong>
                    {aiJob.estimatedTokens
                      ? `（约 ${aiJob.estimatedTokens.toLocaleString()} Token）`
                      : ""}
                    …
                  </>
                )}
                {aiJob.stage === "connected" && (
                  <>
                    ④ 已连通{" "}
                    <strong className="tcer-mono">
                      {shortenModelId(aiJob.model) || aiJob.model}
                    </strong>
                    ，等待模型首包输出…
                  </>
                )}
                {aiJob.stage === "thinking" && (
                  <>
                    ④{" "}
                    <strong className="tcer-mono">
                      {shortenModelId(aiJob.model) || aiJob.model}
                    </strong>{" "}
                    正在深度思考（已思考 {aiJob.reasoningChars.toLocaleString()} 字）…
                  </>
                )}
                {aiJob.stage === "streaming" && (
                  <>
                    ⑤{" "}
                    <strong className="tcer-mono">
                      {shortenModelId(aiJob.model) || aiJob.model}
                    </strong>{" "}
                    正在实时生成周报（已输出 {aiJob.chars.toLocaleString()} 字）…
                  </>
                )}
                {aiJob.stage === "saving" && "⑥ 生成完成，正在写入 AI 文档库…"}
                {aiJob.range ? ` · ${aiJob.range}` : ""}
              </span>
            </div>

            <div
              className="tcer-num"
              style={{
                display: "inline-flex",
                alignItems: "center",
                gap: 8,
                fontSize: 12,
                color: "#93c5fd",
              }}
            >
              <span>已耗时 {elapsedSec}s</span>
              {aiJob.liveMarkdown && (
                <button
                  type="button"
                  className="btn btn-xs"
                  onClick={() => setShowLivePreview((v) => !v)}
                >
                  {showLivePreview ? "收起实时正文" : "展开实时正文"}
                </button>
              )}
            </div>
          </div>

          {aiJob.liveMarkdown && showLivePreview && (
            <div
              style={{
                maxHeight: 360,
                overflowY: "auto",
                padding: "10px 12px",
                borderRadius: 7,
                background: "var(--bg-1)",
                border: "1px solid var(--border-subtle)",
              }}
            >
              <MarkdownBlock text={aiJob.liveMarkdown} />
            </div>
          )}
        </div>
      )}

      {aiError && !aiJob && (
        <div
          className="card"
          style={{
            borderColor: "rgba(239,68,68,0.45)",
            color: "#fca5a5",
            display: "flex",
            alignItems: "center",
            justifyContent: "space-between",
            gap: 12,
            flexWrap: "wrap",
          }}
        >
          <span style={{ fontSize: 12.5 }}>AI 周报总结失败：{aiError}</span>
          <button
            type="button"
            className="btn btn-sm"
            onClick={() => {
              setAiError(null);
              setConfirmOpen(true);
            }}
          >
            重试
          </button>
        </div>
      )}

      {topMode === "archive" ? (
        archiveLoading && savedReports.length === 0 ? (
          <div
            className="card"
            style={{
              display: "flex",
              flexDirection: "column",
              gap: 12,
              padding: 20,
            }}
          >
            <div
              style={{
                display: "inline-flex",
                alignItems: "center",
                gap: 8,
                fontSize: 13,
                color: "var(--fg-secondary)",
              }}
            >
              <UpdateSpinnerIcon size={14} />
              <span>正在读取本地 AI 文档库…</span>
            </div>
            <Skeleton height={44} radius={8} />
            <Skeleton height={44} radius={8} width="92%" />
            <Skeleton height={44} radius={8} width="84%" />
          </div>
        ) : (
        <DocumentBrowser
          compact={compact}
          title="文档预览"
          items={filteredSavedReports}
          selected={activeSavedReport}
          empty={archiveLoading ? "正在读取文档…" : savedReports.length ? "没有匹配的文档" : "暂无已保存的分析报告或周报"}
          itemKey={(report) => report.id}
          onSelect={(report) => setSelectedReportId(report.id)}
          renderRow={(report) => (
            <>
              <FileText size={16} aria-hidden="true" />
              <span className="document-label" title={report.title}>
                <strong>{report.title}</strong>
                <span>{[report.scope, report.cost_display].filter(Boolean).join(" · ")}</span>
              </span>
              <span className="document-meta tcer-num">
                <span>{fmtSavedReportTime(report.created_at)}</span>
                <span>{savedReportKindLabel(report.kind)}</span>
              </span>
            </>
          )}
        >
          {activeSavedReport && (
            <>
              <header className="document-heading">
                <div>
                  <div className="document-title">
                    <span
                      style={{
                        fontWeight: 650,
                        fontSize: 15,
                        color: "var(--fg-white)",
                      }}
                    >
                      {activeSavedReport.title}
                    </span>
                    <Badge tone={savedReportKindTone(activeSavedReport.kind)}>
                      {savedReportKindLabel(activeSavedReport.kind)}
                    </Badge>
                  </div>
                  <div
                    className="tcer-num"
                    style={{
                      display: "flex",
                      alignItems: "center",
                      gap: 12,
                      flexWrap: "wrap",
                      fontSize: 12,
                      color: "var(--fg-muted)",
                      marginTop: 5,
                    }}
                  >
                    <span>{fmtSavedReportTime(activeSavedReport.created_at)}</span>
                    {activeSavedReport.scope && (
                      <span>{activeSavedReport.scope}</span>
                    )}
                    {activeSavedReport.cost_display && (
                      <span>{activeSavedReport.cost_display}</span>
                    )}
                    {activeSavedReport.model && (
                      <span>{shortenModelId(activeSavedReport.model)}</span>
                    )}
                  </div>
                </div>
                <div
                  style={{
                    display: "flex",
                    alignItems: "center",
                    gap: 6,
                    flexShrink: 0,
                  }}
                >
                  <CopyButton text={activeSavedReport.text} label="复制全文" />
                  <button
                    type="button"
                    className="btn btn-sm"
                    onClick={() => {
                      const safeName = activeSavedReport.title.replace(
                        /[\\/:*?"<>|]/g,
                        "_",
                      );
                      triggerBrowserDownload(
                        `${safeName}.md`,
                        "text/markdown;charset=utf-8",
                        activeSavedReport.text,
                      );
                    }}
                  >
                    导出 Markdown
                  </button>
                  <button
                    type="button"
                    className="btn btn-sm"
                    aria-label="删除文档"
                    title="删除记录\n从本地文档库永久移除该条目"
                    onClick={() =>
                      void handleDeleteSavedReport(activeSavedReport)
                    }
                    style={{ color: "#fca5a5" }}
                  >
                    <Trash2 size={13} />
                  </button>
                </div>
              </header>
              <MarkdownBlock text={activeSavedReport.text} />
            </>
          )}
        </DocumentBrowser>
        )
      ) : (
        <>

      {autoFallbackNotice && (
        <div
          style={{
            display: "flex",
            alignItems: "center",
            justifyContent: "space-between",
            gap: 10,
            padding: "8px 13px",
            borderRadius: 8,
            background: "rgba(59, 130, 246, 0.08)",
            border: "1px solid rgba(96, 165, 250, 0.24)",
            fontSize: 12,
            color: "#bfdbfe",
          }}
        >
          <div style={{ display: "inline-flex", alignItems: "center", gap: 7 }}>
            <Info size={13} />
            <span>{autoFallbackNotice}</span>
          </div>
          <div style={{ display: "inline-flex", alignItems: "center", gap: 6 }}>
            <button
              type="button"
              className="btn btn-xs"
              onClick={() => {
                setAutoFallbackNotice(null);
                setPreset("this_week");
              }}
            >
              查看本周空周期
            </button>
            <button
              type="button"
              className="btn btn-xs btn-ghost"
              onClick={() => setAutoFallbackNotice(null)}
            >
              知道了
            </button>
          </div>
        </div>
      )}

      {error && (
        <div
          className="card"
          style={{ borderColor: "rgba(239,68,68,0.45)", color: "#fca5a5" }}
        >
          {error}
        </div>
      )}

      {loading && !bundle && (
        <div
          style={{
            display: "flex",
            flexDirection: "column",
            gap: 14,
          }}
          aria-busy="true"
          aria-live="polite"
        >
          <div
            className="card"
            style={{
              display: "flex",
              alignItems: "center",
              gap: 10,
              padding: "12px 14px",
            }}
          >
            <UpdateSpinnerIcon size={15} />
            <div style={{ display: "flex", flexDirection: "column", gap: 2 }}>
              <span
                style={{
                  fontSize: 13,
                  fontWeight: 600,
                  color: "var(--fg-white)",
                }}
              >
                正在跨源扫描本地会话并汇总周报…
              </span>
              <span style={{ fontSize: 12, color: "var(--fg-muted)" }}>
                依次读取各数据源的项目、提问记录与代码变更，请稍候
              </span>
            </div>
          </div>
          <div className="kpi-grid">
            <Skeleton height={84} radius={10} />
            <Skeleton height={84} radius={10} />
            <Skeleton height={84} radius={10} />
            <Skeleton height={84} radius={10} />
          </div>
          <div className="weekly-breakdown">
            <Skeleton height={164} radius={10} />
            <Skeleton height={164} radius={10} />
          </div>
          <Skeleton height={128} radius={10} />
          <Skeleton height={128} radius={10} />
        </div>
      )}

      {!bundle && preset === "custom" && !loading && !error && (
        <EmptyState title="请选择起止日期，选择后将自动汇总周报" />
      )}
      {bundle && (
        <>
          {/* KPI Grid */}
          <div className="kpi-grid">
            <KpiCard
              label="统计区间"
              value={`${bundle.aggregate.since} ~ ${bundle.aggregate.until}`}
              sub={`${bundle.aggregate.title_label}，活跃 ${bundle.aggregate.active_days} 天`}
            />
            <KpiCard
              label="活跃会话与工作流"
              value={String(bundle.aggregate.total_sessions)}
              sub={`真实用户提问 ${(bundle.aggregate.total_prompts ?? 0).toLocaleString()} 条`}
            />
            <KpiCard
              label="区间去重总成本"
              value={`$${bundle.aggregate.total_cost.toFixed(2)}`}
              sub={
                dedupeCost > 0 || dedupeTokens > 0
                  ? `已扣重叠 -$${dedupeCost.toFixed(2)}${dedupeTokens > 0 ? ` (${fmtTok(dedupeTokens)})` : ""} · 净 ${fmtTok(bundle.aggregate.total_tokens)}`
                  : `总 Token ${fmtTok(bundle.aggregate.total_tokens)}`
              }
            />
            <KpiCard
              label="区间净增代码行"
              value={bundle.aggregate.total_net_loc.toLocaleString()}
              sub={
                typeof bundle.aggregate.total_added === "number" &&
                typeof bundle.aggregate.total_deleted === "number"
                  ? `+${bundle.aggregate.total_added.toLocaleString()} / -${bundle.aggregate.total_deleted.toLocaleString()}（${(bundle.aggregate.project_summaries || []).length} 个项目）`
                  : `涉及工程项目 ${(bundle.aggregate.project_summaries || []).length} 个`
              }
            />
          </div>

          {/* 7-Day / Daily Engineering Rhythm Strip + Source/Vendor Share Breakdown */}
          {bundle.aggregate.total_sessions > 0 && (
            <div className="weekly-breakdown">
              {/* Daily Rhythm Bar Strip */}
              <div
                className="card"
                style={{
                  display: "flex",
                  flexDirection: "column",
                  justifyContent: "space-between",
                  gap: 10,
                }}
              >
                <div
                  style={{
                    display: "flex",
                    alignItems: "center",
                    justifyContent: "space-between",
                    gap: 8,
                    flexWrap: "wrap",
                  }}
                >
                  <div style={{ display: "flex", alignItems: "center", gap: 6 }}>
                    <Calendar size={14} style={{ color: "var(--accent-native-bright)" }} />
                    <span style={{ fontWeight: 650, fontSize: 13 }}>
                      每日活跃度
                    </span>
                  </div>
                  {activeDateFilter && (
                    <button
                      type="button"
                      className="btn btn-sm"
                      onClick={() => setActiveDateFilter(null)}
                    >
                      已筛 {activeDateFilter} ×
                    </button>
                  )}
                </div>

                <div
                  style={{
                    display: "grid",
                    gridTemplateColumns: `repeat(${Math.max(1, rhythmDays.length)}, minmax(2.5rem, 1fr))`,
                    overflowX: "auto",
                    gap: rhythmDays.length > 14 ? 3 : 7,
                    alignItems: "end",
                    minHeight: 112,
                    paddingTop: 8,
                  }}
                >
                  {rhythmDays.map((d) => {
                    const isSel = activeDateFilter === d.date;
                    const active = d.activityScore > 0;
                    return (
                      <button
                        key={d.date}
                        type="button"
                        aria-pressed={isSel}
                        onClick={() =>
                          setActiveDateFilter(isSel ? null : d.date)
                        }
                        title={`${d.date} (${d.wd})：${d.sessions} 会话，${d.prompts} 提问，$${d.cost.toFixed(2)}，净增 ${d.netLoc} 行${d.projectNames.length > 0 ? `\n项目：${d.projectNames.join("、")}` : ""}`}
                        style={{
                          background: isSel
                            ? "rgba(59, 130, 246, 0.16)"
                            : "transparent",
                          border: isSel
                            ? "1px solid rgba(59, 130, 246, 0.45)"
                            : "1px solid transparent",
                          borderRadius: 6,
                          padding: rhythmDays.length > 14 ? "4px 1px" : "6px 4px",
                          cursor: "pointer",
                          display: "flex",
                          flexDirection: "column",
                          alignItems: "center",
                          gap: 4,
                          color: "inherit",
                        }}
                      >
                        <span
                          className="tcer-num"
                          style={{
                            fontSize: 10.5,
                            color: active
                              ? "var(--fg-primary)"
                              : "var(--fg-muted)",
                            fontWeight: active ? 600 : 400,
                          }}
                        >
                          {active && rhythmDays.length <= 14
                            ? d.sessions || d.projectNames.length
                            : ""}
                        </span>
                        <div
                          style={{
                            width: "100%",
                            maxWidth: 26,
                            height: 58,
                            borderRadius: 5,
                            background: "var(--bg-0)",
                            display: "flex",
                            alignItems: "flex-end",
                            overflow: "hidden",
                          }}
                        >
                          <div
                            style={{
                              width: "100%",
                              height: active
                                ? `${Math.max(14, d.heightPct)}%`
                                : "4%",
                              background: isSel
                                ? "var(--accent-native-bright)"
                                : active
                                  ? "rgba(59, 130, 246, 0.78)"
                                  : "rgba(255,255,255,0.06)",
                              borderRadius: 4,
                              transition: "height 0.2s ease",
                            }}
                          />
                        </div>
                        {rhythmDays.length <= 14 && (
                          <span
                            style={{
                              fontSize: 10.5,
                              color: active
                                ? "var(--fg-secondary)"
                                : "var(--fg-muted)",
                              whiteSpace: "nowrap",
                            }}
                          >
                            {d.wd}
                          </span>
                        )}
                        <span
                          className="tcer-num"
                          style={{
                            fontSize: 10,
                            color: "var(--fg-muted)",
                            whiteSpace: "nowrap",
                          }}
                        >
                          {rhythmDays.length > 16 ? d.md.slice(3) : d.md}
                        </span>
                      </button>
                    );
                  })}
                </div>
              </div>

              {/* SourceIcon & VendorIcon Share Breakdown */}
              <div
                className="card"
                style={{
                  display: "flex",
                  flexDirection: "column",
                  gap: 12,
                }}
              >
                <div>
                  <div
                    style={{
                      fontWeight: 650,
                      fontSize: 12.5,
                      marginBottom: 6,
                    }}
                  >
                    工具来源分布
                  </div>
                  {sourceShares.length > 0 && (
                    <>
                      <div
                        style={{
                          height: 8,
                          borderRadius: 999,
                          background: "var(--bg-0)",
                          overflow: "hidden",
                          display: "flex",
                          marginBottom: 8,
                        }}
                      >
                        {sourceShares.map((s) => (
                          <div
                            key={s.source}
                            style={{
                              width: `${s.pct}%`,
                              background: s.color,
                            }}
                            title={`${sourceDisplayName(s.source)}：${s.count} 会话 (${s.pct.toFixed(1)}%)`}
                          />
                        ))}
                      </div>
                      <div
                        style={{
                          display: "flex",
                          gap: 8,
                          flexWrap: "wrap",
                        }}
                      >
                        {sourceShares.map((s) => (
                          <span
                            key={s.source}
                            className="tcer-num"
                            style={{
                              display: "inline-flex",
                              alignItems: "center",
                              gap: 5,
                              fontSize: 11.5,
                              padding: "2px 8px",
                              borderRadius: 999,
                              background: "var(--bg-1)",
                              border: "1px solid var(--border-subtle)",
                            }}
                          >
                            <SourceIcon source={s.source} size={13} />
                            <span>{sourceDisplayName(s.source)}</span>
                            <strong>{s.count}</strong>
                            <span style={{ color: "var(--fg-muted)" }}>
                              ({s.pct.toFixed(0)}%)
                            </span>
                          </span>
                        ))}
                      </div>
                    </>
                  )}
                </div>

                {modelShares.length > 0 && (
                  <div
                    style={{
                      paddingTop: 8,
                      borderTop: "1px solid var(--border-subtle)",
                    }}
                  >
                    <div
                      style={{
                        fontWeight: 650,
                        fontSize: 12.5,
                        marginBottom: 6,
                      }}
                    >
                      主力模型分布
                    </div>
                    <div
                      style={{
                        display: "flex",
                        flexDirection: "column",
                        gap: 5,
                      }}
                    >
                      {modelShares.map((m) => (
                        <div
                          key={m.model}
                          style={{
                            display: "grid",
                            gridTemplateColumns: "minmax(115px, 1.2fr) 1fr auto",
                            alignItems: "center",
                            gap: 8,
                            fontSize: 11.5,
                          }}
                          title={m.model}
                        >
                          <span
                            style={{
                              display: "inline-flex",
                              alignItems: "center",
                              gap: 5,
                              minWidth: 0,
                            }}
                          >
                            <VendorIcon model={m.model} size={13} />
                            <span
                              style={{
                                overflow: "hidden",
                                textOverflow: "ellipsis",
                                whiteSpace: "nowrap",
                              }}
                            >
                              {shortenModelId(m.model) || m.model}
                            </span>
                          </span>
                          <div
                            style={{
                              height: 6,
                              borderRadius: 999,
                              background: "var(--bg-0)",
                              overflow: "hidden",
                            }}
                          >
                            <div
                              style={{
                                width: `${Math.max(4, m.barPct)}%`,
                                height: "100%",
                                borderRadius: 999,
                                background: "var(--accent-native)",
                              }}
                            />
                          </div>
                          <span
                            className="tcer-num"
                            style={{ color: "var(--fg-secondary)" }}
                          >
                            {m.count} ({m.pct.toFixed(0)}%)
                          </span>
                        </div>
                      ))}
                    </div>
                  </div>
                )}
              </div>
            </div>
          )}

          {/* Mode Toggle: Structured Project Board vs Markdown Report */}
          <div
            style={{
              display: "flex",
              alignItems: "center",
              justifyContent: "space-between",
              gap: 10,
              flexWrap: "wrap",
            }}
          >
            <SegmentedTabs<WeeklyContentMode>
              active={contentMode}
              onChange={setContentMode}
              tabs={[
                {
                  id: "board",
                  label: "项目看板",
                  badge: filteredProjects.length,
                },
                {
                  id: "markdown",
                  label: polishedMd ? "Markdown 报告（含 AI 总结）" : "Markdown 报告",
                },
              ]}
            />

            {contentMode === "markdown" && polishedMd && (
              <div className="pill-strip">
                <button
                  type="button"
                  className="pill-btn"
                  aria-pressed={!showRawMd}
                  onClick={() => setShowRawMd(false)}
                >
                  AI 总结稿
                </button>
                <button
                  type="button"
                  className="pill-btn"
                  aria-pressed={showRawMd}
                  onClick={() => setShowRawMd(true)}
                >
                  离线原始稿
                </button>
              </div>
            )}
          </div>

          {contentMode === "board" ? (
            filteredProjects.length === 0 ? (
              <EmptyState
                title={
                  activeDateFilter
                    ? `所选日期 ${activeDateFilter} 无活跃工程记录`
                    : "当前统计区间内暂无实质性编程会话"
                }
              />
            ) : (
              <div style={{ display: "flex", flexDirection: "column", gap: 12 }}>
                {filteredProjects.map((p, idx) => {
                  const pCost = projCost(p);
                  const pTok = projTokens(p);
                  const pNet = projNetLoc(p);
                  const pPrompts = projPrompts(p);
                  const pSessCount = projSessionCount(p);
                  const visibleSessions = (p.sessions || []).filter((s) =>
                    !activeDateFilter
                      ? true
                      : s.date_str === activeDateFilter ||
                        (s.active_dates || []).includes(activeDateFilter),
                  );

                  return (
                    <div
                      key={`${p.name}-${idx}`}
                      className="weekly-project"
                      style={{
                        display: "flex",
                        flexDirection: "column",
                        gap: 10,
                      }}
                    >
                      <div
                        style={{
                          display: "flex",
                          alignItems: "center",
                          justifyContent: "space-between",
                          gap: 12,
                          flexWrap: "wrap",
                        }}
                      >
                        <div
                          style={{
                            display: "flex",
                            alignItems: "center",
                            gap: 8,
                            flexWrap: "wrap",
                          }}
                        >
                          <h3 style={{ margin: 0, fontSize: 14.5 }}>
                            {p.name}
                          </h3>
                          <div style={{ display: "flex", gap: 4 }}>
                            {(p.sources || []).map((src) => (
                              <SourceBadge
                                key={src}
                                source={src}
                                iconOnly
                              />
                            ))}
                          </div>
                          {(p.models || []).slice(0, 4).map((m) => (
                            <span
                              key={m}
                              style={{
                                display: "inline-flex",
                                alignItems: "center",
                                gap: 4,
                                fontSize: 11,
                                padding: "1.5px 7px",
                                borderRadius: 999,
                                background: "var(--bg-1)",
                                border: "1px solid var(--border-subtle)",
                                color: "var(--fg-secondary)",
                              }}
                              title={m}
                            >
                              <VendorIcon model={m} size={12} />
                              <span>{shortenModelId(m) || m}</span>
                            </span>
                          ))}
                        </div>

                        <div
                          className="tcer-num"
                          style={{
                            display: "flex",
                            alignItems: "center",
                            gap: 14,
                            flexWrap: "wrap",
                            fontSize: 12.5,
                          }}
                        >
                          <span>{pSessCount} 会话</span>
                          <span>{pPrompts} 提问</span>
                          <span style={{ color: "var(--metric-cost)", fontWeight: 650 }}>
                            ${pCost.toFixed(2)}
                          </span>
                          <span>{fmtTok(pTok)}</span>
                          <span style={{ fontWeight: 600 }}>
                            {pNet >= 0 ? "+" : ""}
                            {pNet.toLocaleString()} 行
                          </span>
                          {onOpenProject && (p.sources?.length ?? 0) > 0 && (
                            <button
                              type="button"
                              className="btn btn-xs btn-subtle-accent"
                              title="在工作台中打开该项目深度分析"
                              onClick={() =>
                                onOpenProject(
                                  p.sources![0] === "t3"
                                    ? "t3"
                                    : p.sources![0],
                                  p.name,
                                )
                              }
                            >
                              <span>打开工作区</span>
                              <ArrowUpRight size={11} />
                            </button>
                          )}
                        </div>
                      </div>

                      {p.cwd && (
                        <div
                          className="tcer-mono"
                          title={p.cwd}
                          style={{ fontSize: 11, color: "var(--fg-muted)" }}
                        >
                          {prettifyHomePath(p.cwd)}
                        </div>
                      )}

                      {p.edited_files && p.edited_files.length > 0 && (
                        <div
                          style={{
                            display: "flex",
                            alignItems: "center",
                            gap: 6,
                            flexWrap: "wrap",
                            fontSize: 11.5,
                          }}
                        >
                          <span style={{ color: "var(--fg-muted)" }}>
                            核心变更文件：
                          </span>
                          {p.edited_files.slice(0, 8).map((f) => (
                            <span
                              key={f}
                              className="tcer-mono"
                              title={f}
                              style={{
                                padding: "1.5px 7px",
                                borderRadius: 5,
                                background: "var(--bg-1)",
                                border: "1px solid var(--border-subtle)",
                                fontSize: 11,
                              }}
                            >
                              {f.split(/[/\\]/).pop() || f}
                            </span>
                          ))}
                          {p.edited_files.length > 8 && (
                            <span
                              className="tcer-num"
                              style={{ color: "var(--fg-muted)" }}
                            >
                              +{p.edited_files.length - 8} 个文件
                            </span>
                          )}
                        </div>
                      )}

                      {visibleSessions.length > 0 && (
                        <div
                          style={{
                            display: "flex",
                            flexDirection: "column",
                            gap: 6,
                            paddingTop: 6,
                            borderTop: "1px solid var(--border-subtle)",
                          }}
                        >
                          {visibleSessions.slice(0, 8).map((s, si) => {
                            const leadPrompt =
                              (s.prompts && s.prompts[0]) || "代码编辑与执行会话";
                            return (
                              <div
                                key={`${s.session_id}-${si}`}
                                style={{
                                  display: "flex",
                                  alignItems: "baseline",
                                  justifyContent: "space-between",
                                  gap: 12,
                                  padding: "6px 9px",
                                  borderRadius: 6,
                                  background: "var(--bg-1)",
                                  fontSize: 12,
                                }}
                                title={`会话标识：${s.session_id}`}
                              >
                                <div
                                  style={{
                                    display: "flex",
                                    alignItems: "center",
                                    gap: 7,
                                    minWidth: 0,
                                  }}
                                >
                                  <SourceIcon source={s.source} size={13} />
                                  <span
                                    className="tcer-num"
                                    style={{
                                      color: "var(--fg-muted)",
                                      fontSize: 11,
                                      flexShrink: 0,
                                    }}
                                  >
                                    {s.datetime_str || s.date_str}
                                  </span>
                                  <span
                                    style={{
                                      overflow: "hidden",
                                      textOverflow: "ellipsis",
                                      whiteSpace: "nowrap",
                                    }}
                                  >
                                    {leadPrompt}
                                  </span>
                                </div>

                                <div
                                  className="tcer-num"
                                  style={{
                                    display: "flex",
                                    alignItems: "center",
                                    gap: 10,
                                    flexShrink: 0,
                                    fontSize: 11.5,
                                    color: "var(--fg-secondary)",
                                  }}
                                >
                                  <span style={{ color: "var(--metric-cost)" }}>
                                    ${s.cost.toFixed(2)}
                                  </span>
                                  <span>
                                    {s.net_loc >= 0 ? "+" : ""}
                                    {s.net_loc} 行
                                  </span>
                                </div>
                              </div>
                            );
                          })}
                          {visibleSessions.length > 8 && (
                            <div
                              style={{
                                fontSize: 11.5,
                                color: "var(--fg-muted)",
                                paddingLeft: 6,
                              }}
                            >
                              其余 {visibleSessions.length - 8} 场会话已收录于「Markdown 报告」视图中。
                            </div>
                          )}
                        </div>
                      )}
                    </div>
                  );
                })}
              </div>
            )
          ) : (
            <div style={{ display: "flex", flexDirection: "column", gap: 12 }}>
              <div className="card">
                <MarkdownBlock text={activeMd} />
              </div>

              {bundle.session_details && bundle.session_details.length > 0 && (
                <div className="card">
                  <div
                    style={{
                      display: "flex",
                      alignItems: "center",
                      justifyContent: "space-between",
                      cursor: "pointer",
                    }}
                    onClick={() => setShowSessionDetails((v) => !v)}
                  >
                    <span
                      style={{
                        fontWeight: 650,
                        fontSize: 13,
                        display: "inline-flex",
                        alignItems: "center",
                        gap: 6,
                      }}
                    >
                      {showSessionDetails ? (
                        <ChevronDown size={13} />
                      ) : (
                        <ChevronRight size={13} />
                      )}
                      <span>
                        会话逐条原始回顾明细，共 {bundle.session_details.length} 条
                      </span>
                    </span>
                    <span style={{ fontSize: 11.5, color: "var(--fg-muted)" }}>
                      {showSessionDetails ? "点击收起" : "点击展开"}
                    </span>
                  </div>
                  {showSessionDetails && (
                    <div style={{ marginTop: 12 }}>
                      <MarkdownBlock
                        text={bundle.session_details.join("\n\n---\n\n")}
                      />
                    </div>
                  )}
                </div>
              )}
            </div>
          )}
        </>
      )}
        </>
      )}

      <OutboundConfirmModal
        open={confirmOpen}
        task="weekly"
        sessionIndex={null}
        configVersion={configVersion}
        waitingForData={loading && !bundle}
        waitingMessage="正在收集所选区间的本地会话并准备外发明文…"
        onClose={() => setConfirmOpen(false)}
        onConfirmedStart={(req) => {
          void startWeeklyAiBackgroundJob(req);
        }}
        onCompleted={() => {}}
      />
    </div>
  );
}

/* ==========================================================================
   4. Official-CLI-First Delete / Hide Modal (AGENTS.md #47)
   ========================================================================== */

export function DeleteModal({
  open,
  projectRef,
  identities,
  wholeProject,
  hiddenEntries,
  onClose,
  onCompleted,
}: {
  open: boolean;
  projectRef: ProjectRef | null;
  identities: SessionIdentity[];
  wholeProject: boolean;
  hiddenEntries: HiddenEntry[];
  onClose: () => void;
  onCompleted: (hidden: HiddenEntry[]) => void;
}) {
  const [preview, setPreview] = useState<DeletePreviewDto | null>(null);
  const [previewLoading, setPreviewLoading] = useState(false);
  const [previewError, setPreviewError] = useState<string | null>(null);
  const [outcome, setOutcome] = useState<DeleteOutcomeDto | null>(null);
  const [executeError, setExecuteError] = useState<string | null>(null);
  const [running, setRunning] = useState(false);

  useEffect(() => {
    if (!open) {
      setPreview(null);
      setPreviewLoading(false);
      setPreviewError(null);
      setOutcome(null);
      setExecuteError(null);
      return;
    }
    let cancelled = false;
    setPreview(null);
    setPreviewError(null);
    setOutcome(null);
    setExecuteError(null);
    setPreviewLoading(true);
    desktopApi
      .previewDelete(projectRef, identities, wholeProject)
      .then((res) => {
        if (!cancelled) setPreview(res);
      })
      .catch((err) => {
        if (!cancelled) {
          setPreviewError(`预览清理方案失败：${String(err)}`);
        }
      })
      .finally(() => {
        if (!cancelled) setPreviewLoading(false);
      });
    return () => {
      cancelled = true;
    };
  }, [open, projectRef, identities, wholeProject]);

  const executableCount = preview
    ? preview.items.filter((x) => x.effective_mode !== "unsupported").length
    : 0;

  return (
    <Modal
      open={open}
      large
      role="alertdialog"
      title={
        wholeProject
          ? "清理项目全部会话，官方命令优先"
          : "清理或隐藏会话，官方命令优先"
      }
      onClose={onClose}
      footer={
        <>
          <button type="button" className="btn" onClick={onClose} disabled={running}>
            关闭
          </button>
          {!outcome && !previewLoading && executableCount > 0 && (
            <button
              type="button"
              className="btn btn-danger"
              disabled={running}
              onClick={async () => {
                setRunning(true);
                setExecuteError(null);
                try {
                  const res = await desktopApi.executeDelete(
                    projectRef,
                    identities,
                    wholeProject,
                  );
                  setOutcome(res);
                  onCompleted(res.hidden_entries);
                } catch (err) {
                  setExecuteError(`执行清理失败：${String(err)}`);
                } finally {
                  setRunning(false);
                }
              }}
            >
              {running ? "正在执行清理…" : `确认执行 ${executableCount} 项`}
            </button>
          )}
        </>
      }
    >
      <div style={{ display: "flex", flexDirection: "column", gap: 12 }}>
        {previewLoading && (
          <div style={{ display: "flex", flexDirection: "column", gap: 8, padding: "6px 0" }}>
            <Skeleton height={22} width="46%" />
            <Skeleton height={18} width="100%" />
            <Skeleton height={18} width="88%" />
          </div>
        )}

        {previewError && (
          <div
            className="card"
            style={{
              borderColor: "rgba(239, 68, 68, 0.42)",
              color: "#fca5a5",
              fontSize: 12.5,
            }}
          >
            {previewError}
          </div>
        )}

        {executeError && (
          <div
            className="card"
            style={{
              borderColor: "rgba(239, 68, 68, 0.42)",
              color: "#fca5a5",
              fontSize: 12.5,
            }}
          >
            {executeError}
          </div>
        )}
        {preview && (
          <>
            <div style={{ display: "flex", gap: 8, flexWrap: "wrap" }}>
              {Object.entries(preview.mode_counts).map(([m, cnt]) => (
                <Badge
                  key={m}
                  tone={
                    m === "official"
                      ? "native"
                      : m === "hidden"
                        ? "orch"
                        : m === "unsupported"
                          ? "warn"
                          : "danger"
                  }
                >
                  {m === "official"
                    ? `官方命令行清理：${cnt}`
                    : m === "physical"
                      ? `对齐官方范围直接删除：${cnt}`
                      : m === "hidden"
                        ? `TCER 本地隐藏（T3 数据库保护）：${cnt}`
                        : `无官方途径（保留不删）：${cnt}`}
                </Badge>
              ))}
            </div>

            {preview.project_commands.length > 0 && (
              <CodeBlock
                title="将执行的项目级官方命令"
                code={preview.project_commands.join("\n")}
                maxHeight={140}
              />
            )}

            <div className="data-table-wrap">
              <table className="data-table">
                <thead>
                  <tr>
                    <th>会话</th>
                    <th>执行方式</th>
                    <th>官方命令 / 详细说明</th>
                  </tr>
                </thead>
                <tbody>
                  {preview.items.map((item) => (
                    <tr key={`${item.identity.source}-${item.identity.key}`}>
                      <td>
                        <div style={{ fontWeight: 600 }}>
                          {item.identity.title || item.identity.key}
                        </div>
                        <div
                          style={{
                            fontSize: 11,
                            color: "var(--fg-muted)",
                            display: "flex",
                            alignItems: "center",
                            gap: 5,
                            marginTop: 2,
                          }}
                        >
                          <SourceIcon source={item.identity.source} size={12} />
                          <span>{sourceDisplayName(item.identity.source)}</span>
                          <span className="tcer-mono">{item.identity.key}</span>
                        </div>
                      </td>
                      <td>
                        <Badge
                          tone={
                            item.effective_mode === "unsupported"
                              ? "warn"
                              : item.effective_mode === "hidden"
                                ? "orch"
                                : "native"
                          }
                        >
                          {deleteModeLabel(item.effective_mode)}
                        </Badge>
                      </td>
                      <td style={{ fontSize: 12, whiteSpace: "pre-wrap" }}>
                        {item.official_command ? (
                          <code>{item.official_command}</code>
                        ) : item.unsupported_reason ? (
                          item.unsupported_reason
                        ) : item.unavailable_reason ? (
                          `${item.unavailable_reason}（回退直接物理清理）`
                        ) : item.effective_mode === "hidden" ? (
                          "T3 Code 为事件溯源数据库，将在 TCER 本地隐藏且可随时恢复"
                        ) : (
                          "对齐官方范围直接清理本地会话文件"
                        )}
                      </td>
                    </tr>
                  ))}
                </tbody>
              </table>
            </div>
          </>
        )}

        {outcome && (
          <div className="card">
            <div style={{ fontWeight: 600, marginBottom: 6 }}>
              执行结果：成功 {outcome.results.length} 项，失败{" "}
              {outcome.errors.length} 项
            </div>
            {outcome.errors.map((e) => (
              <div key={e.key} style={{ color: "#fca5a5", fontSize: 12 }}>
                [{e.key}] {e.message}
              </div>
            ))}
          </div>
        )}

        {hiddenEntries.length > 0 && (
          <div className="data-table-wrap">
            <div
              style={{
                padding: "8px 12px",
                fontWeight: 600,
                borderBottom: "1px solid var(--border-subtle)",
                display: "flex",
                alignItems: "center",
                gap: 6,
              }}
            >
              <span>已隐藏的编排流记录</span>
              <Badge tone="neutral">{hiddenEntries.length}</Badge>
            </div>
            <table className="data-table">
              <tbody>
                {hiddenEntries.map((h) => (
                  <tr key={`${h.source}-${h.key}`}>
                    <td>
                      <SourceBadge source={h.source} /> {h.title || h.key}
                    </td>
                    <td style={{ textAlign: "right" }}>
                      <button
                        type="button"
                        className="btn btn-sm"
                        onClick={async () => {
                          const next = await desktopApi.unhideSession(
                            h.source,
                            h.key,
                          );
                          onCompleted(next);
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
        )}
      </div>
    </Modal>
  );
}

/* ==========================================================================
   5. Team Server Upload, Export & Update Modals
   ========================================================================== */

export function UploadModal({
  open,
  initialConfig,
  onClose,
}: {
  open: boolean;
  initialConfig: StoredUploadConfig;
  onClose: () => void;
}) {
  const [url, setUrl] = useState(initialConfig.url);
  const [token, setToken] = useState(initialConfig.auth_token);
  const [detail, setDetail] = useState(initialConfig.detail);
  const [autoUpload] = useState(initialConfig.auto_upload);
  const [semanticConsent, setSemanticConsent] = useState(
    initialConfig.semantic_consent,
  );
  const [preview, setPreview] = useState<UploadPreviewDto | null>(null);
  const [status, setStatus] = useState<string | null>(null);
  const [uploading, setUploading] = useState(false);

  const [previewLoading, setPreviewLoading] = useState(false);

  useLayoutEffect(() => {
    setPreview(null);
    if (!open) return;
    let cancelled = false;
    setStatus(null);
    setPreviewLoading(true);
    const timer = window.setTimeout(() => {
      desktopApi
        .previewUploadPayload({ token, detail, semanticConsent })
        .then((res) => {
          if (!cancelled) setPreview(res);
        })
        .catch((err) => {
          if (!cancelled) setStatus(String(err));
        })
        .finally(() => {
          if (!cancelled) setPreviewLoading(false);
        });
    }, 120);
    return () => {
      cancelled = true;
      window.clearTimeout(timer);
    };
  }, [open, token, detail, semanticConsent]);

  return (
    <Modal
      open={open}
      large
      title="上传至 TCER 团队服务端"
      onClose={onClose}
      footer={
        <>
          <button type="button" className="btn" onClick={onClose}>
            关闭
          </button>
          <button
            type="button"
            className="btn"
            onClick={async () => {
              const saved = await desktopApi.saveUploadConfig({
                url,
                authToken: token,
                detail,
                autoUpload,
                semanticConsent,
              });
              setToken(saved.auth_token);
              setStatus("上传配置已保存");
            }}
          >
            仅保存配置
          </button>
          <button
            type="button"
            className="btn btn-primary"
            disabled={uploading || previewLoading || !preview?.payload_sha256 || !url.trim()}
            onClick={async () => {
              if (uploading || previewLoading || !preview?.payload_sha256) return;
              setUploading(true);
              setStatus(null);
              try {
                const saved = await desktopApi.saveUploadConfig({
                  url,
                  authToken: token,
                  detail,
                  autoUpload,
                  semanticConsent,
                });
                const inserted = await desktopApi.executeUpload({
                  confirmed: true,
                  expectedSha256: preview.payload_sha256,
                  serverUrl: url,
                  token,
                  detail,
                  semanticConsent,
                });
                setToken(saved.auth_token);
                setStatus(`上传成功，服务端已写入 ${inserted} 条记录！`);
              } catch (err) {
                setStatus(`上传失败：${String(err)}`);
              } finally {
                setUploading(false);
              }
            }}
          >
            {uploading
              ? "上传中…"
              : previewLoading
                ? "正在刷新预览…"
                : "我已核对内容，确认上传"}
          </button>
        </>
      }
    >
      <div style={{ display: "flex", flexDirection: "column", gap: 12 }}>
        <div
          style={{ display: "grid", gridTemplateColumns: "1fr 1fr", gap: 10 }}
        >
          <label style={{ display: "flex", flexDirection: "column", gap: 4 }}>
            <span>团队服务端地址</span>
            <input
              className="input"
              placeholder="例如 http://127.0.0.1:8890"
              value={url}
              onChange={(e) => setUrl(e.target.value)}
            />
          </label>
          <label style={{ display: "flex", flexDirection: "column", gap: 4 }}>
            <span>长期上传令牌，留空则匿名脱敏上传</span>
            <input
              type="password"
              className="input"
              placeholder="tcer_..."
              value={token}
              onChange={(e) => setToken(e.target.value)}
            />
          </label>
        </div>

        <div style={{ display: "flex", gap: 18, flexWrap: "wrap" }}>
          <label style={{ display: "inline-flex", alignItems: "center", gap: 6 }}>
            <input
              type="checkbox"
              checked={detail}
              onChange={(e) => setDetail(e.target.checked)}
            />
            包含单会话明细（默认作为私有会话上传）
          </label>
          <label
            style={{
              display: "inline-flex",
              alignItems: "center",
              gap: 6,
              opacity: preview && !preview.has_auth_token ? 0.55 : 1,
            }}
            title={
              preview && !preview.has_auth_token
                ? "概念对齐仅针对已配置实名上传令牌的会话生效；匿名上传一律剥离原始对话"
                : undefined
            }
          >
            <input
              type="checkbox"
              checked={semanticConsent}
              disabled={Boolean(preview && !preview.has_auth_token)}
              onChange={(e) => setSemanticConsent(e.target.checked)}
            />
            允许服务端进行团队概念词分析（需实名令牌，可随时撤回并清除）
          </label>
        </div>

        {status && (
          <div className="card" style={{ fontSize: 12.5 }}>
            {status}
          </div>
        )}

        {preview && (
          <CodeBlock
            title={`上传数据明文预览 — ${preview.project_name} / ${preview.user_label} / ${preview.session_count} 个会话 / ${(
              preview.payload_bytes / 1024
            ).toFixed(1)} KB`}
            defaultWrap
            code={preview.payload_preview}
            maxHeight={260}
          />
        )}
      </div>
    </Modal>
  );
}

export function ExportModal({
  open,
  sessionIndex,
  onClose,
}: {
  open: boolean;
  sessionIndex: number | null;
  onClose: () => void;
}) {
  const [error, setError] = useState<string | null>(null);
  const [exportingKey, setExportingKey] = useState<string | null>(null);

  useEffect(() => {
    if (!open) {
      setError(null);
      setExportingKey(null);
    }
  }, [open]);

  const exporting = exportingKey !== null;

  const runExport = async (
    kind: "project" | "session",
    format: "html" | "csv" | "json" | "md",
  ) => {
    if (exporting) return;
    const key = `${kind}:${format}`;
    setExportingKey(key);
    setError(null);
    try {
      const res = await desktopApi.exportReport({
        kind,
        format,
        sessionIndex,
      });
      triggerBrowserDownload(res.filename, res.mime_type, res.content);
      notifyToast(`已导出 ${res.filename}`, "success");
      onClose();
    } catch (err) {
      const msg = String(err);
      setError(msg);
      notifyToast(`导出失败：${msg}`, "danger");
    } finally {
      setExportingKey(null);
    }
  };

  return (
    <Modal open={open} className="report-export" title="导出报告" onClose={onClose}>
      <div style={{ display: "flex", flexDirection: "column", gap: 12 }}>
        {error && (
          <div className="card" style={{ borderColor: "rgba(239, 68, 68, 0.42)", color: "#fca5a5" }}>
            {error}
          </div>
        )}
        <div className="card">
          <div className="export-title">项目报告</div>
          <div style={{ display: "flex", gap: 8, flexWrap: "wrap" }}>
            <button
              type="button"
              className="btn btn-primary"
              disabled={exporting}
              onClick={() => runExport("project", "html")}
            >
              {exportingKey === "project:html" ? "正在导出 HTML…" : "HTML 报告"}
            </button>
            <button
              type="button"
              className="btn"
              disabled={exporting}
              onClick={() => runExport("project", "csv")}
            >
              {exportingKey === "project:csv" ? "正在导出 CSV…" : "CSV 表格"}
            </button>
            <button
              type="button"
              className="btn"
              disabled={exporting}
              onClick={() => runExport("project", "json")}
            >
              {exportingKey === "project:json" ? "正在导出 JSON…" : "JSON 数据"}
            </button>
            <button
              type="button"
              className="btn"
              disabled={exporting}
              onClick={() => runExport("project", "md")}
            >
              {exportingKey === "project:md" ? "正在导出 Markdown…" : "Markdown 摘要"}
            </button>
          </div>
        </div>

        {sessionIndex !== null && (
          <div className="card">
            <div style={{ fontWeight: 600, marginBottom: 8 }}>
              当前选中单会话 #{sessionIndex + 1}
            </div>
            <div style={{ display: "flex", gap: 8 }}>
              <button
                type="button"
                className="btn btn-primary"
                disabled={exporting}
                onClick={() => runExport("session", "html")}
              >
                {exportingKey === "session:html" ? "正在导出 HTML…" : "HTML 报告"}
              </button>
              <button
                type="button"
                className="btn"
                disabled={exporting}
                onClick={() => runExport("session", "json")}
              >
                {exportingKey === "session:json" ? "正在导出 JSON…" : "JSON 数据"}
              </button>
            </div>
          </div>
        )}
      </div>
    </Modal>
  );
}

function extractUpdateBullets(renderedNotes: string, maxItems = 6): string[] {
  return (renderedNotes || "")
    .split(/\r?\n/)
    .map((line) => line.replace(/^\s*[-*+•]\s+/, "").trim())
    .filter((line) => line.length > 0 && !line.startsWith("#"))
    .slice(0, maxItems);
}

function renderInlineUpdateBullet(text: string): React.ReactNode {
  const parts: React.ReactNode[] = [];
  const regex = /(\*\*[^*]+\*\*|`[^`]+`)/g;
  let lastIdx = 0;
  let match: RegExpExecArray | null;
  let keyIdx = 0;
  while ((match = regex.exec(text)) !== null) {
    if (match.index > lastIdx) {
      parts.push(text.slice(lastIdx, match.index));
    }
    const token = match[0];
    if (token.startsWith("**") && token.endsWith("**")) {
      parts.push(
        <strong
          key={`b-${keyIdx++}`}
          style={{ color: "var(--fg-white)", fontWeight: 600 }}
        >
          {token.slice(2, -2)}
        </strong>,
      );
    } else if (token.startsWith("`") && token.endsWith("`")) {
      parts.push(
        <code
          key={`c-${keyIdx++}`}
          className="tcer-mono"
          style={{ fontSize: "0.92em" }}
        >
          {token.slice(1, -1)}
        </code>,
      );
    }
    lastIdx = regex.lastIndex;
  }
  if (lastIdx < text.length) {
    parts.push(text.slice(lastIdx));
  }
  return parts.length > 0 ? parts : text;
}

export function UpdateModal({
  open,
  cachedInfo,
  onChecked,
  onStatusChange,
  onClose,
}: {
  open: boolean;
  cachedInfo?: UpdateCheckDto | null;
  onChecked?: (info: UpdateCheckDto) => void;
  onStatusChange?: (status: { checking: boolean; applying: boolean }) => void;
  onClose: () => void;
}) {
  const [info, setInfo] = useState<UpdateCheckDto | null>(cachedInfo ?? null);
  const [checking, setChecking] = useState(false);
  const [applying, setApplying] = useState(false);
  const [msg, setMsg] = useState<string | null>(null);

  useEffect(() => {
    onStatusChange?.({ checking, applying });
  }, [checking, applying, onStatusChange]);

  const runCheck = () => {
    setChecking(true);
    setMsg(null);
    desktopApi
      .checkUpdate()
      .then((res) => {
        setInfo(res);
        onChecked?.(res);
      })
      .catch((err) => setMsg(String(err)))
      .finally(() => setChecking(false));
  };

  useEffect(() => {
    if (!open) return;
    setMsg(null);
    if (cachedInfo) {
      setInfo(cachedInfo);
      return;
    }
    runCheck();
  }, [open, cachedInfo]);

  const notesBullets = useMemo(
    () => extractUpdateBullets(info?.rendered_notes || "", 8),
    [info?.rendered_notes],
  );

  const modalTitle = checking
    ? "检查应用更新"
    : info?.has_update
      ? `安装更新 ${info.release?.tag ?? ""} 并重启 TCER？`
      : info
        ? "当前已是最新版本"
        : "检查应用更新";

  const footer = checking ? (
    <button type="button" className="btn" onClick={onClose}>
      取消
    </button>
  ) : info?.has_update ? (
    <>
      <button
        type="button"
        className="btn"
        onClick={runCheck}
        disabled={checking || applying}
      >
        重新检查
      </button>
      <button type="button" className="btn" onClick={onClose} disabled={applying}>
        取消
      </button>
      {info.platform_asset_name ? (
        <button
          type="button"
          className="btn btn-primary"
          disabled={applying}
          onClick={async () => {
            setApplying(true);
            setMsg(null);
            try {
              const res = await desktopApi.applyUpdate();
              setMsg(res);
            } catch (err) {
              setMsg(String(err));
            } finally {
              setApplying(false);
            }
          }}
        >
          {applying ? "正在下载更新…" : "确认"}
        </button>
      ) : (
        <button type="button" className="btn btn-primary" onClick={onClose}>
          知道了
        </button>
      )}
    </>
  ) : (
    <>
      <button type="button" className="btn" onClick={runCheck} disabled={checking}>
        重新检查
      </button>
      <button type="button" className="btn btn-primary" onClick={onClose}>
        关闭
      </button>
    </>
  );

  return (
    <Modal open={open} title={modalTitle} onClose={onClose} footer={footer}>
      <div style={{ display: "flex", flexDirection: "column", gap: 14 }}>
        {checking ? (
          <div style={{ fontSize: 13, color: "var(--fg-secondary)", padding: "8px 0" }}>
            正在联网查询最新稳定版发布记录…
          </div>
        ) : info?.has_update ? (
          <>
            <div style={{ fontSize: 13, color: "var(--fg-secondary)", lineHeight: 1.5 }}>
              正在运行的分析任务会被中断。请确认已准备好再继续。
            </div>
            <div
              style={{
                borderTop: "1px solid var(--border-subtle)",
                paddingTop: 14,
                display: "flex",
                flexDirection: "column",
                gap: 10,
              }}
            >
              <div>
                <div style={{ fontSize: 13.5, fontWeight: 600, color: "var(--fg-white)" }}>
                  更新已可安装
                </div>
                <div
                  className="tcer-num"
                  style={{
                    display: "flex",
                    alignItems: "center",
                    gap: 12,
                    flexWrap: "wrap",
                    marginTop: 4,
                    fontSize: 12,
                    color: "var(--fg-muted)",
                  }}
                >
                  <span>目标版本 {info.release?.tag}</span>
                  <span>当前版本 v{info.current_version}</span>
                  {info.platform_asset_name && <span>{info.platform_asset_name}</span>}
                </div>
              </div>

              {notesBullets.length > 0 ? (
                <ul className="t3-update-hover-notes" style={{ marginTop: 2 }}>
                  {notesBullets.map((line, i) => (
                    <li key={i}>{renderInlineUpdateBullet(line)}</li>
                  ))}
                </ul>
              ) : info.rendered_notes ? (
                <div style={{ whiteSpace: "pre-wrap", fontSize: 12.5, color: "var(--fg-secondary)", lineHeight: 1.55 }}>
                  {renderInlineUpdateBullet(info.rendered_notes)}
                </div>
              ) : null}
            </div>
          </>
        ) : info ? (
          <div style={{ display: "flex", flexDirection: "column", gap: 8, padding: "4px 0" }}>
            <div style={{ fontSize: 13, color: "var(--fg-secondary)", lineHeight: 1.55 }}>
              本地版本 <strong className="tcer-mono" style={{ color: "var(--fg-white)" }}>v{info.current_version}</strong> 已是最新稳定版本，无需更新。
            </div>
            {info.release?.tag && (
              <div className="tcer-num" style={{ fontSize: 12, color: "var(--fg-muted)" }}>
                远端最新版本 {info.release.tag}
              </div>
            )}
          </div>
        ) : null}

        {msg && (
          <div
            className="card"
            style={{
              fontSize: 12.5,
              color: "var(--fg-primary)",
              padding: "10px 12px",
            }}
          >
            {msg}
          </div>
        )}
      </div>
    </Modal>
  );
}
